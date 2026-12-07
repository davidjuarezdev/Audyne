//! Service-neutral descriptions of music: what to fetch, at what quality, and what came back.
//!
//! The metadata structs are a first cut. They hold what the downloader and tagger need today
//! and will grow while the Qobuz plugin is written. `extra` carries service-specific fields
//! so nothing has to be dropped while the shared fields settle.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaKind {
    Track,
    Album,
    Playlist,
    Artist,
}

/// "This item on this service", usually parsed from a URL the user pasted.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MediaRef {
    /// The plugin's [`ServiceInfo::id`](crate::ServiceInfo::id), such as `"qobuz"`.
    pub service: String,
    pub kind: MediaKind,
    /// The service's own id for the item.
    pub id: String,
}

/// Quality tiers, lowest first, shared by every service.
///
/// The order matters: `Quality::Cd < Quality::HiRes192`, so "the best up to what the user
/// asked for" is a comparison. Each plugin maps a tier to its own format codes
/// (Qobuz: 5, 6, 7, 27).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Quality {
    /// Lossy, about 128 kbps.
    Lossy128,
    /// Lossy, about 320 kbps (Qobuz format 5, MP3).
    Lossy320,
    /// Lossless 16-bit / 44.1 kHz (Qobuz format 6).
    Cd,
    /// Lossless 24-bit up to 96 kHz (Qobuz format 7).
    HiRes96,
    /// Lossless 24-bit up to 192 kHz (Qobuz format 27).
    HiRes192,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Codec {
    Flac,
    Mp3,
    Aac,
}

/// The file the host ends up writing, after any decryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Container {
    Flac,
    Mp3,
    /// MP4 / M4A. Qobuz's encrypted route serves its MP3 tier inside MP4.
    Mp4,
}

impl Container {
    /// File extension without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
            Self::Mp4 => "m4a",
        }
    }
}

/// What a download plan will produce, as far as the service told us before downloading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFormat {
    pub codec: Codec,
    pub container: Container,
    pub bit_depth: Option<u8>,
    pub sample_rate_hz: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artist {
    pub id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackInfo {
    pub id: String,
    pub title: String,
    /// "Remastered 2011", "Live", and similar.
    pub version: Option<String>,
    pub artists: Vec<Artist>,
    pub album_id: Option<String>,
    pub album_title: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub duration_secs: Option<u32>,
    pub isrc: Option<String>,
    pub explicit: bool,
    /// Highest tier the service lists for this track, if it says.
    pub max_quality: Option<Quality>,
    /// False when the service lists the track but will not stream it to this account.
    pub streamable: bool,
    /// Service-specific fields (composer, work, copyright...), kept for the tagger.
    pub extra: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumInfo {
    pub id: String,
    pub title: String,
    pub version: Option<String>,
    pub artists: Vec<Artist>,
    /// As the service gives it, usually `YYYY-MM-DD`.
    pub release_date: Option<String>,
    pub label: Option<String>,
    pub upc: Option<String>,
    pub genres: Vec<String>,
    /// Largest cover image the service offers.
    pub cover_url: Option<String>,
    pub track_count: Option<u32>,
    pub disc_count: Option<u32>,
    /// Every track, in order. Empty when the album appears inside an artist listing or a
    /// search result; resolve the album itself to fill it.
    pub tracks: Vec<TrackInfo>,
    pub extra: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistInfo {
    pub id: String,
    pub title: String,
    pub owner: Option<String>,
    pub tracks: Vec<TrackInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistInfo {
    pub artist: Artist,
    /// The artist's releases, each with `tracks` left empty.
    pub albums: Vec<AlbumInfo>,
}

/// The result of looking up a [`MediaRef`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolved {
    Track(TrackInfo),
    Album(AlbumInfo),
    Playlist(PlaylistInfo),
    Artist(ArtistInfo),
}

/// One search result, enough to show in a list and to resolve later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub media: MediaRef,
    pub title: String,
    /// Artist names, album title, year: whatever helps tell results apart.
    pub subtitle: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_tiers_order_lowest_first() {
        assert!(Quality::Lossy128 < Quality::Lossy320);
        assert!(Quality::Lossy320 < Quality::Cd);
        assert!(Quality::Cd < Quality::HiRes96);
        assert!(Quality::HiRes96 < Quality::HiRes192);
    }

    #[test]
    fn container_extensions() {
        assert_eq!(Container::Flac.extension(), "flac");
        assert_eq!(Container::Mp4.extension(), "m4a");
    }
}
