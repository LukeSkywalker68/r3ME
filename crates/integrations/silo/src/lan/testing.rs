//! A TV with Silo open, on this machine: it speaks as Silo's TV apps do, plays what it is told to, and keeps the commands
//! it was given.

use super::discover::{Found, Transport};
use super::link::{Frames, PSK};
use super::tls;
use super::Find;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

#[derive(Clone)]
pub struct FakeTv(Arc<Tv>);

struct Tv {
    found: Found,
    /// The state as it is sent; a change goes out to everybody.
    state: watch::Sender<Value>,
    commands: watch::Sender<Vec<Value>>,
    /// Refuses commands with this code.
    refuse: Mutex<Option<String>>,
    /// Everybody is hung up on when this goes up.
    kicks: watch::Sender<u32>,
    hellos: Mutex<Vec<Value>>,
}

impl FakeTv {
    /// One signed in to the server with this identity, playing nothing yet.
    pub async fn start(name: &str, identity: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let found = Found { name: name.into(), at: listener.local_addr().unwrap(), transport: Transport::Tls, server: String::new(), identity: identity.into(), playing: false };
        let tv = Self(Arc::new(Tv { found, state: watch::channel(idle()).0, commands: watch::channel(Vec::new()).0, refuse: Mutex::default(), kicks: watch::channel(0).0, hellos: Mutex::default() }));
        let this = tv.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let this = this.clone();
                tokio::spawn(async move { drop(this.serve(stream).await) });
            }
        });
        tv
    }

    /// What looking for TVs at home comes back with: these.
    pub fn found(all: &[Self]) -> Find {
        let found: Vec<Found> = all.iter().map(|t| t.0.found.clone()).collect();
        Arc::new(move |_| {
            let found = found.clone();
            Box::pin(async move { Ok(found) })
        })
    }

    /// Plays this session, with two audio and two subtitle tracks.
    pub fn play(&self, session: &str, content: &str, position: f64) {
        let track = |kind: &str, id: i64, title: &str, detail: &str| json!({ "kind": kind, "trackId": id, "title": title, "detail": detail });
        let mut state = idle();
        let playing = json!({
            "sessionId": session, "contentId": content, "title": "On the TV", "isPlaying": true, "currentTime": position, "duration": 6000.0,
            "audioTracks": [track("audio", 11, "English", "TrueHD Atmos 7.1"), track("audio", 12, "German", "AC3 5.1")],
            "subtitleTracks": [track("subtitle", 21, "English", "SRT"), track("subtitle", 22, "German", "PGS")], "selectedAudioTrackId": 11,
        });
        for (key, value) in playing.as_object().expect("an object") {
            state[key] = value.clone();
        }
        self.0.state.send_replace(state);
    }

    pub fn set(&self, key: &str, value: Value) {
        self.0.state.send_modify(|s| s[key] = value);
    }

    pub fn refuse(&self, code: Option<&str>) {
        *self.0.refuse.lock().unwrap() = code.map(str::to_string);
    }

    /// Hangs up on everybody.
    pub fn kick(&self) {
        self.0.kicks.send_modify(|n| *n += 1);
    }

    pub fn hellos(&self) -> Vec<Value> {
        self.0.hellos.lock().unwrap().clone()
    }

    /// Waits until it was given `n` commands, and returns their names with what they carry.
    pub async fn commands(&self, n: usize) -> Vec<Value> {
        let mut commands = self.0.commands.subscribe();
        let enough = async {
            while commands.borrow_and_update().len() < n {
                commands.changed().await.expect("open");
            }
        };
        tokio::time::timeout(Duration::from_secs(5), enough).await.expect("in time");
        let all = commands.borrow().clone();
        all
    }

    async fn serve(&self, stream: TcpStream) -> std::io::Result<()> {
        let mut kicks = self.0.kicks.subscribe();
        let (read, write) = stream.into_split();
        let (mut reader, mut writer) = tls::accept(read, write, PSK).await?;
        let (heard, mut messages) = mpsc::channel(16);
        tokio::spawn(async move {
            let mut frames = Frames::default();
            while let Ok(Some(bytes)) = reader.read().await {
                frames.push(&bytes);
                while let Ok(Some(message)) = frames.next() {
                    if heard.send(message).await.is_err() {
                        return;
                    }
                }
            }
        });
        let frame = |v: Value| {
            let body = v.to_string();
            [&(body.len() as u32).to_be_bytes()[..], body.as_bytes()].concat()
        };
        let hello = json!({ "role": "tv", "deviceName": self.0.found.name, "deviceId": "tv-1", "serverId": "", "serverName": "Home", "supportedVersions": [1, 2], "serverIdentity": self.0.found.identity, "features": ["multi_controller", "close_reason", "context_actions_v1", "command_receipt_v1"] });
        writer.write(&frame(json!({ "type": "hello", "v": 2, "hello": hello }))).await?;
        let mut state = self.0.state.subscribe();
        let mut let_in = false;
        let mut ping = tokio::time::interval(Duration::from_secs(3));
        loop {
            let answer = tokio::select! {
                message = messages.recv() => {
                    let Some(message) = message else { return Ok(()) };
                    match message["type"].as_str().unwrap_or_default() {
                        "hello" => {
                            self.0.hellos.lock().unwrap().push(message["hello"].clone());
                            if message["hello"]["serverIdentity"] != self.0.found.identity.as_str() {
                                writer.write(&frame(json!({ "type": "close", "v": 2, "close": { "reason": "unauthorized" } }))).await?;
                                return Ok(());
                            }
                            let_in = true;
                            json!({ "type": "state", "v": 2, "state": state.borrow_and_update().clone() })
                        }
                        "control" => {
                            let refused = self.0.refuse.lock().unwrap().clone();
                            let mut control = message["control"].clone();
                            let id = control["commandId"].take();
                            if refused.is_none() {
                                self.obey(&control);
                            }
                            json!({ "type": "command_receipt", "v": 2, "commandReceipt": { "commandId": id, "accepted": refused.is_none(), "code": refused } })
                        }
                        "close" => return Ok(()),
                        _ => continue,
                    }
                }
                Ok(()) = state.changed(), if let_in => json!({ "type": "state", "v": 2, "state": state.borrow_and_update().clone() }),
                _ = ping.tick() => json!({ "type": "ping", "v": 2 }),
                _ = kicks.changed() => return Ok(()),
            };
            writer.write(&frame(answer)).await?;
        }
    }

    fn obey(&self, control: &Value) {
        let mut kept = control.clone();
        kept.as_object_mut().expect("an object").retain(|k, _| k != "commandId" && k != "sessionId");
        match control["name"].as_str().unwrap_or_default() {
            "play" => self.set("isPlaying", json!(true)),
            "pause" => self.set("isPlaying", json!(false)),
            "seek" => self.set("currentTime", control["seconds"].clone()),
            "select_audio_track" => self.set("selectedAudioTrackId", control["trackId"].clone()),
            "select_subtitle_track" => self.set("selectedSubtitleTrackId", control["trackId"].clone()),
            "stop" => drop(self.0.state.send_replace(idle())),
            _ => {}
        }
        self.0.commands.send_modify(|c| c.push(kept));
    }
}

/// What a TV says while it plays nothing.
fn idle() -> Value {
    json!({
        "contentId": null, "sessionId": null, "title": "", "subtitle": null, "isPlaying": false, "isLoading": false, "isBuffering": false, "currentTime": 0.0, "duration": 0.0,
        "audioTracks": [], "subtitleTracks": [], "selectedAudioTrackId": null, "selectedSubtitleTrackId": null, "qualityOptions": [], "activeQualityId": "", "isQualitySwitching": false,
        "playbackSpeed": 1.0, "videoGravity": "fit", "hdrEnabled": false, "supportsVideoGravity": false, "volume": 1.0, "isMuted": false, "hasNextEpisode": false, "nextEpisodeTitle": null, "error": null,
    })
}
