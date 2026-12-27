//! A TV with Silo open, on this machine: it speaks as Silo's TV apps do, plays what it is told to, borrows a profile for
//! it when it is on another, and keeps what it was given.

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
    /// How many are let in.
    here: watch::Sender<usize>,
    /// Its app is in front: it can be found, and connected to.
    open: watch::Sender<bool>,
    titles: Mutex<Titles>,
}

/// What it knows of starting titles.
#[derive(Default)]
struct Titles {
    /// The profile it is on, and the one it has on loan, with what it gave the lender to be recognized by.
    profile: String,
    borrowed: Option<(String, String)>,
    /// The offer it asked the server about, until it hears that the loan was approved.
    asked: Option<Value>,
    /// Who was offered last may start one title.
    ready: bool,
    offers: Vec<Value>,
    launches: Vec<Value>,
    cancelled: usize,
    /// Refuses titles with this error, so many times.
    fails: Option<(Value, usize)>,
    /// Titles it cannot play, and why.
    broken: Vec<(String, String)>,
    /// It says nothing to an offer.
    mute: bool,
    played: usize,
}

/// How long a title takes to begin.
const BEGIN: Duration = Duration::from_millis(40);

impl FakeTv {
    /// One signed in to the server with this identity, playing nothing yet.
    pub async fn start(name: &str, identity: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let found = Found { name: name.into(), at: listener.local_addr().unwrap(), transport: Transport::Tls, server: String::new(), identity: identity.into(), playing: false };
        let tv = Self(Arc::new(Tv { found, state: watch::channel(idle()).0, commands: watch::channel(Vec::new()).0, refuse: Mutex::default(), kicks: watch::channel(0).0, hellos: Mutex::default(), here: watch::channel(0).0, open: watch::channel(true).0, titles: Mutex::default() }));
        let this = tv.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                if !*this.0.open.borrow() {
                    continue;
                }
                let this = this.clone();
                tokio::spawn(async move { drop(this.serve(stream).await) });
            }
        });
        tv
    }

    /// What looking for TVs at home comes to: these, while they are open.
    pub fn found(all: &[Self]) -> Find {
        let all = all.to_vec();
        Arc::new(move |tell| {
            for tv in all.iter().filter(|t| *t.0.open.borrow()) {
                let _ = tell.send(tv.0.found.clone());
            }
            Box::pin(async { Ok(()) })
        })
    }

    pub fn whereabouts(&self) -> &Found {
        &self.0.found
    }

    /// Its viewer leaves Silo, and comes back to it.
    pub fn close(&self) {
        self.0.open.send_replace(false);
        self.0.state.send_replace(idle());
        self.kick();
    }

    /// What it plays ends.
    pub fn stop(&self) {
        self.0.state.send_replace(idle());
    }

    pub fn open(&self) {
        self.0.open.send_replace(true);
    }

    /// It cannot be found, and plays on.
    pub fn close_to_newcomers(&self) {
        self.0.open.send_replace(false);
    }

    fn titles(&self) -> std::sync::MutexGuard<'_, Titles> {
        self.0.titles.lock().unwrap()
    }

    /// The profile its viewer is on.
    pub fn on_profile(&self, id: &str) {
        self.titles().profile = id.into();
    }

    pub fn offers(&self) -> Vec<Value> {
        self.titles().offers.clone()
    }

    pub fn launches(&self) -> Vec<Value> {
        self.titles().launches.clone()
    }

    /// Waits until who offered a profile takes that back.
    pub async fn told_that_nothing_comes_of_it(&self) {
        let told = async {
            while self.titles().cancelled == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), told).await.expect("in time");
    }

    /// Refuses the next titles with this error, so many times.
    pub fn launch_fails(&self, code: &str, message: &str, times: usize) {
        self.titles().fails = Some((json!({ "code": code, "message": message }), times));
    }

    pub fn cannot_play(&self, content: &str, why: &str) {
        self.titles().broken.push((content.into(), why.into()));
    }

    /// From here on it does not answer when it is offered a profile.
    pub fn mute_handoffs(&self) {
        self.titles().mute = true;
    }

    /// Waits until nobody is connected any more.
    pub async fn hung_up_on(&self) {
        let mut here = self.0.here.subscribe();
        let nobody = here.wait_for(|n| *n == 0);
        tokio::time::timeout(Duration::from_secs(5), nobody).await.expect("in time").expect("open");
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
        self.0.here.send_modify(|n| *n += 1);
        let _here = Here(self.clone());
        let id = format!("tv-{}", self.0.found.at.port());
        let hello = json!({ "role": "tv", "deviceName": self.0.found.name, "deviceId": id, "serverId": "", "serverName": "Home", "supportedVersions": [1, 2], "serverIdentity": self.0.found.identity, "features": ["multi_controller", "close_reason", "resume_token", "handoff_approved", "context_actions_v1", "command_receipt_v1"] });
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
                        "handoff_offer" => match self.offered(&message["handoffOffer"]) {
                            Some(answer) => answer,
                            None => continue,
                        },
                        "handoff_approved" if self.titles().asked.as_ref().is_some_and(|o| o["requestId"] == message["handoffApproved"]["requestId"]) => match self.approved() {
                            Some(answer) => answer,
                            None => continue,
                        },
                        "handoff_cancel" => {
                            let mut titles = self.titles();
                            (titles.asked, titles.ready) = (None, false);
                            titles.cancelled += 1;
                            continue;
                        }
                        "launch" => match self.launch(&message["launch"]) {
                            Some(error) => json!({ "type": "error", "v": 2, "error": error }),
                            None => continue,
                        },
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

    /// Ready at once for its own profile, or one it has on loan from who offers it; else it asks for the loan.
    fn offered(&self, offer: &Value) -> Option<Value> {
        let mut titles = self.titles();
        titles.offers.push(offer.clone());
        if titles.mute {
            return None;
        }
        let profile = offer["profileId"].as_str().unwrap_or_default();
        let on_loan = titles.borrowed.as_ref().is_some_and(|(p, token)| p == profile && offer["resumeToken"] == token.as_str());
        if titles.borrowed.is_none() && titles.profile == profile || on_loan {
            titles.ready = true;
            return Some(ready(offer, None));
        }
        (titles.asked, titles.ready) = (Some(offer.clone()), false);
        Some(json!({ "type": "handoff_challenge", "v": 2, "handoffChallenge": { "requestId": offer["requestId"], "userCode": "4821-7730", "matchCode": "warm pony", "expiresAt": "2030-01-01T00:00:00Z" } }))
    }

    /// The lender says that it approved the loan.
    fn approved(&self) -> Option<Value> {
        let mut titles = self.titles();
        let offer = titles.asked.take()?;
        let token = format!("token-{}", titles.offers.len());
        titles.borrowed = Some((offer["profileId"].as_str().unwrap_or_default().to_string(), token.clone()));
        titles.ready = true;
        Some(ready(&offer, Some(token)))
    }

    /// Plays the title after a moment, or says why not.
    fn launch(&self, launch: &Value) -> Option<Value> {
        let mut titles = self.titles();
        if !std::mem::take(&mut titles.ready) {
            return Some(json!({ "code": "handoff_required", "message": "Prepare the phone profile before playing." }));
        }
        if let Some((error, times)) = titles.fails.take() {
            titles.fails = (times > 1).then(|| (error.clone(), times - 1));
            return Some(error);
        }
        titles.launches.push(launch.clone());
        titles.played += 1;
        let (content, session) = (launch["playback"]["contentId"].as_str().unwrap_or_default().to_string(), format!("lan-{}", titles.played));
        let broken = titles.broken.iter().find(|(c, _)| *c == content).map(|(_, why)| why.clone());
        drop(titles);
        let mut loading = idle();
        (loading["contentId"], loading["isLoading"]) = (json!(content), json!(true));
        self.0.state.send_replace(loading);
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(BEGIN).await;
            match broken {
                Some(why) => this.0.state.send_modify(|s| (s["isLoading"], s["error"]) = (json!(false), json!(why))),
                None => this.play(&session, &content, launch_position(&content)),
            }
        });
        None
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

/// Somebody who is let in, until they are gone.
struct Here(FakeTv);

impl Drop for Here {
    fn drop(&mut self) {
        self.0 .0.here.send_modify(|n| *n -= 1);
    }
}

fn ready(offer: &Value, token: Option<String>) -> Value {
    json!({ "type": "handoff_ready", "v": 2, "handoffReady": { "requestId": offer["requestId"], "serverId": offer["serverId"], "profileId": offer["profileId"], "sessionExpiresAt": "2030-01-01T00:00:00Z", "reused": token.is_none(), "resumeToken": token } })
}

/// Where a TV goes on with a title: the made-up server has the fourth film half an hour in.
fn launch_position(content: &str) -> f64 {
    if content == "film-4" { 1800.0 } else { 0.0 }
}

/// What a TV says while it plays nothing.
fn idle() -> Value {
    json!({
        "contentId": null, "sessionId": null, "title": "", "subtitle": null, "isPlaying": false, "isLoading": false, "isBuffering": false, "currentTime": 0.0, "duration": 0.0,
        "audioTracks": [], "subtitleTracks": [], "selectedAudioTrackId": null, "selectedSubtitleTrackId": null, "qualityOptions": [], "activeQualityId": "", "isQualitySwitching": false,
        "playbackSpeed": 1.0, "videoGravity": "fit", "hdrEnabled": false, "supportsVideoGravity": false, "volume": 1.0, "isMuted": false, "hasNextEpisode": false, "nextEpisodeTitle": null, "error": null,
    })
}
