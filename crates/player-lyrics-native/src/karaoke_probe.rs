//! Measures what the karaoke soft edge really draws (ADR 0041 D10): the line is rasterised in both colours as the
//! renderer does, shown through the production brush (`karaoke_blend`), read back with Windows.Graphics.Capture from
//! the visual (no window is created, nothing appears on screen) and compared, pixel by pixel, with
//! `accent x m + text x (1 - m)` computed from the two captured images and `rules::karaoke_accent_share`.
//!
//! Needs a desktop session with DWM and a GPU, so it is ignored by default:
//! `cargo test -p player-lyrics-native karaoke_soft_edge -- --ignored --nocapture`

use super::*;
use crate::karaoke_blend;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};

/// The pixels (BGRA, premultiplied) of `visual` as the compositor draws it.
fn capture(gfx: &Gfx, visual: &Visual) -> Result<(usize, usize, Vec<[u8; 4]>)> {
    unsafe {
        let item = GraphicsCaptureItem::CreateFromVisual(visual)?;
        let dxgi: IDXGIDevice = gfx.d3d.cast()?;
        let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            1,
            item.Size()?,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.StartCapture()?;
        let started = Instant::now();
        let frame = loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if let Ok(frame) = pool.TryGetNextFrame() {
                break frame;
            }
            if started.elapsed() > Duration::from_secs(5) {
                return Err(windows::core::Error::new(E_FAIL, "no captured frame"));
            }
            let _ = DwmFlush();
        };
        let texture: ID3D11Texture2D = frame
            .Surface()?
            .cast::<IDirect3DDxgiInterfaceAccess>()?
            .GetInterface()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging = None;
        gfx.d3d.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        let context = gfx.d3d.GetImmediateContext()?;
        context.CopyResource(&staging, &texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let (w, h) = (desc.Width as usize, desc.Height as usize);
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = std::slice::from_raw_parts(
                (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                w * 4,
            );
            pixels.extend(row.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]));
        }
        context.Unmap(&staging, 0);
        session.Close()?;
        pool.Close()?;
        Ok((w, h, pixels))
    }
}

#[test]
#[ignore = "needs a desktop session (DWM, GPU): run with --ignored"]
fn karaoke_soft_edge_is_a_true_cross_fade() {
    let _queue = create_dispatcher_queue().unwrap();
    let gfx = create_gfx().unwrap();
    let font = 40.0f32;
    let text = "逐字歌詞 Karaoke かな";
    for effect in [
        rules::TextEffect::Shadow,
        rules::TextEffect::Stroke,
        rules::TextEffect::None,
    ] {
        let style = TextStyle {
            color: [255, 255, 255],
            effect,
            line_height: 1.4,
            effect_from: [255, 255, 255],
            weight: 500,
            family: 0,
        };
        let rows = [(text, font, 500u16)];
        let white = rasterise(&gfx, &RasterRequest { rows: &rows, style }).unwrap();
        let accent = rasterise(
            &gfx,
            &RasterRequest {
                rows: &rows,
                style: TextStyle {
                    color: [0xA9, 0xC3, 0xFE],
                    ..style
                },
            },
        )
        .unwrap();
        let half = rules::karaoke_edge_half_width(font as f64);
        let line = karaoke_line(&gfx, &accent.surface, &white.surface, half).unwrap();
        let width = white.surface.width as f64;
        let mut worst = 0u8;
        let mut worst_stacked = 0u8;
        let mut worst_over = 0u8;
        let mut alpha_gap = 0u8;
        let mut size = (0, 0);
        // The sprite on whole pixels and, as while a long line scrolls, between them.
        for dx in [0.0, 0.375] {
            let placed = |visual: Visual| {
                let host = gfx.compositor.CreateContainerVisual().unwrap();
                host.SetSize(Vector2 {
                    X: white.surface.width as f32 + 1.0,
                    Y: white.surface.height as f32,
                })
                .unwrap();
                set_offset(&visual, dx, 0.0).unwrap();
                host.Children().unwrap().InsertAtTop(&visual).unwrap();
                host.cast::<Visual>().unwrap()
            };
            let text_only = placed(sprite(&gfx, &white.surface).unwrap().cast().unwrap());
            let accent_only = placed(sprite(&gfx, &accent.surface).unwrap().cast().unwrap());
            let (_, _, w_px) = capture(&gfx, &text_only).expect("capture of the text-colour image");
            let (aw, ah, a_px) = capture(&gfx, &accent_only).unwrap();
            size = (aw, ah);
            assert!(
                a_px.iter().any(|p| p[3] == 255) && w_px != a_px,
                "the captures hold the two line images"
            );
            // How far the two images' alpha differs (DirectWrite's contrast depends on the text colour).
            alpha_gap = a_px
                .iter()
                .zip(&w_px)
                .map(|(a, w)| a[3].abs_diff(w[3]))
                .fold(alpha_gap, u8::max);
            let visual = placed(line.visual.cast().unwrap());
            for edge in [
                None,
                // Where the band's centre rests at the first word's start and from the last word's end on
                // (`word_edge_at`: half the band past the line's ends), and inside the line.
                Some(white.margin as f64 - half),
                Some(white.margin as f64),
                Some(width * 0.37 + 0.375),
                Some(width / 2.0),
                Some(width - white.margin as f64),
                Some(width - white.margin as f64 + half),
            ] {
                karaoke_blend::set_share_edge(&line.share, drawn_edge(edge, half)).unwrap();
                let (bw, bh, b_px) = capture(&gfx, &visual).unwrap();
                assert_eq!((bw, bh), (aw, ah));
                for (i, got) in b_px.iter().enumerate() {
                    let x = (i % bw) as f64 + 0.5 - dx;
                    let m = rules::karaoke_accent_share(x, edge, half);
                    let alpha = f64::from(w_px[i][3]) / 255.0;
                    for c in 0..4 {
                        let (a, w) = (f64::from(a_px[i][c]), f64::from(w_px[i][c]));
                        let want = a * m + w * (1.0 - m);
                        worst = worst.max((f64::from(got[c]) - want).abs().ceil() as u8);
                        // What two stacked sprites would have drawn: complementary masks, and the accent one
                        // masked over the whole text-colour one.
                        let stacked = a * m + w * (1.0 - m) * (1.0 - alpha * m);
                        worst_stacked = worst_stacked.max((stacked - want).abs().round() as u8);
                        let over = a * m + w * (1.0 - alpha * m);
                        worst_over = worst_over.max((over - want).abs().round() as u8);
                    }
                }
            }
            visual
                .cast::<ContainerVisual>()
                .unwrap()
                .Children()
                .unwrap()
                .RemoveAll()
                .unwrap();
        }
        let (aw, ah) = size;
        println!(
            "{effect:?}: {aw}x{ah}, alpha gap between the two images {alpha_gap}/255, soft edge worst error \
             {worst}/255 (complementary masks would be off by {worst_stacked}/255, accent over the whole line by \
             {worst_over}/255)"
        );
        assert!(
            worst <= 2,
            "{effect:?}: off by {worst}/255 from the cross-fade"
        );
    }
}

/// The same sprite where the renderer puts it: inside the edge-fade host (a `CompositionVisualSurface` painted
/// through a mask brush). Where the mask is opaque, left of the band is the accent image and right of it the
/// text-colour one.
#[test]
#[ignore = "needs a desktop session (DWM, GPU): run with --ignored"]
fn karaoke_soft_edge_draws_inside_the_fade_host() {
    let _queue = create_dispatcher_queue().unwrap();
    let gfx = create_gfx().unwrap();
    let font = 40.0f32;
    let style = TextStyle {
        color: [255, 255, 255],
        effect: rules::TextEffect::Shadow,
        line_height: 1.4,
        effect_from: [255, 255, 255],
        weight: 500,
        family: 0,
    };
    let rows = [("逐字歌詞 Karaoke かな", font, 500u16)];
    let white = rasterise(&gfx, &RasterRequest { rows: &rows, style }).unwrap();
    let accent_style = TextStyle {
        color: [0xA9, 0xC3, 0xFE],
        ..style
    };
    let accent = rasterise(
        &gfx,
        &RasterRequest {
            rows: &rows,
            style: accent_style,
        },
    )
    .unwrap();
    let (w, h) = (white.surface.width as f64, white.surface.height as f64);
    let area = Area {
        left: 0.0,
        top: 0.0,
        width: w,
        height: h,
    };
    let hosted = |visual: Visual| {
        let (content, shown) = build_fade_host(&gfx, area, w, h, Mask::Edge).unwrap();
        content.Children().unwrap().InsertAtTop(&visual).unwrap();
        capture(&gfx, &shown.cast().unwrap()).unwrap()
    };
    let (_, _, w_px) = hosted(sprite(&gfx, &white.surface).unwrap().cast().unwrap());
    let (_, _, a_px) = hosted(sprite(&gfx, &accent.surface).unwrap().cast().unwrap());
    let half = rules::karaoke_edge_half_width(font as f64);
    let line = karaoke_line(&gfx, &accent.surface, &white.surface, half).unwrap();
    let edge = (w / 2.0).round();
    karaoke_blend::set_share_edge(&line.share, edge).unwrap();
    let (bw, _, b_px) = hosted(line.visual.cast().unwrap());
    assert!(w_px != a_px && a_px.iter().any(|p| p[3] == 255));
    let mut worst = 0u8;
    for (i, got) in b_px.iter().enumerate() {
        let x = (i % bw) as f64 + 0.5;
        let m = rules::karaoke_accent_share(x, Some(edge), half);
        for c in 0..4 {
            let want = f64::from(a_px[i][c]) * m + f64::from(w_px[i][c]) * (1.0 - m);
            worst = worst.max((f64::from(got[c]) - want).abs().ceil() as u8);
        }
    }
    println!("inside the fade host: worst error {worst}/255");
    assert!(worst <= 2, "off by {worst}/255 inside the fade host");
}

/// The band comes in and goes out completely (ADR 0041 D10): at the first word's start no pixel of the line's words
/// has accent, from the last word's end on all of them have; before the start the brush is left of the surface.
/// Pure: the offset `WordEdge` writes, without a compositor.
#[test]
fn karaoke_band_enters_and_leaves_the_line_completely() {
    let (margin, half) = (6.0, rules::karaoke_edge_half_width(40.0));
    let spans = [(margin, margin + 80.0), (margin + 90.0, margin + 200.0)];
    let glide = rules::karaoke_glide(&spans, &[(0.0, 0.5), (0.5, 1.0)]);
    let share = |t: f64, x: f64| {
        let at = word_edge_at(&glide, t, half);
        rules::karaoke_accent_share(x, Some(at), half)
    };
    for x in [
        margin,
        margin + 0.5,
        margin + 40.0,
        margin + 199.5,
        margin + 200.0,
    ] {
        assert_eq!(share(-0.1, x), 0.0, "before the start at {x}");
        assert_eq!(share(0.0, x), 0.0, "at the first word's start at {x}");
        assert_eq!(share(1.0, x), 1.0, "at the last word's end at {x}");
        assert_eq!(share(30.0, x), 1.0, "after the last word at {x}");
    }
    assert_eq!(word_edge_at(&glide, 0.0, half), margin - half);
    assert!((word_edge_at(&glide, 1.0, half) - (margin + 200.0 + half)).abs() < 1e-9);
    // Without a band (a hard edge) the glide's own edge.
    assert_eq!(word_edge_at(&glide, 0.0, 0.0), margin);
}
