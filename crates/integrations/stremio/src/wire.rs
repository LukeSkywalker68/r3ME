//! The values of add-ons and of the account, as far as the remote reads them. Add-ons are written by anybody, so everything
//! may be left out, and a number may be text.

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use shelf::http::escape;
use shelf::title::{Title, What};

/// Text, or a number as text; anything else is nothing.
fn text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    })
}

fn number<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

/// A list whose entries are read one by one: a bad one is left out.
fn each<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    let Value::Array(all) = Value::deserialize(d)? else { return Ok(Vec::new()) };
    Ok(all.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// What an add-on is and what it has.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Manifest {
    #[serde(deserialize_with = "text")]
    pub id: String,
    #[serde(deserialize_with = "text")]
    pub name: String,
    pub types: Vec<String>,
    #[serde(deserialize_with = "each")]
    pub resources: Vec<Resource>,
    pub id_prefixes: Option<Vec<String>>,
    #[serde(deserialize_with = "each")]
    pub catalogs: Vec<Catalog>,
}

/// Something an add-on is asked for: by its name alone, for all the add-on has, or with what it is there for.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged, rename_all = "camelCase")]
pub enum Resource {
    Name(String),
    #[serde(rename_all = "camelCase")]
    For {
        name: String,
        #[serde(default)]
        types: Option<Vec<String>>,
        #[serde(default)]
        id_prefixes: Option<Vec<String>>,
    },
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Catalog {
    #[serde(rename = "type", deserialize_with = "text")]
    pub kind: String,
    #[serde(deserialize_with = "text")]
    pub id: String,
    #[serde(deserialize_with = "text")]
    pub name: String,
    #[serde(deserialize_with = "each")]
    pub extra: Vec<Extra>,
    /// The older way to say the same.
    pub extra_required: Vec<String>,
    pub extra_supported: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Extra {
    #[serde(deserialize_with = "text")]
    pub name: String,
    pub is_required: bool,
}

impl Catalog {
    /// It is a list by itself, with nothing to be said first such as what to search for.
    pub fn is_plain(&self) -> bool {
        self.extra_required.is_empty() && !self.extra.iter().any(|e| e.is_required)
    }

    pub fn takes(&self, extra: &str) -> bool {
        self.extra.iter().any(|e| e.name == extra) || self.extra_supported.iter().any(|e| e == extra)
    }
}

impl Manifest {
    /// Whether it describes titles of this kind with such an id.
    pub fn describes(&self, kind: &str, id: &str) -> bool {
        let fits = |types: &[String], prefixes: Option<&Vec<String>>| types.iter().any(|t| t == kind) && prefixes.is_none_or(|p| p.is_empty() || p.iter().any(|p| id.starts_with(p.as_str())));
        self.resources.iter().any(|r| match r {
            Resource::Name(name) => name == "meta" && fits(&self.types, self.id_prefixes.as_ref()),
            Resource::For { name, types, id_prefixes } => name == "meta" && fits(types.as_ref().unwrap_or(&self.types), id_prefixes.as_ref().or(self.id_prefixes.as_ref())),
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Metas {
    #[serde(deserialize_with = "each")]
    pub metas: Vec<Meta>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct One {
    pub meta: Option<Meta>,
}

/// A film, a series or a channel. In a list it has less than by itself.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Meta {
    #[serde(deserialize_with = "text")]
    pub id: String,
    #[serde(rename = "type", deserialize_with = "text")]
    pub kind: String,
    #[serde(deserialize_with = "text")]
    pub name: String,
    #[serde(deserialize_with = "text")]
    pub poster: String,
    #[serde(deserialize_with = "text")]
    pub background: String,
    #[serde(deserialize_with = "text")]
    pub description: String,
    /// "2016", or "2022–2025".
    #[serde(deserialize_with = "text")]
    pub release_info: String,
    #[serde(deserialize_with = "text")]
    pub year: String,
    #[serde(deserialize_with = "text")]
    pub imdb_rating: String,
    /// "148 min", or "2h28min".
    #[serde(deserialize_with = "text")]
    pub runtime: String,
    #[serde(deserialize_with = "each")]
    pub genres: Vec<String>,
    #[serde(deserialize_with = "each")]
    pub videos: Vec<Video>,
}

/// An episode, or a channel's video.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Video {
    #[serde(deserialize_with = "text")]
    pub id: String,
    #[serde(deserialize_with = "text")]
    pub title: String,
    #[serde(deserialize_with = "text")]
    pub name: String,
    #[serde(deserialize_with = "number")]
    pub season: Option<i64>,
    #[serde(deserialize_with = "number")]
    pub episode: Option<i64>,
    #[serde(deserialize_with = "number")]
    pub number: Option<i64>,
    #[serde(deserialize_with = "text")]
    pub thumbnail: String,
    #[serde(deserialize_with = "text")]
    pub overview: String,
}

/// An entry of the account's library: what the user has put there, and what was watched.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LibraryItem {
    #[serde(rename = "_id", deserialize_with = "text")]
    pub id: String,
    #[serde(deserialize_with = "text")]
    pub name: String,
    #[serde(rename = "type", deserialize_with = "text")]
    pub kind: String,
    #[serde(deserialize_with = "text")]
    pub poster: String,
    /// Taken out of the library. With `temp` it was never put there: it is known only because it was watched.
    pub removed: bool,
    pub temp: bool,
    /// When it last changed, as text that sorts by time.
    #[serde(rename = "_mtime", deserialize_with = "text")]
    pub changed: String,
    pub state: Watched,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Watched {
    /// Where it was left, and how long it is, in thousandths of a second.
    pub time_offset: f64,
    pub duration: f64,
    #[serde(rename = "video_id", deserialize_with = "text")]
    pub video: String,
    #[serde(deserialize_with = "text")]
    pub last_watched: String,
}

impl LibraryItem {
    pub fn was_started(&self) -> bool {
        self.kind != "other" && (!self.removed || self.temp) && self.state.time_offset > 0.0
    }

    pub fn is_kept(&self) -> bool {
        self.kind != "other" && !self.removed && !self.temp
    }
}

/// What names a title to the apps: its kind, its own id, and which video of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Key {
    pub kind: String,
    pub id: String,
    /// The film itself, or an episode; empty for a series as a whole.
    pub video: String,
}

impl Key {
    /// As it is kept in `Title::id`.
    pub fn write(&self) -> String {
        [&self.kind, &self.id, &self.video].map(|p| escape(p)).join("/")
    }

    pub fn read(text: &str) -> Option<Self> {
        let plain = |part: &str| {
            let (bytes, mut out, mut i) = (part.as_bytes(), Vec::new(), 0);
            while i < bytes.len() {
                let hex = (bytes[i] == b'%').then(|| part.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
                out.push(hex.unwrap_or(bytes[i]));
                i += if hex.is_some() { 3 } else { 1 };
            }
            String::from_utf8_lossy(&out).into_owned()
        };
        let mut parts = text.split('/').map(plain);
        Some(Self { kind: parts.next()?, id: parts.next()?, video: parts.next()? })
    }
}

/// The season and episode at the end of a video's id: `tt0944947:1:2`.
pub fn numbers(video: &str) -> Option<(i64, i64)> {
    let mut from_the_end = video.rsplit(':');
    let (episode, season) = (from_the_end.next()?.parse().ok()?, from_the_end.next()?.parse().ok()?);
    from_the_end.next().map(|_| (season, episode))
}

/// "148 min", "2h28min" and "1 h 32 min" in minutes.
fn minutes(runtime: &str) -> i64 {
    let mut total = 0;
    let mut digits = String::new();
    for c in runtime.chars().filter(|c| !c.is_whitespace()).chain(['m']) {
        match c {
            c if c.is_ascii_digit() => digits.push(c),
            'h' | 'H' if !digits.is_empty() => total += std::mem::take(&mut digits).parse::<i64>().unwrap_or(0) * 60,
            _ if !digits.is_empty() => {
                total += std::mem::take(&mut digits).parse::<i64>().unwrap_or(0);
                break;
            }
            _ => {}
        }
    }
    total
}

/// The wide picture the catalogue Stremio brings along has for every title it knows by IMDb's number.
fn known_wide(id: &str) -> String {
    let is_known = id.strip_prefix("tt").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if is_known { format!("https://images.metahub.space/background/medium/{id}/img") } else { String::new() }
}

/// The poster of what plays, as large as the screen: the catalogue Stremio brings along names the small one, of 300 by 450.
pub fn larger(poster: String) -> String {
    poster.replacen("//images.metahub.space/poster/small/", "//images.metahub.space/poster/medium/", 1)
}

impl Meta {
    fn what(&self) -> What {
        match self.kind.as_str() {
            "movie" => What::Film,
            "series" => What::Series,
            _ if !self.videos.is_empty() => What::Series,
            _ => What::Other,
        }
    }

    /// In a list, or by itself: a film plays, and anything with episodes opens.
    pub fn title(&self) -> Title {
        let what = self.what();
        let year = if self.release_info.is_empty() { &self.year } else { &self.release_info };
        let video = if what == What::Series { String::new() } else { self.id.clone() };
        let minutes = minutes(&self.runtime);
        Title {
            id: Key { kind: self.kind.clone(), id: self.id.clone(), video }.write(),
            what,
            name: self.name.clone(),
            year: year.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0),
            minutes: if what == What::Series { 0 } else { minutes },
            rating: self.imdb_rating.parse().unwrap_or(0.0),
            genres: self.genres.clone(),
            plot: self.description.clone(),
            poster: self.poster.clone(),
            backdrop: if self.background.is_empty() { known_wide(&self.id) } else { self.background.clone() },
            ..Default::default()
        }
    }

    /// Its episodes in order, each a title of its own. Specials, which have the season 0, go last.
    pub fn episodes(&self) -> Vec<Title> {
        let minutes = minutes(&self.runtime);
        let mut all: Vec<Title> = self.videos.iter().filter(|v| !v.id.is_empty()).map(|v| {
            let numbers = numbers(&v.id);
            Title {
                id: Key { kind: self.kind.clone(), id: self.id.clone(), video: v.id.clone() }.write(),
                what: What::Episode,
                name: if v.name.is_empty() { v.title.clone() } else { v.name.clone() },
                minutes,
                plot: v.overview.clone(),
                poster: self.poster.clone(),
                still: v.thumbnail.clone(),
                backdrop: if self.background.is_empty() { known_wide(&self.id) } else { self.background.clone() },
                series: self.name.clone(),
                series_id: self.id.clone(),
                season: v.season.or(numbers.map(|n| n.0)).or(Some(1)),
                episode: v.episode.or(v.number).or(numbers.map(|n| n.1)),
                ..Default::default()
            }
        }).collect();
        all.sort_by_key(|e| (e.season == Some(0), e.season, e.episode));
        all
    }
}

impl LibraryItem {
    /// As something kept: a series opens.
    pub fn title(&self) -> Title {
        Meta { id: self.id.clone(), kind: self.kind.clone(), name: self.name.clone(), poster: self.poster.clone(), ..Default::default() }.title()
    }

    /// As something started: a series is the episode it was left in.
    pub fn started(&self) -> Title {
        let base = Title { position: self.state.time_offset / 1000.0, length: self.state.duration / 1000.0, ..self.title() };
        if self.state.video.is_empty() || self.state.video == self.id {
            return base;
        }
        let numbers = numbers(&self.state.video);
        Title {
            id: Key { kind: self.kind.clone(), id: self.id.clone(), video: self.state.video.clone() }.write(),
            what: What::Episode,
            name: String::new(),
            series: self.name.clone(),
            series_id: self.id.clone(),
            season: numbers.map(|n| n.0),
            episode: numbers.map(|n| n.1),
            ..base
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_film_from_a_list_whatever_its_values_come_as() {
        let m: Meta = serde_json::from_value(json!({ "id": "tt2543164", "type": "movie", "name": "Arrival", "releaseInfo": 2016, "imdbRating": "7.9", "runtime": "116 min", "genres": ["Drama", 5], "poster": "p", "description": null })).unwrap();
        let t = m.title();
        assert_eq!((t.what, t.year, t.minutes, t.rating, t.genres.len()), (What::Film, 2016, 116, 7.9, 1));
        assert_eq!((t.id.as_str(), t.backdrop.as_str()), ("movie/tt2543164/tt2543164", "https://images.metahub.space/background/medium/tt2543164/img"));
        assert_eq!(larger("https://images.metahub.space/poster/small/tt2543164/img".into()), "https://images.metahub.space/poster/medium/tt2543164/img");
        assert_eq!(larger("https://other.example/poster/small/1.jpg".into()), "https://other.example/poster/small/1.jpg", "another catalogue has its own addresses");
    }

    #[test]
    fn a_series_opens_and_its_specials_come_last() {
        let m: Meta = serde_json::from_value(json!({ "id": "kitsu:7", "type": "series", "name": "Show", "releaseInfo": "2022–", "runtime": "49 min", "videos": [
            { "id": "kitsu:7:0:1", "season": 0, "episode": 1, "name": "Special" }, { "id": "kitsu:7:2:1", "title": "Later" }, { "id": "kitsu:7:1:2", "season": 1, "number": 2, "name": "Second" }, { "id": "kitsu:7:1:1", "season": "1", "episode": "1", "name": "First" }
        ] })).unwrap();
        assert_eq!((m.title().what, m.title().id.as_str(), m.title().year, m.title().backdrop.as_str()), (What::Series, "series/kitsu%3A7/", 2022, ""));
        let all = m.episodes();
        assert_eq!(all.iter().map(|e| (e.name.as_str(), e.season, e.episode)).collect::<Vec<_>>(), [("First", Some(1), Some(1)), ("Second", Some(1), Some(2)), ("Later", Some(2), Some(1)), ("Special", Some(0), Some(1))]);
        assert_eq!(Key::read(&all[0].id).unwrap(), Key { kind: "series".into(), id: "kitsu:7".into(), video: "kitsu:7:1:1".into() });
    }

    #[test]
    fn what_was_started_is_the_film_or_the_episode_it_was_left_in() {
        let item = |v| serde_json::from_value::<LibraryItem>(v).unwrap();
        let show = item(json!({ "_id": "tt1", "name": "Lost", "type": "series", "removed": true, "temp": true, "state": { "timeOffset": 600_000, "duration": 2_400_000, "video_id": "tt1:2:3" } }));
        assert!(show.was_started() && !show.is_kept());
        let t = show.started();
        assert_eq!((t.what, t.series.as_str(), t.season, t.episode, t.position, t.length), (What::Episode, "Lost", Some(2), Some(3), 600.0, 2400.0));
        let film = item(json!({ "_id": "tt2", "name": "Arrival", "type": "movie", "state": { "timeOffset": 0, "video_id": "tt2" } }));
        assert!(!film.was_started() && film.is_kept());
        assert_eq!((film.started().what, film.started().id.as_str()), (What::Film, "movie/tt2/tt2"));
        assert!(!item(json!({ "_id": "x", "removed": true, "state": { "timeOffset": 5 } })).was_started(), "taken out by the user");
    }

    #[test]
    fn an_add_on_describes_what_it_says_it_does() {
        let m: Manifest = serde_json::from_value(json!({ "id": "a", "types": ["movie", "series"], "resources": ["catalog", { "name": "meta", "types": ["series"], "idPrefixes": ["kitsu:"] }], "catalogs": [{ "type": "movie", "id": "top", "name": "Popular", "extra": [{ "name": "search" }, { "name": "skip" }] }, { "type": "movie", "id": "year", "extra": [{ "name": "genre", "isRequired": true }] }, { "type": "movie", "id": "find", "extraRequired": ["search"] }] })).unwrap();
        assert!(m.describes("series", "kitsu:7") && !m.describes("series", "tt1") && !m.describes("movie", "kitsu:7"));
        assert_eq!(m.catalogs.iter().map(Catalog::is_plain).collect::<Vec<_>>(), [true, false, false]);
        assert!(m.catalogs[0].takes("skip") && !m.catalogs[1].takes("skip"));
        let all: Manifest = serde_json::from_value(json!({ "types": ["movie"], "resources": ["meta"], "idPrefixes": ["tt"] })).unwrap();
        assert!(all.describes("movie", "tt5") && !all.describes("movie", "x"));
    }

    #[test]
    fn a_running_time_in_whatever_words() {
        for (words, are) in [("148 min", 148), ("2h28min", 148), ("1 h 32 min", 92), ("2h", 120), ("45", 45), ("", 0), ("N/A", 0)] {
            assert_eq!(minutes(words), are, "{words}");
        }
        assert_eq!((numbers("tt1:2:3"), numbers("tt1"), numbers("2:3")), (Some((2, 3)), None, None));
    }
}
