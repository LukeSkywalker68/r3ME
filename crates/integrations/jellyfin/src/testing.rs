//! A made-up Jellyfin, or Emby, in this process: 120 films and a series, three users, and TVs that play what they are
//! told. Like the real ones it wants a login for everything but signing in, tells an administrator of everybody's
//! devices, and lets nobody else into another's library. Each of the two has addresses the other has not.

use crate::api::Flavour;
use serde_json::{json, Value};
use shelf::testing::{Answer, Asked, Site};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

pub const USER: &str = "luke";
pub const PASSWORD: &str = "secret";
pub const USER_ID: &str = "4ed1b8b42a7c4ea682f0fe5d08d4e278";
/// Those who use the server besides, each with an id of their own.
pub const OTHERS: [(&str, &str); 2] = [("Leia", "4ed1b8b42a7c4ea682f0fe5d08d4e001"), ("Han", "4ed1b8b42a7c4ea682f0fe5d08d4e002")];
pub const TOKEN: &str = "token-1";
pub const FILMS: usize = 120;
const TICKS: f64 = 10_000_000.0;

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
    /// Who is signed in there.
    pub user: String,
    pub client: String,
    pub address: String,
    pub remote_control: bool,
    pub playing: Option<Playing>,
    /// For how many seconds nobody has used it.
    pub idle: usize,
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
    pub shows: Vec<Film>,
    pub tvs: Vec<Tv>,
    /// What the TVs were told, in order.
    pub told: Vec<String>,
    pub token: String,
    pub quick_connect: bool,
    /// Somebody has approved the code.
    pub approved: bool,
    /// The one who signs in here is an administrator.
    pub admin: bool,
}

#[derive(Clone)]
pub struct FakeJellyfin {
    flavour: Flavour,
    state: Arc<Mutex<State>>,
    site: Arc<Site>,
}

fn film_id(i: usize) -> String {
    format!("{i:032x}")
}

fn position(p: &Playing) -> f64 {
    p.position + if p.paused { 0.0 } else { p.since.elapsed().as_secs_f64() }
}

const SHOW: &str = "5e000000000000000000000000000001";

fn episode_id(season: usize, n: usize) -> String {
    format!("e{season:03}{n:028}")
}

fn film(s: &State, i: usize) -> Value {
    let f = &s.films[i];
    json!({
        "Id": film_id(i), "Name": f.title, "Type": "Movie", "MediaType": "Video", "ProductionYear": f.year, "RunTimeTicks": (f.minutes as f64 * 60.0 * TICKS) as i64, "CommunityRating": f.rating, "OfficialRating": f.certificate,
        "Genres": f.genres, "Overview": f.plot, "ImageTags": { "Primary": "p" }, "BackdropImageTags": ["b"], "UserData": { "PlaybackPositionTicks": if i == 4 { (1800.0 * TICKS) as i64 } else { 0 }, "Played": i == 2 }
    })
}

fn show(s: &State) -> Value {
    json!({ "Id": SHOW, "Name": s.shows[0].title, "Type": "Series", "ProductionYear": s.shows[0].year, "ImageTags": { "Primary": "p" }, "BackdropImageTags": ["b"], "UserData": { "UnplayedItemCount": 10, "PlayedPercentage": 50.0 } })
}

fn episode(s: &State, season: usize, n: usize) -> Value {
    json!({
        "Id": episode_id(season, n), "Name": format!("Part {n}"), "Type": "Episode", "MediaType": "Video", "SeriesId": SHOW, "SeriesName": s.shows[0].title, "SeasonId": format!("5a{season:030}"), "IndexNumber": n, "ParentIndexNumber": season,
        "RunTimeTicks": (3000.0 * TICKS) as i64, "ImageTags": { "Primary": "still" }, "SeriesPrimaryImageTag": "p", "ParentBackdropItemId": SHOW, "ParentBackdropImageTags": ["b"], "UserData": { "Played": season == 1 }
    })
}

fn item(s: &State, id: &str) -> Option<Value> {
    if let Some(i) = (0..s.films.len()).find(|i| film_id(*i) == id) {
        return Some(film(s, i));
    }
    (1..=2).flat_map(|season| (1..=10).map(move |n| (season, n))).find(|(season, n)| episode_id(*season, *n) == id).map(|(season, n)| episode(s, season, n))
}

fn streams() -> Value {
    json!([
        { "Index": 0, "Type": "Video", "Codec": "hevc" },
        { "Index": 1, "Type": "Audio", "Codec": "truehd", "Language": "eng", "Title": "Atmos", "DisplayTitle": "English - TrueHD Atmos - 7.1", "Channels": 8 },
        { "Index": 2, "Type": "Audio", "Codec": "ac3", "Language": "nld", "Channels": 6 },
        { "Index": 3, "Type": "Subtitle", "Language": "eng" },
        { "Index": 4, "Type": "Subtitle", "Language": "nld", "IsForced": true },
    ])
}

fn page(items: Vec<Value>, total: usize) -> Answer {
    Answer::json(&json!({ "Items": items, "TotalRecordCount": total, "StartIndex": 0 }))
}

impl FakeJellyfin {
    pub async fn start(flavour: Flavour) -> Self {
        Self::at("127.0.0.1:0", flavour, Vec::new(), None).await.expect("a free port")
    }

    /// With films of one's own, whose pictures are in the folder `pictures`.
    pub async fn at(addr: &str, flavour: Flavour, films: Vec<Film>, pictures: Option<String>) -> std::io::Result<Self> {
        let made_up = (0..if films.is_empty() { FILMS } else { 0 }).map(|i| Film { title: format!("{} film {i:03}", (b'A' + (i * 26 / FILMS) as u8) as char), year: 1970 + (i % 50) as i64, minutes: 100, rating: 7.5, certificate: "PG-13".into(), genres: vec!["Drama".into()], ..Default::default() });
        let films: Vec<Film> = films.into_iter().chain(made_up).collect();
        let shows = vec![Film { title: "Severance".into(), year: 2022, file: films[0].file.clone(), wide: films[0].wide.clone(), ..Default::default() }];
        let state = Arc::new(Mutex::new(State { films, shows, tvs: Vec::new(), told: Vec::new(), token: TOKEN.into(), quick_connect: true, approved: false, admin: true }));
        let site = {
            let state = state.clone();
            Site::at(addr, move |asked| answer(flavour, &mut state.lock().unwrap(), asked, pictures.as_deref())).await?
        };
        Ok(Self { flavour, state, site: Arc::new(site) })
    }

    pub fn flavour(&self) -> Flavour {
        self.flavour
    }

    pub fn address(&self) -> String {
        self.site.address()
    }

    pub fn asked(&self) -> Vec<String> {
        self.site.asked()
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// A TV with the app open.
    pub fn tv(&self, name: &str, address: &str) {
        self.tv_of(USER, name, address);
    }

    /// One that somebody is signed in to.
    pub fn tv_of(&self, user: &str, name: &str, address: &str) {
        let client = if self.flavour == Flavour::Jellyfin { "Jellyfin Android TV" } else { "Emby for Android TV" };
        let mut s = self.state();
        let id = format!("session-{}", s.tvs.len() + 1);
        s.tvs.push(Tv { id, name: name.into(), user: user.into(), client: client.into(), address: address.into(), remote_control: true, playing: None, idle: 0 });
    }
}

impl FakeJellyfin {
    /// The film of this number plays on a TV, from this second on.
    pub fn plays(&self, tv: &str, film: usize, position: f64) {
        self.play_where(|t| t.name == tv, film, position);
    }

    /// The same wherever this user is signed in.
    pub fn plays_for(&self, user: &str, film: usize, position: f64) {
        self.play_where(|t| t.user == user, film, position);
    }

    fn play_where(&self, which: impl Fn(&Tv) -> bool, film: usize, position: f64) {
        self.state().tvs.iter_mut().filter(|t| which(t)).for_each(|t| t.playing = Some(Playing { item: film_id(film), position, since: Instant::now(), paused: false, audio: 1, subtitle: -1 }));
    }
}

fn user(s: &State, name: &str) -> Value {
    json!({ "Id": id_of(name), "Name": name, "Policy": { "IsAdministrator": name == USER && s.admin, "IsDisabled": false } })
}

fn id_of(user: &str) -> &'static str {
    OTHERS.iter().find(|(name, _)| *name == user).map_or(USER_ID, |(_, id)| id)
}

fn signed_in(s: &State) -> Answer {
    Answer::json(&json!({ "User": user(s, USER), "AccessToken": s.token, "ServerId": "server" }))
}

fn answer(flavour: Flavour, s: &mut State, mut asked: Asked, pictures: Option<&str>) -> Answer {
    let emby = flavour == Flavour::Emby;
    if emby {
        // Its names begin with a capital.
        asked.query = asked.query.into_iter().filter(|(k, _)| k.starts_with(|c: char| c.is_ascii_uppercase())).map(|(k, v)| (k[..1].to_ascii_lowercase() + &k[1..], v)).collect();
    }
    let parts = asked.parts();
    let who = asked.headers.get(if emby { "x-emby-authorization" } else { "authorization" }).cloned().unwrap_or_default();
    if let ["Items", id, "Images", kind, ..] = parts[..] {
        // Pictures need no login.
        let file = (0..s.films.len()).find(|i| film_id(*i) == id).map(|i| &s.films[i]).unwrap_or(&s.shows[0]);
        let file = if kind == "Backdrop" && !file.wide.is_empty() { &file.wide } else { &file.file };
        return pictures.and_then(|dir| std::fs::read(format!("{dir}/{file}")).ok()).map_or_else(|| Answer::status(404), Answer::picture);
    }
    if !who.contains("DeviceId=\"") || !who.contains("Client=\"r3ME\"") {
        return Answer::said(400, "Who asks?");
    }
    match (asked.method.as_str(), parts.as_slice()) {
        ("GET", ["QuickConnect", "Enabled"]) if !emby => return Answer::json(&json!(s.quick_connect)),
        ("POST", ["QuickConnect", "Initiate"]) if !emby => return if s.quick_connect { Answer::json(&json!({ "Authenticated": false, "Secret": "secret-1", "Code": "482177" })) } else { Answer::status(401) },
        ("GET", ["QuickConnect", "Connect"]) if !emby => return if asked.text("secret") == "secret-1" { Answer::json(&json!({ "Authenticated": s.approved, "Secret": "secret-1", "Code": "482177" })) } else { Answer::status(404) },
        ("POST", ["Users", "AuthenticateWithQuickConnect"]) if !emby => return if s.approved && asked.body["Secret"] == "secret-1" { signed_in(s) } else { Answer::status(401) },
        ("POST", ["Users", "AuthenticateByName"]) => return if asked.body["Username"] == USER && asked.body["Pw"] == PASSWORD { signed_in(s) } else { Answer::status(401) },
        _ => {}
    }
    let token = if emby { asked.headers.get("x-emby-token").cloned().unwrap_or_default() } else { who.split("Token=\"").nth(1).unwrap_or_default().trim_end_matches('"').to_string() };
    if token != s.token {
        return Answer::status(401);
    }
    // What is the user's is under the user with Emby, and says so in the query with Jellyfin.
    let whose = match parts.as_slice() {
        ["Users", id, ..] if emby => *id,
        _ => asked.text("userId"),
    };
    let is_other = OTHERS.iter().any(|(_, id)| *id == whose);
    if is_other && !s.admin {
        return Answer::status(403);
    }
    let is_user = whose == USER_ID || is_other;
    let mine: Vec<&str> = match parts.as_slice() {
        ["Users", _, rest @ ..] if emby && is_user => rest.to_vec(),
        ["UserViews"] if !emby && is_user => vec!["Views"],
        ["UserItems", "Resume"] if !emby && is_user => vec!["Items", "Resume"],
        ["Items", rest @ ..] if !emby && is_user => [&["Items"], rest].concat(),
        _ => vec!["-"],
    };
    let titles = |s: &State, range: std::ops::Range<usize>| range.map(|i| film(s, i)).collect::<Vec<_>>();
    match (asked.method.as_str(), mine.as_slice(), parts.as_slice()) {
        ("GET", [], _) | ("GET", _, ["Users", "Me"]) if emby == mine.is_empty() => Answer::json(&user(s, USER)),
        ("GET", _, ["Users"]) => Answer::json(&json!([USER].into_iter().chain(OTHERS.map(|(name, _)| name)).map(|name| user(s, name)).collect::<Vec<_>>())),
        // Each has started something else.
        ("GET", ["Items", "Resume"], _) if is_other => page(vec![film(s, 7.min(s.films.len() - 1))], 1),
        ("GET", ["Views"], _) => page(
            vec![
                json!({ "Id": "11111111111111111111111111111111", "Name": "Movies", "Type": "CollectionFolder", "CollectionType": "movies", "ImageTags": { "Primary": "c" } }),
                json!({ "Id": "22222222222222222222222222222222", "Name": "Shows", "Type": "CollectionFolder", "CollectionType": "tvshows", "ImageTags": {} }),
                json!({ "Id": "33333333333333333333333333333333", "Name": "Music", "Type": "CollectionFolder", "CollectionType": "music" }),
            ],
            3,
        ),
        ("GET", ["Items", "Resume"], _) => page(vec![film(s, 4.min(s.films.len() - 1)), episode(s, 2, 1)], 2),
        ("GET", ["Items"], _) => {
            let limit = asked.number("limit").unwrap_or(100);
            if asked.text("isFavorite") == "true" {
                return page(Vec::new(), 0);
            }
            match asked.text("parentId") {
                "11111111111111111111111111111111" => {
                    let before = asked.text("nameLessThan");
                    let last = if before.is_empty() { s.films.len() } else { s.films.iter().filter(|f| f.title.to_lowercase() < before.to_lowercase()).count() };
                    let from = asked.number("startIndex").unwrap_or(0);
                    page(titles(s, from.min(last)..(from + limit).min(last)), last)
                }
                "22222222222222222222222222222222" => page(vec![show(s)], 1),
                _ => Answer::said(400, "No such library"),
            }
        }
        ("GET", ["Items", id], _) => item(s, id).map_or_else(|| Answer::status(404), |i| Answer::json(&i)),
        ("GET", _, ["Shows", "NextUp"]) if is_user => page(vec![episode(s, 2, 1)], 1),
        ("GET", _, ["Shows", SHOW, "Seasons"]) if is_user => {
            let season = |n: usize, left: usize| json!({ "Id": format!("5a{n:030}"), "Name": format!("Season {n}"), "Type": "Season", "IndexNumber": n, "SeriesId": SHOW, "SeriesName": s.shows[0].title, "ChildCount": 10, "SeriesPrimaryImageTag": "p", "UserData": { "UnplayedItemCount": left } });
            page(vec![season(1, 0), season(2, 10)], 2)
        }
        ("GET", _, ["Shows", SHOW, "Episodes"]) if is_user => {
            let all = (1..=2).flat_map(|season| (1..=10).map(move |n| (season, n)));
            let from = asked.text("startItemId");
            let season = asked.text("seasonId");
            let these: Vec<Value> = all.skip_while(|(season, n)| !from.is_empty() && episode_id(*season, *n) != from).filter(|(n, _)| season.is_empty() || season == format!("5a{n:030}")).take(asked.number("limit").unwrap_or(100)).map(|(season, n)| episode(s, season, n)).collect();
            page(these, 20)
        }
        ("GET", _, ["Sessions"]) => {
            let within = asked.number("activeWithinSeconds").unwrap_or(usize::MAX);
            // The time as the server has it: seconds into the last day of 2026.
            let at = |idle: usize| format!("2026-12-31T{:02}:{:02}:{:02}.1234567Z", (86_399 - idle) / 3600, (86_399 - idle) / 60 % 60, (86_399 - idle) % 60);
            let tvs = s.tvs.iter().filter(|tv| tv.idle <= within && (s.admin || tv.user == USER)).map(|tv| {
                let mut it = json!({ "Id": tv.id, "UserId": id_of(&tv.user), "UserName": tv.user, "AdditionalUsers": [], "DeviceName": tv.name, "DeviceId": tv.id, "Client": tv.client, "LastActivityDate": at(tv.idle), "RemoteEndPoint": tv.address, "SupportsRemoteControl": tv.remote_control, "PlayableMediaTypes": ["Audio", "Video"], "PlayState": {} });
                if let Some(p) = &tv.playing {
                    let mut now = item(s, &p.item).unwrap_or_default();
                    now["MediaStreams"] = streams();
                    it["NowPlayingItem"] = now;
                    it["PlayState"] = json!({ "PositionTicks": (position(p) * TICKS) as i64, "IsPaused": p.paused, "AudioStreamIndex": p.audio, "SubtitleStreamIndex": p.subtitle });
                }
                it
            });
            // The remote itself is there too.
            let me = json!({ "Id": "me", "UserId": USER_ID, "UserName": USER, "DeviceName": "Unfolded Circle Remote", "DeviceId": who.split("DeviceId=\"").nth(1).and_then(|d| d.split('"').next()), "Client": "r3ME", "LastActivityDate": at(0), "PlayState": {} });
            Answer::json(&json!(tvs.chain([me]).collect::<Vec<_>>()))
        }
        ("POST", _, ["Sessions", id, rest @ ..]) => {
            let known = item(s, asked.text("itemIds")).is_some();
            let Some(tv) = s.tvs.iter_mut().find(|t| t.id == *id) else { return Answer::said(404, "No such session") };
            if !tv.remote_control {
                return Answer::said(400, "This session cannot be controlled");
            }
            let ticks = |key: &str| asked.text(key).parse::<f64>().unwrap_or(0.0) / TICKS;
            let what = match rest {
                ["Playing"] if asked.text("playCommand") == "PlayNow" && known => {
                    tv.playing = Some(Playing { item: asked.text("itemIds").into(), position: ticks("startPositionTicks"), since: Instant::now(), paused: false, audio: 1, subtitle: -1 });
                    format!("plays {} at {}", asked.text("itemIds").trim_start_matches('0'), ticks("startPositionTicks"))
                }
                ["Playing", command] => {
                    if emby && asked.body["Command"] != *command {
                        return Answer::said(400, "Say it in the body too");
                    }
                    match (*command, &mut tv.playing) {
                        ("Stop", playing) => *playing = None,
                        ("Pause", Some(p)) => (p.position, p.paused) = (position(p), true),
                        ("Unpause", Some(p)) => (p.since, p.paused) = (Instant::now(), false),
                        ("Seek", Some(p)) => (p.position, p.since) = (if emby { asked.body["SeekPositionTicks"].as_f64().unwrap_or(0.0) / TICKS } else { ticks("seekPositionTicks") }, Instant::now()),
                        _ => return Answer::status(400),
                    }
                    command.to_string()
                }
                ["Command"] => {
                    let index = asked.body["Arguments"]["Index"].as_str().and_then(|i| i.parse::<i64>().ok());
                    match (asked.body["Name"].as_str().unwrap_or_default(), index, &mut tv.playing) {
                        ("SetAudioStreamIndex", Some(i), Some(p)) => p.audio = i,
                        ("SetSubtitleStreamIndex", Some(i), Some(p)) => p.subtitle = i,
                        _ => return Answer::status(400),
                    }
                    format!("{} {}", asked.body["Name"].as_str().unwrap_or_default(), index.unwrap_or_default())
                }
                _ => return Answer::status(400),
            };
            s.told.push(what);
            Answer::status(204)
        }
        _ => Answer::status(404),
    }
}
