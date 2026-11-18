//! Renders every lighting effect in every colour mode to PNG files, for looking at the effects without lights
//! (ADR 0066 D7: nobody has a per-LED matrix device, so matrix effects are judged from computed frames).
//!
//! ```text
//! cargo run -p player-openrgb --example render_effects -- <output dir> [name=value ...]
//! ```
//!
//! `name=value` sets a field of `EffectTuning`, or `rhythm` / `flow_speed` of the user settings.
//!
//! The input is six seconds of synthetic music at 60 frames per second: a 120 BPM kick (low bands), a snare on every
//! second beat (mid bands), a hi-hat between the beats (high bands), and a loudness swell from quiet to loud and
//! back. The band levels go through the real onset detector, so the beat events are the ones the app would get.
//!
//! Files, per effect and colour mode:
//! - `<effect>-<mode>-strips.png`: time runs downward, one row per frame. Left: three marker columns for the low
//!   (red), mid (green) and high (blue) onsets. Then a 20-LED strip, a 12-LED strip and a single light.
//! - `<effect>-<mode>-matrix.png`: a 21×6 matrix (a few cells without an LED, drawn purple) every 50 ms, left to
//!   right, top to bottom.
//! - `<effect>-strips.png`: the three strips pictures of one effect side by side (accent, palette, rainbow).
//!
//! Every step prints the seconds since the start; the last line says `done`.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::time::Instant;

use player_openrgb::effects::{EffectConfig, EffectEngine, EffectKind, EffectTuning};
use player_openrgb::lighting::{ColorMode, Palette, Rgb, Spectrum};
use player_openrgb::protocol::{
    Matrix, Zone, MATRIX_NO_LED, ZONE_TYPE_LINEAR, ZONE_TYPE_MATRIX, ZONE_TYPE_SINGLE,
};
use player_visualizer::onset::{BeatFrame, OnsetDetector, OnsetParams};
use player_visualizer::BANDS;

const FPS: usize = 60;
const SECONDS: usize = 6;
const FRAMES: usize = FPS * SECONDS;

/// Pixels per LED, per frame row, between the strips and per onset marker in the strips pictures.
const LED: usize = 10;
const ROW: usize = 2;
const GAP: usize = 12;
const MARK: usize = 6;
/// Pixels per matrix cell and matrix pictures per row in the contact sheet.
const CELL: usize = 5;
const SHEET_COLUMNS: usize = 6;
const MATRIX_WIDTH: usize = 21;
const MATRIX_HEIGHT: usize = 6;

struct Image {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Image {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            rgb: vec![24; width * height * 3],
        }
    }

    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: [u8; 3]) {
        for yy in y..(y + h).min(self.height) {
            for xx in x..(x + w).min(self.width) {
                let at = (yy * self.width + xx) * 3;
                self.rgb[at..at + 3].copy_from_slice(&color);
            }
        }
    }

    fn blit(&mut self, other: &Image, x: usize, y: usize) {
        for yy in 0..other.height {
            for xx in 0..other.width {
                let from = (yy * other.width + xx) * 3;
                let color = [other.rgb[from], other.rgb[from + 1], other.rgb[from + 2]];
                self.rect(x + xx, y + yy, 1, 1, color);
            }
        }
    }

    fn save(&self, path: &Path) {
        let file = File::create(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let mut encoder =
            png::Encoder::new(BufWriter::new(file), self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(&self.rgb).expect("png data");
    }
}

fn unpack(color: u32) -> [u8; 3] {
    [color as u8, (color >> 8) as u8, (color >> 16) as u8]
}

/// The band levels of the synthetic music at `t` seconds.
fn music(t: f32) -> [f32; BANDS] {
    let hit = |period: f32, offset: f32, tau: f32| {
        if t < offset {
            0.0
        } else {
            (-(t - offset).rem_euclid(period) / tau).exp()
        }
    };
    let swell = 0.25 + 0.75 * (0.5 - 0.5 * (std::f32::consts::TAU * t / SECONDS as f32).cos());
    let kick = hit(0.5, 0.0, 0.12);
    let snare = hit(1.0, 0.5, 0.08);
    let hat = hit(0.25, 0.125, 0.04);
    let mut bands = [0.0f32; BANDS];
    for (i, band) in bands.iter_mut().enumerate() {
        let level = if i < 12 {
            0.15 + 0.8 * kick
        } else if i < 29 {
            0.2 + 0.6 * snare
        } else {
            0.08 + 0.5 * hat
        };
        *band = (level * swell).clamp(0.0, 1.0);
    }
    bands
}

fn zone(name: &str, zone_type: i32, leds: u32, matrix: Option<Matrix>) -> Zone {
    Zone {
        name: name.into(),
        zone_type,
        leds_min: leds,
        leds_max: leds,
        leds_count: leds,
        matrix,
        flags: 0,
    }
}

/// A 21×6 matrix with a few cells without an LED, like a keyboard.
fn keyboard() -> (Zone, Matrix) {
    let mut map = Vec::new();
    let mut next = 0u32;
    for y in 0..MATRIX_HEIGHT {
        for x in 0..MATRIX_WIDTH {
            let hole = (y == 0 && (x == 1 || x == 14)) || (y == 5 && (4..9).contains(&x) && x != 6);
            if hole {
                map.push(MATRIX_NO_LED);
            } else {
                map.push(next);
                next += 1;
            }
        }
    }
    let matrix = Matrix {
        height: MATRIX_HEIGHT as u32,
        width: MATRIX_WIDTH as u32,
        map,
    };
    (
        zone("keys", ZONE_TYPE_MATRIX, next, Some(matrix.clone())),
        matrix,
    )
}

fn main() {
    let started = Instant::now();
    let stamp = || started.elapsed().as_secs_f32();
    let mut args = std::env::args().skip(1);
    let Some(out_dir) = args.next() else {
        eprintln!("usage: render_effects <output dir> [name=value ...]");
        std::process::exit(2);
    };
    let out_dir = Path::new(&out_dir);
    std::fs::create_dir_all(out_dir).expect("output dir");
    let mut tuning = EffectTuning::default();
    let mut rhythm = 1.0f32;
    let mut flow_speed = 0.5f32;
    for arg in args {
        let Some((name, value)) = arg.split_once('=') else {
            panic!("not name=value: {arg}");
        };
        let value: f32 = value
            .parse()
            .unwrap_or_else(|_| panic!("not a number: {arg}"));
        match name {
            "rhythm" => rhythm = value,
            "flow_speed" => flow_speed = value,
            _ => assert!(tuning.set(name, value), "unknown tuning field: {name}"),
        }
    }

    // The music and its beat events, once for every picture.
    let dt = 1.0 / FPS as f32;
    let mut detector = OnsetDetector::new();
    let params = OnsetParams::default();
    let mut frames: Vec<([f32; BANDS], BeatFrame)> = Vec::with_capacity(FRAMES);
    let mut counts = [0usize; 3];
    for frame in 0..FRAMES {
        let bands = music(frame as f32 * dt);
        let beat = detector.step(&bands, dt, &params);
        for (count, group) in counts.iter_mut().zip(beat.groups()) {
            *count += usize::from(group.onset);
        }
        frames.push((bands, beat));
    }
    println!(
        "[{:>7.3}s] music: {FRAMES} frames, onsets low {} mid {} high {}",
        stamp(),
        counts[0],
        counts[1],
        counts[2]
    );

    let palette = Palette {
        mode: ColorMode::Accent,
        accent: Rgb::parse_hex("#4C8DFF").unwrap(),
        secondary: Rgb::parse_hex("#FF7A3D").unwrap(),
        text: Rgb::parse_hex("#FFFFFF").unwrap(),
        brightness: 1.0,
        floor: 0.08,
    };
    let strip20 = zone("strip 20", ZONE_TYPE_LINEAR, 20, None);
    let strip12 = zone("strip 12", ZONE_TYPE_LINEAR, 12, None);
    let single = zone("single", ZONE_TYPE_SINGLE, 1, None);
    let (keys, matrix) = keyboard();

    let strips_width = 3 * MARK + GAP + 20 * LED + GAP + 12 * LED + GAP + 2 * LED;
    let every = FPS / 20; // 50 ms
    let shots = FRAMES / every;
    let tile = (MATRIX_WIDTH * CELL + 6, MATRIX_HEIGHT * CELL + 6);
    let sheet_rows = shots.div_ceil(SHEET_COLUMNS);

    let effects = [
        (EffectKind::Flow, "flow"),
        (EffectKind::Pulse, "pulse"),
        (EffectKind::Comet, "comet"),
        (EffectKind::Spectrum, "spectrum"),
    ];
    let modes = [
        (ColorMode::Accent, "accent"),
        (ColorMode::Palette, "palette"),
        (ColorMode::Rainbow, "rainbow"),
    ];
    for (kind, kind_name) in effects {
        let mut overview = Image::new(
            strips_width * modes.len() + GAP * (modes.len() - 1),
            FRAMES * ROW,
        );
        for (mode_index, (color_mode, mode_name)) in modes.into_iter().enumerate() {
            let config = EffectConfig {
                kind,
                color_mode,
                rhythm,
                flow_speed,
            };
            let mut engine = EffectEngine::new();
            let mut strips = Image::new(strips_width, FRAMES * ROW);
            let mut sheet = Image::new(tile.0 * SHEET_COLUMNS, tile.1 * sheet_rows);
            let mut leds20 = [0u32; 20];
            let mut leds12 = [0u32; 12];
            let mut led1 = [0u32; 1];
            let mut cells = vec![0u32; keys.leds_count as usize];
            for (frame, (bands, beat)) in frames.iter().enumerate() {
                let spectrum = Spectrum {
                    bands,
                    mean: bands.iter().sum::<f32>() / BANDS as f32,
                    bass: bands[..12].iter().sum::<f32>() / 12.0,
                };
                engine.advance(dt, &spectrum, beat, &config, &tuning);
                let draw = |zone: &Zone, out: &mut [u32]| {
                    engine.render_zone(zone, &palette, &config, &tuning, false, 1.0, out);
                };
                draw(&strip20, &mut leds20);
                draw(&strip12, &mut leds12);
                draw(&single, &mut led1);
                draw(&keys, &mut cells);

                let y = frame * ROW;
                let marks = [[255, 60, 60], [60, 255, 60], [80, 120, 255]];
                for (group, state) in beat.groups().iter().enumerate() {
                    if state.onset {
                        strips.rect(group * MARK, y, MARK, ROW * 2, marks[group]);
                    }
                }
                let mut x = 3 * MARK + GAP;
                let lights: [(&[u32], usize); 3] =
                    [(&leds20, LED), (&leds12, LED), (&led1, 2 * LED)];
                for (leds, width) in lights {
                    for &led in leds {
                        strips.rect(x, y, width, ROW, unpack(led));
                        x += width;
                    }
                    x += GAP;
                }

                if frame % every == 0 {
                    let shot = frame / every;
                    let ox = (shot % SHEET_COLUMNS) * tile.0;
                    let oy = (shot / SHEET_COLUMNS) * tile.1;
                    for cy in 0..MATRIX_HEIGHT {
                        for cx in 0..MATRIX_WIDTH {
                            let cell = matrix.map[cy * MATRIX_WIDTH + cx];
                            let color = if cell == MATRIX_NO_LED {
                                [60, 0, 60]
                            } else {
                                unpack(cells[cell as usize])
                            };
                            sheet.rect(ox + cx * CELL, oy + cy * CELL, CELL, CELL, color);
                        }
                    }
                }
            }
            strips.save(&out_dir.join(format!("{kind_name}-{mode_name}-strips.png")));
            sheet.save(&out_dir.join(format!("{kind_name}-{mode_name}-matrix.png")));
            overview.blit(&strips, mode_index * (strips_width + GAP), 0);
            println!(
                "[{:>7.3}s] {kind_name} / {mode_name}: written, {} events alive at the end",
                stamp(),
                engine.live_events()
            );
        }
        overview.save(&out_dir.join(format!("{kind_name}-strips.png")));
    }
    println!("[{:>7.3}s] done: {}", stamp(), out_dir.display());
}
