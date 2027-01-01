//! Pictures by name, from public pages that ask for no account: the icon its store shows of a TV app, with what it calls
//! it, the cover of a song that came without one, and the logo of a TV channel (`channels`). Nothing is sent but the name of the
//! app or the song, or the number Spotify has for that. Only `youtube` asks a TV, once its owner has linked it.
//! Each of these waits for the net, so they are called off the async threads, and give the address of the picture.

pub mod channels;
mod countries;
mod songs;
pub mod youtube;

pub use songs::Songs;

use serde_json::Value;
use std::io::Read;
use std::time::Duration;

const GOOGLE_PLAY: &str = "https://play.google.com/store/apps/details";
const APP_STORE: &str = "https://itunes.apple.com/lookup";
const DEEZER: &str = "https://api.deezer.com/search";
/// Apple's list of what it sells, for music videos, and the albums songs are on: https://performance-partners.apple.com/search-api
const APPLE: &str = "https://itunes.apple.com/search";
/// What Spotify has other pages show of its songs: https://developer.spotify.com/documentation/embeds/reference/oembed
const SPOTIFY: &str = "https://open.spotify.com/oembed";
/// The page of a song there, which says whose it is for whoever shows a link to it.
const SPOTIFYS_SONG: &str = "https://open.spotify.com/track";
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
    /// Whose song it is, where that was found out with it.
    pub artist: Option<String>,
}

/// What Spotify says of a song, or YouTube of a video.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// Where the cover of its album is, or its own picture.
    pub cover: Option<String>,
    /// Whose it is, or the first of them; the channel of a video.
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

/// The picture an app has on an Apple TV, by its bundle identifier there: its logo, mostly on a plain ground. `None` for one that is
/// not to be had for the Apple TV.
pub fn apple_tv_picture(bundle: &str) -> Found {
    let answer = read(&place("R3CUI_APP_STORE", APP_STORE), &[("bundleId", bundle), ("entity", "tvSoftware")])?;
    Ok(answer.and_then(|answer| tv_picture_in_answer(&answer)))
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
            return Ok(Some(Cover { address, is_sure: true, artist: None }));
        }
    }
    let title = without_video(title);
    if !by_whom(artist).is_empty() || plain(&title).is_empty() {
        return Ok(None);
    }
    let Some(songs) = read(&place("R3CUI_DEEZER", DEEZER), &[("q", &bare(&title)), ("limit", "100")])? else { return Ok(None) };
    // It may be the song's video, which is as long as that is and not as the song.
    let videos = if length.is_zero() { Ok(None) } else { read(&place("R3CUI_APPLE", APPLE), &[("term", &bare(&title)), ("entity", "musicVideo"), ("limit", "200")]) };
    let by = videos.as_ref().ok().and_then(Option::as_ref).map(|videos| makers_of_videos(videos, &title, length)).unwrap_or_default();
    let found = cover_by_name(&songs, &title, length, &by.all)?;
    if let Some(artist) = found.as_ref().and_then(|cover| cover.artist.as_deref()).or(by.only_one()) {
        // Deezer has the best known first, which may be on a collection of many artists.
        let words = format!("{artist} {}", bare(&title));
        let albums = read(&place("R3CUI_APPLE", APPLE), &[("term", &words), ("entity", "song"), ("limit", "25")]).ok().flatten();
        if let Some(address) = albums.and_then(|albums| cover_of_own_album(&albums, &title, artist)) {
            return Ok(Some(Cover { address, is_sure: true, artist: Some(artist.into()) }));
        }
    }
    // Apple may have been the one to say.
    if found.is_none() && videos.is_err() { Err(NoAnswer) } else { Ok(found) }
}

/// The cover, in Apple's answer, of the album a song came out on, before any collection it is on as well.
fn cover_of_own_album(answer: &str, title: &str, artist: &str) -> Option<String> {
    const COLLECTIONS: [&str; 7] = ["hits", "best of", "greatest", "collection", "live", "remixes", "karaoke"];
    let answer: Value = serde_json::from_str(answer).ok()?;
    let is_it = |song: &&Value| {
        let of = |name: &str| song[name].as_str().unwrap_or_default();
        // Named only where the album is by others than the song.
        let is_theirs = of("collectionArtistName").is_empty() || is_by(of("collectionArtistName"), artist);
        plain(of("trackName")) == plain(title) && is_by(of("artistName"), artist) && is_theirs && is_web(of("artworkUrl100"))
    };
    let is_collection = |song: &Value| {
        let album = song["collectionName"].as_str().unwrap_or_default().to_lowercase();
        COLLECTIONS.iter().any(|words| album.contains(words))
    };
    // Of equals the first.
    let song = answer["results"].as_array()?.iter().filter(is_it).min_by_key(|song| is_collection(song))?;
    Some(song["artworkUrl100"].as_str()?.replace("/100x100bb", "/600x600bb"))
}

/// A song by what Spotify itself calls it and its artist, `spotify:track:...` and `spotify:artist:...`, either of which may be
/// missing. So a song's video has the cover of the song, though the app has only a still of the video. Without the artist, the
/// song's own page tells whose it is.
pub fn at_spotify(song: &str, artist: &str) -> Result<Said, NoAnswer> {
    fn number<'a>(of: &'a str, kind: &str) -> Option<&'a str> {
        of.strip_prefix("spotify:")?.strip_prefix(kind)?.strip_prefix(':').filter(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_alphanumeric()))
    }
    let says = |of: &str, kind: &str, what: &str| {
        let answer = if number(of, kind).is_some() { read(&place("R3CUI_SPOTIFY", SPOTIFY), &[("url", of)])? } else { None };
        Ok(answer.and_then(|answer| said_by_spotify(&answer, what)))
    };
    let by = || match number(song, "track").filter(|_| artist.is_empty()) {
        Some(song) => Ok(read(&format!("{}/{song}", place("R3CUI_SPOTIFYS_SONG", SPOTIFYS_SONG)), &[])?.and_then(|page| artist_on_page(&page))),
        None => says(artist, "artist", "title"),
    };
    // Each is a question of its own, and somebody looks at the screen.
    let (cover, artist) = std::thread::scope(|both| {
        let artist = both.spawn(by);
        (says(song, "track", "thumbnail_url"), artist.join().unwrap_or(Err(NoAnswer)))
    });
    match (cover, artist) {
        (Err(NoAnswer), Err(NoAnswer)) => Err(NoAnswer),
        (cover, artist) => Ok(Said { cover: cover.ok().flatten().filter(|a| is_web(a)).map(|a| large_at_spotify(&a)), artist: artist.ok().flatten() }),
    }
}

fn artist_on_page(page: &str) -> Option<String> {
    in_plain(said_on_page(page, "music:musician_description")?)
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
    let named = |kind: &str| format!(r#"<meta {kind}="{name}" content=""#);
    let from = |named: String| page.find(&named).map(|at| at + named.len());
    page[from(named("property")).or_else(|| from(named("name")))?..].split('"').next()
}

/// What a page of Google Play names as its picture, at the size the remote shows it.
fn icon_on_page(page: &str) -> Option<String> {
    let address = said_on_page(page, "og:image")?;
    // What follows a `=` is the size.
    is_web(address).then(|| format!("{}=s256", address.split('=').next().unwrap_or(address)))
}

fn title_on_page(page: &str) -> Option<String> {
    in_plain(said_on_page(page, "og:title")?.trim_end_matches(" - Apps on Google Play"))
}

/// What a page says, without its codes; nothing where that is empty.
fn in_plain(said: &str) -> Option<String> {
    // The `&` last, or what it begins would be read twice.
    let plain = [("&#39;", "'"), ("&#x27;", "'"), ("&quot;", "\""), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")].iter().fold(said.to_string(), |t, (coded, is)| t.replace(coded, is));
    Some(plain.trim().to_string()).filter(|t| !t.is_empty())
}

fn icon_in_answer(answer: &str) -> Option<String> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    ["artworkUrl512", "artworkUrl100"].iter().find_map(|k| answer["results"][0][k].as_str()).filter(|a| is_web(a)).map(str::to_string)
}

/// The answer names a small square of it. The end of the address says how much is wanted, and of what kind.
fn tv_picture_in_answer(answer: &str) -> Option<String> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let square = answer["results"][0]["artworkUrl100"].as_str().filter(|a| is_web(a))?;
    Some(format!("{}/480x288bb.png", square.rsplit_once('/')?.0))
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

/// By how many seconds the length Apple has for a music video, to the thousandth of one, may be off from that in Spotify. Eleven
/// of eleven were found by it in December 2026, the farthest off by 0.11, and twenty of twenty with names that many share. Where
/// a length is told in whole seconds it says less.
const AS_LONG_A_VIDEO: f64 = 0.15;
const AS_LONG_A_VIDEO_IN_SECONDS: f64 = 0.6;

/// Among more videos of one name than this, a stranger's may well be as long by chance.
const FEW: usize = 12;

/// Whose the music videos are that are called like a song and as long as it.
#[derive(Debug, Default)]
struct Makers {
    all: Vec<String>,
    /// How many are called so, however long.
    called_so: usize,
}

impl Makers {
    /// The one whose it must be, though nothing else is known of them.
    fn only_one(&self) -> Option<&str> {
        let first = self.all.first()?;
        (self.called_so <= FEW && self.all.iter().all(|maker| is_by(maker, first))).then_some(first)
    }
}

/// Those in Apple's answer.
fn makers_of_videos(answer: &str, title: &str, length: Duration) -> Makers {
    let answer: Value = serde_json::from_str(answer).unwrap_or_default();
    let within = if length.subsec_millis() == 0 { AS_LONG_A_VIDEO_IN_SECONDS } else { AS_LONG_A_VIDEO };
    let called_so = answer["results"].as_array().into_iter().flatten().filter(|video| video["trackName"].as_str().is_some_and(|name| plain(name) == plain(title)));
    let mut makers = Makers::default();
    for video in called_so {
        makers.called_so += 1;
        let is_as_long = video["trackTimeMillis"].as_f64().is_some_and(|long| (long / 1000.0 - length.as_secs_f64()).abs() <= within);
        makers.all.extend(video["artistName"].as_str().filter(|_| is_as_long).map(str::to_string));
    }
    makers
}

/// The cover of the song that goes by this name, when it can only be that one. It is sure when it is by one of those whose video
/// is as long, `makers`, or when it is as long itself and well known. Else it is by far the best known of all that are called so.
/// Several share many a name, and rather none than a wrong one.
fn cover_by_name(answer: &str, title: &str, length: Duration, makers: &[String]) -> Result<Option<Cover>, NoAnswer> {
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
    let whose = |song: &Value| song["artist"]["name"].as_str().unwrap_or_default().to_string();
    let of_the_video = own.iter().chain(&versions).filter(|song| makers.iter().any(|maker| is_by(&whose(song), maker))).max_by_key(|song| rank(song)).copied();
    let sure = match (of_the_video, own.iter().filter(is_it).max_by_key(|song| rank(song)).copied()) {
        // A length to the hundredth of a second says more than one to the second, but not that hardly anybody is meant.
        (Some(video), Some(song)) if rank(song) > rank(video) * 2 => Some(song),
        (video, song) => video.or(song),
    };
    let its_letters = || own.iter().filter(|song| called(song) == title.trim()).copied().collect::<Vec<_>>();
    let found = sure.or_else(|| best_known(if own.is_empty() { &versions } else { &own })).or_else(|| best_known(&its_letters()));
    Ok(found.and_then(|song| Some(Cover { address: picture(song)?, is_sure: sure.is_some(), artist: sure.map(whose).filter(|name| !name.is_empty()) })))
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

    #[test]
    fn the_picture_for_the_apple_tv_is_asked_for_in_its_whole_width() {
        let answer = r#"{"resultCount":1,"results":[{"artworkUrl60":"https://a.example/x/App_Icon-marketing.lsr/60x60bb.jpg","artworkUrl100":"https://a.example/x/App_Icon-marketing.lsr/100x100bb.jpg"}]}"#;
        assert_eq!(tv_picture_in_answer(answer).as_deref(), Some("https://a.example/x/App_Icon-marketing.lsr/480x288bb.png"));
        assert_eq!((tv_picture_in_answer(r#"{"resultCount":0,"results":[]}"#), tv_picture_in_answer("<html>")), (None, None));
    }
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

    /// Music videos as Apple lists them.
    fn videos(all: &[(&str, &str, u64)]) -> String {
        json!({ "results": all.iter().map(|(title, artist, millis)| json!({ "trackName": title, "artistName": artist, "trackTimeMillis": millis })).collect::<Vec<_>>() }).to_string()
    }

    #[test]
    fn a_video_is_known_by_its_name_and_how_long_it_is() {
        // As Apple had them in December 2026, with the lengths Spotify's app told for them.
        let secret = videos(&[("Dirty Little Secret", "The All-American Rejects", 193_432), ("dirty little secret", "Artemas", 183_142), ("Dirty Little Secret", "The All-American Rejects", 197_102), ("DIRTY LITTLE SECRET (Lyric Video)", "Nessa Barrett", 216_892), ("Another", "Somebody", 193_422)]);
        let by = |answer: &str, title: &str, millis: u64| makers_of_videos(answer, title, Duration::from_millis(millis)).all;
        assert_eq!(by(&secret, "Dirty Little Secret", 193_422), ["The All-American Rejects"]);
        assert_eq!(makers_of_videos(&secret, "Dirty Little Secret", Duration::from_millis(193_422)).called_so, 4);
        assert_eq!((by(&secret, "Dirty Little Secret", 193_700), by(&secret, "Dirty Little Secret", 194_000)), (vec![], vec!["The All-American Rejects".to_string()]), "in whole seconds it may be off by more");
        assert_eq!((by("<html>", "Another", 193_422), by("{}", "Another", 193_422)), (Vec::<String>::new(), Vec::new()));
        // Only of a name that few have can it be said by that alone.
        let of = |n: usize| Makers { all: vec!["Somebody".into(), "Somebody & Another".into()], called_so: n };
        assert_eq!((of(3).only_one(), of(FEW + 1).only_one(), Makers::default().only_one()), (Some("Somebody"), None, None));
        assert_eq!(Makers { all: vec!["Somebody".into(), "Another".into()], called_so: 2 }.only_one(), None);
    }

    #[test]
    fn a_video_has_the_cover_of_the_song_by_whom_it_is() {
        let song = |(at, (artist, rank, long)): (usize, &(&str, u64, u64))| json!({ "title": "Stay", "artist": { "name": artist }, "rank": rank, "duration": long, "album": { "title": "", "cover_big": format!("https://c.example/{at}.jpg") } });
        let answer = |all: &[(&str, u64, u64)]| json!({ "data": all.iter().enumerate().map(song).collect::<Vec<_>>() }).to_string();
        let stay = answer(&[("Rihanna", 922_000, 241), ("The Kid LAROI", 905_000, 142), ("Zedd", 688_000, 210), ("Hardly Anybody", 50_000, 249)]);
        let found = |seconds: f64, makers: &[&str]| {
            let makers: Vec<String> = makers.iter().map(|m| m.to_string()).collect();
            cover_by_name(&stay, "Stay", Duration::from_secs_f64(seconds), &makers).unwrap().map(|c| (c.artist, c.is_sure))
        };
        let sure = |artist: &str| Some((Some(artist.to_string()), true));
        assert_eq!((found(249.3, &[]), found(249.3, &["Rihanna & Mikky Ekko"])), (None, sure("Rihanna")));
        assert_eq!((found(210.4, &["Hardly Anybody"]), found(210.4, &[])), (sure("Zedd"), sure("Zedd")), "the song itself, and somebody's video that happens to be as long");
        assert_eq!((found(142.3, &["Rihanna"]), found(249.3, &["Nobody There"])), (sure("Rihanna"), None));
    }

    #[test]
    fn a_song_has_the_cover_of_its_own_album_before_that_of_a_collection() {
        let song = |(at, (title, artist, album, by)): (usize, &(&str, &str, &str, &str))| json!({ "trackName": title, "artistName": artist, "collectionName": album, "collectionArtistName": by, "artworkUrl100": format!("https://a.example/{at}/100x100bb.jpg") });
        let of = |all: &[(&str, &str, &str, &str)]| cover_of_own_album(&json!({ "results": all.iter().enumerate().map(song).collect::<Vec<_>>() }).to_string(), "Oye Como Va", "Santana");
        let many = ("Oye Como Va", "Santana", "Summer", "Various Artists");
        let (hits, own) = (("Oye Como Va", "Santana", "Santana's Greatest Hits", ""), ("Oye Como Va (Remastered)", "Santana", "Abraxas", ""));
        assert_eq!(of(&[many, hits, ("Oye Como Va", "Tito Puente", "El Rey", ""), own]).as_deref(), Some("https://a.example/3/600x600bb.jpg"));
        assert_eq!((of(&[many, hits]).as_deref(), of(&[many]), of(&[])), (Some("https://a.example/1/600x600bb.jpg"), None, None));
        assert_eq!(cover_of_own_album("<html>", "Oye Como Va", "Santana"), None);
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
        let page = |by: &str| format!(r#"<meta property="og:title" content="Song"/><meta name="music:musician" content="https://open.spotify.com/artist/7m"/><meta name="music:musician_description" content="{by}"/>"#);
        assert_eq!((artist_on_page(&page("Guns N&#x27; Roses")).as_deref(), artist_on_page(&page("Simon &amp; Garfunkel")).as_deref()), (Some("Guns N' Roses"), Some("Simon & Garfunkel")));
        assert_eq!((artist_on_page(&page("")), artist_on_page("<html></html>")), (None, None));
        let still = "https://image-cdn.spotifycdn.com/image/ab6742d3000053b7b8ab0f1debc64206dc89bdf9";
        assert_eq!((is_cover_at_spotify(still), large_at_spotify(still).as_str()), (false, still), "a still of a video");
        assert!(!is_cover_at_spotify("content://image/ab67616d00001e02") && !is_cover_at_spotify(""));
        for none in ["", "spotify:track:", "spotify:episode:6f4mUfjnJhgUP8L06ZlOhG", "spotify:track:a&b=c", "https://open.spotify.com/track/1"] {
            assert_eq!(at_spotify(none, none), Ok(Said::default()), "{none:?} is not asked for");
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
        let found = cover_by_name(&answer, title, Duration::from_secs_f64(seconds), &[]).unwrap();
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
        assert_eq!(cover_by_name(r#"{"error":{"code":4}}"#, "Mundo", Duration::ZERO, &[]), Err(NoAnswer));
    }
}
