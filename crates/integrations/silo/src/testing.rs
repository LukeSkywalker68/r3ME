//! `FakeSilo`: a small in-process Silo server. It signs a remote in, lists a library, and has devices that take
//! titles, enough to test the driver and to try the app with no server at hand.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

pub const REFRESH: &str = "refresh-1";
/// The server's own id, by which a TV at home knows whose remote it is.
pub const IDENTITY: &str = "home";
pub const TV: &str = "Living room";
pub const FILMS: usize = 240;
pub const SERIES: &str = "show-1";
/// The fake device's own time to answer and to start or stop.
const ACT: Duration = Duration::from_millis(60);

/// A title for a library: a film, or a series.
#[derive(Debug, Clone, Default)]
pub struct Film {
    pub title: String,
    pub year: i64,
    pub minutes: i64,
    pub rating: f64,
    pub certificate: String,
    pub genres: Vec<String>,
    pub plot: String,
    /// Files in the picture folder: its poster, and its wide picture.
    pub file: String,
    pub wide: String,
    /// The id of the library it is in; one without is in every library of its kind.
    pub library: String,
}

/// A library, with a file in the picture folder when it has a picture of its own.
#[derive(Debug, Clone, Default)]
pub struct Shelf {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub picture: String,
}

struct State {
    films: Vec<Film>,
    shows: Vec<Film>,
    shelves: Vec<Shelf>,
    pictures: Option<PathBuf>,
    devices: Vec<Value>,
    /// Device id → when its position was true.
    since: BTreeMap<String, Instant>,
    operations: Vec<Value>,
    commands: Vec<Value>,
    calls: Vec<String>,
    approved: bool,
    signed_out: bool,
    access: u32,
    /// Files the TV cannot play.
    unsupported: Vec<String>,
    /// The TV is on the list, and takes no title.
    asleep: bool,
    pin: Option<String>,
    profile: String,
    parts_fail: bool,
    /// What it says it can do; without Redis it neither follows nor starts anything.
    redis: bool,
    code_sign_in: bool,
    /// The titles on the watchlist, from the first film on.
    watchlist: usize,
    /// What it asks a pause of, of so many seconds, the next time.
    busy: Option<(String, u64)>,
    /// The PIN's proof it takes.
    proof: String,
    heads: Vec<String>,
    /// The profiles lent to TVs.
    loans: Vec<String>,
    /// What a TV's code turns out to be for.
    code_is_for: String,
    /// What the account's profiles play: the session, the profile's id and its name.
    household: Vec<(String, String, String)>,
    /// Who watches live channels, and whether the account is an administrator's.
    live: Vec<Value>,
    admin: bool,
}

#[derive(Clone)]
pub struct FakeSilo {
    pub addr: SocketAddr,
    state: Arc<Mutex<State>>,
    revision: Arc<watch::Sender<i64>>,
}

type Answer = (u16, Value);

impl FakeSilo {
    pub async fn start() -> Self {
        Self::at("127.0.0.1:0", Vec::new(), None).await.expect("a free port")
    }

    /// On an address, with films and the folder their pictures are in; `FILMS` made-up ones when there are none.
    pub async fn at(addr: &str, films: Vec<Film>, pictures: Option<PathBuf>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        let made_up = (0..if films.is_empty() { FILMS } else { 0 }).map(|i| Film { title: format!("{}{:03}", (b'A' + (i * 26 / FILMS) as u8) as char, i), year: 1970 + (i % 50) as i64, minutes: 90 + (i % 60) as i64, rating: 7.5, certificate: "PG-13".into(), ..Default::default() });
        let mut all: Vec<Film> = films.into_iter().chain(made_up).collect();
        all.sort_by_key(|f| f.title.to_lowercase());
        let severance = Film { title: "Severance".into(), year: 2022, rating: 8.7, certificate: "TV-MA".into(), genres: vec!["Drama".into(), "Mystery".into()], plot: "Mark leads a team of office workers whose memories have been surgically divided between their work and personal lives.".into(), ..Default::default() };
        let shelves = [("1", "Movies", "movies"), ("2", "TV Shows", "series"), ("3", "Books", "ebooks")].map(|(id, name, kind)| Shelf { id: id.into(), name: name.into(), kind: kind.into(), picture: String::new() });
        let state = State { films: all, shows: vec![severance], shelves: shelves.to_vec(), pictures, devices: vec![json!({ "id": "tv", "name": TV, "platform": "tvos" })], since: BTreeMap::new(), operations: vec![], commands: vec![], calls: vec![], approved: false, signed_out: false, access: 0, unsupported: vec![], asleep: false, pin: None, profile: String::new(), parts_fail: false, redis: true, code_sign_in: true, watchlist: 0, busy: None, proof: "proof".into(), heads: vec![], loans: vec![], code_is_for: "remote_playback".into(), household: Vec::new(), live: Vec::new(), admin: false };
        let this = Self { addr: listener.local_addr()?, state: Arc::new(Mutex::new(state)), revision: Arc::new(watch::channel(1).0) };
        tokio::spawn({
            let this = this.clone();
            async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let this = this.clone();
                    tokio::spawn(async move { drop(this.serve(stream).await) });
                }
            }
        });
        Ok(this)
    }

    pub fn address(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Other libraries than the three it starts with, and other series than the one.
    pub fn stock(&self, shelves: Vec<Shelf>, shows: Vec<Film>) {
        let mut s = self.state();
        (s.shelves, s.shows) = (shelves, shows);
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// "POST /playback/remote/operations launch" and the like, in order.
    pub fn calls(&self) -> Vec<String> {
        self.state().calls.clone()
    }

    pub fn called(&self, what: &str) -> usize {
        self.state().calls.iter().filter(|c| c.contains(what)).count()
    }

    /// The user approves the code.
    pub fn approve(&self) {
        self.state().approved = true;
    }

    pub fn sign_out(&self) {
        let mut s = self.state();
        (s.signed_out, s.access) = (true, s.access + 1);
    }

    pub fn lock_profile(&self, pin: &str) {
        self.state().pin = Some(pin.into());
    }

    pub fn acted_as(&self) -> String {
        self.state().profile.clone()
    }

    /// The TV's Silo is not in front any more, which the server does not know yet.
    pub fn tv_asleep(&self) {
        self.state().asleep = true;
    }

    pub fn cannot_play(&self, file: &str) {
        self.state().unsupported.push(file.into());
    }

    /// From here on parts of a library beyond the first cannot be had, or can again.
    pub fn parts_fail(&self, yes: bool) {
        self.state().parts_fail = yes;
    }

    /// A session of one of the account's profiles.
    pub fn plays_for(&self, session: &str, profile: &str, name: &str) {
        self.state().household.push((session.into(), profile.into(), name.into()));
    }

    /// From here on the account is an administrator's, and these watch live channels.
    pub fn live(&self, viewers: Vec<Value>) {
        let mut s = self.state();
        (s.live, s.admin) = (viewers, true);
    }

    /// The profiles lent to TVs, each time one was.
    pub fn loans(&self) -> Vec<String> {
        self.state().loans.clone()
    }

    /// The code a TV shows is for this, and not for playing.
    pub fn code_is_for(&self, purpose: &str) {
        self.state().code_is_for = purpose.into();
    }

    /// The server has no Redis: it says that it cannot follow devices.
    pub fn no_redis(&self) {
        self.state().redis = false;
    }

    pub fn no_code_sign_in(&self) {
        self.state().code_sign_in = false;
    }

    pub fn watch_later(&self, films: usize) {
        self.state().watchlist = films;
    }

    /// The next request for this path is answered "too many", with how long to wait.
    pub fn busy(&self, path: &str, seconds: u64) {
        self.state().busy = Some((path.into(), seconds));
    }

    /// The proof of the PIN given out so far is no longer taken.
    pub fn forget_pin(&self) {
        self.state().proof = "proof-2".into();
    }

    /// The last request's head, as it came.
    pub fn last_head(&self) -> String {
        self.state().heads.last().cloned().unwrap_or_default()
    }

    /// The session the TV plays.
    pub fn session(&self) -> String {
        self.tv()["session_id"].as_str().unwrap_or_default().to_string()
    }

    /// The TV's app closes, or opens again.
    pub fn tv_on(&self, on: bool) {
        self.change(|s| {
            s.devices.retain(|d| d["id"] != "tv");
            if on {
                s.devices.push(json!({ "id": "tv", "name": TV, "platform": "tvos" }));
            }
        });
    }

    /// Something started on the TV itself.
    pub fn plays(&self, content: &str, position: f64) {
        self.change(|s| play(s, "tv", content, "11", position, json!({})));
    }

    /// Another device picks this remote for something to play.
    pub fn offer(&self) {
        self.change(|s| s.commands.push(json!({ "id": "c1", "action": "offer" })));
    }

    pub fn tv(&self) -> Value {
        self.state().devices.iter().find(|d| d["id"] == "tv").cloned().unwrap_or_default()
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state());
        self.revision.send_modify(|r| *r += 1);
    }

    fn later(&self, f: impl FnOnce(&mut State) + Send + 'static) {
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ACT).await;
            this.change(f);
        });
    }

    async fn serve(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            if stream.read(&mut byte).await? == 0 {
                return Ok(());
            }
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let header = |name: &str| head.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.to_string())).unwrap_or_default();
        let mut body = vec![0; header("content-length").parse().unwrap_or(0)];
        stream.read_exact(&mut body).await?;
        let mut line = head.lines().next().unwrap_or_default().split(' ');
        let (method, target) = (line.next().unwrap_or_default().to_string(), line.next().unwrap_or_default().to_string());
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        if let Some(file) = path.strip_prefix("/pictures/") {
            let bytes = self.state().pictures.as_ref().and_then(|p| std::fs::read(p.join(file)).ok());
            let status = if bytes.is_some() { "200 OK" } else { "404 Not Found" };
            let bytes = bytes.unwrap_or_default();
            stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).as_bytes()).await?;
            return stream.write_all(&bytes).await;
        }
        let path = path.strip_prefix("/api/v2").unwrap_or(path).to_string();
        let query: BTreeMap<String, String> = query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), v.replace("%20", " "))).collect();
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        let too_many = {
            let mut s = self.state();
            let action = body["action"].as_str().unwrap_or_default();
            s.calls.push(format!("{method} {path} {action}").trim().to_string());
            s.heads.push(head.clone());
            s.busy.take_if(|(what, _)| path == *what).map(|(_, wait)| wait)
        };
        if let Some(wait) = too_many {
            let text = json!({ "type": "https://siloserver.org/problems/rate_limited", "title": "Too many requests", "status": 429, "detail": "Slow down", "instance": path }).to_string();
            let answer = format!("HTTP/1.1 429 X\r\nRetry-After: {wait}\r\nContent-Type: application/problem+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            return stream.write_all(answer.as_bytes()).await;
        }
        let open = path.starts_with("/auth/") && !path.ends_with("/approve-handoff") || path == "/system/identity";
        let allowed = open || header("authorization") == format!("Bearer access-{}", self.state().access);
        let (status, answer) = if !allowed {
            (401, json!({ "detail": "Sign in" }))
        } else {
            if !open {
                self.state().profile = header("x-profile-id");
            }
            let proof = header("x-profile-token");
            let locked = self.state().pin.is_some() && self.state().profile == "p1" && proof != self.state().proof && !path.starts_with("/profiles");
            if locked && !open { (403, json!({ "type": "https://siloserver.org/problems/profile_verification_required", "title": "PIN", "status": 403, "detail": "PIN" })) } else { self.answer(&method, &path, &query, &body).await }
        };
        let text = answer.to_string();
        stream.write_all(format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes()).await
    }

    async fn answer(&self, method: &str, path: &str, query: &BTreeMap<String, String>, body: &Value) -> Answer {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let picture = |file: &str| if file.is_empty() { String::new() } else { format!("/pictures/{file}") };
        let title = |f: &Film| json!({ "title": f.title, "year": f.year, "overview": f.plot, "genres": f.genres, "content_rating": f.certificate, "rating_imdb": f.rating, "poster_url": picture(&f.file), "backdrop_url": picture(if f.wide.is_empty() { &f.file } else { &f.wide }) });
        let with = |mut of: Value, more: Value| {
            if let (Some(of), Value::Object(more)) = (of.as_object_mut(), more) {
                of.extend(more);
            }
            of
        };
        let film = |s: &State, i: usize| with(title(&s.films[i]), json!({ "content_id": format!("film-{i}"), "type": "movie", "runtime": s.films[i].minutes, "user_state": { "played": false } }));
        let show_poster = |s: &State| picture(&s.shows.iter().chain(&s.films).find(|f| !f.file.is_empty()).map(|f| f.file.clone()).unwrap_or_default());
        let show = |s: &State, i: usize| with(title(&s.shows[i]), json!({ "content_id": format!("show-{}", i + 1), "type": "series", "poster_url": show_poster(s), "user_state": { "watched_count": 9, "unplayed_count": 10 } }));
        // The titles of one library, by their places among all of its kind.
        let on = |all: &[Film], library: &str| -> Vec<usize> { (0..all.len()).filter(|i| all[*i].library.is_empty() || all[*i].library == library).collect() };
        let number = |key: &str, or: usize| query.get(key).and_then(|v| v.parse().ok()).unwrap_or(or);
        match (method, parts.as_slice()) {
            ("GET", ["system", "identity"]) => (200, json!({ "server_id": IDENTITY })),
            ("GET", ["auth", "device", "capability"]) => {
                let state = if self.state().code_sign_in { "available" } else { "disabled" };
                (200, json!({ "state": state, "revision": "1", "protocol_versions": [1], "cancel": true, "jellyfin_quick_connect": false, "opened_signal": true, "preapprove": false, "remote_playback_handoff": true, "session_binding": true }))
            }
            ("GET", ["playback", "capabilities"]) => {
                let features = if self.state().redis { json!(["remote_devices_v1", "playback_launch_v1"]) } else { json!([]) };
                (200, json!({ "state": "available", "allowed": true, "revision": "1", "protocol_versions": [2], "deliveries": ["direct"], "features": features }))
            }
            ("GET", ["catalog", "search", "capabilities"]) => (200, json!({ "state": "available", "allowed": true, "revision": "1", "letter_index": true })),
            ("GET", ["home", "capabilities"]) => (200, json!({ "state": "available", "allowed": true, "revision": "1", "row_item_limit_max": 100 })),
            ("POST", ["auth", "device", "start"]) => (201, json!({ "device_code": "dev", "user_code": "4821-7730", "interval": 1, "expires_in": 900, "verification_uri": format!("{}/activate", self.address()), "verification_uri_complete": format!("{}/activate?code=48217730", self.address()) })),
            ("POST", ["auth", "device", "poll"]) => match self.state().approved {
                true => (200, json!({ "status": "approved", "poll_after": 1, "tokens": { "access_token": "access-0", "refresh_token": REFRESH, "expires_in": 28800 } })),
                false => (200, json!({ "status": "pending", "poll_after": 1 })),
            },
            ("POST", ["auth", "device", "cancel"]) => (200, json!({ "status": "canceled" })),
            ("GET", ["auth", "device"]) => (200, json!({ "status": "pending", "user_code": query.get("code"), "match_code": "warm pony", "client_purpose": self.state().code_is_for, "temporary": true, "device_name": "TV" })),
            ("POST", ["auth", "device", "approve-handoff"]) => {
                let mut s = self.state();
                let profile = s.profile.clone();
                s.loans.push(profile);
                (200, json!({ "status": "approved" }))
            }
            ("GET", ["account", "me"]) => (200, json!({ "id": "7", "username": "luke", "role": if self.state().admin { "admin" } else { "user" } })),
            // For an administrator's first profile alone.
            ("GET", ["admin", "tv", "streams"]) if !self.state().admin || self.state().profile != "p1" => (403, json!({ "type": "https://siloserver.org/problems/permission_denied", "status": 403, "detail": "Admin access required" })),
            ("GET", ["admin", "tv", "streams"]) => (200, json!({ "ingests": [], "viewers": self.state().live.clone() })),
            ("POST", ["auth", "refresh"]) => {
                let s = self.state();
                if s.signed_out || !body["refresh_token"].as_str().is_some_and(|t| t.starts_with("refresh-")) {
                    return (401, json!({ "detail": "Session over" }));
                }
                (200, json!({ "access_token": format!("access-{}", s.access), "refresh_token": "refresh-2", "expires_in": 28800 }))
            }
            ("GET", ["profiles"]) => (200, json!({ "items": [ { "id": "p2", "name": "Kids" }, { "id": "p1", "name": "Luke", "is_primary": true, "has_pin": self.state().pin.is_some() } ] })),
            // For the first profile alone.
            ("GET", ["profiles", "household", "sessions"]) if self.state().profile != "p1" || self.state().pin.is_some() => (403, json!({ "type": "https://siloserver.org/problems/permission_denied", "status": 403, "detail": "Not for this profile" })),
            ("GET", ["profiles", "household", "sessions"]) => {
                let all: Vec<Value> = self.state().household.iter().map(|(id, profile, name)| json!({ "id": id, "user_id": "7", "username": "luke", "profile_id": profile, "profile_name": name })).collect();
                (200, json!({ "items": all }))
            }
            ("POST", ["profiles", _, "verify-pin"]) => {
                let right = self.state().pin.as_deref() == body["pin"].as_str();
                (200, json!({ "valid": right, "profile_token": right.then_some(self.state().proof.clone()), "expires_at": null }))
            }
            ("GET", ["user", "libraries"]) => {
                let shelves: Vec<Value> = self.state().shelves.iter().map(|l| json!({ "id": l.id, "name": l.name, "type": l.kind, "poster_url": picture(&l.picture) })).collect();
                (200, json!({ "items": shelves }))
            }
            ("GET", ["home", "layout"]) => (200, json!({ "sections": [ { "id": "row-1", "section_type": "recently_added" }, { "id": "row-2", "section_type": "continue_watching" } ] })),
            ("GET", ["home", "sections", "row-2", "items"]) => {
                let s = self.state();
                let mut started = film(&s, 4.min(s.films.len() - 1));
                (started["position_seconds"], started["duration_seconds"]) = (json!(1800), json!(6000));
                let episode = json!({ "content_id": "ep-1-2", "type": "episode", "title": "Half Loop", "series_title": s.shows[0].title, "series_id": SERIES, "season_number": 1, "episode_number": 2, "series_poster_url": show_poster(&s), "series_backdrop_url": picture(&s.shows[0].wide), "poster_url": "/pictures/still.jpg", "poster_is_episode_still": true, "position_seconds": 600, "duration_seconds": 3000 });
                (200, json!({ "items": [episode, started], "total_count": 2 }))
            }
            ("GET", ["catalog"]) if query.get("source").is_some_and(|s| s == "watchlist") => {
                let (from, limit, s) = (number("cursor", 0), number("limit", 50), self.state());
                let to = (from + limit).min(s.watchlist);
                let items: Vec<Value> = (from..to).map(|i| film(&s, i)).collect();
                let more = to < s.watchlist;
                let page = if more { json!({ "has_more": true, "next_cursor": to.to_string() }) } else { json!({ "has_more": false }) };
                (200, json!({ "items": items, "total": s.watchlist, "page": page }))
            }
            ("GET", ["catalog"]) if query.get("type").is_some_and(|t| t == "series") => {
                let s = self.state();
                let mine = on(&s.shows, query.get("library_id").map_or("", String::as_str));
                let items: Vec<Value> = mine.iter().take(number("limit", 50)).map(|i| show(&s, *i)).collect();
                (200, json!({ "items": items, "total": mine.len() }))
            }
            ("GET", ["catalog"]) if query.contains_key("seek") && self.state().parts_fail => (400, json!({ "detail": "The cursor has expired" })),
            ("GET", ["catalog"]) => {
                let (from, limit, s) = (number("seek", 0), number("limit", 50), self.state());
                let mine = on(&s.films, query.get("library_id").map_or("", String::as_str));
                let items: Vec<Value> = mine.iter().skip(from).take(limit).map(|i| film(&s, *i)).collect();
                (200, json!({ "items": items, "total": mine.len(), "window_cursor": "window" }))
            }
            ("POST", ["catalog", "letters"]) => {
                let s = self.state();
                let mut runs: Vec<Value> = Vec::new();
                let mine = on(&s.films, body["library_id"].as_str().unwrap_or_default());
                for (i, f) in mine.iter().map(|i| &s.films[*i]).enumerate() {
                    let letter = f.title.chars().next().filter(|c| c.is_ascii_alphabetic()).map_or("#".to_string(), |c| c.to_ascii_uppercase().to_string());
                    if runs.last().is_none_or(|r| r["letter"] != letter) {
                        runs.push(json!({ "letter": letter, "position": i }));
                    }
                }
                (200, json!({ "total": mine.len(), "letters": [], "runs": runs }))
            }
            ("GET", ["catalog", "series", _, "seasons"]) => {
                let poster = show_poster(&self.state());
                (200, json!({ "items": [ { "season_number": 1, "title": "Season 1", "episode_count": 9, "poster_url": poster, "user_data": { "watched_count": 9, "unplayed_count": 0 } }, { "season_number": 2, "title": "Season 2", "episode_count": 10, "poster_url": poster, "user_data": { "watched_count": 0, "unplayed_count": 10 } } ] }))
            }
            ("GET", ["catalog", "series", _, "seasons", n, "episodes"]) => {
                let season: i64 = n.parse().unwrap_or(1);
                let still = show_poster(&self.state());
                let episodes: Vec<Value> = (1..=if season == 1 { 9 } else { 10 }).map(|e| json!({ "content_id": format!("ep-{season}-{e}"), "season_number": season, "episode_number": e, "title": if e == 2 { "Half Loop".to_string() } else { format!("Episode title {e}") }, "runtime": 50, "overview": "The team trains a new hire.", "still_url": still, "user_data": { "played": season == 1 && e < 3 } })).collect();
                (200, json!({ "items": episodes }))
            }
            ("GET", ["catalog", "items", id]) => {
                let files = |ids: &[&str], seconds: i64| -> Vec<Value> {
                    ids.iter().map(|id| json!({ "file_id": id, "duration": seconds, "audio_tracks": [ { "codec": "truehd", "channels": 8, "language": "en", "title": "Atmos", "default": true }, { "codec": "ac3", "channels": 6, "language": "nl" } ], "subtitle_tracks": [ { "language": "en" }, { "language": "nl", "external": true } ] })).collect()
                };
                let s = self.state();
                if let Some(i) = id.strip_prefix("film-").and_then(|i| i.parse::<usize>().ok()).filter(|i| *i < s.films.len()) {
                    let mut f = film(&s, i);
                    f["versions"] = json!(files(&["11", "12"], s.films[i].minutes * 60));
                    f["user_data"] = json!({ "position_seconds": if i == 4 { 1800 } else { 0 } });
                    return (200, f);
                }
                let numbers: Vec<i64> = id.split('-').skip(1).filter_map(|n| n.parse().ok()).collect();
                match numbers.as_slice() {
                    [season, episode] => (200, json!({ "content_id": id, "type": "episode", "title": if *episode == 2 { "Half Loop" } else { "Another one" }, "series_id": SERIES, "series_title": "Severance", "season_number": season, "episode_number": episode, "series_poster_url": show_poster(&s), "versions": files(&["11"], 3000) })),
                    _ => (404, json!({ "detail": "No such title" })),
                }
            }
            ("POST", ["playback", "remote", "sync"]) => {
                let wait = Duration::from_millis(body["wait_ms"].as_u64().unwrap_or(0));
                let known = body["revision"].as_i64().unwrap_or(0);
                let mut revision = self.revision.subscribe();
                if self.state().commands.is_empty() {
                    let _ = tokio::time::timeout(wait, revision.wait_for(|r| *r != known)).await;
                }
                (200, self.snapshot())
            }
            ("POST", ["playback", "remote", "responses"]) => {
                self.change(|s| s.commands.retain(|c| c["id"] != body["command_id"]));
                (200, self.snapshot())
            }
            ("POST", ["playback", "remote", "operations"]) => self.operate(body),
            _ => (404, json!({ "detail": format!("The fake has no {method} {path}") })),
        }
    }

    fn operate(&self, body: &Value) -> Answer {
        let id = body["id"].as_str().unwrap_or_default().to_string();
        let action = body["action"].as_str().unwrap_or_default().to_string();
        if action == "launch" {
            let target = body["target_ids"][0].as_str().unwrap_or_default().to_string();
            let known = self.state().devices.iter().find(|d| d["id"] == target.as_str()).cloned();
            match known {
                None => return (404, json!({ "detail": "The device or command is no longer available." })),
                Some(d) if d["session_id"].is_string() => return (409, json!({ "detail": "Playback changed. Refresh the device list." })),
                Some(_) => {}
            }
            self.change(|s| s.operations.push(json!({ "id": id, "action": action, "status": "pending" })));
            let body = body.clone();
            self.later(move |s| {
                let file = body["file_id"].as_str().unwrap_or_default().to_string();
                let why = if s.asleep { "timeout" } else { "version_unsupported" };
                let failed = s.asleep || s.unsupported.contains(&file);
                if let Some(op) = s.operations.iter_mut().find(|o| o["id"] == id.as_str()) {
                    op["status"] = json!(if failed { "failed" } else { "completed" });
                    op["reason"] = json!(if failed { why } else { "" });
                }
                if !failed {
                    play(s, &target, body["content_id"].as_str().unwrap_or_default(), &file, body["position"].as_f64().unwrap_or(0.0), body.clone());
                }
            });
            return (200, self.snapshot());
        }
        let source = body["source_id"].as_str().unwrap_or_default().to_string();
        let current = self.state().devices.iter().any(|d| d["id"] == source.as_str() && d["session_id"].is_string() && d["session_id"] == body["session_id"]);
        if !current {
            return (409, json!({ "detail": "Playback changed. Refresh the device list." }));
        }
        let apply = {
            let (action, position) = (action.clone(), body["position"].as_f64());
            move |s: &mut State| {
                let at = position_now(s, &source);
                let State { devices, since, .. } = s;
                let Some(d) = devices.iter_mut().find(|d| d["id"] == source.as_str()) else { return };
                since.insert(source.clone(), Instant::now());
                d["position"] = json!(position.unwrap_or(at));
                match action.as_str() {
                    "pause" => d["paused"] = json!(true),
                    "play" => d["paused"] = json!(false),
                    "stop_all" => *d = json!({ "id": d["id"], "name": d["name"], "platform": d["platform"] }),
                    _ => {}
                }
            }
        };
        self.state().operations.push(json!({ "id": id, "action": action, "status": "completed" }));
        if action == "stop_all" { self.later(apply) } else { self.change(apply) }
        (200, self.snapshot())
    }

    fn snapshot(&self) -> Value {
        let s = self.state();
        let mut devices = vec![json!({ "id": "me", "name": "Remote", "platform": "android" })];
        for d in &s.devices {
            let mut d = d.clone();
            if d["session_id"].is_string() {
                d["position"] = json!(position_now(&s, d["id"].as_str().unwrap_or_default()));
            }
            devices.push(d);
        }
        json!({ "self_id": "me", "revision": *self.revision.borrow(), "server_ms": 0, "devices": devices, "groups": [], "commands": s.commands, "operations": s.operations })
    }
}

fn position_now(s: &State, id: &str) -> f64 {
    let Some(d) = s.devices.iter().find(|d| d["id"] == id) else { return 0.0 };
    let ran = s.since.get(id).filter(|_| d["paused"] != true).map_or(0.0, |t| t.elapsed().as_secs_f64());
    d["position"].as_f64().unwrap_or(0.0) + ran
}

fn play(s: &mut State, device: &str, content: &str, file: &str, position: f64, with: Value) {
    s.since.insert(device.to_string(), Instant::now());
    let session = format!("session-{}", s.calls.len());
    if let Some(d) = s.devices.iter_mut().find(|d| d["id"] == device) {
        (d["session_id"], d["content_id"], d["file_id"], d["position"], d["paused"]) = (json!(session), json!(content), json!(file), json!(position), json!(false));
        for key in ["audio_track_id", "subtitle_track_id", "subtitles_off"] {
            if !with[key].is_null() {
                d[key] = with[key].clone();
            }
        }
    }
}
