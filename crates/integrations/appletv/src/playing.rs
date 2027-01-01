//! What the TV is playing, from its `NowPlayingInfo` events. pyatv does not read these (it takes what is playing
//! from MRP over AirPlay); the reading here follows ratv (github.com/henrikwidlund/ratv, Apache-2.0), which found
//! and verified them on tvOS 26 and 27.
//!
//! Each event carries a keyed archive (`NSKeyedArchiver`, a binary property list) of a `TVRCNowPlayingInfo`. Most
//! events hold only what changed: the state and rate on their own, or the metadata, which always comes whole and
//! with the picture.

use crate::error::{Error, Result};
use crate::plist::{self, Plist};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The archive counts time from the start of 2001, as Apple does.
const APPLE_EPOCH: Duration = Duration::from_secs(978_307_200);
const STATE_PLAYING: i64 = 1;
const STATE_STOPPED: i64 = 3;
/// What Spotify's identifiers begin with: `spotify:track:...`, `spotify:episode:...`. Its app does not name itself, but gives
/// one with all it plays, as seen in December 2026.
const SPOTIFYS: &str = "spotify:";
pub(crate) const SPOTIFY: &str = "com.spotify.client";

/// What is on, as the rest of r3cui wants it.
#[derive(Clone, PartialEq)]
pub struct Playing {
    pub title: String,
    /// The bundle identifier of the app playing it, when the app says.
    pub app: Option<String>,
    /// What that app itself calls it, when it says: a song in Spotify is `spotify:track:...`.
    pub identifier: Option<String>,
    pub paused: bool,
    /// Where it was at `measured_at`; it runs on from there unless paused.
    pub position: Duration,
    pub measured_at: Instant,
    /// Zero for a live stream.
    pub total: Duration,
    /// The picture as the TV sent it, usually a JPEG.
    pub artwork: Option<Arc<[u8]>>,
    /// It is the very picture the title before had. That title may be of the same album, or the app has not sent the new one
    /// yet, and may never do.
    pub is_former: bool,
}

impl std::fmt::Debug for Playing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let artwork = self.artwork.as_ref().map(|image| format!("{} bytes", image.len()));
        f.debug_struct("Playing").field("title", &self.title).field("app", &self.app).field("identifier", &self.identifier).field("paused", &self.paused).field("position", &self.position).field("total", &self.total).field("artwork", &artwork).finish()
    }
}

/// Everything the events have said so far.
#[derive(Default)]
pub(crate) struct NowPlaying {
    state: Option<i64>,
    rate: Option<f64>,
    title: Option<String>,
    app: Option<String>,
    identifier: Option<String>,
    total: Duration,
    position: Duration,
    measured_at: Option<Instant>,
    artwork: Option<Arc<[u8]>>,
    /// The picture of the title before.
    former: Option<Arc<[u8]>>,
}

pub(crate) fn apple_time(now: SystemTime) -> f64 {
    now.duration_since(UNIX_EPOCH + APPLE_EPOCH).map(|d| d.as_secs_f64()).unwrap_or_default()
}

fn seconds(value: f64) -> Duration {
    Duration::try_from_secs_f64(value).unwrap_or_default()
}

/// Follows a reference into the archive's objects. Reference 0 is `$null`: the field was not sent.
pub(crate) fn resolve<'a>(objects: &'a [Plist], value: &'a Plist) -> Option<&'a Plist> {
    match value {
        Plist::Uid(0) => None,
        Plist::Uid(index) => objects.get(usize::try_from(*index).ok()?),
        other => Some(other),
    }
}

fn field<'a>(objects: &'a [Plist], object: &'a Plist, key: &str) -> Option<&'a Plist> {
    resolve(objects, object.get(key)?)
}

/// A string, plain or as an archived `NSString`.
fn text(objects: &[Plist], value: &Plist) -> Option<String> {
    value.as_str().or_else(|| field(objects, value, "NS.string")?.as_str()).map(String::from)
}

/// Bytes, plain or as an archived `NSData`.
fn data<'a>(objects: &'a [Plist], value: &'a Plist) -> Option<&'a [u8]> {
    value.as_data().or_else(|| field(objects, value, "NS.data")?.as_data())
}

/// All that an event's archive says, a line for each thing, for whoever works on this: pictures only by their size.
pub(crate) fn told(archive: &[u8]) -> Vec<String> {
    fn tell(objects: &[Plist], name: &str, value: &Plist, depth: usize, out: &mut Vec<String>) {
        if let Some(text) = text(objects, value) {
            out.push(format!("{name} = {text:?}"));
        } else if let Some(data) = data(objects, value) {
            out.push(format!("{name} = {} bytes", data.len()));
        } else if let (Plist::Dict(pairs), true) = (value, depth < 6) {
            let of = pairs.iter().filter(|(key, _)| key != "$class");
            of.for_each(|(key, value)| resolve(objects, value).into_iter().for_each(|value| tell(objects, &format!("{name}.{key}"), value, depth + 1, out)));
        } else if let (Plist::Array(all), true) = (value, depth < 6) {
            all.iter().enumerate().for_each(|(i, value)| resolve(objects, value).into_iter().for_each(|value| tell(objects, &format!("{name}[{i}]"), value, depth + 1, out)));
        } else if !matches!(value, Plist::Dict(_) | Plist::Array(_)) {
            out.push(format!("{name} = {value:?}"));
        }
    }
    let (mut out, archive) = (Vec::new(), plist::decode(archive).unwrap_or(Plist::Null));
    let objects = archive.get("$objects").and_then(Plist::as_array).unwrap_or_default();
    if let Some(root) = archive.get("$top").and_then(|top| field(objects, top, "root")) {
        tell(objects, "info", root, 0, &mut out);
    }
    out
}

impl NowPlaying {
    fn paused(&self) -> bool {
        self.state != Some(STATE_PLAYING)
    }

    fn position_at(&self, now: Instant) -> Duration {
        match self.measured_at {
            Some(then) if !self.paused() => self.position + now.saturating_duration_since(then).mul_f64(self.rate.unwrap_or(1.0).clamp(0.0, 8.0)),
            _ => self.position,
        }
    }

    /// Takes in one event's archive. `now` is the moment it arrived, on both clocks.
    pub fn apply(&mut self, archive: &[u8], now: Instant, wall: SystemTime) -> Result<()> {
        const BAD: Error = Error::Malformed("now-playing archive");
        let archive = plist::decode(archive)?;
        let objects = archive.get("$objects").and_then(Plist::as_array).ok_or(BAD)?;
        let root = archive.get("$top").and_then(|top| field(objects, top, "root")).ok_or(BAD)?;

        // Where it had got to, before the state or rate under it changes.
        let so_far = self.position_at(now);
        if let Some(state) = field(objects, root, "playbackState").and_then(Plist::as_i64) {
            self.state = Some(state);
        }
        if let Some(rate) = field(objects, root, "playbackRate").and_then(Plist::as_f64).filter(|r| r.is_finite()) {
            self.rate = Some(rate);
        }
        let metadata = field(objects, root, "metadata");
        let before = self.artwork.clone();
        match field(objects, root, "imageData").and_then(|image| data(objects, image)) {
            Some(image) if self.artwork.as_deref() != Some(image) => self.artwork = Some(image.into()),
            // The picture comes again with every metadata; metadata without one is an item that has none.
            None if metadata.is_some() => self.artwork = None,
            _ => {}
        }
        let Some(metadata) = metadata else {
            (self.position, self.measured_at) = (so_far, Some(now));
            return Ok(());
        };
        let number = |key| field(objects, metadata, key).and_then(Plist::as_f64).filter(|n| n.is_finite());
        let title = field(objects, metadata, "title").and_then(|t| text(objects, t));
        if title != self.title {
            self.former = before;
        }
        self.title = title;
        self.identifier = field(objects, root, "identifier").and_then(|i| text(objects, i));
        let is_spotifys = self.identifier.as_ref().is_some_and(|i| i.starts_with(SPOTIFYS));
        self.app = field(objects, metadata, "bundleID").and_then(|b| text(objects, b)).or(is_spotifys.then(|| SPOTIFY.into()));
        self.total = seconds(number("duration").unwrap_or_default());
        // `timeOffset` was true at `timestamp`; a playing item has moved on since, by the TV's clock and ours.
        let behind = number("timestamp").map(|at| (apple_time(wall) - at).max(0.0)).filter(|_| !self.paused()).unwrap_or_default();
        let position = seconds(number("timeOffset").unwrap_or_default() + behind * self.rate.unwrap_or(1.0));
        self.position = if self.total.is_zero() { position } else { position.min(self.total) };
        self.measured_at = Some(now);
        Ok(())
    }

    /// Nothing while there is no title, or once the item has stopped.
    pub fn playing(&self) -> Option<Playing> {
        let title = self.title.clone().filter(|t| !t.is_empty() && self.state != Some(STATE_STOPPED))?;
        Some(Playing { title, app: self.app.clone(), identifier: self.identifier.clone(), paused: self.paused(), position: self.position, measured_at: self.measured_at?, total: self.total, artwork: self.artwork.clone(), is_former: self.artwork.is_some() && self.artwork == self.former })
    }
}

/// The archive a TV sends, for the fake and the tests. `None` leaves a part out, as a TV does when only the rest
/// changed. The title goes in plain and the bundle identifier as an `NSString`, the picture as an `NSData`: a TV
/// sends each either way. An app that does not name itself is an empty one, and `identifier` what it calls the title.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn archive(state: Option<i64>, rate: Option<f64>, metadata: Option<(&str, &str, f64, f64, f64)>, identifier: Option<&str>, image: Option<&[u8]>) -> Vec<u8> {
    let uid = |objects: &mut Vec<Plist>, object: Plist| {
        objects.push(object);
        Plist::Uid(objects.len() as u64 - 1)
    };
    let dict = |pairs: Vec<(&str, Plist)>| Plist::Dict(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let mut objects = vec![Plist::Str("$null".into()), Plist::Null];
    let mut root = Vec::new();
    root.extend(state.map(|s| ("playbackState", Plist::Int(s))));
    root.extend(rate.map(|r| ("playbackRate", Plist::Real(r))));
    if let Some((title, app, total, offset, timestamp)) = metadata {
        let title = uid(&mut objects, Plist::Str(title.into()));
        let app = if app.is_empty() { Plist::Uid(0) } else {
            let bundle = uid(&mut objects, Plist::Str(app.into()));
            uid(&mut objects, dict(vec![("NS.string", bundle)]))
        };
        let metadata = dict(vec![("title", title), ("bundleID", app), ("duration", Plist::Real(total)), ("timeOffset", Plist::Real(offset)), ("timestamp", Plist::Real(timestamp))]);
        root.push(("metadata", uid(&mut objects, metadata)));
    }
    root.extend(identifier.map(|i| ("identifier", uid(&mut objects, Plist::Str(i.into())))));
    if let Some(image) = image {
        let bytes = uid(&mut objects, Plist::Data(image.to_vec()));
        root.push(("imageData", uid(&mut objects, dict(vec![("NS.data", bytes)]))));
    } else {
        root.push(("imageData", Plist::Uid(0)));
    }
    objects[1] = dict(root);
    plist::encode(&dict(vec![("$version", Plist::Int(100_000)), ("$archiver", Plist::Str("NSKeyedArchiver".into())), ("$top", dict(vec![("root", Plist::Uid(1))])), ("$objects", Plist::Array(objects))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

    fn at(seconds_on: u64) -> (Instant, SystemTime) {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        (*START.get_or_init(Instant::now) + Duration::from_secs(seconds_on), UNIX_EPOCH + APPLE_EPOCH + Duration::from_secs(1_000 + seconds_on))
    }

    fn full(np: &mut NowPlaying, state: i64, offset: f64, sent_at: f64, image: Option<&[u8]>, when: (Instant, SystemTime)) {
        np.apply(&archive(Some(state), Some(1.0), Some(("Severance", "com.apple.TVWatchList", 3000.0, offset, sent_at)), None, image), when.0, when.1).unwrap();
    }

    #[test]
    fn a_picture_that_the_title_before_had_is_known_as_that() {
        let mut np = NowPlaying::default();
        let mut on = |title: Option<&str>, image: Option<&[u8]>| {
            let (when, wall) = at(0);
            np.apply(&archive(Some(1), Some(1.0), title.map(|t| (t, "com.spotify.client", 200.0, 0.0, 1_000.0)), None, image), when, wall).unwrap();
            let playing = np.playing().unwrap();
            (playing.artwork.as_deref().map(<[u8]>::to_vec), playing.is_former)
        };
        assert_eq!(on(Some("One"), Some(b"1")), (Some(b"1".to_vec()), false));
        assert_eq!(on(Some("One"), Some(b"1")), (Some(b"1".to_vec()), false), "told again");
        assert_eq!(on(Some("Two"), Some(b"1")), (Some(b"1".to_vec()), true), "the new title comes before its picture");
        assert_eq!(on(None, None), (Some(b"1".to_vec()), true));
        assert_eq!(on(None, Some(b"2")), (Some(b"2".to_vec()), false));
        assert_eq!((on(Some("Three"), None), on(Some("Three"), Some(b"2"))), ((None, false), (Some(b"2".to_vec()), true)));
    }

    #[test]
    fn a_full_event_gives_the_item_its_place_and_its_picture() {
        let mut np = NowPlaying::default();
        assert_eq!(np.playing(), None);
        let now = at(0);
        full(&mut np, STATE_PLAYING, 120.0, 1_000.0, Some(JPEG), now);
        let playing = np.playing().unwrap();
        assert_eq!((playing.title.as_str(), playing.app.as_deref(), playing.paused), ("Severance", Some("com.apple.TVWatchList"), false));
        assert_eq!((playing.position, playing.total, playing.measured_at), (Duration::from_secs(120), Duration::from_secs(3000), now.0));
        assert_eq!(playing.artwork.as_deref(), Some(JPEG));
    }

    #[test]
    fn a_playing_item_has_moved_on_since_the_tv_measured_it() {
        let mut np = NowPlaying::default();
        full(&mut np, STATE_PLAYING, 120.0, 990.0, None, at(0));
        assert_eq!(np.playing().unwrap().position, Duration::from_secs(130));
        let mut paused = NowPlaying::default();
        full(&mut paused, 2, 120.0, 990.0, None, at(0));
        assert_eq!(paused.playing().unwrap().position, Duration::from_secs(120));
    }

    #[test]
    fn a_change_of_state_alone_keeps_the_item_and_freezes_it_where_it_was() {
        let mut np = NowPlaying::default();
        full(&mut np, STATE_PLAYING, 120.0, 1_000.0, Some(JPEG), at(0));
        let later = at(30);
        np.apply(&archive(Some(2), Some(0.0), None, None, None), later.0, later.1).unwrap();
        let playing = np.playing().unwrap();
        assert_eq!((playing.paused, playing.position, playing.measured_at), (true, Duration::from_secs(150), later.0));
        assert_eq!(playing.artwork.as_deref(), Some(JPEG), "the picture stays until new metadata comes");
    }

    #[test]
    fn new_metadata_without_a_picture_drops_the_old_one_and_a_stop_ends_it() {
        let mut np = NowPlaying::default();
        full(&mut np, STATE_PLAYING, 0.0, 1_000.0, Some(JPEG), at(0));
        full(&mut np, STATE_PLAYING, 0.0, 1_000.0, None, at(0));
        assert_eq!(np.playing().unwrap().artwork, None);
        let now = at(1);
        np.apply(&archive(Some(STATE_STOPPED), None, None, None, None), now.0, now.1).unwrap();
        assert_eq!(np.playing(), None);
    }

    #[test]
    fn spotify_is_known_by_what_it_calls_a_song() {
        // As its app sent it in December 2026: without a word of which app it is.
        let mut np = NowPlaying::default();
        let mut on = |app: &str, identifier: Option<&str>| {
            let (when, wall) = at(0);
            np.apply(&archive(Some(1), Some(1.0), Some(("Oye Como Va", app, 219.5, 0.02, 1_000.0)), identifier, None), when, wall).unwrap();
            let playing = np.playing().unwrap();
            (playing.app.unwrap_or_default(), playing.identifier.unwrap_or_default())
        };
        let song = "spotify:track:0m2bl5wAuJ";
        assert_eq!(on("", Some(song)), (SPOTIFY.to_string(), song.to_string()));
        assert_eq!(on("", None), (String::new(), String::new()), "another, that says nothing");
        assert_eq!((on("com.example.films", Some("film-1")).0, on("", Some("film-1")).0), ("com.example.films".to_string(), String::new()));
    }

    #[test]
    fn all_that_was_said_can_be_looked_at() {
        let lines = told(&archive(Some(1), None, Some(("Up", "com.example.films", 6000.0, 1.0, 2.0)), None, Some(JPEG)));
        for line in ["info.playbackState = Int(1)", "info.metadata.title = \"Up\"", "info.metadata.bundleID = \"com.example.films\"", "info.metadata.duration = Real(6000.0)", "info.imageData = 7 bytes"] {
            assert!(lines.iter().any(|l| l == line), "{line} in {lines:?}");
        }
        assert!(told(b"not a plist").is_empty());
    }

    #[test]
    fn what_is_not_an_archive_changes_nothing() {
        let mut np = NowPlaying::default();
        full(&mut np, STATE_PLAYING, 5.0, 1_000.0, None, at(0));
        let before = np.playing();
        let now = at(1);
        assert!(np.apply(b"not a plist", now.0, now.1).is_err());
        assert!(np.apply(&plist::encode(&Plist::Dict(vec![])), now.0, now.1).is_err());
        assert_eq!(np.playing(), before);
    }
}
