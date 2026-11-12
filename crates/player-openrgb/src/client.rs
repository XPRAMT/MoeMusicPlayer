//! A blocking OpenRGB SDK client over one TCP connection (std only, no async).
//!
//! Every call has a bounded wait: connecting, each request's answer and each write time out, so the thread that owns
//! the client never hangs on a server that went away. The server may send [`DEVICE_LIST_UPDATED`] at any time; it is
//! remembered while waiting for an answer and by [`Client::take_list_changed`].

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::protocol::{
    self, parse_device, parse_u32_body, Device, Header, Mode, ProtocolError,
    CLIENT_PROTOCOL_VERSION, DEVICE_LIST_UPDATED, HEADER_LEN, REQUEST_CONTROLLER_COUNT,
    REQUEST_CONTROLLER_DATA, REQUEST_PROTOCOL_VERSION, SET_CLIENT_NAME, SET_CUSTOM_MODE,
    UPDATE_LEDS, UPDATE_MODE,
};

/// How long an answer to a request may take.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the protocol-version answer is awaited; a protocol 0 server never answers it.
pub const VERSION_TIMEOUT: Duration = Duration::from_secs(1);
/// How long one write may block (the server reads promptly; a stuck write means the connection is gone).
pub const WRITE_TIMEOUT: Duration = Duration::from_millis(250);
/// The most controllers read from one server.
pub const MAX_DEVICES: u32 = 256;

#[derive(Debug)]
pub enum ClientError {
    /// The host name did not resolve to any address.
    Resolve(String),
    Io(io::Error),
    Protocol(ProtocolError),
    /// No answer within the time limit.
    Timeout,
    /// The server closed the connection.
    Closed,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Resolve(host) => write!(f, "cannot resolve {host}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Protocol(error) => write!(f, "{error}"),
            Self::Timeout => write!(f, "no answer in time"),
            Self::Closed => write!(f, "the server closed the connection"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Self::Timeout,
            io::ErrorKind::UnexpectedEof => Self::Closed,
            _ => Self::Io(error),
        }
    }
}

impl From<ProtocolError> for ClientError {
    fn from(error: ProtocolError) -> Self {
        Self::Protocol(error)
    }
}

pub struct Client {
    stream: TcpStream,
    protocol: u32,
    /// Received bytes that do not form a whole packet yet.
    pending: Vec<u8>,
    list_changed: bool,
}

impl Client {
    /// Connects, negotiates the protocol version (`min(5, server)`) and sends the client name.
    pub fn connect(
        host: &str,
        port: u16,
        timeout: Duration,
        name: &str,
    ) -> Result<Self, ClientError> {
        let addresses: Vec<_> = (host, port)
            .to_socket_addrs()
            .map_err(|_| ClientError::Resolve(host.to_owned()))?
            .collect();
        if addresses.is_empty() {
            return Err(ClientError::Resolve(host.to_owned()));
        }
        let mut last_error = None;
        let mut stream = None;
        for address in addresses {
            match TcpStream::connect_timeout(&address, timeout) {
                Ok(connected) => {
                    stream = Some(connected);
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let stream = match stream {
            Some(stream) => stream,
            None => return Err(last_error.map_or(ClientError::Timeout, ClientError::from)),
        };
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        Self::handshake(stream, name)
    }

    /// The handshake on an open stream (also used by the tests with a local fake server).
    pub fn handshake(stream: TcpStream, name: &str) -> Result<Self, ClientError> {
        let mut client = Self {
            stream,
            protocol: 0,
            pending: Vec::new(),
            list_changed: false,
        };
        client.send(
            0,
            REQUEST_PROTOCOL_VERSION,
            &CLIENT_PROTOCOL_VERSION.to_le_bytes(),
        )?;
        client.protocol = match client.answer(0, REQUEST_PROTOCOL_VERSION, VERSION_TIMEOUT) {
            Ok(body) => parse_u32_body(&body)?.min(CLIENT_PROTOCOL_VERSION),
            Err(ClientError::Timeout) => 0,
            Err(error) => return Err(error),
        };
        client.send(0, SET_CLIENT_NAME, &protocol::client_name_body(name))?;
        Ok(client)
    }

    /// The negotiated protocol version.
    pub fn protocol(&self) -> u32 {
        self.protocol
    }

    /// Reads what the server sent without waiting; `true` when it announced a changed device list since the last
    /// call. `Err` when the connection is gone.
    pub fn take_list_changed(&mut self) -> Result<bool, ClientError> {
        self.stream.set_nonblocking(true)?;
        let result = self.read_available();
        self.stream.set_nonblocking(false)?;
        result?;
        while let Some((header, _)) = self.next_buffered()? {
            if header.id == DEVICE_LIST_UPDATED {
                self.list_changed = true;
            }
        }
        Ok(std::mem::take(&mut self.list_changed))
    }

    /// Every controller, in the server's order (the index of each is its position).
    pub fn devices(&mut self) -> Result<Vec<Device>, ClientError> {
        self.send(0, REQUEST_CONTROLLER_COUNT, &[])?;
        let count = parse_u32_body(&self.answer(0, REQUEST_CONTROLLER_COUNT, ANSWER_TIMEOUT)?)?;
        if count > MAX_DEVICES {
            return Err(ProtocolError::Inconsistent("controller count").into());
        }
        (0..count).map(|index| self.device(index)).collect()
    }

    /// One controller's data block.
    pub fn device(&mut self, index: u32) -> Result<Device, ClientError> {
        if self.protocol >= 1 {
            self.send(index, REQUEST_CONTROLLER_DATA, &self.protocol.to_le_bytes())?;
        } else {
            self.send(index, REQUEST_CONTROLLER_DATA, &[])?;
        }
        let body = self.answer(index, REQUEST_CONTROLLER_DATA, ANSWER_TIMEOUT)?;
        Ok(parse_device(&body, self.protocol)?)
    }

    /// `SetCustomMode` (the server switches the controller to its direct mode, where it has one).
    pub fn set_custom_mode(&mut self, index: u32) -> Result<(), ClientError> {
        self.send(index, SET_CUSTOM_MODE, &[])
    }

    /// `UpdateLEDs` with one colour per LED of the controller.
    pub fn update_leds(&mut self, index: u32, colors: &[u32]) -> Result<(), ClientError> {
        self.send(index, UPDATE_LEDS, &protocol::update_leds_body(colors))
    }

    /// `UpdateMode`: makes `mode` (sent back with every field) the controller's active mode.
    pub fn update_mode(
        &mut self,
        index: u32,
        mode_index: i32,
        mode: &Mode,
    ) -> Result<(), ClientError> {
        self.send(
            index,
            UPDATE_MODE,
            &protocol::update_mode_body(mode_index, mode, self.protocol),
        )
    }

    fn send(&mut self, device: u32, id: u32, body: &[u8]) -> Result<(), ClientError> {
        self.stream.write_all(&protocol::packet(device, id, body))?;
        Ok(())
    }

    /// The first whole packet in `pending`, removed from it.
    fn next_buffered(&mut self) -> Result<Option<(Header, Vec<u8>)>, ClientError> {
        if self.pending.len() < HEADER_LEN {
            return Ok(None);
        }
        let header_bytes: [u8; HEADER_LEN] = self.pending[..HEADER_LEN]
            .try_into()
            .map_err(|_| ProtocolError::Truncated("the header"))?;
        let header = Header::parse(&header_bytes)?;
        let end = HEADER_LEN + header.size as usize;
        if self.pending.len() < end {
            return Ok(None);
        }
        let body = self.pending[HEADER_LEN..end].to_vec();
        self.pending.drain(..end);
        Ok(Some((header, body)))
    }

    fn read_available(&mut self) -> Result<(), ClientError> {
        let mut chunk = [0u8; 4096];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(ClientError::Closed),
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Waits for the answer `(device, id)`, remembering list-change notices and skipping anything else.
    fn answer(&mut self, device: u32, id: u32, timeout: Duration) -> Result<Vec<u8>, ClientError> {
        let deadline = Instant::now() + timeout;
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            while let Some((header, body)) = self.next_buffered()? {
                if header.id == DEVICE_LIST_UPDATED {
                    self.list_changed = true;
                } else if header.id == id && header.device == device {
                    return Ok(body);
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ClientError::Timeout);
            }
            self.stream.set_read_timeout(Some(remaining))?;
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(ClientError::Closed),
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::tests::keyboard_block;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    fn read_packet(stream: &mut TcpStream) -> Option<(Header, Vec<u8>)> {
        let mut header = [0u8; HEADER_LEN];
        stream.read_exact(&mut header).ok()?;
        let header = Header::parse(&header).ok()?;
        let mut body = vec![0u8; header.size as usize];
        stream.read_exact(&mut body).ok()?;
        Some((header, body))
    }

    /// A fake server speaking `server_protocol` (None: an old server that never answers the version request), with
    /// one keyboard; every packet it receives is reported on the channel.
    fn fake_server(server_protocol: Option<u32>) -> (u16, mpsc::Receiver<(Header, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut negotiated = 0;
            while let Some((header, body)) = read_packet(&mut stream) {
                let reply = |stream: &mut TcpStream, device: u32, id: u32, body: &[u8]| {
                    stream
                        .write_all(&protocol::packet(device, id, body))
                        .unwrap();
                };
                match header.id {
                    REQUEST_PROTOCOL_VERSION => {
                        if let Some(version) = server_protocol {
                            let client = parse_u32_body(&body).unwrap();
                            negotiated = version.min(client);
                            reply(
                                &mut stream,
                                0,
                                REQUEST_PROTOCOL_VERSION,
                                &version.to_le_bytes(),
                            );
                        }
                    }
                    REQUEST_CONTROLLER_COUNT => {
                        // A list-change notice arrives first: the client must skip it and keep it.
                        reply(&mut stream, 0, DEVICE_LIST_UPDATED, &[]);
                        reply(
                            &mut stream,
                            0,
                            REQUEST_CONTROLLER_COUNT,
                            &1u32.to_le_bytes(),
                        );
                    }
                    REQUEST_CONTROLLER_DATA => {
                        let asked = if body.is_empty() {
                            0
                        } else {
                            parse_u32_body(&body).unwrap()
                        };
                        assert_eq!(asked, negotiated);
                        reply(
                            &mut stream,
                            header.device,
                            REQUEST_CONTROLLER_DATA,
                            &keyboard_block(asked),
                        );
                    }
                    _ => {}
                }
                tx.send((header, body)).unwrap();
            }
        });
        (port, rx)
    }

    #[test]
    fn the_handshake_negotiates_the_lower_version_and_reads_devices() {
        for (server, expected) in [
            (Some(5), 5),
            (Some(9), 5),
            (Some(3), 3),
            (Some(4), 4),
            (None, 0),
        ] {
            let (port, rx) = fake_server(server);
            let mut client =
                Client::connect("127.0.0.1", port, Duration::from_secs(1), "MoeMusicPlayer")
                    .unwrap();
            assert_eq!(client.protocol(), expected);
            let devices = client.devices().unwrap();
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].name, "Board");
            assert!(client.take_list_changed().unwrap(), "the notice was kept");
            assert!(!client.take_list_changed().unwrap());
            let (first, _) = rx.recv().unwrap();
            assert_eq!(first.id, REQUEST_PROTOCOL_VERSION);
            let (name, body) = rx.recv().unwrap();
            assert_eq!(name.id, SET_CLIENT_NAME);
            assert_eq!(body, b"MoeMusicPlayer\0");
        }
    }

    #[test]
    fn writes_reach_the_server_with_the_documented_bodies() {
        let (port, rx) = fake_server(Some(5));
        let mut client = Client::connect("127.0.0.1", port, Duration::from_secs(1), "Moe").unwrap();
        client.set_custom_mode(2).unwrap();
        client
            .update_leds(2, &[protocol::rgb_color(255, 0, 0)])
            .unwrap();
        let mode = protocol::tests::sample_mode("Static", 1);
        client.update_mode(2, 3, &mode).unwrap();
        let received: Vec<_> = rx.iter().take(5).collect();
        assert_eq!(received[2].0.id, SET_CUSTOM_MODE);
        assert_eq!(received[2].0.device, 2);
        assert_eq!(received[3].0.id, UPDATE_LEDS);
        assert_eq!(received[3].1, protocol::update_leds_body(&[0xFF]));
        assert_eq!(received[4].0.id, UPDATE_MODE);
        assert_eq!(received[4].1, protocol::update_mode_body(3, &mode, 5));
    }

    #[test]
    fn a_closed_server_is_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            drop(stream);
        });
        let result = Client::connect("127.0.0.1", port, Duration::from_secs(1), "Moe");
        assert!(matches!(
            result,
            Err(ClientError::Closed) | Err(ClientError::Io(_))
        ));
    }

    #[test]
    fn nobody_listening_fails_fast() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let started = Instant::now();
        assert!(Client::connect("127.0.0.1", port, Duration::from_secs(1), "Moe").is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    /// Read-only check against the OpenRGB server on this machine (only the protocol-version, client-name, count and
    /// data requests; no colour or mode is sent): `cargo test -p player-openrgb -- --ignored live`.
    #[test]
    #[ignore]
    fn live_server_devices_parse() {
        let mut client = Client::connect(
            "127.0.0.1",
            6742,
            Duration::from_secs(1),
            "MoeMusicPlayer test",
        )
        .expect("OpenRGB server on 127.0.0.1:6742");
        let devices = client.devices().expect("devices");
        assert!(!devices.is_empty());
        for (index, device) in devices.iter().enumerate() {
            let zones: usize = device.zones.iter().map(|z| z.leds_count as usize).sum();
            println!(
                "#{index} {} @{} protocol {} LEDs {} (zones {zones}) colours {} active {:?}",
                device.name,
                device.location,
                client.protocol(),
                device.led_count,
                device.colors.len(),
                device.active().map(|(_, m)| (&m.name, m.flags))
            );
            for zone in &device.zones {
                println!(
                    "   zone {} type {} LEDs {} matrix {:?}",
                    zone.name,
                    zone.zone_type,
                    zone.leds_count,
                    zone.matrix.as_ref().map(|m| (m.width, m.height))
                );
            }
            assert_eq!(device.colors.len(), device.led_count);
            assert!(device.active().is_some());
        }
    }
}
