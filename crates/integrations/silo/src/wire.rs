//! Silo's values, as far as the remote reads them. Everything a server may leave out has a default.

use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub page: PageInfo,
    pub total: usize,
    /// Sent back as `cursor` with a `seek` to another part of the same list.
    pub window_cursor: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PageInfo {
    pub has_more: bool,
    pub next_cursor: String,
}

/// What a part of the server says of itself: each of its capability answers, with the fields this remote asks after.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub state: String,
    pub allowed: Option<bool>,
    pub features: Vec<String>,
    pub letter_index: bool,
    pub row_item_limit_max: u32,
}

impl Capabilities {
    /// Anything but a plain yes is a no.
    pub fn usable(&self) -> bool {
        self.state == "available" && self.allowed != Some(false)
    }

    pub fn has(&self, feature: &str) -> bool {
        self.usable() && self.features.iter().any(|f| f == feature)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub server_id: String,
}

/// The account this remote is signed in to.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Account {
    pub id: String,
    pub role: String,
}

/// What the server streams of its live channels, as an administrator is told.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LiveStreams {
    pub viewers: Vec<LiveViewer>,
}

/// Somebody who watches a live channel.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiveViewer {
    pub session_id: String,
    pub user_id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub state: String,
    pub paused: bool,
    pub channel_id: String,
    pub channel_name: String,
    pub channel_number: String,
    pub channel_logo_url: String,
    /// What is on, where the guide has that.
    pub program_title: String,
    /// As the app calls it: "tvOS", "android-tv".
    pub device_platform: String,
}

impl LiveViewer {
    /// The kind of device, in the words of `Device::platform`.
    pub fn platform(&self) -> String {
        self.device_platform.trim().to_lowercase().replace('-', "_")
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub has_pin: bool,
    pub is_primary: bool,
}

/// Something that one of the account's profiles plays, as the household's first profile is told of it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HouseholdSession {
    pub id: String,
    pub profile_id: Option<String>,
    pub profile_name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UserLibrary {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub poster_url: String,
}

/// A title as lists and title pages give it: a film, a series, a season or an episode.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Item {
    pub content_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub year: i32,
    /// Minutes.
    pub runtime: i64,
    pub overview: String,
    pub genres: Vec<String>,
    pub content_rating: String,
    pub rating_imdb: f64,
    pub rating_tmdb: f64,
    pub poster_url: String,
    pub poster_is_episode_still: bool,
    pub season_poster_url: String,
    pub series_poster_url: String,
    pub backdrop_url: String,
    pub backdrop_is_episode_still: bool,
    pub series_backdrop_url: String,
    pub series_id: String,
    pub series_title: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub duration_seconds: f64,
    pub position_seconds: f64,
    pub play_content_id: String,
    pub user_state: UserState,
    /// Title pages only.
    pub user_data: UserData,
    pub versions: Vec<Version>,
    pub playback_variants: Vec<Variant>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UserState {
    pub played: bool,
    pub unplayed_count: i64,
    pub watched_count: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UserData {
    pub played: bool,
    pub is_in_progress: bool,
    pub position_seconds: f64,
    pub duration_seconds: f64,
    pub watched_count: i64,
    pub unplayed_count: i64,
    pub last_file_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Variant {
    pub default_file_id: String,
}

/// One file of a title.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Version {
    pub file_id: String,
    /// Seconds.
    pub duration: i64,
    pub effective_audio_track_index: Option<usize>,
    pub presentation_part_total: i64,
    pub audio_tracks: Vec<AudioTrack>,
    pub subtitle_tracks: Vec<SubtitleTrack>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AudioTrack {
    pub codec: String,
    pub profile: String,
    pub channels: i64,
    pub language: String,
    pub title: String,
    pub embedded_title: String,
    #[serde(rename = "default")]
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SubtitleTrack {
    pub external: bool,
    pub language: String,
    pub title: String,
    pub embedded_title: String,
    pub forced: bool,
    pub hearing_impaired: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Season {
    pub season_number: i64,
    pub title: String,
    pub overview: String,
    pub poster_url: String,
    pub episode_count: i64,
    pub is_specials: bool,
    pub user_data: UserData,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Episode {
    pub content_id: String,
    pub season_number: i64,
    pub episode_number: i64,
    pub title: String,
    pub overview: String,
    pub runtime: i64,
    pub still_url: String,
    pub user_data: UserData,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Letters {
    pub total: usize,
    pub runs: Vec<shelf::browser::Run>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HomeLayout {
    pub sections: Vec<HomeSection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HomeSection {
    pub id: String,
    pub section_type: String,
}

/// The devices signed in to the profile with their app open, and what each plays.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub self_id: String,
    pub revision: i64,
    pub devices: Vec<Device>,
    /// What this device is asked to do.
    pub commands: Vec<Command>,
    /// What became of this device's own requests.
    pub operations: Vec<Operation>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub session_id: String,
    pub content_id: String,
    pub file_id: String,
    /// Seconds, when the server answered.
    pub position: f64,
    pub paused: bool,
    pub audio_track_id: String,
    pub subtitle_track_id: String,
    pub subtitles_off: bool,
    /// Where it is reached at home, when it is a TV there. One the server does not list has no id.
    #[serde(skip)]
    pub home: Option<SocketAddr>,
    /// Whose playback it is.
    #[serde(skip)]
    pub whose: Whose,
    /// The live channel it shows, of which it says nothing itself.
    #[serde(skip)]
    pub live: Option<LiveViewer>,
}

/// Whose playback something is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Whose {
    #[default]
    Unknown,
    /// A profile's of this account, by its id and its name.
    Of(String, String),
    /// Somebody's with another account on the server.
    Stranger,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Command {
    pub id: String,
    pub action: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Operation {
    pub id: String,
    pub action: String,
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct OperationRequest {
    pub id: String,
    pub action: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub session_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub target_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub content_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub audio_track_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub subtitle_track_id: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub subtitles_off: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub interval: u64,
    pub expires_in: u64,
}

/// What a device waits to be approved for.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DeviceRequest {
    pub match_code: String,
    pub client_purpose: String,
    pub temporary: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DevicePoll {
    pub status: String,
    pub poll_after: u64,
    pub tokens: Option<Tokens>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Seconds.
    pub expires_in: u64,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tokens(expires in {} s)", self.expires_in)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PinCheck {
    pub valid: bool,
    pub profile_token: Option<String>,
}
