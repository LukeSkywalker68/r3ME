//! One TV, spoken to over the home network as Silo's own phone apps do: its state as it changes, and commands that it
//! says it took. This side says it is an integration and passive, so the TV shows nothing of it on screen.
//!
//! A frame is its length in four bytes and a JSON message. The key of the TLS under it is the same in every Silo app, so
//! it hides nothing from anybody at home: nothing secret is ever sent this way.

use crate::lan::discover::{Found, Transport};
use crate::lan::tls::{self, Psk};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Error, ErrorKind};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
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
/// What this side can take: `SiloControlFeature`.
const FEATURES: [&str; 3] = ["close_reason", "context_actions_v1", RECEIPTS];
const RECEIPTS: &str = "command_receipt_v1";

/// Who this is, to a TV: one that is signed in to another server lets nobody in.
#[derive(Debug, Clone, PartialEq)]
pub struct Who {
    pub device_id: String,
    pub device_name: String,
    /// The id Silo's apps make from the server's address, and the server's own.
    pub server: String,
    pub identity: String,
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

/// A TV that let us in. The conversation ends when the last of these is dropped.
#[derive(Clone)]
pub struct Tv {
    state: watch::Receiver<Option<Playing>>,
    commands: mpsc::UnboundedSender<(Command, Receipt)>,
}

impl Tv {
    /// What it plays; the sender is gone once the TV is.
    pub fn state(&self) -> watch::Receiver<Option<Playing>> {
        self.state.clone()
    }

    pub async fn tell(&self, command: Command) -> Result<(), String> {
        let (receipt, taken) = oneshot::channel();
        let gone = || "The TV is gone".to_string();
        self.commands.send((command, receipt)).map_err(|_| gone())?;
        tokio::time::timeout(RECEIPT, taken).await.map_err(|_| "The TV did not answer".to_string())?.map_err(|_| gone())?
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
    let (state_tx, mut state) = watch::channel(None);
    let (commands, orders) = mpsc::unbounded_channel();
    let let_in = oneshot::channel();
    let talk = Talk { output, state: state_tx, receipts: false, pending: HashMap::new(), number: 0 };
    tokio::spawn(talk.run(who.clone(), messages, orders, let_in.0));
    match tokio::time::timeout(CONNECT, let_in.1).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => return Err(ErrorKind::PermissionDenied.into()),
        Err(_) => return Err(ErrorKind::TimedOut.into()),
    }
    state.mark_unchanged();
    Ok(Tv { state, commands })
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
    /// The TV says of each command whether it took it.
    receipts: bool,
    pending: HashMap<String, Receipt>,
    number: u64,
}

impl Talk {
    async fn run(mut self, who: Who, mut messages: mpsc::Receiver<Value>, mut orders: mpsc::UnboundedReceiver<(Command, Receipt)>, let_in: oneshot::Sender<()>) {
        let mut let_in = Some(let_in);
        loop {
            let done = tokio::select! {
                message = tokio::time::timeout(SILENCE, messages.recv()) => match message {
                    Ok(Some(message)) => self.heard(&message, &who, &mut let_in).await,
                    Ok(None) | Err(_) => return,
                },
                order = orders.recv() => match order {
                    Some((command, receipt)) => self.order(command, receipt).await,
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

    async fn heard(&mut self, message: &Value, who: &Who, let_in: &mut Option<oneshot::Sender<()>>) -> std::io::Result<()> {
        match message["type"].as_str().unwrap_or_default() {
            "hello" => {
                let hello = &message["hello"];
                self.receipts = hello["features"].as_array().is_some_and(|all| all.iter().any(|f| f == RECEIPTS));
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
                // The first state is what tells that it let us in.
                if let Some(let_in) = let_in.take() {
                    let _ = let_in.send(());
                }
                match serde_json::from_value::<State>(message["state"].clone()) {
                    Ok(state) => self.plays(state),
                    Err(e) => tracing::warn!("silo tv state: {e}"),
                }
            }
            "command_receipt" => {
                let receipt = &message["commandReceipt"];
                if let Some(waiting) = receipt["commandId"].as_str().and_then(|id| self.pending.remove(id)) {
                    let taken = receipt["accepted"].as_bool().unwrap_or(false);
                    let _ = waiting.send(taken.then_some(()).ok_or_else(|| format!("The TV did not take it: {}", receipt["code"].as_str().unwrap_or("no reason given"))));
                }
            }
            "error" => tracing::info!("silo tv: {}", message["error"]["message"].as_str().or(message["error"]["code"].as_str()).unwrap_or("error")),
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
}
