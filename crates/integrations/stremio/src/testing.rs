//! A made-up Stremio account and a made-up add-on, in this process. The add-on answers in pages, as the usual one does,
//! and knows 120 films and a series.

use crate::driver::Services;
use serde_json::{json, Value};
use shelf::testing::{Answer, Asked, Site};
use std::sync::{Arc, Mutex, MutexGuard};

pub const KEY: &str = "auth-key-1";
pub const FILMS: usize = 120;
/// The add-on's pages.
const PAGE: usize = 50;
pub const SHOW: &str = "tt9000001";

#[derive(Debug, Clone, Default)]
pub struct Film {
    pub title: String,
    pub year: i64,
    pub minutes: i64,
    pub rating: f64,
    pub genres: Vec<String>,
    pub plot: String,
    /// The files of its upright and its wide picture, for a stand-in that has some.
    pub file: String,
    pub wide: String,
}

pub struct State {
    pub films: Vec<Film>,
    pub show: Film,
    pub approved: bool,
    pub key: String,
    /// The account's library, as it is kept.
    pub library: Vec<Value>,
    pub addon_is_away: bool,
    /// The add-on gives its lists to nobody any more.
    pub addon_refuses: bool,
}

#[derive(Clone)]
pub struct FakeStremio {
    state: Arc<Mutex<State>>,
    account: Arc<Site>,
    addon: Arc<Site>,
}

fn film_id(i: usize) -> String {
    format!("tt{:07}", i + 1)
}

impl FakeStremio {
    pub async fn start() -> Self {
        Self::at("127.0.0.1:0", "127.0.0.1:0", Vec::new(), None).await.expect("free ports")
    }

    /// The account's services on one address and the add-on on another.
    pub async fn at(account: &str, addon: &str, films: Vec<Film>, pictures: Option<String>) -> std::io::Result<Self> {
        let made_up = (0..if films.is_empty() { FILMS } else { 0 }).map(|i| Film { title: format!("A film {i:03}"), year: 1970 + (i % 50) as i64, minutes: 100, rating: 7.5, genres: vec!["Drama".into()], ..Default::default() });
        let films: Vec<Film> = films.into_iter().chain(made_up).collect();
        let show = Film { title: "Severance".into(), year: 2022, minutes: 50, file: films[0].file.clone(), wide: films[0].wide.clone(), ..Default::default() };
        let library = vec![
            json!({ "_id": film_id(4), "name": films[4.min(films.len() - 1)].title, "type": "movie", "poster": "", "removed": false, "temp": false, "_mtime": "2026-12-20T10:00:00.000Z", "state": { "lastWatched": "2026-12-20T10:00:00.000Z", "timeOffset": 1_800_000, "duration": 6_060_000, "video_id": film_id(4) } }),
            json!({ "_id": SHOW, "name": show.title, "type": "series", "poster": "", "removed": true, "temp": true, "_mtime": "2026-12-24T10:00:00.000Z", "state": { "lastWatched": "2026-12-24T10:00:00.000Z", "timeOffset": 600_000, "duration": 2_990_000, "video_id": format!("{SHOW}:2:3") } }),
            json!({ "_id": film_id(9), "name": films[9.min(films.len() - 1)].title, "type": "movie", "removed": false, "temp": false, "_mtime": "2026-11-01T10:00:00.000Z", "state": { "timeOffset": 0, "duration": 0 } }),
            json!({ "_id": "gone", "name": "Gone", "type": "movie", "removed": true, "temp": false, "state": { "timeOffset": 5 } }),
        ];
        let state = Arc::new(Mutex::new(State { films, show, approved: false, key: KEY.into(), library, addon_is_away: false, addon_refuses: false }));
        let addon = {
            let state = state.clone();
            Arc::new(Site::at(addon, move |asked| catalogue(&state.lock().unwrap(), &asked, pictures.as_deref())).await?)
        };
        let (known, at) = (state.clone(), addon.address());
        let account = Arc::new(Site::at(account, move |asked| services(&known.lock().unwrap(), &asked, &at)).await?);
        Ok(Self { state, account, addon })
    }

    pub fn services(&self) -> Services {
        Services { api: self.account.address(), link: self.account.address(), cinemeta: format!("{}/manifest.json", self.addon.address()) }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn asked_of_addon(&self) -> Vec<String> {
        self.addon.asked()
    }
}

fn manifest() -> Value {
    json!({
        "id": "org.example.catalogue", "name": "Catalogue", "version": "1.0.0", "types": ["movie", "series"], "resources": ["catalog", "meta"], "idPrefixes": ["tt"],
        "catalogs": [
            { "type": "movie", "id": "top", "name": "Popular", "extra": [{ "name": "genre", "options": ["Drama"] }, { "name": "search" }, { "name": "skip" }] },
            { "type": "series", "id": "top", "name": "Popular", "extra": [{ "name": "search" }, { "name": "skip" }] },
            { "type": "movie", "id": "year", "name": "New", "extra": [{ "name": "genre", "isRequired": true }] },
        ]
    })
}

fn services(s: &State, asked: &Asked, addon: &str) -> Answer {
    let session = || asked.body["authKey"].as_str() == Some(s.key.as_str());
    let refused = |code: i64, message: &str| Answer::json(&json!({ "error": { "code": code, "message": message } }));
    match (asked.method.as_str(), asked.parts().as_slice()) {
        ("GET", ["api", "v2", "create"]) if asked.text("type") == "Create" => Answer::json(&json!({ "result": { "success": true, "code": "R6ED", "link": "https://link.stremio.com/R6ED", "qrcode": "data:" } })),
        ("GET", ["api", "v2", "read"]) if asked.text("code") == "R6ED" && s.approved => Answer::json(&json!({ "result": { "success": true, "authKey": s.key } })),
        ("GET", ["api", "v2", "read"]) => refused(101, "Invalid or expired token"),
        ("POST", ["api", _]) if !session() => refused(1, "Session does not exist"),
        ("POST", ["api", "datastoreGet"]) if asked.body["collection"] == "libraryItem" && asked.body["all"] == true => Answer::json(&json!({ "result": s.library })),
        ("POST", ["api", "addonCollectionGet"]) if asked.body["type"] == "AddonCollectionGet" => Answer::json(&json!({ "result": { "addons": [{ "transportUrl": format!("{addon}/manifest.json"), "transportName": "http", "manifest": manifest(), "flags": { "official": true } }, { "transportUrl": "ipfs://nowhere/manifest.json", "manifest": {} }], "lastModified": "2026-12-01T00:00:00Z" } })),
        _ => Answer::status(404),
    }
}

fn catalogue(s: &State, asked: &Asked, pictures: Option<&str>) -> Answer {
    if s.addon_is_away {
        return Answer::status(503);
    }
    if s.addon_refuses && asked.path.starts_with("/catalog") {
        return Answer::status(401);
    }
    let picture = |file: &str| if file.is_empty() { String::new() } else { format!("http://{}/pictures/{file}", asked.headers.get("host").map_or("", String::as_str)) };
    let film = |i: usize| {
        let f = &s.films[i];
        json!({ "id": film_id(i), "type": "movie", "name": f.title, "releaseInfo": f.year.to_string(), "runtime": format!("{} min", f.minutes), "imdbRating": f.rating.to_string(), "genres": f.genres, "description": f.plot, "poster": picture(&f.file), "background": picture(if f.wide.is_empty() { &f.file } else { &f.wide }) })
    };
    let show = || json!({ "id": SHOW, "type": "series", "name": s.show.title, "releaseInfo": "2022–", "runtime": "50 min", "poster": picture(&s.show.file), "background": picture(&s.show.wide) });
    let extra = |text: &str, key: &str| text.trim_end_matches(".json").strip_prefix(&format!("{key}=")).map(str::to_string);
    let metas = |all: Vec<Value>| Answer::json(&json!({ "metas": all }));
    let named = |name: &str, words: &str| words.to_lowercase().split(' ').all(|w| name.to_lowercase().contains(w));
    match asked.parts().as_slice() {
        ["manifest.json"] => Answer::json(&manifest()),
        ["pictures", file] => pictures.and_then(|dir| std::fs::read(format!("{dir}/{file}")).ok()).map_or_else(|| Answer::status(404), Answer::picture),
        ["catalog", "movie", "top.json"] => metas((0..PAGE.min(s.films.len())).map(film).collect()),
        ["catalog", "movie", "top", more] => match (extra(more, "skip"), extra(more, "search")) {
            (Some(skip), _) => {
                let from = skip.parse().unwrap_or(0);
                metas((from..(from + PAGE).min(s.films.len()).max(from)).map(film).collect())
            }
            (_, Some(words)) => metas((0..s.films.len()).filter(|i| named(&s.films[*i].title, &words)).map(film).collect()),
            _ => Answer::status(404),
        },
        ["catalog", "series", "top.json"] => metas(vec![show()]),
        ["catalog", "series", "top", more] => metas(extra(more, "search").filter(|words| named(&s.show.title, words)).map(|_| show()).into_iter().collect()),
        ["meta", "movie", id] => match (0..s.films.len()).find(|i| *id == format!("{}.json", film_id(*i))) {
            Some(i) => Answer::json(&json!({ "meta": film(i) })),
            None => Answer::json(&json!({ "meta": {} })),
        },
        ["meta", "series", id] if *id == format!("{SHOW}.json") => {
            let mut whole = show();
            let videos: Vec<Value> = (0..=2).flat_map(|season| (1..=if season == 0 { 1 } else { 10 }).map(move |n| json!({ "id": format!("{SHOW}:{season}:{n}"), "season": season, "episode": n, "name": format!("Part {n}"), "overview": "The team trains a new hire." }))).collect();
            whole["videos"] = json!(videos);
            Answer::json(&json!({ "meta": whole }))
        }
        _ => Answer::status(404),
    }
}
