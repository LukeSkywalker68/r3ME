//! Pictures by name, from public pages that ask for no account: the icon its store shows of a TV app, and the cover of a
//! song that came without one. Nothing is sent but that name. Each of these waits for the net, so they are called off
//! the async threads, and give the address of the picture.

use serde_json::Value;
use std::io::Read;
use std::time::Duration;

const GOOGLE_PLAY: &str = "https://play.google.com/store/apps/details";
const APP_STORE: &str = "https://itunes.apple.com/lookup";
const DEEZER: &str = "https://api.deezer.com/search";
const TIMEOUT: Duration = Duration::from_secs(8);
/// A page of Google Play is over a megabyte, and names its picture near the end.
const MAX_BODY: u64 = 6 << 20;

/// The net did not answer, so it may be worth asking again. That there is no picture is an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

pub type Found = Result<Option<String>, NoAnswer>;

/// The icon of an Android app, by its package.
pub fn google_play_icon(package: &str) -> Found {
    // An app may be offered in some countries only: this is the one with the most.
    let page = read(&place("R3CUI_GOOGLE_PLAY", GOOGLE_PLAY), &[("id", package), ("hl", "en"), ("gl", "US")])?;
    Ok(page.and_then(|page| icon_on_page(&page)))
}

/// The icon of an app of Apple's devices, by its bundle identifier.
pub fn app_store_icon(bundle: &str) -> Found {
    let answer = read(&place("R3CUI_APP_STORE", APP_STORE), &[("bundleId", bundle)])?;
    Ok(answer.and_then(|answer| icon_in_answer(&answer)))
}

/// The cover of the album a song is on. Any album with the song will do, if the one named is not to be found.
pub fn cover(title: &str, artist: &str, album: &str) -> Found {
    if plain(title).is_empty() || plain(artist).is_empty() {
        return Ok(None);
    }
    let words = format!("{artist} {}", bare(title));
    let answer = read(&place("R3CUI_DEEZER", DEEZER), &[("q", &words), ("limit", "25")])?;
    answer.map_or(Ok(None), |answer| cover_among(&answer, title, artist, album))
}

/// The variable names a stand-in, to try the app with.
fn place(variable: &str, usual: &str) -> String {
    std::env::var(variable).unwrap_or_else(|_| usual.into())
}

/// `None` when it says that there is no such thing.
fn read(url: &str, query: &[(&str, &str)]) -> Result<Option<String>, NoAnswer> {
    // What was asked for stays out of the log.
    let failed = |what: &str| {
        tracing::info!("{url}: {what}");
        NoAnswer
    };
    let answer = match query.iter().fold(ureq::get(url).timeout(TIMEOUT), |r, (k, v)| r.query(k, v)).call() {
        Ok(answer) => answer,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(ureq::Error::Status(status, _)) => return Err(failed(&format!("status {status}"))),
        Err(ureq::Error::Transport(e)) => return Err(failed(&e.kind().to_string())),
    };
    let mut body = Vec::new();
    answer.into_reader().take(MAX_BODY).read_to_end(&mut body).map_err(|e| failed(&e.kind().to_string()))?;
    Ok(Some(String::from_utf8_lossy(&body).into_owned()))
}

/// What a page of Google Play names as its picture, at the size the remote shows it.
fn icon_on_page(page: &str) -> Option<String> {
    const NAMED: &str = r#"<meta property="og:image" content=""#;
    let from = page.find(NAMED)? + NAMED.len();
    let address = page[from..].split('"').next()?;
    // What follows a `=` is the size.
    is_web(address).then(|| format!("{}=s256", address.split('=').next().unwrap_or(address)))
}

fn icon_in_answer(answer: &str) -> Option<String> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    ["artworkUrl512", "artworkUrl100"].iter().find_map(|k| answer["results"][0][k].as_str()).filter(|a| is_web(a)).map(str::to_string)
}

fn is_web(address: &str) -> bool {
    address.starts_with("https://") || address.starts_with("http://127.0.0.1")
}

/// A song's name without what is added to tell its versions apart: "(feat. Somebody)", " - Remastered 2011".
fn bare(name: &str) -> String {
    let mut depth = 0;
    let outside: String = name
        .chars()
        .filter(|c| {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => {
                    depth -= 1;
                    return false;
                }
                _ => {}
            }
            depth <= 0
        })
        .collect();
    let bare = outside.split(" - ").next().unwrap_or_default().trim().to_string();
    if bare.is_empty() { name.trim().to_string() } else { bare }
}

/// How two names are compared: by their letters and digits.
fn plain(name: &str) -> String {
    bare(name).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The cover of the first song in Deezer's answer that is this one, on the album named before any other. An answer without
/// a list is none: it says so when it is asked too much, or is busy.
fn cover_among(answer: &str, title: &str, artist: &str, album: &str) -> Found {
    let answer: Value = serde_json::from_str(answer).map_err(|_| NoAnswer)?;
    let all = answer["data"].as_array().ok_or(NoAnswer)?;
    let (title, artist, album) = (plain(title), plain(artist), plain(album));
    let is_it = |song: &&Value| {
        let (other, by) = (plain(song["title"].as_str().unwrap_or_default()), plain(song["artist"]["name"].as_str().unwrap_or_default()));
        // Several artists may be named, and with a comma in the title it may not be known where that ends.
        let same_artist = !by.is_empty() && (artist.contains(&by) || by.contains(&artist));
        other == title && same_artist || format!("{other}{by}") == format!("{title}{artist}")
    };
    let picture = |song: &Value| ["cover_big", "cover_xl", "cover_medium"].iter().find_map(|k| song["album"][k].as_str()).filter(|a| is_web(a)).map(str::to_string);
    let songs: Vec<&Value> = all.iter().filter(is_it).filter(|s| picture(s).is_some()).collect();
    let on_it = |song: &&&Value| !album.is_empty() && plain(song["album"]["title"].as_str().unwrap_or_default()) == album;
    Ok(songs.iter().find(on_it).or(songs.first()).and_then(|s| picture(s)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_icon_is_the_picture_of_the_page_at_a_small_size() {
        let page = r#"<head><meta property="og:title" content="Netflix - Apps on Google Play"><meta property="og:image" content="https://play-lh.example/abc=s0-br30"><meta name="x"></head>"#;
        assert_eq!(icon_on_page(page).as_deref(), Some("https://play-lh.example/abc=s256"));
        assert_eq!(icon_on_page(&page.replace("=s0-br30", "")).as_deref(), Some("https://play-lh.example/abc=s256"));
        assert_eq!((icon_on_page("<head></head>"), icon_on_page(&page.replace("https:", "javascript:"))), (None, None));
    }

    #[test]
    fn the_app_stores_answer_has_the_icon_or_nothing() {
        assert_eq!(icon_in_answer(r#"{"resultCount":1,"results":[{"trackName":"Netflix","artworkUrl100":"https://a.example/100.jpg","artworkUrl512":"https://a.example/512.jpg"}]}"#).as_deref(), Some("https://a.example/512.jpg"));
        assert_eq!((icon_in_answer(r#"{"resultCount":0,"results":[]}"#), icon_in_answer("<html>")), (None, None));
    }

    fn songs(all: &[(&str, &str, &str)]) -> String {
        let song = |(at, (title, artist, album)): (usize, &(&str, &str, &str))| json!({ "title": title, "artist": { "name": artist }, "album": { "title": album, "cover_big": format!("https://c.example/{at}.jpg") } });
        json!({ "data": all.iter().enumerate().map(song).collect::<Vec<_>>() }).to_string()
    }

    fn found(all: &[(&str, &str, &str)], title: &str, artist: &str, album: &str) -> Option<usize> {
        cover_among(&songs(all), title, artist, album).unwrap().map(|a| a.trim_start_matches("https://c.example/").trim_end_matches(".jpg").parse().unwrap())
    }

    #[test]
    fn the_cover_is_of_the_album_that_plays_or_else_of_another_with_the_song() {
        let all = [("Oye Como Va", "Some Tribute Band", "Abraxas"), ("Oye Como Va", "Santana", "Ultimate Santana"), ("Oye Como Va", "Santana", "Abraxas (Legacy Edition)")];
        assert_eq!(found(&all, "Oye Como Va", "Santana", "Abraxas"), Some(2));
        assert_eq!((found(&all, "Oye Como Va", "Santana", ""), found(&all, "Oye Como Va", "Santana", "Festival")), (Some(1), Some(1)));
        assert_eq!((found(&all, "Black Magic Woman", "Santana", "Abraxas"), found(&all, "Oye Como Va", "Tito Puente", "")), (None, None), "rather none than a wrong one");
    }

    #[test]
    fn an_answer_without_a_list_is_none() {
        let of = |answer: &str| cover_among(answer, "Oye Como Va", "Santana", "Abraxas");
        assert_eq!(of(r#"{"error":{"type":"Exception","message":"Quota limit exceeded","code":4}}"#), Err(NoAnswer));
        assert_eq!((of("<html>"), of(r#"{"data":[]}"#)), (Err(NoAnswer), Ok(None)));
    }

    #[test]
    fn versions_and_further_artists_do_not_matter() {
        let all = [("Bohemian Rhapsody", "Queen", "A Night At The Opera"), ("Save Your Tears (Remix)", "The Weeknd", "After Hours (Deluxe)"), ("Hello, Goodbye (Remastered 2009)", "The Beatles", "Magical Mystery Tour")];
        assert_eq!(found(&all, "Bohemian Rhapsody - Remastered 2011", "Queen", "A Night At The Opera (2011 Remaster)"), Some(0));
        assert_eq!(found(&all, "Save Your Tears", "The Weeknd, Ariana Grande", "After Hours (Deluxe)"), Some(1));
        assert_eq!(found(&all, "Hello", "Goodbye, The Beatles", "Magical Mystery Tour"), Some(2), "the comma was the title's");
    }

    #[test]
    fn a_name_is_compared_by_its_letters() {
        assert_eq!((plain("You're the Inspiration (2003 Remaster)"), plain("(What's the Story)")), ("youretheinspiration".to_string(), "whatsthestory".to_string()));
        assert_eq!((bare("Leaves (feat. Young K)"), bare("Björk [Live] - 2001")), ("Leaves".to_string(), "Björk".to_string()));
        assert_eq!((cover("", "Santana", ""), cover("Song", " ", "")), (Ok(None), Ok(None)), "there is nothing to look for");
    }
}
