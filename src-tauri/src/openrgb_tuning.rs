//! The live tuning entry of the OpenRGB lighting (ADR 0066 D6): every fixed number of the effects, of the beat (onset)
//! detection, of the voice (melody) estimator and of the lighting's two colours, readable and changeable by name while
//! the lights run.
//!
//! - **Not a setting.** No interface shows it; it is in every build; the values live only in this process's memory
//!   (never `settings.json` or any other storage) and are the defaults again after a restart.
//! - **One flat list of names** in four groups: `effect.<field>` = every field of
//!   [`EffectTuning`] (`player_openrgb::effects`), `onset.<field>` = every field of [`OnsetParams`]
//!   (`player_visualizer::onset`), `melody.<field>` = every field of [`MelodyParams`]
//!   (`player_visualizer::melody`), [`ACCENT_DISTANCE`] = the secondary colour's minimum hue distance and
//!   [`LED_MIN_VALUE_NAME`] = the lighting colours' minimum HSV value (`player_accent`).
//! - **Readers copy once per frame**: the lighting worker ([`effect`]) and the visualizer's emitter thread
//!   ([`onset`], [`melody`]) take a short read lock; the audio thread never touches it. The hue distance and the
//!   minimum value are handed to the accent service, which keeps every picked image's hue vote, so the lighting's two
//!   colours of the accent in use are taken again at once ([`crate::openrgb::refresh_light_colours`]) without
//!   decoding an image.
//! - **A change is all or nothing**: [`openrgb_tuning_set`] with an unknown name, a value that is not a finite
//!   number, a hue distance outside 0..=180 or a minimum value outside 0..=1 changes nothing and names every
//!   offender.

use std::sync::{LazyLock, RwLock};

use player_accent::{LED_MIN_VALUE, SECONDARY_MIN_HUE_DISTANCE_DEG};
use player_openrgb::effects::EffectTuning;
use player_visualizer::melody::MelodyParams;
use player_visualizer::onset::OnsetParams;
use serde::Serialize;

/// Prefix of the [`EffectTuning`] fields.
const EFFECT_PREFIX: &str = "effect.";
/// Prefix of the [`OnsetParams`] fields.
const ONSET_PREFIX: &str = "onset.";
/// Prefix of the [`MelodyParams`] fields.
const MELODY_PREFIX: &str = "melody.";
/// The secondary colour's minimum hue distance in degrees.
pub const ACCENT_DISTANCE: &str = "accent.secondaryMinHueDistanceDeg";
/// The hue distance is a circular distance.
const ACCENT_DISTANCE_RANGE: (f32, f32) = (0.0, 180.0);
/// The lighting colours' minimum HSV value (0..=1).
pub const LED_MIN_VALUE_NAME: &str = "accent.ledMinValue";
const LED_MIN_VALUE_RANGE: (f32, f32) = (0.0, 1.0);

/// Everything the entry can change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveTuning {
    pub effect: EffectTuning,
    pub onset: OnsetParams,
    pub melody: MelodyParams,
    pub secondary_min_hue_distance_deg: f32,
    pub led_min_value: f32,
}

impl Default for LiveTuning {
    fn default() -> Self {
        Self {
            effect: EffectTuning::DEFAULT,
            onset: OnsetParams::default(),
            melody: MelodyParams::default(),
            secondary_min_hue_distance_deg: SECONDARY_MIN_HUE_DISTANCE_DEG as f32,
            led_min_value: LED_MIN_VALUE as f32,
        }
    }
}

static TUNING: LazyLock<RwLock<LiveTuning>> = LazyLock::new(|| RwLock::new(LiveTuning::default()));

fn current() -> LiveTuning {
    *TUNING
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The effects' numbers in use (the lighting worker copies them once per frame).
pub fn effect() -> EffectTuning {
    current().effect
}

/// The beat detection's numbers in use (the visualizer's emitter thread copies them once per frame).
pub fn onset() -> OnsetParams {
    current().onset
}

/// The voice estimator's numbers in use (the visualizer's emitter thread copies them once per frame).
pub fn melody() -> MelodyParams {
    current().melody
}

/// One tunable as the commands list it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TuningFieldValue {
    /// `effect` | `onset` | `melody` | `accent`.
    pub group: &'static str,
    /// The full name, e.g. `effect.pulse_speed`.
    pub name: String,
    pub value: f32,
    pub default: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TuningListing {
    pub fields: Vec<TuningFieldValue>,
}

fn listing(tuning: &LiveTuning) -> TuningListing {
    let mut fields = Vec::with_capacity(
        EffectTuning::FIELDS.len() + OnsetParams::FIELDS.len() + MelodyParams::FIELDS.len() + 2,
    );
    for field in EffectTuning::FIELDS {
        fields.push(TuningFieldValue {
            group: "effect",
            name: format!("{EFFECT_PREFIX}{}", field.name),
            value: tuning.effect.get(field.name).unwrap_or(field.default),
            default: field.default,
        });
    }
    for &(name, default) in OnsetParams::FIELDS {
        fields.push(TuningFieldValue {
            group: "onset",
            name: format!("{ONSET_PREFIX}{name}"),
            value: tuning.onset.get(name).unwrap_or(default),
            default,
        });
    }
    for &(name, default) in MelodyParams::FIELDS {
        fields.push(TuningFieldValue {
            group: "melody",
            name: format!("{MELODY_PREFIX}{name}"),
            value: tuning.melody.get(name).unwrap_or(default),
            default,
        });
    }
    fields.push(TuningFieldValue {
        group: "accent",
        name: ACCENT_DISTANCE.to_owned(),
        value: tuning.secondary_min_hue_distance_deg,
        default: SECONDARY_MIN_HUE_DISTANCE_DEG as f32,
    });
    fields.push(TuningFieldValue {
        group: "accent",
        name: LED_MIN_VALUE_NAME.to_owned(),
        value: tuning.led_min_value,
        default: LED_MIN_VALUE as f32,
    });
    TuningListing { fields }
}

/// `tuning` with `values` applied, or the message naming every unknown name and every unusable value (then nothing
/// is applied).
fn applied(
    tuning: &LiveTuning,
    values: &serde_json::Map<String, serde_json::Value>,
) -> Result<LiveTuning, String> {
    let mut next = *tuning;
    let mut unknown: Vec<&str> = Vec::new();
    let mut unusable: Vec<&str> = Vec::new();
    for (name, value) in values {
        let number = value
            .as_f64()
            .map(|number| number as f32)
            .filter(|number| number.is_finite());
        let known = if let Some(field) = name.strip_prefix(EFFECT_PREFIX) {
            next.effect.get(field).is_some()
        } else if let Some(field) = name.strip_prefix(ONSET_PREFIX) {
            next.onset.get(field).is_some()
        } else if let Some(field) = name.strip_prefix(MELODY_PREFIX) {
            next.melody.get(field).is_some()
        } else {
            name == ACCENT_DISTANCE || name == LED_MIN_VALUE_NAME
        };
        if !known {
            unknown.push(name);
            continue;
        }
        let Some(number) = number else {
            unusable.push(name);
            continue;
        };
        if let Some(field) = name.strip_prefix(EFFECT_PREFIX) {
            next.effect.set(field, number);
        } else if let Some(field) = name.strip_prefix(ONSET_PREFIX) {
            next.onset.set(field, number);
        } else if let Some(field) = name.strip_prefix(MELODY_PREFIX) {
            next.melody.set(field, number);
        } else if name == ACCENT_DISTANCE {
            if (ACCENT_DISTANCE_RANGE.0..=ACCENT_DISTANCE_RANGE.1).contains(&number) {
                next.secondary_min_hue_distance_deg = number;
            } else {
                unusable.push(name);
            }
        } else if (LED_MIN_VALUE_RANGE.0..=LED_MIN_VALUE_RANGE.1).contains(&number) {
            next.led_min_value = number;
        } else {
            unusable.push(name);
        }
    }
    if unknown.is_empty() && unusable.is_empty() {
        return Ok(next);
    }
    let mut parts = Vec::new();
    if !unknown.is_empty() {
        parts.push(format!("未知的調整項目：{}", unknown.join("、")));
    }
    if !unusable.is_empty() {
        parts.push(format!(
            "不是可用的有限數值（{ACCENT_DISTANCE} 須在 {}–{} 之間，{LED_MIN_VALUE_NAME} 須在 {}–{} 之間）：{}",
            ACCENT_DISTANCE_RANGE.0,
            ACCENT_DISTANCE_RANGE.1,
            LED_MIN_VALUE_RANGE.0,
            LED_MIN_VALUE_RANGE.1,
            unusable.join("、")
        ));
    }
    Err(format!("{}；沒有套用任何變更。", parts.join("；")))
}

/// Makes `next` the tuning in use and tells the parts that do not read it per frame.
fn store(next: LiveTuning) -> TuningListing {
    let colours_changed = {
        let mut tuning = TUNING
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let changed = tuning.secondary_min_hue_distance_deg != next.secondary_min_hue_distance_deg
            || tuning.led_min_value != next.led_min_value;
        *tuning = next;
        changed
    };
    if colours_changed {
        let service = crate::accent_service();
        service.set_secondary_min_hue_distance(f64::from(next.secondary_min_hue_distance_deg));
        service.set_led_min_value(f64::from(next.led_min_value));
        crate::openrgb::refresh_light_colours();
    }
    listing(&next)
}

/// Every tunable with its value in use and its default.
#[tauri::command]
pub(crate) fn openrgb_tuning_get() -> TuningListing {
    listing(&current())
}

/// Changes the named tunables (`{ "effect.pulse_speed": 1.4, … }`) from the next frame on and returns the new
/// listing. Memory only. On an error nothing is changed.
#[tauri::command]
pub(crate) fn openrgb_tuning_set(
    values: serde_json::Map<String, serde_json::Value>,
) -> Result<TuningListing, String> {
    Ok(store(applied(&current(), &values)?))
}

/// Every tunable back to its default.
#[tauri::command]
pub(crate) fn openrgb_tuning_reset() -> TuningListing {
    store(LiveTuning::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn values(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn the_listing_names_every_field_of_the_four_groups_once() {
        let listing = listing(&LiveTuning::default());
        let count = |group: &str| listing.fields.iter().filter(|f| f.group == group).count();
        assert_eq!(count("effect"), EffectTuning::FIELDS.len());
        assert_eq!(count("onset"), OnsetParams::FIELDS.len());
        assert_eq!(count("melody"), MelodyParams::FIELDS.len());
        assert_eq!(count("accent"), 2);
        let mut names: Vec<&str> = listing.fields.iter().map(|f| f.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), listing.fields.len());
        for field in &listing.fields {
            assert!(field.name.starts_with(&format!("{}.", field.group)));
            assert_eq!(field.value, field.default, "{}", field.name);
        }
        assert!(names.contains(&"effect.pulse_speed"));
        assert!(names.contains(&"onset.threshold_factor"));
        assert!(names.contains(&"melody.pitch_low_hz"));
        assert!(names.contains(&ACCENT_DISTANCE));
        assert!(names.contains(&LED_MIN_VALUE_NAME));
        let json = serde_json::to_value(&listing).unwrap();
        let first = &json["fields"][0];
        for key in ["group", "name", "value", "default"] {
            assert!(first.get(key).is_some(), "{key}");
        }
    }

    #[test]
    fn every_listed_name_can_be_set() {
        let defaults = LiveTuning::default();
        for field in listing(&defaults).fields {
            // A value inside every field's range (the minimum value is 0..=1).
            let wanted: f32 = if field.name == LED_MIN_VALUE_NAME {
                0.75
            } else {
                7.0
            };
            let next = applied(&defaults, &values(json!({ field.name.clone(): wanted }))).unwrap();
            let shown = listing(&next);
            let changed: Vec<_> = shown
                .fields
                .iter()
                .filter(|f| f.value != f.default)
                .collect();
            assert_eq!(changed.len(), 1, "{}", field.name);
            assert_eq!(changed[0].name, field.name);
            assert_eq!(changed[0].value, wanted);
        }
    }

    #[test]
    fn a_bad_entry_rejects_the_whole_change_and_is_named() {
        let defaults = LiveTuning::default();
        let error = applied(
            &defaults,
            &values(json!({
                "effect.pulse_speed": 2.0,
                "effect.nope": 1.0,
                "pulse_speed": 1.0,
                "onset.lag_seconds": "0.1",
                "onset.mean_seconds": 1e300,
                "melody.nope": 1.0,
                "melody.harmonics": null,
                ACCENT_DISTANCE: 200,
                LED_MIN_VALUE_NAME: 1.5,
            })),
        )
        .unwrap_err();
        for name in [
            "effect.nope",
            "pulse_speed",
            "onset.lag_seconds",
            "onset.mean_seconds",
            "melody.nope",
            "melody.harmonics",
            ACCENT_DISTANCE,
            LED_MIN_VALUE_NAME,
        ] {
            assert!(error.contains(name), "{name}: {error}");
        }
        assert!(!error.contains("effect.pulse_speed"), "{error}");
        // Several good values apply together.
        let next = applied(
            &defaults,
            &values(json!({
                "effect.pulse_speed": 2.0,
                "onset.threshold_factor": 1.25,
                "melody.stay_ratio": 0.3,
                ACCENT_DISTANCE: 45,
                LED_MIN_VALUE_NAME: 0.35,
            })),
        )
        .unwrap();
        assert_eq!(next.effect.pulse_speed, 2.0);
        assert_eq!(next.onset.threshold_factor, 1.25);
        assert_eq!(next.melody.stay_ratio, 0.3);
        assert_eq!(next.secondary_min_hue_distance_deg, 45.0);
        assert_eq!(next.led_min_value, 0.35);
        assert_eq!(applied(&defaults, &values(json!({}))), Ok(defaults));
    }
}
