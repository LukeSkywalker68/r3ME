//! Which video YouTube's app on a TV plays, for a TV that gives a title and no picture. It is asked over the link a phone casts
//! with, which the TV allows once by the code it shows under **Link with TV code**. Google does not document it; this follows
//! pyytlounge (github.com/FabioGNR/pyytlounge, GPL-3.0) and what ha-youtube-on-tv (github.com/jorgediez/ha-youtube-on-tv, GPL-3.0)
//! found out of it. Each link lasts only until the video is known: the TV is said to play no Shorts while somebody stays linked. Those
//! that were on in January 2027 as an Apple TV was linked to like this played on.

use crate::{place, read, Found, NoAnswer, Said, MAX_BODY, TIMEOUT};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

const API: &str = "https://www.youtube.com/api/lounge";
/// What YouTube has other pages show of its videos: https://oembed.com
const OEMBED: &str = "https://www.youtube.com/oembed";
const PICTURES: &str = "https://i.ytimg.com/vi";
/// What the TV calls whoever is linked: it says "connected" with it.
const NAME: &str = "R3ME";
/// Any will do, as long as it stays the same: to the TV it is one device then, that comes back.
const DEVICE: &str = "8f1d6a52-3c0e-4b7a-9d55-72336d650001";
/// So long the TV has to say what it plays. It takes about two seconds.
const LISTENS: Duration = Duration::from_secs(8);
/// The TV and its app round a video's length each their own way.
const AS_LONG: f64 = 2.0;
/// Shorts are up to three minutes long, and often as long as one another: there the length alone says nothing.
const SHORT: Duration = Duration::from_secs(181);

/// The lasting number of the TV whose YouTube shows this code. `None` when there is no such code, or none any more.
pub fn screen(code: &str) -> Found {
    screen_at(&place("R3CUI_YOUTUBE", API), code)
}

fn screen_at(api: &str, code: &str) -> Found {
    let answer = post(&format!("{api}/pairing/get_screen"), &[], &[("pairing_code", code)])?;
    Ok(answer.and_then(|a| Some(json(&a)?["screen"]["screenId"].as_str()?.to_string())))
}

/// The picture and the channel of the video that this TV plays, if that is the one with this title and length. Else there is no
/// answer: another app may be on there, or an advertisement.
pub fn video(screen: &str, title: &str, length: Duration) -> Result<Said, NoAnswer> {
    video_at([&place("R3CUI_YOUTUBE", API), &place("R3CUI_YOUTUBE_OEMBED", OEMBED), &place("R3CUI_YOUTUBE_PICTURES", PICTURES)], screen, title, length)
}

fn video_at([api, oembed, pictures]: [&str; 3], screen: &str, title: &str, length: Duration) -> Result<Said, NoAnswer> {
    let (mut number, mut about) = (String::new(), Value::Null);
    playing_at(api, screen, |heard| {
        let Some(on) = &heard.video else { return false };
        if number != *on {
            number.clone_from(on);
            let page = format!("https://www.youtube.com/watch?v={on}");
            about = read(oembed, &[("url", &page), ("format", "json")]).ok().flatten().and_then(|a| json(&a)).unwrap_or_default();
        }
        // While an advertisement plays the length is not that of the video yet.
        heard.is_as_long(length) || is_titled(title, about["title"].as_str().unwrap_or_default())
    })?;
    // Without the black bars that the others have, which every video has in small only.
    let large = format!("{pictures}/{number}/maxresdefault.jpg");
    // No answer at all says nothing about it.
    let has_large = !matches!(ureq::head(&large).timeout(TIMEOUT).call(), Err(ureq::Error::Status(..)));
    let cover = if has_large { large } else { format!("{pictures}/{number}/mqdefault.jpg") };
    Ok(Said { cover: Some(cover), artist: about["author_name"].as_str().map(str::to_string) })
}

/// By all its letters and digits. What is cut off a song's name, as all after a dash, is what tells videos apart.
fn is_titled(title: &str, said: &str) -> bool {
    let plain = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    !plain(title).is_empty() && plain(title) == plain(said)
}

/// Links to the TV if YouTube is open there, asks what plays, and listens for a while until it `is_it`.
fn playing_at(api: &str, screen: &str, is_it: impl FnMut(&Heard) -> bool) -> Result<(), NoAnswer> {
    let known = post(&format!("{api}/pairing/get_lounge_token_batch"), &[], &[("screen_ids", screen)])?.and_then(|a| json(&a)).unwrap_or_default();
    let token = known["screens"][0]["loungeToken"].as_str().ok_or_else(|| none("the TV is not linked any more"))?;
    // Asked first, as this alone is not seen on the TV.
    let there = post(&format!("{api}/pairing/get_screen_availability"), &[], &[("lounge_token", token)])?.and_then(|a| json(&a)).ok_or(NoAnswer)?;
    if there["screens"][0]["status"] != "online" {
        return Err(none("it is not open on the TV"));
    }
    let (link, mut heard) = (format!("{api}/bc/bind"), Heard::default());
    let me = [("app", "web"), ("mdx-version", "3"), ("name", NAME), ("id", DEVICE), ("device", "REMOTE_CONTROL"), ("capabilities", "que,dsdtr,atp,vsp"), ("ui", "false"), ("theme", "cl"), ("loungeIdToken", token)];
    let linked = post(&link, &[("RID", "1"), ("VER", "8"), ("CVER", "1"), ("auth_failure_option", "send_error")], &me)?.ok_or(NoAnswer)?;
    heard.listen(linked.as_bytes(), |_| false);
    let (session, server, last) = (heard.session.clone(), heard.server.clone(), heard.last.to_string());
    let ours = [("name", NAME), ("loungeIdToken", token), ("SID", &session), ("gsessionid", &server), ("device", "REMOTE_CONTROL"), ("app", "youtube-desktop"), ("VER", "8"), ("v", "2"), ("AID", &last)];
    let with = |more: &[(&'static str, &'static str)]| ours.iter().copied().chain(more.iter().copied()).collect::<Vec<_>>();
    post(&link, &with(&[("RID", "2")]), &[("count", "1"), ("ofs", "1"), ("req0__sc", "getNowPlaying")])?;
    let events = with(&[("RID", "rpc"), ("CI", "0"), ("TYPE", "xmlhttp")]).into_iter().fold(ureq::get(&link).timeout(LISTENS), |r, (k, v)| r.query(k, v)).call();
    let events = events.map_err(|e| failed(&link, &e))?;
    // Nobody tells the TV that the link ends: to YouTube that is the end of casting, and the video stops. It notices by itself.
    if heard.listen(events.into_reader(), is_it) {
        Ok(())
    } else {
        Err(none(if heard.video.is_some() { "another video plays there" } else { "no video plays there" }))
    }
}

/// What came over a link so far.
#[derive(Debug, Default)]
struct Heard {
    session: String,
    server: String,
    /// The number of the last event.
    last: i64,
    video: Option<String>,
    /// Of the video, in seconds.
    length: f64,
}

impl Heard {
    fn is_as_long(&self, length: Duration) -> bool {
        self.video.is_some() && length > SHORT && (self.length - length.as_secs_f64()).abs() < AS_LONG
    }

    /// Takes in events until that is `enough`, and says whether it was. They come in parts, each with its size on the line before.
    fn listen(&mut self, from: impl Read, mut enough: impl FnMut(&Self) -> bool) -> bool {
        let mut part = String::new();
        // It ends with an error when nothing more comes in time.
        for line in BufReader::new(from.take(MAX_BODY)).lines().map_while(Result::ok) {
            if part.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            part.push_str(&line);
            let Some(events) = json(&part) else { continue };
            part.clear();
            events.as_array().into_iter().flatten().for_each(|event| self.take_in(event));
            if enough(self) {
                return true;
            }
        }
        false
    }

    fn take_in(&mut self, event: &Value) {
        self.last = event[0].as_i64().unwrap_or(self.last);
        let (kind, said) = (event[1][0].as_str().unwrap_or_default(), &event[1][1]);
        let text = || said.as_str().unwrap_or_default().to_string();
        match kind {
            "c" => self.session = text(),
            "S" => self.server = text(),
            // Others name a video too, which may be only a preview in a menu.
            "nowPlaying" => {
                let is_number = |v: &&str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
                self.video = said["videoId"].as_str().filter(is_number).map(str::to_string);
                self.length = seconds(&said["duration"]);
            }
            "onStateChange" => self.length = seconds(&said["duration"]),
            _ => {}
        }
    }
}

fn seconds(said: &Value) -> f64 {
    said.as_str().and_then(|s| s.parse().ok()).unwrap_or_default()
}

fn json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// As `read`, for what is sent as a form.
fn post(url: &str, query: &[(&str, &str)], form: &[(&str, &str)]) -> Found {
    match query.iter().fold(ureq::post(url).timeout(TIMEOUT), |r, (k, v)| r.query(k, v)).send_form(form) {
        Ok(answer) => answer.into_string().map(Some).map_err(|_| NoAnswer),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(e) => Err(failed(url, &e)),
    }
}

/// Says in the log why a video has no picture.
fn none(why: &str) -> NoAnswer {
    tracing::info!("YouTube: {why}");
    NoAnswer
}

/// What was asked with stays out of the log: whoever has it can link to the TV too.
fn failed(url: &str, e: &ureq::Error) -> NoAnswer {
    match e {
        ureq::Error::Status(status, _) => tracing::info!("{url}: status {status}"),
        ureq::Error::Transport(e) => tracing::info!("{url}: {}", e.kind()),
    }
    NoAnswer
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// The events of a link in parts, as YouTube sends them.
    fn parts(all: &[&str]) -> String {
        all.iter().map(|part| format!("{}\n{part}\n", part.len() + 1)).collect()
    }

    /// A stand-in for YouTube, which has the TV with the code 123 and says these events of it. Returns its address, and all it was asked.
    fn youtube(status: &'static str, events: String) -> (String, Arc<Mutex<Vec<String>>>) {
        let net = TcpListener::bind("127.0.0.1:0").unwrap();
        let (at, asked) = (format!("http://{}", net.local_addr().unwrap()), Arc::new(Mutex::new(Vec::new())));
        let heard = asked.clone();
        std::thread::spawn(move || {
            for mut from in net.incoming().map_while(Result::ok) {
                let mut reader = BufReader::new(from.try_clone().unwrap());
                let (mut head, mut length) = (String::new(), 0);
                while reader.read_line(&mut head).unwrap() > 2 {
                    length = head.lines().last().and_then(|l| l.to_lowercase().strip_prefix("content-length: ")?.trim().parse().ok()).unwrap_or(length);
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let asked = format!("{} {}", head.lines().next().unwrap(), String::from_utf8(body).unwrap());
                let (code, answer) = match asked.as_str() {
                    a if a.contains("get_screen ") && a.ends_with("pairing_code=123") => (200, r#"{"screen":{"screenId":"tv-1","name":"YouTube on TV"}}"#.to_string()),
                    a if a.contains("get_screen ") => (404, String::new()),
                    a if a.contains("token_batch") => (200, r#"{"screens":[{"screenId":"tv-1","loungeToken":"t"}]}"#.into()),
                    a if a.contains("availability") => (200, format!(r#"{{"screens":[{{"status":"{status}"}}]}}"#)),
                    a if a.contains("RID=1&") => (200, parts(&[r#"[[0,["c","session","",8]],[1,["S","server"]],[2,["loungeStatus",{}]]]"#])),
                    a if a.contains("RID=rpc") => (200, events.clone()),
                    a if a.contains("oembed") => (200, r#"{"title":"The Sea","author_name":"Somebody"}"#.into()),
                    _ => (200, String::new()),
                };
                heard.lock().unwrap().push(asked);
                let _ = write!(from, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            }
        });
        (at, asked)
    }

    #[test]
    fn a_tv_is_linked_by_the_code_it_shows() {
        let (at, _) = youtube("online", String::new());
        assert_eq!((screen_at(&at, "123"), screen_at(&at, "124")), (Ok(Some("tv-1".into())), Ok(None)));
        assert_eq!(screen_at("http://127.0.0.1:1", "123"), Err(NoAnswer));
    }

    #[test]
    fn the_video_that_plays_is_found_and_plays_on() {
        // As an Apple TV told of them in January 2027.
        let preview = r#"[[3,["onSubtitlesTrackChanged",{"videoId":"preview"}]],[4,["nowPlaying",{"listId":"RQ"}]]]"#;
        let starts = r#"[[5,["nowPlaying",{"videoId":"Vid_e-o1","currentTime":"0","duration":"0","state":"3"}]]]"#;
        let plays = "[[6,[\"onStateChange\",{\"currentTime\":\"26\",\"duration\":\"1234.101\",\"state\":\"1\"}]]\n]";
        let (at, asked) = youtube("online", parts(&[preview, starts, plays]));
        let look = |at: &str, title: &str, seconds: u64| video_at([at, &format!("{at}/oembed"), &format!("{at}/vi")], "tv-1", title, Duration::from_secs(seconds));
        let known = Ok(Said { cover: Some(format!("{at}/vi/Vid_e-o1/maxresdefault.jpg")), artist: Some("Somebody".into()) });
        assert_eq!(look(&at, "Its name in another language", 1234), known, "it is as long");
        let asked = asked.lock().unwrap().clone();
        assert!(asked[3].contains("SID=session&gsessionid=server") && asked[3].contains("AID=2") && asked[3].ends_with("req0__sc=getNowPlaying"), "{asked:?}");
        assert!(asked.len() == 7 && !asked.iter().any(|a| a.contains("terminate")), "that would stop the video: {asked:?}");
        assert_eq!(look(&at, "the sea", 30), known, "by its name, before its length is known");
        assert_eq!(look(&at, "The hills", 30), Err(NoAnswer));
        let another = r#"[[5,["nowPlaying",{"videoId":"Vid_e-o1","duration":"30.1"}]]]"#;
        assert_eq!(look(&youtube("online", parts(&[another])).0, "The hills", 30), Err(NoAnswer), "another Short that is as long");
        // Only a preview in a menu, and one that is no number.
        for none in [preview, r#"[[5,["nowPlaying",{"videoId":"../x","duration":"10"}]]]"#] {
            assert_eq!(look(&youtube("online", parts(&[none])).0, "The sea", 10), Err(NoAnswer));
        }
    }

    #[test]
    fn videos_are_told_apart_by_all_of_their_titles() {
        assert!(is_titled("Somebody - The Sea (Live)", "somebody \u{2013} the sea [live]"));
        for other in ["Somebody - The Hills (Live)", "Somebody - The Sea", "", "?"] {
            assert!(!is_titled("Somebody - The Sea (Live)", other), "{other}");
        }
        assert!(!is_titled("???", "!"));
    }

    #[test]
    fn a_tv_with_another_app_open_is_not_linked_to() {
        let (at, asked) = youtube("offline", String::new());
        assert!(playing_at(&at, "tv-1", |_| true).is_err());
        assert!(!asked.lock().unwrap().iter().any(|a| a.contains("bc/bind")), "the TV would say so on its screen");
    }
}
