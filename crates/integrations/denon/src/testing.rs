//! `FakeReceiver`: an in-process receiver, port 23 and web server, for tests and for trying the app on a desktop. It
//! keeps a receiver's manners: it echoes what changes to everyone connected, takes little in standby, and is deaf for a
//! moment after it has come on.

use crate::endpoint::Endpoint;
use crate::inputs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// How the receiver is made.
#[derive(Clone, Debug)]
pub struct FakeOptions {
    pub control_addr: String,
    pub web_addr: String,
    pub marantz: bool,
    /// Its web server knows nothing of the inputs, as on the oldest models: they are asked for on port 23.
    pub web: bool,
    /// It has two presets for its speakers, as the newer and larger ones do.
    pub presets: bool,
    /// The main zone is all there is: it speaks only of its power.
    pub one_zone: bool,
    /// How many may be connected to port 23 at a time; any other is hung up on.
    pub room: usize,
    /// How long it takes nothing after it has come on.
    pub deaf: Duration,
}

impl Default for FakeOptions {
    fn default() -> Self {
        Self { control_addr: "127.0.0.1:0".into(), web_addr: "127.0.0.1:0".into(), marantz: false, web: true, presets: true, one_zone: false, room: 8, deaf: Duration::from_millis(60) }
    }
}

#[derive(Clone, Debug)]
struct FakeInput {
    /// What the web server calls it.
    func: &'static str,
    plain: &'static str,
    name: String,
    used: bool,
}

struct Set {
    on: bool,
    came_on: Option<Instant>,
    /// Tenths.
    volume: i32,
    limit: Option<i32>,
    muted: bool,
    input: String,
    sound: String,
    preset: u8,
    menu: bool,
    inputs: Vec<FakeInput>,
    /// Title, artist and album.
    playing: Option<[String; 3]>,
    said: Vec<String>,
    posted: Vec<String>,
    covers: Vec<String>,
}

#[derive(Clone)]
enum Push {
    Line(String),
    Kick,
}

struct Shared {
    options: FakeOptions,
    set: Mutex<Set>,
    push: broadcast::Sender<Push>,
    connected: AtomicUsize,
    accepted: AtomicUsize,
}

pub struct FakeReceiver {
    endpoint: Endpoint,
    shared: Arc<Shared>,
    tasks: [JoinHandle<()>; 2],
}

impl Drop for FakeReceiver {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
        let _ = self.shared.push.send(Push::Kick);
    }
}

/// As the web server lists them: its name, the maker's name, the user's name, and whether it is used.
const INPUTS: [(&str, &str, &str, bool); 9] = [
    ("CBL/SAT", "CBL/SAT", "CBL/SAT", false),
    ("Blu-ray", "Blu-ray", "Shield", true),
    ("GAME", "Game", "PlayStation 5", true),
    ("Media Player", "Media Player", "Apple TV", true),
    ("TV AUDIO", "TV Audio", "TV Audio", true),
    ("CD", "CD", "Eversolo", true),
    ("NETWORK", "HEOS Music", "HEOS Music", true),
    ("Bluetooth", "Bluetooth", "Bluetooth", true),
    ("PHONO", "Phono", "Phono", false),
];

impl FakeReceiver {
    pub async fn start() -> Self {
        Self::start_with(FakeOptions::default()).await
    }

    pub async fn start_with(options: FakeOptions) -> Self {
        let control = TcpListener::bind(&options.control_addr).await.expect("bind the fake receiver's control port");
        let web = TcpListener::bind(&options.web_addr).await.expect("bind the fake receiver's web port");
        let port = |l: &TcpListener| l.local_addr().expect("bound").port();
        // As on a model from before 2016, there is nothing on the first port tried.
        let nothing = TcpListener::bind("127.0.0.1:0").await.expect("bind").local_addr().expect("bound").port();
        let endpoint = Endpoint::new("127.0.0.1").with_ports(port(&control), vec![nothing, port(&web)]).hurried();
        let inputs = INPUTS.map(|(func, plain, name, used)| FakeInput { func, plain, name: name.into(), used }).to_vec();
        let set = Set { on: true, came_on: None, volume: 455, limit: None, muted: false, input: "BD".into(), sound: "DOLBY ATMOS".into(), preset: 1, menu: false, inputs, playing: None, said: Vec::new(), posted: Vec::new(), covers: Vec::new() };
        let shared = Arc::new(Shared { options, set: Mutex::new(set), push: broadcast::channel(256).0, connected: AtomicUsize::new(0), accepted: AtomicUsize::new(0) });
        let tasks = [tokio::spawn(accept(control, shared.clone())), tokio::spawn(serve_web(web, shared.clone()))];
        Self { endpoint, shared, tasks }
    }

    /// Where it is, with the client in a hurry.
    pub fn endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }

    fn set(&self) -> MutexGuard<'_, Set> {
        self.shared.set.lock().unwrap()
    }

    fn push(&self, line: impl Into<String>) {
        let _ = self.shared.push.send(Push::Line(line.into()));
    }

    /// Every line said to it but the questions, in order.
    pub fn said(&self) -> Vec<String> {
        self.set().said.iter().filter(|l| !l.ends_with('?') && *l != "NSE").cloned().collect()
    }

    /// How often it was asked for `question`.
    pub fn asked(&self, question: &str) -> usize {
        self.set().said.iter().filter(|l| *l == question).count()
    }

    /// What was posted to its web page.
    pub fn posted(&self) -> Vec<String> {
        self.set().posted.clone()
    }

    /// The covers fetched, by what follows the `?`.
    pub fn covers(&self) -> Vec<String> {
        self.set().covers.clone()
    }

    /// How many connections to port 23 it has taken, and how many there are now.
    pub fn connections(&self) -> (usize, usize) {
        (self.shared.accepted.load(Ordering::SeqCst), self.shared.connected.load(Ordering::SeqCst))
    }

    /// Someone uses the receiver itself.
    pub fn turn(&self, on: bool) {
        self.shared.switch(on);
    }

    /// In tenths.
    pub fn set_volume(&self, tenths: i32) {
        self.set().volume = tenths;
        self.push(volume_line(tenths));
    }

    pub fn set_limit(&self, limit: Option<i32>) {
        self.set().limit = limit;
        self.push(limit_line(limit));
    }

    pub fn select(&self, code: &str) {
        self.set().input = code.into();
        self.push(format!("SI{code}"));
    }

    /// The user gives an input another name, in the receiver's own setup.
    pub fn rename(&self, func: &str, name: &str) {
        self.set().inputs.iter_mut().filter(|i| i.func == func).for_each(|i| i.name = name.into());
        self.push(format!("SSFUN{} {name}", inputs::code(func)));
    }

    /// The network player plays this, or with nothing shows its menu.
    pub fn play(&self, track: Option<[&str; 3]>) {
        self.set().playing = track.map(|t| t.map(String::from));
    }

    /// Hangs up on everyone.
    pub fn kick(&self) {
        let _ = self.shared.push.send(Push::Kick);
    }
}

fn volume_line(tenths: i32) -> String {
    if tenths % 10 == 0 { format!("MV{:02}", tenths / 10) } else { format!("MV{tenths:03}") }
}

fn limit_line(limit: Option<i32>) -> String {
    limit.map_or("SSVCTZMALIM OFF".into(), |l| format!("SSVCTZMALIM {l:03}"))
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    while let Ok((stream, _)) = listener.accept().await {
        if shared.connected.load(Ordering::SeqCst) >= shared.options.room {
            continue;
        }
        shared.accepted.fetch_add(1, Ordering::SeqCst);
        shared.connected.fetch_add(1, Ordering::SeqCst);
        let shared = shared.clone();
        tokio::spawn(async move {
            serve_control(stream, &shared).await;
            shared.connected.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

async fn serve_control(stream: TcpStream, shared: &Shared) {
    let mut pushes = shared.push.subscribe();
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read);
    let mut line = Vec::new();
    loop {
        tokio::select! {
            got = lines.read_until(b'\r', &mut line) => {
                if !matches!(got, Ok(n) if n > 0) {
                    return;
                }
                let said = String::from_utf8_lossy(&line).trim_end_matches('\r').to_string();
                line.clear();
                for answer in shared.hear(&said) {
                    if write.write_all(format!("{answer}\r").as_bytes()).await.is_err() {
                        return;
                    }
                }
            }
            push = pushes.recv() => match push {
                Ok(Push::Line(l)) => if write.write_all(format!("{l}\r").as_bytes()).await.is_err() { return },
                _ => return,
            },
        }
    }
}

impl Shared {
    fn say(&self, line: impl Into<String>) {
        let _ = self.push.send(Push::Line(line.into()));
    }

    fn switch(&self, on: bool) {
        {
            let mut set = self.set.lock().unwrap();
            if on && !set.on {
                set.came_on = Some(Instant::now());
            }
            set.on = on;
        }
        if self.options.one_zone {
            self.say(if on { "PWON" } else { "PWSTANDBY" });
            return;
        }
        // The one after the other, as a receiver does.
        for line in if on { ["PWON", "ZMON"] } else { ["ZMOFF", "PWSTANDBY"] } {
            self.say(line);
        }
    }

    /// Takes a line, and gives what only the one who said it hears.
    fn hear(&self, line: &str) -> Vec<String> {
        let one_zone = self.options.one_zone;
        let deaf = {
            let mut set = self.set.lock().unwrap();
            set.said.push(line.into());
            !set.on || set.came_on.is_some_and(|at| at.elapsed() < self.options.deaf)
        };
        match line {
            "PWON" | "ZMON" if one_zone == (line == "PWON") => self.switch(true),
            "PWSTANDBY" | "ZMOFF" if one_zone == (line == "PWSTANDBY") => self.switch(false),
            _ => {}
        }
        let mut set = self.set.lock().unwrap();
        match line {
            "PW?" => return vec![if set.on { "PWON" } else { "PWSTANDBY" }.into()],
            "ZM?" if !one_zone => return vec![if set.on { "ZMON" } else { "ZMOFF" }.into()],
            "SI?" => return vec![format!("SI{}", set.input)],
            "MV?" => return vec![volume_line(set.volume), "MVMAX 98".into()],
            "MU?" => return vec![if set.muted { "MUON" } else { "MUOFF" }.into()],
            "SSVCTZMALIM ?" => return vec![limit_line(set.limit)],
            "MNMEN?" => return vec![if set.menu { "MNMEN ON" } else { "MNMEN OFF" }.into()],
            "MS?" => return vec![format!("MS{}", set.sound)],
            "SPPR ?" if self.options.presets => return vec![format!("SPPR {}", set.preset)],
            "SSFUN ?" => return set.inputs.iter().map(|i| format!("SSFUN{} {}", inputs::code(i.func), i.name)).chain(["SSFUN END".into()]).collect(),
            "SSSOD ?" => return set.inputs.iter().map(|i| format!("SSSOD{} {}", inputs::code(i.func), if i.used { "USE" } else { "DEL" })).chain(["SSSOD END".into()]).collect(),
            "NSE" if set.on => {
                let lines = match &set.playing {
                    Some([title, artist, album]) => ["Now Playing HEOS".into(), format!("\u{1}{title}"), format!("\u{1}{artist}"), "44.1 kHz".into(), format!("\u{1}{album}"), "    0:12   4%".into()],
                    None => ["HEOS Music", "\u{2}Playlists", "\u{2}History", "", "", ""].map(String::from),
                };
                return lines.iter().enumerate().map(|(i, l)| format!("NSE{i}{l}")).collect();
            }
            _ => {}
        }
        if deaf {
            return Vec::new();
        }
        let top = set.limit.unwrap_or(98) * 10;
        let line = match line {
            "MVUP" => (set.volume + 5).min(top),
            "MVDOWN" => (set.volume - 5).max(0),
            _ => match line.strip_prefix("MV").and_then(|l| l.parse::<i32>().ok()) {
                Some(level) => (level * 10).min(top),
                None => {
                    match line {
                        "MUON" | "MUOFF" => set.muted = line == "MUON",
                        "MNMEN ON" | "MNMEN OFF" => set.menu = line == "MNMEN ON",
                        "SPPR 1" | "SPPR 2" if self.options.presets => set.preset = if line.ends_with('2') { 2 } else { 1 },
                        "MSMOVIE" | "MSMUSIC" | "MSGAME" | "MSAUTO" | "MSSTEREO" | "MSDIRECT" | "MSPURE DIRECT" => {
                            // What comes of a group is for it to say.
                            let sound = match &line[2..] {
                                "MOVIE" | "GAME" | "AUTO" => "DOLBY ATMOS",
                                "MUSIC" => "DOLBY AUDIO-DSUR",
                                itself => itself,
                            };
                            set.sound = sound.into();
                            drop(set);
                            self.say(format!("MS{sound}"));
                            return Vec::new();
                        }
                        _ => match line.strip_prefix("SI") {
                            Some(input) => set.input = input.into(),
                            None => return Vec::new(),
                        },
                    }
                    drop(set);
                    self.say(line);
                    return Vec::new();
                }
            },
        };
        set.volume = line;
        drop(set);
        self.say(volume_line(line));
        Vec::new()
    }

    fn about(&self) -> String {
        let set = self.set.lock().unwrap();
        let sources: String = set.inputs.iter().map(|i| format!("<Source><FuncName>{}</FuncName><DefaultName>{}</DefaultName></Source>", i.func, i.plain)).collect();
        format!("<?xml version=\"1.0\" encoding=\"utf-8\" ?>\n<Device_Info><CommApiVers>0301</CommApiVers><BrandCode>{}</BrandCode><DeviceZoneCapabilities><Zone><No>0</No></Zone><InputSource><List>{sources}</List></InputSource></DeviceZoneCapabilities></Device_Info>", u8::from(self.options.marantz))
    }

    fn set_up(&self) -> String {
        let set = self.set.lock().unwrap();
        // Names are padded to a length of their own.
        let named: String = set.inputs.iter().map(|i| format!("<list><name>{}</name><rename>{:<16}</rename></list>", i.func, i.name)).collect();
        let used: String = set.inputs.iter().map(|i| format!("<list><name>{0}</name><FuncName>{0}</FuncName><use>{1}</use></list>", i.func, u8::from(i.used))).collect();
        let limit = set.limit.map_or("OFF".into(), |l| format!("{:.1}", f64::from(l - 80)));
        format!("<?xml version=\"1.0\" encoding=\"utf-8\" ?><rx><cmd><functionrename>{named}</functionrename></cmd><cmd><functiondelete>{used}</functiondelete></cmd><cmd><zone1><volume>-40.0</volume><limit>{limit}</limit></zone1></cmd></rx>")
    }
}

async fn serve_web(listener: TcpListener, shared: Arc<Shared>) {
    while let Ok((stream, _)) = listener.accept().await {
        let shared = shared.clone();
        tokio::spawn(async move {
            let _ = answer(stream, &shared).await;
        });
    }
}

/// One request a connection.
async fn answer(stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let (mut first, mut length) = (String::new(), 0);
    stream.read_line(&mut first).await?;
    loop {
        let mut header = String::new();
        if stream.read_line(&mut header).await? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some(n) = header.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await?;
    let mut words = first.split_whitespace();
    let (method, target) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (kind, content) = match (method, path) {
        ("GET", "/goform/Deviceinfo.xml") if shared.options.web => ("text/xml", shared.about().into_bytes()),
        ("POST", "/goform/AppCommand.xml") if shared.options.web => ("text/xml", shared.set_up().into_bytes()),
        ("POST", "/NetAudio/index.put.asp") => {
            shared.set.lock().unwrap().posted.push(String::from_utf8_lossy(&body).into_owned());
            ("text/html", Vec::new())
        }
        ("GET", "/NetAudio/art.asp-jpg") => {
            shared.set.lock().unwrap().covers.push(query.into());
            ("image/png", COVER.to_vec())
        }
        _ => ("", Vec::new()),
    };
    let status = if kind.is_empty() { "404 Not Found" } else { "200 OK" };
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", content.len());
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&content).await?;
    stream.flush().await
}

/// The smallest picture there is: one grey pixel.
const COVER: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0, 0x3A, 0x7E, 0x9B, 0x55, 0, 0, 0, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x68, 0, 0, 0, 0x82, 0, 0x81, 0x77, 0xCD, 0x72,
    0xB6, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
];
