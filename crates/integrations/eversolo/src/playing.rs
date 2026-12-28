//! What plays, from the streamer's state. A track of its own player is in `playingMusic`. That of anything else (a phone
//! over AirPlay, Spotify Connect, a DLNA server, an app on it) is in `everSoloPlayAudioInfo`, while `playingMusic` still
//! holds the last one of its own. An input such as the optical one says it plays, and not what.

use crate::http::Player;
use crate::wire::{number, text};
use r3cui_sdk::api::{App, Media, Song, Stage};
use serde_json::Value;
use std::time::{Duration, Instant};

/// `state`: there is nothing on.
const IDLE: f64 = 0.0;
const PLAYING: f64 = 3.0;

/// `playType`, of those that need telling apart.
const OWN_PLAYER: f64 = 5.0;
const APP: f64 = 8.0;

/// `playingMusic.type` of a track from the net, for which the streamer itself holds no cover.
const STREAM: f64 = 3.0;

/// What its own player calls itself, which says nothing to anybody.
const LOCAL: &str = "LOCAL";

/// A reading this close to where the track should be by now is no jump: it is asked once a second, over a network.
const DRIFT: Duration = Duration::from_millis(1500);

/// What goes on the stage: nothing while it is idle.
pub fn stage(state: &Value, player: &Player, at: Instant) -> Stage {
    let Some(now) = number(&state["state"]).filter(|s| *s > IDLE) else { return Stage::default() };
    let info = &state["everSoloPlayInfo"];
    let kind = number(&state["playType"]);
    let own = kind == Some(OWN_PLAYER) || !info.is_object();
    let track = if own { own_track(state, player) } else { others_track(state, kind, player) };
    let millis = |v: &Value| Duration::from_millis(number(v).unwrap_or(0.0).max(0.0) as u64);
    let media = track.map(|t| Media {
        song: t.artist.clone().map(|artist| Song { artist, album: t.album.clone().unwrap_or_default() }),
        subtitle: [t.artist, t.album].into_iter().flatten().collect::<Vec<_>>().join(" · "),
        paused: now != PLAYING,
        position: millis(&state["position"]),
        measured_at: at,
        total: millis(&state["duration"]),
        seekable: true,
        format: t.format,
        poster: t.cover.unwrap_or_default(),
        ..Media::titled(t.title)
    });
    let by = text(&info["playTypeSubtitle"]).filter(|name| !own && !name.eq_ignore_ascii_case(LOCAL));
    Stage { media, app: by.map(|name| App { name: service(name).to_string(), ..App::default() }), ..Stage::default() }
}

/// "Spotify connect" is Spotify.
fn service(name: &str) -> &str {
    let (plain, last) = name.rsplit_once(' ').unwrap_or((name, ""));
    if last.eq_ignore_ascii_case("connect") { plain } else { name }
}

struct Track {
    title: String,
    artist: Option<String>,
    album: Option<String>,
    cover: Option<String>,
    format: String,
}

fn owned(v: &Value) -> Option<String> {
    text(v).map(str::to_string)
}

fn own_track(state: &Value, player: &Player) -> Option<Track> {
    let t = &state["playingMusic"];
    // Its own files have no address for the cover: that is asked for by the track's number.
    let kept = || {
        let id = number(&t["id"]).filter(|_| number(&t["type"]) != Some(STREAM))?;
        Some(player.url(&format!("/ZidooMusicControl/v2/getImage?id={id}&musicType=0&type=0&target=16")))
    };
    Some(Track {
        title: owned(&t["title"])?,
        artist: owned(&t["artist"]),
        album: owned(&t["album"]),
        cover: ["albumArtBig", "albumArt"].iter().find_map(|k| picture(&t[*k], player)).or_else(kept),
        format: match text(&t["codec"]) {
            // "DSD 64" says it all: its bits are always one, and its rate is in its name.
            Some(codec) if codec.to_ascii_uppercase().starts_with("DSD") => codec.to_string(),
            codec => format(codec.or_else(|| text(&t["extension"])), rate(&t["sampleRateNumber"]).or_else(|| rate(&t["sampleRate"])), &t["bits"]),
        },
    })
}

fn others_track(state: &Value, kind: Option<f64>, player: &Player) -> Option<Track> {
    let info = &state["everSoloPlayInfo"];
    let t = &info["everSoloPlayAudioInfo"];
    // What `playingMusic` says of the same track. Its cover is the better one with Lyrion Music Server over DLNA, whose
    // own address for a streamed track leads nowhere.
    let same = &state["playingMusic"];
    let is_same = text(&t["songName"]) == text(&same["title"]) && text(&t["artistName"]) == text(&same["artist"]);
    let web = |v: &Value| text(v).filter(|a| is_web(a)).map(str::to_string);
    let cover = || {
        let known = ["albumUrl", "albumArt", "artwork", "coverArt", "image", "thumb"].iter().find_map(|k| picture(&t[*k], player));
        known.or_else(|| ["onlineIcon", "icon"].iter().find_map(|k| picture(&info[*k], player)))
    };
    Some(Track {
        title: owned(&t["songName"])?,
        artist: owned(&t["artistName"]),
        album: owned(&t["albumName"]),
        cover: ["albumArt", "albumArtBig"].iter().find_map(|k| web(&same[*k]).filter(|_| is_same)).or_else(cover),
        // An app hands over sound it has unpacked and converted: what comes in says nothing of the track.
        format: if kind == Some(APP) { String::new() } else { format(text(&t["audioDecodec"]), rate(&t["audioSampleRate"]), &t["audioBitsPerSample"]) },
    })
}

fn is_web(address: &str) -> bool {
    address.starts_with("http://") || address.starts_with("https://")
}

/// A picture's whole address. The streamer gives some as a path on itself; others as a file in its own storage, which
/// nobody else can read, or as the sign of the app that plays, which is no cover.
fn picture(v: &Value, player: &Player) -> Option<String> {
    let address = text(v)?;
    if is_web(address) {
        return Some(address.to_string());
    }
    let on_itself = address.starts_with('/') && !address.starts_with("//") && !address.starts_with("/storage/") && !address.contains("getAppIcon");
    on_itself.then(|| player.url(address))
}

/// "96 kHz" from hertz, or from what it says itself.
fn rate(v: &Value) -> Option<String> {
    let Some(hertz) = number(v) else {
        return text(v).filter(|t| t.starts_with(|c: char| ('1'..='9').contains(&c))).map(str::to_string);
    };
    let trimmed = |n: f64, places: usize| format!("{n:.places$}").trim_end_matches('0').trim_end_matches('.').to_string();
    match hertz {
        h if h >= 1e6 => Some(format!("{} MHz", trimmed(h / 1e6, 2))),
        h if h >= 1.0 => Some(format!("{} kHz", trimmed(h / 1e3, 1))),
        _ => None,
    }
}

/// "FLAC 96 kHz / 24 bit", as far as it is known.
fn format(codec: Option<&str>, rate: Option<String>, bits: &Value) -> String {
    let bits = number(bits).filter(|b| *b > 1.0).map(|b| format!("{b} bit"));
    let detail = [rate, bits].into_iter().flatten().collect::<Vec<_>>().join(" / ");
    [codec.map(str::to_uppercase).unwrap_or_default(), detail].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
}

/// `new` as the stage goes on to show it: with the old clock while the track simply runs on, so that it does not jump
/// about by the time an answer takes.
pub fn settled(old: &Stage, mut new: Stage) -> Stage {
    if let (Some(o), Some(n)) = (&old.media, &mut new.media) {
        let same = (&o.title, &o.subtitle, o.paused, o.total) == (&n.title, &n.subtitle, n.paused, n.total);
        if same && o.position_at(n.measured_at).abs_diff(n.position) < DRIFT {
            (n.position, n.measured_at) = (o.position, o.measured_at);
        }
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shown(state: Value) -> Stage {
        stage(&state, &Player::new("192.168.1.50", crate::http::PORT), Instant::now())
    }

    /// The last track of its own player, as it stays in the state whatever plays.
    fn earlier() -> Value {
        json!({ "id": 5307, "type": 1, "title": "Earlier", "artist": "Somebody", "album": "Before", "extension": "flac", "sampleRate": "44.1 kHz", "sampleRateNumber": "44100", "bits": "16" })
    }

    /// Something else plays: `kind` and what it calls itself, its track and its pictures.
    fn other(kind: i64, name: &str, track: Value, icon: Value, online: Value) -> Value {
        json!({ "state": 3, "playType": kind, "position": 7123, "duration": 258871, "playingMusic": earlier(),
            "everSoloPlayInfo": { "playTypeSubtitle": name, "everSoloPlayAudioInfo": track, "icon": icon, "onlineIcon": online } })
    }

    #[test]
    fn its_own_player_shows_the_track_with_the_cover_it_keeps() {
        let s = shown(json!({ "state": 4, "playType": 5, "position": 43029, "duration": 293738, "everSoloPlayInfo": { "playTypeSubtitle": "LOCAL", "everSoloPlayAudioInfo": { "audioSampleRate": 0 } },
            "playingMusic": { "id": 29571, "type": 2, "title": "Why", "artist": "Annie Lennox", "album": "Diva", "extension": "flac", "sampleRate": "96 kHz", "sampleRateNumber": "96000", "bits": "24" } }));
        let m = s.media.unwrap();
        assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.paused, m.format.as_str()), ("Why", "Annie Lennox · Diva", true, "FLAC 96 kHz / 24 bit"));
        assert_eq!((m.position, m.total), (Duration::from_millis(43029), Duration::from_millis(293738)));
        assert_eq!(m.poster, "http://192.168.1.50:9529/ZidooMusicControl/v2/getImage?id=29571&musicType=0&type=0&target=16");
        assert_eq!((s.app, m.song), (None, Some(Song { artist: "Annie Lennox".into(), album: "Diva".into() })), "\"LOCAL\" says nothing");
    }

    #[test]
    fn a_stream_in_its_own_player_brings_its_cover() {
        let mut state = json!({ "state": 3, "playType": 5, "playingMusic": { "id": -595586427, "type": 3, "title": "Inspiration", "albumArt": "https://pictures.test/1280.jpg", "extension": "FLAC", "sampleRateNumber": "192000", "bits": "24" } });
        assert_eq!(shown(state.clone()).media.unwrap().poster, "https://pictures.test/1280.jpg");
        state["playingMusic"]["albumArt"] = json!("");
        assert_eq!(shown(state).media.unwrap().poster, "", "the streamer holds none for a stream");
    }

    #[test]
    fn a_phone_or_an_app_shows_its_own_track_and_never_the_earlier_one() {
        let track = json!({ "songName": "Murders In the Rue Morgue", "artistName": "Iron Maiden", "albumName": "Killers", "albumUrl": "/storage/emulated/0/cache/538f.png", "audioDecodec": "AAC", "audioSampleRate": 44100, "audioBitsPerSample": 16 });
        let s = shown(other(6, "AirPlay", track.clone(), json!("/SystemSettings/getItemSettingIcon?iconName=538f.png&type=1"), Value::Null));
        let m = s.media.unwrap();
        assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.format.as_str()), ("Murders In the Rue Morgue", "Iron Maiden · Killers", "AAC 44.1 kHz / 16 bit"));
        assert_eq!(m.poster, "http://192.168.1.50:9529/SystemSettings/getItemSettingIcon?iconName=538f.png&type=1", "its storage cannot be read from here");
        assert_eq!(s.app, Some(App { name: "AirPlay".into(), ..App::default() }));

        let app = other(8, "Apple Music", track, json!("/ZidooControlCenter/Apps/getAppIcon?packageName=com.apple.android.music"), json!("/SystemSettings/getItemSettingIcon?iconName=1440845421&type=1"));
        let m = shown(app.clone()).media.unwrap();
        assert_eq!((m.poster.as_str(), m.format.as_str()), ("http://192.168.1.50:9529/SystemSettings/getItemSettingIcon?iconName=1440845421&type=1", ""));
        let mut coverless = app;
        coverless["everSoloPlayInfo"]["onlineIcon"] = Value::Null;
        assert_eq!(shown(coverless).media.unwrap().poster, "", "the app's own sign is no cover");
    }

    #[test]
    fn spotify_and_tidal_told_to_play_here_bring_their_covers() {
        for (name, service, cover) in [("Spotify connect", "Spotify", "https://i.scdn.test/image/ab67"), ("Tidal connect", "Tidal", "https://resources.tidal.test/images/9c/1280x1280.jpg")] {
            let track = json!({ "songName": "Bloody Well Right", "artistName": "Supertramp", "albumName": "Crime Of The Century", "albumUrl": cover, "audioDecodec": "PCM", "audioSampleRate": 44100, "audioBitsPerSample": 16 });
            let s = shown(other(6, name, track, json!(cover), Value::Null));
            let m = s.media.unwrap();
            assert_eq!((m.poster.as_str(), m.subtitle.as_str(), s.app.unwrap().name.as_str()), (cover, "Supertramp · Crime Of The Century", service));
        }
        // From some senders none comes: then it is found by these.
        let bare = shown(other(6, "AirPlay", json!({ "songName": "Ashokan Farewell", "artistName": "Jay Ungar" }), Value::Null, Value::Null)).media.unwrap();
        assert_eq!((bare.poster.as_str(), bare.song), ("", Some(Song { artist: "Jay Ungar".into(), album: String::new() })));
    }

    #[test]
    fn a_server_over_dlna_takes_the_cover_of_the_same_track_only() {
        let track = json!({ "songName": "Earlier", "artistName": "Somebody", "albumUrl": "http://lms.test/music/7/cover.jpg" });
        let mut state = other(7, "DLNA", track, Value::Null, Value::Null);
        state["playingMusic"]["albumArt"] = json!("http://lms.test/music/a1b2/cover.jpg");
        assert_eq!(shown(state.clone()).media.unwrap().poster, "http://lms.test/music/a1b2/cover.jpg");
        state["playingMusic"]["artist"] = json!("Somebody else");
        assert_eq!(shown(state).media.unwrap().poster, "http://lms.test/music/7/cover.jpg");
    }

    #[test]
    fn an_input_names_itself_and_no_track() {
        let s = shown(other(2, "Optical In", json!({ "audioSampleRate": 0, "songId": "" }), json!("/SystemSettings/getItemSettingIcon?iconName=musicplay_logo_optical.png"), Value::Null));
        assert_eq!((s.media, s.app), (None, Some(App { name: "Optical In".into(), ..App::default() })));
    }

    #[test]
    fn nothing_is_shown_while_it_is_idle_or_has_no_name_for_what_plays() {
        for state in [0, -1] {
            assert_eq!(shown(json!({ "state": state, "playType": 5, "playingMusic": earlier() })), Stage::default());
        }
        assert_eq!(shown(json!({ "playingMusic": earlier() })), Stage::default());
        assert_eq!(shown(json!({ "state": 3, "playType": 5, "playingMusic": {} })), Stage::default());
        assert!(shown(json!({ "state": 3, "playingMusic": earlier() })).media.is_some(), "a version that says no more");
    }

    #[test]
    fn formats_say_what_is_known() {
        let of = |t: Value| shown(json!({ "state": 3, "playType": 5, "playingMusic": { "title": "x", "extension": t["e"], "codec": t["c"], "sampleRateNumber": t["n"], "sampleRate": t["r"], "bits": t["b"] } })).media.unwrap().format;
        assert_eq!(of(json!({ "e": "mp3", "n": "44100", "b": "0" })), "MP3 44.1 kHz");
        assert_eq!(of(json!({ "e": "dsf", "c": "DSD 64", "n": "2822400", "b": "1" })), "DSD 64");
        assert_eq!(of(json!({ "e": "wav", "r": "192 kHz", "b": "24" })), "WAV 192 kHz / 24 bit");
        assert_eq!(of(json!({ "e": "dff", "n": "2822400", "b": "1" })), "DFF 2.82 MHz");
        assert_eq!(of(json!({ "e": "flac", "r": "0 kHz", "n": "0" })), "FLAC");
        assert_eq!(of(json!({})), "");
    }

    #[test]
    fn a_track_that_runs_on_keeps_its_clock_and_a_jump_does_not() {
        let start = Instant::now();
        let at = |seconds: u64, position: u64, state: i64| {
            let json = json!({ "state": state, "playType": 5, "position": position, "duration": 200_000, "playingMusic": earlier() });
            stage(&json, &Player::new("x", 1), start + Duration::from_secs(seconds))
        };
        let first = at(0, 10_000, 3);
        let clock = |s: &Stage| s.media.as_ref().map(|m| (m.position, m.measured_at)).unwrap();
        assert_eq!(clock(&settled(&first, at(5, 15_600, 3))), clock(&first), "a little off, by the time the answer took");
        assert_eq!(clock(&settled(&first, at(5, 90_000, 3))), clock(&at(5, 90_000, 3)), "somebody moved it");
        assert_eq!(clock(&settled(&first, at(5, 15_000, 4))), clock(&at(5, 15_000, 4)), "it was paused");
    }
}
