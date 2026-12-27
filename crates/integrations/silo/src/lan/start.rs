//! Starting a title on a TV at home, the way Silo's phone apps do. This remote offers the TV the profile it is signed in
//! with; the TV says when it is ready to play for that one, and is told the title. A TV that is on this profile itself is
//! ready at once. Any other borrows it: it asks the server, where this remote has to approve that, plays, and gives the
//! profile back when the title is over.

use super::link::{Playing, Tv, Who};
use crate::api::uuid;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use tokio::time::Instant;

/// How long the TV gets to say that it is ready or what that takes, and to be ready once that was approved: as long as
/// Silo's phone apps wait.
const ANSWER: Duration = Duration::from_secs(15);
const READY: Duration = Duration::from_secs(35);
/// The TV gives a title this long to begin.
const BEGIN: Duration = Duration::from_secs(30);
/// While the title from just before is still on its way to the TV's player, it takes no other: asked again after this
/// long, and so many times.
const AGAIN: Duration = Duration::from_secs(1);
const TRIES: usize = 20;

/// What the TVs gave this remote to be recognized by, each by its id: a profile that one has borrowed already is not
/// asked for a second time.
pub type Loans = Arc<Mutex<HashMap<String, String>>>;

/// What a TV that wants to borrow the profile asked the server for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Challenge {
    pub user_code: String,
    pub match_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// Why, in words for the user.
    Said(String),
    /// The TV did not answer, or is gone.
    Silent,
}

enum Turn {
    /// The TV is still at the title from before.
    Busy,
    /// Its viewer picked another profile this very moment.
    Changed,
    Over(Failed),
}

impl From<Failed> for Turn {
    fn from(failed: Failed) -> Self {
        Self::Over(failed)
    }
}

/// What the TV answers on the way to a title.
enum Answer {
    Ready(Option<String>),
    Challenge(Challenge),
}

/// Starts `content` where the profile left it, and returns once it plays. `title` is what the TV shows meanwhile;
/// `approve` lends it the profile, on the server.
pub async fn start<F>(tv: &Tv, who: &Who, loans: &Loans, content: &str, title: &str, approve: impl Fn(Challenge) -> F) -> Result<(), Failed>
where
    F: Future<Output = Result<(), String>>,
{
    let mut changed = false;
    for _ in 0..TRIES {
        match attempt(tv, who, loans, content, title, &approve).await {
            Ok(()) => return Ok(()),
            Err(Turn::Changed) if !std::mem::replace(&mut changed, true) => {}
            Err(Turn::Busy) => tokio::time::sleep(AGAIN).await,
            Err(Turn::Over(failed)) => return Err(failed),
            Err(Turn::Changed) => break,
        }
    }
    Err(Failed::Said(format!("{} is busy", tv.name)))
}

async fn attempt<F>(tv: &Tv, who: &Who, loans: &Loans, content: &str, title: &str, approve: &impl Fn(Challenge) -> F) -> Result<(), Turn>
where
    F: Future<Output = Result<(), String>>,
{
    let mut talk = Talk { tv, said: tv.hear(), state: tv.state(), request: uuid() };
    let mut offer = json!({ "requestId": talk.request, "serverId": who.server, "serverURL": who.address, "profileId": who.profile });
    let known = loans.lock().unwrap().get(&tv.id).cloned().unwrap_or_default();
    let rest = [("serverIdentity", &who.identity), ("userId", &who.user), ("profileName", &who.profile_name), ("resumeToken", &known), ("title", &title.to_string())];
    for (key, value) in rest.into_iter().filter(|(_, v)| !v.is_empty()) {
        offer[key] = json!(value);
    }
    talk.say("handoff_offer", "handoffOffer", offer)?;
    let mut until = Instant::now() + ANSWER;
    let proof = loop {
        match talk.answer(until).await? {
            Answer::Ready(proof) => break proof,
            Answer::Challenge(challenge) => {
                if let Err(why) = approve(challenge).await {
                    let _ = talk.say("handoff_cancel", "handoffCancel", json!({ "requestId": talk.request, "reason": "controller_cancelled" }));
                    return Err(Failed::Said(why).into());
                }
                if tv.knows("handoff_approved") {
                    talk.say("handoff_approved", "handoffApproved", json!({ "requestId": talk.request }))?;
                }
                until = Instant::now() + READY;
            }
        }
    };
    if let Some(proof) = proof {
        loans.lock().unwrap().insert(tv.id.clone(), proof);
    }
    let before = tv.state().borrow().clone();
    talk.say("launch", "launch", json!({ "serverId": who.server, "playback": { "contentId": content, "startFromBeginning": false } }))?;
    talk.begins(content, before.as_ref()).await
}

/// One try with a TV.
struct Talk<'a> {
    tv: &'a Tv,
    said: broadcast::Receiver<Value>,
    state: watch::Receiver<Option<Playing>>,
    request: String,
}

impl Talk<'_> {
    fn say(&self, kind: &'static str, key: &'static str, content: Value) -> Result<(), Failed> {
        self.tv.say(kind, key, content).then_some(()).ok_or(Failed::Silent)
    }

    /// The TV's next message about this try.
    async fn answer(&mut self, until: Instant) -> Result<Answer, Turn> {
        loop {
            let message = tokio::select! {
                message = self.said.recv() => message,
                changed = self.state.changed() => {
                    changed.map_err(|_| Failed::Silent)?;
                    continue;
                }
                () = tokio::time::sleep_until(until) => return Err(Failed::Silent.into()),
            };
            // One that got lost in a flood of others is not waited for any longer than the rest.
            let Ok(message) = message else { continue };
            let about = |key: &str| message[key]["requestId"] == self.request.as_str();
            match message["type"].as_str().unwrap_or_default() {
                "handoff_ready" if about("handoffReady") => return Ok(Answer::Ready(message["handoffReady"]["resumeToken"].as_str().map(str::to_string))),
                "handoff_challenge" if about("handoffChallenge") => return Ok(Answer::Challenge(serde_json::from_value(message["handoffChallenge"].clone()).unwrap_or_default())),
                "handoff_cancel" if about("handoffCancel") => return Err(self.refused(&message["handoffCancel"], "reason")),
                "error" => return Err(self.refused(&message["error"], "code")),
                _ => {}
            }
        }
    }

    /// Waits until the title plays, or for the reason why it does not.
    async fn begins(&mut self, content: &str, before: Option<&Playing>) -> Result<(), Turn> {
        let until = Instant::now() + BEGIN;
        // The TV goes on telling of the title from before for a moment, which may be the same one.
        let old = |p: &Playing| before.is_some_and(|b| b.state.content_id == p.state.content_id && b.state.session_id == p.state.session_id);
        let mut loading = false;
        loop {
            let now = self.state.borrow_and_update().clone().filter(|p| p.state.content_id.as_deref() == Some(content) && (loading || !old(p) || p.state.is_loading));
            if let Some(Playing { state, .. }) = now {
                loading |= state.is_loading;
                match state.error.filter(|e| !e.is_empty()) {
                    Some(why) => return Err(Failed::Said(why).into()),
                    None if !state.is_loading => return Ok(()),
                    None => {}
                }
            }
            tokio::select! {
                changed = self.state.changed() => changed.map_err(|_| Failed::Silent)?,
                Ok(message) = self.said.recv() => if message["type"] == "error" {
                    return Err(self.refused(&message["error"], "code"));
                },
                () = tokio::time::sleep_until(until) => return Err(Failed::Said(format!("{} did not start it", self.tv.name)).into()),
            }
        }
    }

    fn refused(&self, content: &Value, code: &str) -> Turn {
        let said = |key: &str| content[key].as_str().filter(|t| !t.is_empty());
        match said(code) {
            Some("launch_pending") => Turn::Busy,
            Some("handoff_required") => Turn::Changed,
            code => {
                let why = said("message").map(|m| m.trim_end_matches('.').to_string());
                Failed::Said(why.unwrap_or_else(|| format!("{} did not take it: {}", self.tv.name, code.unwrap_or("no reason given")))).into()
            }
        }
    }
}
