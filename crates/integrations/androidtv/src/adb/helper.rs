//! What a box's media sessions say beyond the three lines `dumpsys` has of them: how long the title is, its picture, whose a
//! song is, and what Spotify calls it. No command of Android's tells that, so a small program of ours does: it reads the
//! sessions, prints them and ends (`helper/R3cuiSays.java`). It lies in the box's folder for such files, where scrcpy has its
//! own, and is run by the box's shell when something else plays. A box it does not work on, as before Android 10, is
//! followed without it.

use super::shell::is_package;
use base64::{engine::general_purpose::STANDARD, Engine};
use r3cui_sdk::api::Song;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use std::time::Duration;

/// That program, built for Android.
const PROGRAM: &[u8] = include_bytes!("../../helper/says.dex");
const FOLDER: &str = "/data/local/tmp";
const NAME: &str = "r3cui-says-";
/// So much of it goes into one line.
const PART: usize = 2400;
/// The box's answer when it does not have it.
const MISSING: &str = "r3cui-says: none";
/// What is longer has no end, as a live stream.
const LONGEST: Duration = Duration::from_secs(48 * 3600);

/// What the program's content adds up to.
fn sum() -> &'static str {
    static SUM: OnceLock<String> = OnceLock::new();
    SUM.get_or_init(|| Sha256::digest(PROGRAM).iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Where it lies. Another version has another name, so that an older one is not taken for it.
fn place() -> String {
    format!("{FOLDER}/{NAME}{}.dex", &sum()[..8])
}

/// The lines that put it on a box. It is there only once all of it has come, and an older one goes.
pub(crate) fn put() -> Vec<String> {
    let (at, sum) = (place(), sum());
    let coded = STANDARD.encode(PROGRAM);
    let parts = coded.as_bytes().chunks(PART).map(|part| String::from_utf8_lossy(part).into_owned()).enumerate();
    let mut lines: Vec<String> = parts.map(|(i, part)| format!("echo '{part}' {} {at}.txt", if i == 0 { ">" } else { ">>" })).collect();
    // Without a word from `sha256sum` it is taken as it is: that is no reason for a box to go without.
    lines.push(format!("base64 -d < {at}.txt > {at}.new; case \"$(sha256sum < {at}.new 2>/dev/null)\" in {sum}*|\"\") rm -f {FOLDER}/{NAME}*.dex; chmod 444 {at}.new; mv {at}.new {at};; esac; rm -f {at}.txt {at}.new"));
    lines
}

/// Asks it about an app's sessions; `None` for what is no package.
pub(crate) fn ask(package: &str) -> Option<String> {
    let at = place();
    is_package(package).then(|| format!("if [ -s {at} ]; then CLASSPATH={at} app_process /system/bin R3cuiSays {package}; else echo {MISSING}; fi"))
}

pub(crate) fn is_missing(answer: &str) -> bool {
    answer.contains(MISSING)
}

/// Whether it did what it is there for, though there may have been nothing to tell.
pub(crate) fn has_worked(answer: &str) -> bool {
    let said = |name: &str| answer.lines().any(|line| line.starts_with(name));
    said("sessions=") && !said("failed=")
}

/// Whether these letters are all of it.
#[cfg(feature = "testing")]
pub(crate) fn is_whole(coded: &str) -> bool {
    STANDARD.decode(coded).is_ok_and(|program| program == PROGRAM)
}

/// Takes all of ours off a box, and lists what is left.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn remove() -> String {
    format!("rm -f {FOLDER}/{NAME}*; ls {FOLDER} | grep {NAME}")
}

/// All that a session says of what it plays, as far as it is of use here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Details {
    /// The lines that are to be shown of it, the same that `dumpsys` has: the title, and two under it.
    pub(crate) lines: [String; 3],
    title: String,
    artist: String,
    album: String,
    /// Zero when it has no end, or the app does not say.
    pub(crate) length: Duration,
    /// Where its picture is, or the picture itself in a `data:` address. Empty when there is none.
    pub(crate) picture: String,
    /// The app names one that it does not have yet: YouTube is still fetching it for a second or two after the title is there.
    pub(crate) is_picture_to_come: bool,
    /// What Spotify calls the song and its artist, `spotify:track:...` and `spotify:artist:...`. Empty in other apps.
    pub(crate) track: String,
    pub(crate) by: String,
}

impl Details {
    /// Whose song it is. Nobody says so of one that is called by its title there too, as Spotify's videos on a Shield are in
    /// December 2026: then both are empty.
    pub(crate) fn song(&self) -> Song {
        let is_title = |name: &String| *name == self.lines[0] || *name == self.title;
        if is_title(&self.artist) && (self.album.is_empty() || is_title(&self.album)) {
            return Song::default();
        }
        Song { artist: self.artist.clone(), album: self.album.clone() }
    }

    /// Whether `dumpsys` has the same title, in what it says after `description=`. Something else may be on by now, or the app
    /// may have another session for that.
    fn is_of(&self, described: &str) -> bool {
        match self.lines[0].as_str() {
            "" => ["", "null"].contains(&described.split(", ").next().unwrap_or_default().trim()),
            title => described.trim_start().strip_prefix(title).is_some_and(|rest| rest.is_empty() || rest.trim_start().starts_with(',')),
        }
    }
}

/// What the helper's answer says of the session that `dumpsys` describes like this.
pub(crate) fn read(answer: &str, package: &str, described: &str) -> Option<Details> {
    let mut sessions: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in answer.lines() {
        // Each begins with its app. What comes before the first, as a warning of the box's own, is none.
        match (line.strip_prefix("package="), sessions.last_mut()) {
            (Some(of), _) => sessions.push((of.trim(), Vec::new())),
            (None, Some((_, said))) => said.push(line),
            (None, None) => {}
        }
    }
    let its = sessions.iter().filter(|(of, said)| *of == package && !said.is_empty()).map(|(_, said)| details(said)).filter(|d| d.is_of(described));
    its.max_by_key(|d| (!d.length.is_zero(), !d.picture.is_empty()))
}

fn details(said: &[&str]) -> Details {
    let all: Vec<(&str, &str)> = said.iter().filter_map(|line| line.split_once('=')).map(|(name, is)| (name.trim_start_matches("android.media.metadata."), is.trim())).collect();
    let of = |name: &str| all.iter().find(|(called, _)| *called == name).map(|(_, is)| *is).filter(|is| *is != "null").unwrap_or_default();
    let any = |names: &[&str]| names.iter().map(|name| of(name)).find(|is| !is.is_empty()).unwrap_or_default().to_string();
    // As `MediaMetadata.getDescription` picks them.
    let lines = match of("DISPLAY_TITLE") {
        "" => {
            let mut told = ["TITLE", "ARTIST", "ALBUM", "ALBUM_ARTIST", "WRITER", "AUTHOR", "COMPOSER"].into_iter().map(of).filter(|is| !is.is_empty());
            [(); 3].map(|()| told.next().unwrap_or_default().to_string())
        }
        title => [title, of("DISPLAY_SUBTITLE"), of("DISPLAY_DESCRIPTION")].map(str::to_string),
    };
    let length = of("DURATION").parse().map(Duration::from_millis).ok().filter(|length| *length <= LONGEST).unwrap_or_default();
    let address = ["ALBUM_ART_URI", "ART_URI", "DISPLAY_ICON_URI"].into_iter().map(of).find(|is| is.starts_with("https://"));
    let picture = address.map(str::to_string).or_else(|| Some(of("art")).filter(|art| !art.is_empty()).map(|art| format!("data:image/jpeg;base64,{art}")));
    let is_picture_to_come = picture.is_none() && all.iter().any(|(name, is)| ["ALBUM_ART", "ART", "DISPLAY_ICON"].contains(name) && *is == "null");
    let track = ["MEDIA_URI", "MEDIA_ID"].into_iter().map(of).find(|is| is.starts_with("spotify:track:"));
    Details {
        lines,
        title: any(&["TITLE"]),
        artist: any(&["ARTIST", "ALBUM_ARTIST"]),
        album: any(&["ALBUM"]),
        length,
        picture: picture.unwrap_or_default(),
        is_picture_to_come,
        track: track.unwrap_or_default().into(),
        by: any(&["com.spotify.music.extra.ARTIST_URI"]),
    }
}

/// What it says of a song's video in Spotify, as it did on a Shield in December 2026.
#[cfg(test)]
pub(crate) const VIDEO: &str = "sessions=2
package=com.spotify.tv.android
androidx.media3.session.EXTRAS_KEY_MEDIA_TYPE_COMPAT=0
android.media.metadata.ARTIST=Oye Como Va
android.media.metadata.ART_URI=https://image-cdn.spotifycdn.com/image/ab6742d3000053b7b8ab0f1d
com.spotify.music.extra.CONTEXT_URI=spotify:playlist:1
android.media.metadata.MEDIA_URI=spotify:track:0m2bl5wAuJ
com.spotify.music.extra.ALBUM_URI=spotify:album:7lVooyhO67
android.media.metadata.DISPLAY_SUBTITLE=Oye Como Va
android.media.metadata.DURATION=219701
com.spotify.music.extra.ARTIST_URI=spotify:artist:4ghjRm4M2v
android.media.metadata.ALBUM_ART_URI=https://image-cdn.spotifycdn.com/image/ab6742d3000053b7b8ab0f1d
android.media.metadata.DISPLAY_TITLE=Oye Como Va
android.media.metadata.MEDIA_ID=spotify:track:0m2bl5wAuJ
android.media.metadata.DISPLAY_ICON_URI=https://image-cdn.spotifycdn.com/image/ab6742d3000053b7b8ab0f1d
android.media.metadata.ALBUM=Oye Como Va
android.media.metadata.TITLE=Oye Como Va
android.media.metadata.ALBUM_ARTIST=Oye Como Va
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_gets_to_the_box_whole_and_only_for_a_package() {
        let dir = std::env::temp_dir().join(format!("r3cui-helper-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let here = |line: &str| line.replace(FOLDER, dir.to_str().unwrap());
        let run = |line: &str| String::from_utf8(std::process::Command::new("sh").arg("-c").arg(here(line)).output().unwrap().stdout).unwrap();
        let without = |tool: &str, line: &str| run(&line.replace(tool, "no-such-tool"));
        let there = || std::fs::read_dir(&dir).unwrap().flatten().map(|file| file.path()).collect::<Vec<_>>();
        std::fs::write(dir.join(format!("{NAME}older.dex")), "an older one").unwrap();
        assert!(is_missing(&run(&ask("com.spotify.tv.android").unwrap())));
        // One part of it is lost on the way: then it is not there at all.
        let lines = put();
        lines.iter().enumerate().filter(|(i, _)| *i != 1).for_each(|(_, line)| drop(run(line)));
        assert!(!there().contains(&here(&place()).into()) && there().len() == 1, "{:?}", there());
        lines.iter().for_each(|line| assert!(line.len() < 4000 && run(line).is_empty()));
        assert_eq!((there(), std::fs::read(here(&place())).unwrap()), (vec![here(&place()).into()], PROGRAM.to_vec()), "and nothing else is left");
        run(&remove());
        lines.iter().for_each(|line| drop(without("sha256sum", line)));
        assert_eq!(std::fs::read(here(&place())).unwrap(), PROGRAM);
        assert!(!is_missing(&run(&ask("com.spotify.tv.android").unwrap())), "it is run, or tried to be");
        assert_eq!((run(&remove()).as_str(), there().len()), ("", 0));
        std::fs::remove_dir_all(dir).unwrap();
        assert!(PROGRAM.starts_with(b"dex\n") && ask("a.b; reboot").is_none());
    }

    #[test]
    fn a_video_in_spotify_says_what_it_is_there_and_not_whose() {
        let video = read(VIDEO, "com.spotify.tv.android", "Oye Como Va, Oye Como Va, null").unwrap();
        assert_eq!((video.song(), video.length), (Song::default(), Duration::from_millis(219_701)));
        assert_eq!((video.track.as_str(), video.by.as_str()), ("spotify:track:0m2bl5wAuJ", "spotify:artist:4ghjRm4M2v"));
        assert_eq!(video.picture, "https://image-cdn.spotifycdn.com/image/ab6742d3000053b7b8ab0f1d");
        assert_eq!(read(VIDEO, "com.spotify.tv.android", "Samba Pa Ti, Samba Pa Ti, null"), None, "another is on by now");
        assert_eq!((read(VIDEO, "com.aspiro.tidal", "Oye Como Va, Oye Como Va, null"), read("", "a.b", "")), (None, None));
    }

    fn of(more: &str, described: &str) -> Option<Details> {
        let more = more.lines().map(|line| format!("android.media.metadata.{line}\n")).collect::<String>();
        read(&format!("WARNING: linker: unused DT entry\nsessions=3\npackage=com.android.bluetooth\npackage=a.b\npackage=a.b\n{more}"), "a.b", described)
    }

    #[test]
    fn a_song_has_the_whole_of_its_names_whatever_commas_they_have() {
        let song = of("TITLE=Hello, Goodbye\nARTIST=Tyler, The Creator\nALBUM=IGOR, Too", "Hello, Goodbye, Tyler, The Creator, IGOR, Too").unwrap();
        assert_eq!((song.lines[0].as_str(), song.song()), ("Hello, Goodbye", Song { artist: "Tyler, The Creator".into(), album: "IGOR, Too".into() }));
        let own = of("TITLE=Talk Talk\nALBUM_ARTIST=Talk Talk\nALBUM=The Party's Over", "Talk Talk, The Party's Over, Talk Talk").unwrap();
        assert_eq!(own.song().artist, "Talk Talk", "a song by those it is called after");
        assert_eq!(of("TITLE=Oye Como Va\nARTIST=Oye Como Va", "Oye Como Va, Oye Como Va, null").unwrap().song(), Song::default());
        assert_eq!(of("TITLE=package=a.b\nARTIST=Somebody", "package=a.b, Somebody, null").unwrap().song().artist, "Somebody");
    }

    #[test]
    fn a_length_and_a_picture_are_what_can_be_used() {
        let length = |millis: &str| of(&format!("TITLE=Up\nDURATION={millis}"), "Up, null, null").unwrap().length;
        assert_eq!(length("6060000"), Duration::from_secs(6060));
        for none in ["-1", "0", "-9223372036854775807", "9223372036854775807", "null", ""] {
            assert_eq!(length(none), Duration::ZERO, "{none}");
        }
        let picture = |more: &str| of(&format!("TITLE=Up\n{more}"), "Up, null, null").unwrap().picture;
        assert_eq!(picture("ART_URI=https://a.example/1\nALBUM_ART_URI=content://a.b/1\nDISPLAY_ICON_URI=https://a.example/2"), "https://a.example/1");
        assert_eq!(picture("ART_URI=http://127.0.0.1:8080/1\nart=AAAA"), "data:image/jpeg;base64,AAAA");
        assert_eq!((picture("ART_URI=null"), picture("ART_URI=file:///x")), (String::new(), String::new()));
    }

    #[test]
    fn the_title_tells_which_session_it_is() {
        let untitled = of("DURATION=6000000", "null, null, null").unwrap();
        assert_eq!((untitled.lines[0].as_str(), untitled.length), ("", Duration::from_secs(6000)));
        assert!(of("DURATION=1", "").is_some() && of("DURATION=1", "Up, null, null").is_none() && of("TITLE=Up", "null, null, null").is_none());
        assert!(of("TITLE=Up", "Upstairs, null, null").is_none() && of("TITLE=Up", "Up").is_some());
        assert_eq!(of("TITLE=Up\npackage=a.b\nandroid.media.metadata.TITLE=Up\nandroid.media.metadata.DURATION=6000", "Up, null, null").unwrap().length.as_secs(), 6, "the one that says more");
        let shown = of("TITLE=S01E02\nDISPLAY_TITLE=Pilot\nDISPLAY_SUBTITLE=A series\nARTIST=x", "Pilot, A series, null").unwrap();
        assert_eq!(shown.lines, ["Pilot", "A series", ""]);
    }

    #[test]
    fn that_it_does_not_work_is_told_from_that_there_is_nothing_to_tell() {
        assert!(has_worked(VIDEO) && has_worked("WARNING: linker\r\nsessions=0\r\n"));
        for not in ["", "failed=java.lang.SecurityException: Missing permission to control media.\n", "sessions=1\npackage=a.b\nfailed=java.lang.NoSuchFieldException: mBundle\n", "/system/bin/sh: app_process: not found\n", "Aborted\n"] {
            assert!(!has_worked(not), "{not:?}");
        }
    }
}
