//! What is asked of a box's shell, and what its answers mean. The formats are AOSP's: `PackageManagerShellCommand` for
//! the apps, `MediaSessionRecord`, `PlaybackState` and `MediaDescription` for what plays.

use crate::apps;
use r3cui_sdk::api::Song;
use std::time::Duration;

/// The apps a TV's home screen lists.
pub(crate) const APPS: &str = "cmd package query-activities --brief -a android.intent.action.MAIN -c android.intent.category.LEANBACK_LAUNCHER";

/// What plays, after how long the box has been up: a session says when its position was true on that clock.
pub(crate) const PLAYING: &str = "cat /proc/uptime; dumpsys media_session";

/// A package's name, and nothing a shell could read as more.
pub(crate) fn is_package(name: &str) -> bool {
    name.contains('.') && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
}

/// Wakes a box that sleeps or shows its screensaver, and gives its screen the moment that takes before it opens an app.
/// The key does nothing to one that is awake, but takes a while.
pub(crate) const WAKE: &str = "dumpsys power | grep -q mWakefulness=Awake || { input keyevent KEYCODE_WAKEUP; echo woken; sleep 1; }";

/// Opens an app as the home screen does; `None` for what is no package.
pub(crate) fn open(package: &str) -> Option<String> {
    is_package(package).then(|| format!("{WAKE}; monkey --pct-syskeys 0 -p {package} -c android.intent.category.LEANBACK_LAUNCHER 1"))
}

/// Whether the answer to `open` says that it did.
pub(crate) fn opened(answer: &str) -> bool {
    answer.lines().any(|line| line.starts_with("Events injected: 1"))
}

/// The packages in an answer to `APPS`, which has a line `package/activity` for each.
pub(crate) fn apps(answer: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for line in answer.lines().map(str::trim).filter(|line| !line.contains([' ', '='])) {
        let package = line.split_once('/').map(|(package, _)| package).filter(|p| is_package(p));
        if let Some(package) = package.filter(|p| !all.iter().any(|known| known == p)) {
            all.push(package.to_string());
        }
    }
    all
}

/// An app's media session, as far as a box tells of it: not how long the title is, and no picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Session {
    pub(crate) package: String,
    /// Empty when the app does not say, as some streaming services do not.
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) paused: bool,
    pub(crate) position: Duration,
    /// Whose music it is, when the app plays some.
    pub(crate) song: Option<Song>,
}

/// `PlaybackState`'s numbers for what can be shown as playing: also winding, buffering and skipping.
const PAUSED: u32 = 2;
const PLAYS: [u32; 7] = [3, 4, 5, 6, 9, 10, 11];
const PLAIN_PLAYING: u32 = 3;

/// What an answer to `PLAYING` says is on: a title that plays, or else what the app `front` plays or has paused, whether or
/// not it says what that is. The box lists its sessions the most important first.
pub(crate) fn playing(answer: &str, front: Option<&str>) -> Option<Session> {
    let up = answer.lines().next().and_then(|line| line.split(' ').next()?.parse::<f64>().ok()).map(|seconds| (seconds * 1000.0) as i64);
    let (mut package, mut state, mut sessions) = ("", None, Vec::new());
    for line in answer.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("package=") {
            (package, state) = (name, None);
        } else if let Some(text) = line.strip_prefix("state=PlaybackState {") {
            state = State::parse(text);
        } else if let Some(text) = line.strip_prefix("metadata:") {
            sessions.extend(state.take().and_then(|state| session(package, &state, text, up)));
        }
    }
    let in_front = |s: &Session| Some(s.package.as_str()) == front;
    let titled = sessions.iter().position(|s| !s.paused && !s.title.is_empty());
    let at = titled.or_else(|| sessions.iter().position(|s| !s.paused && in_front(s))).or_else(|| sessions.iter().position(in_front))?;
    Some(sessions.swap_remove(at))
}

struct State {
    number: u32,
    position: i64,
    speed: f64,
    updated: i64,
}

impl State {
    /// `state=3, position=…`, or since Android 13 `state=PLAYING(3), position=…`, with the opening brace gone.
    fn parse(text: &str) -> Option<Self> {
        let field = |name: &str| text.split(", ").find_map(|part| part.strip_prefix(name)?.strip_prefix('='));
        let state = field("state")?;
        let number = state.split_once('(').map_or(state, |(_, number)| number.trim_end_matches(')'));
        Some(Self {
            number: number.parse().ok()?,
            position: field("position")?.parse().ok()?,
            speed: field("speed").and_then(|s| s.parse().ok()).unwrap_or(1.0),
            updated: field("updated").and_then(|s| s.parse().ok()).unwrap_or_default(),
        })
    }

    /// Where it is now: a session says where it was, and when.
    fn position(&self, up: Option<i64>) -> Duration {
        let since = up.filter(|_| self.number == PLAIN_PLAYING && self.updated > 0).map_or(0, |up| (up - self.updated).max(0));
        Duration::from_millis((self.position + (since as f64 * self.speed) as i64).max(0) as u64)
    }
}

/// `text` is `size=7, description=<title>, <subtitle>, <description>`, each `null` when it is not known, or `null` itself.
fn session(package: &str, state: &State, text: &str, up: Option<i64>) -> Option<Session> {
    let paused = state.number == PAUSED;
    if !paused && !PLAYS.contains(&state.number) {
        return None;
    }
    let description = text.split_once("description=").map_or("", |(_, description)| description);
    let (title, subtitle, song) = if apps::is_music(package) { of_music(description) } else { of_anything(description) };
    Some(Session { package: package.into(), title, subtitle, paused, position: state.position(up), song })
}

fn said(part: &str) -> &str {
    if part == "null" { "" } else { part.trim() }
}

fn of_anything(description: &str) -> (String, String, Option<Song>) {
    // From the right: a comma is likelier in a title than in what follows it.
    let mut parts = description.rsplitn(3, ", ").skip(1).map(said);
    let (subtitle, title) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    (title.into(), subtitle.into(), None)
}

/// Music comes as its title, its artists and its album.
fn of_music(description: &str) -> (String, String, Option<Song>) {
    // From both ends: a comma is likelier between the artists than in anything else.
    let (title, rest) = description.split_once(", ").unwrap_or((description, ""));
    let (artist, album) = rest.rsplit_once(", ").unwrap_or((rest, ""));
    let song = Song { artist: said(artist).into(), album: said(album).into() };
    let under = [song.artist.as_str(), song.album.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
    (said(title).into(), under, Some(song).filter(|song| !song.artist.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_packages_name_reaches_the_shell() {
        let line = open("com.netflix.ninja").unwrap();
        assert_eq!(line.strip_prefix(WAKE), Some("; monkey --pct-syskeys 0 -p com.netflix.ninja -c android.intent.category.LEANBACK_LAUNCHER 1"));
        for bad in ["", "netflix", "a.b; reboot", "a.b\nreboot", "a.$(reboot)", "a.b/.C", "-p.x", ".a.b", "a.b c", "a.ü"] {
            assert_eq!(open(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn an_app_that_is_not_there_was_not_opened() {
        assert!(opened("  bash arg: -p\nEvents injected: 1\n## Network stats: elapsed time=12ms\n") && opened("woken\r\nEvents injected: 1\r\n"));
        assert!(!opened("** No activities found to run, monkey aborted.\n"));
        assert!(!opened("/system/bin/sh: monkey: not found\n"));
    }

    #[test]
    fn the_apps_are_read_from_either_form_of_the_answer() {
        let brief = "3 activities found:\n  Activity #0:\n    priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=false\n    com.netflix.ninja/.MainActivity\n  Activity #1:\n    priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=false\n    org.siloserver.silo/.tv.MainTvActivity\n  Activity #2:\n    priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=false\n    com.netflix.ninja/.Other$Inner\n";
        assert_eq!(apps(brief), ["com.netflix.ninja", "org.siloserver.silo"]);
        assert_eq!(apps("com.plexapp.android/com.plexapp.plex.activities.SplashActivity\r\n"), ["com.plexapp.android"]);
        assert_eq!(apps("No activities found\n"), Vec::<String>::new());
        assert_eq!(apps("/system/bin/sh: cmd: not found\n"), Vec::<String>::new());
    }

    fn record(package: &str, state: &str, metadata: &str) -> String {
        format!("    {package} {package}/media (userId=0)\n      ownerPid=2817, ownerUid=10088, userId=0\n      package={package}\n      launchIntent=null\n      mediaButtonReceiver=null\n      active=true\n      flags=3\n      rating type=0\n      controllers: 4\n      state={state}\n      audioAttrs=AudioAttributes: usage=USAGE_MEDIA content=CONTENT_TYPE_MOVIE flags=0x0 tags= bundle=null\n      volumeType=1, controlType=2, max=0, current=0\n      metadata: {metadata}\n      queueTitle=null, size=0\n")
    }

    fn state(number: &str, position: i64, speed: f64, updated: i64) -> String {
        format!("PlaybackState {{state={number}, position={position}, buffered position=0, speed={speed:?}, updated={updated}, actions=1078, custom actions=[], active item id=-1, error=null}}")
    }

    fn answer(records: &[String]) -> String {
        format!("5000.25 9000.50\nMEDIA SESSION SERVICE (dumpsys media_session)\n\n2 sessions listeners.\nUser Records:\nRecord for full_user=0\n  Sessions Stack - have {} sessions:\n{}\nAudio playback (lastly played comes first)\n", records.len(), records.concat())
    }

    #[test]
    fn what_plays_is_told_with_where_it_is_by_now() {
        let film = record("org.siloserver.silo", &state("3", 60_000, 1.0, 4_990_250), "size=6, description=Hello, Dolly!, Gene Kelly, null");
        let film = playing(&answer(&[film]), None).unwrap();
        assert_eq!((film.package.as_str(), film.title.as_str(), film.subtitle.as_str(), film.paused), ("org.siloserver.silo", "Hello, Dolly!", "Gene Kelly", false));
        assert_eq!(film.position, Duration::from_secs(70), "ten seconds have passed since it said so");
        let newer = record("a.b", &state("PLAYING(3)", 60_000, 2.0, 4_990_250), "size=1, description=Film, null, null");
        assert_eq!(playing(&answer(&[newer]), None).map(|s| (s.subtitle, s.position)), Some((String::new(), Duration::from_secs(80))));
    }

    #[test]
    fn a_paused_session_counts_only_for_the_app_in_front() {
        let paused = record("com.spotify.tv.android", &state("PAUSED(2)", 30_000, 0.0, 1), "size=3, description=Song, Band, Album");
        let quiet = record("com.android.bluetooth", "null", "null");
        let all = answer(&[quiet, paused.clone()]);
        assert_eq!(playing(&all, Some("com.google.android.tvlauncher")), None);
        let shown = playing(&all, Some("com.spotify.tv.android")).unwrap();
        assert_eq!((shown.title.as_str(), shown.subtitle.as_str(), shown.paused, shown.position), ("Song", "Band · Album", true, Duration::from_secs(30)));
        let plays = record("a.b", &state("3", -1, 1.0, 0), "size=1, description=Radio, null, null");
        let both = playing(&answer(&[paused, plays]), Some("com.spotify.tv.android")).unwrap();
        assert_eq!((both.title.as_str(), both.position), ("Radio", Duration::ZERO), "what plays goes before what is paused");
    }

    #[test]
    fn music_is_told_with_its_artists_and_its_album() {
        let on = |package: &str, description: &str| {
            let session = playing(&answer(&[record(package, &state("3", 0, 1.0, 0), &format!("size=5, description={description}"))]), None).unwrap();
            (session.title, session.subtitle, session.song.map(|s| (s.artist, s.album)))
        };
        let song = |artist: &str, album: &str| Some((artist.to_string(), album.to_string()));
        assert_eq!(on("com.spotify.tv.android", "Save Your Tears, The Weeknd, Ariana Grande, After Hours (Deluxe)"), ("Save Your Tears".into(), "The Weeknd, Ariana Grande · After Hours (Deluxe)".into(), song("The Weeknd, Ariana Grande", "After Hours (Deluxe)")));
        assert_eq!(on("com.aspiro.tidal", "Oye Como Va, Santana, null"), ("Oye Como Va".into(), "Santana".into(), song("Santana", "")));
        assert_eq!(on("com.spotify.tv.android", "A podcast, null, null"), ("A podcast".into(), String::new(), None));
        assert_eq!(on("com.example.films", "Hello, Dolly!, Gene Kelly, null"), ("Hello, Dolly!".into(), "Gene Kelly".into(), None), "a film is none");
    }

    #[test]
    fn nothing_plays_without_a_state() {
        for state in ["null".to_string(), state("1", 0, 0.0, 0)] {
            assert_eq!(playing(&answer(&[record("a.b", &state, "size=1, description=A, null, null")]), Some("a.b")), None, "{state}");
        }
        assert_eq!(playing("", None), None);
    }

    #[test]
    fn an_app_that_does_not_say_what_it_plays_is_still_heard_while_it_is_in_front() {
        for metadata in ["null", "size=0, description=null, null, null"] {
            let netflix = record("com.netflix.ninja", &state("3", 600_000, 1.0, 4_990_250), metadata);
            let all = answer(&[record("com.android.bluetooth", &state("3", 0, 1.0, 0), "null"), netflix]);
            let on = playing(&all, Some("com.netflix.ninja")).unwrap();
            assert_eq!((on.package.as_str(), on.title.as_str(), on.paused, on.position), ("com.netflix.ninja", "", false, Duration::from_secs(610)));
            assert_eq!(playing(&all, Some("com.google.android.tvlauncher")), None, "whatever it is that plays elsewhere");
        }
        let song = record("com.spotify.tv.android", &state("3", 0, 1.0, 0), "size=3, description=Song, Band, Album");
        let quiet = record("a.b", &state("2", 0, 1.0, 0), "null");
        assert_eq!(playing(&answer(&[quiet, song]), Some("a.b")).unwrap().title, "Song", "a title that plays goes first");
    }
}
