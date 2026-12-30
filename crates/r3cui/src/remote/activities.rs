//! The activities set up in the remote's own web configurator, for the driver that offers them: its core's list, kept
//! up with its events, and its commands.

use coreapi::{localized, messages, ActivityAttributes, CallError, ChangeKind, Core, Entity, EntityChange, EntityId, ExecuteEntityCommand, GetEntity, Included, SequenceState};
use r3cui_sdk::activities::{Activities, Activity, Answer, Device, List, State, Step};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

/// A list that could not be read is asked for again after this long, and each time after twice as long.
const TRY_AGAIN: Duration = Duration::from_secs(2);
const TRY_AGAIN_AT_MOST: Duration = Duration::from_secs(60);
/// An import, or an integration's update, changes many at once: this long after the first, all are read.
const GATHER: Duration = Duration::from_millis(300);
/// How long the core has to begin with what it was asked for, before it is asked how that went. A single step can be
/// done without a word.
const TAKE_UP: Duration = Duration::from_millis(1500);

type Buttons = HashMap<String, ExecuteEntityCommand>;

pub(crate) struct CoreActivities(Arc<Inner>);

struct Inner {
    core: Core,
    list: watch::Sender<List>,
    /// What each activity has on its buttons, once one was pressed.
    buttons: Mutex<HashMap<String, Arc<Buttons>>>,
    /// Counts what was changed in the web configurator.
    edits: watch::Sender<u64>,
}

fn refused(e: CallError) -> String {
    match e {
        CallError::Refused { code: 404, .. } => i18n::tr("It is no longer there").into(),
        CallError::Refused { code, message } => i18n::trf("The remote refused it: {}", &[&if message.is_empty() { code.to_string() } else { message }]),
        CallError::Lost(why) => {
            tracing::warn!("activities: {why}");
            i18n::tr("The remote did not answer").into()
        }
    }
}

fn spoken(texts: &coreapi::LangMap) -> Option<&str> {
    localized(texts, i18n::LANGUAGES[i18n::current()].code).filter(|t| !t.trim().is_empty())
}

/// How an activity is, if that is said, after it was `before`. A sequence's last event may leave out how many steps
/// there were.
fn state(now: &ActivityAttributes, before: &State) -> Option<State> {
    let known = match before {
        State::Running(step) => step.clone(),
        _ => Step::default(),
    };
    let device = |s: &coreapi::SequenceStep| s.entity.as_ref().and_then(|e| spoken(&e.name)).unwrap_or_default().to_string();
    let of = now.total_steps.unwrap_or(known.of);
    let step = now.step.as_ref().map_or(Step { of, ..known }, |s| Step { index: s.index, of, device: device(s) });
    Some(match now.state {
        None if now.step.is_none() => return None,
        None | Some(SequenceState::Running) => State::Running(step),
        Some(SequenceState::On | SequenceState::Completed) => State::On,
        Some(SequenceState::Off) => State::Off,
        Some(SequenceState::Stopped) => State::Stopped,
        Some(SequenceState::Timeout) => State::Failed { at: step, why: i18n::tr("It took too long").into() },
        Some(SequenceState::Error) => {
            let why = failure(now, &step.device);
            State::Failed { at: step, why }
        }
        Some(SequenceState::Unknown) => State::Unknown,
    })
}

/// Why a step failed, about the device it was for.
fn failure(now: &ActivityAttributes, device: &str) -> String {
    let step = now.step.as_ref();
    let said = step.and_then(|s| s.error_message.as_deref()).filter(|m| !m.is_empty());
    match (step.and_then(|s| s.error_code), said) {
        (Some(404), _) if !device.is_empty() => i18n::trf("{} is no longer there", &[&device]),
        (Some(408 | 503), _) if !device.is_empty() => i18n::trf("{} does not answer", &[&device]),
        (_, Some(said)) if !device.is_empty() => format!("{device}: {said}"),
        (_, Some(said)) => said.to_string(),
        _ => i18n::tr("One of its steps failed").into(),
    }
}

fn activity(e: Entity) -> Option<Activity> {
    let id = e.entity_id?.0;
    let name = e.name.as_ref().and_then(spoken).unwrap_or(&id).to_string();
    Some(Activity { name, state: state(&e.attributes, &State::Unknown).unwrap_or_default(), id })
}

fn by_name(all: &mut [Activity]) {
    all.sort_by_key(|a| (a.name.to_lowercase(), a.id.clone()));
}

impl CoreActivities {
    /// The core's activities, followed until `changes`, its events about them, ends.
    pub(crate) fn follow(core: Core, changes: mpsc::UnboundedReceiver<EntityChange>) -> Self {
        let inner = Arc::new(Inner { core, list: watch::channel(None).0, buttons: Mutex::default(), edits: watch::channel(0).0 });
        tokio::spawn(follow(inner.clone(), changes));
        Self(inner)
    }
}

async fn follow(this: Arc<Inner>, mut changes: mpsc::UnboundedReceiver<EntityChange>) {
    let mut wait = TRY_AGAIN;
    loop {
        // What changes meanwhile waits its turn, and is taken in on top of the list.
        match this.core.activities().await {
            Ok(all) => {
                let mut all: Vec<Activity> = all.into_iter().filter_map(activity).collect();
                by_name(&mut all);
                tracing::info!("{} activities", all.len());
                this.buttons.lock().unwrap().clear();
                this.list.send_replace(Some(Ok(all)));
                this.edits.send_modify(|n| *n += 1);
                wait = TRY_AGAIN;
            }
            Err(e) => {
                this.list.send_replace(Some(Err(refused(e))));
                let over = async { while changes.recv().await.is_some() {} };
                if tokio::time::timeout(wait, over).await.is_ok() {
                    return;
                }
                wait = (wait * 2).min(TRY_AGAIN_AT_MOST);
                continue;
            }
        }
        loop {
            let Some(change) = changes.recv().await else { return };
            if !this.take_in(change) {
                break;
            }
        }
        tokio::time::sleep(GATHER).await;
    }
}

impl Inner {
    /// Changes the list, and tells those who watch it if that made a difference.
    fn change<T>(&self, f: impl FnOnce(&mut Vec<Activity>) -> T) -> Option<T> {
        let mut done = None;
        self.list.send_if_modified(|list| {
            let Some(Ok(all)) = list else { return false };
            let before = all.clone();
            done = Some(f(all));
            *all != before
        });
        done
    }

    fn set_state(&self, id: &str, now: impl FnOnce(&State) -> Option<State>) -> Option<State> {
        self.change(|all| {
            let a = all.iter_mut().find(|a| a.id == id)?;
            let next = now(&a.state)?;
            Some(std::mem::replace(&mut a.state, next))
        })?
    }

    /// `false` when it takes more than the change itself says: the list is to be read again.
    fn take_in(&self, change: EntityChange) -> bool {
        let Some(EntityId(id)) = change.entity_id else { return false };
        match change.event_type {
            ChangeKind::New => return false,
            ChangeKind::Delete => return self.change(|all| all.retain(|a| a.id != id)).is_some(),
            ChangeKind::Change | ChangeKind::Unknown => {}
        }
        let new = change.new_state.unwrap_or_default();
        if new.options.is_some() {
            self.buttons.lock().unwrap().remove(&id);
            self.edits.send_modify(|n| *n += 1);
        }
        let known = self.change(|all| {
            let Some(a) = all.iter_mut().find(|a| a.id == id) else { return false };
            if let Some(now) = state(&new.attributes, &a.state) {
                a.state = now;
            }
            if let Some(name) = new.name.as_ref().and_then(spoken) {
                a.name = name.to_string();
                by_name(all);
            }
            true
        });
        // Of what is not listed only an activity matters, and not every firmware says which kind it is.
        known == Some(true) || change.entity_type.is_none()
    }

    async fn command(&self, id: &str, command: &str) -> Result<(), CallError> {
        self.core.call(&ExecuteEntityCommand { entity_id: EntityId::new(id), cmd_id: command.into(), params: None }).await.map(drop)
    }

    async fn set(&self, id: &str, on: bool, before: State) -> Result<(), String> {
        if matches!(before, State::Running(_)) {
            // One that is still starting is stopped first: its steps and those that turn it off would mix. A firmware
            // that cannot stop it says so, and is asked to turn it off all the same.
            if let Err(e) = self.command(id, messages::ACTIVITY_STOP).await {
                tracing::info!("stopping {id}: {e}");
            }
        }
        let answer = self.command(id, if on { messages::ACTIVITY_ON } else { messages::ACTIVITY_OFF }).await.map_err(refused);
        if answer.is_ok() {
            tokio::time::sleep(TAKE_UP).await;
        }
        let asked = |all: &List| matches!(all, Some(Ok(all)) if all.iter().any(|a| a.id == id && a.state == State::Asked));
        if asked(&self.list.borrow()) {
            // Not a word of it: it is as it was, or already as it should be.
            let now = self.core.call(&GetEntity { entity_id: EntityId::new(id) }).await.map(|e| state(&e.attributes, &State::Asked).unwrap_or_default());
            self.set_state(id, |was| (*was == State::Asked).then(|| now.unwrap_or_default()));
        }
        answer
    }

    async fn buttons_of(&self, id: &str) -> Result<Arc<Buttons>, CallError> {
        if let Some(known) = self.buttons.lock().unwrap().get(id) {
            return Ok(known.clone());
        }
        let buttons = Arc::new(Buttons::from_iter(self.core.call(&GetEntity { entity_id: EntityId::new(id) }).await?.buttons()));
        self.buttons.lock().unwrap().insert(id.to_string(), buttons.clone());
        Ok(buttons)
    }

    async fn codes_of(&self, device: &EntityId) -> Result<Vec<String>, CallError> {
        match self.core.call(&GetEntity { entity_id: device.clone() }).await {
            Ok(e) => Ok(e.simple_commands()),
            // One that was removed stays in the activity until that is edited.
            Err(CallError::Refused { .. }) => Ok(Vec::new()),
            Err(lost) => Err(lost),
        }
    }

    async fn devices(&self, id: &str) -> Result<Vec<Device>, CallError> {
        let activity = self.core.call(&GetEntity { entity_id: EntityId::new(id) }).await?;
        let mut all = activity.included();
        let buttons = activity.buttons();
        for (_, command) in &buttons {
            if all.iter().all(|i| i.entity_id != command.entity_id) {
                all.push(Included { entity_id: command.entity_id.clone(), simple_commands: None });
            }
        }
        let mut devices = Vec::with_capacity(all.len());
        for Included { entity_id, simple_commands } in all {
            let codes = match simple_commands.filter(|c| !c.is_empty()) {
                Some(codes) => codes,
                None => self.codes_of(&entity_id).await?,
            };
            let buttons = buttons.iter().filter(|(_, c)| c.entity_id == entity_id).map(|(button, _)| button.clone()).collect();
            devices.push(Device { id: entity_id.0, codes, buttons });
        }
        Ok(devices)
    }
}

impl Activities for CoreActivities {
    fn list(&self) -> watch::Receiver<List> {
        self.0.list.subscribe()
    }

    fn edits(&self) -> watch::Receiver<u64> {
        self.0.edits.subscribe()
    }

    fn set(&self, id: &str, on: bool) -> Answer<()> {
        let (this, id) = (self.0.clone(), id.to_string());
        let before = this.set_state(&id, |_| Some(State::Asked)).unwrap_or_default();
        Box::pin(async move { this.set(&id, on, before).await })
    }

    fn press(&self, id: &str, button: &str) -> Answer<bool> {
        let (this, id, button) = (self.0.clone(), id.to_string(), button.to_string());
        Box::pin(async move {
            let buttons = this.buttons_of(&id).await.map_err(refused)?;
            let Some(command) = buttons.get(&button) else { return Ok(false) };
            this.core.call(command).await.map(|_| true).map_err(refused)
        })
    }

    fn devices(&self, id: &str) -> Answer<Vec<Device>> {
        let (this, id) = (self.0.clone(), id.to_string());
        Box::pin(async move { this.devices(&id).await.map_err(refused) })
    }

    fn send(&self, device: &str, code: &str) -> Answer<()> {
        let (this, device, code) = (self.0.clone(), device.to_string(), code.to_string());
        Box::pin(async move { this.command(&device, &code).await.map_err(refused) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coreapi::testing::{EntityCommand, FakeCore, Shared};
    use coreapi::CoreEvent;
    use r3cui_sdk::testing::until;
    use r3cui_sdk::ws::testing::FakeServer;
    use serde_json::{json, Value};

    struct Remote {
        activities: CoreActivities,
        server: FakeServer<Value>,
        core: Shared,
    }

    fn entity(id: &str, name: &str, state: &str) -> Value {
        json!({"entity_id": id, "entity_type": "activity", "name": {"en": name}, "features": ["on_off"], "attributes": {"state": state}, "options": {"button_mapping": [
            {"button": "VOLUME_UP", "short_press": {"entity_id": "denon.avr", "cmd_id": "media_player.volume_up"}},
            {"button": "DPAD_UP", "short_press": {"entity_id": format!("{id}.remote"), "cmd_id": "remote.send_cmd", "params": {"command": "UP"}}},
        ]}})
    }

    /// A remote with these entities, its events passed on as the session does.
    async fn remote(entities: Vec<Value>) -> Remote {
        let (server, core) = FakeCore::start("t").await;
        core.lock().unwrap().entities = entities;
        let (link, mut events) = coreapi::connect(coreapi::Config { url: format!("ws://{}", server.addr()), token: "t".into(), basic_auth: None }).await.unwrap();
        let (news, changes) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if let CoreEvent::ActivityChange(change) = event.typed() {
                    let _ = news.send(change);
                }
            }
        });
        Remote { activities: CoreActivities::follow(link, changes), server, core }
    }

    impl Remote {
        fn tell(&self, id: &str, attributes: Value) {
            self.say(json!({"event_type": "CHANGE", "entity_type": "activity", "entity_id": id, "new_state": {"attributes": attributes}}));
        }

        fn say(&self, change: Value) {
            self.server.broadcast(json!({"msg": "entity_change", "msg_data": change}));
        }

        async fn listed(&self, ok: impl Fn(&[Activity]) -> bool) -> Vec<Activity> {
            until(&mut self.activities.list(), |l| matches!(l, Some(Ok(all)) if ok(all))).await.unwrap().unwrap()
        }

        /// Waits for the activity `id` to be as `ok` has it.
        async fn is(&self, id: &str, ok: impl Fn(&State) -> bool) -> State {
            let all = self.listed(|all| all.iter().any(|a| a.id == id && ok(&a.state))).await;
            all.into_iter().find(|a| a.id == id).unwrap().state
        }

        fn commands(&self) -> Vec<(String, String)> {
            self.core.lock().unwrap().entity_commands.iter().map(|EntityCommand { entity_id, cmd_id, .. }| (entity_id.clone(), cmd_id.clone())).collect()
        }
    }

    fn pair(id: &str, command: &str) -> (String, String) {
        (id.into(), command.into())
    }

    #[tokio::test]
    async fn the_activities_are_listed_by_name_and_followed() {
        let remote = remote(vec![entity("tv", "Watch TV", "ON"), json!({"entity_id": "lamp", "entity_type": "light", "name": {"en": "Lamp"}}), entity("film", "film night", "OFF"), entity("new", "", "UNAVAILABLE")]).await;
        let all = remote.listed(|all| !all.is_empty()).await;
        let seen: Vec<_> = all.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.state.clone())).collect();
        assert_eq!(seen, [("film", "film night", State::Off), ("new", "new", State::Unknown), ("tv", "Watch TV", State::On)]);

        remote.tell("film", json!({"state": "RUNNING", "total_steps": 3, "step": {"index": 1, "type": "command", "entity": {"name": {"en": "TV", "de": "Fernseher"}}}}));
        assert_eq!(remote.is("film", |s| *s != State::Off).await, State::Running(Step { index: 1, of: 3, device: "TV".into() }));
        remote.tell("film", json!({"state": "RUNNING", "total_steps": 3, "step": {"index": 2, "type": "delay", "delay": 500}}));
        assert_eq!(remote.is("film", |s| matches!(s, State::Running(step) if step.index == 2)).await, State::Running(Step { index: 2, of: 3, device: String::new() }));
        remote.tell("film", json!({"state": "ON"}));
        remote.is("film", |s| *s == State::On).await;

        // Renamed, it moves; deleted, it goes; and the rest of the list says when it has to be read again.
        remote.say(json!({"event_type": "CHANGE", "entity_type": "activity", "entity_id": "film", "new_state": {"name": {"en": "Zoo"}}}));
        remote.listed(|all| all.last().is_some_and(|a| a.name == "Zoo" && a.state == State::On)).await;
        remote.say(json!({"event_type": "DELETE", "entity_type": "activity", "entity_id": "new"}));
        remote.listed(|all| all.len() == 2).await;
        remote.core.lock().unwrap().entities.push(entity("music", "Music", "OFF"));
        remote.say(json!({"event_type": "NEW", "entity_type": "activity", "entity_id": "music"}));
        assert_eq!(remote.listed(|all| all.len() == 4).await[1].name, "Music");
        remote.core.lock().unwrap().entities.truncate(1);
        remote.say(json!({"event_type": "CHANGE"}));
        remote.listed(|all| all.len() == 1).await;
    }

    #[tokio::test]
    async fn a_step_that_fails_is_told_in_words() {
        let remote = remote(vec![entity("tv", "Watch TV", "OFF")]).await;
        remote.listed(|all| all.len() == 1).await;
        let failing = |code: i64, said: &str, device: Value| json!({"state": "ERROR", "step": {"index": 2, "type": "command", "entity": device, "state": "ERROR", "error_code": code, "error_message": said}});
        let avr = || json!({"name": {"en": "Denon AVR"}});
        remote.tell("tv", json!({"state": "RUNNING", "total_steps": 5, "step": {"index": 2, "entity": avr()}}));
        remote.tell("tv", failing(503, "integration 'Denon AVR' (denon) is DISCONNECTED", avr()));
        let failed = remote.is("tv", |s| matches!(s, State::Failed { .. })).await;
        assert_eq!(failed, State::Failed { at: Step { index: 2, of: 5, device: "Denon AVR".into() }, why: "Denon AVR does not answer".into() });
        for (code, said, device, why) in [
            (404, "entity not found", avr(), "Denon AVR is no longer there"),
            (400, "Volume out of range", avr(), "Denon AVR: Volume out of range"),
            (404, "entity not found", Value::Null, "entity not found"),
            (500, "", avr(), "One of its steps failed"),
        ] {
            remote.tell("tv", failing(code, said, device));
            remote.is("tv", |s| matches!(s, State::Failed { why: w, .. } if w == why)).await;
        }
        remote.tell("tv", json!({"state": "TIMEOUT"}));
        remote.is("tv", |s| matches!(s, State::Failed { why, .. } if why == "It took too long")).await;
    }

    #[tokio::test]
    async fn one_is_started_and_turned_off_as_the_original_screen_does() {
        let remote = remote(vec![entity("tv", "Watch TV", "OFF")]).await;
        remote.listed(|all| all.len() == 1).await;
        let answer = remote.activities.set("tv", true);
        assert_eq!(remote.is("tv", |_| true).await, State::Asked, "said at once");
        let answer = tokio::spawn(answer);
        remote.tell("tv", json!({"state": "RUNNING", "total_steps": 2, "step": {"index": 1}}));
        remote.is("tv", |s| matches!(s, State::Running(_))).await;
        assert_eq!(answer.await.unwrap(), Ok(()));
        assert_eq!(remote.commands(), [pair("tv", "activity.on")]);
        assert!(matches!(remote.is("tv", |_| true).await, State::Running(_)), "what the core tells of it stands");

        let off = tokio::spawn(remote.activities.set("tv", false));
        remote.tell("tv", json!({"state": "STOPPED"}));
        remote.tell("tv", json!({"state": "OFF"}));
        remote.is("tv", |s| *s == State::Off).await;
        assert_eq!(off.await.unwrap(), Ok(()));
        assert_eq!(remote.commands()[1..], [pair("tv", "activity.stop"), pair("tv", "activity.off")], "still starting, it is stopped first");
    }

    #[tokio::test]
    async fn one_done_without_a_word_or_refused_is_asked_about() {
        let remote = remote(vec![entity("tv", "Watch TV", "OFF"), entity("film", "Film", "OFF")]).await;
        remote.listed(|all| all.len() == 2).await;
        remote.core.lock().unwrap().entities[0]["attributes"]["state"] = json!("ON");
        assert_eq!(remote.activities.set("tv", true).await, Ok(()));
        assert_eq!(remote.is("tv", |_| true).await, State::On);

        remote.core.lock().unwrap().commands_refused = Some((400, "Feature not supported"));
        assert_eq!(remote.activities.set("film", true).await, Err("The remote refused it: Feature not supported".into()));
        assert_eq!(remote.is("film", |_| true).await, State::Off, "as it was, by the time that is known");
        {
            let mut core = remote.core.lock().unwrap();
            core.entities.pop();
            core.commands_refused = Some((404, "entity not found"));
        }
        assert_eq!(remote.activities.set("film", true).await, Err("It is no longer there".into()));
        assert_eq!(remote.is("film", |_| true).await, State::Unknown);
    }

    #[tokio::test]
    async fn a_button_sends_what_the_activity_has_on_it() {
        let remote = remote(vec![entity("tv", "Watch TV", "ON")]).await;
        remote.listed(|all| all.len() == 1).await;
        assert_eq!(remote.activities.press("tv", "VOLUME_UP").await, Ok(true));
        assert_eq!(remote.activities.press("tv", "DPAD_UP").await, Ok(true));
        assert_eq!(remote.activities.press("tv", "DPAD_DOWN").await, Ok(false), "nothing on it");
        assert_eq!(remote.commands(), [pair("denon.avr", "media_player.volume_up"), pair("tv.remote", "remote.send_cmd")]);
        assert_eq!(remote.core.lock().unwrap().entity_commands[1].params, Some(json!({"command": "UP"})));

        // Changed in the web configurator, the button is another one from the next press on.
        let options = json!({"button_mapping": [{"button": "DPAD_DOWN", "short_press": {"entity_id": "tv", "cmd_id": "DOWN"}}]});
        remote.core.lock().unwrap().entities[0]["options"] = options.clone();
        assert_eq!(remote.activities.press("tv", "DPAD_DOWN").await, Ok(false), "read once");
        let mut edits = remote.activities.edits();
        remote.tell("tv", json!({"state": "OFF"}));
        remote.is("tv", |s| *s == State::Off).await;
        assert!(!edits.has_changed().unwrap(), "that it is off is no edit");
        remote.say(json!({"event_type": "CHANGE", "entity_type": "activity", "entity_id": "tv", "new_state": {"name": {"en": "Television"}, "options": options}}));
        remote.listed(|all| all[0].name == "Television").await;
        until(&mut edits, |n| *n >= 2).await;
        assert_eq!(remote.activities.press("tv", "DPAD_DOWN").await, Ok(true));
        assert_eq!(remote.activities.press("gone", "DPAD_DOWN").await, Err("It is no longer there".into()));
    }

    #[tokio::test]
    async fn the_devices_of_an_activity_come_with_their_codes_and_take_them() {
        let mut tv = entity("tv", "Watch TV", "OFF");
        tv["options"]["included_entities"] = json!([{"entity_id": "box", "simple_commands": ["NUMPAD_1", "NUMPAD_2"]}, {"entity_id": "tv.remote"}, {"entity_id": "gone"}]);
        let remote = remote(vec![tv, json!({"entity_id": "tv.remote", "entity_type": "remote", "options": {"simple_commands": ["UP"]}})]).await;
        remote.listed(|all| all.len() == 1).await;
        let device = |id: &str, codes: &[&str], buttons: &[&str]| Device { id: id.into(), codes: codes.iter().map(|c| c.to_string()).collect(), buttons: buttons.iter().map(|b| b.to_string()).collect() };
        assert_eq!(remote.activities.devices("tv").await.unwrap(), [device("box", &["NUMPAD_1", "NUMPAD_2"], &[]), device("tv.remote", &["UP"], &["DPAD_UP"]), device("gone", &[], &[]), device("denon.avr", &[], &["VOLUME_UP"])], "one that is not listed, but has a button, is there too");
        assert_eq!(remote.activities.send("box", "NUMPAD_2").await, Ok(()));
        assert_eq!(remote.commands(), [pair("box", "NUMPAD_2")]);
        assert_eq!(remote.activities.devices("none").await, Err("It is no longer there".into()));
    }

    #[tokio::test]
    async fn without_the_core_there_is_a_reason_and_no_list() {
        let remote = remote(vec![entity("tv", "Watch TV", "ON")]).await;
        remote.listed(|all| all.len() == 1).await;
        remote.server.kick();
        assert_eq!(remote.activities.press("tv", "VOLUME_UP").await, Err("The remote did not answer".into()));
        assert_eq!(remote.activities.set("tv", false).await, Err("The remote did not answer".into()));
        assert_eq!(remote.is("tv", |_| true).await, State::Unknown);
    }
}
