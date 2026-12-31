//! The logos of TV channels, by the channels' names, from tv-logos (https://github.com/tv-logo/tv-logos): a folder of pictures for
//! each country, with a page that lists them. That page is asked for, and the pictures that are shown. The list of channels
//! somebody has is not sent anywhere.

use crate::countries::{of_code, of_zone, Country, COUNTRIES};
#[cfg(not(feature = "testing"))]
use crate::place;
use crate::{read, NoAnswer};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

#[cfg(not(feature = "testing"))]
const TV_LOGOS: &str = "https://raw.githubusercontent.com/tv-logo/tv-logos/main/countries";
const LISTED: &str = "0_all_logos_mosaic.md";
/// Logos are added now and then: a list this old is read again.
const OLD: Duration = Duration::from_secs(24 * 3600);
/// So many are asked for at a time.
const AT_ONCE: usize = 8;
const ASK_AGAIN: Duration = Duration::from_secs(20);
const ASK_AGAIN_AT_MOST: Duration = Duration::from_secs(900);

/// The countries there are logos of, by the names they are set by.
pub fn countries() -> impl Iterator<Item = &'static str> {
    COUNTRIES.iter().map(|c| c.name)
}

/// Where the remote is, by its clock: the country of channels that do not say theirs, where none is set.
static HOME: LazyLock<watch::Sender<Option<&'static str>>> = LazyLock::new(|| watch::channel(None).0);

/// Tells what time the remote keeps, `Asia/Manila`.
pub fn at_home_in(zone: &str) {
    let name = of_zone(zone).map(|c| c.name);
    HOME.send_if_modified(|home| std::mem::replace(home, name) != name);
}

/// A channel's logo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logo {
    pub address: String,
    /// Where else it is, if that leads nowhere.
    pub or: String,
    /// It is this channel's. Otherwise it is that of the one it is called after: HBO's for "HBO 9".
    pub is_own: bool,
}

/// The logos of these channels, as far as there are any, and whether all that may have some have answered. A channel is looked for
/// in the country its name begins with, "US: HBO", or else in the one that is set, then around that, then among those seen
/// everywhere. This waits for the net.
pub fn logos(names: &[String], country: Option<&str>) -> (Vec<Option<Logo>>, bool) {
    let mut folders: Vec<&'static str> = names.iter().flat_map(|name| readings(name, country)).flat_map(|(country, _)| country.folders()).collect();
    folders.sort_unstable();
    folders.dedup();
    // Several side by side, as each may take seconds to come.
    let some = |folders: &[&'static str]| -> Vec<_> {
        std::thread::scope(|all| {
            let asked: Vec<_> = folders.iter().map(|folder| (*folder, all.spawn(|| list(folder)))).collect();
            asked.into_iter().map(|(folder, list)| (folder, list.join().unwrap_or(Err(NoAnswer)))).collect()
        })
    };
    let lists: HashMap<_, _> = folders.chunks(AT_ONCE).flat_map(some).collect();
    let mut is_all = true;
    let mut found = |name: &String| logo(name, country, |folder| lists.get(folder).cloned().unwrap_or(Err(NoAnswer))).unwrap_or_else(|NoAnswer| {
        is_all = false;
        None
    });
    (names.iter().map(&mut found).collect(), is_all)
}

/// Looks for logos as long as it is kept.
pub struct Search(tokio::task::AbortHandle);

impl Drop for Search {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Finds the logos of these channels and gives them to `tell`: those that are there, the others once the net answers, and all anew
/// when the remote turns out to be elsewhere, where no country is set.
pub fn search(names: Vec<String>, country: Option<String>, mut tell: impl FnMut(Vec<Option<Logo>>) + Send + 'static) -> Search {
    let task = tokio::spawn(async move {
        let (names, mut home) = (Arc::new(names), HOME.subscribe());
        let (mut told, mut wait) = (None, ASK_AGAIN);
        loop {
            let (all, of) = (names.clone(), country.clone().or_else(|| home.borrow_and_update().map(str::to_string)));
            // It fails only as the app ends.
            let Ok((found, is_all)) = tokio::task::spawn_blocking(move || logos(&all, of.as_deref())).await else { return };
            if told.as_ref() != Some(&found) {
                tell(found.clone());
                told = Some(found);
            }
            let is_settled = country.is_some();
            if is_settled && is_all {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(wait), if !is_all => wait = (wait * 2).min(ASK_AGAIN_AT_MOST),
                Ok(()) = home.changed(), if !is_settled => wait = ASK_AGAIN,
                else => return,
            }
        }
    });
    Search(task.abort_handle())
}

fn logo(name: &str, set: Option<&str>, list: impl Fn(&'static str) -> Result<Arc<List>, NoAnswer>) -> Result<Option<Logo>, NoAnswer> {
    let readings: Vec<_> = readings(name, set).into_iter().map(|(country, name)| (country, words(name))).collect();
    for (country, name) in &readings {
        for folder in country.folders() {
            if let Some(address) = list(folder)?.own(name, folder == country.folder) {
                return Ok(Some(Logo { or: elsewhere(&address), address, is_own: true }));
            }
        }
    }
    // The last one has the most taken off that is no name.
    for (country, name) in readings.iter().rev() {
        if let Some(address) = list(country.folder)?.called_after(name, country) {
            return Ok(Some(Logo { or: elsewhere(&address), address, is_own: false }));
        }
    }
    Ok(None)
}

/// Where a second copy of the logo at this address is.
fn elsewhere(address: &str) -> String {
    COPIES.iter().find(|(of, _)| *of == address).map_or_else(String::new, |(_, copy)| copy.to_string())
}

/// The country of this name, or that has this folder.
fn named(name: &str) -> Option<&'static Country> {
    COUNTRIES.iter().find(|c| c.name.eq_ignore_ascii_case(name) || c.folder == name)
}

/// What a name may mean: a channel of a country each, the likeliest first.
fn readings<'a>(name: &'a str, set: Option<&str>) -> Vec<(&'static Country, &'a str)> {
    // What is around a name, but not the `&` that some begin with.
    let trimmed = |name: &'a str| name.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '&');
    let (name, set) = (trimmed(name), set.and_then(named));
    let parts = cut(name).map(|(before, after)| (before, trimmed(after))).filter(|(_, after)| after.contains(char::is_alphanumeric));
    if let Some((country, name)) = parts.and_then(|(before, after)| Some((COUNTRIES.iter().find(|c| c.is_said_by(before))?, after))) {
        return vec![(country, name)];
    }
    let whole = set.map(|set| (set, name));
    // "EXYU: HRT 1", "SPORTS| ESPN": what stands before it says nothing of a country.
    let after = parts.filter(|(before, _)| before.len() <= 12).and_then(|(_, after)| Some((set?, after)));
    // "USA CNN": the country without anything between.
    let bare = name.split_once(' ').and_then(|(first, rest)| Some((of_code(first)?, trimmed(rest)))).filter(|(_, rest)| rest.starts_with(char::is_alphabetic));
    [whole, after, bare].into_iter().flatten().collect()
}

/// A name before and after the first thing that may set its country apart: "US: HBO", "UK| Sky News", "PH - GMA", "US) HBO".
fn cut(name: &str) -> Option<(&str, &str)> {
    const BETWEEN: &[char] = &[':', '|', ']', ')', '\u{2022}', '\u{2502}', '\u{2503}', '\u{258C}', '\u{258E}', '\u{25B6}', '\u{25BA}', '\u{25CF}', '\u{2605}', '\u{2606}', '\u{2726}', '\u{00BB}'];
    let at = [name.find(BETWEEN), name.find(" - ")].into_iter().flatten().min()?;
    Some(name.split_at(at))
}

/// How sharp a channel is: not what it is called.
const SHARP: &[&str] = &["hd", "fhd", "uhd", "sd", "4k", "8k", "hevc", "h264", "h265", "1080p", "1080", "720p", "720", "50fps", "60fps"];
/// Which of several copies it is, unless it is called so.
const OF_A_COPY: &[&str] = &["raw", "vip", "backup", "hq", "lq"];
/// Which part of a country it is sent to.
const OF_A_FEED: &[&str] = &["east", "west", "eastern", "western", "pacific", "mountain", "feed"];
/// What is said of a channel or left out as one likes.
const NO_NAME: &[&str] = &["tv", "television", "channel", "network", "the"];
/// Words that many a channel begins with, and that say nothing by themselves.
const ANYBODYS: &[&str] = &[
    "action", "all", "american", "and", "baby", "best", "cars", "cinema", "classic", "comedy", "country", "crime", "dog", "drama", "family", "film", "first", "food", "free", "game", "get", "gold", "good", "great", "home", "key", "kids", "life",
    "live", "me", "movie", "movies", "music", "news", "planet", "prime", "real", "smile", "sport", "sports", "star", "super", "true", "travel", "up", "we", "world", "yes",
];
/// Channels that lists call otherwise than the collection does, by their words written together.
const ALSO: &[(&str, &str)] = &[
    ("ahc", "americanheroeschannel"),
    ("cspan", "cspan1"),
    ("e", "eentertainment"),
    ("fs1", "foxsports1"),
    ("fs2", "foxsports2"),
    ("golf", "nbcgolf"),
    ("gsn", "gameshownetwork"),
    ("handi", "heroesandicons"),
    ("indieplex", "plexindieplex"),
    ("moviemax", "cinemaxmoviemax"),
    ("outermax", "cinemaxoutermax"),
    ("own", "oprahwinfreynetwork"),
    ("retroplex", "plexretroplex"),
    ("thrillermax", "cinemaxthrillermax"),
    ("tmc", "themoviechannel"),
    ("tmcxtra", "themoviechannelxtra"),
    ("lmn", "lifetimemovienetwork"),
    ("fxm", "fxmmoviechannel"),
    ("fxmovie", "fxmmoviechannel"),
    ("espnnews", "espnews"),
    ("natgeo", "nationalgeographic"),
    ("natgeowild", "nationalgeographicwild"),
    ("nationalgeographicwild", "natgeowild"),
    ("id", "investigationdiscovery"),
    // In the United Kingdom.
    ("cbbc", "bbccbbc"),
    ("cbeebies", "bbccbeebies"),
    ("more4", "4more"),
    ("idinvestigationdiscovery", "investigationdiscovery"),
    // In Spain.
    ("la1", "tve1"),
    ("la2", "tve2"),
];
/// Channels the collection has no logo of, with the folder it would be in and where there is one. As soon as it has one that
/// goes before.
const MORE: &[(&str, &str, &str)] = &[
    ("philippines", "Bilyonaryo", BILYONARYO),
    ("philippines", "Bilyonaryo News Channel", BILYONARYO),
    ("philippines", "Congress TV", "https://i.imgur.com/0wJdri5.png"),
    ("philippines", "PRTV Prime", "https://upload.wikimedia.org/wikipedia/commons/1/12/PRTV-PrimeMedia.png"),
    ("philippines", "PRTV Prime Media", "https://upload.wikimedia.org/wikipedia/commons/1/12/PRTV-PrimeMedia.png"),
];
const BILYONARYO: &str = "https://upload.wikimedia.org/wikipedia/commons/c/ce/BilyonaryoNewsChannel_Logo_-_Black_%282024%29.png";
/// Second copies of some of those.
const COPIES: &[(&str, &str)] = &[(BILYONARYO, "https://i.imgur.com/iTH9Z0j.png")];
/// How far off those are: before what is only called alike, and after anything of the name itself.
const FROM_ELSEWHERE: usize = 100;
/// How a logo differs from the plain one of its channel, the ones to rather have first.
const OF_A_LOGO: &[&str] = &["hd", "uhd", "4k", "alt", "flat", "color", "white", "square", "hz", "icon", "framed", "logo", "light"];
/// Folders of logos that are only to be had where there is no other.
const LAST: &[&str] = &["obsolete/", "old/", "screen-bug/", "custom/", "other/"];
/// How far off those are.
const AT_LAST: usize = 1000;

/// A name's words, as they are compared: small, in plain letters, with numbers as digits.
fn words(name: &str) -> Vec<String> {
    let as_digits = |w: String| NUMBERS.iter().find(|(n, _)| *n == w).map_or(w, |(_, digits)| (*digits).into());
    words_as_written(name).into_iter().map(as_digits).collect()
}

fn words_as_written(name: &str) -> Vec<String> {
    let mut plain = String::with_capacity(name.len());
    for c in name.chars().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '0'..='9' => plain.push(c),
            '\'' | '\u{2019}' => {}
            '&' => plain.push_str(" and "),
            '+' => plain.push_str(" plus "),
            // Small raised letters, as some lists write HD with.
            '\u{02B0}'..='\u{036F}' | '\u{1D00}'..='\u{1DBF}' | '\u{2070}'..='\u{209F}' | '\u{00B2}' | '\u{00B3}' | '\u{00B9}' => plain.push(' '),
            c => match UNACCENTED.iter().find(|(accented, _)| accented.contains(c)) {
                Some((_, letters)) => plain.push_str(letters),
                None if c.is_alphanumeric() => plain.push(c),
                None => plain.push(' '),
            },
        }
    }
    plain.split_whitespace().map(|w| if w == "junior" { "jr".into() } else { w.into() }).collect()
}

/// As the names of channels have them: BBC One, RTL Zwei, ProSieben, RTS Deux, RTL II.
const NUMBERS: &[(&str, &str)] = &[
    ("one", "1"), ("two", "2"), ("three", "3"), ("four", "4"), ("five", "5"), ("six", "6"), ("seven", "7"), ("eight", "8"), ("nine", "9"), ("ten", "10"), ("eins", "1"), ("zwei", "2"), ("drei", "3"), ("sieben", "7"), ("un", "1"), ("deux", "2"),
    ("ii", "2"), ("iii", "3"),
];
const UNACCENTED: &[(&str, &str)] = &[
    ("àáâãäåāăą", "a"), ("çćč", "c"), ("ďđð", "d"), ("èéêëēėęě", "e"), ("ğ", "g"), ("ìíîïīįı", "i"), ("łľĺ", "l"), ("ñńň", "n"), ("òóôõöøōő", "o"), ("ŕř", "r"), ("śšşș", "s"), ("ťţț", "t"),
    ("ùúûüūůű", "u"), ("ýÿ", "y"), ("źżž", "z"), ("ß", "ss"), ("æ", "ae"), ("œ", "oe"),
];

fn without(words: &[String], these: &[&str]) -> Vec<String> {
    words.iter().filter(|w| !these.contains(&w.as_str())).cloned().collect()
}

/// The logos of one folder, by the names of their channels, written together: "tv5" is "TV 5" as well.
#[derive(Debug, Default)]
struct List {
    named: HashMap<String, Entry>,
    /// Without the words that may be left out, the plainest first.
    loosely: HashMap<String, Vec<Entry>>,
    /// Those of stations, with the words that have to be in a name: "abc", "wabc".
    stations: Vec<(Vec<String>, String)>,
}

/// Where a logo is, and how far it is from the plain one.
#[derive(Debug, Clone)]
struct Entry {
    address: String,
    off: usize,
    kind: Kind,
}

/// Which of the words that may be left out say what a channel is. YES TV is not the YES Network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kind(u8);

impl Kind {
    fn of(words: &[String]) -> Self {
        let has = |any: &[&str]| words.iter().any(|w| any.contains(&w.as_str()));
        Self(u8::from(has(&["tv", "television"])) | u8::from(has(&["channel"])) << 1 | u8::from(has(&["network"])) << 2)
    }

    fn may_be(self, other: Self) -> bool {
        self.0 == 0 || other.0 == 0 || self.0 & other.0 != 0
    }
}

impl List {
    /// The logos of a folder, from its page and from elsewhere.
    fn of(folder: &str, page: &str, at: &str) -> Self {
        let mut list = Self::read(page, at);
        MORE.iter().filter(|(of, ..)| *of == folder).for_each(|(_, name, address)| list.put(&words(name), address, FROM_ELSEWHERE));
        list
    }

    /// Reads the page: "[gma]:gma-ph.png", or "[wink]:us-local/wink-us.png".
    fn read(page: &str, at: &str) -> Self {
        let mut list = Self::default();
        for path in page.lines().filter_map(|line| line.strip_prefix('[')?.split_once("]:")?.1.split_whitespace().next()) {
            let Some(file) = path.strip_suffix(".png").filter(|p| !p.starts_with("..")).map(|p| p.rsplit('/').next().unwrap_or(p)) else { continue };
            // The country's code comes last.
            let name = file.rsplit_once(['-', '_']).map_or(file, |(name, _)| name);
            let all = words(name);
            let address = format!("{at}/{}", in_an_address(path));
            let last = if LAST.iter().any(|folder| path.contains(folder)) { AT_LAST } else { 0 };
            let off = last + all.iter().filter_map(|w| OF_A_LOGO.iter().position(|o| o == w)).map(|n| n + 3).sum::<usize>();
            // With its numbers as they are written goes before: one may be called "Esports1", and another "Esports One".
            let written = words_as_written(name);
            let with_digits = usize::from(written != all);
            let plain = without(&all, OF_A_LOGO);
            list.put(&written, &address, last);
            list.put(&all, &address, last + with_digits);
            list.put(&without(&written, OF_A_LOGO), &address, off);
            list.put(&plain, &address, off + with_digits);
            let is_call_sign = |w: &String| w.len() == 4 && w.starts_with(['k', 'w']) && w.chars().all(|c| c.is_ascii_alphabetic());
            if path.starts_with("us-local/") && plain.iter().any(is_call_sign) {
                list.stations.push((plain.into_iter().filter(|w| w.chars().any(char::is_alphabetic)).collect(), address));
            }
        }
        list
    }

    fn put(&mut self, words: &[String], address: &str, off: usize) {
        // Without its "light", Light TV would be what every TV is.
        if off > 0 && without(words, NO_NAME).is_empty() {
            return;
        }
        let (name, kind) = (words.concat(), Kind::of(words));
        let entry = |off| Entry { address: address.into(), off, kind };
        if !name.is_empty() && self.named.get(&name).is_none_or(|had| had.off > off) {
            self.named.insert(name, entry(off));
        }
        let loosely = without(words, NO_NAME).concat();
        if !loosely.is_empty() {
            let all = self.loosely.entry(loosely).or_default();
            all.insert(all.partition_point(|e| e.off <= off + 1), entry(off + 1));
        }
    }

    /// The logo of what is called so, by all of the words or by those that count, and no farther off than `most`. `at_home` it may
    /// also be said to be a channel where the logo says network.
    fn exactly(&self, name: &[String], at_home: bool, most: usize) -> Option<String> {
        let (loosely, kind) = (without(name, NO_NAME).concat(), Kind::of(name));
        let by_name = |name: &str| self.named.get(name).filter(|e| e.off <= most);
        let by_most = || {
            let all = self.loosely.get(&loosely)?;
            all.iter().find(|e| e.kind.may_be(kind) && e.off <= most).or_else(|| all.iter().find(|e| at_home && e.off < AT_LAST))
        };
        let also = || ALSO.iter().filter(|(called, _)| *called == loosely).find_map(|(_, is)| by_name(is));
        by_name(&name.concat()).or_else(by_most).or_else(also).map(|e| e.address.clone())
    }

    /// The logo of the channel of this name.
    fn own(&self, name: &[String], at_home: bool) -> Option<String> {
        let sharp = without(name, SHARP);
        let one = without(&sharp, OF_A_COPY);
        let fed = without(&one, OF_A_FEED);
        let found = [&sharp, name, &one, &fed].into_iter().find_map(|name| self.exactly(name, at_home, usize::MAX));
        found.or_else(|| self.stations.iter().find(|(station, _)| station.iter().all(|w| name.contains(w))).map(|(_, address)| address.clone()))
    }

    /// The logo of the one it is called after: "HBO 9", "Fox Sports Midwest", "GMA7".
    fn called_after(&self, name: &[String], country: &Country) -> Option<String> {
        let mut name = without(&without(name, SHARP), OF_A_COPY);
        while let Some(last) = name.pop() {
            let letters = last.trim_end_matches(|c: char| c.is_ascii_digit());
            if !letters.is_empty() && letters != last {
                name.push(letters.into());
            }
            let is_a_name = match &without(&name, NO_NAME)[..] {
                [] => false,
                // One word may stand for anything, or for the country: "USA CNN" is not called after USA Network.
                [word] if name.len() == 1 => word.len() > 1 && !word.starts_with(|c: char| c.is_ascii_digit()) && !ANYBODYS.contains(&word.as_str()) && !country.is_said_by(word),
                [word] => !word.starts_with(|c: char| c.is_ascii_digit()) && (self.named.contains_key(&name.concat()) || !ANYBODYS.contains(&word.as_str())),
                _ => true,
            };
            if let Some(address) = self.exactly(&name, false, AT_LAST - 1).filter(|_| is_a_name) {
                return Some(address);
            }
        }
        None
    }
}

/// A path as an address has it.
fn in_an_address(path: &str) -> String {
    path.bytes().map(|b| if b.is_ascii_graphic() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Where the collection has the logo at this place, "international/netflix-int.png": there are some of TV apps among them.
pub fn at(place: &str) -> String {
    format!("{}/{place}", collection())
}

/// Where the collection is.
fn collection() -> String {
    #[cfg(feature = "testing")]
    return testing::COLLECTION.get().cloned().unwrap_or_else(|| "http://127.0.0.1:9".into());
    #[cfg(not(feature = "testing"))]
    place("R3CUI_TV_LOGOS", TV_LOGOS)
}

/// For the tests of what builds on this: with it, nothing is asked of the net.
#[cfg(feature = "testing")]
pub mod testing {
    /// Where a stand-in for the collection is.
    pub static COLLECTION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
}

/// The logos in a folder, read anew once a day.
fn list(folder: &'static str) -> Result<Arc<List>, NoAnswer> {
    type Read = Arc<Mutex<Option<(Instant, Arc<List>)>>>;
    static LISTS: LazyLock<Mutex<HashMap<&'static str, Read>>> = LazyLock::new(Mutex::default);
    let own = LISTS.lock().unwrap_or_else(|e| e.into_inner()).entry(folder).or_default().clone();
    // Held while it is read, so that nobody else asks for the same.
    let mut had = own.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, list)) = had.as_ref().filter(|(at, _)| at.elapsed() < OLD) {
        return Ok(list.clone());
    }
    let at = format!("{}/{folder}", collection());
    let list = match (read(&format!("{at}/{LISTED}"), &[]), had.take()) {
        (Ok(page), _) => Arc::new(List::of(folder, &page.unwrap_or_default(), &at)),
        // The one from before still does.
        (Err(NoAnswer), Some((_, list))) => list,
        (Err(NoAnswer), None) => return Err(NoAnswer),
    };
    *had = Some((Instant::now(), list.clone()));
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::countries::EVERYWHERE;

    const HOME: &str = "# Philippines

| ![a2z] | ![space] |

[a2z]:a2z-ph.png
[gma]:gma-ph.png
[ibc]:ibc-ph.png
[inc-tv]:inc-tv-ph.png
[kapamilya-channel]:kapamilya-channel-ph.png
[light-tv]:light-tv-ph.png
[one-sports]:one-sports-ph.png
[tv5]:tv5-ph.png

[space]:../../misc/space-1500.png \"Space\"
";
    const STATES: &str = "[abc]:abc-us.png
[abc-7-wabc]:us-local/abc-7-wabc-us.png
[travel-channel]:travel-channel-us.png
[comedy-central]:comedy-central-us.png
[comedy-tv]:comedy-tv-us.png
[fox-sports-1]:fox-sports-1-us.png
[home]:home-us.png
[usa]:usa-us.png
[yes-network]:yes-network-us.png
[cnn-hd]:hd/cnn-hd-us.png
[cnn]:cnn-us.png
[disney-jr]:disney-jr-us.png
[fox-sports]:fox-sports-us.png
[hbo-hz]:hbo-hz-us.png
[hbo]:hbo-us.png
[espnews]:espnews-us.png
[mgm-plus]:mgm-plus-us.png
[msnbc-hz]:msnbc-hz-us.png
[msnbc-alt]:msnbc-alt-us.png
[star]:star-us.png
[wwe-raw]:wwe-raw-us.png
[wwe]:wwe-us.png
";
    const ALL: &str = "[bbc-world-news]:bbc-world-news-int.png\n[gma]:gma-int.png\n[bein-16]:beinsports/old/bein-sports-16_int.png\n[bein]:beinsports/bein-sports-int.png\n";
    const GERMANY: &str = "[rtl]:rtl-de.png\n[rtl-zwei]:rtl-zwei-de.png\n[pro-sieben]:pro-sieben-de.png\n[kabel-eins-doku]:kabel-eins-doku-de.png\n";
    const EMIRATES: &str = "[mbc-1]:mbc-1-ae.png\n";
    const INDIA: &str = "[and-pictures]:and-pictures-in.png\n";
    const KINGDOM: &str = "[bbc-one]:bbc-one-uk.png\n[gb-news]:gb-news-uk.png\n[sony-channel]:obsolete/sony-channel-uk.png\n";
    const TURKEY: &str = "[trt-gen\u{e7}]:trt-gen\u{e7}-tr.png\n";

    fn pages(folder: &'static str) -> Result<Arc<List>, NoAnswer> {
        let page = match folder {
            "philippines" => HOME,
            "united-states" => STATES,
            EVERYWHERE => ALL,
            "turkey" => TURKEY,
            "germany" => GERMANY,
            "united-arab-emirates" => EMIRATES,
            "india" => INDIA,
            "united-kingdom" => KINGDOM,
            "france" => return Err(NoAnswer),
            _ => "",
        };
        Ok(Arc::new(List::of(folder, page, folder)))
    }

    /// With a `?` for one that is only called after the logo's own channel.
    fn found(name: &str, country: Option<&str>) -> String {
        logo(name, country, pages).unwrap().map_or_else(String::new, |l| l.address + if l.is_own { "" } else { "?" })
    }

    #[test]
    fn channels_have_the_logo_of_their_name() {
        for (name, logo) in [
            ("TV5", "philippines/tv5-ph.png"),
            ("TV 5 HD", "philippines/tv5-ph.png"),
            ("One Sports", "philippines/one-sports-ph.png"),
            ("A2Z 11", "philippines/a2z-ph.png?"),
            ("GMA7", "philippines/gma-ph.png?"),
            ("IBC 13", "philippines/ibc-ph.png?"),
            ("Kapamilya", "philippines/kapamilya-channel-ph.png"),
            ("Light TV", "philippines/light-tv-ph.png"),
            ("BBC World News", "international/bbc-world-news-int.png"),
            ("Heart of Asia", ""),
            ("TV 11", ""),
            ("East TV", ""),
            ("TV HD", ""),
            ("", ""),
        ] {
            assert_eq!(found(name, Some("Philippines")), logo, "{name}");
        }
        assert_eq!(found("TV5", None), "", "of nowhere in particular");
    }

    #[test]
    fn channels_the_collection_lacks_have_a_logo_from_elsewhere() {
        let ends = |name: &str, with: &str| assert!(found(name, Some("Philippines")).ends_with(with), "{name}: {}", found(name, Some("Philippines")));
        ends("CONGRESS TV HD", "0wJdri5.png");
        ends("BILYONARYO NEWS CHANNEL", "Black_%282024%29.png");
        ends("Bilyonaryo TV", "Black_%282024%29.png");
        ends("PRTV PRIME", "PRTV-PrimeMedia.png");
        let or = |name: &str| logo(name, Some("Philippines"), pages).unwrap().unwrap().or;
        assert_eq!((or("BILYONARYO NEWS CHANNEL").ends_with("iTH9Z0j.png"), or("TV5")), (true, String::new()));
        ends("PRTV Prime Media HD", "PRTV-PrimeMedia.png");
        assert_eq!((found("US: Congress TV", None), found("Prime", Some("Philippines")), found("PRTV", Some("Philippines"))), Default::default());
        // One of the collection's own goes before it.
        let list = List::of("philippines", "[congress-tv]:congress-tv-ph.png\n", "x");
        assert_eq!(list.own(&words("Congress TV"), true).as_deref(), Some("x/congress-tv-ph.png"));
    }

    #[test]
    fn a_name_may_say_its_country_its_sharpness_and_its_feed() {
        for (name, logo) in [
            ("US: TRAVEL CHANNEL (WEST)", "united-states/travel-channel-us.png"),
            ("|US| HBO \u{1D34}\u{1D30}", "united-states/hbo-us.png"),
            ("US SPORTS| FOX SPORTS MIDWEST", "united-states/fox-sports-us.png?"),
            ("USA - MGM+", "united-states/mgm-plus-us.png"),
            ("US: CNN HD", "united-states/cnn-us.png"),
            ("US: MSNBC", "united-states/msnbc-alt-us.png"),
            ("US: Disney Junior", "united-states/disney-jr-us.png"),
            ("US: ABC 7 NEW YORK (WABC)", "united-states/us-local/abc-7-wabc-us.png"),
            ("US: WWE RAW", "united-states/wwe-raw-us.png"),
            ("US: HBO RAW", "united-states/hbo-us.png"),
            ("US: ESPN NEWS", "united-states/espnews-us.png"),
            ("US: STAR TREK 24/7", ""),
            ("Turkey: TRT Gen\u{e7}", "turkey/trt-gen%C3%A7-tr.png"),
            ("PH: GMA", "philippines/gma-ph.png"),
            ("GMA", "international/gma-int.png"),
        ] {
            assert_eq!(found(name, Some("United States")), logo, "{name}");
        }
        let read = |name| readings(name, None).iter().map(|(country, rest)| (country.name, rest.to_string())).collect::<Vec<_>>();
        assert_eq!(read("US HD| HBO: East"), [("United States", "HBO: East".to_string())]);
        assert!(["CH 5: News", "Alien: Romulus", "HBO", "", " - "].iter().all(|name| read(name).is_empty()), "of nowhere in particular");
        assert_eq!(logo("FR: TF1", None, pages), Err(NoAnswer), "to be asked again");
    }

    #[test]
    fn no_channel_has_the_logo_of_another() {
        for (name, logo) in [
            ("US: COMEDY CENTRAL (WEST)", "united-states/comedy-central-us.png"),
            ("CA: YES TV", ""),
            ("US: YES NETWORK HD", "united-states/yes-network-us.png"),
            ("US: HOME ALONE", ""),
            ("US: HOME", "united-states/home-us.png"),
            ("UK: SONY TV", ""),
            ("UK: SONY MAX", ""),
            ("UK: BEIN SPORTS", "international/beinsports/bein-sports-int.png"),
            ("DE: RTL 2", "germany/rtl-zwei-de.png"),
            ("DE: RTL II HD", "germany/rtl-zwei-de.png"),
            ("USA NOBODY KNOWS IT", ""),
            ("USA NETWORK 2", "united-states/usa-us.png?"),
        ] {
            assert_eq!(found(name, Some("United States")), logo, "{name}");
        }
    }

    #[test]
    fn names_are_read_as_lists_write_them() {
        for (name, logo) in [
            ("US - HBO (EAST)", "united-states/hbo-us.png"),
            ("PH - GMA (HD)", "philippines/gma-ph.png"),
            ("(US) HBO", "united-states/hbo-us.png"),
            ("USA HBO HD", "united-states/hbo-us.png"),
            ("usa: hbo", "united-states/hbo-us.png"),
            ("United States | HBO", "united-states/hbo-us.png"),
            ("US \u{25CF} HBO", "united-states/hbo-us.png"),
            ("GB News (HD)", "united-kingdom/gb-news-uk.png"),
            ("MOVIES: BBC One", "united-kingdom/bbc-one-uk.png"),
            ("EX-YU| BBC 1", "united-kingdom/bbc-one-uk.png"),
            ("AR: MBC 1", "united-arab-emirates/mbc-1-ae.png"),
            ("IN: &PICTURES HD", "india/and-pictures-in.png"),
            ("DE: PRO7", "germany/pro-sieben-de.png"),
            ("DE: KABEL 1 DOKU", "germany/kabel-eins-doku-de.png"),
            ("US: FS1", "united-states/fox-sports-1-us.png"),
        ] {
            assert_eq!(found(name, Some("United Kingdom")), logo, "{name}");
        }
    }
}
