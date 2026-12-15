//! Windows media-index adapter.
//!
//! The adapter prefers a trustworthy platform index when one can be proven complete for the
//! configured root. The initial implementation uses a complete filesystem traversal because an
//! empty Windows Search result alone cannot prove that a root was indexed.

#[cfg(windows)]
mod windows;

#[cfg(windows)]
mod artwork;

#[cfg(windows)]
mod lyrics;

#[cfg(windows)]
mod system_index;

pub mod endpoint_volume;
pub mod taskbar;

#[cfg(windows)]
pub use player_core::windows_locator_key;

#[cfg(windows)]
pub use windows::{
    is_supported_audio_file, is_video_mp4, read_standalone_audio_metadata,
    supported_audio_extensions, WindowsMediaIndex,
};

#[cfg(windows)]
pub use artwork::{find_artwork, ArtworkLookup};

#[cfg(windows)]
pub use lyrics::{
    find_all_lyrics, find_all_lyrics_of_kinds, find_lyrics, find_lyrics_of_kinds, FoundLyrics,
    LyricsLookup,
};
