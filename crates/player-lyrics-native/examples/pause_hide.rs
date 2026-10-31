//! Manual check of 「暫停時隱藏」: a floating window plays, pauses and plays again; screen-capture it in between.
//! `cargo run -p player-lyrics-native --example pause_hide`; phases (stdout): playing / paused / playing again.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    use player_lyrics_native::pause_hide::Activity;
    use player_lyrics_native::*;
    use std::sync::Arc;
    use std::time::Duration;
    use windows::Win32::UI::HiDpi::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    struct Log;
    impl Events for Log {
        fn lock_clicked(&self, _: &str) {}
        fn moved(&self, _: &str, _: i32, _: i32) {}
        fn has_translation(&self, _: &str, _: bool) {}
        fn close_requested(&self, _: &str) {}
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let r = NativeLyrics::start(Arc::new(Log)).unwrap();
    let lines = (0..200)
        .map(|i| LyricLine {
            start_ms: i as f64 * 2000.0,
            end_ms: None,
            text: format!("暫停時隱藏 測試 {i}"),
            translation: format!("translation {i}"),
            words: Vec::new(),
        })
        .collect();
    r.set_lyrics(Some(LyricsData {
        track_id: "t".into(),
        lines,
        offset_ms: None,
    }));
    let started = std::time::Instant::now();
    let sample = |playing: bool| PlaybackSample {
        track_id: Some("t".into()),
        state: if playing {
            PlayState::Playing
        } else {
            PlayState::Paused
        },
        position_ms: started.elapsed().as_secs_f64() * 1000.0,
        duration_ms: Some(400_000.0),
        activity: if playing {
            Activity::Playing
        } else {
            Activity::Paused
        },
    };
    let anim = std::env::args()
        .nth(1)
        .map_or("continuous".to_string(), |s| s);
    r.set_playback(sample(true));
    let floating = r.create("floating-lyrics", Kind::Floating, None).unwrap();
    r.set_look(
        "floating-lyrics",
        Some(Look {
            align: Align::Center,
            font_size_px: 28.0,
            translation_scale_percent: 80.0,
            color: [255, 255, 0],
            effect: TextEffect::Shadow,
            show_translation: true,
            main_opacity_percent: 100.0,
            secondary_opacity_percent: 50.0,
            font_weight: 500,
            font_family: std::env::var("MOE_DEMO_FONT").ok(),
            animation: Animation::parse(&anim),
            hide_when_paused: true,
        }),
    );
    unsafe {
        let _ = SetWindowPos(
            windows::Win32::Foundation::HWND(floating as *mut _),
            Some(HWND_TOPMOST),
            std::env::var("MOE_DEMO_X")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(200),
            std::env::var("MOE_DEMO_Y")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(300),
            1800,
            160,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    if std::env::var("MOE_DEMO_LOCKED").is_ok_and(|v| v == "1") {
        r.set_chrome(
            "floating-lyrics",
            Chrome {
                locked: true,
                unlock_tip: "u".into(),
                lock_tip: "l".into(),
            },
        );
        r.set_click_through("floating-lyrics", true);
    }
    let step = |name: &str| println!("phase {name} {}", started.elapsed().as_millis());
    // The main window samples about every 500 ms.
    let feed = |playing: bool, ms: u64| {
        for _ in 0..ms / 500 {
            r.set_playback(sample(playing));
            std::thread::sleep(Duration::from_millis(500));
        }
    };
    step("playing");
    feed(true, 3000);
    step("paused");
    feed(false, 3000);
    step("playing-again");
    feed(true, 4000);
    r.shutdown();
    std::thread::sleep(Duration::from_millis(300));
}
