//! One TV, spoken to over the home network as Silo's own phone apps do: its state as it changes, commands that it says it
//! took, and what it takes to start a title there (`start`). This side says it is an integration and passive, so the TV
//! shows nothing of it on screen.
//!
//! A frame is its length in four bytes and a JSON message. The key of the TLS under it is the same in every Silo app, so
//! it hides nothing from anybody at home: nothing secret is ever sent this way.

use crate::lan::discover::{Found, Transport};
use crate::lan::tls::{self, Psk};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Error, ErrorKind};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;

/// Silo's, in every app: `SiloControlTLS`.
pub(crate) const PSK: Psk = Psk { identity: b"silo-cast", key: b"silo-cast-v1" };
const VERSION: u64 = 2;
/// A TV sends no more than this at once.
const LARGEST: usize = 1 << 20;
const CONNECT: Duration = Duration::from_secs(4);
/// The TV pings every three seconds, and gives up on a phone after three it missed.
const SILENCE: Duration = Duration::from_secs(12);
const RECEIPT: Duration = Duration::from_secs(4);
/// The TV's clock and this one's may drift this far apart before the position shown is put right.
const DRIFT: f64 = 0.75;
/// What this side can take: `SiloControlFeature`. That it cannot ask whether another profile's title may be replaced is
/// not among them, so the TV just does it: the remote has asked by then.
const FEATURES: [&str; 4] = ["close_reason", "resume_token", "context_actions_v1", RECEIPTS];
const RECEIPTS: &str = "command_receipt_v1";
/// Messages of the TV's that can pile up before whoever starts a title has read them.
const UNREAD: usize = 32;

/// Who this is, to a TV: one that is signed in to another server lets nobody in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Who {
    pub device_id: String,
    pub device_name: String,
    /// The id Silo's apps make from the server's address, and the server's own.
    pub server: String,
    pub identity: String,
    /// The server's address as this remote has it.
    pub address: String,
    /// The account and the profile a title is started as. The account may be empty, where the server does not tell it.
    pub user: String,
    pub profile: String,
    pub profile_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TvTrack {
    pub track_id: i64,
    pub title: String,
    pub detail: Option<String>,
}

/// Something to do right now, such as skipping the intro.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Moment {
    pub id: String,
    pub name: String,
}

/// What the TV plays, as it says it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    pub content_id: Option<String>,
    pub session_id: Option<String>,
    pub is_playing: bool,
    /// The title is on its way: until it is there, it may have no session yet.
    pub is_loading: bool,
    /// Why it does not play, in the TV's words.
    pub error: Option<String>,
    /// What it is, for a title the server says nothing of, such as a channel.
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub poster_url: Option<String>,
    pub current_time: f64,
    pub duration: f64,
    pub audio_tracks: Vec<TvTrack>,
    pub subtitle_tracks: Vec<TvTrack>,
    pub selected_audio_track_id: Option<i64>,
    pub selected_subtitle_track_id: Option<i64>,
    pub has_next_episode: bool,
    pub context_actions: Option<Vec<Moment>>,
}

/// The state, and when it was so.
#[derive(Debug, Clone, PartialEq)]
pub struct Playing {
    pub state: State,
    pub at: Instant,
}

impl Playing {
    pub fn position(&self) -> f64 {
        self.state.current_time + if self.state.is_playing { self.at.elapsed().as_secs_f64() } else { 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Seek(f64),
    Stop,
    Audio(i64),
    /// None turns them off.
    Subtitle(Option<i64>),
    NextEpisode,
    /// One of the state's `context_actions`, by its id.
    Moment(String),
}

impl Command {
    fn json(&self) -> Value {
        match self {
            Self::Play => json!({ "name": "play" }),
            Self::Pause => json!({ "name": "pause" }),
            Self::Seek(to) => json!({ "name": "seek", "seconds": to }),
            Self::Stop => json!({ "name": "stop" }),
            Self::Audio(id) => json!({ "name": "select_audio_track", "trackId": id }),
            Self::Subtitle(Some(id)) => json!({ "name": "select_subtitle_track", "trackId": id }),
            Self::Subtitle(None) => json!({ "name": "select_subtitle_track" }),
            Self::NextEpisode => json!({ "name": "play_next" }),
            Self::Moment(id) => json!({ "name": "context_action", "value": id }),
        }
    }
}

/// Whether the TV took a command.
type Receipt = oneshot::Sender<Result<(), String>>;

enum Order {
    Command(Command, Receipt),
    /// A message of this type, its content under this key.
    Say(&'static str, &'static str, Value),
}

/// What a TV says of itself as it answers.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Hello {
    device_id: String,
    device_name: String,
    features: Vec<String>,
}

/// A TV that let us in. The conversation ends when the last of these is dropped.
#[derive(Clone)]
pub struct Tv {
    /// What it is called: the server's list of devices has the same name.
    pub name: String,
    /// Its own id, which it keeps, and where it is reached until its app is closed.
    pub id: String,
    pub at: SocketAddr,
    pub transport: Transport,
    features: Arc<Vec<String>>,
    state: watch::Receiver<Option<Playing>>,
    orders: mpsc::UnboundedSender<Order>,
    said: broadcast::Sender<Value>,
}

const GONE: &str = "The TV is gone";

impl Tv {
    /// What it plays; the sender is gone once the TV is.
    pub fn state(&self) -> watch::Receiver<Option<Playing>> {
        self.state.clone()
    }

    pub async fn tell(&self, command: Command) -> Result<(), String> {
        let (receipt, taken) = oneshot::channel();
        self.orders.send(Order::Command(command, receipt)).map_err(|_| GONE.to_string())?;
        tokio::time::timeout(RECEIPT, taken).await.map_err(|_| "The TV did not answer".to_string())?.map_err(|_| GONE.to_string())?
    }

    /// Whether the TV's app is new enough for this.
    pub(crate) fn knows(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }

    /// Sends a message as it is. `false` once the TV is gone.
    pub(crate) fn say(&self, kind: &'static str, key: &'static str, content: Value) -> bool {
        self.orders.send(Order::Say(kind, key, content)).is_ok()
    }

    /// What the TV says from now on, besides its state and its receipts.
    pub(crate) fn hear(&self) -> broadcast::Receiver<Value> {
        self.said.subscribe()
    }
}

enum Input {
    Tls(Box<tls::Reader<OwnedReadHalf>>),
    Plain(OwnedReadHalf),
}

enum Output {
    Tls(Box<tls::Writer<OwnedWriteHalf>>),
    Plain(OwnedWriteHalf),
}

impl Input {
    /// Some bytes, or none once the TV hung up.
    async fn read(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        match self {
            Self::Tls(r) => r.read().await,
            Self::Plain(r) => {
                let mut bytes = vec![0; 16 * 1024];
                let len = r.read(&mut bytes).await?;
                bytes.truncate(len);
                Ok((len > 0).then_some(bytes))
            }
        }
    }
}

impl Output {
    async fn say(&mut self, what: &str, payload: Option<(&str, Value)>) -> std::io::Result<()> {
        let mut message = json!({ "type": what, "v": VERSION });
        if let Some((key, value)) = payload {
            message[key] = value;
        }
        let body = message.to_string();
        let frame = [&(body.len() as u32).to_be_bytes()[..], body.as_bytes()].concat();
        match self {
            Self::Tls(w) => w.write(&frame).await,
            Self::Plain(w) => w.write_all(&frame).await,
        }
    }
}

/// The messages in a stream of bytes, as they become whole.
#[derive(Default)]
pub(crate) struct Frames(Vec<u8>);

impl Frames {
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    pub(crate) fn next(&mut self) -> std::io::Result<Option<Value>> {
        let Some(head) = self.0.first_chunk::<4>() else { return Ok(None) };
        let len = u32::from_be_bytes(*head) as usize;
        if len > LARGEST {
            return Err(Error::new(ErrorKind::InvalidData, "a frame too large"));
        }
        if self.0.len() < 4 + len {
            return Ok(None);
        }
        let message = serde_json::from_slice(&self.0[4..4 + len]).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
        self.0.drain(..4 + len);
        Ok(Some(message))
    }
}

/// Connects to a TV, says who this is, and waits until it is let in: a TV it has no business with hangs up.
pub async fn connect(tv: &Found, who: &Who) -> std::io::Result<Tv> {
    let opening = async {
        let stream = TcpStream::connect(tv.at).await?;
        stream.set_nodelay(true)?;
        let (read, write) = stream.into_split();
        Ok::<_, Error>(match tv.transport {
            Transport::Tls => {
                let (r, w) = tls::connect(read, write, PSK).await?;
                (Input::Tls(Box::new(r)), Output::Tls(Box::new(w)))
            }
            Transport::Plain => (Input::Plain(read), Output::Plain(write)),
        })
    };
    let (input, output) = tokio::time::timeout(CONNECT, opening).await.map_err(|_| Error::from(ErrorKind::TimedOut))??;
    // Reading a record cannot be broken off halfway, so it is a task of its own.
    let (heard, messages) = mpsc::channel(64);
    tokio::spawn(listen(input, heard));
    let (state_tx, state) = watch::channel(None);
    let (orders_tx, orders) = mpsc::unbounded_channel();
    let let_in = oneshot::channel();
    let said = broadcast::channel(UNREAD).0;
    let talk = Talk { output, state: state_tx, said: said.clone(), hello: Hello::default(), receipts: false, pending: HashMap::new(), number: 0 };
    tokio::spawn(talk.run(who.clone(), messages, orders, let_in.0));
    let hello = match tokio::time::timeout(CONNECT, let_in.1).await {
        Ok(Ok(hello)) => hello,
        Ok(Err(_)) => return Err(ErrorKind::PermissionDenied.into()),
        Err(_) => return Err(ErrorKind::TimedOut.into()),
    };
    let name = if hello.device_name.is_empty() { tv.name.clone() } else { hello.device_name };
    Ok(Tv { name, id: hello.device_id, at: tv.at, transport: tv.transport, features: Arc::new(hello.features), state, orders: orders_tx, said })
}

async fn listen(mut input: Input, heard: mpsc::Sender<Value>) {
    let mut frames = Frames::default();
    loop {
        loop {
            match frames.next() {
                Ok(Some(message)) => {
                    if heard.send(message).await.is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(e) => return tracing::debug!("silo tv: {e}"),
            }
        }
        match input.read().await {
            Ok(Some(bytes)) => frames.push(&bytes),
            Ok(None) => return,
            Err(e) => return tracing::debug!("silo tv: {e}"),
        }
    }
}

struct Talk {
    output: Output,
    state: watch::Sender<Option<Playing>>,
    /// Passed on as it is, for whoever starts a title.
    said: broadcast::Sender<Value>,
    hello: Hello,
    /// The TV says of each command whether it took it.
    receipts: bool,
    pending: HashMap<String, Receipt>,
    number: u64,
}

impl Talk {
    async fn run(mut self, who: Who, mut messages: mpsc::Receiver<Value>, mut orders: mpsc::UnboundedReceiver<Order>, let_in: oneshot::Sender<Hello>) {
        let mut let_in = Some(let_in);
        let mut last_heard = Instant::now();
        loop {
            let done = tokio::select! {
                message = tokio::time::timeout_at(last_heard + SILENCE, messages.recv()) => match message {
                    Ok(Some(message)) => {
                        last_heard = Instant::now();
                        self.heard(&message, &who, &mut let_in).await
                    }
                    Ok(None) | Err(_) => return,
                },
                order = orders.recv() => match order {
                    Some(Order::Command(command, receipt)) => self.order(command, receipt).await,
                    Some(Order::Say(kind, key, content)) => self.output.say(kind, Some((key, content))).await,
                    // Nobody is interested any more.
                    None => {
                        let _ = self.output.say("close", None).await;
                        return;
                    }
                },
            };
            if let Err(e) = done {
                return tracing::debug!("silo tv: {e}");
            }
        }
    }

    async fn heard(&mut self, message: &Value, who: &Who, let_in: &mut Option<oneshot::Sender<Hello>>) -> std::io::Result<()> {
        match message["type"].as_str().unwrap_or_default() {
            "hello" => {
                let hello = &message["hello"];
                self.hello = serde_json::from_value(hello.clone()).unwrap_or_default();
                self.receipts = self.hello.features.iter().any(|f| f == RECEIPTS);
                let same = |theirs: &Value, ours: &str| !ours.is_empty() && theirs.as_str() == Some(ours);
                if !same(&hello["serverIdentity"], &who.identity) && !same(&hello["serverId"], &who.server) {
                    return Err(Error::new(ErrorKind::PermissionDenied, "signed in to another server"));
                }
                let mut own = json!({
                    "role": "phone", "deviceName": who.device_name, "deviceId": who.device_id, "serverId": who.server,
                    "supportedVersions": [VERSION], "features": FEATURES, "passive": true, "clientKind": "integration",
                });
                if !who.identity.is_empty() {
                    own["serverIdentity"] = json!(who.identity);
                }
                self.output.say("hello", Some(("hello", own))).await?;
            }
            "ping" => self.output.say("pong", None).await?,
            "state" => {
                match serde_json::from_value::<State>(message["state"].clone()) {
                    Ok(state) => self.plays(state),
                    Err(e) => tracing::warn!("silo tv state: {e}"),
                }
                // The first state is what tells that it let us in.
                if let Some(let_in) = let_in.take() {
                    let _ = let_in.send(self.hello.clone());
                }
            }
            "command_receipt" => {
                let receipt = &message["commandReceipt"];
                if let Some(waiting) = receipt["commandId"].as_str().and_then(|id| self.pending.remove(id)) {
                    let taken = receipt["accepted"].as_bool().unwrap_or(false);
                    let _ = waiting.send(taken.then_some(()).ok_or_else(|| format!("The TV did not take it: {}", receipt["code"].as_str().unwrap_or("no reason given"))));
                }
            }
            kind @ ("error" | "handoff_challenge" | "handoff_ready" | "handoff_cancel") => {
                if let Some(why) = message["error"]["message"].as_str().or(message["handoffCancel"]["message"].as_str()) {
                    tracing::info!("silo tv {}: {kind}: {why}", self.hello.device_name);
                }
                let _ = self.said.send(message.clone());
            }
            "close" => return Err(Error::new(ErrorKind::ConnectionAborted, message["close"]["reason"].as_str().unwrap_or("closed").to_string())),
            _ => {}
        }
        Ok(())
    }

    /// The TV says where it is twice a second; the screen counts on by itself, so only news is passed on.
    fn plays(&self, mut state: State) {
        let now = Instant::now();
        let mut at = now;
        if let Some(before) = self.state.borrow().as_ref() {
            if before.state.is_playing == state.is_playing && (before.position() - state.current_time).abs() < DRIFT {
                (state.current_time, at) = (before.state.current_time, before.at);
            }
        }
        let next = Some(Playing { state, at });
        self.state.send_if_modified(|s| {
            let news = *s != next;
            *s = next;
            news
        });
    }

    async fn order(&mut self, command: Command, receipt: Receipt) -> std::io::Result<()> {
        self.number += 1;
        let id = format!("r3me-{}", self.number);
        let mut control = command.json();
        control["commandId"] = json!(id);
        // Not for what plays next, should that have begun meanwhile.
        if let Some(session) = self.state.borrow().as_ref().and_then(|p| p.state.session_id.clone()) {
            control["sessionId"] = json!(session);
        }
        self.output.say("control", Some(("control", control))).await?;
        self.pending.retain(|_, r| !r.is_closed());
        if self.receipts {
            self.pending.insert(id, receipt);
        } else {
            let _ = receipt.send(Ok(()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_put_together_however_they_arrive() {
        let frame = |v: &Value| [&(v.to_string().len() as u32).to_be_bytes()[..], v.to_string().as_bytes()].concat();
        let (a, b) = (json!({"type": "ping", "v": 2}), json!({"type": "state", "state": {"title": "Ünïcode"}}));
        let bytes = [frame(&a), frame(&b)].concat();
        for size in [1, 3, 7, bytes.len()] {
            let mut frames = Frames::default();
            let mut got = Vec::new();
            for part in bytes.chunks(size) {
                frames.push(part);
                while let Some(m) = frames.next().unwrap() {
                    got.push(m);
                }
            }
            assert_eq!(got, [a.clone(), b.clone()], "in parts of {size}");
        }
        let mut frames = Frames::default();
        frames.push(&(LARGEST as u32 + 1).to_be_bytes());
        assert!(frames.next().is_err());
    }

    #[tokio::test]
    async fn a_tv_that_says_nothing_any_more_is_gone_however_much_it_is_told() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let found = Found { name: "TV".into(), at: listener.local_addr().unwrap(), transport: Transport::Plain, server: String::new(), identity: "home".into(), playing: false };
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            for said in [json!({ "type": "hello", "hello": { "serverIdentity": "home" } }), json!({ "type": "state", "state": {} })] {
                let said = said.to_string();
                stream.write_all(&[&(said.len() as u32).to_be_bytes()[..], said.as_bytes()].concat()).await.unwrap();
            }
            // The power goes: the connection stays as it is.
            std::future::pending::<()>().await;
        });
        let tv = connect(&found, &Who { identity: "home".into(), ..Who::default() }).await.unwrap();
        tokio::time::pause();
        for _ in 0..10 {
            if !tv.say("nudge", "nudge", json!({})) {
                return;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        panic!("twenty seconds without a word, and it still counts as there");
    }
}
