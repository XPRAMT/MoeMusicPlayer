//! Windows: the audio engine has a single state listener (`PlayerHandle::set_state_listener`); this module is that
//! listener and passes every state change on to each part that follows it (the native lyrics' 「暫停時隱藏」, the
//! OpenRGB lighting). Called on the audio worker: listeners must not block.

use std::sync::{Arc, RwLock};

use player_audio_windows::{PlaybackState, StateListener};

static LISTENERS: RwLock<Vec<StateListener>> = RwLock::new(Vec::new());

/// The one listener installed on the engine.
pub fn fan_out() -> StateListener {
    Arc::new(|state: PlaybackState| {
        let listeners = LISTENERS
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for listener in listeners.iter() {
            listener(state);
        }
    })
}

/// Adds a follower of every later state change.
pub fn add(listener: StateListener) {
    LISTENERS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(listener);
}
