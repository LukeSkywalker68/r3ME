//! Asking a device to play, pause, seek and stop, and starting titles on it. A device takes a title only while it
//! plays nothing, so starting another one, or the same one with another audio track, stops it first. While no TV has
//! Silo open, the box itself is told to open it on the title, with the link Silo's own tiles on a TV's home screen use.

use crate::api::{escape, uuid, Api, TIMEOUT};
use crate::catalog;
use crate::follow::Follower;
use crate::labels::track_id;
use crate::roster::{Choice, Roster};
use crate::wire::{Device, Item, Operation, OperationRequest, Snapshot};
use r3cui_sdk::api::Links;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a device gets to stop what it plays.
const STOP_WITHIN: Duration = Duration::from_secs(20);
/// The server gives a device 8 s to answer and 90 s to start.
const START_WITHIN: Duration = Duration::from_secs(105);
/// The remote may just have woken: how long the first roster may take.
const ROSTER_WITHIN: Duration = Duration::from_secs(8);
/// The same when the box can be told to open Silo: it plays the title there too if Silo turns out to be open.
const ROSTER_SOON: Duration = Duration::from_millis(2500);
/// How long Silo gets to open on the TV and start the title.
const OPEN_WITHIN: Duration = Duration::from_secs(60);
/// After a stop the player takes a moment to leave the screen, and refuses a title until it has.
const SETTLE: Duration = Duration::from_millis(700);
const TRIES: usize = 3;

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
    /// `None`: where the profile left it.
    pub position: Option<f64>,
    pub tracks: Option<Tracks>,
}

/// How starting a title went, when it went well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Started {
    /// It plays on the device of this name.
    On(String),
    /// The box of this name was told to play it, and the server has no way to say whether it does.
    Told(String),
}

#[derive(Clone)]
pub(crate) struct Player {
    pub(crate) api: Api,
    pub(crate) follower: Follower,
    /// The box the user watches, once the app has said so.
    pub(crate) links: Arc<Mutex<Option<Arc<dyn Links>>>>,
}

impl Player {
    async fn send(&self, request: OperationRequest) -> crate::Result<Operation> {
        let snapshot: Snapshot = self.api.post("/playback/remote/operations", &request, TIMEOUT).await?;
        let state = snapshot.operations.iter().find(|o| o.id == request.id).cloned().unwrap_or_default();
        self.follower.take(snapshot);
        Ok(state)
    }

    /// `play`, `pause`, `seek` (with where to) or `stop_all` for what `device` plays.
    pub(crate) async fn control(&self, device: &Device, action: &'static str, position: Option<f64>) -> crate::Result<Operation> {
        self.send(OperationRequest { id: uuid(), action, source_id: device.id.clone(), session_id: device.session_id.clone(), position, ..Default::default() }).await
    }

    /// Starts a title on the chosen device, or on the box the user watches while no device has Silo open; or gives the
    /// reason why not, for the user. `say` is told what takes a while.
    pub(crate) async fn start(&self, start: &Start, choice: &Choice, say: impl Fn(String)) -> Result<Started, String> {
        let can = self.api.abilities();
        let _following = can.devices.then(|| self.follower.busy());
        let target = if can.launch { self.target(choice).await } else { Err("This Silo server cannot start titles on a TV".into()) };
        let target = match target {
            Ok(target) => target,
            Err(why) => return self.open(start, why, say).await,
        };
        let item = catalog::details(&self.api, &start.content).await.map_err(|e| e.to_string())?;
        let files = match files(&item, start.tracks.as_ref()) {
            Ok(files) => files,
            // In parts: the TV can, by itself.
            Err(why) if !item.versions.is_empty() => return self.open(start, why, say).await,
            Err(why) => return Err(why),
        };
        if target.plays() {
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
                return self.open(start, reason(&state.reason, &target.name), say).await;
            }
            why = reason(&state.reason, &target.name);
            // Another file of the title may suit the device better, such as a 1080p one a TV without 4K can show.
            if state.reason != "version_unsupported" {
                break;
            }
        }
        Err(why)
    }

    fn links(&self) -> Option<Arc<dyn Links>> {
        self.links.lock().unwrap().clone()
    }

    /// Has the box the user watches open Silo on the title, where the profile left it. `why` is what there is to say
    /// when there is no such box.
    async fn open(&self, start: &Start, why: String, say: impl Fn(String)) -> Result<Started, String> {
        // The link names a title, and no place in it or track of it.
        let links = self.links().filter(|_| start.tracks.is_none());
        let Some((links, on)) = links.and_then(|l| l.on().map(|on| (l, on))) else { return Err(why) };
        say(format!("Opening Silo on {on}…"));
        let kind = catalog::details(&self.api, &start.content).await.map(|i| i.kind).unwrap_or_default();
        let link = format!("silo://play/{}?type={}", escape(&start.content), escape(&kind));
        match links.open(&link) {
            Some(opening) => opening.await?,
            None => return Err(why),
        }
        tracing::info!("silo: {} by its link on {on}", start.content);
        if !self.api.abilities().devices {
            return Ok(Started::Told(on));
        }
        let plays = |r: &Roster| r.others().find(|d| d.plays() && d.content_id == start.content).map(|d| d.name.clone());
        let started = self.until(OPEN_WITHIN, |r| plays(r).is_some()).await.and_then(|r| plays(&r));
        started.map(Started::On).ok_or_else(|| "Silo on the TV may ask who is watching".into())
    }

    async fn target(&self, choice: &Choice) -> Result<Device, String> {
        let here = |r: &Roster| r.target(choice).is_some();
        // The first roster may be from before the TV's app was opened: give it a moment.
        let within = if self.links().is_some_and(|l| l.on().is_some()) { ROSTER_SOON } else { ROSTER_WITHIN };
        match self.until(within, here).await.and_then(|r| r.target(choice).cloned()) {
            Some(d) => Ok(d),
            None => Err(match &choice.set {
                Some(name) => format!("Open Silo on {name} first"),
                None => "Open Silo on your TV first".into(),
            }),
        }
    }

    /// The first roster from now on that `ok` takes.
    async fn until(&self, within: Duration, ok: impl Fn(&Roster) -> bool) -> Option<Roster> {
        let mut roster = self.follower.roster();
        let found = tokio::time::timeout(within, roster.wait_for(|r| r.as_ref().is_some_and(&ok))).await.ok()?.ok()?.clone();
        found
    }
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
