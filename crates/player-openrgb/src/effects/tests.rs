use super::*;
use crate::protocol::{Matrix, ZONE_TYPE_LINEAR, ZONE_TYPE_MATRIX, ZONE_TYPE_SINGLE};
use player_visualizer::onset::{DrumFrame, GroupBeat};

const MOVING: [EffectKind; 3] = [EffectKind::Flow, EffectKind::Pulse, EffectKind::Comet];
const MODES: [ColorMode; 3] = [ColorMode::Accent, ColorMode::Palette, ColorMode::Rainbow];
const ACCENT: (u8, u8, u8) = (40, 80, 255);
const SECONDARY: (u8, u8, u8) = (255, 120, 20);

fn palette() -> Palette {
    Palette {
        mode: ColorMode::Accent,
        accent: Rgb::from_bytes(ACCENT.0, ACCENT.1, ACCENT.2),
        secondary: Rgb::from_bytes(SECONDARY.0, SECONDARY.1, SECONDARY.2),
        brightness: 1.0,
    }
}

/// The floor glow of the tests' pictures: the default dimmest brightness ([`EffectTuning::glow_min`]).
const GLOW: f32 = EffectTuning::DEFAULT.glow_min;

/// `tuning` without the floor glow, so a picture is only what the layers add.
fn unlit(tuning: EffectTuning) -> EffectTuning {
    EffectTuning {
        glow_min: 0.0,
        ..tuning
    }
}

fn config(kind: EffectKind, color_mode: ColorMode) -> EffectConfig {
    EffectConfig {
        kind,
        color_mode,
        rhythm: 1.0,
        flow_speed: 0.5,
        parts: PerformanceParts::ALL,
    }
}

fn zone(zone_type: i32, leds: u32, matrix: Option<Matrix>) -> Zone {
    Zone {
        name: "z".into(),
        zone_type,
        leds_min: leds,
        leds_max: leds,
        leds_count: leds,
        matrix,
        flags: 0,
    }
}

fn strip(leds: u32) -> Zone {
    zone(ZONE_TYPE_LINEAR, leds, None)
}

fn single() -> Zone {
    zone(ZONE_TYPE_SINGLE, 1, None)
}

/// `width`×`height`, every cell an LED, numbered row by row.
fn full_matrix(width: u32, height: u32) -> Zone {
    let matrix = Matrix {
        height,
        width,
        map: (0..width * height).collect(),
    };
    zone(ZONE_TYPE_MATRIX, width * height, Some(matrix))
}

fn device(zones: Vec<Zone>) -> Device {
    Device {
        device_type: 0,
        name: "d".into(),
        vendor: String::new(),
        description: String::new(),
        version: String::new(),
        serial: String::new(),
        location: String::new(),
        active_mode: 0,
        modes: Vec::new(),
        led_count: zones.iter().map(|z| z.leds_count as usize).sum(),
        zones,
        colors: Vec::new(),
        flags: 0,
    }
}

fn onset(strength: f32) -> GroupBeat {
    GroupBeat {
        onset: true,
        strength,
        energy: 0.5,
    }
}

fn beat(low: bool, mid: bool, high: bool) -> BeatFrame {
    let group = |on: bool| if on { onset(1.0) } else { GroupBeat::default() };
    BeatFrame {
        low: group(low),
        mid: group(mid),
        high: group(high),
    }
}

const QUIET: BeatFrame = BeatFrame {
    low: GroupBeat {
        onset: false,
        strength: 0.0,
        energy: 0.0,
    },
    mid: GroupBeat {
        onset: false,
        strength: 0.0,
        energy: 0.0,
    },
    high: GroupBeat {
        onset: false,
        strength: 0.0,
        energy: 0.0,
    },
};

fn level(bands: &[f32; 48]) -> Spectrum<'_> {
    Spectrum {
        bands,
        mean: bands.iter().sum::<f32>() / 48.0,
        bass: 0.0,
    }
}

fn channels(color: u32) -> [i32; 3] {
    [
        (color & 0xFF) as i32,
        ((color >> 8) & 0xFF) as i32,
        ((color >> 16) & 0xFF) as i32,
    ]
}

fn brightness(color: u32) -> i32 {
    channels(color).iter().sum()
}

/// Whether `a` and `b` differ by at most `tolerance` in every channel.
fn near(a: u32, b: u32, tolerance: i32) -> bool {
    channels(a)
        .iter()
        .zip(channels(b))
        .all(|(&a, b)| (a - b).abs() <= tolerance)
}

/// 表演 on a single light without hits: the floor glow in the colour of the canvas centre (the accent; the rainbow
/// hue at the centre, which drifts; in the palette the base's blend at the centre, which flows by).
fn performance_single_floor(engine: &EffectEngine, mode: ColorMode) -> u32 {
    let color = match mode {
        ColorMode::Rainbow => {
            Rgb::hue(engine.drift as f32 + EffectTuning::DEFAULT.rainbow_span_deg * 0.5)
        }
        // The centre sits at `-base_phase` on the base wave.
        ColorMode::Palette => centre_palette(engine.base_phase),
        _ => palette().accent,
    };
    color.scale(GLOW).packed()
}

/// The palette's base colour at the wave coordinate `p`: the accent at even crests, the secondary colour at odd ones,
/// an even blend in the troughs.
fn palette_at(p: f32) -> Rgb {
    let mix = 0.5 - 0.5 * (std::f32::consts::PI * p).cos();
    palette().accent.mix(palette().secondary, mix)
}

/// The palette's base colour at the canvas centre for the flow phase `phase` (which sits at `-phase` on the wave),
/// wrapped as the painter wraps it so the expectation is exact.
fn centre_palette(phase: f64) -> Rgb {
    palette_at(-(phase.rem_euclid(2.0) as f32))
}

fn draw(engine: &EffectEngine, zone: &Zone, config: &EffectConfig, reversed: bool) -> Vec<u32> {
    let mut out = vec![0u32; zone.leds_count as usize];
    engine.render_zone(
        zone,
        &palette(),
        config,
        &EffectTuning::DEFAULT,
        reversed,
        1.0,
        &mut out,
    );
    out
}

/// A scripted piece of music at `fps`: a low onset every half second, a high onset a sixth of a second after each,
/// a mid onset every second from one third, and a loudness that changes slowly. `beats` off gives the same music
/// without onsets. Calls `see` after every frame with the frame's number.
fn play(
    engine: &mut EffectEngine,
    config: &EffectConfig,
    fps: usize,
    frames: usize,
    beats: bool,
    mut see: impl FnMut(&EffectEngine, usize),
) {
    assert_eq!(fps % 6, 0);
    let dt = 1.0 / fps as f32;
    for frame in 0..frames {
        let t = frame as f32 / fps as f32;
        let bands = [0.2 + 0.15 * (t * 1.3).sin(); 48];
        let low = frame % (fps / 2) == 0;
        let high = frame % (fps / 2) == fps / 6;
        let mid = frame % fps == fps / 3;
        let frame_beat = if beats { beat(low, mid, high) } else { QUIET };
        engine.advance(
            dt,
            &level(&bands),
            &frame_beat,
            config,
            &EffectTuning::DEFAULT,
        );
        see(engine, frame);
    }
}

#[test]
fn tuning_fields_are_reached_by_name() {
    let mut tuning = EffectTuning::default();
    assert_eq!(tuning, EffectTuning::DEFAULT);
    assert_eq!(EffectTuning::fields().len(), EffectTuning::FIELDS.len());
    assert!(EffectTuning::FIELDS.len() > 30);
    for (i, field) in EffectTuning::FIELDS.iter().enumerate() {
        assert_eq!(
            tuning.get(field.name),
            Some(field.default),
            "{}",
            field.name
        );
        assert!(field.default.is_finite());
        assert!(
            EffectTuning::FIELDS[..i]
                .iter()
                .all(|other| other.name != field.name),
            "{} twice",
            field.name
        );
        assert!(tuning.set(field.name, 0.25));
        assert_eq!(tuning.get(field.name), Some(0.25));
    }
    assert!(tuning.set("pulse_speed", 3.0));
    assert_eq!(tuning.pulse_speed, 3.0);
    assert!(!tuning.set("pulse_speed", f32::NAN));
    assert!(!tuning.set("pulse_speed", f32::INFINITY));
    assert_eq!(tuning.pulse_speed, 3.0);
    assert!(!tuning.set("no_such_field", 1.0));
    assert_eq!(tuning.get("no_such_field"), None);
}

#[test]
fn the_same_inputs_give_the_same_frames() {
    let zones = [strip(20), single(), full_matrix(21, 6)];
    for kind in EffectKind::ALL {
        for mode in MODES {
            let config = config(kind, mode);
            let run = || {
                let mut frames = Vec::new();
                let mut engine = EffectEngine::new();
                play(&mut engine, &config, 60, 150, true, |engine, _| {
                    for zone in &zones {
                        frames.push(draw(engine, zone, &config, false));
                    }
                });
                frames
            };
            assert_eq!(run(), run(), "{kind:?} {mode:?}");
        }
    }
}

#[test]
fn the_picture_does_not_depend_on_the_frame_rate() {
    let zones = [strip(20), strip(12), single(), full_matrix(21, 6)];
    for kind in MOVING {
        for mode in [ColorMode::Accent, ColorMode::Palette, ColorMode::Rainbow] {
            let config = config(kind, mode);
            // The pictures every sixth of a second for three seconds.
            let colors = palette();
            let shots = |fps: usize| {
                let mut shots = Vec::new();
                let mut engine = EffectEngine::new();
                play(&mut engine, &config, fps, fps * 3, true, |engine, frame| {
                    if frame % (fps / 6) == 0 {
                        for zone in &zones {
                            let mut out = vec![0u32; zone.leds_count as usize];
                            engine.render_zone(
                                zone,
                                &colors,
                                &config,
                                &EffectTuning::DEFAULT,
                                false,
                                1.0,
                                &mut out,
                            );
                            shots.push(out);
                        }
                    }
                });
                shots
            };
            let reference = shots(60);
            for fps in [30, 144] {
                let other = shots(fps);
                assert_eq!(other.len(), reference.len());
                let mut worst = 0;
                for (a, b) in reference.iter().zip(&other) {
                    for (&a, &b) in a.iter().zip(b) {
                        for (a, b) in channels(a).into_iter().zip(channels(b)) {
                            worst = worst.max((a - b).abs());
                        }
                    }
                }
                // The loudness a frame sees depends on when it samples the music, so the flow phase differs a
                // little between frame rates; the rainbow spans the whole hue wheel across one long-axis length,
                // which turns that phase difference into the largest colour difference (流光 in the rainbow).
                assert!(
                    worst <= 12,
                    "{kind:?} {mode:?} at {fps} fps differs by {worst}/255"
                );
            }
        }
    }
}

#[test]
fn reversing_mirrors_flow_and_comet_but_not_pulse() {
    for mode in MODES {
        for kind in MOVING {
            let config = config(kind, mode);
            let mut engine = EffectEngine::new();
            let mut asymmetric = false;
            play(&mut engine, &config, 60, 120, true, |engine, _| {
                let forward = draw(engine, &strip(20), &config, false);
                let backward = draw(engine, &strip(20), &config, true);
                let mirrored: Vec<u32> = forward.iter().rev().copied().collect();
                if kind == EffectKind::Pulse {
                    assert_eq!(backward, forward, "{mode:?}: pulse is not reversed");
                    assert_eq!(mirrored, forward, "{mode:?}: pulse is symmetric");
                } else {
                    assert_eq!(backward, mirrored, "{kind:?} {mode:?}");
                    asymmetric |= mirrored != forward;
                }
            });
            assert!(asymmetric || kind == EffectKind::Pulse, "{kind:?} {mode:?}");
        }
    }
    // A comet starts at the first LED, reversed at the last.
    let config = config(EffectKind::Comet, ColorMode::Accent);
    let mut engine = EffectEngine::new();
    let bands = [0.0f32; 48];
    engine.advance(
        0.0,
        &level(&bands),
        &beat(true, false, false),
        &config,
        &EffectTuning::DEFAULT,
    );
    let forward = draw(&engine, &strip(20), &config, false);
    let backward = draw(&engine, &strip(20), &config, true);
    assert!(brightness(forward[0]) > brightness(forward[19]) + 300);
    assert!(brightness(backward[19]) > brightness(backward[0]) + 300);
}

#[test]
fn a_single_light_lights_on_the_frame_of_the_onset() {
    let bands = [0.2f32; 48];
    let cases = [
        (EffectKind::Flow, beat(true, false, false)),
        (EffectKind::Flow, beat(false, false, true)),
        (EffectKind::Pulse, beat(true, false, false)),
        (EffectKind::Pulse, beat(false, true, false)),
        (EffectKind::Pulse, beat(false, false, true)),
        (EffectKind::Comet, beat(true, false, false)),
        (EffectKind::Comet, beat(false, false, true)),
    ];
    for (kind, onset_frame) in cases {
        for mode in MODES {
            let config = config(kind, mode);
            let tuning = EffectTuning::DEFAULT;
            let dt = 1.0 / 60.0;
            // Two engines hear the same music; only one gets the onset on frame 30.
            let mut with = EffectEngine::new();
            let mut without = EffectEngine::new();
            let mut gains = Vec::new();
            for frame in 0..60 {
                let frame_beat = if frame == 30 { onset_frame } else { QUIET };
                with.advance(dt, &level(&bands), &frame_beat, &config, &tuning);
                without.advance(dt, &level(&bands), &QUIET, &config, &tuning);
                let lit = brightness(draw(&with, &single(), &config, false)[0]);
                let plain = brightness(draw(&without, &single(), &config, false)[0]);
                gains.push(lit - plain);
            }
            assert!(
                gains[..30].iter().all(|&gain| gain == 0),
                "{kind:?} {mode:?}"
            );
            assert!(
                gains[30] >= 60,
                "{kind:?} {mode:?}: +{} on the onset",
                gains[30]
            );
            // The light is brightest on the onset frame and fades from there (the flow's own colour changes a
            // little under it, and each of the three channels rounds on its own: a step each at most).
            assert!(
                gains[30..].windows(2).all(|pair| pair[1] <= pair[0] + 3),
                "{kind:?} {mode:?}: {:?}",
                &gains[30..]
            );
            assert!(gains[59] < gains[30] / 2, "{kind:?} {mode:?}");
        }
    }
}

#[test]
fn beats_only_add_light() {
    let zones = [strip(20), strip(7), single(), full_matrix(21, 6)];
    for kind in MOVING {
        for mode in MODES {
            for rhythm in [0.3, 1.0] {
                let config = EffectConfig {
                    rhythm,
                    ..config(kind, mode)
                };
                let mut plain = Vec::new();
                let mut engine = EffectEngine::new();
                play(&mut engine, &config, 60, 180, false, |engine, _| {
                    for zone in &zones {
                        plain.push(draw(engine, zone, &config, false));
                    }
                });
                let mut lit = Vec::new();
                let mut engine = EffectEngine::new();
                play(&mut engine, &config, 60, 180, true, |engine, _| {
                    for zone in &zones {
                        lit.push(draw(engine, zone, &config, false));
                    }
                });
                let mut brighter = false;
                for (plain, lit) in plain.iter().zip(&lit) {
                    for (&plain, &lit) in plain.iter().zip(lit) {
                        for (plain, lit) in channels(plain).into_iter().zip(channels(lit)) {
                            assert!(lit >= plain, "{kind:?} {mode:?}: a beat darkened a channel");
                            brighter |= lit > plain;
                        }
                    }
                }
                assert!(brighter, "{kind:?} {mode:?}: the beats show");
                // The floor glow is the darkest any LED gets (blue is the accent's strongest channel).
                let floor = channels(palette().accent.scale(GLOW).packed())[2];
                assert!(lit
                    .iter()
                    .flatten()
                    .all(|&color| channels(color)[2] >= floor - 1 || mode != ColorMode::Accent));
            }
        }
    }
}

#[test]
fn rhythm_zero_ignores_beats_but_still_flows() {
    for kind in MOVING {
        for mode in MODES {
            let config = EffectConfig {
                rhythm: 0.0,
                ..config(kind, mode)
            };
            let record = |beats: bool| {
                let mut frames = Vec::new();
                let mut engine = EffectEngine::new();
                play(&mut engine, &config, 60, 120, beats, |engine, _| {
                    frames.push(draw(engine, &strip(20), &config, false));
                    frames.push(draw(engine, &full_matrix(21, 6), &config, false));
                });
                frames
            };
            let with = record(true);
            assert_eq!(with, record(false), "{kind:?} {mode:?}");
            assert_ne!(with[0], with[118], "{kind:?} {mode:?}: it still flows");
        }
    }
}

#[test]
fn silence_still_flows_and_loudness_flows_faster() {
    let silent = [0.0f32; 48];
    let loud = [0.5f32; 48];
    let tuning = EffectTuning::DEFAULT;
    let colors = palette();
    for kind in MOVING {
        for mode in MODES {
            let config = config(kind, mode);
            let mut quiet_engine = EffectEngine::new();
            let mut loud_engine = EffectEngine::new();
            let mut quiet_pictures = Vec::new();
            let mut loud_pictures = Vec::new();
            for frame in 0..=120 {
                quiet_engine.advance(1.0 / 60.0, &level(&silent), &QUIET, &config, &tuning);
                loud_engine.advance(1.0 / 60.0, &level(&loud), &QUIET, &config, &tuning);
                if frame % 30 != 0 {
                    continue;
                }
                let quiet = draw(&quiet_engine, &strip(20), &config, false);
                // Silence is the floor glow alone: every LED the colour of its own place at the dimmest brightness
                // (so in the accent mode the whole strip is evenly lit).
                let painter = Painter::new(&quiet_engine, &colors, &config, &tuning, false, 1.0);
                for (i, &color) in quiet.iter().enumerate() {
                    let u = i as f32 / 19.0;
                    let place = match kind {
                        EffectKind::Pulse => ((u - 0.5) * (u - 0.5)).sqrt(),
                        _ => u - 0.5,
                    };
                    assert_eq!(
                        color,
                        painter.flow(place).2.scale(GLOW).packed(),
                        "{kind:?} {mode:?} LED {i}: silence is the floor glow alone"
                    );
                }
                quiet_pictures.push(quiet);
                loud_pictures.push(draw(&loud_engine, &strip(20), &config, false));
            }
            assert!(quiet_engine.phase > 0.1, "{kind:?} {mode:?}");
            assert!(
                loud_engine.phase > quiet_engine.phase * 3.0,
                "{kind:?} {mode:?}"
            );
            // With music the waves rise from the floor glow and move.
            for pair in loud_pictures.windows(2) {
                let moved = pair[0]
                    .iter()
                    .zip(&pair[1])
                    .any(|(&a, &b)| (brightness(a) - brightness(b)).abs() >= 4);
                assert!(moved, "{kind:?} {mode:?}: the loud picture moves");
            }
            // In silence the colours keep flowing where the mode has more than one; it is never dark.
            if mode != ColorMode::Accent {
                for pair in quiet_pictures.windows(2) {
                    assert_ne!(
                        pair[0], pair[1],
                        "{kind:?} {mode:?}: the silent colours flow"
                    );
                }
            }
            assert!(quiet_pictures
                .iter()
                .flatten()
                .all(|&color| brightness(color) > 0));
        }
    }
    // The slowest setting of the speed still moves.
    let config = EffectConfig {
        flow_speed: 0.0,
        ..config(EffectKind::Flow, ColorMode::Accent)
    };
    let mut engine = EffectEngine::new();
    for _ in 0..60 {
        engine.advance(1.0 / 60.0, &level(&silent), &QUIET, &config, &tuning);
    }
    assert!(engine.phase > 0.0);
}

#[test]
fn the_event_pool_never_overflows_or_allocates() {
    let bands = [0.3f32; 48];
    // Every hit lights single lights too (a budget no song reaches), so the newest one shows there.
    let tuning = EffectTuning {
        performance_single_hits_per_minute: 1e9,
        ..EffectTuning::DEFAULT
    };
    let zones = [strip(20), single(), full_matrix(21, 6)];
    for kind in EffectKind::ALL {
        let config = config(kind, ColorMode::Palette);
        let mut engine = EffectEngine::new();
        engine.advance(0.001, &level(&bands), &QUIET, &config, &tuning);
        let buffer = (engine.bands.as_ptr(), engine.bands.capacity());
        let mut most = 0;
        // An onset of every group on every frame at 1000 frames per second.
        for frame in 0..3000 {
            engine.advance(
                0.001,
                &level(&bands),
                &beat(true, true, true),
                &config,
                &tuning,
            );
            most = most.max(engine.live_events());
            assert!(engine.live_events() <= EVENT_CAPACITY);
            if frame % 500 == 0 {
                for zone in &zones {
                    draw(&engine, zone, &config, false);
                }
                // The newest onset is still shown although the pool is full.
                let lit = brightness(draw(&engine, &single(), &config, false)[0]);
                assert!(lit > 100 || kind == EffectKind::Spectrum, "{kind:?}");
            }
        }
        match kind {
            EffectKind::Performance | EffectKind::Pulse | EffectKind::Comet => {
                assert_eq!(most, EVENT_CAPACITY, "{kind:?}")
            }
            _ => assert_eq!(most, 0, "{kind:?}"),
        }
        assert_eq!(
            (engine.bands.as_ptr(), engine.bands.capacity()),
            buffer,
            "{kind:?}: the band buffer was not reallocated"
        );
        // Without onsets every event ends.
        for _ in 0..200 {
            engine.advance(0.25, &level(&bands), &QUIET, &config, &tuning);
        }
        assert_eq!(engine.live_events(), 0, "{kind:?}");
    }
}

#[test]
fn odd_time_steps_and_a_changed_effect_are_safe() {
    let bands = [0.3f32; 48];
    let tuning = EffectTuning::DEFAULT;
    let pulse = config(EffectKind::Pulse, ColorMode::Accent);
    let mut engine = EffectEngine::new();
    for dt in [f32::NAN, f32::INFINITY, -1.0, 0.0, 1e9] {
        engine.advance(
            dt,
            &level(&bands),
            &beat(true, false, false),
            &pulse,
            &tuning,
        );
        assert!(engine.time().is_finite() && engine.phase.is_finite());
        draw(&engine, &strip(20), &pulse, false);
    }
    // Only the last step moved the clock, by the longest step.
    assert!((engine.time() - f64::from(MAX_STEP_SECONDS)).abs() < 1e-6);
    assert!(engine.live_events() > 0);
    // Another effect drops the events of the old one.
    let comet = config(EffectKind::Comet, ColorMode::Accent);
    engine.advance(0.01, &level(&bands), &QUIET, &comet, &tuning);
    assert_eq!(engine.live_events(), 0);
    engine.reset();
    assert_eq!(engine.time(), 0.0);
    // Out-of-range settings are clamped, an empty spectrum and an empty zone draw nothing wrong.
    let wild = EffectConfig {
        rhythm: f32::NAN,
        flow_speed: 9.0,
        ..pulse
    };
    let empty = Spectrum {
        bands: &[],
        mean: f32::NAN,
        bass: 0.0,
    };
    engine.advance(0.01, &empty, &beat(true, true, true), &wild, &tuning);
    assert!(engine.loudness().is_finite());
    draw(&engine, &strip(0), &wild, false);
    draw(&engine, &strip(1), &wild, false);
    draw(&engine, &strip(2), &wild, true);
}

#[test]
fn a_matrix_lights_only_the_cells_its_map_names() {
    // 4 columns × 3 rows; two cells have no LED, one names an LED the zone does not have, LED 9 is in no cell.
    let matrix = Matrix {
        height: 3,
        width: 4,
        map: vec![0, MATRIX_NO_LED, 1, 2, 3, 4, 5, 6, 7, 8, MATRIX_NO_LED, 99],
    };
    let zone = zone(ZONE_TYPE_MATRIX, 10, Some(matrix));
    // The floor at the centre: the base's palette blend there (表演's base wave, the others' flow).
    for kind in MOVING {
        let config = config(kind, ColorMode::Palette);
        let mut engine = EffectEngine::new();
        play(&mut engine, &config, 60, 90, true, |engine, _| {
            let out = draw(engine, &zone, &config, false);
            assert_eq!(out.len(), 10);
            let phase = match kind {
                EffectKind::Performance => engine.base_phase,
                _ => engine.phase,
            };
            let floor = centre_palette(phase).scale(GLOW).packed();
            assert!(
                near(out[9], floor, 0),
                "{kind:?}: an LED without a cell keeps the floor {:?} vs {:?}",
                channels(out[9]),
                channels(floor)
            );
        });
    }
    // A zone that claims a matrix but has no map is drawn as a strip.
    let unmapped = zone_without_map();
    let config = config(EffectKind::Flow, ColorMode::Accent);
    let mut engine = EffectEngine::new();
    play(&mut engine, &config, 60, 30, true, |_, _| {});
    assert_eq!(
        draw(&engine, &unmapped, &config, false),
        draw(&engine, &strip(8), &config, false)
    );
}

fn zone_without_map() -> Zone {
    zone(ZONE_TYPE_MATRIX, 8, None)
}

#[test]
fn every_effect_is_two_dimensional_on_a_matrix() {
    let (width, height) = (21usize, 6usize);
    let keys = full_matrix(width as u32, height as u32);
    let at = |out: &[u32], x: usize, y: usize| out[y * width + x];
    let bands = [0.3f32; 48];
    let tuning = EffectTuning::DEFAULT;

    // 流光: slanted waves — the rows are shifted against each other.
    let flow = config(EffectKind::Flow, ColorMode::Accent);
    let mut engine = EffectEngine::new();
    engine.advance(0.3, &level(&bands), &QUIET, &flow, &tuning);
    let out = draw(&engine, &keys, &flow, false);
    let row = |y: usize| -> Vec<u32> { (0..width).map(|x| at(&out, x, y)).collect() };
    assert_ne!(row(0), row(5));
    // The middle rows of a strip-like canvas agree with a strip only on the long axis: a 21×1 strip is the row v = 0,
    // which lies between rows 2 and 3.
    let line = draw(&engine, &strip(21), &flow, false);
    for (x, &led) in line.iter().enumerate() {
        let between = [at(&out, x, 2), at(&out, x, 3)].map(brightness);
        let lo = between[0].min(between[1]) - 3;
        let hi = between[0].max(between[1]) + 3;
        assert!((lo..=hi).contains(&brightness(led)), "column {x}");
    }

    // 脈衝: a ring around the centre — symmetric left/right and up/down, and after a while brighter away from the
    // centre than at it.
    let pulse = config(EffectKind::Pulse, ColorMode::Accent);
    let mut engine = EffectEngine::new();
    engine.advance(
        0.0,
        &level(&bands),
        &beat(true, false, false),
        &pulse,
        &tuning,
    );
    let start = draw(&engine, &keys, &pulse, false);
    assert!(brightness(at(&start, 10, 2)) > brightness(at(&start, 0, 2)) + 200);
    engine.advance(0.2, &level(&bands), &QUIET, &pulse, &tuning);
    let later = draw(&engine, &keys, &pulse, false);
    for y in 0..height {
        for x in 0..width {
            assert_eq!(at(&later, x, y), at(&later, width - 1 - x, y));
            assert_eq!(at(&later, x, y), at(&later, x, height - 1 - y));
        }
    }
    let ring = (0..width)
        .max_by_key(|&x| brightness(at(&later, x, 2)))
        .unwrap();
    assert!(ring.abs_diff(10) >= 3, "the ring left the centre: {ring}");
    // A circle: the ring's distance is the same along the row and across it. On column 10 the ring is 4+ cells away,
    // further than the canvas is tall, so the whole column is inside the ring (trail), all equally bright rows apart.
    assert!(brightness(at(&later, ring, 2)) > brightness(at(&later, 10, 2)));

    // 流星: one low onset launches comets on `comet_lanes` different rows; the other rows stay as they were.
    let comet = config(EffectKind::Comet, ColorMode::Accent);
    let mut engine = EffectEngine::new();
    engine.advance(0.0, &level(&bands), &QUIET, &comet, &tuning);
    let before = draw(&engine, &keys, &comet, false);
    engine.advance(
        0.0,
        &level(&bands),
        &beat(true, false, false),
        &comet,
        &tuning,
    );
    engine.advance(0.25, &level(&bands), &QUIET, &comet, &tuning);
    let after = draw(&engine, &keys, &comet, false);
    // (The flow under the comets moved in that quarter second, so compare with a comet-less engine at the same time.)
    let mut plain = EffectEngine::new();
    plain.advance(0.0, &level(&bands), &QUIET, &comet, &tuning);
    plain.advance(0.0, &level(&bands), &QUIET, &comet, &tuning);
    plain.advance(0.25, &level(&bands), &QUIET, &comet, &tuning);
    let plain = draw(&plain, &keys, &comet, false);
    let lit_rows: Vec<usize> = (0..height)
        .filter(|&y| (0..width).any(|x| at(&after, x, y) != at(&plain, x, y)))
        .collect();
    assert_eq!(lit_rows.len(), tuning.comet_lanes as usize, "{lit_rows:?}");
    // They run at different speeds: the heads are in different columns.
    let heads: Vec<usize> = lit_rows
        .iter()
        .map(|&y| {
            (0..width)
                .max_by_key(|&x| brightness(at(&after, x, y)) - brightness(at(&plain, x, y)))
                .unwrap()
        })
        .collect();
    assert!(heads.iter().any(|&head| head != heads[0]), "{heads:?}");
    assert!(heads.iter().all(|&head| head > 0), "{heads:?}");
    assert_ne!(before, after);

    // A high onset lights a few sparkles: some cells, not all.
    let mut engine = EffectEngine::new();
    engine.advance(
        0.0,
        &level(&bands),
        &beat(false, false, true),
        &comet,
        &tuning,
    );
    let sparkles = draw(&engine, &keys, &comet, false);
    let mut plain = EffectEngine::new();
    plain.advance(0.0, &level(&bands), &QUIET, &comet, &tuning);
    let plain = draw(&plain, &keys, &comet, false);
    // (A sparkle's neighbours glow dimly; count the bright centres.)
    let lit = sparkles
        .iter()
        .zip(&plain)
        .filter(|(a, b)| brightness(**a) > brightness(**b) + 300)
        .count();
    assert!((1..=tuning.sparkle_max as usize).contains(&lit), "{lit}");

    // A tall matrix takes its long axis downward: a comet starts in the top row.
    let tall = full_matrix(3, 12);
    let mut engine = EffectEngine::new();
    engine.advance(
        0.0,
        &level(&bands),
        &beat(true, false, false),
        &comet,
        &tuning,
    );
    let out = draw(&engine, &tall, &comet, false);
    let top: i32 = (0..3).map(|x| brightness(out[x])).sum();
    let bottom: i32 = (0..3).map(|x| brightness(out[11 * 3 + x])).sum();
    assert!(top > bottom + 300);
}

#[test]
fn the_three_colour_modes_colour_the_onset_groups() {
    let bands = [0.0f32; 48];
    let tuning = EffectTuning::DEFAULT;
    let dark = unlit(tuning);
    // The colour a single light shows on the frame of an onset of one group, without any base light.
    let flash = |mode: ColorMode, onset_frame: BeatFrame, warm_up: f32| {
        let config = config(EffectKind::Pulse, mode);
        let still = EffectTuning {
            pulse_base: 0.0,
            pulse_base_depth: 0.0,
            ..dark
        };
        let mut engine = EffectEngine::new();
        engine.advance(0.0, &level(&bands), &QUIET, &config, &still);
        engine.advance(warm_up, &level(&bands), &onset_frame, &config, &still);
        let mut out = [0u32; 1];
        engine.render_zone(&single(), &palette(), &config, &still, false, 1.0, &mut out);
        channels(out[0])
    };
    let low = beat(true, false, false);
    let mid = beat(false, true, false);
    let high = beat(false, false, true);
    let accent = [ACCENT.0, ACCENT.1, ACCENT.2].map(i32::from);
    let secondary = [SECONDARY.0, SECONDARY.1, SECONDARY.2].map(i32::from);
    let scaled = |color: [i32; 3], k: f32| color.map(|c| (c as f32 * k).round() as i32);

    // Accent: every group is the accent, the higher groups with some white.
    assert_eq!(flash(ColorMode::Accent, low, 0.0), accent);
    let mid_accent = flash(ColorMode::Accent, mid, 0.0);
    let high_accent = flash(ColorMode::Accent, high, 0.0);
    assert!(mid_accent[0] > 0 && high_accent[0] > mid_accent[0]);
    // The hue stays the accent's: red < green < blue.
    assert!(high_accent[0] < high_accent[1] && high_accent[1] < high_accent[2]);

    // Palette: low the accent, high the secondary colour, mid between.
    assert_eq!(flash(ColorMode::Palette, low, 0.0), accent);
    assert_eq!(
        flash(ColorMode::Palette, high, 0.0),
        scaled(secondary, tuning.pulse_high)
    );
    let mid_palette = flash(ColorMode::Palette, mid, 0.0);
    assert!(mid_palette[0] > 0 && mid_palette[2] > 0);

    // Rainbow: the groups are a fixed hue step apart, and every hue drifts with time.
    let red = flash(ColorMode::Rainbow, low, 0.0);
    assert_eq!(red, [255, 0, 0]);
    let expect = Rgb::hue(tuning.rainbow_group_hue_deg * 2.0).scale(tuning.pulse_high);
    assert_eq!(
        flash(ColorMode::Rainbow, high, 0.0),
        channels(expect.packed())
    );
    let drifted = flash(ColorMode::Rainbow, low, 0.5);
    assert_eq!(
        drifted,
        channels(Rgb::hue(tuning.rainbow_drift_deg_per_s * 0.5).packed())
    );

    // The flow: the accent mode keeps the accent's hue everywhere; the palette shows both colours over time; the
    // rainbow shows different hues along a strip at one moment.
    let record = |mode: ColorMode| {
        let config = config(EffectKind::Flow, mode);
        let mut pixels = Vec::new();
        let mut engine = EffectEngine::new();
        play(&mut engine, &config, 60, 360, false, |engine, frame| {
            if frame % 20 == 0 {
                let mut out = [0u32; 20];
                engine.render_zone(&strip(20), &palette(), &config, &dark, false, 1.0, &mut out);
                pixels.push(out);
            }
        });
        pixels
    };
    for pixel in record(ColorMode::Accent).iter().flatten() {
        let [r, g, b] = channels(*pixel);
        // 40 : 80 : 255 within rounding.
        assert!((g - 2 * r).abs() <= 2 && (b as f32 - r as f32 * 6.375).abs() <= 6.0);
    }
    let palette_pixels = record(ColorMode::Palette);
    let bluish = palette_pixels
        .iter()
        .flatten()
        .any(|&p| channels(p)[2] > 2 * channels(p)[0] && brightness(p) > 60);
    let orange = palette_pixels
        .iter()
        .flatten()
        .any(|&p| channels(p)[0] > 2 * channels(p)[2] && brightness(p) > 60);
    assert!(bluish && orange);
    let rainbow_pixels = record(ColorMode::Rainbow);
    let strongest = |p: u32| {
        let c = channels(p);
        (0..3).max_by_key(|&i| c[i]).unwrap()
    };
    let first = &rainbow_pixels[3];
    assert!(first.iter().any(|&p| strongest(p) != strongest(first[0])));
    // …and the hue at one LED changes with time.
    assert!(rainbow_pixels
        .iter()
        .any(|frame| strongest(frame[0]) != strongest(rainbow_pixels[0][0])));
}

#[test]
fn spectrum_is_the_old_drawing() {
    let mut bands = [0.0f32; 48];
    for (i, band) in bands.iter_mut().enumerate() {
        *band = (i as f32 * 0.37).sin().abs();
    }
    let spectrum = Spectrum {
        bands: &bands,
        mean: 0.4,
        bass: 0.3,
    };
    let matrix = Matrix {
        height: 3,
        width: 2,
        map: vec![0, MATRIX_NO_LED, 1, 2, 3, 4],
    };
    let mut device = device(vec![
        zone(ZONE_TYPE_SINGLE, 1, None),
        strip(30),
        zone(ZONE_TYPE_MATRIX, 5, Some(matrix)),
    ]);
    device.led_count += 2; // two LEDs no zone covers

    // The spectrum's floor glow is the engine's one dimmest brightness, whatever it is set to.
    for glow_min in [GLOW, 0.0, 0.3] {
        let tuning = EffectTuning {
            glow_min,
            ..EffectTuning::DEFAULT
        };
        for mode in MODES {
            for fade in [1.0, 0.4] {
                let old_palette = Palette {
                    mode,
                    brightness: 0.8,
                    ..palette()
                };
                let old = lighting::render_device(&device, &spectrum, &old_palette, glow_min, fade);
                let config = config(EffectKind::Spectrum, mode);
                let mut engine = EffectEngine::new();
                engine.advance(0.016, &spectrum, &beat(true, true, true), &config, &tuning);
                // The palette's own mode is not read; reversing does not flip the spectrum.
                let new_palette = Palette {
                    mode: ColorMode::Accent,
                    ..old_palette
                };
                let mut new = vec![0u32; device.led_count];
                engine.render_device(
                    &device,
                    &new_palette,
                    &config,
                    &tuning,
                    true,
                    fade,
                    &mut new,
                );
                assert_eq!(new, old, "{mode:?} fade {fade} glow {glow_min}");
                assert_eq!(engine.live_events(), 0);
            }
        }
    }
}

#[test]
fn the_floor_the_cap_and_the_fade_apply_as_in_the_spectrum_drawing() {
    let bands = [0.0f32; 48];
    let tuning = EffectTuning::DEFAULT;
    let device = {
        let mut device = device(vec![single(), strip(10)]);
        device.led_count += 3; // LEDs no zone covers
        device
    };
    for kind in MOVING {
        for mode in MODES {
            let config = config(kind, mode);
            let mut engine = EffectEngine::new();
            engine.advance(
                0.0,
                &level(&bands),
                &beat(true, true, true),
                &config,
                &tuning,
            );
            let render = |palette: &Palette, fade: f32| {
                let mut out = vec![0u32; device.led_count];
                engine.render_device(&device, palette, &config, &tuning, false, fade, &mut out);
                out
            };
            let full = render(&palette(), 1.0);
            // LEDs outside every zone show the floor glow only, in the colour at the canvas centre: the accent; one of
            // the two palette colours; a rainbow hue at the floor's brightness.
            assert!(full[11..].iter().all(|&color| color == full[11]));
            let floor = full[11];
            match mode {
                ColorMode::Accent => assert_eq!(floor, palette().accent.scale(GLOW).packed()),
                ColorMode::Palette => assert!(
                    floor == palette().accent.scale(GLOW).packed()
                        || floor == palette().secondary.scale(GLOW).packed()
                ),
                ColorMode::Rainbow => {
                    let c = channels(floor);
                    assert_eq!(c.iter().max(), Some(&26), "{kind:?}: {c:?}");
                    assert_eq!(c.iter().min(), Some(&0), "{kind:?}: {c:?}");
                }
            }
            // Fade 0 is dark; the cap and the fade scale every channel.
            assert!(render(&palette(), 0.0).iter().all(|&color| color == 0));
            let capped = Palette {
                brightness: 0.5,
                ..palette()
            };
            let half = render(&capped, 1.0);
            assert_eq!(half, render(&palette(), 0.5));
            for (&full, &half) in full.iter().zip(&half) {
                for (full, half) in channels(full).into_iter().zip(channels(half)) {
                    assert!((full - 2 * half).abs() <= 1, "{kind:?} {mode:?}");
                }
            }
            // A short output slice (the server reports fewer LEDs than the zones claim) is filled as far as it
            // goes: the cut zone draws on the LEDs it got, as in the spectrum drawing.
            let mut short = vec![0u32; 4];
            engine.render_device(
                &device,
                &palette(),
                &config,
                &tuning,
                false,
                1.0,
                &mut short,
            );
            assert_eq!(short[0], full[0]);
            assert!(short.iter().all(|&color| color != 0));
        }
    }
    // Without a beat and at wave height 0 the pixel is exactly the old formula `floor.mix(colour, level)`: the base
    // light displaces the floor instead of adding to it.
    let flat = EffectTuning {
        flow_depth: 0.0,
        flow_base: 0.5,
        quiet_level: 1.0,
        ..tuning
    };
    let config = config(EffectKind::Flow, ColorMode::Accent);
    let mut engine = EffectEngine::new();
    engine.advance(0.0, &level(&bands), &QUIET, &config, &flat);
    let mut out = [0u32; 5];
    engine.render_zone(&strip(5), &palette(), &config, &flat, false, 1.0, &mut out);
    let accent = palette().accent;
    let expected = accent.scale(GLOW).mix(accent, 0.5).packed();
    assert!(out.iter().all(|&color| color == expected));
}

// ---- 表演 ----

fn sung(level: f32, position: f32) -> VoiceInput {
    VoiceInput {
        level,
        position,
        confidence: 1.0,
    }
}

/// The melody of [`perform`] at `t` seconds: phrases with breaths, a pitch that moves smoothly.
fn melody(t: f32) -> VoiceInput {
    let phrase = (0.5 + 0.5 * (t * 2.1).sin()).powi(2);
    sung(
        ((phrase - 0.15) / 0.85).max(0.0),
        0.5 + 0.4 * (t * 1.7).sin(),
    )
}

/// The music of [`play`] with a sung melody (`voiced`) for 表演. Unlike [`play`], the music is a function of the
/// engine's time after the frame, so two frame rates show the same moment whenever their clocks agree. `see` gets
/// the number of frames played so far.
fn perform(
    engine: &mut EffectEngine,
    config: &EffectConfig,
    fps: usize,
    frames: usize,
    beats: bool,
    voiced: bool,
    mut see: impl FnMut(&EffectEngine, usize),
) {
    assert_eq!(fps % 6, 0);
    let dt = 1.0 / fps as f32;
    for frame in 1..=frames {
        let t = frame as f32 / fps as f32;
        let bands = [0.2 + 0.15 * (t * 1.3).sin(); 48];
        let low = frame % (fps / 2) == 0;
        let high = frame % (fps / 2) == fps / 6;
        let mid = frame % fps == fps / 3;
        let frame_beat = if beats { beat(low, mid, high) } else { QUIET };
        let voice = if voiced {
            melody(t)
        } else {
            VoiceInput::SILENT
        };
        engine.advance_with_voice(
            dt,
            &level(&bands),
            &frame_beat,
            &drums_of(&frame_beat),
            &voice,
            config,
            &EffectTuning::DEFAULT,
        );
        see(engine, frame);
    }
}

fn brightest(leds: &[u32]) -> usize {
    (0..leds.len())
        .max_by_key(|&i| (brightness(leds[i]), std::cmp::Reverse(i)))
        .unwrap()
}

/// The index of the largest value (the first of equals).
fn peak(values: &[u32]) -> usize {
    (0..values.len())
        .max_by_key(|&i| (values[i], std::cmp::Reverse(i)))
        .unwrap()
}

#[test]
fn performance_is_the_default_effect_and_silent_is_the_default_voice() {
    assert_eq!(EffectKind::default(), EffectKind::Performance);
    assert_eq!(EffectConfig::default().kind, EffectKind::Performance);
    assert_eq!(EffectKind::ALL[0], EffectKind::Performance);
    assert_eq!(VoiceInput::default(), VoiceInput::SILENT);
    assert_eq!(VoiceInput::SILENT.level, 0.0);
    // The old entry is the new one without a voice.
    let config = config(EffectKind::Performance, ColorMode::Palette);
    let mut old = EffectEngine::new();
    let mut new = EffectEngine::new();
    let bands = [0.3f32; 48];
    let tuning = EffectTuning::DEFAULT;
    for frame in 0..90 {
        let frame_beat = beat(frame % 30 == 0, frame % 30 == 15, frame % 10 == 5);
        old.advance(0.016, &level(&bands), &frame_beat, &config, &tuning);
        new.advance_with_voice(
            0.016,
            &level(&bands),
            &frame_beat,
            &drums_of(&frame_beat),
            &VoiceInput::SILENT,
            &config,
            &tuning,
        );
    }
    assert_eq!(
        draw(&old, &strip(20), &config, false),
        draw(&new, &strip(20), &config, false)
    );
}

#[test]
fn performance_on_a_single_light_shows_only_the_drum_hits() {
    let loud = [0.6f32; 48];
    let tuning = EffectTuning::DEFAULT;
    let dt = 1.0 / 60.0;
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        // Loud music, a loud voice and high onsets: the single light stays at the floor glow.
        let mut engine = EffectEngine::new();
        for frame in 0..120 {
            let high = beat(false, false, frame % 10 == 0);
            engine.advance_with_voice(
                dt,
                &level(&loud),
                &high,
                &drums_of(&high),
                &sung(1.0, 0.5),
                &config,
                &tuning,
            );
            assert_eq!(
                draw(&engine, &single(), &config, false)[0],
                performance_single_floor(&engine, mode),
                "{mode:?}"
            );
        }
        // A kick and a snare light it at once and fade quickly back to the floor glow.
        for (hit, name) in [
            (beat(true, false, false), "kick"),
            (beat(false, true, false), "snare"),
        ] {
            engine.advance_with_voice(
                dt,
                &level(&loud),
                &hit,
                &drums_of(&hit),
                &sung(1.0, 0.5),
                &config,
                &tuning,
            );
            let lit = draw(&engine, &single(), &config, false)[0];
            let floor = performance_single_floor(&engine, mode);
            assert!(brightness(lit) > brightness(floor) + 200, "{mode:?} {name}");
            // The light above the floor glow (whose rainbow hue drifts) only fades.
            let lit = brightness(lit) - brightness(floor);
            let mut last = lit;
            for frame in 0..90 {
                engine.advance_with_voice(
                    dt,
                    &level(&loud),
                    &QUIET,
                    &drums_of(&QUIET),
                    &VoiceInput::SILENT,
                    &config,
                    &tuning,
                );
                let now = brightness(draw(&engine, &single(), &config, false)[0])
                    - brightness(performance_single_floor(&engine, mode));
                assert!(now <= last + 1, "{mode:?} {name}: it only fades");
                last = now;
                if frame == 17 {
                    // 0.3 s later most of it is gone.
                    assert!(now < lit / 5);
                }
            }
            assert_eq!(
                draw(&engine, &single(), &config, false)[0],
                performance_single_floor(&engine, mode),
                "{mode:?} {name}"
            );
        }
    }
    // The colours: a kick is the colour of the centre (the palette, at the start the accent) or the accent, a snare
    // the same colour whiter.
    let hit = |mode: ColorMode, frame_beat: BeatFrame| {
        let config = config(EffectKind::Performance, mode);
        let mut engine = EffectEngine::new();
        let silent = [0.0f32; 48];
        engine.advance(0.0, &level(&silent), &frame_beat, &config, &tuning);
        let lit = channels(draw(&engine, &single(), &config, false)[0]);
        let floor = channels(performance_single_floor(&engine, mode));
        [lit[0] - floor[0], lit[1] - floor[1], lit[2] - floor[2]]
    };
    let kick = hit(ColorMode::Palette, beat(true, false, false));
    let snare = hit(ColorMode::Palette, beat(false, true, false));
    // The accent is blue (40, 80, 255), the secondary colour orange (255, 120, 20): both hits blue, the snare whiter.
    assert!(kick[2] > 200 && kick[0] < 100, "{kick:?}");
    assert!(snare[2] > 200 && snare[2] > snare[0], "{snare:?}");
    assert!(
        snare.iter().min() > kick.iter().min(),
        "the palette snare is whiter: {kick:?} {snare:?}"
    );
    let kick = hit(ColorMode::Accent, beat(true, false, false));
    let snare = hit(ColorMode::Accent, beat(false, true, false));
    assert!(kick[0] < 60 && kick[2] > 200, "{kick:?}");
    assert!(snare[0] > kick[0] + 100 && snare[2] > 200, "{snare:?}");
    let kick = hit(ColorMode::Rainbow, beat(true, false, false));
    let snare = hit(ColorMode::Rainbow, beat(false, true, false));
    assert!(
        snare.iter().min() > kick.iter().min(),
        "the rainbow snare is whiter: {kick:?} {snare:?}"
    );
}

/// The hue (degrees, 0..360) of an RGB difference.
fn hue_of(rgb: [i32; 3]) -> f32 {
    let [r, g, b] = rgb.map(|c| c as f32);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let range = (max - min).max(1e-6);
    let hue = if max == r {
        (g - b) / range
    } else if max == g {
        2.0 + (b - r) / range
    } else {
        4.0 + (r - g) / range
    };
    (hue * 60.0).rem_euclid(360.0)
}

#[test]
fn a_single_light_takes_each_drum_hit_in_the_colour_of_its_place() {
    let silent = [0.0f32; 48];
    let tuning = EffectTuning::DEFAULT;
    // Ten hits of `frame_beat` half a second apart on a single light: the light on the frame of each hit, and the
    // colour the hit has there (the rainbow: the hue its centre has on a strip; the accent and the palette: the
    // colour at the canvas centre, as the floor glow).
    let hits = |mode: ColorMode, frame_beat: BeatFrame| {
        let config = config(EffectKind::Performance, mode);
        let mut engine = EffectEngine::new();
        let mut shots = Vec::new();
        for _ in 0..10 {
            engine.advance(0.5, &level(&silent), &QUIET, &config, &tuning);
            engine.advance(1.0 / 60.0, &level(&silent), &frame_beat, &config, &tuning);
            // Without the floor glow, so the light is the hit alone (no channel clipped).
            let colors = palette();
            let mut out = [0u32];
            engine.render_zone(
                &single(),
                &colors,
                &config,
                &unlit(tuning),
                false,
                1.0,
                &mut out,
            );
            let event = engine
                .events
                .iter()
                .filter(|event| event.alive && event.group != HIGH)
                .min_by(|a, b| a.age.total_cmp(&b.age))
                .copied()
                .expect("the hit");
            let painter = Painter::new(&engine, &colors, &config, &tuning, false, 1.0);
            let place = match mode {
                ColorMode::Rainbow => {
                    painter.hit_color(&event, hit_centre(&event, &tuning), 0.0, &NO_VOICE)
                }
                _ => painter.hit_color(&event, 0.5, 0.0, &NO_VOICE),
            };
            let centre = painter.place_color(0.5, 0.0);
            shots.push((channels(out[0]), place, centre));
        }
        shots
    };

    // The rainbow: every kick in the hue of its own place, successive kicks far apart round the wheel.
    let kicks = hits(ColorMode::Rainbow, beat(true, false, false));
    let hues: Vec<f32> = kicks.iter().map(|(rgb, _, _)| hue_of(*rgb)).collect();
    for ((rgb, place, _), hue) in kicks.iter().zip(&hues) {
        let expected = hue_of(channels(place.packed()));
        let off = (hue - expected).rem_euclid(360.0);
        assert!(off.min(360.0 - off) < 6.0, "{rgb:?} {hue} vs {expected}");
    }
    for pair in hues.windows(2) {
        let step = (pair[1] - pair[0]).rem_euclid(360.0);
        assert!(step.min(360.0 - step) > 45.0, "{hues:?}");
    }
    let mut sixths = [false; 6];
    for hue in &hues {
        sixths[(*hue / 60.0) as usize % 6] = true;
    }
    assert!(
        sixths.iter().filter(|&&lit| lit).count() >= 4,
        "the hits spread over the wheel: {hues:?}"
    );

    // The accent: every kick the accent, every snare the whiter accent. The palette: every hit the colour at the
    // centre (whichever crest of the base is there) with the kick's or the snare's white, never the other colour.
    for mode in [ColorMode::Accent, ColorMode::Palette] {
        for frame_beat in [beat(true, false, false), beat(false, true, false)] {
            let kick = frame_beat.low.onset;
            let shots = hits(mode, frame_beat);
            for (rgb, place, centre) in &shots {
                let white = match (mode, kick) {
                    (ColorMode::Accent, true) => 0.0,
                    (ColorMode::Accent, false) => tuning.performance_accent_snare_white,
                    (_, true) => tuning.performance_kick_white,
                    (_, false) => tuning.performance_snare_white,
                };
                let expected = centre.mix(WHITE, unit(white));
                assert_eq!(place.packed(), expected.packed(), "{mode:?}");
                if mode == ColorMode::Accent {
                    assert_eq!(centre.packed(), palette().accent.packed());
                }
                // The light is the hit (plus the fading rest of the previous one, in the same colour family).
                let want = channels(expected.packed());
                for c in 0..3 {
                    assert!((rgb[c] - want[c]).abs() <= 12, "{mode:?} {rgb:?} {want:?}");
                }
            }
        }
    }
}

#[test]
fn the_voice_glow_follows_the_pitch_and_the_level() {
    let silent = [0.0f32; 48];
    let tuning = EffectTuning::DEFAULT;
    for mode in MODES {
        let config = EffectConfig {
            rhythm: 0.0,
            ..config(EffectKind::Performance, mode)
        };
        let shot = |voice: VoiceInput, reversed: bool, zone: &Zone| {
            let mut engine = EffectEngine::new();
            engine.advance_with_voice(
                0.0,
                &level(&silent),
                &QUIET,
                &drums_of(&QUIET),
                &voice,
                &config,
                &tuning,
            );
            // Without the floor glow: in the rainbow it has the glow's own hue, and its clipping would skew the shape.
            let mut out = vec![0u32; zone.leds_count as usize];
            engine.render_zone(
                zone,
                &palette(),
                &config,
                &unlit(tuning),
                reversed,
                1.0,
                &mut out,
            );
            out
        };
        let gain = |lit: &[u32], plain: &[u32]| -> Vec<u32> {
            lit.iter()
                .zip(plain)
                .map(|(&lit, &plain)| (brightness(lit) - brightness(plain)).max(0) as u32)
                .collect()
        };
        let plain = shot(VoiceInput::SILENT, false, &strip(20));
        // Low notes toward the first LED, high notes toward the last; reversed the other way round.
        let low = shot(sung(1.0, 0.1), false, &strip(20));
        let high = shot(sung(1.0, 0.9), false, &strip(20));
        assert!((1..=3).contains(&peak(&gain(&low, &plain))), "{mode:?}");
        assert!((16..=18).contains(&peak(&gain(&high, &plain))), "{mode:?}");
        let flipped = shot(sung(1.0, 0.1), true, &strip(20));
        let mirrored: Vec<u32> = low.iter().rev().copied().collect();
        assert_eq!(flipped, mirrored, "{mode:?}");
        // A few LEDs wide with soft edges: the neighbours glow less than the centre, far LEDs not at all.
        let plain = shot(VoiceInput::SILENT, false, &strip(21));
        let glow = gain(&shot(sung(1.0, 0.5), false, &strip(21)), &plain);
        assert!(glow[10] > 200, "{mode:?}: {glow:?}");
        assert!(
            glow[9] < glow[10] && glow[9] > glow[8] && glow[8] > glow[7],
            "{mode:?}: {glow:?}"
        );
        assert!(
            glow[8] > 20 && glow[3] == 0 && glow[17] == 0,
            "{mode:?}: {glow:?}"
        );
        // The brightness follows the level; no level, no glow.
        let half = gain(&shot(sung(0.5, 0.5), false, &strip(21)), &plain);
        assert!(half[10] > 100 && half[10] < glow[10] * 2 / 3, "{mode:?}");
        assert_eq!(shot(sung(0.0, 0.5), false, &strip(21)), plain);
        // An unsure pitch is dimmer than a sure one.
        let unsure = VoiceInput {
            confidence: 0.0,
            ..sung(1.0, 0.5)
        };
        let dim = gain(&shot(unsure, false, &strip(21)), &plain);
        assert!(dim[10] > 0 && dim[10] < glow[10], "{mode:?}");
        // On a matrix the glow is a blob on the long axis, brightest in the middle rows.
        let keys = full_matrix(21, 6);
        let plain = shot(VoiceInput::SILENT, false, &keys);
        let blob = shot(sung(1.0, 0.5), false, &keys);
        let lift =
            |x: usize, y: usize| brightness(blob[y * 21 + x]) - brightness(plain[y * 21 + x]);
        assert!(lift(10, 2) > lift(10, 0) && lift(10, 0) > 0, "{mode:?}");
        assert!(lift(10, 2) > lift(7, 2) && lift(1, 2) == 0, "{mode:?}");
    }
}

#[test]
fn the_voice_glow_glides_and_fades() {
    let silent = [0.0f32; 48];
    let tuning = EffectTuning::DEFAULT;
    let config = config(EffectKind::Performance, ColorMode::Accent);
    let dt = 1.0 / 60.0;
    let mut engine = EffectEngine::new();
    let step = |engine: &mut EffectEngine, voice: VoiceInput| {
        engine.advance_with_voice(
            dt,
            &level(&silent),
            &QUIET,
            &drums_of(&QUIET),
            &voice,
            &config,
            &tuning,
        );
        engine.voice()
    };
    for _ in 0..30 {
        step(&mut engine, sung(1.0, 0.2));
    }
    let (held, place) = engine.voice();
    assert!((held - 1.0).abs() < 0.01 && (place - 0.2).abs() < 1e-3);
    // The pitch jumps; the glow glides there without a jump and without overshooting.
    let mut last = place;
    let mut biggest = 0.0f32;
    for frame in 0..40 {
        let (_, place) = step(&mut engine, sung(1.0, 0.8));
        assert!(place >= last - 1e-6 && place <= 0.8 + 1e-4, "frame {frame}");
        biggest = biggest.max(place - last);
        last = place;
    }
    assert!(biggest < 0.1, "the largest step was {biggest}");
    assert!((last - 0.8).abs() < 0.01, "it arrives: {last}");
    // An unsure pitch does not move it.
    let unsure = VoiceInput {
        level: 1.0,
        position: 0.1,
        confidence: 0.05,
    };
    for _ in 0..30 {
        step(&mut engine, unsure);
    }
    assert!((engine.voice().1 - 0.8).abs() < 0.01);
    // A breath: the glow fades to nothing where it was, and the next phrase starts at its own pitch at once.
    let mut level_before = engine.voice().0;
    for _ in 0..120 {
        let (now, place) = step(&mut engine, VoiceInput::SILENT);
        assert!(now <= level_before && (place - 0.8).abs() < 0.01);
        level_before = now;
    }
    assert!(level_before < 0.002);
    let mut plain = EffectEngine::new();
    for _ in 0..(30 + 40 + 30 + 120) {
        plain.advance(dt, &level(&silent), &QUIET, &config, &tuning);
    }
    assert_eq!(
        draw(&engine, &strip(20), &config, false),
        draw(&plain, &strip(20), &config, false)
    );
    let (_, place) = step(&mut engine, sung(0.8, 0.3));
    assert!((place - 0.3).abs() < 1e-6);
}

#[test]
fn a_kick_is_wider_than_a_snare_and_hits_move_around() {
    let silent = [0.0f32; 48];
    let tuning = EffectTuning::DEFAULT;
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        for zone in [strip(20), strip(12), strip(60), full_matrix(21, 6)] {
            let lit = |frame_beat: BeatFrame| {
                let mut engine = EffectEngine::new();
                engine.advance(0.0, &level(&silent), &QUIET, &config, &tuning);
                let plain = draw(&engine, &zone, &config, false);
                engine.advance(0.0, &level(&silent), &frame_beat, &config, &tuning);
                draw(&engine, &zone, &config, false)
                    .iter()
                    .zip(&plain)
                    .filter(|(&lit, &plain)| brightness(lit) > brightness(plain) + 40)
                    .count()
            };
            let kick = lit(beat(true, false, false));
            let snare = lit(beat(false, true, false));
            assert!(snare >= 1, "{mode:?} {}: snare {snare}", zone.leds_count);
            assert!(
                kick > snare,
                "{mode:?} {}: kick {kick}, snare {snare}",
                zone.leds_count
            );
        }
    }
    // Forty hits, each a second after the last: never twice at the same spot, and all over the strip.
    let config = config(EffectKind::Performance, ColorMode::Accent);
    let hits = || {
        let mut engine = EffectEngine::new();
        let mut places = Vec::new();
        for hit in 0..40 {
            for _ in 0..2 {
                engine.advance(0.5, &level(&silent), &QUIET, &config, &tuning);
            }
            let frame_beat = beat(hit % 2 == 0, hit % 2 == 1, false);
            engine.advance(0.0, &level(&silent), &frame_beat, &config, &tuning);
            assert_eq!(engine.live_events(), 1);
            places.push(brightest(&draw(&engine, &strip(30), &config, false)) as i32);
        }
        places
    };
    let places = hits();
    for pair in places.windows(2) {
        assert!((pair[0] - pair[1]).abs() >= 5, "{places:?}");
    }
    let mut distinct = places.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert!(distinct.len() >= 12, "{places:?}");
    assert!(
        distinct[0] <= 6 && distinct[distinct.len() - 1] >= 23,
        "{places:?}"
    );
    // The same hits again give the same places.
    assert_eq!(hits(), places);
    // Highs that start with a mid onset strengthen the snare (seen on a single light: a fresh engine's first hit
    // always lights it).
    let weak = |high: bool| {
        let mut engine = EffectEngine::new();
        let mut frame_beat = QUIET;
        frame_beat.mid = onset(0.0);
        if high {
            frame_beat.high = onset(1.0);
        }
        let palette_mode = EffectConfig {
            color_mode: ColorMode::Palette,
            ..config
        };
        engine.advance(0.0, &level(&silent), &frame_beat, &palette_mode, &tuning);
        // The light of the snare on a single light (sparkles do not show there).
        brightness(draw(&engine, &single(), &palette_mode, false)[0])
    };
    assert!(weak(true) > weak(false) + 30);
}

#[test]
fn performance_beats_only_add_light_and_rhythm_zero_leaves_base_and_glow() {
    let zones = [strip(20), strip(7), single(), full_matrix(21, 6)];
    for mode in MODES {
        let record = |rhythm: f32, beats: bool, voiced: bool| {
            let config = EffectConfig {
                rhythm,
                ..config(EffectKind::Performance, mode)
            };
            let mut frames = Vec::new();
            let mut engine = EffectEngine::new();
            perform(&mut engine, &config, 60, 180, beats, voiced, |engine, _| {
                for zone in &zones {
                    frames.push(draw(engine, zone, &config, false));
                }
            });
            frames
        };
        let plain = record(1.0, false, true);
        for rhythm in [0.3, 1.0] {
            let lit = record(rhythm, true, true);
            let mut brighter = false;
            for (plain, lit) in plain.iter().zip(&lit) {
                for (&plain, &lit) in plain.iter().zip(lit) {
                    for (plain, lit) in channels(plain).into_iter().zip(channels(lit)) {
                        assert!(lit >= plain, "{mode:?}: a beat darkened a channel");
                        brighter |= lit > plain;
                    }
                }
            }
            assert!(brighter, "{mode:?}: the beats show");
        }
        // The voice only adds light too.
        let unsung = record(1.0, true, false);
        let full = record(1.0, true, true);
        for (unsung, full) in unsung.iter().zip(&full) {
            for (&unsung, &full) in unsung.iter().zip(full) {
                for (unsung, full) in channels(unsung).into_iter().zip(channels(full)) {
                    assert!(full >= unsung, "{mode:?}: the voice darkened a channel");
                }
            }
        }
        // 律動強度 0: the drums and the shimmer are gone, the base and the glow stay.
        let still = record(0.0, true, true);
        assert_eq!(still, record(0.0, false, true), "{mode:?}");
        assert_eq!(
            still, plain,
            "{mode:?}: without beats the rhythm strength changes nothing"
        );
        assert_ne!(
            still,
            record(0.0, false, false),
            "{mode:?}: the glow is there"
        );
        assert_ne!(still[0], still[4 * 170], "{mode:?}: it still moves");
    }
}

#[test]
fn performance_in_silence_is_the_even_floor_glow_and_its_colours_flow() {
    let silent = [0.0f32; 48];
    let tuning = EffectTuning::DEFAULT;
    let colors = palette();
    let zones = [strip(20), full_matrix(21, 6), single()];
    for mode in MODES {
        for speed in [0.0, 0.5, 1.0] {
            let config = EffectConfig {
                flow_speed: speed,
                ..config(EffectKind::Performance, mode)
            };
            let mut engine = EffectEngine::new();
            let mut pictures = Vec::new();
            let mut phases = Vec::new();
            for frame in 0..=480 {
                engine.advance(1.0 / 60.0, &level(&silent), &QUIET, &config, &tuning);
                if frame % 120 != 0 {
                    continue;
                }
                // Silence is the floor glow alone: every LED the colour of its own place at the dimmest brightness.
                let painter = Painter::new(&engine, &colors, &config, &tuning, false, 1.0);
                let mut picture = Vec::new();
                for zone in &zones {
                    let out = draw(&engine, zone, &config, false);
                    for (i, &color) in out.iter().enumerate() {
                        let (u, v) = led_place(zone, i, false);
                        assert_eq!(
                            color,
                            painter.place_color(u, v).scale(GLOW).packed(),
                            "{mode:?} speed {speed} LED {i} of {}",
                            zone.leds_count
                        );
                    }
                    picture.extend(out);
                }
                // Evenly lit: one colour has one value everywhere, every rainbow hue the same brightest channel.
                let dimmest = |color: Rgb| channels(color.scale(GLOW).packed());
                for &color in &picture {
                    match mode {
                        ColorMode::Accent => assert_eq!(channels(color), dimmest(colors.accent)),
                        ColorMode::Rainbow => assert_eq!(
                            channels(color).into_iter().max(),
                            dimmest(Rgb::hue(0.0)).into_iter().max()
                        ),
                        ColorMode::Palette => {}
                    }
                }
                pictures.push(picture);
                phases.push(engine.base_phase);
            }
            // The base never stops, so the colours keep flowing where the mode has more than one.
            assert!(
                phases.windows(2).all(|pair| pair[1] > pair[0]),
                "{mode:?} speed {speed}: the base flows on"
            );
            if mode != ColorMode::Accent {
                for pair in pictures.windows(2) {
                    assert_ne!(
                        pair[0], pair[1],
                        "{mode:?} speed {speed}: the silent colours flow"
                    );
                }
            }
        }
    }
}

#[test]
fn performance_at_full_loudness_rises_from_the_floor_glow_to_its_crests() {
    // The dimmest brightness is 10 %; the base's troughs stay at it and its crests add 25 % at full loudness, taking
    // their share of the floor glow's place: 0.1 × (1 − 0.25) + 0.25 = 32.5 %.
    let tuning = EffectTuning::DEFAULT;
    assert_eq!(tuning.glow_min, 0.10);
    assert_eq!(tuning.quiet_level, 0.0);
    assert_eq!(tuning.performance_base, 0.0);
    assert_eq!(tuning.performance_base_depth, 0.25);
    // A colour whose shares are whole steps: 200 × 10 % = 20, 200 × 32.5 % = 65.
    let colors = Palette {
        accent: Rgb::from_bytes(0, 0, 200),
        ..palette()
    };
    let config = config(EffectKind::Performance, ColorMode::Accent);
    let blues = |bands: &[f32; 48]| {
        let mut engine = EffectEngine::new();
        // Long enough for the loudness to settle.
        for _ in 0..200 {
            engine.advance(0.1, &level(bands), &QUIET, &config, &tuning);
        }
        let mut out = vec![0u32; 400];
        engine.render_zone(&strip(400), &colors, &config, &tuning, false, 1.0, &mut out);
        assert!(out.iter().all(|&color| color & 0xFFFF == 0));
        let blues: Vec<i32> = out.iter().map(|&color| channels(color)[2]).collect();
        (
            engine.loudness,
            blues.iter().copied().min().unwrap(),
            blues.iter().copied().max().unwrap(),
        )
    };
    // Silence: the whole strip evenly at 10 %.
    assert_eq!(blues(&[0.0; 48]), (0.0, 20, 20));
    // Full loudness: the troughs at 10 %, the crests at 32.5 %.
    let (loudness, trough, crest) = blues(&[1.0; 48]);
    assert!((loudness - 1.0).abs() < 1e-6, "{loudness}");
    assert_eq!((trough, crest), (20, 65));
    // In between the crests follow the loudness: at 0.4 they add 10 %, 0.1 × (1 − 0.1) + 0.1 = 19 %.
    let (loudness, trough, crest) = blues(&[0.2; 48]);
    assert!((loudness - 0.4).abs() < 1e-6, "{loudness}");
    assert_eq!((trough, crest), (20, 38));
}

#[test]
fn the_brightness_cap_scales_the_finished_picture() {
    // 亮度 is the last factor: the layers are summed, every channel is limited to full, and only then the cap scales
    // it. So under a cap every channel is that share of the uncapped picture's, and a channel the layers drove far
    // past full comes out at the cap, never above it. The layers here are several times too bright on purpose.
    let tuning = EffectTuning {
        performance_kick_amount: 4.0,
        performance_snare_amount: 4.0,
        performance_single_hits_per_minute: 1e9,
        flow_beat_boost: 4.0,
        pulse_low: 4.0,
        pulse_mid: 4.0,
        pulse_high: 4.0,
        sparkle_amount: 4.0,
        ..EffectTuning::DEFAULT
    };
    let loud = [0.8f32; 48];
    let zones = [strip(30), single(), full_matrix(21, 6)];
    let cap = 0.4f32;
    let top = (255.0 * cap).round() as i32;
    for kind in EffectKind::ALL {
        for mode in MODES {
            let config = config(kind, mode);
            let mut engine = EffectEngine::new();
            let mut driven_past_full = false;
            for frame in 0..60 {
                let frame_beat = beat(frame % 10 == 0, frame % 15 == 5, frame % 6 == 3);
                engine.advance_with_voice(
                    1.0 / 60.0,
                    &level(&loud),
                    &frame_beat,
                    &drums_of(&frame_beat),
                    &sung(1.0, 0.5),
                    &config,
                    &tuning,
                );
                for zone in &zones {
                    let render = |brightness: f32| {
                        let colors = Palette {
                            brightness,
                            ..palette()
                        };
                        let mut out = vec![0u32; zone.leds_count as usize];
                        engine.render_zone(zone, &colors, &config, &tuning, false, 1.0, &mut out);
                        out
                    };
                    let full = render(1.0);
                    let capped = render(cap);
                    for (&full, &capped) in full.iter().zip(&capped) {
                        for (full, capped) in channels(full).into_iter().zip(channels(capped)) {
                            assert!(
                                (capped as f32 - full as f32 * cap).abs() <= 1.0,
                                "{kind:?} {mode:?}: {capped} is not {cap} of {full}"
                            );
                            assert!(capped <= top, "{kind:?} {mode:?}: {capped} above the cap");
                            driven_past_full |= full == 255 && capped == top;
                        }
                    }
                }
            }
            // 頻譜 has no layers to add up; every other effect reached full somewhere.
            assert!(
                driven_past_full || kind == EffectKind::Spectrum,
                "{kind:?} {mode:?}: nothing reached full"
            );
        }
    }
}

#[test]
fn performance_does_not_depend_on_the_frame_rate() {
    let zones = [strip(20), strip(12), single(), full_matrix(21, 6)];
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        let shots = |fps: usize| {
            let mut shots = Vec::new();
            let mut engine = EffectEngine::new();
            perform(
                &mut engine,
                &config,
                fps,
                fps * 4,
                true,
                true,
                |engine, frame| {
                    if frame % (fps / 6) == 0 {
                        for zone in &zones {
                            shots.push(draw(engine, zone, &config, false));
                        }
                    }
                },
            );
            shots
        };
        let reference = shots(60);
        for fps in [30, 144] {
            let other = shots(fps);
            assert_eq!(other.len(), reference.len());
            let mut worst = 0;
            for (a, b) in reference.iter().zip(&other) {
                for (&a, &b) in a.iter().zip(b) {
                    for (a, b) in channels(a).into_iter().zip(channels(b)) {
                        worst = worst.max((a - b).abs());
                    }
                }
            }
            assert!(worst <= 10, "{mode:?} at {fps} fps differs by {worst}/255");
        }
    }
}

#[test]
fn performance_on_a_matrix_lights_only_mapped_cells_and_is_two_dimensional() {
    let matrix = Matrix {
        height: 3,
        width: 4,
        map: vec![0, MATRIX_NO_LED, 1, 2, 3, 4, 5, 6, 7, 8, MATRIX_NO_LED, 99],
    };
    let zone = zone(ZONE_TYPE_MATRIX, 10, Some(matrix));
    let config = config(EffectKind::Performance, ColorMode::Palette);
    let mut engine = EffectEngine::new();
    perform(&mut engine, &config, 60, 120, true, true, |engine, _| {
        let out = draw(engine, &zone, &config, false);
        assert_eq!(out.len(), 10);
        let floor = centre_palette(engine.base_phase).scale(GLOW).packed();
        assert_eq!(out[9], floor, "an LED without a cell keeps the floor");
    });
    // A drum hit is a round patch somewhere, not a full column; the hits land in different rows.
    let silent = [0.0f32; 48];
    let tuning = EffectTuning::DEFAULT;
    let keys = full_matrix(21, 6);
    let mut rows = Vec::new();
    let mut engine = EffectEngine::new();
    for _ in 0..12 {
        for _ in 0..2 {
            engine.advance(0.5, &level(&silent), &QUIET, &config, &tuning);
        }
        let plain = draw(&engine, &keys, &config, false);
        engine.advance(
            0.0,
            &level(&silent),
            &beat(false, true, false),
            &config,
            &tuning,
        );
        let out = draw(&engine, &keys, &config, false);
        let gain: Vec<u32> = out
            .iter()
            .zip(&plain)
            .map(|(&lit, &plain)| (brightness(lit) - brightness(plain)).max(0) as u32)
            .collect();
        let centre = peak(&gain);
        let (x, y) = (centre % 21, centre / 21);
        rows.push(y);
        // It fades in both directions from its centre.
        let far_x = if x >= 10 { x - 6 } else { x + 6 };
        let far_y = if y >= 3 { y - 3 } else { y + 3 };
        assert!(gain[centre] > 200);
        assert_eq!(gain[y * 21 + far_x], 0);
        assert!(gain[far_y * 21 + x] < gain[centre] / 4, "{x} {y} {gain:?}");
    }
    rows.sort_unstable();
    rows.dedup();
    assert!(rows.len() >= 3, "{rows:?}");
}

#[test]
fn performance_takes_its_kicks_and_snares_from_the_drums_and_the_others_ignore_them() {
    let tuning = EffectTuning::DEFAULT;
    let silent = [0.0f32; 48];
    let events = |kind: EffectKind, frame_beat: BeatFrame, drums: DrumFrame| {
        let config = config(kind, ColorMode::Palette);
        let mut engine = EffectEngine::new();
        engine.advance_with_voice(
            0.0,
            &level(&silent),
            &frame_beat,
            &drums,
            &VoiceInput::SILENT,
            &config,
            &tuning,
        );
        engine.live_events()
    };
    let snare = DrumFrame {
        snare: onset(1.0),
        ..DrumFrame::default()
    };
    let kick = DrumFrame {
        kick: onset(1.0),
        ..DrumFrame::default()
    };
    let none = DrumFrame::default();
    // 表演: a mid onset alone is no snare; the drums' snare and kick are hits; a high onset is the shimmer.
    assert_eq!(
        events(EffectKind::Performance, beat(false, true, false), none),
        0
    );
    assert_eq!(
        events(EffectKind::Performance, beat(true, false, false), none),
        0
    );
    assert_eq!(events(EffectKind::Performance, QUIET, snare), 1);
    assert_eq!(events(EffectKind::Performance, QUIET, kick), 1);
    assert_eq!(
        events(EffectKind::Performance, beat(false, false, true), none),
        1
    );
    // The other effects launch from the beat groups only.
    assert_eq!(events(EffectKind::Pulse, QUIET, snare), 0);
    assert_eq!(events(EffectKind::Pulse, beat(false, true, false), none), 1);
    assert_eq!(events(EffectKind::Comet, QUIET, kick), 0);
    // `advance` reads the drums from the groups: kick = low, snare = mid.
    assert_eq!(
        drums_of(&beat(true, true, false)),
        DrumFrame {
            kick: onset(1.0),
            snare: onset(1.0)
        }
    );
    let config = config(EffectKind::Performance, ColorMode::Palette);
    let mut old = EffectEngine::new();
    let mut new = EffectEngine::new();
    old.advance(
        0.0,
        &level(&silent),
        &beat(false, true, false),
        &config,
        &tuning,
    );
    new.advance_with_voice(
        0.0,
        &level(&silent),
        &QUIET,
        &snare,
        &VoiceInput::SILENT,
        &config,
        &tuning,
    );
    assert_eq!(
        draw(&old, &strip(20), &config, false),
        draw(&new, &strip(20), &config, false)
    );
}

#[test]
fn the_floor_glow_takes_the_colour_of_its_place_not_the_accent() {
    // No music, no beats, no voice, the floor at full: every LED shows only its own colour, as bright as it goes.
    let silent = [0.0f32; 48];
    let tuning = EffectTuning {
        glow_min: 1.0,
        ..EffectTuning::DEFAULT
    };
    let full = palette();
    let shoot = |kind: EffectKind, mode: ColorMode, zone: &Zone| {
        let config = config(kind, mode);
        let mut engine = EffectEngine::new();
        for _ in 0..30 {
            engine.advance(1.0 / 60.0, &level(&silent), &QUIET, &config, &tuning);
        }
        let mut out = vec![0u32; zone.leds_count as usize];
        engine.render_zone(zone, &full, &config, &tuning, false, 1.0, &mut out);
        (engine, out)
    };
    let zones = [strip(20), single(), full_matrix(21, 6)];
    let mut kinds = MOVING.to_vec();
    kinds.push(EffectKind::Performance);
    for kind in kinds.iter().copied() {
        for zone in &zones {
            // Rainbow: a pure hue at full brightness everywhere (no white from an accent floor).
            let (_, out) = shoot(kind, ColorMode::Rainbow, zone);
            for &color in &out {
                let c = channels(color);
                assert_eq!(c.iter().max(), Some(&255), "{kind:?} rainbow: {c:?}");
                assert!(*c.iter().min().unwrap() <= 1, "{kind:?} rainbow: {c:?}");
            }
            // Palette: every LED is the base's blend of the two colours at its place, at full brightness (the floor
            // glow takes the base's colour, so nothing washes it toward one colour).
            let (engine, out) = shoot(kind, ColorMode::Palette, zone);
            let painter = Painter::new(
                &engine,
                &full,
                &config(kind, ColorMode::Palette),
                &tuning,
                false,
                1.0,
            );
            for (i, &color) in out.iter().enumerate() {
                let (u, v) = led_place(zone, i, false);
                let want = match kind {
                    EffectKind::Performance => painter.place_color(u, v),
                    EffectKind::Pulse => painter.flow(((u - 0.5) * (u - 0.5) + v * v).sqrt()).1,
                    _ => painter.flow(u - 0.5 + v * tuning.flow_diagonal).1,
                };
                assert!(
                    near(color, want.packed(), 1),
                    "{kind:?} palette LED {i}: {:?} vs {:?}",
                    channels(color),
                    channels(want.packed())
                );
            }
            // The accent: the accent everywhere (unchanged).
            let (_, out) = shoot(kind, ColorMode::Accent, zone);
            assert!(out.iter().all(|&color| color == palette().accent.packed()));
        }
    }
    // 表演 in the rainbow on a strip: each LED is exactly the rainbow hue of its place.
    let (engine, out) = shoot(EffectKind::Performance, ColorMode::Rainbow, &strip(20));
    for (i, &color) in out.iter().enumerate() {
        let u = i as f32 / 19.0;
        let hue = Rgb::hue(engine.drift as f32 + tuning.rainbow_span_deg * u);
        let want = channels(hue.packed());
        let got = channels(color);
        assert!(
            got.iter().zip(want).all(|(&g, w)| (g - w).abs() <= 1),
            "LED {i}: {got:?} vs {want:?}"
        );
    }
    // The palette flow shows both colours in its floor (the old accent floor turned every LED blue).
    let (_, out) = shoot(EffectKind::Flow, ColorMode::Palette, &strip(20));
    assert!(out
        .iter()
        .any(|&color| channels(color)[0] > channels(color)[2]));
    assert!(out
        .iter()
        .any(|&color| channels(color)[2] > channels(color)[0]));
}

/// 表演: the light above the floor glow of a single light and the brightest LED of a strip right after `frame_beat`.
fn single_and_strip_after(engine: &mut EffectEngine, frame_beat: BeatFrame, dt: f32) -> (i32, i32) {
    let config = config(EffectKind::Performance, ColorMode::Accent);
    let silent = [0.0f32; 48];
    engine.advance(
        dt,
        &level(&silent),
        &frame_beat,
        &config,
        &EffectTuning::DEFAULT,
    );
    let single = brightness(draw(engine, &single(), &config, false)[0])
        - brightness(performance_single_floor(engine, ColorMode::Accent));
    let leds = draw(engine, &strip(30), &config, false);
    (single, brightness(leds[brightest(&leds)]))
}

fn drum(kick: bool, strength: f32) -> BeatFrame {
    let mut frame_beat = QUIET;
    if kick {
        frame_beat.low = onset(strength);
    } else {
        frame_beat.mid = onset(strength);
    }
    frame_beat
}

/// 表演: one frame of `dt` with `frame_beat`; the drum events it launched, as (group, lights single lights).
fn drum_events_of(
    engine: &mut EffectEngine,
    frame_beat: BeatFrame,
    dt: f32,
    tuning: &EffectTuning,
) -> Vec<(u8, bool)> {
    let config = config(EffectKind::Performance, ColorMode::Accent);
    let silent = [0.0f32; 48];
    let launched = engine.launched;
    engine.advance(dt, &level(&silent), &frame_beat, &config, tuning);
    engine
        .events
        .iter()
        .filter(|event| event.alive && event.group != HIGH && event.seed >= launched)
        .map(|event| (event.group, event.single))
        .collect()
}

/// 表演: one frame with `frame_beat`; whether a drum hit of it lit single lights.
fn hit_lights_single(
    engine: &mut EffectEngine,
    frame_beat: BeatFrame,
    dt: f32,
    tuning: &EffectTuning,
) -> bool {
    drum_events_of(engine, frame_beat, dt, tuning)
        .iter()
        .any(|&(_, single)| single)
}

#[test]
fn a_single_light_takes_every_drum_hit_under_the_budget() {
    let t = EffectTuning::DEFAULT;
    assert!(t.performance_single_hits_per_minute > 0.0);
    // Hits at 90 % of the budget for three windows, weak and strong mixed: every one lights the single light, and
    // the strip as before.
    let dt = 1.0 / 60.0;
    let every = (60.0 / (t.performance_single_hits_per_minute * 0.9) / dt).round() as usize;
    let mut engine = EffectEngine::new();
    let mut hits = 0;
    for frame in 0..(3.0 * SINGLE_RATE_WINDOW_SECONDS as f32 / dt) as usize {
        if frame % every != 0 {
            drum_events_of(&mut engine, QUIET, dt, &t);
            continue;
        }
        let strength = if hits % 3 == 0 { 0.02 } else { 0.9 };
        let (single, strip) =
            single_and_strip_after(&mut engine, drum(hits % 2 == 0, strength), dt);
        assert!(strip > 200, "hit {hits}: the strip takes every hit");
        let newest = engine
            .events
            .iter()
            .filter(|event| event.alive)
            .max_by_key(|event| event.seed)
            .unwrap();
        assert!(
            newest.single && single > 0,
            "hit {hits} (strength {strength}) lights the single light"
        );
        hits += 1;
    }
    assert!(hits > 400, "{hits}");
}

#[test]
fn dense_drums_light_a_single_light_with_only_the_strongest_at_the_budget() {
    let t = EffectTuning::DEFAULT;
    let budget = t.performance_single_hits_per_minute;
    // A kick and a snare on every 6th frame at 60 fps: 1200 hits per minute, six times the budget, with strengths
    // spread evenly over 0..1 in a scrambled order.
    let dt = 1.0 / 60.0;
    let minutes = 4;
    let mut engine = EffectEngine::new();
    let (mut total, mut lit) = (0usize, 0usize);
    let (mut all_strength, mut lit_strength) = (0.0f32, 0.0f32);
    let mut weakest_lit = f32::INFINITY;
    for frame in 0..minutes * 60 * 60 {
        let mut frame_beat = QUIET;
        let strength = |salt: u32| hash_unit(frame as u32, salt);
        if frame % 6 == 0 {
            frame_beat.low = onset(strength(1));
            frame_beat.mid = onset(strength(2));
        }
        let events = drum_events_of(&mut engine, frame_beat, dt, &t);
        // Counted from the second minute on (from then on the budget is that of a full window).
        if frame < 60 * 60 {
            continue;
        }
        for (group, single) in events {
            let strength = strength(if group == LOW { 1 } else { 2 });
            total += 1;
            all_strength += strength;
            if single {
                lit += 1;
                lit_strength += strength;
                weakest_lit = weakest_lit.min(strength);
            }
        }
    }
    let counted = (minutes - 1) as f32;
    assert_eq!(total as f32 / counted, 1200.0);
    let per_minute = lit as f32 / counted;
    assert!(
        (per_minute - budget).abs() < budget * 0.1,
        "{per_minute} single-light hits per minute against a budget of {budget}"
    );
    // The lit ones are the strong ones: the strongest sixth of an even spread starts at about 5/6.
    assert!(all_strength / (total as f32) < 0.6);
    assert!(
        lit_strength / lit as f32 > 0.85,
        "{}",
        lit_strength / lit as f32
    );
    assert!(weakest_lit > 0.7, "{weakest_lit}");
}

#[test]
fn a_single_light_has_no_minimal_gap() {
    let t = EffectTuning::DEFAULT;
    for fps in [30usize, 60, 144] {
        let dt = 1.0 / fps as f32;
        let mut engine = EffectEngine::new();
        // Strong hits on consecutive frames all light it.
        for kick in [true, false, true] {
            assert!(
                hit_lights_single(&mut engine, drum(kick, 1.0), dt, &t),
                "{fps} fps"
            );
        }
        // A kick and a snare in the same frame both light it.
        let mut both = drum(true, 1.0);
        both.mid = onset(1.0);
        let events = drum_events_of(&mut engine, both, dt, &t);
        assert_eq!(events.len(), 2, "{fps} fps");
        assert!(events.iter().all(|&(_, single)| single), "{fps} fps");
    }
    // A budget of 0 lights none.
    let off = EffectTuning {
        performance_single_hits_per_minute: 0.0,
        ..EffectTuning::DEFAULT
    };
    let mut engine = EffectEngine::new();
    assert!(!hit_lights_single(
        &mut engine,
        drum(true, 1.0),
        1.0 / 60.0,
        &off
    ));
}

#[test]
fn reset_empties_the_single_light_window() {
    let t = EffectTuning::DEFAULT;
    let dt = 1.0 / 60.0;
    let mut engine = EffectEngine::new();
    // A minute of strong hits on every frame: far over the budget.
    for _ in 0..(SINGLE_RATE_WINDOW_SECONDS as f32 / dt) as usize {
        hit_lights_single(&mut engine, drum(true, 1.0), dt, &t);
    }
    assert!(engine.single_window.len() > 1000);
    let capacity = engine.single_window.capacity();
    // So a weak hit is not among the strongest.
    assert!(!hit_lights_single(&mut engine, drum(true, 0.01), dt, &t));
    engine.reset();
    assert!(engine.single_window.is_empty());
    assert_eq!(engine.single_window.capacity(), capacity);
    // After a reset the same weak hit lights it again.
    assert!(hit_lights_single(&mut engine, drum(true, 0.01), dt, &t));
}

#[test]
fn the_single_light_window_keeps_its_memory() {
    // Hits on every frame at 1000 frames per second for longer than the window: the window never grows past its
    // capacity (no allocation after the first frame).
    let tuning = EffectTuning::DEFAULT;
    let mut engine = EffectEngine::new();
    let capacity = engine.single_window.capacity();
    assert!(capacity >= SINGLE_RATE_CAPACITY);
    let mut both = drum(true, 1.0);
    both.mid = onset(0.5);
    for _ in 0..70_000 {
        drum_events_of(&mut engine, both, 0.001, &tuning);
    }
    assert_eq!(engine.single_window.capacity(), capacity);
    assert!(engine.single_window.len() <= SINGLE_RATE_CAPACITY);
}

/// Offline measurement (not run by default): the single-light rate of 表演 on real songs. `MOE_ONSET_DUMPS` names a
/// folder of `tNN.bands.onsets` files written by the `player-visualizer` example `bands_dump` at 60 frames per second
/// (per frame 12 f32; the kick is the low group, columns 0–1, the snare columns 9–10). Each song runs through a fresh
/// engine; it prints per song the drum hits per minute and the single-light hits per minute.
#[test]
#[ignore]
fn measure_single_light_rate_on_dumped_onsets() {
    let Ok(folder) = std::env::var("MOE_ONSET_DUMPS") else {
        return;
    };
    let mut paths: Vec<_> = std::fs::read_dir(&folder)
        .expect("read the folder")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.to_string_lossy().ends_with(".bands.onsets"))
        .collect();
    paths.sort();
    let tuning = EffectTuning::DEFAULT;
    let config = config(EffectKind::Performance, ColorMode::Accent);
    let silent = [0.0f32; 48];
    let dt = 1.0 / 60.0;
    let (mut all_minutes, mut all_hits, mut all_lit) = (0.0f64, 0usize, 0usize);
    for path in &paths {
        let bytes = std::fs::read(path).expect("read a dump");
        let values: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let mut engine = EffectEngine::new();
        let (mut hits, mut lit) = (0usize, 0usize);
        let frames = values.chunks_exact(12);
        let minutes = frames.len() as f64 / 60.0 / 60.0;
        for row in frames {
            let beat = |at: usize| GroupBeat {
                onset: row[at] > 0.5,
                strength: row[at + 1],
                energy: row[at + 2],
            };
            let drums = DrumFrame {
                kick: beat(0),
                snare: beat(9),
            };
            let frame_beat = BeatFrame {
                low: beat(0),
                mid: beat(3),
                high: beat(6),
            };
            let launched = engine.launched;
            engine.advance_with_voice(
                dt,
                &level(&silent),
                &frame_beat,
                &drums,
                &VoiceInput::SILENT,
                &config,
                &tuning,
            );
            for event in engine
                .events
                .iter()
                .filter(|event| event.alive && event.group != HIGH && event.seed >= launched)
            {
                hits += 1;
                lit += usize::from(event.single);
            }
        }
        println!(
            "{}: {:.1} min, drum hits {:.0}/min, single light {:.0}/min",
            path.file_name().unwrap().to_string_lossy(),
            minutes,
            hits as f64 / minutes,
            lit as f64 / minutes
        );
        all_minutes += minutes;
        all_hits += hits;
        all_lit += lit;
    }
    println!(
        "all {} songs: {:.1} min, drum hits {:.0}/min, single light {:.0}/min",
        paths.len(),
        all_minutes,
        all_hits as f64 / all_minutes,
        all_lit as f64 / all_minutes
    );
}

/// The tuning whose base light is lit in silence too and whose troughs in 表演 lie above the floor glow: the values
/// the first fingerprints below were taken with, before silence became the floor glow alone (`quiet_level` 0) and
/// 表演's troughs came down to it (`performance_base` 0). The floor glow itself is the same.
fn lit_base() -> EffectTuning {
    EffectTuning {
        quiet_level: 0.45,
        performance_base: 0.12,
        ..EffectTuning::DEFAULT
    }
}

/// FNV-1a over 表演's frames in `mode` under `tuning` on a strip, a single light and a matrix: the music of
/// [`perform`] with a voice, every tenth frame of four seconds.
fn performance_fingerprint(mode: ColorMode, tuning: &EffectTuning) -> u64 {
    effect_fingerprint(EffectKind::Performance, mode, tuning)
}

/// FNV-1a over the frames of `kind` in `mode` under `tuning`, as [`performance_fingerprint`] takes them.
fn effect_fingerprint(kind: EffectKind, mode: ColorMode, tuning: &EffectTuning) -> u64 {
    let config = config(kind, mode);
    let mut engine = EffectEngine::new();
    let zones = [strip(30), single(), full_matrix(21, 6)];
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    perform_tuned(&mut engine, &config, tuning, 60, 240, |engine, frame| {
        if frame % 10 != 0 {
            return;
        }
        for zone in &zones {
            for reversed in [false, true] {
                let mut out = vec![0u32; zone.leds_count as usize];
                engine.render_zone(zone, &palette(), &config, tuning, reversed, 1.0, &mut out);
                for color in out {
                    for byte in color.to_le_bytes() {
                        hash ^= u64::from(byte);
                        hash = hash.wrapping_mul(0x0100_0000_01b3);
                    }
                }
            }
        }
    });
    hash
}

#[test]
fn performance_in_the_accent_and_the_rainbow_is_unchanged() {
    // The frames of 表演 in the accent and the rainbow modes from before the palette's base took both colours and
    // every palette layer took the colour of its cell: only the palette changed. Taken again when the default
    // `performance_base_waves` went from 1 to 2 (the owner's choice), which moves the base wave in every mode.
    // With the base lit as it was then ([`lit_base`]) the frames are still those; the defaults (silence is the floor
    // glow alone, the troughs stay at it) have frames of their own.
    for (tuning, accent, rainbow) in [
        (
            lit_base(),
            0x650a_110c_ccb0_ab89u64,
            0xa75f_1699_fb12_211du64,
        ),
        (
            EffectTuning::DEFAULT,
            0xe01a_cd8b_0574_9579,
            0xe423_c273_6177_63d1,
        ),
    ] {
        assert_eq!(
            performance_fingerprint(ColorMode::Accent, &tuning),
            accent,
            "quiet level {}",
            tuning.quiet_level
        );
        assert_eq!(
            performance_fingerprint(ColorMode::Rainbow, &tuning),
            rainbow,
            "quiet level {}",
            tuning.quiet_level
        );
    }
}

#[test]
fn the_other_effects_outside_the_palette_are_unchanged() {
    // The frames of every effect in the accent and the rainbow modes, and of 頻譜 in every mode (it keeps its own
    // colouring), from before the palette's base blended its two colours: only the palette changed. The first
    // number is with the base lit as it was then ([`lit_base`]), the second with the defaults (silence is the floor
    // glow alone); 頻譜 has no base light, so its frames are the same under both.
    let expected = [
        (
            EffectKind::Flow,
            ColorMode::Accent,
            0x2b4c_9581_8b57_a011u64,
            0x6201_ffbd_7764_879du64,
        ),
        (
            EffectKind::Flow,
            ColorMode::Rainbow,
            0x6ce3_bb6a_1cf6_e685,
            0x81b1_b1ad_3b38_e42d,
        ),
        (
            EffectKind::Pulse,
            ColorMode::Accent,
            0x2566_71ee_0575_78c5,
            0xd374_b393_2682_c941,
        ),
        (
            EffectKind::Pulse,
            ColorMode::Rainbow,
            0x2879_acbb_a30a_34a5,
            0x2589_aed8_44da_88f5,
        ),
        (
            EffectKind::Comet,
            ColorMode::Accent,
            0xf08d_f468_0558_0a05,
            0xf49c_0150_e5d3_e2e9,
        ),
        (
            EffectKind::Comet,
            ColorMode::Rainbow,
            0x1b10_0040_6ceb_027d,
            0x6900_293a_cb2d_b349,
        ),
        (
            EffectKind::Spectrum,
            ColorMode::Accent,
            0xed2c_a688_e9b1_48d9,
            0xed2c_a688_e9b1_48d9,
        ),
        (
            EffectKind::Spectrum,
            ColorMode::Palette,
            0x08b8_11e2_7acd_18ed,
            0x08b8_11e2_7acd_18ed,
        ),
        (
            EffectKind::Spectrum,
            ColorMode::Rainbow,
            0xc67b_f5f8_4b14_42f9,
            0xc67b_f5f8_4b14_42f9,
        ),
    ];
    for (kind, mode, lit, default) in expected {
        assert_eq!(
            effect_fingerprint(kind, mode, &lit_base()),
            lit,
            "{kind:?} {mode:?} with the base lit"
        );
        assert_eq!(
            effect_fingerprint(kind, mode, &EffectTuning::DEFAULT),
            default,
            "{kind:?} {mode:?}"
        );
    }
}

/// The place `u` / `v` the painter gives LED `led` of `zone` (a single light the canvas centre; a strip along its
/// length; a full matrix, wider than tall, along its rows), as `Painter::cell` works it out.
fn led_place(zone: &Zone, led: usize, reversed: bool) -> (f32, f32) {
    let (long, short, along, across) = match zone_kind(zone) {
        ZoneKind::Single => return (0.5, 0.0),
        ZoneKind::Linear => (zone.leds_count as usize, 1, led, 0),
        ZoneKind::Matrix => {
            let matrix = zone.matrix.as_ref().unwrap();
            let width = matrix.width as usize;
            assert!(width >= matrix.height as usize);
            (width, matrix.height as usize, led % width, led / width)
        }
    };
    let along = if reversed { long - 1 - along } else { along };
    let pitch = (long.max(2) - 1) as f32;
    (
        along as f32 / pitch,
        (across as f32 - (short - 1) as f32 * 0.5) / pitch,
    )
}

#[test]
fn the_palette_blends_its_two_colours_between_the_crests() {
    // The shared rule of the flow and 表演's base: the accent at even crests, the secondary colour at odd ones, an
    // even blend in the troughs, smooth in between.
    let tuning = EffectTuning::DEFAULT;
    let colors = palette();
    let half = colors.accent.mix(colors.secondary, 0.5).packed();
    let mut engine = EffectEngine::new();
    let silent = [0.0f32; 48];
    for kind in [EffectKind::Performance, EffectKind::Flow] {
        let config = config(kind, ColorMode::Palette);
        engine.advance(0.3, &level(&silent), &QUIET, &config, &tuning);
        let painter = Painter::new(&engine, &colors, &config, &tuning, false, 1.0);
        for crest in [-2.0f32, 0.0, 2.0, 4.0] {
            assert_eq!(painter.palette_wave(crest).packed(), colors.accent.packed());
            assert_eq!(
                painter.palette_wave(crest + 1.0).packed(),
                colors.secondary.packed()
            );
            for trough in [crest + 0.5, crest + 1.5] {
                assert!(
                    near(painter.palette_wave(trough).packed(), half, 1),
                    "{trough}"
                );
            }
        }
        // Between a crest and a trough it is strictly between the two colours, and moves steadily from one to the
        // other (the red channel: the accent 40, the secondary colour 255).
        let mut last = channels(painter.palette_wave(0.0).packed())[0];
        for step in 1..=100 {
            let red = channels(painter.palette_wave(step as f32 / 100.0).packed())[0];
            assert!(red >= last, "{step}: {red} after {last}");
            assert!(red - last <= 6, "{step}: {red} after {last}");
            last = red;
        }
        assert_eq!(last, 255);
        // The flow's floor glow takes the base's colour; 表演's layers take `place_color`, the base's colour there.
        for s in [-0.7f32, -0.25, 0.0, 0.1, 0.45, 0.8] {
            let (_, color, floor) = painter.flow(s);
            assert_eq!(color.packed(), floor.packed(), "{s}");
        }
        for (u, v) in [
            (0.0f32, 0.0f32),
            (0.3, 0.1),
            (0.5, 0.0),
            (0.9, -0.2),
            (1.0, 0.0),
        ] {
            assert_eq!(
                painter.place_color(u, v).packed(),
                painter.palette_wave(painter.base_place(u, v)).packed()
            );
        }
    }
}

#[test]
fn the_palette_colour_never_jumps_while_the_base_flows() {
    // No beats, no voice: the base and the floor glow alone, flowing in small steps past several whole phases
    // (1.0, 2.0, 3.0 and the wrap at 2 among them). The colour of every LED changes only a little from one frame to
    // the next: no LED jumps from one colour to the other, at a trough or when the phase wraps.
    let bands = [0.4f32; 48];
    let dt = 1.0 / 240.0;
    let mut kinds = vec![EffectKind::Performance];
    kinds.extend(MOVING);
    for kind in kinds {
        for waves in [1.0f32, 2.0] {
            let tuning = EffectTuning {
                performance_base_waves: waves,
                performance_base_cycles: 0.6,
                ..EffectTuning::DEFAULT
            };
            let config = config(kind, ColorMode::Palette);
            let mut engine = EffectEngine::new();
            let zone = strip(60);
            let phase = |engine: &EffectEngine| match kind {
                EffectKind::Performance => engine.base_phase,
                _ => engine.phase,
            };
            let mut previous: Option<Vec<u32>> = None;
            let mut frames = 0;
            while phase(&engine) < 4.5 {
                frames += 1;
                assert!(frames < 200_000, "{kind:?} {waves}: the base does not flow");
                engine.advance(dt, &level(&bands), &QUIET, &config, &tuning);
                let mut out = vec![0u32; 60];
                engine.render_zone(&zone, &palette(), &config, &tuning, false, 1.0, &mut out);
                if let Some(before) = &previous {
                    for i in 0..60 {
                        assert!(
                            near(before[i], out[i], 4),
                            "{kind:?} {waves}: LED {i} jumped {:?} -> {:?} at phase {:.4}",
                            channels(before[i]),
                            channels(out[i]),
                            phase(&engine)
                        );
                    }
                }
                previous = Some(out);
            }
        }
    }
}

#[test]
fn the_default_palette_performance_always_shows_both_colours() {
    // Default tuning: two waves across the canvas always hold a crest of each colour, so at every moment some place
    // of the strip is (nearly) the accent and some (nearly) the secondary colour, through more than two whole palette
    // periods of the base phase.
    let tuning = EffectTuning::DEFAULT;
    let bands = [0.4f32; 48];
    let config = config(EffectKind::Performance, ColorMode::Palette);
    let colors = palette();
    for leds in [12usize, 60] {
        let mut engine = EffectEngine::new();
        let zone = strip(leds as u32);
        let mut frames = 0;
        while engine.base_phase < 4.5 {
            frames += 1;
            assert!(frames < 100_000, "{leds}: the base does not flow");
            engine.advance(1.0 / 60.0, &level(&bands), &QUIET, &config, &tuning);
            let painter = Painter::new(&engine, &colors, &config, &tuning, false, 1.0);
            let places: Vec<u32> = (0..leds)
                .map(|i| {
                    let (u, v) = led_place(&zone, i, false);
                    painter.place_color(u, v).packed()
                })
                .collect();
            // Within one LED of a crest the blend has barely left its colour.
            let tolerance = if leds == 12 { 40 } else { 4 };
            let phase = engine.base_phase;
            assert!(
                places
                    .iter()
                    .any(|&c| near(c, colors.accent.packed(), tolerance)),
                "{leds}: no accent at phase {phase:.4}"
            );
            assert!(
                places
                    .iter()
                    .any(|&c| near(c, colors.secondary.packed(), tolerance)),
                "{leds}: no secondary colour at phase {phase:.4}"
            );
        }
    }
}

/// `color` taken apart as `a × base + w × white` (0..255 channels): `Some((a, w))` when it is that, within rounding,
/// with `a` and `w` not negative; channels at 255 (the cap) only have to reach it. `None` when it is not (a mix with
/// another hue), and `Some((0, 0))` when too few channels are below the cap to tell.
fn base_and_white(color: u32, base: Rgb) -> Option<(f32, f32)> {
    let c = channels(color).map(|c| c as f32);
    let b = [base.r, base.g, base.b].map(|b| b * 255.0);
    let free: Vec<usize> = (0..3).filter(|&i| c[i] < 254.5).collect();
    if free.len() < 2 {
        return Some((0.0, 0.0));
    }
    // Least squares over the uncapped channels: c = a·b + w·255.
    let (mut sbb, mut sb, mut sbc, mut sc) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for &i in &free {
        sbb += b[i] * b[i];
        sb += b[i];
        sbc += b[i] * c[i];
        sc += c[i];
    }
    // A plain multiple of the base (no white) first: near-grey blends make the fit with white ill-conditioned.
    let scale = sbc / sbb.max(1e-6);
    if (0..3).all(|i| (c[i] - scale * b[i]).abs() <= 1.5) {
        return Some((scale, 0.0));
    }
    let n = free.len() as f32;
    let det = sbb * n - sb * sb;
    if det.abs() < 1.0 {
        // The uncapped channels of the base are equal (a blend can make them so): base and white look alike.
        return Some((0.0, 0.0));
    }
    let a = (sbc * n - sb * sc) / det;
    let w = (sbb * sc - sb * sbc) / det / 255.0;
    if a < -0.02 || w < -0.01 {
        return None;
    }
    // Rounding moves every channel by up to half a step, so two uncapped channels give the slope `a` only to within
    // one step over the distance between them in the base; the capped channel may fall short of the cap by what that
    // makes at its own distance from them (a near-grey blend has them close together).
    let low = free.iter().map(|&i| b[i]).fold(f32::MAX, f32::min);
    let high = free.iter().map(|&i| b[i]).fold(f32::MIN, f32::max);
    let slope_slack = 1.0 / (high - low).max(1e-3);
    for i in 0..3 {
        let want = a * b[i] + w * 255.0;
        let fits = if free.contains(&i) {
            (c[i] - want).abs() <= 1.5
        } else {
            want + slope_slack * (b[i] - sb / n).abs() >= 253.0
        };
        if !fits {
            return None;
        }
    }
    Some((a, w))
}

#[test]
fn every_palette_cell_of_performance_is_its_base_colour_with_white_whatever_the_drums() {
    // Dark palette colours, so the layers rarely reach the cap and all three channels can be checked.
    let colors = Palette {
        accent: Rgb::from_bytes(20, 50, 120),
        secondary: Rgb::from_bytes(120, 55, 10),
        ..palette()
    };
    let bands = [0.5f32; 48];
    let dt = 1.0 / 60.0;
    for waves in [1.0, 2.0] {
        let tuning = EffectTuning {
            performance_base_waves: waves,
            ..EffectTuning::DEFAULT
        };
        let config = config(EffectKind::Performance, ColorMode::Palette);
        let mut engine = EffectEngine::new();
        let zones = [strip(60), full_matrix(21, 6), single()];
        let (mut checked, mut capped, mut lit_by_drums) = (0usize, 0usize, 0usize);
        for frame in 0..360 {
            // Dense drums: a kick every 6 frames, a snare every 9, a high onset every 4, high energy throughout
            // (the twinkles), and a singing voice.
            let mut frame_beat = beat(frame % 6 == 0, frame % 9 == 0, frame % 4 == 0);
            frame_beat.high.energy = 0.8;
            engine.advance_with_voice(
                dt,
                &level(&bands),
                &frame_beat,
                &drums_of(&frame_beat),
                &melody(frame as f32 * dt),
                &config,
                &tuning,
            );
            if frame % 5 != 0 {
                continue;
            }
            let quiet_floor = tuning.glow_min * 255.0 * 1.2;
            for zone in &zones {
                for reversed in [false, true] {
                    let painter = Painter::new(&engine, &colors, &config, &tuning, reversed, 1.0);
                    let mut out = vec![0u32; zone.leds_count as usize];
                    engine.render_zone(zone, &colors, &config, &tuning, reversed, 1.0, &mut out);
                    for (i, &color) in out.iter().enumerate() {
                        // Every layer of a cell takes the base colour of its place, so the cell is that colour
                        // with white mixed in: a drum hit only brightens it.
                        let (u, v) = led_place(zone, i, reversed);
                        let base = painter.place_color(u, v);
                        let parts = base_and_white(color, base).unwrap_or_else(|| {
                            panic!(
                                "waves {waves} frame {frame} {} LED {i}: {:?} is not {:?} with white",
                                zone.leds_count,
                                channels(color),
                                channels(base.packed())
                            )
                        });
                        if parts == (0.0, 0.0) {
                            capped += 1;
                            continue;
                        }
                        checked += 1;
                        // Brighter than the base alone can be: a drum hit, a twinkle or a sparkle is in it.
                        if channels(color).iter().max().copied().unwrap_or(0) as f32
                            > 2.0 * quiet_floor + 60.0
                        {
                            lit_by_drums += 1;
                        }
                    }
                }
            }
        }
        assert!(
            capped * 20 < checked,
            "waves {waves}: {capped} capped of {checked}"
        );
        assert!(
            lit_by_drums * 10 > checked,
            "waves {waves}: only {lit_by_drums} of {checked} lit by the drums"
        );
    }
}

// ---- 表演's parts (聲部) ----

/// Which inputs of the scripted music reach the engine: the drum hits, the sung melody and the highs (their onsets
/// and their energy).
#[derive(Clone, Copy, Debug)]
struct Feed {
    drums: bool,
    voice: bool,
    highs: bool,
}

const FED: Feed = Feed {
    drums: true,
    voice: true,
    highs: true,
};

const UNFED: Feed = Feed {
    drums: false,
    voice: false,
    highs: false,
};

/// Frame `frame` (1-based, 60 fps) of the music of [`perform`]: a kick every half second, a high onset a sixth of a
/// second after each (never on a snare's frame), a snare every second from one third, a steady high energy and the
/// melody, each only when `feed` lets it through.
fn feed_frame(engine: &mut EffectEngine, config: &EffectConfig, frame: usize, feed: Feed) {
    feed_frame_tuned(engine, config, &EffectTuning::DEFAULT, frame, feed);
}

/// [`feed_frame`] with a tuning of its own.
fn feed_frame_tuned(
    engine: &mut EffectEngine,
    config: &EffectConfig,
    tuning: &EffectTuning,
    frame: usize,
    feed: Feed,
) {
    let t = frame as f32 / 60.0;
    let bands = [0.2 + 0.15 * (t * 1.3).sin(); 48];
    let mut frame_beat = beat(
        frame.is_multiple_of(30),
        frame % 60 == 20,
        feed.highs && frame % 30 == 10,
    );
    if feed.highs {
        frame_beat.high.energy = 0.6;
    }
    let drums = if feed.drums {
        drums_of(&frame_beat)
    } else {
        DrumFrame::default()
    };
    let voice = if feed.voice {
        melody(t)
    } else {
        VoiceInput::SILENT
    };
    engine.advance_with_voice(
        1.0 / 60.0,
        &level(&bands),
        &frame_beat,
        &drums,
        &voice,
        config,
        tuning,
    );
}

/// One frame on a strip, a matrix and a single light, one after another.
fn shots(engine: &EffectEngine, config: &EffectConfig) -> Vec<u32> {
    let mut out = draw(engine, &strip(20), config, false);
    out.extend(draw(engine, &full_matrix(8, 4), config, false));
    out.extend(draw(engine, &single(), config, false));
    out
}

/// Every frame of a run of `frames`, with the parts and the feed of each frame from `plan`.
fn run_parts(
    kind: EffectKind,
    mode: ColorMode,
    frames: usize,
    mut plan: impl FnMut(usize) -> (PerformanceParts, Feed),
    mut check: impl FnMut(&EffectEngine, usize),
) -> Vec<Vec<u32>> {
    let mut engine = EffectEngine::new();
    let mut out = Vec::new();
    for frame in 1..=frames {
        let (parts, feed) = plan(frame);
        let config = EffectConfig {
            parts,
            ..config(kind, mode)
        };
        feed_frame(&mut engine, &config, frame, feed);
        check(&engine, frame);
        out.push(shots(&engine, &config));
    }
    out
}

/// The live drum hits and the live sparkles.
fn live_groups(engine: &EffectEngine) -> (usize, usize) {
    let alive = || engine.events.iter().filter(|event| event.alive);
    let drums = alive().filter(|event| event.group != HIGH).count();
    (drums, alive().count() - drums)
}

#[test]
fn performance_parts_default_on() {
    assert_eq!(PerformanceParts::default(), PerformanceParts::ALL);
    assert_eq!(EffectConfig::default().parts, PerformanceParts::ALL);
    let all = PerformanceParts::ALL;
    assert!(all.drums && all.voice && all.shimmer);
    let none = PerformanceParts::NONE;
    assert!(!none.drums && !none.voice && !none.shimmer);
}

#[test]
fn a_performance_part_that_is_off_is_gone_and_the_others_stay_pixel_for_pixel() {
    let parts_of = |drums: bool, voice: bool, shimmer: bool| PerformanceParts {
        drums,
        voice,
        shimmer,
    };
    // (the parts drawn, the feed that draws the same picture with every part on)
    let cases = [
        (
            parts_of(false, true, true),
            Feed {
                drums: false,
                ..FED
            },
        ),
        (
            parts_of(true, false, true),
            Feed {
                voice: false,
                ..FED
            },
        ),
        (
            parts_of(true, true, false),
            Feed {
                highs: false,
                ..FED
            },
        ),
        (PerformanceParts::NONE, UNFED),
    ];
    for mode in MODES {
        let full = run_parts(
            EffectKind::Performance,
            mode,
            180,
            |_| (PerformanceParts::ALL, FED),
            |_, _| {},
        );
        for (parts, feed) in cases {
            let drawn = run_parts(
                EffectKind::Performance,
                mode,
                180,
                |_| (parts, FED),
                |engine, frame| {
                    let (drums, highs) = live_groups(engine);
                    if !parts.drums {
                        assert_eq!(drums, 0, "{mode:?} {parts:?} frame {frame}: a drum hit");
                    }
                    if !parts.shimmer {
                        assert_eq!(highs, 0, "{mode:?} {parts:?} frame {frame}: a sparkle");
                    }
                    if !parts.voice {
                        assert_eq!(engine.voice().0, 0.0, "{mode:?} {parts:?}: a voice glow");
                    }
                },
            );
            let expected = run_parts(
                EffectKind::Performance,
                mode,
                180,
                |_| (PerformanceParts::ALL, feed),
                |_, _| {},
            );
            assert_eq!(
                drawn, expected,
                "{mode:?} {parts:?}: the other layers changed"
            );
            assert_ne!(drawn, full, "{mode:?} {parts:?}: the part never showed");
        }
        // Every part off: the flowing base alone, as in silence without a voice.
        let plain = config(EffectKind::Performance, mode);
        let mut engine = EffectEngine::new();
        let mut base = Vec::new();
        perform(&mut engine, &plain, 60, 180, false, false, |engine, _| {
            base.push(shots(engine, &plain))
        });
        let bare = run_parts(
            EffectKind::Performance,
            mode,
            180,
            |_| (PerformanceParts::NONE, FED),
            |_, _| {},
        );
        assert_eq!(bare, base, "{mode:?}: more than the flowing base");
    }
}

#[test]
fn a_single_light_without_drums_shows_only_its_floor_glow() {
    for mode in MODES {
        let all = config(EffectKind::Performance, mode);
        let config = EffectConfig {
            parts: PerformanceParts {
                drums: false,
                ..PerformanceParts::ALL
            },
            ..all
        };
        let mut engine = EffectEngine::new();
        let mut with_drums = EffectEngine::new();
        let mut lit_with_drums = false;
        for frame in 1..=180 {
            feed_frame(&mut engine, &config, frame, FED);
            assert_eq!(
                draw(&engine, &single(), &config, false)[0],
                performance_single_floor(&engine, mode),
                "{mode:?} frame {frame}"
            );
            feed_frame(&mut with_drums, &all, frame, FED);
            lit_with_drums |= draw(&with_drums, &single(), &all, false)[0]
                != performance_single_floor(&with_drums, mode);
        }
        assert!(
            lit_with_drums,
            "{mode:?}: with the drums on the hits light it"
        );
    }
}

/// One part switched on (`true`) or off, with every other part on, and the feed that leaves only that part's input
/// out instead.
type Switch = fn(bool) -> (PerformanceParts, Feed);

const SWITCHES: [Switch; 3] = [
    |on| {
        (
            PerformanceParts {
                drums: on,
                ..PerformanceParts::ALL
            },
            Feed { drums: on, ..FED },
        )
    },
    |on| {
        (
            PerformanceParts {
                voice: on,
                ..PerformanceParts::ALL
            },
            Feed { voice: on, ..FED },
        )
    },
    |on| {
        (
            PerformanceParts {
                shimmer: on,
                ..PerformanceParts::ALL
            },
            Feed { highs: on, ..FED },
        )
    },
];

#[test]
fn switching_a_part_live_is_as_if_its_input_stopped_and_started() {
    // On for the first second, off for the next, on again for the last.
    let on = |frame: usize| !(61..=120).contains(&frame);
    for mode in MODES {
        for switch in SWITCHES {
            let name = switch(false).0;
            let toggled = run_parts(
                EffectKind::Performance,
                mode,
                180,
                |frame| (switch(on(frame)).0, FED),
                |_, _| {},
            );
            // What was lit before the switch fades as it would have (no cut, no jump), nothing builds up while
            // off, and the part is back with its next input.
            let fed = run_parts(
                EffectKind::Performance,
                mode,
                180,
                |frame| (PerformanceParts::ALL, switch(on(frame)).1),
                |_, _| {},
            );
            assert_eq!(toggled, fed, "{mode:?} {name:?}");
            let never_back = run_parts(
                EffectKind::Performance,
                mode,
                180,
                |frame| (switch(frame <= 60).0, FED),
                |_, _| {},
            );
            assert_ne!(
                toggled[120..],
                never_back[120..],
                "{mode:?} {name:?}: not back on"
            );
        }
    }
}

#[test]
fn the_performance_parts_change_no_other_effect() {
    for kind in [
        EffectKind::Flow,
        EffectKind::Pulse,
        EffectKind::Comet,
        EffectKind::Spectrum,
    ] {
        for mode in MODES {
            let all = run_parts(kind, mode, 120, |_| (PerformanceParts::ALL, FED), |_, _| {});
            let none = run_parts(
                kind,
                mode,
                120,
                |_| (PerformanceParts::NONE, FED),
                |_, _| {},
            );
            assert_eq!(all, none, "{kind:?} {mode:?}");
        }
    }
}

// ---- 表演: the voice glow's prototypes (the afterglow, the wider glow of a louder voice) ----

const SILENT_BANDS: [f32; 48] = [0.0; 48];

/// The afterglow turned on.
fn trailing() -> EffectTuning {
    EffectTuning {
        performance_voice_trail_seconds: 0.35,
        ..EffectTuning::DEFAULT
    }
}

/// One frame of silence in which only `voice` sounds.
fn sing(
    engine: &mut EffectEngine,
    dt: f32,
    voice: VoiceInput,
    config: &EffectConfig,
    tuning: &EffectTuning,
) {
    engine.advance_with_voice(
        dt,
        &level(&SILENT_BANDS),
        &QUIET,
        &drums_of(&QUIET),
        &voice,
        config,
        tuning,
    );
}

/// The zone without a floor glow (its clipping would skew the shapes).
fn draw_dark(
    engine: &EffectEngine,
    zone: &Zone,
    config: &EffectConfig,
    tuning: &EffectTuning,
) -> Vec<u32> {
    let mut out = vec![0u32; zone.leds_count as usize];
    engine.render_zone(
        zone,
        &palette(),
        config,
        &unlit(*tuning),
        false,
        1.0,
        &mut out,
    );
    out
}

/// What the voice adds to every LED: the picture of `engine` over that of `plain` (the same frames without a voice).
fn voice_light(
    engine: &EffectEngine,
    plain: &EffectEngine,
    zone: &Zone,
    config: &EffectConfig,
    tuning: &EffectTuning,
) -> Vec<i32> {
    draw_dark(engine, zone, config, tuning)
        .iter()
        .zip(draw_dark(plain, zone, config, tuning))
        .map(|(&lit, plain)| (brightness(lit) - brightness(plain)).max(0))
        .collect()
}

/// [`perform`] with a tuning of its own.
fn perform_tuned(
    engine: &mut EffectEngine,
    config: &EffectConfig,
    tuning: &EffectTuning,
    fps: usize,
    frames: usize,
    mut see: impl FnMut(&EffectEngine, usize),
) {
    assert_eq!(fps % 6, 0);
    let dt = 1.0 / fps as f32;
    for frame in 1..=frames {
        let t = frame as f32 / fps as f32;
        let bands = [0.2 + 0.15 * (t * 1.3).sin(); 48];
        let frame_beat = beat(
            frame % (fps / 2) == 0,
            frame % fps == fps / 3,
            frame % (fps / 2) == fps / 6,
        );
        engine.advance_with_voice(
            dt,
            &level(&bands),
            &frame_beat,
            &drums_of(&frame_beat),
            &melody(t),
            config,
            tuning,
        );
        see(engine, frame);
    }
}

#[test]
fn the_voice_prototypes_are_off_by_default_and_then_nothing_changes() {
    let tuning = EffectTuning::DEFAULT;
    assert_eq!(tuning.performance_voice_trail_seconds, 0.0);
    assert_eq!(tuning.performance_voice_trail_level, 0.6);
    assert_eq!(tuning.performance_voice_loud_width, 0.0);
    let zones = [strip(30), strip(12), single(), full_matrix(21, 6)];
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        let shots = |tuning: &EffectTuning| {
            let mut shots = Vec::new();
            let mut engine = EffectEngine::new();
            perform_tuned(&mut engine, &config, tuning, 60, 240, |engine, _| {
                assert_eq!(engine.voice_trail, [0.0; VOICE_TRAIL_CELLS]);
                assert_eq!(engine.voice_trail_peak, 0.0);
                for zone in &zones {
                    let mut out = vec![0u32; zone.leds_count as usize];
                    engine.render_zone(zone, &palette(), &config, tuning, false, 1.0, &mut out);
                    shots.push(out);
                }
            });
            shots
        };
        let reference = shots(&tuning);
        // The same frames as the entry that knows nothing of a tuning of its own.
        let mut old = Vec::new();
        let mut engine = EffectEngine::new();
        perform(&mut engine, &config, 60, 240, true, true, |engine, _| {
            for zone in &zones {
                old.push(draw(engine, zone, &config, false));
            }
        });
        assert_eq!(reference, old, "{mode:?}");
        // The afterglow's brightness alone is nothing without its time constant; a negative one is off too.
        for (level, seconds) in [(0.9, 0.0), (0.6, -1.0), (2.0, f32::NAN)] {
            let other = EffectTuning {
                performance_voice_trail_level: level,
                performance_voice_trail_seconds: seconds,
                ..tuning
            };
            assert_eq!(shots(&other), reference, "{mode:?} {level} {seconds}");
        }
        // Turned on and off again in the middle: from the next frame on the picture is the default one again.
        let mut engine = EffectEngine::new();
        let mut plain = EffectEngine::new();
        let dt = 1.0 / 60.0;
        for frame in 1..=180 {
            let voice = melody(frame as f32 * dt);
            let live = if (60..120).contains(&frame) {
                trailing()
            } else {
                tuning
            };
            sing(&mut engine, dt, voice, &config, &live);
            sing(&mut plain, dt, voice, &config, &tuning);
            if frame == 90 {
                assert!(engine.voice_trail_peak > 0.1);
            }
            if frame >= 120 {
                assert_eq!(engine.voice_trail_peak, 0.0);
                assert_eq!(
                    draw(&engine, &strip(30), &config, false),
                    draw(&plain, &strip(30), &config, false),
                    "{mode:?} frame {frame}"
                );
            }
        }
    }
}

#[test]
fn the_voice_glow_leaves_an_afterglow_that_fades() {
    let tuning = trailing();
    let dt = 1.0 / 60.0;
    for mode in MODES {
        let config = EffectConfig {
            rhythm: 0.0,
            ..config(EffectKind::Performance, mode)
        };
        let mut engine = EffectEngine::new();
        let mut plain = EffectEngine::new();
        let step = |engine: &mut EffectEngine, plain: &mut EffectEngine, voice: VoiceInput| {
            sing(engine, dt, voice, &config, &tuning);
            sing(plain, dt, VoiceInput::SILENT, &config, &tuning);
        };
        // A held note: the afterglow is the glow itself (on a strip long enough not to widen it), so the picture is
        // the one without an afterglow.
        for _ in 0..30 {
            step(&mut engine, &mut plain, sung(1.0, 0.2));
        }
        let (centre, width) = voice_glow(0.2, 1.0, &tuning);
        let held = (centre * (VOICE_TRAIL_CELLS - 1) as f32).round() as usize;
        for (index, &cell) in engine.voice_trail.iter().enumerate() {
            let du = (index as f32 / (VOICE_TRAIL_CELLS - 1) as f32 - centre) / width;
            let glow = engine.voice().0 * (-du * du).exp();
            assert!(
                (cell - glow).abs() < 2e-3,
                "{mode:?} cell {index}: {cell} {glow}"
            );
        }
        assert_eq!(
            draw_dark(&engine, &strip(41), &config, &tuning),
            draw_dark(&engine, &strip(41), &config, &EffectTuning::DEFAULT),
            "{mode:?}"
        );
        // The note jumps up: the glow glides away and what it left fades with the time constant.
        for _ in 0..15 {
            step(&mut engine, &mut plain, sung(1.0, 0.8));
        }
        let early = engine.voice_trail[held];
        let mut last = early;
        for _ in 0..21 {
            step(&mut engine, &mut plain, sung(1.0, 0.8));
            assert!(engine.voice_trail[held] < last, "{mode:?}");
            last = engine.voice_trail[held];
        }
        let late = engine.voice_trail[held];
        assert!(early > 0.3 && early < 1.0, "{mode:?}: {early}");
        assert!(
            (late / early - (-1.0f32).exp()).abs() < 0.01,
            "{mode:?}: {early} {late}"
        );
        // The lights: the LEDs the glow left and passed still glow, dimmer than the glow; without the afterglow
        // they are dark.
        let zone = strip(21);
        let with = voice_light(&engine, &plain, &zone, &config, &tuning);
        let without = voice_light(&engine, &plain, &zone, &config, &EffectTuning::DEFAULT);
        let now = peak(&with.iter().map(|&v| v as u32).collect::<Vec<_>>());
        assert!((14..=16).contains(&now), "{mode:?}: {with:?}");
        assert_eq!(with[now], without[now], "{mode:?}");
        for led in 3..=9 {
            assert!(
                with[led] > 0 && with[led] < with[now] / 2,
                "{mode:?} LED {led}: {with:?}"
            );
            assert_eq!(without[led], 0, "{mode:?} LED {led}: {without:?}");
        }
        // Its brightness is `performance_voice_trail_level` of what the glow left.
        let dimmer = EffectTuning {
            performance_voice_trail_level: 0.3,
            ..tuning
        };
        let half = voice_light(&engine, &plain, &zone, &config, &dimmer);
        assert!(
            (half[5] * 2 - with[5]).abs() <= 3 && half[5] > 0,
            "{mode:?}: {half:?} {with:?}"
        );
        // On a matrix it has the glow's shape across: brightest in the middle rows.
        let keys = full_matrix(21, 6);
        let blob = voice_light(&engine, &plain, &keys, &config, &tuning);
        assert!(
            blob[2 * 21 + 5] > blob[5] && blob[5] > 0,
            "{mode:?}: {blob:?}"
        );
        // A single light shows no voice at all, with or without it.
        assert_eq!(
            draw_dark(&engine, &single(), &config, &tuning),
            draw_dark(&plain, &single(), &config, &tuning),
            "{mode:?}"
        );
        // Silence: everything fades to the picture without a voice, and then the afterglow is empty.
        for _ in 0..180 {
            step(&mut engine, &mut plain, VoiceInput::SILENT);
        }
        assert_eq!(
            draw_dark(&engine, &zone, &config, &tuning),
            draw_dark(&plain, &zone, &config, &tuning),
            "{mode:?}"
        );
        for _ in 0..240 {
            step(&mut engine, &mut plain, VoiceInput::SILENT);
        }
        assert_eq!(engine.voice_trail_peak, 0.0, "{mode:?}");
        assert_eq!(engine.voice_trail, [0.0; VOICE_TRAIL_CELLS], "{mode:?}");
    }
}

/// The voice glow of `engine` in every cell of the afterglow (what a glow that stands still leaves there).
fn glow_cells(engine: &EffectEngine, tuning: &EffectTuning) -> [f32; VOICE_TRAIL_CELLS] {
    let (level, place) = engine.voice();
    let (centre, width) = voice_glow(place, level, tuning);
    std::array::from_fn(|index| {
        let du = (index as f32 / (VOICE_TRAIL_CELLS - 1) as f32 - centre) / width;
        level * (-du * du).exp()
    })
}

#[test]
fn the_afterglow_does_not_depend_on_the_frame_rate() {
    let zones = [strip(20), strip(12), single(), full_matrix(21, 6)];
    let wider = EffectTuning {
        performance_voice_loud_width: 0.1,
        ..trailing()
    };
    for (name, tuning) in [("afterglow", trailing()), ("and wider", wider)] {
        for mode in MODES {
            let config = config(EffectKind::Performance, mode);
            // Every thirtieth of a second: the afterglow and the glow; six times a second: the pictures.
            let shots = |fps: usize| {
                let mut shots = Vec::new();
                let mut trails = Vec::new();
                let mut engine = EffectEngine::new();
                perform_tuned(
                    &mut engine,
                    &config,
                    &tuning,
                    fps,
                    fps * 4,
                    |engine, frame| {
                        if frame % (fps / 30) == 0 {
                            trails.push((engine.voice_trail, glow_cells(engine, &tuning)));
                        }
                        if frame % (fps / 6) == 0 {
                            for zone in &zones {
                                let mut out = vec![0u32; zone.leds_count as usize];
                                engine.render_zone(
                                    zone,
                                    &palette(),
                                    &config,
                                    &tuning,
                                    false,
                                    1.0,
                                    &mut out,
                                );
                                shots.push(out);
                            }
                        }
                    },
                );
                (shots, trails)
            };
            let (reference, reference_trails) = shots(60);
            assert!(reference_trails
                .iter()
                .any(|(trail, glow)| trail.iter().zip(glow).any(|(&t, &g)| t > g + 0.15)));
            for fps in [30, 120] {
                let (other, trails) = shots(fps);
                assert_eq!(other.len(), reference.len());
                assert_eq!(trails.len(), reference_trails.len());
                // The glow itself is not quite the same at two frame rates (its glide); the afterglow it leaves
                // differs by no more than that.
                let mut worst_trail = 0.0f32;
                let mut worst_glow = 0.0f32;
                for ((trail_a, glow_a), (trail_b, glow_b)) in reference_trails.iter().zip(&trails) {
                    for cell in 0..VOICE_TRAIL_CELLS {
                        worst_trail = worst_trail.max((trail_a[cell] - trail_b[cell]).abs());
                        worst_glow = worst_glow.max((glow_a[cell] - glow_b[cell]).abs());
                    }
                }
                assert!(
                    worst_trail <= worst_glow + 0.01 && worst_trail < 0.08,
                    "{name} {mode:?} at {fps} fps: the afterglow differs by {worst_trail}, the glow by {worst_glow}"
                );
                let mut worst = 0;
                for (a, b) in reference.iter().zip(&other) {
                    for (&a, &b) in a.iter().zip(b) {
                        for (a, b) in channels(a).into_iter().zip(channels(b)) {
                            worst = worst.max((a - b).abs());
                        }
                    }
                }
                assert!(
                    worst <= 10,
                    "{name} {mode:?} at {fps} fps differs by {worst}/255"
                );
            }
        }
    }
}

#[test]
fn a_glow_that_jumps_between_two_frames_leaves_no_gap_at_a_slow_frame_rate() {
    // The fastest the glow moves is right after a jump of the pitch; at 30 frames per second it then passes more
    // than its own width per frame. The afterglow between the two places is as even as at a fast frame rate.
    let tuning = trailing();
    let config = config(EffectKind::Performance, ColorMode::Accent);
    let trail = |fps: usize| {
        let dt = 1.0 / fps as f32;
        let mut engine = EffectEngine::new();
        for _ in 0..fps / 2 {
            sing(&mut engine, dt, sung(1.0, 0.0), &config, &tuning);
        }
        for _ in 0..fps / 3 {
            sing(&mut engine, dt, sung(1.0, 1.0), &config, &tuning);
        }
        engine.voice_trail
    };
    let slow = trail(30);
    let fast = trail(240);
    // The cells the glow has left behind (it is around cell 87 now, and the glide itself arrives a little later
    // at a slow frame rate).
    for index in 0..=70 {
        assert!(
            (slow[index] - fast[index]).abs() < 0.04,
            "cell {index}: {} {}",
            slow[index],
            fast[index]
        );
        // From the first place on nothing is darker than what that place has faded to, and no cell is much darker
        // than the one beside it.
        if index >= 6 {
            assert!(slow[index] > 0.3, "cell {index}: {}", slow[index]);
            assert!(
                (slow[index] - slow[index - 1]).abs() < 0.03,
                "cell {index}: {} after {}",
                slow[index],
                slow[index - 1]
            );
        }
    }
}

#[test]
fn a_voice_part_turned_off_and_a_reset_treat_the_afterglow_like_the_glow() {
    let tuning = trailing();
    let dt = 1.0 / 60.0;
    let on = config(EffectKind::Performance, ColorMode::Palette);
    let off = EffectConfig {
        parts: PerformanceParts {
            voice: false,
            ..PerformanceParts::ALL
        },
        ..on
    };
    let mut engine = EffectEngine::new();
    for _ in 0..30 {
        sing(&mut engine, dt, sung(1.0, 0.3), &on, &tuning);
    }
    let before = engine.voice_trail_peak;
    assert!(before > 0.95);
    // The part goes off while the voice still sings: nothing is cut, the afterglow fades by its own time constant.
    let mut last = before;
    for _ in 0..21 {
        sing(&mut engine, dt, sung(1.0, 0.3), &off, &tuning);
        assert!(engine.voice_trail_peak < last && engine.voice_trail_peak > 0.3);
        last = engine.voice_trail_peak;
    }
    assert!((last / before - (-1.0f32).exp()).abs() < 0.01, "{last}");
    // While it is off nothing new is left behind, wherever the voice goes.
    for _ in 0..600 {
        sing(&mut engine, dt, sung(1.0, 0.9), &off, &tuning);
    }
    assert_eq!(engine.voice_trail, [0.0; VOICE_TRAIL_CELLS]);
    // On again it is back with the voice.
    for _ in 0..30 {
        sing(&mut engine, dt, sung(1.0, 0.9), &on, &tuning);
    }
    assert!(engine.voice_trail_peak > 0.95);
    engine.reset();
    assert_eq!(engine.voice_trail_peak, 0.0);
    assert_eq!(engine.voice_trail, [0.0; VOICE_TRAIL_CELLS]);
}

#[test]
fn a_louder_voice_is_a_wider_glow() {
    let wide = EffectTuning {
        performance_voice_loud_width: 0.1,
        ..EffectTuning::DEFAULT
    };
    for mode in MODES {
        let config = EffectConfig {
            rhythm: 0.0,
            ..config(EffectKind::Performance, mode)
        };
        // The first frame takes the voice over as it is.
        let shot = |voice: VoiceInput, tuning: &EffectTuning, zone: &Zone| {
            let mut engine = EffectEngine::new();
            let mut plain = EffectEngine::new();
            sing(&mut engine, 0.0, voice, &config, tuning);
            sing(&mut plain, 0.0, VoiceInput::SILENT, &config, tuning);
            voice_light(&engine, &plain, zone, &config, tuning)
        };
        let zone = strip(41);
        let narrow_loud = shot(sung(1.0, 0.5), &EffectTuning::DEFAULT, &zone);
        let loud = shot(sung(1.0, 0.5), &wide, &zone);
        let soft = shot(sung(0.5, 0.5), &wide, &zone);
        let narrow_soft = shot(sung(0.5, 0.5), &EffectTuning::DEFAULT, &zone);
        // The centre is as bright as ever; the LEDs beside it are brighter, the more the louder the voice.
        assert_eq!(loud[20], narrow_loud[20], "{mode:?}");
        assert_eq!(soft[20], narrow_soft[20], "{mode:?}");
        assert!(
            narrow_loud[26] > 0 && loud[26] > 3 * narrow_loud[26],
            "{mode:?}: {loud:?} {narrow_loud:?}"
        );
        assert!(soft[26] > narrow_soft[26], "{mode:?}");
        let share = |light: &[i32]| light[26] as f32 / light[20] as f32;
        assert!(
            share(&loud) > share(&soft) + 0.1 && share(&soft) > share(&narrow_soft) + 0.1,
            "{mode:?}: {} {} {}",
            share(&loud),
            share(&soft),
            share(&narrow_soft)
        );
        // A short strip's smallest width in LEDs still holds: where it is the wider one, nothing changes.
        let short = strip(4);
        assert_eq!(
            shot(sung(1.0, 0.5), &wide, &short),
            shot(sung(1.0, 0.5), &EffectTuning::DEFAULT, &short),
            "{mode:?}"
        );
    }
    // The half width is `performance_voice_width + performance_voice_loud_width × level`, in the glow and in the
    // afterglow it leaves.
    assert_eq!(voice_glow(0.5, 1.0, &wide).1, 0.09 + 0.1);
    assert_eq!(voice_glow(0.5, 0.5, &wide).1, 0.09 + 0.05);
    assert_eq!(voice_glow(0.5, 1.0, &EffectTuning::DEFAULT).1, 0.09);
    let both = EffectTuning {
        performance_voice_loud_width: 0.1,
        ..trailing()
    };
    let config = config(EffectKind::Performance, ColorMode::Accent);
    let mut engine = EffectEngine::new();
    sing(&mut engine, 0.0, sung(1.0, 0.5), &config, &both);
    let cell = 62;
    let du = (cell as f32 / (VOICE_TRAIL_CELLS - 1) as f32 - 0.5) / 0.19;
    assert!((engine.voice_trail[cell] - (-du * du).exp()).abs() < 1e-3);
}

// ---- 表演: the voice's colour prototypes (the colour by pitch or the third colour, the voice on a single light) ----

/// The set the owner compares on real lights (without the afterglow and the wider glow, which are their own
/// prototypes): the colour belongs to the voice (the pitch's), the drums are white flashes, a single light shows the
/// voice.
fn recoloured() -> EffectTuning {
    EffectTuning {
        performance_voice_color: 1.0,
        performance_voice_white: 0.0,
        performance_voice_amount: 0.55,
        performance_kick_white: 0.5,
        performance_snare_white: 0.9,
        performance_single_voice: 1.0,
        ..EffectTuning::DEFAULT
    }
}

/// [`recoloured`] with the third colour as the voice's in place of the pitch's.
fn third_coloured() -> EffectTuning {
    EffectTuning {
        performance_voice_color: 2.0,
        ..recoloured()
    }
}

/// The two choices of `performance_voice_color` under which the colour belongs to the voice.
const VOICE_OWNED: [f32; 2] = [1.0, 2.0];

/// The hue of the tests' accent (40, 80, 255): blue is the largest channel, so 240° − 60° × (80 − 40) / (255 − 40).
const ACCENT_HUE: f32 = 240.0 - 60.0 * 40.0 / 215.0;
/// The hue of the tests' secondary colour (255, 120, 20): 60° × (120 − 20) / (255 − 20).
const SECONDARY_HUE: f32 = 60.0 * 100.0 / 235.0;
/// The third hue beside those two: they are about 157° apart the short way, so the larger arc runs from the
/// secondary colour up to the accent, and its middle is a green.
const THIRD_HUE: f32 = 0.5 * (SECONDARY_HUE + ACCENT_HUE);

/// The third colour of the tests' palette for a cell at `u` along the long axis while the rainbow has drifted
/// `drift` degrees: the palette's is the full colour of [`THIRD_HUE`] and the accent mode's the accent's complement
/// (one for the whole canvas); the rainbow's is the complement of the cell's own hue.
fn third_at(mode: ColorMode, u: f32, drift: f32) -> Rgb {
    match mode {
        ColorMode::Accent => Rgb::hue(ACCENT_HUE + 180.0),
        ColorMode::Palette => Rgb::hue(THIRD_HUE),
        ColorMode::Rainbow => Rgb::hue(drift + EffectTuning::DEFAULT.rainbow_span_deg * u + 180.0),
    }
}

/// The voice's colour (before its white) under the choice `choice` of `performance_voice_color` (1 or 2) for a
/// glow at the pitch height `place` on a cell at `u`: the scale's colour at the pitch, or the third colour there.
fn voice_color_at(choice: f32, mode: ColorMode, place: f32, u: f32, drift: f32) -> Rgb {
    if choice == 2.0 {
        third_at(mode, u, drift)
    } else {
        assert_eq!(choice, 1.0);
        scale_color(mode, place, drift)
    }
}

/// `tuning` without the flowing base: drawn without a floor glow ([`draw_dark`]) a cell then shows only the voice and
/// the drums.
fn bare(tuning: EffectTuning) -> EffectTuning {
    EffectTuning {
        performance_base: 0.0,
        performance_base_depth: 0.0,
        ..tuning
    }
}

/// [`draw`] with a tuning of its own.
fn draw_tuned(
    engine: &EffectEngine,
    zone: &Zone,
    config: &EffectConfig,
    tuning: &EffectTuning,
) -> Vec<u32> {
    let mut out = vec![0u32; zone.leds_count as usize];
    engine.render_zone(zone, &palette(), config, tuning, false, 1.0, &mut out);
    out
}

/// The colour the colour mode's scale has at the pitch height `place` while the rainbow has drifted `drift` degrees:
/// the accent mode has none (the accent), the palette runs from the accent to the secondary colour, the rainbow once
/// round the wheel.
fn scale_color(mode: ColorMode, place: f32, drift: f32) -> Rgb {
    match mode {
        ColorMode::Accent => palette().accent,
        ColorMode::Palette => palette().accent.mix(palette().secondary, place),
        ColorMode::Rainbow => Rgb::hue(drift + EffectTuning::DEFAULT.rainbow_span_deg * place),
    }
}

/// The largest difference of a channel between two pictures.
fn worst_difference(a: &[u32], b: &[u32]) -> i32 {
    assert_eq!(a.len(), b.len());
    let mut worst = 0;
    for (&a, &b) in a.iter().zip(b) {
        for (a, b) in channels(a).into_iter().zip(channels(b)) {
            worst = worst.max((a - b).abs());
        }
    }
    worst
}

#[test]
fn the_voice_colour_prototypes_are_off_by_default_and_then_nothing_changes() {
    let tuning = EffectTuning::DEFAULT;
    assert_eq!(tuning.performance_voice_color, 0.0);
    assert_eq!(tuning.performance_single_voice, 0.0);
    // The set to compare is reached by name and taken as it is (nothing clamps it).
    let mut named = EffectTuning::DEFAULT;
    for (name, value) in [
        ("performance_voice_color", 1.0),
        ("performance_voice_white", 0.0),
        ("performance_voice_amount", 0.55),
        ("performance_kick_white", 0.5),
        ("performance_snare_white", 0.9),
        ("performance_single_voice", 1.0),
    ] {
        assert!(named.set(name, value), "{name}");
        assert_eq!(named.get(name), Some(value), "{name}");
    }
    assert_eq!(named, recoloured());

    let zones = [strip(30), strip(12), single(), full_matrix(21, 6)];
    const SINGLE: usize = 2;
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        // Per frame, per zone: the music advanced with `advanced`, drawn with `drawn`.
        let shots = |advanced: &EffectTuning, drawn: &EffectTuning| {
            let mut shots = Vec::new();
            let mut engine = EffectEngine::new();
            perform_tuned(&mut engine, &config, advanced, 60, 240, |engine, _| {
                shots.push(
                    zones
                        .iter()
                        .map(|zone| draw_tuned(engine, zone, &config, drawn))
                        .collect::<Vec<_>>(),
                );
            });
            shots
        };
        for (name, base) in [("default", tuning), ("afterglow", trailing())] {
            let reference = shots(&base, &base);
            // Under one half both are off, whatever the value.
            for value in [0.49, -1.0] {
                let off = EffectTuning {
                    performance_voice_color: value,
                    performance_single_voice: value,
                    ..base
                };
                assert_eq!(shots(&off, &off), reference, "{name} {mode:?} {value}");
            }
            for choice in VOICE_OWNED {
                let name = format!("{name} {mode:?} voice colour {choice}");
                let both = EffectTuning {
                    performance_voice_color: choice,
                    performance_single_voice: 1.0,
                    ..base
                };
                // Neither changes what the engine keeps: on while the music played and off again, the picture is
                // the default one at once.
                assert_eq!(shots(&both, &base), reference, "{name}");
                // Each changes only its own canvases: the voice's colour those with places, the single light's voice
                // the single light.
                let pitched = shots(
                    &base,
                    &EffectTuning {
                        performance_single_voice: 0.0,
                        ..both
                    },
                );
                let voiced = shots(
                    &base,
                    &EffectTuning {
                        performance_voice_color: 0.0,
                        ..both
                    },
                );
                let mut changed = [false; 4];
                let mut single_voiced = false;
                for ((reference, pitched), voiced) in reference.iter().zip(&pitched).zip(&voiced) {
                    for zone in 0..zones.len() {
                        if zone == SINGLE {
                            assert_eq!(pitched[zone], reference[zone], "{name}");
                            single_voiced |= voiced[zone] != reference[zone];
                        } else {
                            assert_eq!(voiced[zone], reference[zone], "{name}");
                            changed[zone] |= pitched[zone] != reference[zone];
                        }
                    }
                }
                assert!(single_voiced, "{name}");
                assert_eq!(changed, [true, true, false, true], "{name}");
            }
        }
    }
}

#[test]
fn the_voice_glow_takes_the_colour_of_its_pitch() {
    let zone = strip(101);
    for white in [0.0, 0.35] {
        let tuning = bare(EffectTuning {
            performance_voice_color: 1.0,
            performance_voice_white: white,
            ..EffectTuning::DEFAULT
        });
        for mode in MODES {
            let config = EffectConfig {
                rhythm: 0.0,
                ..config(EffectKind::Performance, mode)
            };
            for position in [0.0, 0.25, 0.5, 0.8, 1.0] {
                // The first frame takes the voice over as it is; nothing has drifted yet.
                let mut engine = EffectEngine::new();
                sing(&mut engine, 0.0, sung(1.0, position), &config, &tuning);
                assert_eq!(engine.voice(), (1.0, position));
                // The scale's colour at the pitch, whitened in every mode (the rainbow too).
                let color = scale_color(mode, position, 0.0).mix(WHITE, white);
                let (centre, width) = voice_glow(position, 1.0, &tuning);
                let leds = draw_dark(&engine, &zone, &config, &tuning);
                let middle = (centre * 100.0).round() as usize;
                assert!(brightness(leds[middle]) > 200, "{mode:?} {position}");
                // The whole glow has that one colour, whatever colours its cells have themselves.
                for (led, &lit) in leds.iter().enumerate() {
                    let du = (led as f32 / 100.0 - centre) / width;
                    let want = color.scale((-du * du).exp()).packed();
                    assert!(
                        near(lit, want, 1),
                        "{mode:?} white {white} pitch {position} LED {led}: {:?} {:?}",
                        channels(lit),
                        channels(want)
                    );
                }
            }
        }
        // Without the prototype the glow is the colour of the cells it lies on: in the palette at the lowest pitch
        // that is nearly the secondary colour, where the pitch's colour is the accent.
        let config = EffectConfig {
            rhythm: 0.0,
            ..config(EffectKind::Performance, ColorMode::Palette)
        };
        let mut engine = EffectEngine::new();
        sing(&mut engine, 0.0, sung(1.0, 0.0), &config, &tuning);
        let plain = EffectTuning {
            performance_voice_color: 0.0,
            ..tuning
        };
        let by_place = channels(draw_dark(&engine, &zone, &config, &plain)[6]);
        let by_pitch = channels(draw_dark(&engine, &zone, &config, &tuning)[6]);
        assert!(by_place[0] > by_place[2] && by_pitch[2] > by_pitch[0]);
    }
}

/// The afterglow's light and the pitch heights that left it after a note held at 0.2 for half a second and then one
/// at 0.8 for a fifth of a second, at `fps`.
fn jumped(fps: usize, config: &EffectConfig, tuning: &EffectTuning) -> EffectEngine {
    let dt = 1.0 / fps as f32;
    let mut engine = EffectEngine::new();
    for _ in 0..fps / 2 {
        sing(&mut engine, dt, sung(1.0, 0.2), config, tuning);
    }
    // A held note leaves its own pitch everywhere it lights.
    for (cell, &left) in engine.voice_trail.iter().enumerate() {
        if left > VOICE_TRAIL_DARK {
            assert_eq!(engine.voice_trail_place[cell], 0.2, "cell {cell}");
        }
    }
    for _ in 0..fps / 5 {
        sing(&mut engine, dt, sung(1.0, 0.8), config, tuning);
    }
    engine
}

#[test]
fn the_afterglow_keeps_the_colour_of_the_pitch_that_left_it() {
    let tuning = bare(EffectTuning {
        performance_voice_color: 1.0,
        performance_voice_white: 0.0,
        ..trailing()
    });
    let zone = strip(101);
    let cell_at = |u: f32| (u * (VOICE_TRAIL_CELLS - 1) as f32).round() as usize;
    for mode in MODES {
        let config = EffectConfig {
            rhythm: 0.0,
            ..config(EffectKind::Performance, mode)
        };
        let engine = jumped(60, &config, &tuning);
        let (level, place) = engine.voice();
        assert!(level > 0.99 && place > 0.6 && place < 0.8, "{place}");
        let old = voice_glow(0.2, 1.0, &tuning).0;
        let (now, width) = voice_glow(place, level, &tuning);
        // Where the glow was the cells still hold the old pitch, where it is the new one, and every cell it passed
        // the pitch whose glow had its centre about there (a glow that still lingers nearby is the brighter light
        // for a while): the pitch rises along the way.
        assert!((engine.voice_trail_place[cell_at(old)] - 0.2).abs() < 0.01);
        assert!((engine.voice_trail_place[cell_at(now)] - place).abs() < 0.01);
        let mut passed = 0;
        for cell in cell_at(old)..cell_at(now) {
            let u = cell as f32 / (VOICE_TRAIL_CELLS - 1) as f32;
            let held = engine.voice_trail_place[cell];
            assert!(
                engine.voice_trail_place[cell + 1] >= held - 1e-6,
                "{mode:?} cell {cell}"
            );
            // (Near where the glow is now its own light is the brighter one again, with the pitch of now.)
            let du = (u - now) / width;
            if engine.voice_trail[cell] > 1.05 * level * (-du * du).exp() {
                passed += 1;
                assert!(
                    (voice_glow(held, 1.0, &tuning).0 - u).abs() < 0.03,
                    "{mode:?} cell {cell} at {u}: pitch {held}"
                );
            }
        }
        assert!(passed > 25, "{mode:?}: {passed}");
        // The lights: every LED the afterglow lights has the colour of the pitch that left it, not the colour of the
        // pitch now and not its own.
        let drift = engine.drift as f32;
        let leds = draw_dark(&engine, &zone, &config, &tuning);
        let mut seen = 0;
        for (led, &lit) in leds.iter().enumerate() {
            let u = led as f32 / 100.0;
            let du = (u - now) / width;
            let glow = level * (-du * du).exp();
            let left = tuning.performance_voice_trail_level * engine.voice_trail_at(u);
            let want = if left > glow {
                // Between two cells: their colours in the shares of their light.
                let (first, second, share) = engine.voice_trail_places_at(u);
                scale_color(mode, first, drift)
                    .mix(scale_color(mode, second, drift), share)
                    .scale(left)
            } else {
                scale_color(mode, place, drift).scale(glow)
            };
            assert!(
                near(lit, want.packed(), 3),
                "{mode:?} LED {led}: {:?} {:?}",
                channels(lit),
                channels(want.packed())
            );
            if left > glow && left > 0.1 {
                seen += 1;
            }
        }
        assert!(seen > 30, "{mode:?}: {seen}");
        // The LED where the note was held shows that note's colour, at the afterglow's brightness.
        let held = (old * 100.0).round() as usize;
        let left =
            tuning.performance_voice_trail_level * engine.voice_trail_at(held as f32 / 100.0);
        assert!(left > 0.3);
        assert!(
            near(
                leds[held],
                scale_color(mode, 0.2, drift).scale(left).packed(),
                6
            ),
            "{mode:?}"
        );
        // A reset forgets the pitches with the light.
        let mut engine = engine;
        engine.reset();
        assert_eq!(engine.voice_trail_place, [0.5; VOICE_TRAIL_CELLS]);
    }
}

#[test]
fn the_pitches_the_afterglow_keeps_do_not_depend_on_the_frame_rate() {
    let tuning = EffectTuning {
        performance_voice_color: 1.0,
        ..trailing()
    };
    let config = config(EffectKind::Performance, ColorMode::Palette);
    let reference = jumped(60, &config, &tuning);
    for fps in [30, 120, 240] {
        let other = jumped(fps, &config, &tuning);
        let mut lit = 0;
        let mut worst = 0.0f32;
        for cell in 0..VOICE_TRAIL_CELLS {
            let (a, b) = (reference.voice_trail[cell], other.voice_trail[cell]);
            if a.max(b) < 0.02 {
                continue;
            }
            lit += 1;
            let (a, b) = (
                reference.voice_trail_place[cell],
                other.voice_trail_place[cell],
            );
            worst = worst.max((a - b).abs());
        }
        println!("{fps} fps: {lit} cells lit, the pitches differ by at most {worst}");
        assert!(lit > 60, "{fps} fps: {lit}");
        assert!(worst < 0.03, "{fps} fps: {worst}");
    }
}

#[test]
fn the_voice_covers_the_light_under_it_and_its_amount_only_dims_the_voice() {
    let zone = strip(101);
    for (mode, choice) in MODES
        .into_iter()
        .flat_map(|mode| VOICE_OWNED.map(|choice| (mode, choice)))
    {
        let config = EffectConfig {
            rhythm: 0.0,
            ..config(EffectKind::Performance, mode)
        };
        let amount = |amount: f32| EffectTuning {
            performance_voice_color: choice,
            performance_voice_white: 0.0,
            performance_voice_amount: amount,
            ..EffectTuning::DEFAULT
        };
        let mut engine = EffectEngine::new();
        let mut plain = EffectEngine::new();
        sing(&mut engine, 0.0, sung(1.0, 0.25), &config, &amount(1.0));
        sing(&mut plain, 0.0, VoiceInput::SILENT, &config, &amount(1.0));
        let (centre, width) = voice_glow(0.25, 1.0, &amount(1.0));
        let cover = |led: usize| {
            let du = (led as f32 / 100.0 - centre) / width;
            (-du * du).exp()
        };
        // The floor glow and the flowing base without a voice.
        let under = draw(&plain, &zone, &config, false);
        // A voice of no brightness still covers: the light under it is dimmed by the glow's shape, to nothing at
        // its centre, and is whole where the glow does not reach.
        let covered = draw_tuned(&engine, &zone, &config, &amount(0.0));
        for led in 0..101 {
            let keep = 1.0 - cover(led);
            for (covered, under) in channels(covered[led]).into_iter().zip(channels(under[led])) {
                assert!(
                    (covered as f32 - under as f32 * keep).abs() <= 1.0,
                    "{mode:?} LED {led}: {covered} {under} {keep}"
                );
            }
        }
        assert_eq!(covered[28], 0, "{mode:?}");
        assert_eq!(covered[90], under[90], "{mode:?}");
        assert!(brightness(under[28]) > 20, "{mode:?}");
        // Its brightness is the voice's light on top, in the voice's colour (the pitch's, or the third colour):
        // `performance_voice_amount` caps it and changes nothing of what is covered.
        let color = |led: usize| voice_color_at(choice, mode, 0.25, led as f32 / 100.0, 0.0);
        for share in [0.55, 1.0] {
            let lit = draw_tuned(&engine, &zone, &config, &amount(share));
            for led in 0..101 {
                let voice = channels(color(led).scale(cover(led) * share).packed());
                for ((lit, covered), voice) in channels(lit[led])
                    .into_iter()
                    .zip(channels(covered[led]))
                    .zip(voice)
                {
                    assert!(
                        (lit - (covered + voice).min(255)).abs() <= 1,
                        "{mode:?} amount {share} LED {led}: {lit} {covered} {voice}"
                    );
                }
            }
            assert!(
                near(lit[28], color(28).scale(share).packed(), 1),
                "{mode:?} amount {share}"
            );
        }
        // Without the prototype the voice only adds: no channel is under the picture without a voice.
        let added = draw_tuned(&engine, &zone, &config, &EffectTuning::DEFAULT);
        for led in 0..101 {
            for (added, under) in channels(added[led]).into_iter().zip(channels(under[led])) {
                assert!(added >= under, "{mode:?} LED {led}");
            }
        }
        // On a matrix the cover has the glow's shape across: the middle rows lose more than the outer ones.
        let keys = full_matrix(21, 6);
        let under = draw(&plain, &keys, &config, false);
        let covered = draw_tuned(&engine, &keys, &config, &amount(0.0));
        let column = (centre * 20.0).round() as usize;
        let share = |row: usize| {
            brightness(covered[row * 21 + column]) as f32
                / brightness(under[row * 21 + column]) as f32
        };
        assert!(
            share(2) < 0.15 && share(0) > share(2) + 0.2 && share(0) < 0.9,
            "{mode:?}: {} {}",
            share(0),
            share(2)
        );
    }
}

#[test]
fn a_drum_hit_whitens_the_colour_its_cell_shows() {
    let zone = strip(101);
    let dark = palette();
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        for choice in [0.0, 1.0, 2.0] {
            let pitched = choice != 0.0;
            // The drums dim enough for the sum not to clip.
            let tuning = bare(EffectTuning {
                performance_voice_color: choice,
                performance_kick_amount: 0.4,
                performance_snare_amount: 0.4,
                ..recoloured()
            });
            for (kick, on_the_glow) in [(true, true), (true, false), (false, true), (false, false)]
            {
                // One frame: the lowest pitch, sung at full level, and one drum hit.
                let frame = beat(kick, !kick, false);
                let mut engine = EffectEngine::new();
                engine.advance_with_voice(
                    0.0,
                    &level(&SILENT_BANDS),
                    &frame,
                    &drums_of(&frame),
                    &sung(1.0, 0.0),
                    &config,
                    &tuning,
                );
                // Put the hit beside the glow's centre, or at the other end of the strip.
                let event = engine
                    .events
                    .iter_mut()
                    .find(|event| event.alive)
                    .expect("the hit");
                event.u = if on_the_glow { 0.0 } else { 1.0 };
                let event = *event;
                let led = if on_the_glow { 8 } else { 92 };
                let u = led as f32 / 100.0;
                assert!((hit_centre(&event, &tuning) - u).abs() < 1e-6);
                let painter = Painter::new(&engine, &dark, &config, &tuning, false, 1.0);
                let own = painter.place_color(u, 0.0);
                let (centre, width) = voice_glow(0.0, 1.0, &tuning);
                let glow = (-((u - centre) / width).powi(2)).exp();
                assert!(if on_the_glow { glow > 0.9 } else { glow < 1e-6 });
                // The colour the cell shows under the hit: by default its own; with the prototype the voice's
                // (the pitch's, or the third colour of that cell) where the voice covers it.
                let (voice, shown) = if pitched {
                    let pitch = voice_color_at(choice, mode, 0.0, u, 0.0);
                    (pitch, own.mix(pitch, glow))
                } else {
                    (own, own)
                };
                let white = match (mode, kick) {
                    (ColorMode::Accent, true) => 0.0,
                    (ColorMode::Accent, false) => tuning.performance_accent_snare_white,
                    (_, true) => tuning.performance_kick_white,
                    (_, false) => tuning.performance_snare_white,
                };
                let hit = painter.hit_amount(&event);
                assert!((hit - 0.4).abs() < 1e-6);
                let want = add(
                    voice.scale(glow * tuning.performance_voice_amount),
                    shown.mix(WHITE, white),
                    hit,
                )
                .packed();
                let leds = draw_dark(&engine, &zone, &config, &tuning);
                assert!(
                    near(leds[led], want, 1),
                    "{mode:?} voice colour {choice} kick {kick} on the glow {on_the_glow}: {:?} {:?}",
                    channels(leds[led]),
                    channels(want)
                );
                // Away from the glow the prototype changes nothing of the hit.
                if !on_the_glow {
                    let plain = EffectTuning {
                        performance_voice_color: 0.0,
                        ..tuning
                    };
                    assert_eq!(
                        leds[80..],
                        draw_dark(&engine, &zone, &config, &plain)[80..],
                        "{mode:?} kick {kick}"
                    );
                }
            }
        }
    }
    // In the palette the difference is plain: on the glow of the lowest pitch (the accent, blue) a kick is a whitened
    // blue, where the cell's own colour there is nearly the secondary one (orange).
    let config = config(EffectKind::Performance, ColorMode::Palette);
    let frame = beat(true, false, false);
    let shot = |tuning: &EffectTuning| {
        let mut engine = EffectEngine::new();
        engine.advance_with_voice(
            0.0,
            &level(&SILENT_BANDS),
            &frame,
            &drums_of(&frame),
            &sung(1.0, 0.0),
            &config,
            tuning,
        );
        let event = engine.events.iter_mut().find(|event| event.alive).unwrap();
        event.u = 0.0;
        channels(draw_dark(&engine, &zone, &config, tuning)[8])
    };
    let whitened = shot(&bare(recoloured()));
    assert!(
        whitened[2] > whitened[0] && whitened[0] > 100,
        "{whitened:?}"
    );
    let own = shot(&bare(EffectTuning {
        performance_voice_color: 0.0,
        ..recoloured()
    }));
    assert!(own[0] > own[2], "{own:?}");
    // With the third colour (a green beside the blue and the orange) the kick is a whitened green.
    let third = shot(&bare(third_coloured()));
    assert!(
        third[1] > third[0] + 40 && third[1] > third[2] + 40 && third[0].min(third[2]) > 100,
        "{third:?}"
    );
}

/// What a single light shows of a voice at `level` and the pitch height `place`: the pixel of the floor glow under
/// it and the voice's light, under `tuning` (drawn with [`palette`]).
fn single_voice(
    engine: &EffectEngine,
    config: &EffectConfig,
    tuning: &EffectTuning,
) -> (Rgb, VoiceLight) {
    let colors = palette();
    let painter = Painter::new(engine, &colors, config, tuning, false, 1.0);
    let own = painter.place_color(0.5, 0.0);
    let (level, place) = engine.voice();
    let drift = engine.drift as f32;
    let voice = if tuning.performance_voice_color >= 0.5 {
        VoiceLight {
            // The one cell lies at the canvas centre.
            color: voice_color_at(
                tuning.performance_voice_color,
                config.color_mode,
                place,
                0.5,
                drift,
            )
            .mix(WHITE, tuning.performance_voice_white),
            amount: level * tuning.performance_voice_amount,
            cover: level,
        }
    } else {
        VoiceLight {
            // The rule of every canvas: the cell's own colour, whitened outside the rainbow.
            color: match config.color_mode {
                ColorMode::Rainbow => own,
                _ => own.mix(WHITE, tuning.performance_voice_white),
            },
            amount: level * tuning.performance_voice_amount,
            cover: 0.0,
        }
    };
    (own.scale(tuning.glow_min * (1.0 - voice.cover)), voice)
}

#[test]
fn a_single_light_shows_the_voice_under_the_drum_hits() {
    let dt = 1.0 / 60.0;
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        for choice in [0.0, 1.0, 2.0] {
            let tuning = EffectTuning {
                performance_voice_color: choice,
                performance_voice_white: 0.2,
                performance_kick_amount: 0.3,
                performance_snare_amount: 0.3,
                ..recoloured()
            };
            let name = format!("{mode:?} voice colour {choice}");
            let shown = |engine: &EffectEngine, config: &EffectConfig| {
                draw_tuned(engine, &single(), config, &tuning)[0]
            };
            // The voice alone: the brightness is the voice level (the glow always reaches the one cell), the colour
            // the rule of every canvas (by default the light's own colour, added; with the prototype the pitch's or
            // the third colour, covering the floor glow).
            for (level, position) in [(1.0, 0.25), (0.5, 0.25), (1.0, 0.75), (0.1, 0.75)] {
                let mut engine = EffectEngine::new();
                sing(&mut engine, 0.0, sung(level, position), &config, &tuning);
                assert_eq!(engine.voice(), (level, position));
                let (floor, voice) = single_voice(&engine, &config, &tuning);
                let want = add(floor, voice.color, voice.amount).packed();
                let lit = shown(&engine, &config);
                assert!(
                    near(lit, want, 1),
                    "{name} level {level} pitch {position}: {:?} {:?}",
                    channels(lit),
                    channels(want)
                );
                // Without `performance_single_voice` it shows no voice.
                let off = EffectTuning {
                    performance_single_voice: 0.0,
                    ..tuning
                };
                assert_eq!(
                    draw_tuned(&engine, &single(), &config, &off)[0],
                    performance_single_floor(&engine, mode),
                    "{name}"
                );
            }
            // The colour follows the pitch only when it is the pitch's (in the accent mode there is no scale); the
            // third colour is the same at every pitch.
            let at = |position: f32| {
                let mut engine = EffectEngine::new();
                sing(&mut engine, 0.0, sung(1.0, position), &config, &tuning);
                shown(&engine, &config)
            };
            assert_eq!(
                at(0.25) != at(0.75),
                choice == 1.0 && mode != ColorMode::Accent,
                "{name}"
            );

            // A drum hit lies on top: its colour is the hit's own rule over what the light shows (by default the
            // light's own colour; with the prototype the voice's by its cover), whitened.
            for kick in [true, false] {
                let frame = beat(kick, !kick, false);
                let mut engine = EffectEngine::new();
                engine.advance_with_voice(
                    0.0,
                    &level(&SILENT_BANDS),
                    &frame,
                    &drums_of(&frame),
                    &sung(0.6, 0.25),
                    &config,
                    &tuning,
                );
                let event = *engine.events.iter().find(|event| event.alive).unwrap();
                assert!(event.single);
                let colors = palette();
                let painter = Painter::new(&engine, &colors, &config, &tuning, false, 1.0);
                let (floor, voice) = single_voice(&engine, &config, &tuning);
                let own = match mode {
                    ColorMode::Rainbow => painter.place_color(hit_centre(&event, &tuning), 0.0),
                    _ => painter.place_color(0.5, 0.0),
                };
                let white = match (mode, kick) {
                    (ColorMode::Accent, true) => 0.0,
                    (ColorMode::Accent, false) => tuning.performance_accent_snare_white,
                    (_, true) => tuning.performance_kick_white,
                    (_, false) => tuning.performance_snare_white,
                };
                let hit = own.mix(voice.color, voice.cover).mix(WHITE, white);
                let want = add(
                    add(floor, voice.color, voice.amount),
                    hit,
                    painter.hit_amount(&event),
                )
                .packed();
                let lit = shown(&engine, &config);
                assert!(
                    near(lit, want, 1),
                    "{name} kick {kick}: {:?} {:?}",
                    channels(lit),
                    channels(want)
                );
                // The hit only adds to the voice.
                let mut quiet = EffectEngine::new();
                sing(&mut quiet, 0.0, sung(0.6, 0.25), &config, &tuning);
                let under = channels(shown(&quiet, &config));
                assert!(
                    channels(lit)
                        .iter()
                        .zip(under)
                        .all(|(&lit, under)| lit >= under)
                        && brightness(lit) > under.iter().sum::<i32>() + 60,
                    "{name} kick {kick}"
                );
                // With the drums off the light shows the voice alone.
                let no_drums = EffectConfig {
                    parts: PerformanceParts {
                        drums: false,
                        ..PerformanceParts::ALL
                    },
                    ..config
                };
                let mut engine = EffectEngine::new();
                engine.advance_with_voice(
                    0.0,
                    &level(&SILENT_BANDS),
                    &frame,
                    &drums_of(&frame),
                    &sung(0.6, 0.25),
                    &no_drums,
                    &tuning,
                );
                assert_eq!(engine.live_events(), 0);
                assert_eq!(shown(&engine, &no_drums), shown(&quiet, &config), "{name}");
            }

            // The afterglow is not sampled: once the voice is silent the light is down to its floor glow while the
            // afterglow still lies on the strips.
            let trailed = EffectTuning {
                performance_voice_trail_seconds: 0.35,
                ..tuning
            };
            let mut engine = EffectEngine::new();
            for _ in 0..30 {
                sing(&mut engine, dt, sung(1.0, 0.3), &config, &trailed);
            }
            for frame in 0..72 {
                sing(&mut engine, dt, VoiceInput::SILENT, &config, &trailed);
                let lit = draw_tuned(&engine, &single(), &config, &trailed)[0];
                // On the way down it is the voice level alone...
                if frame == 10 {
                    assert!(engine.voice().0 > 0.3 && engine.voice().0 < 0.5);
                    let (floor, voice) = single_voice(&engine, &config, &trailed);
                    let want = add(floor, voice.color, voice.amount).packed();
                    assert!(near(lit, want, 1), "{name}");
                }
                // ...also once the afterglow is the brighter one on a strip: with it and without it the single
                // light is the same.
                assert_eq!(lit, shown(&engine, &config), "{name} frame {frame}");
                if frame == 30 {
                    let with = draw_tuned(&engine, &strip(30), &config, &trailed);
                    let without = draw_tuned(&engine, &strip(30), &config, &tuning);
                    assert!(brightness(with[9]) > brightness(without[9]) + 3, "{name}");
                }
            }
            assert!(engine.voice_trail_peak > 0.02, "{name}");
            assert!(engine.voice().0 < DEAD_LEVEL, "{name}");
            assert_eq!(
                draw_tuned(&engine, &single(), &config, &trailed)[0],
                performance_single_floor(&engine, mode),
                "{name}"
            );

            // The voice part turned off while the voice still sings: the light dims frame by frame, as the glow
            // does, down to its floor glow; nothing is cut.
            let off = EffectConfig {
                parts: PerformanceParts {
                    voice: false,
                    ..PerformanceParts::ALL
                },
                ..config
            };
            let mut engine = EffectEngine::new();
            for _ in 0..30 {
                sing(&mut engine, dt, sung(1.0, 0.25), &config, &tuning);
            }
            assert_ne!(
                shown(&engine, &config),
                performance_single_floor(&engine, mode),
                "{name}"
            );
            let mut last = engine.voice().0;
            for frame in 0..120 {
                sing(&mut engine, dt, sung(1.0, 0.25), &off, &tuning);
                let level = engine.voice().0;
                assert!(level < last || level == 0.0, "{name} frame {frame}");
                last = level;
                let (floor, voice) = single_voice(&engine, &off, &tuning);
                let want = add(floor, voice.color, voice.amount).packed();
                assert!(near(shown(&engine, &off), want, 1), "{name} frame {frame}");
                if frame == 0 {
                    assert!(level > 0.85, "{name}: {level}");
                }
            }
            assert_eq!(
                shown(&engine, &off),
                performance_single_floor(&engine, mode),
                "{name}"
            );
        }
    }
}

#[test]
fn the_parts_switch_the_recoloured_performance_as_if_their_input_stopped() {
    // The parts are cut off at the source, so with the prototypes on a part that is off still equals music without
    // that part's input, on every canvas.
    let zones = [strip(20), full_matrix(8, 4), single()];
    for (mode, choice) in MODES
        .into_iter()
        .flat_map(|mode| VOICE_OWNED.map(|choice| (mode, choice)))
    {
        let tuning = EffectTuning {
            performance_voice_color: choice,
            performance_voice_trail_seconds: 0.35,
            performance_voice_loud_width: 0.1,
            ..recoloured()
        };
        let all = config(EffectKind::Performance, mode);
        for (parts, feed) in [
            (
                PerformanceParts {
                    voice: false,
                    ..PerformanceParts::ALL
                },
                Feed {
                    voice: false,
                    ..FED
                },
            ),
            (
                PerformanceParts {
                    drums: false,
                    ..PerformanceParts::ALL
                },
                Feed {
                    drums: false,
                    ..FED
                },
            ),
        ] {
            let off = EffectConfig { parts, ..all };
            let mut switched = EffectEngine::new();
            let mut unfed = EffectEngine::new();
            let mut whole = EffectEngine::new();
            let mut differs = false;
            for frame in 1..=240 {
                // The part goes off after a second and a half, in the middle of a phrase.
                let (config, feed) = if frame > 90 {
                    (&off, feed)
                } else {
                    (&all, FED)
                };
                feed_frame_tuned(&mut switched, config, &tuning, frame, FED);
                feed_frame_tuned(&mut unfed, &all, &tuning, frame, feed);
                feed_frame_tuned(&mut whole, &all, &tuning, frame, FED);
                for zone in &zones {
                    let shown = draw_tuned(&switched, zone, config, &tuning);
                    assert_eq!(
                        shown,
                        draw_tuned(&unfed, zone, &all, &tuning),
                        "{mode:?} voice colour {choice} {parts:?} frame {frame}"
                    );
                    differs |= shown != draw_tuned(&whole, zone, &all, &tuning);
                }
            }
            assert!(differs, "{mode:?} voice colour {choice} {parts:?}");
        }
    }
}

#[test]
fn the_recoloured_performance_does_not_depend_on_the_frame_rate() {
    let zones = [strip(20), strip(12), single(), full_matrix(21, 6)];
    let trailed = |tuning: EffectTuning| EffectTuning {
        performance_voice_trail_seconds: 0.35,
        performance_voice_loud_width: 0.1,
        ..tuning
    };
    for (name, tuning) in [
        ("recoloured", recoloured()),
        ("and afterglow", trailed(recoloured())),
        ("the third colour", third_coloured()),
        ("the third colour and afterglow", trailed(third_coloured())),
    ] {
        for mode in MODES {
            let config = config(EffectKind::Performance, mode);
            // Six times a second: the pictures of every canvas.
            let shots = |fps: usize| {
                let mut shots = Vec::new();
                let mut engine = EffectEngine::new();
                perform_tuned(
                    &mut engine,
                    &config,
                    &tuning,
                    fps,
                    fps * 4,
                    |engine, frame| {
                        if frame % (fps / 6) == 0 {
                            for zone in &zones {
                                shots.push(draw_tuned(engine, zone, &config, &tuning));
                            }
                        }
                    },
                );
                shots
            };
            let reference = shots(60);
            for fps in [30, 120] {
                let other = shots(fps);
                assert_eq!(other.len(), reference.len());
                let mut worst = 0;
                let mut total = 0i64;
                let mut count = 0i64;
                for (a, b) in reference.iter().zip(&other) {
                    worst = worst.max(worst_difference(a, b));
                    for (&a, &b) in a.iter().zip(b) {
                        for (a, b) in channels(a).into_iter().zip(channels(b)) {
                            total += i64::from((a - b).abs());
                            count += 1;
                        }
                    }
                }
                let mean = total as f64 / count as f64;
                println!("{name} {mode:?} at {fps} fps: worst {worst}/255, mean {mean:.3}/255");
                assert!(
                    worst <= 10,
                    "{name} {mode:?} at {fps} fps differs by {worst}/255"
                );
            }
        }
    }
}

// ---- 表演: the third colour as the voice's colour (`performance_voice_color` 2) ----

/// The distance of two hues round the colour wheel in degrees (0..=180).
fn hue_apart(a: f32, b: f32) -> f32 {
    let difference = (a - b).rem_euclid(360.0);
    difference.min(360.0 - difference)
}

#[test]
fn the_farthest_hue_is_the_middle_of_the_larger_arc() {
    for (first, second, third) in [
        (71.0, 191.0, 311.0),
        (11.0, 238.0, 124.5),
        (0.0, 120.0, 240.0),
        // The larger arc may run across 0°.
        (350.0, 30.0, 190.0),
        (30.0, 350.0, 190.0),
        (300.0, 60.0, 180.0),
        (100.0, 200.0, 330.0),
        // Opposite hues leave two equal arcs: a quarter turn from the first toward larger hues.
        (10.0, 190.0, 100.0),
        (190.0, 10.0, 280.0),
        (0.0, 180.0, 90.0),
        (270.0, 90.0, 0.0),
        // Equal hues, or nearly: the complement.
        (50.0, 50.0, 230.0),
        (200.0, 200.0, 20.0),
        (50.0, 50.2, 230.1),
        (50.2, 50.0, 230.1),
        (359.9, 0.1, 180.0),
        // Hues outside 0..360 are taken round the wheel.
        (431.0, -169.0, 311.0),
    ] {
        let hue = farthest_hue(first, second);
        assert!((0.0..360.0).contains(&hue), "{first} {second}: {hue}");
        assert!(
            hue_apart(hue, third) < 1e-3,
            "{first} {second}: {hue}, not {third}"
        );
    }
    // Everywhere: no hue is farther from the nearer of the two (half the larger arc away), and but for opposite
    // hues the order of the two does not matter.
    for first in (0..360).step_by(7) {
        for second in (0..360).step_by(11) {
            let (first, second) = (first as f32, second as f32);
            let hue = farthest_hue(first, second);
            let apart = hue_apart(first, second);
            let nearer = hue_apart(hue, first).min(hue_apart(hue, second));
            assert!(
                (nearer - (180.0 - 0.5 * apart)).abs() < 1e-3,
                "{first} {second}: {hue}"
            );
            if apart < 179.9 {
                assert!(
                    hue_apart(hue, farthest_hue(second, first)) < 1e-3,
                    "{first} {second}"
                );
            }
        }
    }
}

#[test]
fn the_third_colour_is_the_full_colour_farthest_from_both_colours() {
    let Palette {
        accent, secondary, ..
    } = palette();
    // The tests' palette: a blue and an orange about 157° apart, so the third colour is the green in the middle
    // of the other arc, about 102° from both.
    assert!((accent.hue_degrees().unwrap() - ACCENT_HUE).abs() < 1e-3);
    assert!((secondary.hue_degrees().unwrap() - SECONDARY_HUE).abs() < 1e-3);
    assert!((THIRD_HUE - 127.18).abs() < 0.01, "{THIRD_HUE}");
    assert!((hue_apart(THIRD_HUE, ACCENT_HUE) - 101.65).abs() < 0.01);
    assert!((hue_apart(THIRD_HUE, SECONDARY_HUE) - 101.65).abs() < 0.01);
    let third = third_color(accent, secondary);
    assert!(
        near(third.packed(), Rgb::hue(THIRD_HUE).packed(), 1),
        "{third:?}"
    );
    assert!(near(
        third_color(secondary, accent).packed(),
        third.packed(),
        1
    ));
    // It is a full colour (one channel full, one dark) however dim or pale the two are.
    assert_eq!(third.g, 1.0);
    assert_eq!(third.r, 0.0);
    let dim = third_color(accent.mix(WHITE, 0.7).scale(0.3), secondary.scale(0.1));
    assert!(near(dim.packed(), third.packed(), 1), "{dim:?}");
    assert_eq!(
        third_color(Rgb::hue(0.0), Rgb::hue(120.0)).packed(),
        Rgb::hue(240.0).packed()
    );
    // One colour (the accent mode; the rainbow's cell): its complement.
    assert!(near(
        third_color(accent, accent).packed(),
        Rgb::hue(ACCENT_HUE + 180.0).packed(),
        1
    ));
    assert_eq!(
        third_color(Rgb::hue(60.0), Rgb::hue(60.0)).packed(),
        Rgb::hue(240.0).packed()
    );
    // A grey has no hue and takes no part: the complement of the other colour. Two greys count as hue 0.
    let grey = Rgb::from_bytes(90, 90, 90);
    for none in [grey, WHITE, Rgb::BLACK] {
        assert!(near(
            third_color(none, secondary).packed(),
            Rgb::hue(SECONDARY_HUE + 180.0).packed(),
            1
        ));
        assert!(near(
            third_color(accent, none).packed(),
            Rgb::hue(ACCENT_HUE + 180.0).packed(),
            1
        ));
        assert_eq!(third_color(none, grey).packed(), Rgb::hue(180.0).packed());
    }
}

#[test]
fn the_voice_colour_is_one_of_three_choices() {
    // The nearest whole number, held to 0..2.
    for (value, choice) in [
        (0.0, VoiceColor::Own),
        (0.49, VoiceColor::Own),
        (-3.0, VoiceColor::Own),
        (f32::NAN, VoiceColor::Own),
        (0.5, VoiceColor::Pitch),
        (1.0, VoiceColor::Pitch),
        (1.49, VoiceColor::Pitch),
        (1.5, VoiceColor::Third),
        (2.0, VoiceColor::Third),
        (9.0, VoiceColor::Third),
    ] {
        let tuning = EffectTuning {
            performance_voice_color: value,
            ..EffectTuning::DEFAULT
        };
        assert_eq!(VoiceColor::of(&tuning), choice, "{value}");
    }
    assert_eq!(VoiceColor::of(&EffectTuning::DEFAULT), VoiceColor::Own);
    // It is reached by its name (the name it had while it was a switch is gone).
    let mut named = recoloured();
    assert!(named.set("performance_voice_color", 2.0));
    assert_eq!(named, third_coloured());
    assert!(!named.set("performance_voice_pitch_color", 1.0));

    let choice = |value: f32, tuning: EffectTuning| EffectTuning {
        performance_voice_color: value,
        ..tuning
    };
    let trailed = EffectTuning {
        performance_voice_trail_seconds: 0.35,
        performance_voice_loud_width: 0.1,
        ..recoloured()
    };
    // 0: the frames are those of the cell's own colour, whatever else of the set is on. Under the defaults they are
    // the frames `performance_in_the_accent_and_the_rainbow_is_unchanged` holds.
    for mode in MODES {
        let own = performance_fingerprint(mode, &EffectTuning::DEFAULT);
        for value in [0.0, 0.49, -3.0] {
            assert_eq!(
                performance_fingerprint(mode, &choice(value, EffectTuning::DEFAULT)),
                own,
                "{mode:?} {value}"
            );
        }
    }
    assert_eq!(
        performance_fingerprint(ColorMode::Accent, &choice(0.0, EffectTuning::DEFAULT)),
        0xe01a_cd8b_0574_9579
    );
    assert_eq!(
        performance_fingerprint(ColorMode::Rainbow, &choice(0.0, EffectTuning::DEFAULT)),
        0xe423_c273_6177_63d1
    );
    // 1: the frames of the colour by pitch, taken before the third colour came beside it (when the field was the
    // switch `performance_voice_pitch_color`): nothing of that choice changed.
    for (name, tuning, frames) in [
        (
            "recoloured",
            recoloured(),
            [
                0x7f99_c220_5678_5cb5u64,
                0xc358_e782_0330_227d,
                0xbf3c_28aa_850f_0f45,
            ],
        ),
        (
            "and afterglow",
            trailed,
            [
                0xe19a_465b_14e3_07f1,
                0xfe28_4540_bc67_c7c5,
                0x29e9_5a17_3f97_8c0d,
            ],
        ),
    ] {
        for (mode, frames) in MODES.into_iter().zip(frames) {
            for value in [1.0, 0.5, 1.49] {
                assert_eq!(
                    performance_fingerprint(mode, &choice(value, tuning)),
                    frames,
                    "{name} {mode:?} {value}"
                );
            }
            // 2: frames of its own, the same for every value that rounds to it.
            let third = performance_fingerprint(mode, &choice(2.0, tuning));
            assert_ne!(third, frames, "{name} {mode:?}");
            assert_ne!(
                third,
                performance_fingerprint(mode, &choice(0.0, tuning)),
                "{name} {mode:?}"
            );
            for value in [1.5, 9.0] {
                assert_eq!(
                    performance_fingerprint(mode, &choice(value, tuning)),
                    third,
                    "{name} {mode:?} {value}"
                );
            }
        }
    }

    // The engine keeps nothing of the choice, so it may change while the music plays: the music advanced under one
    // choice and drawn under another is at once the picture of the music advanced under that other.
    let zones = [strip(30), single(), full_matrix(21, 6)];
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        let played = |value: f32| {
            let mut engine = EffectEngine::new();
            perform_tuned(
                &mut engine,
                &config,
                &choice(value, trailed),
                60,
                150,
                |_, _| {},
            );
            engine
        };
        let pictures = |engine: &EffectEngine, value: f32| {
            zones
                .iter()
                .map(|zone| draw_tuned(engine, zone, &config, &choice(value, trailed)))
                .collect::<Vec<_>>()
        };
        let engines = [0.0, 1.0, 2.0].map(played);
        for (shown, value) in [0.0, 1.0, 2.0].into_iter().enumerate() {
            let own = pictures(&engines[shown], value);
            for (advanced, engine) in engines.iter().enumerate() {
                assert_eq!(
                    pictures(engine, value),
                    own,
                    "{mode:?}: advanced under {advanced}, drawn under {shown}"
                );
            }
            // And the three pictures differ.
            for (other, engine) in engines.iter().enumerate().take(shown) {
                assert_ne!(
                    own,
                    pictures(engine, other as f32),
                    "{mode:?}: {other} and {shown}"
                );
            }
        }
    }
}

#[test]
fn the_voice_glow_takes_the_third_colour_whatever_the_pitch() {
    let zone = strip(101);
    for white in [0.0, 0.35] {
        let tuning = bare(EffectTuning {
            performance_voice_color: 2.0,
            performance_voice_white: white,
            ..EffectTuning::DEFAULT
        });
        for mode in MODES {
            let config = EffectConfig {
                rhythm: 0.0,
                ..config(EffectKind::Performance, mode)
            };
            let mut centres = Vec::new();
            for position in [0.0, 0.25, 0.5, 0.8, 1.0] {
                // The first frame takes the voice over as it is; nothing has drifted yet.
                let mut engine = EffectEngine::new();
                sing(&mut engine, 0.0, sung(1.0, position), &config, &tuning);
                assert_eq!(engine.voice(), (1.0, position));
                let (centre, width) = voice_glow(position, 1.0, &tuning);
                let leds = draw_dark(&engine, &zone, &config, &tuning);
                let middle = (centre * 100.0).round() as usize;
                assert!(brightness(leds[middle]) > 200, "{mode:?} {position}");
                // Every LED of the glow has the third colour of its cell (in the accent mode and the palette one
                // colour for the whole canvas; in the rainbow the complement of the cell's own hue), whitened in
                // every mode, whatever colour the cell has itself and whatever the pitch.
                for (led, &lit) in leds.iter().enumerate() {
                    let u = led as f32 / 100.0;
                    let du = (u - centre) / width;
                    let want = third_at(mode, u, 0.0)
                        .mix(WHITE, white)
                        .scale((-du * du).exp())
                        .packed();
                    assert!(
                        near(lit, want, 1),
                        "{mode:?} white {white} pitch {position} LED {led}: {:?} {:?}",
                        channels(lit),
                        channels(want)
                    );
                }
                centres.push(leds[middle]);
            }
            // Outside the rainbow the glow has that one colour at every pitch.
            if mode != ColorMode::Rainbow {
                let want = third_at(mode, 0.0, 0.0).mix(WHITE, white).packed();
                for &centre in &centres {
                    assert!(near(centre, want, 4), "{mode:?} white {white}");
                }
            }
        }
    }
    // In the palette it is neither of the two colours of the base nor a blend of them: a green between the blue and
    // the orange, where the colour by pitch is the blue at the lowest pitch and the orange at the highest.
    let config = EffectConfig {
        rhythm: 0.0,
        ..config(EffectKind::Performance, ColorMode::Palette)
    };
    let shot = |value: f32, position: f32| {
        let tuning = bare(EffectTuning {
            performance_voice_color: value,
            performance_voice_white: 0.0,
            ..EffectTuning::DEFAULT
        });
        let mut engine = EffectEngine::new();
        sing(&mut engine, 0.0, sung(1.0, position), &config, &tuning);
        let centre = voice_glow(position, 1.0, &tuning).0;
        channels(draw_dark(&engine, &zone, &config, &tuning)[(centre * 100.0).round() as usize])
    };
    for position in [0.0, 1.0] {
        let [r, g, b] = shot(2.0, position);
        assert!(g > 240 && r < 10 && b < 60, "{position}: {r} {g} {b}");
    }
    let low = shot(1.0, 0.0);
    let high = shot(1.0, 1.0);
    assert!(low[2] > low[0] && high[0] > high[2], "{low:?} {high:?}");
}

/// [`draw_dark`] with the colours `colors` instead of the tests' palette.
fn draw_dark_in(
    engine: &EffectEngine,
    zone: &Zone,
    colors: &Palette,
    config: &EffectConfig,
    tuning: &EffectTuning,
) -> Vec<u32> {
    let mut out = vec![0u32; zone.leds_count as usize];
    engine.render_zone(zone, colors, config, &unlit(*tuning), false, 1.0, &mut out);
    out
}

#[test]
fn the_afterglow_has_the_third_colour_as_the_glow_and_follows_the_palette() {
    let tuning = bare(EffectTuning {
        performance_voice_color: 2.0,
        performance_voice_white: 0.0,
        performance_single_voice: 1.0,
        ..trailing()
    });
    let zone = strip(101);
    // Other colours: a red and a green, whose third colour is the blue; the red's complement is the cyan.
    let other = Palette {
        accent: Rgb::hue(0.0),
        secondary: Rgb::hue(120.0),
        ..palette()
    };
    let other_third = |mode: ColorMode, u: f32, drift: f32| match mode {
        ColorMode::Accent => Rgb::hue(180.0),
        ColorMode::Palette => Rgb::hue(240.0),
        ColorMode::Rainbow => third_at(mode, u, drift),
    };
    for mode in MODES {
        let config = EffectConfig {
            rhythm: 0.0,
            ..config(EffectKind::Performance, mode)
        };
        // A note held at 0.2, then one at 0.8: the glow is on its way up and has left light behind it.
        let engine = jumped(60, &config, &tuning);
        let (level, place) = engine.voice();
        let (now, width) = voice_glow(place, level, &tuning);
        let drift = engine.drift as f32;
        let leds = draw_dark(&engine, &zone, &config, &tuning);
        let recoloured = draw_dark_in(&engine, &zone, &other, &config, &tuning);
        let mut seen = 0;
        for led in 0..101 {
            let u = led as f32 / 100.0;
            let du = (u - now) / width;
            let glow = level * (-du * du).exp();
            let left = tuning.performance_voice_trail_level * engine.voice_trail_at(u);
            // The glow and the afterglow alike: the third colour of the cell at the brighter one's brightness,
            // whatever pitch left the light there.
            let bright = glow.max(left);
            let want = third_at(mode, u, drift).scale(bright).packed();
            assert!(
                near(leds[led], want, 3),
                "{mode:?} LED {led}: {:?} {:?}",
                channels(leds[led]),
                channels(want)
            );
            // The colours changed (another song, another cover): the light that was left before takes the new
            // third colour with the glow; nothing remembers the old one.
            let want = other_third(mode, u, drift).scale(bright).packed();
            assert!(
                near(recoloured[led], want, 3),
                "{mode:?} LED {led} in other colours: {:?} {:?}",
                channels(recoloured[led]),
                channels(want)
            );
            if left > glow && left > 0.1 {
                seen += 1;
            }
        }
        assert!(seen > 30, "{mode:?}: {seen}");
        // The rainbow does not read the palette; the other two modes show the change.
        assert_eq!(leds != recoloured, mode != ColorMode::Rainbow, "{mode:?}");
        // A single light follows the colours too (its one cell lies at the canvas centre).
        let light = draw_dark(&engine, &single(), &config, &tuning)[0];
        let want = third_at(mode, 0.5, drift).scale(level).packed();
        assert!(near(light, want, 3), "{mode:?}: {:?}", channels(light));
        let light = draw_dark_in(&engine, &single(), &other, &config, &tuning)[0];
        let want = other_third(mode, 0.5, drift).scale(level).packed();
        assert!(near(light, want, 3), "{mode:?}: {:?}", channels(light));
    }
}

// ---- 表演: the prototypes for the layers' places (the drums at the ends, the layers giving way) ----

/// The strips the prototypes are checked on.
const PLACED_STRIPS: [u32; 2] = [12, 25];

/// The drum hits at both ends of the long axis.
fn ended() -> EffectTuning {
    EffectTuning {
        performance_hit_layout: 1.0,
        ..EffectTuning::DEFAULT
    }
}

/// The kick at the first end of the long axis, the snare at the last.
fn split() -> EffectTuning {
    EffectTuning {
        performance_hit_layout: 2.0,
        ..EffectTuning::DEFAULT
    }
}

/// `tuning` with the layers giving way to one another.
fn yielding(tuning: EffectTuning) -> EffectTuning {
    EffectTuning {
        performance_layers_yield: 1.0,
        ..tuning
    }
}

/// Half a second of loud music without beats in which `voice` sounds, then one frame in which no time passes with
/// the beats of `frame`: its drum hits and sparkles are at their brightest.
fn struck(
    config: &EffectConfig,
    tuning: &EffectTuning,
    voice: VoiceInput,
    frame: BeatFrame,
) -> EffectEngine {
    let bands = [0.3f32; 48];
    let mut engine = EffectEngine::new();
    for _ in 0..30 {
        engine.advance_with_voice(
            1.0 / 60.0,
            &level(&bands),
            &QUIET,
            &drums_of(&QUIET),
            &voice,
            config,
            tuning,
        );
    }
    engine.advance_with_voice(
        0.0,
        &level(&bands),
        &frame,
        &drums_of(&frame),
        &voice,
        config,
        tuning,
    );
    engine
}

/// A frame with a steady high energy and no onset: twinkles alone.
fn twinkling() -> BeatFrame {
    let mut frame = QUIET;
    frame.high.energy = 1.0;
    frame
}

/// A frame with a high onset and no high energy: a burst of sparkles alone.
fn sparkling() -> BeatFrame {
    let mut frame = QUIET;
    frame.high = onset(1.0);
    frame.high.energy = 0.0;
    frame
}

/// Moves every live drum hit so that its centre under the default layout lies at `u` along the long axis.
fn centre_hits(engine: &mut EffectEngine, u: f32, tuning: &EffectTuning) {
    let inset = tuning.performance_hit_inset;
    let drums = engine
        .events
        .iter_mut()
        .filter(|event| event.alive && event.group != HIGH);
    for event in drums {
        event.u = (u - inset) / (1.0 - 2.0 * inset);
        assert!((hit_centre(event, tuning) - u).abs() < 1e-6);
    }
}

/// Gives every live burst of sparkles a serial number whose first sparkle lies on the LED `led` of a strip of `leds`.
fn aim_sparkles(engine: &mut EffectEngine, leds: usize, led: usize) {
    let seed = (0u32..)
        .find(|&seed| hash(seed, 0) as usize % leds == led)
        .unwrap();
    let bursts = engine
        .events
        .iter_mut()
        .filter(|event| event.alive && event.group == HIGH);
    for event in bursts {
        event.seed = seed;
    }
}

/// Sets the clock to a moment at which the twinkle of the LED `led` of a strip is at its brightest (only the
/// twinkles are drawn from the clock).
fn peak_twinkle(engine: &mut EffectEngine, led: usize, tuning: &EffectTuning) {
    let rate = f64::from(tuning.performance_shimmer_rate);
    engine.time = (3.5 - f64::from(hash_unit(led as u32, 4000))) / rate;
}

/// Whether no channel of `a` is under that of `b`.
fn at_least(a: u32, b: u32) -> bool {
    channels(a).iter().zip(channels(b)).all(|(&a, b)| a >= b)
}

/// [`draw_tuned`] with the long axis reversed.
fn draw_reversed(
    engine: &EffectEngine,
    zone: &Zone,
    config: &EffectConfig,
    tuning: &EffectTuning,
) -> Vec<u32> {
    let mut out = vec![0u32; zone.leds_count as usize];
    engine.render_zone(zone, &palette(), config, tuning, true, 1.0, &mut out);
    out
}

#[test]
fn the_layer_prototypes_are_off_by_default_and_then_nothing_changes() {
    let tuning = EffectTuning::DEFAULT;
    assert_eq!(tuning.performance_hit_layout, 0.0);
    assert_eq!(tuning.performance_hit_zone, 0.20);
    assert_eq!(tuning.performance_layers_yield, 0.0);
    // The layout is the nearest of its three choices; anything else is the default.
    for (value, layout) in [
        (0.0, HitLayout::Scattered),
        (0.49, HitLayout::Scattered),
        (-3.0, HitLayout::Scattered),
        (f32::NAN, HitLayout::Scattered),
        (0.5, HitLayout::BothEnds),
        (1.0, HitLayout::BothEnds),
        (1.49, HitLayout::BothEnds),
        (1.5, HitLayout::SplitEnds),
        (2.0, HitLayout::SplitEnds),
        (9.0, HitLayout::SplitEnds),
    ] {
        let chosen = EffectTuning {
            performance_hit_layout: value,
            ..tuning
        };
        assert_eq!(HitLayout::of(&chosen), layout, "{value}");
    }
    // The end zone is held to its range, so the middle of the long axis is always free.
    for (value, zone) in [
        (0.2, 0.2),
        (0.3, 0.3),
        (0.0, HIT_ZONE_MIN),
        (-1.0, HIT_ZONE_MIN),
        (f32::NAN, HIT_ZONE_MIN),
        (0.45, HIT_ZONE_MAX),
        (3.0, HIT_ZONE_MAX),
    ] {
        let held = EffectTuning {
            performance_hit_zone: value,
            ..tuning
        };
        assert_eq!(hit_zone(&held), zone, "{value}");
    }
    // Both are reached by name and taken as they are.
    let mut named = tuning;
    for (name, value) in [
        ("performance_hit_layout", 2.0),
        ("performance_hit_zone", 0.3),
        ("performance_layers_yield", 1.0),
    ] {
        assert!(named.set(name, value), "{name}");
        assert_eq!(named.get(name), Some(value), "{name}");
    }
    assert_eq!(
        named,
        yielding(EffectTuning {
            performance_hit_zone: 0.3,
            ..split()
        })
    );

    let zones = [strip(12), strip(25), single(), full_matrix(21, 6)];
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        // Per frame, per zone: the music advanced with `advanced`, drawn with `drawn`.
        let shots = |advanced: &EffectTuning, drawn: &EffectTuning| {
            let mut shots = Vec::new();
            let mut engine = EffectEngine::new();
            perform_tuned(&mut engine, &config, advanced, 60, 240, |engine, _| {
                shots.push(
                    zones
                        .iter()
                        .map(|zone| draw_tuned(engine, zone, &config, drawn))
                        .collect::<Vec<_>>(),
                );
            });
            shots
        };
        // Under the default voice, and with the voice owning the colour and showing on a single light.
        for (name, base) in [("default", tuning), ("voice colour", recoloured())] {
            let reference = shots(&base, &base);
            // Under one half both are off, whatever the value; the end zone alone is nothing.
            let off = [
                EffectTuning {
                    performance_hit_layout: 0.49,
                    performance_layers_yield: 0.49,
                    ..base
                },
                EffectTuning {
                    performance_hit_layout: -1.0,
                    performance_layers_yield: -1.0,
                    ..base
                },
                EffectTuning {
                    performance_hit_zone: 0.4,
                    ..base
                },
            ];
            for (index, off) in off.iter().enumerate() {
                assert_eq!(shots(off, off), reference, "{name} {mode:?} off {index}");
            }
            let on = [
                EffectTuning {
                    performance_hit_layout: 1.0,
                    ..base
                },
                EffectTuning {
                    performance_hit_layout: 2.0,
                    ..base
                },
                yielding(base),
                yielding(EffectTuning {
                    performance_hit_layout: 1.0,
                    ..base
                }),
            ];
            for (index, on) in on.iter().enumerate() {
                let name = format!("{name} {mode:?} on {index}");
                // Neither changes what the engine keeps: on while the music played and off again, the picture is
                // the default one at once.
                assert_eq!(shots(on, &base), reference, "{name}");
                // Both change the canvases with places and leave a single light alone.
                let placed = shots(&base, on);
                let mut changed = [false; 4];
                for (reference, placed) in reference.iter().zip(&placed) {
                    for zone in 0..zones.len() {
                        changed[zone] |= placed[zone] != reference[zone];
                    }
                }
                assert_eq!(changed, [true, true, false, true], "{name}");
            }
        }
    }
}

#[test]
fn a_drum_hit_at_an_end_fades_inward_and_stops_at_the_end_zone() {
    let engine = EffectEngine::new();
    let colors = palette();
    let config = config(EffectKind::Performance, ColorMode::Palette);
    // A strip of 25 LEDs.
    let pitch = 24.0;
    for zone in [0.2, 0.05, 0.45] {
        let tuning = EffectTuning {
            performance_hit_zone: zone,
            ..EffectTuning::DEFAULT
        };
        let painter = Painter::new(&engine, &colors, &config, &tuning, false, 1.0);
        for (group, width) in [
            (LOW, tuning.performance_kick_width),
            (MID, tuning.performance_snare_width),
        ] {
            let shape = |amount: f32, layout: HitLayout, u: f32| {
                let hit = Event {
                    alive: true,
                    group,
                    amount,
                    u: 0.3,
                    ..NO_EVENT
                };
                painter.hit_shape(&hit, layout, u, 0.0, pitch, 0.0)
            };
            // The formula: the hit's round highlight around the end, cut off at the hit's reach.
            let want = |amount: f32, distance: f32| {
                let reach = zone * amount;
                if distance >= reach {
                    return 0.0;
                }
                let window = (1.0 - (distance / reach).powi(2)).powi(2);
                (-(distance / width).powi(2)).exp() * window
            };
            // The end itself takes the whole hit, whatever its strength.
            for amount in [0.55, 1.0] {
                assert_eq!(shape(amount, HitLayout::BothEnds, 0.0), 1.0);
                assert_eq!(shape(amount, HitLayout::BothEnds, 1.0), 1.0);
            }
            let mut reached = [0.0f32; 2];
            let mut before = [1.0f32; 2];
            for step in 0..=1000 {
                let u = step as f32 / 1000.0;
                let distance = u.min(1.0 - u);
                for (index, amount) in [0.55, 1.0].into_iter().enumerate() {
                    let both = shape(amount, HitLayout::BothEnds, u);
                    assert!(
                        (both - want(amount, distance)).abs() < 1e-5,
                        "zone {zone} group {group} amount {amount} u {u}: {both}"
                    );
                    // Nothing from the zone's inner edge inward, exactly.
                    if distance >= zone {
                        assert_eq!(both, 0.0, "zone {zone} group {group} u {u}");
                    }
                    if both > 0.0 {
                        reached[index] = reached[index].max(distance);
                    }
                    // Toward the middle it only fades, and nowhere in a step (no edge).
                    if u <= 0.5 {
                        assert!(both <= before[index], "zone {zone} group {group} u {u}");
                        assert!(
                            before[index] - both < 0.1,
                            "zone {zone} group {group} u {u}"
                        );
                        before[index] = both;
                    }
                    // Split: the kick lights only the first end, the snare only the last, as both ends there.
                    let own_end = if group == LOW { u <= 0.5 } else { u >= 0.5 };
                    let one = shape(amount, HitLayout::SplitEnds, u);
                    if own_end {
                        assert!((one - both).abs() < 1e-5, "zone {zone} group {group} u {u}");
                    } else {
                        assert_eq!(one, 0.0, "zone {zone} group {group} u {u}");
                    }
                }
                // A stronger hit is nowhere dimmer than a weaker one.
                assert!(
                    shape(1.0, HitLayout::BothEnds, u) >= shape(0.55, HitLayout::BothEnds, u),
                    "zone {zone} group {group} u {u}"
                );
                // The default layout is the round highlight around the hit's own place, as it always was.
                let centre =
                    tuning.performance_hit_inset + 0.3 * (1.0 - 2.0 * tuning.performance_hit_inset);
                let du = u - centre;
                assert_eq!(
                    shape(1.0, HitLayout::Scattered, u),
                    (-(du * du) / (width * width)).exp()
                );
            }
            // And it reaches farther: the strongest hit nearly the whole zone, a weaker one its share of it.
            assert!(
                reached[1] > reached[0] + 0.3 * zone,
                "zone {zone} group {group}: {reached:?}"
            );
            assert!(reached[1] < zone && reached[1] > 0.9 * zone, "{reached:?}");
            // Across a matrix the highlight keeps the hit's own place and width.
            let hit = Event {
                alive: true,
                group,
                amount: 1.0,
                v: 0.75,
                ..NO_EVENT
            };
            let across_scale = 0.25;
            for row in 0..=10 {
                let v = (row as f32 / 10.0 - 0.5) * across_scale;
                let dv = v - 0.25 * across_scale;
                let want = (-(dv * dv) / (width * width)).exp();
                let got = painter.hit_shape(&hit, HitLayout::BothEnds, 0.0, v, pitch, across_scale);
                assert!((got - want).abs() < 1e-6, "group {group} row {row}");
            }
        }
    }
    // A short strip keeps the hit at least `performance_hit_min_leds` wide, as under the default layout.
    let tuning = EffectTuning {
        performance_hit_min_leds: 2.0,
        performance_hit_zone: 0.45,
        ..EffectTuning::DEFAULT
    };
    let painter = Painter::new(&engine, &colors, &config, &tuning, false, 1.0);
    let hit = Event {
        alive: true,
        group: MID,
        amount: 1.0,
        ..NO_EVENT
    };
    let pitch = 7.0f32;
    let width = 2.0 / pitch;
    let u = 1.0 / pitch;
    let want = (-(u / width).powi(2)).exp() * (1.0 - (u / 0.45).powi(2)).powi(2);
    let got = painter.hit_shape(&hit, HitLayout::BothEnds, u, 0.0, pitch, 0.0);
    assert!((got - want).abs() < 1e-6, "{got} {want}");
}

#[test]
fn drum_hits_at_both_ends_leave_the_middle_alone() {
    let tuning = ended();
    let zone = tuning.performance_hit_zone;
    let voice = sung(0.8, 0.5);
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        for leds in PLACED_STRIPS {
            let strip = strip(leds);
            let last = leds as usize - 1;
            let plain = draw_tuned(
                &struck(&config, &tuning, voice, QUIET),
                &strip,
                &config,
                &tuning,
            );
            for kick in [true, false] {
                let name = format!("{mode:?} {leds} kick {kick}");
                // How many LEDs a weak and a strong hit light.
                let mut lit = [0usize; 2];
                for (index, strength) in [0.0, 1.0].into_iter().enumerate() {
                    let engine = struck(&config, &tuning, voice, drum(kick, strength));
                    assert_eq!(engine.live_events(), 1);
                    let hit = draw_tuned(&engine, &strip, &config, &tuning);
                    let mut middle = 0;
                    for led in 0..=last {
                        let u = led as f32 / last as f32;
                        if u >= zone && u <= 1.0 - zone {
                            // The middle is the picture without the hit, pixel for pixel.
                            assert_eq!(hit[led], plain[led], "{name} LED {led}");
                            middle += 1;
                        } else {
                            assert!(at_least(hit[led], plain[led]), "{name} LED {led}");
                        }
                        if hit[led] != plain[led] {
                            lit[index] += 1;
                        }
                    }
                    assert!(middle >= 6, "{name}: {middle}");
                    // Both ends are lit, and alike in brightness (the hit is the same at both).
                    for end in [0, last] {
                        assert!(
                            brightness(hit[end]) > brightness(plain[end]) + 30,
                            "{name} strength {strength} LED {end}: {:?} {:?}",
                            channels(hit[end]),
                            channels(plain[end])
                        );
                    }
                    // The same hit under the default layout lies at its own place, away from the ends.
                    let scattered = draw_tuned(&engine, &strip, &config, &EffectTuning::DEFAULT);
                    assert_ne!(scattered, hit, "{name}");
                    // A single light takes the hit as it always did.
                    assert_eq!(
                        draw_tuned(&engine, &single(), &config, &tuning),
                        draw_tuned(&engine, &single(), &config, &EffectTuning::DEFAULT),
                        "{name}"
                    );
                }
                // A stronger hit reaches at least as far inward, on the longer strip farther.
                assert!(lit[1] >= lit[0] && lit[0] >= 2, "{name}: {lit:?}");
                if leds == 25 {
                    assert!(lit[1] > lit[0], "{name}: {lit:?}");
                }
            }
        }
        // A matrix: the zones run along the long axis only, whatever the row.
        let matrix = full_matrix(21, 6);
        let plain = draw_tuned(
            &struck(&config, &tuning, voice, QUIET),
            &matrix,
            &config,
            &tuning,
        );
        for kick in [true, false] {
            let engine = struck(&config, &tuning, voice, drum(kick, 1.0));
            let hit = draw_tuned(&engine, &matrix, &config, &tuning);
            let mut ends = [0usize; 2];
            for y in 0..6 {
                for x in 0..21 {
                    let led = y * 21 + x;
                    let u = x as f32 / 20.0;
                    if u >= zone && u <= 1.0 - zone {
                        assert_eq!(hit[led], plain[led], "{mode:?} kick {kick} {x} {y}");
                    } else if hit[led] != plain[led] {
                        ends[usize::from(x > 10)] += 1;
                    }
                }
            }
            assert!(
                ends[0] >= 2 && ends[1] >= 2,
                "{mode:?} kick {kick}: {ends:?}"
            );
        }
    }
}

#[test]
fn a_kick_lights_one_end_and_a_snare_the_other() {
    let tuning = split();
    let zone = tuning.performance_hit_zone;
    let voice = sung(0.8, 0.5);
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        for leds in PLACED_STRIPS {
            let strip = strip(leds);
            let last = leds as usize - 1;
            let plain = draw_tuned(
                &struck(&config, &tuning, voice, QUIET),
                &strip,
                &config,
                &tuning,
            );
            // The kick alone, the snare alone, and both in one frame.
            for (kick, snare) in [(true, false), (false, true), (true, true)] {
                let name = format!("{mode:?} {leds} kick {kick} snare {snare}");
                let engine = struck(&config, &tuning, voice, beat(kick, snare, false));
                let hit = draw_tuned(&engine, &strip, &config, &tuning);
                for led in 0..=last {
                    let u = led as f32 / last as f32;
                    // Outside the end zone of a drum that hit, the picture is the one without the hits.
                    let first = kick && u < zone;
                    let second = snare && u > 1.0 - zone;
                    if !first && !second {
                        assert_eq!(hit[led], plain[led], "{name} LED {led}");
                    } else {
                        assert!(at_least(hit[led], plain[led]), "{name} LED {led}");
                    }
                }
                for (end, was_hit) in [(0, kick), (last, snare)] {
                    assert_eq!(
                        brightness(hit[end]) > brightness(plain[end]) + 30,
                        was_hit,
                        "{name} LED {end}"
                    );
                }
                // A reversed device mirrors the whole picture, the drums' ends with it.
                let mut mirrored = draw_reversed(&engine, &strip, &config, &tuning);
                mirrored.reverse();
                assert_eq!(mirrored, hit, "{name}");
            }
        }
    }
}

#[test]
fn layers_that_give_way_do_not_wash_out_the_voice() {
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        for leds in PLACED_STRIPS {
            let zone = strip(leds);
            let last = leds as usize - 1;
            // Whatever colour the voice takes.
            for choice in [0.0, 1.0, 2.0] {
                // Every cell twinkles, so the LEDs looked at do.
                let adds = EffectTuning {
                    performance_voice_color: choice,
                    performance_shimmer_density: 10.0,
                    ..EffectTuning::DEFAULT
                };
                let gives = yielding(adds);
                // The glow's centre on an LED in the middle, at full level; an LED near the first end that the
                // glow does not reach.
                let sung_on = last / 2;
                let far = (adds.performance_hit_inset * last as f32).ceil() as usize;
                let place = |led: usize| led as f32 / last as f32;
                let inset = adds.performance_voice_inset;
                let voice = sung(1.0, (place(sung_on) - inset) / (1.0 - 2.0 * inset));
                for (what, frame) in [
                    ("kick", drum(true, 1.0)),
                    ("snare", drum(false, 1.0)),
                    ("twinkle", twinkling()),
                    ("sparkle", sparkling()),
                ] {
                    for (on_the_voice, led) in [(true, sung_on), (false, far)] {
                        let name =
                            format!("{mode:?} {leds} voice colour {choice} {what} LED {led}");
                        let strike = |frame: BeatFrame| {
                            let mut engine = struck(&config, &adds, voice, frame);
                            centre_hits(&mut engine, place(led), &adds);
                            aim_sparkles(&mut engine, leds as usize, led);
                            peak_twinkle(&mut engine, led, &adds);
                            engine
                        };
                        let plain = strike(QUIET);
                        assert!(plain.voice().0 > 0.999);
                        let base = draw_tuned(&plain, &zone, &config, &adds);
                        // Without drums and shimmer nothing gives way.
                        assert_eq!(draw_tuned(&plain, &zone, &config, &gives), base);
                        let engine = strike(frame);
                        let added = draw_tuned(&engine, &zone, &config, &adds);
                        let gave = draw_tuned(&engine, &zone, &config, &gives);
                        // Adding up, the layer brightens the LED it lies on.
                        assert!(
                            at_least(added[led], base[led])
                                && brightness(added[led]) > brightness(base[led]) + 8,
                            "{name}: {:?} {:?}",
                            channels(added[led]),
                            channels(base[led])
                        );
                        if on_the_voice {
                            // Under the whole of the voice it is gone: the voice is not washed out.
                            assert_eq!(gave[led], base[led], "{name}");
                        } else {
                            // Where there is no voice it shows as it always did.
                            assert_eq!(gave[led], added[led], "{name}");
                        }
                        // Nowhere does giving way add light, or take any of the picture without the layer.
                        for other in 0..=last {
                            assert!(at_least(added[other], gave[other]), "{name} LED {other}");
                            assert!(at_least(gave[other], base[other]), "{name} LED {other}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn layers_that_give_way_keep_the_shimmer_off_the_drums() {
    for mode in MODES {
        let config = config(EffectKind::Performance, mode);
        for leds in PLACED_STRIPS {
            let zone = strip(leds);
            let last = leds as usize - 1;
            let place = |led: usize| led as f32 / last as f32;
            // The drum's whole light on one LED: its own place under the default layout, the ends otherwise.
            for (layout, kick_led, snare_led) in [
                (0.0, last / 2, last / 2),
                (1.0, 0, last),
                (1.0, last, 0),
                (2.0, 0, last),
            ] {
                // Every cell twinkles, so the LEDs looked at do.
                let adds = EffectTuning {
                    performance_hit_layout: layout,
                    performance_shimmer_density: 10.0,
                    ..EffectTuning::DEFAULT
                };
                let gives = yielding(adds);
                for (kick, led) in [(true, kick_led), (false, snare_led)] {
                    for (what, highs) in [("twinkle", twinkling()), ("sparkle", sparkling())] {
                        let name = format!("{mode:?} {leds} layout {layout} kick {kick} {what}");
                        let strike = |frame: BeatFrame| {
                            let mut engine = struck(&config, &adds, VoiceInput::SILENT, frame);
                            centre_hits(&mut engine, place(last / 2), &adds);
                            aim_sparkles(&mut engine, leds as usize, led);
                            peak_twinkle(&mut engine, led, &adds);
                            engine
                        };
                        let mut both = drum(kick, 1.0);
                        both.high = highs.high;
                        let both = strike(both);
                        let drums = strike(drum(kick, 1.0));
                        let shimmer = strike(highs);
                        let quiet = strike(QUIET);
                        let draw = |engine: &EffectEngine, tuning: &EffectTuning| {
                            draw_tuned(engine, &zone, &config, tuning)
                        };
                        // Adding up, the shimmer brightens the LED the drum is on.
                        let added = draw(&both, &adds);
                        let hit = draw(&drums, &adds);
                        assert!(
                            brightness(added[led]) > brightness(hit[led]),
                            "{name}: {:?} {:?}",
                            channels(added[led]),
                            channels(hit[led])
                        );
                        // Giving way, it adds nothing there; the drum itself is as bright as ever.
                        let gave = draw(&both, &gives);
                        assert_eq!(draw(&drums, &gives), hit, "{name}");
                        assert_eq!(gave[led], hit[led], "{name}");
                        // Elsewhere the shimmer is only dimmed where a drum is, never under the drum's own light
                        // and never over what adding up shows.
                        for other in 0..=last {
                            assert!(at_least(gave[other], hit[other]), "{name} LED {other}");
                            assert!(at_least(added[other], gave[other]), "{name} LED {other}");
                        }
                        // Without a drum (and a voice) the shimmer shows on every cell as it always did.
                        let alone = draw(&shimmer, &adds);
                        assert_eq!(draw(&shimmer, &gives), alone, "{name}");
                        assert!(
                            brightness(alone[led]) > brightness(draw(&quiet, &adds)[led]) + 8,
                            "{name}"
                        );
                    }
                }
            }
        }
    }
}
