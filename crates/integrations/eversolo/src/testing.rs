//! `FakeStreamer`: a small in-process Eversolo. It plays three tracks and an optical input, does as it is told, writes
//! down what that was, and goes silent when it is switched off, until it is woken.

use crate::wake;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::JoinHandle;

pub const CARD: &str = "80:0A:80:5F:01:C2";
pub const MAX_VOLUME: i64 = 200;
/// One press of a volume key, in its own steps.
pub const VOLUME_KEY: i64 = 2;
const LENGTH: i64 = 240_000;

/// Title, artist and album.
const TRACKS: [[&str; 3]; 3] = [["Blue in Green", "Miles Davis", "Kind of Blue"], ["Teardrop", "Massive Attack", "Mezzanine"], ["Hey Now", "London Grammar", "If You Wait"]];

pub struct Streamer {
    /// Its `state`: 0 idle, 3 playing, 4 paused.
    pub state: i64,
    pub track: usize,
    /// Where the track was, in milliseconds, and when.
    pub position: (i64, Instant),
    pub volume: i64,
    pub muted: bool,
    /// Tag, name.
    pub inputs: Vec<(String, String)>,
    pub input: usize,
    /// Tag, name, in use.
    pub outputs: Vec<(String, String, bool)>,
    pub output: usize,
    /// What it says of waking it over the network, if anything.
    pub wakes: Option<bool>,
    pub card: Option<String>,
    /// The state as given, instead of the one all this makes.
    pub says: Option<Value>,
    /// The picture it gives for any cover.
    pub cover: Option<Vec<u8>>,
    /// How long it takes to do something, and to say its state, which is then that much old.
    pub act_takes: Duration,
    pub look_takes: Duration,
    /// So many of the next requests for its state get no answer.
    pub deaf: usize,
    /// Everything it was asked to do, and its state when `asked` counts it.
    told: Vec<String>,
    looks: usize,
}

impl Streamer {
    fn new() -> Self {
        let input = |tag: &str, name: &str| (tag.to_string(), name.to_string());
        let output = |tag: &str, name: &str, on| (tag.to_string(), name.to_string(), on);
        Self {
            state: 3,
            track: 0,
            position: (60_000, Instant::now()),
            volume: 80,
            muted: false,
            inputs: vec![input("XMOS", "Internal player"), input("BT", "Bluetooth In"), input("USB", "USB-B In"), input("SPDIF", "Optical In"), input("EARC", "ARC In")],
            input: 0,
            outputs: vec![output("XLR", "BAL-XLR", true), output("USB", "USB DAC", false), output("RCA", "Analog-RCA", true), output("XLR/RCA", "XLR/RCA", true)],
            output: 0,
            wakes: Some(true),
            card: Some(CARD.into()),
            says: None,
            cover: None,
            act_takes: Duration::ZERO,
            look_takes: Duration::ZERO,
            deaf: 0,
            told: Vec::new(),
            looks: 0,
        }
    }

    fn position(&self) -> i64 {
        let run = if self.state == 3 { self.position.1.elapsed().as_millis() as i64 } else { 0 };
        (self.position.0 + run).min(LENGTH)
    }

    fn state(&self) -> Value {
        if let Some(says) = &self.says {
            return says.clone();
        }
        let [title, artist, album] = TRACKS[self.track];
        let own = self.input == 0;
        json!({
            "state": self.state,
            "playType": if own { 5 } else { 2 },
            "position": if own { self.position() } else { 0 },
            "duration": if own { LENGTH } else { 0 },
            "playingMusic": { "id": 100 + self.track, "type": 1, "title": title, "artist": artist, "album": album, "extension": "flac", "sampleRate": "96 kHz", "sampleRateNumber": "96000", "bits": "24" },
            "everSoloPlayInfo": { "playTypeSubtitle": if own { "LOCAL" } else { &self.inputs[self.input].1 }, "everSoloPlayAudioInfo": { "audioSampleRate": 0, "audioBitsPerSample": 0 } },
            "volumeData": { "currenttVolume": if self.muted { 0 } else { self.volume }, "maxVolume": MAX_VOLUME, "minVolume": 0, "isMute": self.muted, "isLock": false },
        })
    }

    fn lists(&self) -> Value {
        json!({
            "inputIndex": self.input,
            "inputData": self.inputs.iter().map(|(tag, name)| json!({ "tag": tag, "name": name })).collect::<Vec<_>>(),
            "outputIndex": self.output,
            "outputData": self.outputs.iter().map(|(tag, name, on)| json!({ "tag": tag, "name": name, "enable": on })).collect::<Vec<_>>(),
        })
    }

    fn go_to(&mut self, track: usize) {
        (self.track, self.position) = (track % TRACKS.len(), (0, Instant::now()));
    }

    /// Does as `path` says; `false` for a request it does not know.
    fn does(&mut self, path: &str, query: &[(String, String)]) -> bool {
        let value = |key: &str| query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str()).unwrap_or_default();
        let number = |key: &str| value(key).parse::<i64>().unwrap_or(-1);
        match path {
            "/ZidooMusicControl/v2/playOrPause" => {
                self.position = (self.position(), Instant::now());
                self.state = if self.state == 3 { 4 } else { 3 };
            }
            "/ZidooMusicControl/v2/playNext" => self.go_to(self.track + 1),
            "/ZidooMusicControl/v2/playLast" => self.go_to(self.track + TRACKS.len() - 1),
            "/ZidooMusicControl/v2/seekTo" => self.position = (number("time"), Instant::now()),
            "/ZidooMusicControl/v2/setDevicesVolume" => (self.volume, self.muted) = (number("volume").clamp(0, MAX_VOLUME), false),
            "/ZidooMusicControl/v2/setMuteVolume" => self.muted = value("isMute") == "1",
            "/ZidooMusicControl/v2/setInputList" => match self.inputs.get(number("index") as usize) {
                Some((tag, _)) if tag.replace('/', "") == value("tag") => self.input = number("index") as usize,
                _ => return false,
            },
            "/ZidooMusicControl/v2/setOutInputList" => match self.outputs.iter().filter(|o| o.2).nth(number("index") as usize) {
                Some((tag, ..)) if tag.replace('/', "") == value("tag") => self.output = number("index") as usize,
                _ => return false,
            },
            "/ZidooMusicControl/v2/changVUDisplay" | "/ZidooMusicControl/v2/setPowerOption" => {}
            "/ZidooControlCenter/RemoteControl/sendkey" => match value("key") {
                "Key.VolumeUp" => self.volume = (self.volume + VOLUME_KEY).min(MAX_VOLUME),
                "Key.VolumeDown" => self.volume = (self.volume - VOLUME_KEY).max(0),
                "Key.Stop" => self.state = 0,
                "Key.Screen.ON" | "Key.Screen.OFF" => {}
                _ => return false,
            },
            _ => return false,
        }
        true
    }
}

type Tasks = Arc<Mutex<Vec<JoinHandle<()>>>>;

#[derive(Clone)]
pub struct FakeStreamer {
    addr: SocketAddr,
    /// Where its network card listens while it is off.
    wake_at: SocketAddr,
    inner: Arc<Mutex<Streamer>>,
    /// What runs while it is on.
    on: Tasks,
}

impl FakeStreamer {
    pub async fn start() -> Self {
        Self::at("127.0.0.1:0").await.expect("a free port")
    }

    pub async fn at(addr: &str) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        let card = UdpSocket::bind("127.0.0.1:0").await?;
        let this = Self { addr: listener.local_addr()?, wake_at: card.local_addr()?, inner: Arc::new(Mutex::new(Streamer::new())), on: Tasks::default() };
        this.serve(listener);
        tokio::spawn(this.clone().listen_for_waking(card));
        Ok(this)
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn wake_at(&self) -> SocketAddr {
        self.wake_at
    }

    /// Changes anything about it.
    pub fn with<T>(&self, change: impl FnOnce(&mut Streamer) -> T) -> T {
        change(&mut self.inner.lock().unwrap())
    }

    /// What it was told to do, in order, with what it was told.
    pub fn told(&self) -> Vec<String> {
        self.with(|s| s.told.clone())
    }

    /// How often it was asked for its state.
    pub fn looks(&self) -> usize {
        self.with(|s| s.looks)
    }

    pub fn is_on(&self) -> bool {
        !self.on.lock().unwrap().is_empty()
    }

    /// Off: nothing answers any more, not even on a connection still open.
    pub fn switch_off(&self) {
        self.on.lock().unwrap().drain(..).for_each(|task| task.abort());
    }

    pub async fn switch_on(&self) {
        if !self.is_on() {
            // The old listener is let go of a moment after its task has ended.
            let listener = loop {
                match TcpListener::bind(self.addr).await {
                    Ok(listener) => break listener,
                    Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                }
            };
            self.serve(listener);
        }
    }

    async fn listen_for_waking(self, card: UdpSocket) {
        let mut packet = [0; 256];
        while let Ok(n) = card.recv(&mut packet).await {
            let own = self.with(|s| s.card.clone()).and_then(|c| wake::card(&c));
            if own.is_some_and(|own| n == 102 && packet[..6] == [0xFF; 6] && packet[6..n].chunks(6).all(|c| c == own)) {
                self.switch_on().await;
            }
        }
    }

    fn serve(&self, listener: TcpListener) {
        let this = self.clone();
        let accepting = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let fake = this.clone();
                let answering = tokio::spawn(async move { drop(fake.answer(stream).await) });
                this.on.lock().unwrap().push(answering);
            }
        });
        self.on.lock().unwrap().push(accepting);
    }

    /// One request, one answer, and the connection is closed.
    async fn answer(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut head = Vec::new();
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let mut part = [0; 1024];
            let n = stream.read(&mut part).await?;
            if n == 0 {
                return Ok(());
            }
            head.extend_from_slice(&part[..n]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let target = head.split_whitespace().nth(1).unwrap_or_default().to_string();
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let query: Vec<(String, String)> = query.split('&').filter_map(|pair| pair.split_once('=')).map(|(k, v)| (k.to_string(), v.replace("%2F", "/").replace('+', " "))).collect();
        let is_look = path.ends_with("/getState");
        if is_look && self.with(|s| s.deaf.checked_sub(1).map(|left| s.deaf = left).is_some()) {
            return Ok(());
        }
        let (status, kind, body) = self.reply(path, &query, &target);
        let takes = self.with(|s| if is_look { s.look_takes } else if path.contains("/get") { Duration::ZERO } else { s.act_takes });
        tokio::time::sleep(takes).await;
        let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        stream.write_all(&[head.as_bytes(), &body].concat()).await?;
        stream.shutdown().await?;
        if path.ends_with("/setPowerOption") {
            self.switch_off();
        }
        Ok(())
    }

    fn reply(&self, path: &str, query: &[(String, String)], target: &str) -> (&'static str, &'static str, Vec<u8>) {
        let json = |v: Value| ("200 OK", "application/json", v.to_string().into_bytes());
        self.with(|s| match path {
            "/ZidooMusicControl/v2/getState" => {
                s.looks += 1;
                json(s.state())
            }
            "/ZidooMusicControl/v2/getInputAndOutputList" => json(s.lists()),
            "/ZidooControlCenter/getModel" => {
                let mut model = json!({ "model": "DMP-A6", "firmware": "v1.6.15" });
                if let Some(card) = &s.card {
                    model["net_mac"] = json!(card);
                }
                if let Some(wakes) = s.wakes {
                    model["ableRemoteBoot"] = json!(wakes);
                }
                json(model)
            }
            "/ZidooMusicControl/v2/getImage" => match &s.cover {
                Some(picture) => ("200 OK", "image/jpeg", picture.clone()),
                None => ("404 Not Found", "text/plain", Vec::new()),
            },
            _ => {
                s.told.push(target.to_string());
                let done = s.does(path, query);
                // The code it has for everything it cannot do.
                json(json!({ "status": if done { 200 } else { 805 } }))
            }
        })
    }
}
