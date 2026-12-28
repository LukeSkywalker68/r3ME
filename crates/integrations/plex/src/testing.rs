//! A made-up plex.tv and a made-up server of it, in this process: 120 films, a series, and TVs. The server takes its own
//! tokens only, and tells what plays only to its owner, as the real one does. The account is in a Plex Home with two more,
//! each with a library of their own; and a friend uses the server from another house.

use serde_json::{json, Value};
use shelf::testing::{Answer, Asked, Site};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

pub const ACCOUNT: &str = "account-token";
pub const TOKEN: &str = "server-token";
/// Whose account it is, and the others of the Home: name, number and PIN.
pub const OWNER: &str = "ann";
pub const HOME: [(&str, i64, &str); 2] = [("Kids", 77, ""), ("Bob", 78, "4321")];
pub const FRIEND: (&str, i64) = ("cid", 99);
pub const MACHINE: &str = "0123456789abcdef";
pub const FILMS: usize = 120;
/// The series, its seasons and their episodes: 500, 501 and 502, and 1101 to 1110 and 1201 to 1210.
const SHOW: &str = "500";

#[derive(Debug, Clone, Default)]
pub struct Film {
    pub title: String,
    pub year: i64,
    pub minutes: i64,
    pub rating: f64,
    pub certificate: String,
    pub genres: Vec<String>,
    pub plot: String,
    /// The files of its upright and its wide picture, for a stand-in that has some.
    pub file: String,
    pub wide: String,
}

pub struct Tv {
    pub id: String,
    pub name: String,
    /// Who watches there, and whether that is at home.
    pub user: String,
    pub local: bool,
    pub address: String,
    pub product: String,
    /// It offers to be told over the network.
    pub companion: bool,
    pub playing: Option<Playing>,
}

pub struct Playing {
    pub item: String,
    pub position: f64,
    pub since: Instant,
    pub paused: bool,
    pub audio: i64,
    pub subtitle: i64,
}

pub struct State {
    pub films: Vec<Film>,
    pub show: Film,
    pub tvs: Vec<Tv>,
    /// What the TVs were told, in order.
    pub told: Vec<String>,
    pub token: String,
    pub approved: bool,
    /// The account is the server's owner's.
    pub owner: bool,
    /// The account is in no Plex Home.
    pub no_home: bool,
    /// More servers on the account, by name; nothing answers there.
    pub others: Vec<String>,
}

#[derive(Clone)]
pub struct FakePlex {
    state: Arc<Mutex<State>>,
    server: Arc<Site>,
    plex_tv: Arc<Site>,
}

fn position(p: &Playing) -> f64 {
    p.position + if p.paused { 0.0 } else { p.since.elapsed().as_secs_f64() }
}

fn film(s: &State, i: usize) -> Value {
    let f = &s.films[i];
    let mut v = json!({ "ratingKey": (i + 1).to_string(), "type": "movie", "title": f.title, "year": f.year, "duration": f.minutes * 60_000, "audienceRating": f.rating, "contentRating": f.certificate, "Genre": f.genres.iter().map(|g| json!({ "tag": g })).collect::<Vec<_>>(), "summary": f.plot, "thumb": format!("/library/metadata/{}/thumb/1", i + 1), "art": format!("/library/metadata/{}/art/1", i + 1) });
    if i == 4 {
        v["viewOffset"] = json!(1_800_000);
    }
    v
}

fn episode(s: &State, season: i64, n: i64) -> Value {
    json!({ "ratingKey": (1000 + season * 100 + n).to_string(), "type": "episode", "title": format!("Part {n}"), "grandparentTitle": s.show.title, "grandparentRatingKey": SHOW, "parentRatingKey": (500 + season).to_string(), "parentIndex": season, "index": n, "duration": 3_000_000, "viewCount": i64::from(season == 1), "thumb": "/library/metadata/500/thumb/9", "grandparentThumb": "/library/metadata/500/thumb/1", "grandparentArt": "/library/metadata/500/art/1" })
}

fn item(s: &State, key: &str) -> Option<Value> {
    let n: i64 = key.parse().ok()?;
    match n {
        1101..=1110 | 1201..=1210 => Some(episode(s, (n - 1000) / 100, n % 100)),
        n if n >= 1 && (n as usize) <= s.films.len() => Some(film(s, n as usize - 1)),
        _ => None,
    }
}

fn container(mut v: Value) -> Answer {
    if v["size"].is_null() {
        v["size"] = json!(v["Metadata"].as_array().map_or(0, Vec::len));
    }
    Answer::json(&json!({ "MediaContainer": v }))
}

impl FakePlex {
    pub async fn start() -> Self {
        Self::at("127.0.0.1:0", "127.0.0.1:0", Vec::new(), None).await.expect("free ports")
    }

    /// The server on one address and plex.tv on another, with films of one's own whose pictures are in a folder.
    pub async fn at(server: &str, plex_tv: &str, films: Vec<Film>, pictures: Option<String>) -> std::io::Result<Self> {
        let made_up = (0..if films.is_empty() { FILMS } else { 0 }).map(|i| Film { title: format!("{} film {i:03}", (b'A' + (i * 26 / FILMS) as u8) as char), year: 1970 + (i % 50) as i64, minutes: 100, rating: 7.5, certificate: "PG-13".into(), genres: vec!["Drama".into()], ..Default::default() });
        let films: Vec<Film> = films.into_iter().chain(made_up).collect();
        let show = Film { title: "Severance".into(), year: 2022, file: films[0].file.clone(), wide: films[0].wide.clone(), ..Default::default() };
        let state = Arc::new(Mutex::new(State { films, show, tvs: Vec::new(), told: Vec::new(), token: TOKEN.into(), approved: false, owner: true, no_home: false, others: Vec::new() }));
        let server = {
            let state = state.clone();
            Arc::new(Site::at(server, move |asked| answer(&mut state.lock().unwrap(), asked, pictures.as_deref())).await?)
        };
        let (at, known) = (server.address(), state.clone());
        let plex_tv = Arc::new(Site::at(plex_tv, move |asked| account(&known.lock().unwrap(), &asked, &at)).await?);
        Ok(Self { state, server, plex_tv })
    }

    pub fn plex_tv(&self) -> String {
        self.plex_tv.address()
    }

    pub fn address(&self) -> String {
        self.server.address()
    }

    pub fn asked(&self) -> Vec<String> {
        self.server.asked()
    }

    pub fn asked_of_plex_tv(&self) -> Vec<String> {
        self.plex_tv.asked()
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// A TV of the owner's with the app open. With `companion` it can be told over the network.
    pub fn tv(&self, name: &str, address: &str, companion: bool) {
        self.state().tvs.push(Tv { id: format!("player-{name}"), name: name.into(), user: OWNER.into(), local: true, address: address.into(), product: "Plex for Android (TV)".into(), companion, playing: None });
    }

    /// One that somebody else watches, at home or elsewhere.
    pub fn tv_of(&self, user: &str, name: &str, address: &str, local: bool) {
        self.state().tvs.push(Tv { id: format!("player-{name}-{user}"), name: name.into(), user: user.into(), local, address: address.into(), product: "Plex for Android (TV)".into(), companion: false, playing: None });
    }

    pub fn plays(&self, tv: &str, item: &str, position: f64) {
        self.play_where(|t| t.name == tv, item, position);
    }

    /// The same wherever this one watches.
    pub fn plays_for(&self, user: &str, item: &str, position: f64) {
        self.play_where(|t| t.user == user, item, position);
    }

    fn play_where(&self, which: impl Fn(&Tv) -> bool, item: &str, position: f64) {
        self.state().tvs.iter_mut().filter(|t| which(t)).for_each(|t| t.playing = Some(Playing { item: item.into(), position, since: Instant::now(), paused: false, audio: 21, subtitle: 0 }));
    }
}

fn number_of(user: &str) -> i64 {
    HOME.iter().find(|(name, ..)| *name == user).map(|(_, id, _)| *id).or((user == FRIEND.0).then_some(FRIEND.1)).unwrap_or(1)
}

/// The token of one of the Home at plex.tv, and on the server.
fn token_of(name: &str) -> String {
    format!("{}-token", name.to_lowercase())
}

/// plex.tv: the code, the Home, and the account's servers.
fn account(s: &State, asked: &Asked, server: &str) -> Answer {
    if asked.headers.get("x-plex-client-identifier").is_none_or(String::is_empty) || !asked.headers.contains_key("x-plex-product") {
        return Answer::status(400);
    }
    let token = asked.headers.get("x-plex-token").cloned().unwrap_or_default();
    let member = HOME.iter().find(|(name, ..)| token_of(name) == token);
    match (asked.method.as_str(), asked.parts().as_slice()) {
        ("GET", ["api", "v2", "home" | "user", ..]) | ("POST", ["api", "v2", "home", ..]) if token != ACCOUNT => Answer::status(401),
        ("GET", ["api", "v2", "user"]) => Answer::json(&json!({ "id": 5001, "uuid": "u-ann", "title": OWNER, "username": OWNER })),
        ("GET", ["api", "v2", "home", "users"]) if s.no_home => Answer::status(403),
        ("GET", ["api", "v2", "home", "users"]) => {
            let others = HOME.map(|(name, id, pin)| json!({ "id": id, "uuid": format!("u-{id}"), "title": name, "username": null, "restricted": true, "protected": !pin.is_empty(), "admin": false }));
            let own = json!({ "id": 5001, "uuid": "u-ann", "title": OWNER, "username": OWNER, "restricted": false, "protected": true, "admin": true });
            Answer::json(&json!({ "id": 1, "name": "Home", "users": others.into_iter().chain([own]).collect::<Vec<_>>() }))
        }
        ("POST", ["api", "v2", "home", "users", uuid, "switch"]) => match HOME.iter().find(|(_, id, _)| format!("u-{id}") == *uuid) {
            Some((name, id, pin)) if asked.text("pin") == *pin => Answer { status: 201, ..Answer::json(&json!({ "id": id, "uuid": uuid, "title": name, "authToken": token_of(name) })) },
            Some(_) => Answer::status(401),
            None => Answer::status(404),
        },
        ("POST", ["api", "v2", "pins"]) => Answer::json(&json!({ "id": 77, "code": "6WDL", "expiresIn": 900, "authToken": null })),
        ("GET", ["api", "v2", "pins", "77"]) => Answer::json(&json!({ "id": 77, "code": "6WDL", "expiresIn": 890, "authToken": s.approved.then_some(ACCOUNT) })),
        ("GET", ["api", "v2", "resources"]) if token == ACCOUNT || member.is_some() => {
            let (access, owned) = member.map_or((s.token.clone(), s.owner), |(name, ..)| (token_of(name), false));
            let port: u16 = server.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(0);
            let mut all = vec![
                json!({ "name": "SHIELD", "provides": "client,player", "clientIdentifier": "player", "connections": [] }),
                json!({ "name": "Home", "provides": "server", "clientIdentifier": MACHINE, "accessToken": access, "owned": owned, "presence": true, "httpsRequired": false, "connections": [
                    { "protocol": "https", "address": "127.0.0.1", "port": port, "uri": "https://127-0-0-1.nowhere.plex.direct:1", "local": true, "relay": false },
                    { "protocol": "https", "address": "192.0.2.1", "port": 1, "uri": "http://127.0.0.1:1", "local": false, "relay": true },
                ] }),
            ];
            all.extend(s.others.iter().map(|name| json!({ "name": name, "provides": "server", "clientIdentifier": name, "accessToken": "x", "owned": false, "presence": false, "connections": [{ "address": "127.0.0.1", "port": 1, "uri": "http://127.0.0.1:1", "local": true }] })));
            Answer::json(&json!(all))
        }
        ("GET", ["api", "v2", "resources"]) => Answer::status(401),
        _ => Answer::status(404),
    }
}

fn answer(s: &mut State, asked: Asked, pictures: Option<&str>) -> Answer {
    let parts = asked.parts();
    if parts == ["identity"] {
        return container(json!({ "machineIdentifier": MACHINE, "version": "1.43" }));
    }
    let token = asked.headers.get("x-plex-token").cloned().unwrap_or_else(|| asked.text("X-Plex-Token").to_string());
    let member = HOME.iter().find(|(name, ..)| token_of(name) == token);
    if token != s.token && member.is_none() {
        return Answer::status(401);
    }
    // Whatever tells of others is the owner's alone.
    if matches!(parts.as_slice(), ["status", ..] | ["clients"] | ["accounts"]) && (!s.owner || member.is_some()) {
        return Answer::status(403);
    }
    let (from, limit) = (asked.number("X-Plex-Container-Start").unwrap_or(0), asked.number("X-Plex-Container-Size").unwrap_or(1000));
    match (asked.method.as_str(), parts.as_slice()) {
        ("GET", ["photo", ":", "transcode"]) => {
            let path = asked.text("url").to_string();
            let of: Vec<&str> = path.trim_matches('/').split('/').collect();
            let f = of.get(2).and_then(|n| n.parse::<usize>().ok()).and_then(|n| s.films.get(n.wrapping_sub(1))).unwrap_or(&s.show);
            let file = if of.get(3) == Some(&"art") && !f.wide.is_empty() { &f.wide } else { &f.file };
            pictures.and_then(|dir| std::fs::read(format!("{dir}/{file}")).ok()).map_or_else(|| Answer::status(404), Answer::picture)
        }
        ("GET", ["library", "sections"]) => container(json!({ "size": 3, "Directory": [ { "key": "1", "type": "movie", "title": "Movies" }, { "key": "2", "type": "show", "title": "TV Shows" }, { "key": "3", "type": "artist", "title": "Music" } ] })),
        ("GET", ["accounts"]) => {
            let known = [("", 0), (OWNER, 1), FRIEND].into_iter().chain(HOME.map(|(name, id, _)| (name, id)));
            container(json!({ "size": 5, "Account": known.map(|(name, id)| json!({ "id": id, "key": format!("/accounts/{id}"), "name": name })).collect::<Vec<_>>() }))
        }
        // Each of the Home has started something else.
        ("GET", ["hubs", "continueWatching"]) if member.is_some() => container(json!({ "Hub": [ { "hubIdentifier": "home.continue", "Metadata": [film(s, 7.min(s.films.len() - 1))] } ] })),
        ("GET", ["hubs", "continueWatching"]) => container(json!({ "Hub": [ { "hubIdentifier": "home.movies.recent", "Metadata": [film(s, 0)] }, { "hubIdentifier": "home.continue", "Metadata": [film(s, 4.min(s.films.len() - 1)), episode(s, 2, 1)] } ] })),
        ("GET", ["library", "sections", "1", "all"]) if asked.text("type") == "1" && !asked.text("sort").is_empty() => {
            let these: Vec<Value> = (from..(from + limit).min(s.films.len())).map(|i| film(s, i)).collect();
            container(json!({ "totalSize": s.films.len(), "Metadata": these }))
        }
        // This one is too old to sort by episodes.
        ("GET", ["library", "sections", "2", "all"]) if asked.text("sort").starts_with("episode.") => Answer::status(400),
        ("GET", ["library", "sections", "2", "all"]) if asked.text("type") == "2" => container(json!({ "totalSize": 1, "Metadata": [ { "ratingKey": SHOW, "type": "show", "title": s.show.title, "year": s.show.year, "leafCount": 20, "viewedLeafCount": 10, "thumb": "/library/metadata/500/thumb/1", "art": "/library/metadata/500/art/1" } ] })),
        // Or to know the letters by their newer name.
        ("GET", ["library", "sections", "1", "firstCharacter"]) => {
            let mut letters: Vec<(String, usize)> = Vec::new();
            for f in &s.films {
                let letter = f.title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                match letters.last_mut().filter(|(l, _)| *l == letter) {
                    Some((_, n)) => *n += 1,
                    None => letters.push((letter, 1)),
                }
            }
            container(json!({ "size": letters.len(), "Directory": letters.iter().map(|(l, n)| json!({ "key": l, "title": l, "size": n })).collect::<Vec<_>>() }))
        }
        ("GET", ["library", "metadata", SHOW, "children"]) => container(json!({ "Metadata": (1..=2).map(|n| json!({ "ratingKey": (500 + n).to_string(), "type": "season", "title": format!("Season {n}"), "index": n, "parentRatingKey": SHOW, "leafCount": 10, "viewedLeafCount": if n == 1 { 10 } else { 0 }, "thumb": "/library/metadata/500/thumb/1" })).collect::<Vec<_>>() })),
        ("GET", ["library", "metadata", season @ ("501" | "502"), "children"]) => {
            let season = season.parse::<i64>().unwrap_or(501) - 500;
            container(json!({ "Metadata": (1..=10).map(|n| episode(s, season, n)).collect::<Vec<_>>() }))
        }
        ("GET", ["library", "metadata", key]) => item(s, key).map_or_else(|| Answer::status(404), |i| container(json!({ "Metadata": [i] }))),
        ("GET", ["status", "sessions"]) => {
            let these: Vec<Value> = s.tvs.iter().filter_map(|tv| {
                let p = tv.playing.as_ref()?;
                let mut now = item(s, &p.item)?;
                now["viewOffset"] = json!((position(p) * 1000.0) as i64);
                now["User"] = json!({ "id": number_of(&tv.user).to_string(), "title": tv.user });
                now["Session"] = json!({ "id": "x", "location": if tv.local { "lan" } else { "wan" } });
                now["Player"] = json!({ "title": tv.name, "address": tv.address, "local": tv.local, "machineIdentifier": tv.id, "product": tv.product, "platform": "Android", "state": if p.paused { "paused" } else { "playing" } });
                now["Media"] = json!([ { "Part": [ { "Stream": [
                    { "id": "20", "streamType": 1, "codec": "hevc" },
                    { "id": "21", "streamType": 2, "codec": "truehd", "channels": 8, "languageTag": "en", "extendedDisplayTitle": "English (TRUEHD Atmos 7.1)", "selected": p.audio == 21 },
                    { "id": "22", "streamType": 2, "codec": "ac3", "channels": 6, "languageCode": "nld", "selected": p.audio == 22 },
                    { "id": "31", "streamType": 3, "languageTag": "en", "selected": p.subtitle == 31 },
                ] } ] } ]);
                Some(now)
            }).collect();
            container(json!({ "Metadata": these }))
        }
        ("GET", ["clients"]) => container(json!({ "size": 0, "Server": s.tvs.iter().filter(|t| t.companion).map(|t| json!({ "name": t.name, "address": t.address, "machineIdentifier": t.id, "product": t.product, "protocolCapabilities": "timeline,playback,navigation,playqueues" })).collect::<Vec<_>>() })),
        ("POST", ["playQueues"]) if asked.text("uri").starts_with(&format!("server://{MACHINE}/com.plexapp.plugins.library/library/metadata/")) => container(json!({ "playQueueID": 9 })),
        ("GET", ["security", "token"]) => container(json!({ "token": "transient-1" })),
        ("GET", ["player", "playback", command]) => {
            let id = asked.headers.get("x-plex-target-client-identifier").cloned().unwrap_or_default();
            let known = item(s, asked.text("key").rsplit('/').next().unwrap_or_default()).is_some();
            let Some(tv) = s.tvs.iter_mut().find(|t| t.id == id && t.companion) else { return Answer::status(404) };
            if asked.number("commandID").is_none() {
                return Answer::status(400);
            }
            let offset = asked.number("offset").unwrap_or(0) as f64 / 1000.0;
            match (*command, &mut tv.playing) {
                ("playMedia", playing) if known && asked.text("containerKey").starts_with("/playQueues/9?") && asked.text("token") == "transient-1" => *playing = Some(Playing { item: asked.text("key").rsplit('/').next().unwrap_or_default().into(), position: offset, since: Instant::now(), paused: false, audio: 21, subtitle: 0 }),
                ("stop", playing) => *playing = None,
                ("pause", Some(p)) => (p.position, p.paused) = (position(p), true),
                ("play", Some(p)) => (p.since, p.paused) = (Instant::now(), false),
                ("seekTo", Some(p)) => (p.position, p.since) = (offset, Instant::now()),
                ("setStreams", Some(p)) => {
                    p.audio = asked.number("audioStreamID").map_or(p.audio, |n| n as i64);
                    p.subtitle = asked.number("subtitleStreamID").map_or(p.subtitle, |n| n as i64);
                }
                _ => return Answer::status(400),
            }
            s.told.push(command.to_string());
            Answer::said(200, "OK")
        }
        _ => Answer::status(404),
    }
}
