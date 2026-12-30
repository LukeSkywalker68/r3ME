//! Asking a device to play, pause, seek and stop, and starting titles on it. A TV at home is told directly, whatever
//! profile it is on. Any other device goes through the server, and takes a title only while it plays nothing, so
//! starting another one, or the same one with another audio track, stops it first. While no TV has Silo open, the box
//! itself is told to open it on the title, with the link Silo's own tiles on a TV's home screen use.

use crate::api::{escape, uuid, Api, TIMEOUT};
use crate::catalog;
use crate::follow::Follower;
use crate::labels::track_id;
use crate::lan::start::{self, Challenge, Failed};
use crate::lan::{discover::Transport, link::Tv, AtHome};
use crate::roster::{Choice, Roster};
use crate::wire::{Device, DeviceRequest, Item, Operation, OperationRequest, Snapshot};
use r3cui_sdk::api::{LinkBox, Links, RemoteKey};
use r3cui_sdk::infrared::Answer;
use r3cui_sdk::spot::{share_a_word, Spot};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a device gets to stop what it plays.
const STOP_WITHIN: Duration = Duration::from_secs(20);
/// The server gives a device 8 s to answer and 90 s to start.
const START_WITHIN: Duration = Duration::from_secs(105);
/// The remote may just have woken: how long the devices get to be known.
const ROSTER_WITHIN: Duration = Duration::from_secs(8);
/// The same when the box can be told to open Silo: it plays the title there too if Silo turns out to be open.
const ROSTER_SOON: Duration = Duration::from_millis(2500);
/// How much later than on the server's list a TV may turn up at home, where it is better told: no other profile and no
/// older app is in the way there.
const HOME_WITHIN: Duration = Duration::from_millis(1500);
const PASSED_ON: Duration = Duration::from_millis(50);
/// How long Silo gets to open on the TV and start the title.
const OPEN_WITHIN: Duration = Duration::from_secs(60);
/// The same where only a TV at home could tell, and none has: it may be one that cannot be reached from here.
const TOLD_WITHIN: Duration = Duration::from_secs(12);
/// How often a TV that is to open Silo is looked for meanwhile.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// Once Silo is open on the TV, how long the link gets to bring it to the title.
const LINK_WITHIN: Duration = Duration::from_secs(6);
/// How long a title that is on its way on the TV may still take.
const LOAD_WITHIN: Duration = Duration::from_secs(30);
/// After a stop the player takes a moment to leave the screen, and refuses a title until it has.
const SETTLE: Duration = Duration::from_millis(700);
const TRIES: usize = 3;
/// Opens Silo and nothing in it.
const OPEN: &str = "silo://home";

/// The tracks to start with; what is not said is left to the profile's own settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Tracks {
    pub file: String,
    pub audio: Option<usize>,
    /// `Some(None)`: off.
    pub subtitle: Option<Option<usize>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Start {
    pub content: String,
    /// What it is called, as far as known: a TV shows that until the title is there.
    pub title: String,
    /// `None`: where the profile left it.
    pub position: Option<f64>,
    pub tracks: Option<Tracks>,
}

/// How starting a title went, when it went well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Started {
    /// It plays on the device of this name.
    On(String),
    /// The box of this name was told to play it, and there is no way to tell whether it does.
    Told(String),
}

#[derive(Clone)]
pub(crate) struct Player {
    pub(crate) api: Api,
    pub(crate) follower: Follower,
    /// The boxes that open links, once the app has handed them over.
    pub(crate) links: Arc<Mutex<Option<Arc<dyn Links>>>>,
}

impl Player {
    async fn send(&self, request: OperationRequest) -> crate::Result<Operation> {
        let snapshot: Snapshot = self.api.post("/playback/remote/operations", &request, TIMEOUT).await?;
        let state = snapshot.operations.iter().find(|o| o.id == request.id).cloned().unwrap_or_default();
        self.follower.take(snapshot);
        Ok(state)
    }

    /// `play`, `pause`, `seek` (with where to) or `stop_all` for what `device` plays, through the server.
    pub(crate) async fn control(&self, device: &Device, action: &'static str, position: Option<f64>) -> crate::Result<Operation> {
        self.send(OperationRequest { id: uuid(), action, source_id: device.id.clone(), session_id: device.session_id.clone(), position, ..Default::default() }).await
    }

    /// The TV at home that plays what `device` was last heard to, once it is found again: as the remote wakes, that takes
    /// a moment, and a key may be pressed by then.
    pub(crate) async fn found_again(&self, device: &Device) -> Option<Tv> {
        let of = |r: &Roster| r.others().find(|d| d.home.is_some() && d.session_id == device.session_id).and_then(|d| r.at_home(d)).map(|h| h.tv.clone());
        self.until(ROSTER_WITHIN, |r| of(r).is_some()).await.as_ref().and_then(of)
    }

    /// Starts a title on the chosen device, or on the box the user watches while no device has Silo open; or gives the
    /// reason why not, for the user. `say` is told what takes a while.
    pub(crate) async fn start(&self, start: &Start, choice: &Choice, say: impl Fn(String)) -> Result<Started, String> {
        let _following = self.follower.busy();
        self.follower.lan.look();
        let (target, at_home) = match self.target(choice).await {
            Ok(target) => target,
            Err(why) => return self.open(start, choice, why, say).await,
        };
        if let Some(tv) = at_home.filter(|tv| start.tracks.is_none() && tv.tv.transport == Transport::Tls) {
            match self.start_at_home(&tv, start).await {
                Ok(()) => return Ok(Started::On(target.name)),
                Err(Failed::Said(why)) => return Err(why),
                Err(Failed::Silent) => tracing::info!("silo: {} did not answer at home", target.name),
            }
        }
        if !target.is_listed() || !self.api.abilities().launch {
            let why = if target.is_listed() { "This Silo server cannot start titles on a TV".into() } else { format!("{} did not answer", target.name) };
            return self.open(start, choice, why, say).await;
        }
        self.start_by_server(start, choice, target, say).await
    }

    /// Starts a title on a TV at home, where the profile left it: which file and which tracks is the TV's to say, as it
    /// is for a title picked there.
    async fn start_at_home(&self, tv: &AtHome, title: &Start) -> Result<(), Failed> {
        let lan = &self.follower.lan;
        let who = lan.who().ok_or(Failed::Silent)?;
        let started = start::start(&tv.tv, &who, lan.loans(), &title.content, &title.title, |c| self.lend(c)).await;
        tracing::info!("silo: {} on {} at home: {started:?}", title.content, tv.tv.name);
        started
    }

    /// Lends a TV this remote's profile, once it is sure that this is what the TV asked the server for: a code could be
    /// another device's that wants to sign in.
    async fn lend(&self, challenge: Challenge) -> Result<(), String> {
        let asked: DeviceRequest = self.api.get("/auth/device", &[("code", &challenge.user_code)]).await.map_err(|e| e.to_string())?;
        if asked.match_code != challenge.match_code || asked.client_purpose != "remote_playback" || !asked.temporary {
            return Err("The TV asked for something other than to play".into());
        }
        self.api.post::<Value>("/auth/device/approve-handoff", &json!({ "code": challenge.user_code }), TIMEOUT).await.map(drop).map_err(|e| e.to_string())
    }

    async fn start_by_server(&self, start: &Start, choice: &Choice, target: Device, say: impl Fn(String)) -> Result<Started, String> {
        let item = catalog::details(&self.api, &start.content).await.map_err(|e| e.to_string())?;
        let files = match files(&item, start.tracks.as_ref()) {
            Ok(files) => files,
            // In parts: the TV can, by itself.
            Err(why) if !item.versions.is_empty() => return self.open(start, choice, why, say).await,
            Err(why) => return Err(why),
        };
        // A live channel is no playback that the server could stop.
        if target.plays() && target.live.is_none() {
            self.control(&target, "stop_all", None).await.map_err(|e| e.to_string())?;
            self.until(STOP_WITHIN, |r| r.device(&target.id).is_none_or(|d| !d.plays())).await.ok_or_else(|| format!("{} did not stop", target.name))?;
            tokio::time::sleep(SETTLE).await;
        }
        let position = start.position.unwrap_or(if item.user_data.played { 0.0 } else { item.user_data.position_seconds });
        let mut why = String::new();
        for file in files.iter().take(TRIES) {
            let mut request = OperationRequest { id: uuid(), action: "launch", target_ids: vec![target.id.clone()], position: Some(position.max(0.0)), content_id: start.content.clone(), file_id: file.clone(), ..Default::default() };
            if let Some(t) = &start.tracks {
                request.audio_track_id = t.audio.map(|i| track_id(file, "audio", i)).unwrap_or_default();
                request.subtitle_track_id = t.subtitle.flatten().map(|i| track_id(file, "subtitle", i)).unwrap_or_default();
                request.subtitles_off = t.subtitle == Some(None);
            }
            let id = request.id.clone();
            let mut state = self.send(request).await.map_err(|e| if e.is_conflict() { format!("{} is busy", target.name) } else { e.to_string() })?;
            if state.status == "pending" {
                let ended = |r: &Roster| r.snapshot.operations.iter().any(|o| o.id == id && o.status != "pending");
                let roster = self.until(START_WITHIN, ended).await.ok_or_else(|| format!("{} did not answer", target.name))?;
                state = roster.snapshot.operations.into_iter().find(|o| o.id == id).unwrap_or_default();
            }
            tracing::info!("silo: {} on {}: {} {}", start.content, target.name, state.status, state.reason);
            if state.status == "completed" {
                return Ok(Started::On(target.name));
            }
            // Its Silo is not in front any more, or asleep.
            if state.reason == "timeout" {
                return self.open(start, choice, reason(&state.reason, &target.name), say).await;
            }
            why = reason(&state.reason, &target.name);
            // Another file of the title may suit the device better, such as a 1080p one a TV without 4K can show.
            if state.reason != "version_unsupported" {
                break;
            }
        }
        Err(why)
    }

    /// The box to open Silo on: the one the user named the TV after, or else the one the input on now is about, or else
    /// the one Silo was last open on, or else the only one. A title is not to start in another room, so with no telling
    /// there is none.
    fn place(&self, choice: &Choice) -> Option<(Arc<dyn Links>, LinkBox)> {
        let links = self.links.lock().unwrap().clone()?;
        let boxes = links.boxes();
        let only = |which: &dyn Fn(&LinkBox) -> bool| {
            let mut these = boxes.iter().filter(|b| which(b));
            these.next().filter(|_| these.next().is_none()).cloned()
        };
        let at = |spot: &Spot| only(&|b| b.address == spot.address).or_else(|| only(&|b| share_a_word(&b.name, &spot.name)));
        let set = choice.set.as_deref().and_then(|name| {
            let known = choice.seen.as_ref().filter(|seen| seen.name == name).and_then(at);
            known.or_else(|| only(&|b| share_a_word(&b.name, name)))
        });
        let seen = || choice.seen.as_ref().and_then(at);
        let place = set.or_else(|| only(&|b| b.watched)).or_else(seen).or_else(|| only(&|_| true))?;
        Some((links, place))
    }

    /// The box the input on now is about, and whether it has Silo in front.
    pub(crate) fn watched(&self) -> Option<(LinkBox, bool)> {
        let links = self.links.lock().unwrap().clone()?;
        let watched = links.boxes().into_iter().find(|b| b.watched)?;
        let in_front = is_in_front(links.as_ref(), &watched);
        Some((watched, in_front))
    }

    /// Presses a key of the box that `device` is, for what Silo takes no command for. `false` where that is none here.
    pub(crate) fn press(&self, device: &Device, key: RemoteKey) -> bool {
        let (at, links) = (self.spot_of(device), self.links.lock().unwrap().clone());
        links.is_some_and(|links| {
            let mut these = links.boxes().into_iter().filter(|b| b.spot().is(&at));
            let on = these.next().filter(|_| these.next().is_none());
            on.is_some_and(|on| links.press(&on.id, key))
        })
    }

    /// The box that Silo's setup names, when the user sits in front of another one.
    pub(crate) fn elsewhere(&self, choice: &Choice) -> Option<String> {
        choice.set.as_ref()?;
        let (watched, _) = self.watched()?;
        self.place(choice).filter(|(_, on)| on.id != watched.id).map(|(_, on)| on.name)
    }

    /// Where a device is. One that only the server knows, by a name that is no box's, may be the TV at the only box with
    /// Silo in front.
    pub(crate) fn spot_of(&self, device: &Device) -> Spot {
        let own = device.spot();
        let Some(links) = self.links.lock().unwrap().clone().filter(|_| device.home.is_none() && device.is_tv()) else { return own };
        let boxes = links.boxes();
        if boxes.iter().any(|b| b.spot().is(&own)) {
            return own;
        }
        let mut in_front = boxes.iter().filter(|b| is_in_front(links.as_ref(), b));
        let one = in_front.next().filter(|_| in_front.next().is_none());
        // An Apple TV does not say that Silo is in front while that shows a live channel. It is the only box without digits.
        let is_apple = device.live.as_ref().is_some_and(|live| live.platform() == "tvos");
        let mut apple = boxes.iter().filter(|b| is_apple && !b.digits);
        one.or_else(|| apple.next().filter(|_| apple.next().is_none())).map_or(own, LinkBox::spot)
    }

    /// Has the box open Silo on the title, where the profile left it. `why` is what there is to say when there is no
    /// such box.
    async fn open(&self, start: &Start, choice: &Choice, why: String, say: impl Fn(String)) -> Result<Started, String> {
        // The link names a title, and no place in it or track of it.
        let Some((links, on)) = self.place(choice).filter(|_| start.tracks.is_none()) else { return Err(why) };
        say(format!("Opening Silo on {}…", on.name));
        let kind = catalog::details(&self.api, &start.content).await.map(|i| i.kind).unwrap_or_default();
        let link = format!("silo://play/{}?type={}", escape(&start.content), escape(&kind));
        let Some(opening) = links.open(&on.id, &link) else { return Err(why) };
        tracing::info!("silo: {} by its link on {}", start.content, on.name);
        let plays = |r: &Roster| r.others().find(|d| d.plays() && d.content_id == start.content).map(|d| d.name.clone());
        let is_open = |r: &Roster| r.target(choice).is_some_and(|d| d.home.is_some());
        let follows = self.api.abilities().devices;
        let mut roster = self.appears(opening, if follows { OPEN_WITHIN } else { TOLD_WITHIN }, |r| plays(r).is_some() || is_open(r)).await?;
        if roster.as_ref().is_some_and(|r| plays(r).is_none()) {
            // Silo is open there. If the link does not bring it to the title, it can be told itself by now.
            let comes = |r: &Roster| r.others().any(|d| d.home.is_some() && d.content_id == start.content);
            roster = match self.until(LINK_WITHIN, |r| plays(r).is_some() || comes(r)).await {
                Some(_) => self.until(LOAD_WITHIN, |r| plays(r).is_some()).await,
                None => {
                    let now = self.follower.roster().borrow().clone();
                    let tv = now.as_ref().and_then(|r| r.target(choice).and_then(|d| r.at_home(d))).cloned();
                    match tv {
                        Some(tv) => match self.start_at_home(&tv, start).await {
                            Ok(()) => return Ok(Started::On(tv.tv.name)),
                            Err(Failed::Said(why)) => return Err(why),
                            Err(Failed::Silent) => None,
                        },
                        None => None,
                    }
                }
            };
        }
        match roster.as_ref().and_then(plays) {
            Some(name) => Ok(Started::On(name)),
            None if follows => Err("Silo on the TV may ask who is watching".into()),
            None => Ok(Started::Told(on.name)),
        }
    }

    /// The user has gone to Silo: opens it on the TV too, unless it is open there. Without a box to do that, it is
    /// nothing to speak of: they may open it themselves.
    pub(crate) async fn open_app(&self, choice: &Choice, say: impl Fn(String)) -> Result<(), String> {
        let _following = self.follower.busy();
        self.follower.lan.look();
        // The server may list one for a while after it was closed; one at home that is there is open.
        let open = |r: &Roster| r.target(choice).is_some_and(|d| d.home.is_some() || d.plays());
        if self.until(ROSTER_SOON, open).await.is_some() {
            return Ok(());
        }
        let Some((links, on)) = self.place(choice) else { return Ok(()) };
        say(format!("Opening Silo on {}…", on.name));
        let Some(opening) = links.open(&on.id, OPEN) else { return Ok(()) };
        tracing::info!("silo: opening on {}", on.name);
        self.appears(opening, TOLD_WITHIN, open).await.map(drop)
    }

    /// The device to start a title on, and the TV itself if it can be told at home.
    async fn target(&self, choice: &Choice) -> Result<(Device, Option<AtHome>), String> {
        // The TV's app may have been opened just now: give it a moment.
        let within = if self.place(choice).is_some() { ROSTER_SOON } else { ROSTER_WITHIN };
        let of = |r: &Roster| r.target(choice).map(|d| (d.clone(), r.at_home(d).cloned()));
        let mut found = self.until(within, |r| r.target(choice).is_some()).await.as_ref().and_then(of);
        if found.as_ref().is_some_and(|(d, _)| d.is_tv() && d.home.is_none()) {
            let searched = async {
                let _ = tokio::time::timeout(HOME_WITHIN, self.follower.lan.searched()).await;
                // What was found last is on its way into the roster.
                tokio::time::sleep(PASSED_ON).await;
            };
            tokio::select! {
                _ = self.until(2 * HOME_WITHIN, |r| r.target(choice).is_some_and(|d| d.home.is_some())) => {}
                () = searched => {}
            }
            found = self.follower.roster().borrow().as_ref().and_then(of).or(found);
        }
        found.ok_or_else(|| self.nowhere(choice))
    }

    /// What to do while no TV has Silo open and no box can be told to open it.
    fn nowhere(&self, choice: &Choice) -> String {
        let on = choice.set.as_deref().unwrap_or("your TV");
        let boxes = self.links.lock().unwrap().as_ref().map_or(0, |l| l.boxes().len());
        // With several, the input on now does not tell which one it is about.
        let how = if boxes == 0 { "add the TV's box under Integrations" } else { "make the TV's box the remote of this input" };
        format!("Open Silo on {on} first. To have it opened from here, {how}.")
    }

    /// Like `until`, for a TV whose box is `opening` Silo: it is looked for all the while. The box may be longer about
    /// saying that it took the link than the TV is about showing it, and may say why it did not.
    async fn appears(&self, opening: Answer<()>, within: Duration, ok: impl Fn(&Roster) -> bool) -> Result<Option<Roster>, String> {
        let looking = async {
            loop {
                self.follower.lan.look();
                tokio::time::sleep(LOOK_EVERY).await;
            }
        };
        let there = async {
            tokio::select! {
                roster = self.until(within, ok) => roster,
                () = looking => None,
            }
        };
        tokio::pin!(there);
        tokio::select! {
            roster = &mut there => Ok(roster),
            opened = opening => {
                opened?;
                Ok(there.await)
            }
        }
    }

    /// The first roster from now on that `ok` takes.
    async fn until(&self, within: Duration, ok: impl Fn(&Roster) -> bool) -> Option<Roster> {
        let mut roster = self.follower.roster();
        let found = tokio::time::timeout(within, roster.wait_for(|r| r.as_ref().is_some_and(&ok))).await.ok()?.ok()?.clone();
        found
    }
}

fn is_in_front(links: &dyn Links, on: &LinkBox) -> bool {
    links.front(&on.id).is_some_and(|app| crate::driver::SPEC.speaks_for(&app.id))
}

/// The files to try, best first: the one named, else the one last watched, the one Silo recommends, and the rest.
fn files(item: &Item, tracks: Option<&Tracks>) -> Result<Vec<String>, String> {
    if let Some(t) = tracks {
        return Ok(vec![t.file.clone()]);
    }
    let whole: Vec<&str> = item.versions.iter().filter(|v| v.presentation_part_total <= 1).map(|v| v.file_id.as_str()).collect();
    if whole.is_empty() {
        return Err(if item.versions.is_empty() { "This title has no file to play".into() } else { "In parts: start it on the TV".into() });
    }
    let first = std::iter::once(item.user_data.last_file_id.as_str()).chain(item.playback_variants.iter().map(|v| v.default_file_id.as_str())).filter(|f| whole.contains(f));
    let mut out: Vec<String> = Vec::new();
    for file in first.chain(whole.iter().copied()) {
        if !out.iter().any(|f| f == file) {
            out.push(file.to_string());
        }
    }
    Ok(out)
}

fn reason(code: &str, device: &str) -> String {
    match code {
        "version_unsupported" => format!("{device} cannot play this file"),
        "stream_limit_reached" => "Too many streams on this account".into(),
        "timeout" => format!("{device} did not answer"),
        "declined" => format!("{device} declined"),
        // A newer title took this one's place.
        "cancelled" => String::new(),
        _ => format!("{device} could not start it"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{UserData, Variant, Version};

    fn item(last: &str, parts: i64) -> Item {
        let v = |id: &str| Version { file_id: id.into(), presentation_part_total: parts, ..Default::default() };
        Item { versions: vec![v("1"), v("2"), v("3")], playback_variants: vec![Variant { default_file_id: "3".into() }], user_data: UserData { last_file_id: last.into(), ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn the_file_last_watched_goes_first_then_the_recommended_one() {
        assert_eq!(files(&item("2", 0), None).unwrap(), ["2", "3", "1"]);
        assert_eq!(files(&item("gone", 1), None).unwrap(), ["3", "1", "2"]);
        assert!(files(&item("", 2), None).is_err(), "Silo starts no title in parts from afar");
        assert!(files(&Item::default(), None).is_err());
        assert_eq!(files(&item("2", 0), Some(&Tracks { file: "1".into(), ..Default::default() })).unwrap(), ["1"], "a track belongs to its file");
    }
}
