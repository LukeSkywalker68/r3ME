//! Stand-ins: a small web server for made-up media servers to answer through, a TV box that opens links and takes keys,
//! and a media server that is no more than its lists.

use crate::browser::{Kind, PAGE};
use crate::http::{Error, Result};
use crate::server::{Command, Link, Opens, Player, Playing, Server, Where};
use crate::title::{home, season, tile, whole, Card, Contents, Place, Title, What};
use r3cui_sdk::api::*;
use r3cui_sdk::infrared::Answer as Later;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

/// A request as a made-up server gets it.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    /// By their names in small letters.
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

impl Asked {
    /// The path's parts, for a `match`.
    pub fn parts(&self) -> Vec<&str> {
        self.path.trim_matches('/').split('/').collect()
    }

    pub fn number(&self, key: &str) -> Option<usize> {
        self.query.get(key)?.parse().ok()
    }

    pub fn text(&self, key: &str) -> &str {
        self.query.get(key).map_or("", String::as_str)
    }
}

pub struct Answer {
    pub status: u16,
    pub kind: &'static str,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn json(body: &Value) -> Self {
        Self { status: 200, kind: "application/json", body: body.to_string().into_bytes() }
    }

    pub fn status(status: u16) -> Self {
        Self { status, kind: "text/plain", body: Vec::new() }
    }

    pub fn said(status: u16, words: &str) -> Self {
        Self { status, kind: "text/plain", body: words.as_bytes().to_vec() }
    }

    pub fn picture(body: Vec<u8>) -> Self {
        Self { status: 200, kind: "image/jpeg", body }
    }
}

/// `%xx` and `+` undone.
fn plain(text: &str) -> String {
    let (bytes, mut out, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(if bytes[i] == b'+' { b' ' } else { bytes[i] }));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

type Answering = Arc<dyn Fn(Asked) -> Answer + Send + Sync>;

/// A web server on this computer, until dropped.
pub struct Site {
    addr: SocketAddr,
    asked: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Site {
    pub async fn start(answer: impl Fn(Asked) -> Answer + Send + Sync + 'static) -> Self {
        Self::at("127.0.0.1:0", answer).await.expect("a free port")
    }

    pub async fn at(addr: &str, answer: impl Fn(Asked) -> Answer + Send + Sync + 'static) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        let (addr, asked, answer) = (listener.local_addr()?, Arc::<Mutex<Vec<String>>>::default(), Arc::new(answer) as Answering);
        let log = asked.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (answer, log) = (answer.clone(), log.clone());
                tokio::spawn(async move { drop(serve(stream, answer, log).await) });
            }
        });
        Ok(Self { addr, asked, task })
    }

    pub fn address(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// What was asked so far, such as `GET /Items?limit=5`.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

async fn serve(mut stream: TcpStream, answer: Answering, log: Arc<Mutex<Vec<String>>>) -> std::io::Result<()> {
    loop {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            if stream.read(&mut byte).await? == 0 {
                return Ok(());
            }
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let headers: BTreeMap<String, String> = head.lines().skip(1).filter_map(|l| l.split_once(':')).map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string())).collect();
        let mut body = vec![0; headers.get("content-length").and_then(|n| n.parse().ok()).unwrap_or(0)];
        stream.read_exact(&mut body).await?;
        let mut line = head.lines().next().unwrap_or_default().split(' ');
        let (method, target) = (line.next().unwrap_or_default().to_string(), line.next().unwrap_or_default().to_string());
        log.lock().unwrap().push(format!("{method} {target}"));
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let query = query.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (plain(k), plain(v))).collect();
        let Answer { status, kind, body } = answer(Asked { method, path: plain(path), query, headers, body: serde_json::from_slice(&body).unwrap_or_default() });
        stream.write_all(format!("HTTP/1.1 {status} x\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await?;
        stream.write_all(&body).await?;
    }
}

/// A made-up TV box, called "SHIELD", at 192.0.2.28 unless told otherwise. It is the one watched.
#[derive(Clone)]
pub struct FakeBox(Arc<Inner>);

struct Inner {
    boxes: Mutex<Vec<LinkBox>>,
    stage: watch::Sender<Stage>,
    /// The box and the link.
    opened: Mutex<Vec<(String, String)>>,
    keys: Mutex<Vec<RemoteKey>>,
    refuses: Mutex<Option<String>>,
}

impl Default for FakeBox {
    fn default() -> Self {
        let shield = LinkBox { id: "shield".into(), name: "Nvidia Shield".into(), address: "192.0.2.28".into(), watched: true, ..Default::default() };
        Self(Arc::new(Inner { boxes: Mutex::new(vec![shield]), stage: watch::channel(Stage::default()).0, opened: Mutex::default(), keys: Mutex::default(), refuses: Mutex::default() }))
    }
}

impl FakeBox {
    pub fn set(&self, boxes: Vec<LinkBox>) {
        *self.0.boxes.lock().unwrap() = boxes;
    }

    /// The app in front, and what it plays as the box has it.
    pub fn shows(&self, app: &str, media: Option<Media>) {
        self.0.stage.send_replace(Stage { media, app: Some(App { id: app.into(), name: "An app".into() }), ..Stage::default() });
    }

    /// It does not answer from now on, and says so in these words.
    pub fn refuse(&self, why: &str) {
        *self.0.refuses.lock().unwrap() = Some(why.into());
    }

    pub fn opened(&self) -> Vec<String> {
        self.opened_on().into_iter().map(|(_, link)| link).collect()
    }

    /// The links opened, each with its box.
    pub fn opened_on(&self) -> Vec<(String, String)> {
        self.0.opened.lock().unwrap().clone()
    }

    pub fn keys(&self) -> Vec<RemoteKey> {
        self.0.keys.lock().unwrap().clone()
    }

    fn has(&self, id: &str) -> bool {
        self.0.boxes.lock().unwrap().iter().any(|b| b.id == id)
    }
}

impl Links for FakeBox {
    fn boxes(&self) -> Vec<LinkBox> {
        self.0.boxes.lock().unwrap().clone()
    }

    fn open(&self, id: &str, link: &str) -> Option<Later<()>> {
        if !self.has(id) {
            return None;
        }
        self.0.opened.lock().unwrap().push((id.into(), link.into()));
        let refuses = self.0.refuses.lock().unwrap().clone();
        Some(Box::pin(async move { refuses.map_or(Ok(()), Err) }))
    }

    fn front(&self, id: &str) -> Option<App> {
        self.has(id).then(|| self.0.stage.borrow().app.clone())?
    }

    fn look(&self, id: &str) -> Option<Showing> {
        self.has(id).then(|| Showing { stage: self.0.stage.subscribe(), held: Box::new(()) })
    }

    fn press(&self, id: &str, key: RemoteKey) -> bool {
        let has = self.has(id);
        if has {
            self.0.keys.lock().unwrap().push(key);
        }
        has
    }
}

pub static FAKE: Spec = Spec {
    id: "fake-server",
    name: "Films",
    trademark: Trademark::None,
    icon: "",
    fields: &[crate::driver::PLAY_ON_FIELD, VIEWER_FIELD, crate::driver::SEEN_FIELD],
    address: None,
    provides: Provides { remote: true, ui: true, library: true, ..Provides::NOTHING },
    pairing: None,
    many: false,
    taught: None,
    apps: &["org.example.films"],
};

/// A media server with nothing behind it: 200 films called "A film 000" to "Z film 199", and a series of one season.
#[derive(Clone, Default)]
pub struct FakeServer(Arc<Mutex<State>>);

#[derive(Default)]
pub struct State {
    pub players: Vec<Player>,
    /// What it was told, in order.
    pub told: Vec<String>,
    /// The next requests fail with this.
    pub fails: Option<Error>,
    /// The ids of players it leaves out, as nobody has used them for a while.
    pub idle: Vec<String>,
    /// Nobody may know what plays.
    pub secret: bool,
    /// What plays is not answered for now, as while the net is not there yet.
    pub holds: bool,
    /// It does not say who uses it for now.
    pub shy: bool,
    /// Its app does what is asked: a title started on a player plays.
    pub works: bool,
    pub link: Option<Link>,
}

pub const FILMS: usize = 200;

pub fn film(i: usize) -> Title {
    let name = format!("{} film {i:03}", (b'A' + (i * 26 / FILMS) as u8) as char);
    Title { id: format!("film-{i}"), name, year: 2000, minutes: 100, length: 6000.0, position: if i == 4 { 1800.0 } else { 0.0 }, poster: format!("poster-{i}"), backdrop: format!("wide-{i}"), ..Default::default() }
}

pub fn episode(n: i64) -> Title {
    Title { id: format!("ep-{n}"), what: What::Episode, name: format!("Part {n}"), series: "The Show".into(), series_id: "show".into(), season: Some(1), episode: Some(n), length: 3000.0, watched: n < 2, ..Default::default() }
}

impl FakeServer {
    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// A TV of Ann's, whom the remote is for, with the app open. It plays what it is told to.
    pub fn tv(&self, name: &str) -> Player {
        let tv = Player { id: format!("id-{name}"), name: name.into(), address: "192.0.2.28".into(), is_tv: true, starts: true, obeys: true, viewers: vec!["Ann".into()], mine: true, ..Default::default() };
        self.state().works = true;
        self.state().players.push(tv.clone());
        tv
    }

    pub fn plays(&self, name: &str, playing: Option<Playing>) {
        let mut s = self.state();
        s.players.iter_mut().filter(|p| p.name == name).for_each(|p| p.playing = playing.clone());
    }

    pub fn told(&self) -> Vec<String> {
        self.state().told.clone()
    }

    fn check(&self) -> Result<()> {
        self.state().fails.clone().map_or(Ok(()), Err)
    }
}

impl Server for FakeServer {
    const PACE: Duration = Duration::from_millis(50);

    fn spec(&self) -> &'static Spec {
        &FAKE
    }

    async fn connect(&self) -> Result<()> {
        self.check()
    }

    async fn home(&self) -> Result<Contents> {
        self.check()?;
        let films: Vec<Title> = (0..3).map(film).collect();
        let library = Place::Library { id: "1".into(), name: "Films".into(), kind: Kind::Films };
        Ok(home(vec![tile("Films", "200 movies".into(), String::new(), &films, Title::line, library), tile("Shows", "1 show".into(), "own".into(), &[], Title::line, Place::List { id: "shows".into(), name: "Shows".into() })]))
    }

    async fn open(&self, place: Place) -> Result<(Place, Contents)> {
        self.check()?;
        let contents = match &place {
            Place::Library { .. } => Contents { heading: "FILMS".into(), total: FILMS, cards: (0..PAGE).map(|i| film(i).card()).collect(), ..Default::default() },
            Place::Series { name, .. } => {
                let only = Place::Season { series: "show".into(), id: "s1".into(), name: name.clone(), number: 1 };
                return Ok((only, season(name, 1, &[episode(1), episode(2), episode(3)])));
            }
            _ => whole("Shows", &[Title { id: "show".into(), what: What::Series, name: "The Show".into(), ..Default::default() }]),
        };
        Ok((place, contents))
    }

    async fn part(&self, _: &Place, offset: usize) -> Result<Vec<Card>> {
        self.check()?;
        Ok((offset..FILMS.min(offset + PAGE)).map(|i| film(i).card()).collect())
    }

    async fn letters(&self, _: &Place) -> Result<Vec<crate::browser::Run>> {
        Ok([("A", 0), ("B", 8), ("C", 16)].map(|(l, position)| crate::browser::Run { letter: l.into(), position }).to_vec())
    }

    async fn title(&self, id: &str) -> Result<Title> {
        self.check()?;
        let number = |p: &str| id.strip_prefix(p).and_then(|n| n.parse::<usize>().ok());
        number("film-").map(film).or_else(|| number("ep-").map(|n| episode(n as i64))).ok_or(Error::Refused { status: 404, said: "No such title".into() })
    }

    async fn next(&self, after: &Title) -> Result<Option<Title>> {
        Ok(after.episode.filter(|n| *n < 3).map(|n| episode(n + 1)))
    }

    async fn players(&self) -> Result<Vec<Player>> {
        while self.state().holds {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.check()?;
        let s = self.state();
        if s.secret { Err(Error::Refused { status: 403, said: "Not for you".into() }) } else { Ok(s.players.clone()) }
    }

    async fn heard_of(&self) -> Result<Vec<String>> {
        self.check()?;
        Ok(self.state().idle.clone())
    }

    async fn viewers(&self) -> Vec<String> {
        if self.state().shy { Vec::new() } else { ["Ann", "Bob", "Cid"].map(String::from).to_vec() }
    }

    async fn start(&self, on: &Player, title: &Title, from: f64) -> Result<()> {
        let mut s = self.state();
        s.told.push(format!("{} starts {} at {from}", on.name, title.id));
        if s.works {
            s.players.iter_mut().filter(|p| p.id == on.id).for_each(|p| p.playing = Some(Playing::new(title.clone(), false, from)));
        }
        Ok(())
    }

    async fn tell(&self, player: &Player, command: Command) -> Result<()> {
        let mut s = self.state();
        s.told.push(format!("{} {command:?}", player.name));
        let Some(p) = s.players.iter_mut().find(|p| p.id == player.id) else { return Ok(()) };
        match (command, &mut p.playing) {
            (Command::Stop, playing) => *playing = None,
            (Command::Seek(to), Some(playing)) => *playing = Playing { paused: playing.paused, ..Playing::new(playing.title.clone(), false, to) },
            (Command::Pause, Some(playing)) => *playing = Playing { paused: true, ..Playing::new(playing.title.clone(), true, playing.position_at(std::time::Instant::now())) },
            (Command::Play, Some(playing)) => *playing = Playing::new(playing.title.clone(), false, playing.position),
            _ => {}
        }
        Ok(())
    }

    fn link(&self, title: Option<&Title>, _: Where) -> Link {
        let kind = self.state().link.clone();
        match (title, kind) {
            (Some(title), Some(link)) => Link { address: format!("{}{}", link.address, title.id), ..link },
            _ => Link::new("films://home", Opens::App),
        }
    }
}
