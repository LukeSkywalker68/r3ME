//! Pictures by name, from public pages that ask for no account: the icon its store shows of a TV app, with what it calls
//! it, and the cover of a song that came without one. Nothing is sent but that name, or the number Spotify has for the song.
//! Each of these waits for the net, so they are called off the async threads, and give the address of the picture.

use serde_json::Value;
use std::io::Read;
use std::time::Duration;

const GOOGLE_PLAY: &str = "https://play.google.com/store/apps/details";
const APP_STORE: &str = "https://itunes.apple.com/lookup";
const DEEZER: &str = "https://api.deezer.com/search";
/// What Spotify has other pages show of its songs: https://developer.spotify.com/documentation/embeds/reference/oembed
const SPOTIFY: &str = "https://open.spotify.com/oembed";
const TIMEOUT: Duration = Duration::from_secs(8);
/// A page of Google Play is over a megabyte, and names its picture near the end.
const MAX_BODY: u64 = 6 << 20;

/// The net did not answer, so it may be worth asking again. That there is no picture is an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

pub type Found = Result<Option<String>, NoAnswer>;

/// The cover of a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    pub address: String,
    /// It is surely this song's: by whose the song is, or how long. Otherwise it goes by the name alone.
    pub is_sure: bool,
}

/// What Spotify says of a song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtSpotify {
    /// Where the cover of its album is.
    pub cover: Option<String>,
    /// Whose it is, or the first of them.
    pub artist: Option<String>,
}

/// An app as its store shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub icon: Option<String>,
    /// With whatever its maker says of it there: "NBA: Live Games & Scores".
    pub title: Option<String>,
}

/// An Android app, by its package. `None` when it is not listed.
pub fn google_play(package: &str) -> Result<Option<Listing>, NoAnswer> {
    // An app may be offered in some countries only: this is the one with the most.
    let page = read(&place("R3CUI_GOOGLE_PLAY", GOOGLE_PLAY), &[("id", package), ("hl", "en"), ("gl", "US")])?;
    Ok(page.map(|page| Listing { icon: icon_on_page(&page), title: title_on_page(&page) }))
}

/// The icon of an app of Apple's devices, by its bundle identifier.
pub fn app_store_icon(bundle: &str) -> Found {
    let answer = read(&place("R3CUI_APP_STORE", APP_STORE), &[("bundleId", bundle)])?;
    Ok(answer.and_then(|answer| icon_in_answer(&answer)))
}

/// The cover of the album a song is on. Any album with the song will do, if the one named is not to be found. A music video
/// has that of its song: it may name that, and whose it is, in ways of its own. Where nobody says whose the song is, it goes
/// by its name, and by its `length` if that is known, which is zero otherwise.
pub fn cover(title: &str, artist: &str, album: &str, length: Duration) -> Result<Option<Cover>, NoAnswer> {
    for (title, artist) in readings(title, artist) {
        let words = format!("{artist} {}", bare(&title));
        let answer = read(&place("R3CUI_DEEZER", DEEZER), &[("q", &words), ("limit", "25")])?;
        let found = answer.map_or(Ok(None), |answer| cover_among(&answer, &title, &artist, album))?;
        if let Some(address) = found {
            return Ok(Some(Cover { address, is_sure: true }));
        }
    }
    let title = without_video(title);
    if !by_whom(artist).is_empty() || plain(&title).is_empty() {
        return Ok(None);
    }
    let answer = read(&place("R3CUI_DEEZER", DEEZER), &[("q", &bare(&title)), ("limit", "100")])?;
    answer.map_or(Ok(None), |answer| cover_by_name(&answer, &title, length))
}

/// A song by what Spotify itself calls it and its artist, `spotify:track:...` and `spotify:artist:...`, either of which may be
/// missing. So a song's video has the cover of the song, though the app has only a still of the video.
pub fn at_spotify(song: &str, artist: &str) -> Result<AtSpotify, NoAnswer> {
    let says = |of: &str, kind: &str, what: &str| {
        let is_one = of.strip_prefix("spotify:").and_then(|rest| rest.strip_prefix(kind)?.strip_prefix(':')).is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_alphanumeric()));
        let answer = if is_one { read(&place("R3CUI_SPOTIFY", SPOTIFY), &[("url", of)])? } else { None };
        Ok(answer.and_then(|answer| said_by_spotify(&answer, what)))
    };
    // Each is a question of its own, and somebody looks at the screen.
    let (cover, artist) = std::thread::scope(|both| {
        let artist = both.spawn(|| says(artist, "artist", "title"));
        (says(song, "track", "thumbnail_url"), artist.join().unwrap_or(Err(NoAnswer)))
    });
    match (cover, artist) {
        (Err(NoAnswer), Err(NoAnswer)) => Err(NoAnswer),
        (cover, artist) => Ok(AtSpotify { cover: cover.ok().flatten().filter(|a| is_web(a)).map(|a| large_at_spotify(&a)), artist: artist.ok().flatten() }),
    }
}

fn said_by_spotify(answer: &str, what: &str) -> Option<String> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    answer[what].as_str().map(str::trim).filter(|said| !said.is_empty()).map(str::to_string)
}

/// The place of an album's cover at Spotify as large as a screen wants it. What is named is 300 pixels wide, and the same is
/// there at 640: the first digits say which. Any other address stays as it is.
pub fn large_at_spotify(address: &str) -> String {
    address.replacen(&format!("{SPOTIFYS_COVER}00001e02"), &format!("{SPOTIFYS_COVER}0000b273"), 1)
}

/// Whether this is where Spotify has the cover of an album, and not a still of a video.
pub fn is_cover_at_spotify(address: &str) -> bool {
    is_web(address) && address.contains(SPOTIFYS_COVER)
}
const SPOTIFYS_COVER: &str = "/image/ab67616d";

/// Whether two titles are of the same song, as far as they can tell.
pub fn is_same_title(a: &str, b: &str) -> bool {
    let (a, b) = (plain(&without_video(a)), plain(&without_video(b)));
    !a.is_empty() && a == b
}

/// What song this may be, and whose: "Santana - Oye Como Va (Official Video)" names both in its title.
fn readings(title: &str, artist: &str) -> Vec<(String, String)> {
    let artist = by_whom(artist);
    let halves = title.split_once(" - ").map(|(a, b)| (without_video(a), without_video(b)));
    let song = without_video(title);
    let mut all = match halves {
        _ if song.is_empty() => Vec::new(),
        // The artist goes before the song, or after it.
        Some((a, b)) if artist.is_empty() => vec![(b.clone(), a.clone()), (a, b)],
        // It may be the song that is called after them: "Talk Talk - 1997 Remaster".
        Some((a, b)) if is_by(&a, &artist) && is_a_version(&b) => vec![(song, artist.clone()), (b, artist)],
        Some((a, b)) if is_by(&a, &artist) => vec![(b, artist)],
        _ if artist.is_empty() => Vec::new(),
        _ => vec![(song, artist)],
    };
    all.retain(|(title, artist)| !plain(title).is_empty() && !plain(artist).is_empty());
    all
}

/// Whether this may stand after a song's name to tell its versions apart: "2011 Remaster", "Live".
fn is_a_version(words: &str) -> bool {
    const OF_A_VERSION: &[&str] = &[
        "remaster", "remastered", "remix", "mix", "version", "edit", "live", "mono", "stereo", "demo", "acoustic", "instrumental", "session", "extended", "original", "deluxe", "bonus", "single", "radio",
        "soundtrack", "theme", "reprise",
    ];
    let small = words.to_lowercase();
    let mut words = small.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    words.clone().all(|word| word.chars().all(|c| c.is_ascii_digit())) || words.any(|word| OF_A_VERSION.contains(&word))
}

/// Whether this names the same artist, or one of them.
fn is_by(name: &str, artist: &str) -> bool {
    let (name, artist) = (plain(name), plain(artist));
    !name.is_empty() && (artist.contains(&name) || name.contains(&artist))
}

/// What says of a title that it is a video, and nothing of the song.
const OF_A_VIDEO: &[&str] = &["official music video", "official lyric video", "official lyrics video", "official video", "official visualizer", "official visualiser", "official audio", "music video", "lyric video", "lyrics video", "visualizer", "visualiser", "video"];

/// A title without such words at its end. They stand there in brackets, which `bare` leaves out, or without any.
fn without_video(title: &str) -> String {
    let ends = |c: char| c.is_whitespace() || matches!(c, '-' | '|' | ':' | '\u{2013}' | '\u{2022}' | '\u{00B7}');
    let title = title.trim_matches(ends);
    let small = title.to_lowercase();
    // By their letters both are as long, or the title has some that are not, and stays as it is.
    let cut = OF_A_VIDEO.iter().filter(|_| small.len() == title.len()).find_map(|words| small.strip_suffix(words)).map(str::len);
    match cut.and_then(|at| title.get(..at)).filter(|rest| rest.ends_with(ends) && !rest.trim_matches(ends).is_empty()) {
        Some(rest) => rest.trim_matches(ends).to_string(),
        None => title.to_string(),
    }
}

/// The artists in a line that may also say what it is: "Music video \u{2022} Santana".
fn by_whom(line: &str) -> String {
    let says_what = |part: &str| ["spotify", "song", "track", "audio"].contains(&part.to_lowercase().as_str()) || OF_A_VIDEO.contains(&part.to_lowercase().as_str());
    line.split(['\u{2022}', '\u{00B7}']).map(str::trim).filter(|part| !part.is_empty() && !says_what(part)).collect::<Vec<_>>().join(", ")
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

/// What a page says of itself under this name.
fn said_on_page<'a>(page: &'a str, name: &str) -> Option<&'a str> {
    let named = format!(r#"<meta property="{name}" content=""#);
    page[page.find(&named)? + named.len()..].split('"').next()
}

/// What a page of Google Play names as its picture, at the size the remote shows it.
fn icon_on_page(page: &str) -> Option<String> {
    let address = said_on_page(page, "og:image")?;
    // What follows a `=` is the size.
    is_web(address).then(|| format!("{}=s256", address.split('=').next().unwrap_or(address)))
}

fn title_on_page(page: &str) -> Option<String> {
    let title = said_on_page(page, "og:title")?.trim_end_matches(" - Apps on Google Play");
    // The `&` last, or what it begins would be read twice.
    let plain = [("&#39;", "'"), ("&quot;", "\""), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")].iter().fold(title.to_string(), |t, (coded, is)| t.replace(coded, is));
    Some(plain.trim().to_string()).filter(|t| !t.is_empty())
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

/// The songs in Deezer's answer that have a cover. An answer without a list is none: it says so when it is asked too much, or
/// is busy.
fn songs_in(answer: &str) -> Result<Vec<Value>, NoAnswer> {
    let mut answer: Value = serde_json::from_str(answer).map_err(|_| NoAnswer)?;
    let all = answer["data"].as_array_mut().ok_or(NoAnswer)?;
    Ok(std::mem::take(all).into_iter().filter(|song| picture(song).is_some()).collect())
}

fn picture(song: &Value) -> Option<String> {
    ["cover_big", "cover_xl", "cover_medium"].iter().find_map(|k| song["album"][k].as_str()).filter(|a| is_web(a)).map(str::to_string)
}

/// By how many seconds the length Deezer has for a song may be off: it leaves off the part of a second, and now and then more.
/// Of thirty well-known songs with names that many share, tried in December 2026, 24 were found by this and `rank`, and no
/// wrong one. Those of others that were as long by chance were not half as well known as the best known of that name.
const AS_LONG: std::ops::RangeInclusive<f64> = -1.1..=0.7;
/// Less than this says nothing of how well known a song is.
const HARDLY_KNOWN: u64 = 200_000;

/// The cover of the song that goes by this name, when it can only be that one: it is as long and well known, which is sure, or
/// it is by far the best known of all that are called so. Several share many a name, and rather none than a wrong one.
fn cover_by_name(answer: &str, title: &str, length: Duration) -> Result<Option<Cover>, NoAnswer> {
    let called = |song: &Value| song["title"].as_str().unwrap_or_default().trim().to_string();
    let same: Vec<Value> = songs_in(answer)?.into_iter().filter(|song| plain(&called(song)) == plain(title)).collect();
    // A remix or a live one says so, and is meant only if the title says it as well.
    let is_version = |song: &&Value| called(song).contains(['(', '[']) && !title.contains(['(', '[']);
    let (versions, own): (Vec<&Value>, Vec<&Value>) = same.iter().partition(is_version);
    let half_as_known = own.iter().map(|song| rank(song)).max().unwrap_or_default() / 2;
    let is_it = |song: &&&Value| {
        let as_long = !length.is_zero() && song["duration"].as_f64().is_some_and(|d| AS_LONG.contains(&(d - length.as_secs_f64())));
        as_long && rank(song) >= half_as_known.max(HARDLY_KNOWN)
    };
    let sure = own.iter().filter(is_it).max_by_key(|song| rank(song)).copied();
    let its_letters = || own.iter().filter(|song| called(song) == title.trim()).copied().collect::<Vec<_>>();
    let found = sure.or_else(|| best_known(if own.is_empty() { &versions } else { &own })).or_else(|| best_known(&its_letters()));
    Ok(found.and_then(picture).map(|address| Cover { address, is_sure: sure.is_some() }))
}

/// How well known a song is, up to a million.
fn rank(song: &Value) -> u64 {
    song["rank"].as_u64().unwrap_or_default()
}

/// The best known of these songs, if none of another artist comes near.
fn best_known<'a>(songs: &[&'a Value]) -> Option<&'a Value> {
    let best = songs.iter().max_by_key(|song| rank(song)).copied()?;
    let by = |song: &Value| plain(song["artist"]["name"].as_str().unwrap_or_default());
    let next = songs.iter().filter(|song| by(song) != by(best)).map(|song| rank(song)).max();
    next.is_none_or(|next| rank(best) >= next + HARDLY_KNOWN || rank(best) >= next * 2).then_some(best)
}

/// The cover of the first song in Deezer's answer that is this one, on the album named before any other.
fn cover_among(answer: &str, title: &str, artist: &str, album: &str) -> Found {
    let all = songs_in(answer)?;
    let (title, artist, album) = (plain(title), plain(artist), plain(album));
    let is_it = |song: &&Value| {
        let (other, by) = (plain(song["title"].as_str().unwrap_or_default()), plain(song["artist"]["name"].as_str().unwrap_or_default()));
        // Several artists may be named, and with a comma in the title it may not be known where that ends.
        let same_artist = !by.is_empty() && (artist.contains(&by) || by.contains(&artist));
        other == title && same_artist || format!("{other}{by}") == format!("{title}{artist}")
    };
    let songs: Vec<&Value> = all.iter().filter(is_it).collect();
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
    fn the_title_is_what_its_maker_calls_it_there() {
        let of = |title: &str| title_on_page(&format!(r#"<head><meta property="og:title" content="{title}"><meta name="x"></head>"#));
        assert_eq!(of("NBA: Live Games &amp; Scores - Apps on Google Play").as_deref(), Some("NBA: Live Games & Scores"));
        assert_eq!((of("Ben &amp;amp; Holly&#39;s - Apps on Google Play").as_deref(), of("Films").as_deref()), (Some("Ben &amp; Holly's"), Some("Films")));
        assert_eq!((of(" - Apps on Google Play"), title_on_page("<head></head>")), (None, None));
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
    fn a_music_video_is_known_by_its_song() {
        let of = |title: &str, artist: &str| readings(title, artist);
        let song = |title: &str, artist: &str| vec![(title.to_string(), artist.to_string())];
        for title in ["Oye Como Va", "Oye Como Va Official Video", "Oye Como Va - Official Music Video", "Santana - Oye Como Va", "SANTANA - Oye Como Va Official Video", "Oye Como Va \u{2022} Music video"] {
            assert_eq!(of(title, "Santana"), song("Oye Como Va", "Santana"), "{title}");
        }
        assert_eq!(of("Santana - Oye Como Va (Official Video)", "Santana, Tito Puente"), song("Oye Como Va (Official Video)", "Santana, Tito Puente"));
        assert_eq!((of("Oye Como Va", "Music video \u{2022} Santana"), of("Video", "Santana")), (song("Oye Como Va", "Santana"), song("Video", "Santana")));
        assert_eq!(of("Santana - Oye Como Va (Official Video)", ""), [song("Oye Como Va (Official Video)", "Santana"), song("Santana", "Oye Como Va (Official Video)")].concat(), "nobody says which is which");
        assert_eq!((of("Oye Como Va", ""), of("Oye Como Va", "Spotify"), of("", "Santana")), (vec![], vec![], vec![]), "rather none than a wrong one");
        // A song that is called after its artist, in another version. And one of theirs that only sounds like that.
        assert_eq!(of("Talk Talk - 1997 Remaster", "Talk Talk")[0], ("Talk Talk - 1997 Remaster".to_string(), "Talk Talk".to_string()));
        assert_eq!(of("Santana - Live Forever", "Santana")[1], ("Live Forever".to_string(), "Santana".to_string()));
        for title in ["Killer Queen - Remastered 2011", "Killer Queen - 2011", "Killer Queen - Single Version"] {
            assert_eq!(of(title, "Queen")[0].0, title, "whose name is only a part of the song's");
        }
        let talk = [("Talk Talk", "Talk Talk", "The Party's Over")];
        assert_eq!(found(&talk, "Talk Talk - 1997 Remaster", "Talk Talk", ""), Some(0));
        // One of a song's own name with a dash in it, and letters that are not as long in small ones.
        assert_eq!(of("Leaves - Live", "Young K"), song("Leaves - Live", "Young K"));
        assert_eq!(of("\u{0130}stanbul Official Video", "Santana"), song("\u{0130}stanbul Official Video", "Santana"));
    }

    #[test]
    fn spotify_says_whose_a_song_is_and_where_its_cover_is() {
        // As it answered for a video and for its artist in December 2026.
        let video = r#"{"html":"<iframe></iframe>","version":"1.0","provider_name":"Spotify","type":"video","title":"Oye Como Va","thumbnail_url":"https://image-cdn-ak.spotifycdn.com/image/ab67616d00001e02ddd5c55e72df037e1c5abf4a","thumbnail_width":300,"thumbnail_height":300}"#;
        let cover = said_by_spotify(video, "thumbnail_url").unwrap();
        assert!(is_cover_at_spotify(&cover));
        assert_eq!(large_at_spotify(&cover), "https://image-cdn-ak.spotifycdn.com/image/ab67616d0000b273ddd5c55e72df037e1c5abf4a");
        assert_eq!(said_by_spotify(r#"{"type":"rich","title":" Santana "}"#, "title").as_deref(), Some("Santana"));
        assert_eq!((said_by_spotify("<html>", "title"), said_by_spotify(r#"{"title":""}"#, "title"), said_by_spotify("{}", "title")), (None, None, None));
        let still = "https://image-cdn.spotifycdn.com/image/ab6742d3000053b7b8ab0f1debc64206dc89bdf9";
        assert_eq!((is_cover_at_spotify(still), large_at_spotify(still).as_str()), (false, still), "a still of a video");
        assert!(!is_cover_at_spotify("content://image/ab67616d00001e02") && !is_cover_at_spotify(""));
        for none in ["", "spotify:track:", "spotify:episode:6f4mUfjnJhgUP8L06ZlOhG", "spotify:track:a&b=c", "https://open.spotify.com/track/1"] {
            assert_eq!(at_spotify(none, none), Ok(AtSpotify::default()), "{none:?} is not asked for");
        }
    }

    #[test]
    fn a_name_is_compared_by_its_letters() {
        assert_eq!((plain("You're the Inspiration (2003 Remaster)"), plain("(What's the Story)")), ("youretheinspiration".to_string(), "whatsthestory".to_string()));
        assert_eq!((bare("Leaves (feat. Young K)"), bare("Björk [Live] - 2001")), ("Leaves".to_string(), "Björk".to_string()));
        assert_eq!((cover("", "Santana", "", Duration::ZERO), cover(" ", "", "", Duration::ZERO)), (Ok(None), Ok(None)), "there is nothing to look for");
        assert!(is_same_title("Sports car", "Sports Car (Official Video)") && !is_same_title("Sports car", "Sports") && !is_same_title("", ""));
    }

    /// What is found by the name alone, of songs with their artists, how well known they are, and their lengths.
    fn by_name(all: &[(&str, &str, u64, u64)], title: &str, seconds: f64) -> Option<(usize, bool)> {
        let song = |(at, (title, artist, rank, long)): (usize, &(&str, &str, u64, u64))| json!({ "title": title, "artist": { "name": artist }, "rank": rank, "duration": long, "album": { "title": "", "cover_big": format!("https://c.example/{at}.jpg") } });
        let answer = json!({ "data": all.iter().enumerate().map(song).collect::<Vec<_>>() }).to_string();
        let found = cover_by_name(&answer, title, Duration::from_secs_f64(seconds)).unwrap();
        found.map(|c| (c.address.trim_start_matches("https://c.example/").trim_end_matches(".jpg").parse().unwrap(), c.is_sure))
    }

    #[test]
    fn a_song_that_nobody_says_whose_it_is_goes_by_its_name_when_that_is_enough() {
        // As Deezer had them in December 2026.
        let housewife = [("Housewife", "Tate McRae", 998_000, 208), ("Housewife", "Tanlines", 652_000, 188), ("Housewife (Slowed)", "Somebody", 999_000, 246), ("Housewives", "Another", 999_999, 208)];
        assert_eq!(by_name(&housewife, "Housewife", 0.0), Some((0, false)), "by far the best known");
        assert_eq!((by_name(&housewife, "Housewife", 208.8), by_name(&housewife, "Housewife", 188.4), by_name(&housewife, "Housewife", 400.0)), (Some((0, true)), Some((1, true)), Some((0, false))), "it is as long; and a video is not");
        assert_eq!((by_name(&housewife, "Housewife", 246.0), by_name(&housewife, "Housewife (Slowed)", 246.0)), (Some((0, false)), Some((2, true))), "another version only if it says so");
        let hello = [("Hello", "No Limit", 991_000, 196), ("Hello", "Adele", 861_000, 295)];
        assert_eq!((by_name(&hello, "Hello", 0.0), by_name(&hello, "Hello", 295.5)), (None, Some((1, true))), "rather none than a wrong one");
        let creep = [("Creep", "Stone Temple Pilots", 635_000, 332), ("Creep", "Radiohead", 978_000, 238), ("Creep", "Macy Gray", 473_000, 258)];
        assert_eq!(by_name(&creep, "Creep", 258.6), Some((1, false)), "a stranger's that happens to be as long");
        assert_eq!(by_name(&[("Tidewater", "One", 100_000, 254), ("Tidewater", "Another", 90_000, 181)], "Tidewater", 254.4), None, "nor when nobody knows either");
        let stay = [("Stay", "Rihanna", 922_000, 241), ("STAY", "The Kid LAROI", 905_000, 140), ("Stay", "Zedd", 688_000, 210)];
        assert_eq!((by_name(&stay, "STAY", 0.0), by_name(&stay, "Stay", 0.0), by_name(&stay, "stay", 0.0)), (Some((1, false)), Some((0, false)), None), "by the way it is written");
        assert_eq!((by_name(&[("Mundo", "Somebody", 100, 0)], "Mundo", 0.0), by_name(&[], "Mundo", 0.0)), (Some((0, false)), None), "there is no other");
        assert_eq!(cover_by_name(r#"{"error":{"code":4}}"#, "Mundo", Duration::ZERO), Err(NoAnswer));
    }
}
