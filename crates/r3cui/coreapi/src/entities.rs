//! The core's entities, as far as r3cui needs them: its activities, what they have on the buttons, and commands. These
//! are the messages the remote's original screen uses, and every firmware r3cui runs on has them. (`get_activities`,
//! which came with firmware 2.11, says no more.)

use crate::{messages, CallError, Core, EntityId, ExecuteEntityCommand, LangMap, Request};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The entity type of an activity.
const ACTIVITY: &str = "activity";
/// The most the core gives at once.
const PAGE: usize = 100;

/// Where an activity's steps have got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SequenceState {
    Running,
    Completed,
    On,
    Off,
    /// Stopped on request.
    Stopped,
    Timeout,
    Error,
    /// `UNAVAILABLE`, `UNKNOWN`, or one the spec doesn't list.
    #[default]
    #[serde(other)]
    Unknown,
}

/// What a step switches, once the core has looked it up.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct StepEntity {
    #[serde(default)]
    pub name: LangMap,
}

/// The step under way; in the event of a failure, the one that failed.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SequenceStep {
    /// From 1.
    #[serde(default)]
    pub index: u32,
    #[serde(default, deserialize_with = "lenient")]
    pub entity: Option<StepEntity>,
    #[serde(default, deserialize_with = "lenient")]
    pub error_code: Option<i64>,
    /// In English, for a technician.
    #[serde(default, deserialize_with = "lenient")]
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ActivityAttributes {
    #[serde(default)]
    pub state: Option<SequenceState>,
    #[serde(default, deserialize_with = "lenient")]
    pub step: Option<SequenceStep>,
    #[serde(default, deserialize_with = "lenient")]
    pub total_steps: Option<u32>,
}

/// An entity, or what has changed of one: then what is not there has not.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Entity {
    #[serde(default)]
    pub entity_id: Option<EntityId>,
    #[serde(default, deserialize_with = "lenient")]
    pub name: Option<LangMap>,
    #[serde(default)]
    pub attributes: ActivityAttributes,
    #[serde(default)]
    pub options: Option<Value>,
}

/// A value that is not as expected is none: how far a sequence is must not get lost over a detail of it that another
/// firmware writes in its own way.
pub(crate) fn lenient<'de, D: Deserializer<'de>, T: for<'a> Deserialize<'a>>(d: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

/// What a button of an activity sends, and to which entity.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Mapped {
    entity_id: EntityId,
    cmd_id: String,
    #[serde(default)]
    params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Mapping {
    button: String,
    short_press: Mapped,
}

/// An entity in an activity, as the activity tells of it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Included {
    pub entity_id: EntityId,
    #[serde(default, deserialize_with = "lenient")]
    pub entity_type: Option<String>,
    /// Not every firmware says them here.
    #[serde(default, deserialize_with = "lenient")]
    pub simple_commands: Option<Vec<String>>,
}

impl Entity {
    fn option(&self, name: &str) -> Option<&Value> {
        self.options.as_ref()?.get(name)
    }

    /// What is in an activity.
    pub fn included(&self) -> Vec<Included> {
        let all = self.option("included_entities").and_then(Value::as_array);
        all.into_iter().flatten().filter_map(|i| serde_json::from_value(i.clone()).ok()).collect()
    }

    /// The commands that are only a name, such as the infrared codes of a device: each is sent as it is written.
    pub fn simple_commands(&self) -> Vec<String> {
        self.option("simple_commands").and_then(|c| serde_json::from_value(c.clone()).ok()).unwrap_or_default()
    }

    /// What an activity has on its buttons, by the core's names for them. One it cannot send is left out.
    pub fn buttons(&self) -> Vec<(String, ExecuteEntityCommand)> {
        let mapping = self.option("button_mapping").and_then(Value::as_array);
        let mapped = mapping.into_iter().flatten().filter_map(|m| serde_json::from_value::<Mapping>(m.clone()).ok());
        mapped.map(|Mapping { button, short_press: Mapped { entity_id, cmd_id, params } }| (button, ExecuteEntityCommand { entity_id, cmd_id, params })).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Paging {
    page: usize,
    limit: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Filter {
    entity_types: [&'static str; 1],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetEntities {
    filter: Filter,
    paging: Paging,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Entities {
    #[serde(default)]
    pub entities: Vec<Entity>,
}

impl Request for GetEntities {
    const MSG: &'static str = messages::GET_ENTITIES;
    type Reply = Entities;
}

/// One entity, with its options.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetEntity {
    pub entity_id: EntityId,
}

impl Request for GetEntity {
    const MSG: &'static str = messages::GET_ENTITY;
    type Reply = Entity;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ChangeKind {
    Change,
    New,
    Delete,
    #[serde(other)]
    Unknown,
}

/// The event `entity_change`. Without an entity, all of them are to be read again.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EntityChange {
    pub event_type: ChangeKind,
    #[serde(default)]
    pub entity_id: Option<EntityId>,
    /// Not always said.
    #[serde(default)]
    pub entity_type: Option<String>,
    #[serde(default)]
    pub new_state: Option<Entity>,
}

impl EntityChange {
    /// Whether an event's data may concern an activity. Most don't, and a playing device sends one every second.
    pub(crate) fn may_be_an_activitys(data: &Value) -> bool {
        data.get("entity_type").and_then(Value::as_str).is_none_or(|t| t == ACTIVITY)
    }
}

impl Core {
    /// Every activity as it stands, without its options.
    pub async fn activities(&self) -> Result<Vec<Entity>, CallError> {
        let mut all = Vec::new();
        loop {
            let paging = Paging { page: all.len() / PAGE + 1, limit: PAGE };
            let got = self.call(&GetEntities { filter: Filter { entity_types: [ACTIVITY] }, paging }).await?.entities;
            let full = got.len() == PAGE;
            all.extend(got);
            if !full {
                return Ok(all);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeCore;
    use serde_json::json;

    #[test]
    fn a_running_activity_as_the_core_tells_of_it() {
        let change = |v: Value| serde_json::from_value::<EntityChange>(v).unwrap();
        let running = change(json!({"event_type": "CHANGE", "entity_type": "activity", "entity_id": "uc.main.tv", "new_state": {"attributes": {
            "state": "RUNNING", "total_steps": 4, "timeout": 30000, "error_policy": "continue_transition",
            "step": {"index": 2, "type": "command", "command": {"entity_id": "denon.avr", "cmd_id": "media_player.on"}, "entity": {"type": "media_player", "name": {"en": "Denon AVR"}}},
        }}}));
        let attributes = running.new_state.unwrap().attributes;
        assert_eq!((attributes.state, attributes.total_steps), (Some(SequenceState::Running), Some(4)));
        let step = attributes.step.unwrap();
        assert_eq!((step.index, step.entity.unwrap().name["en"].as_str(), step.error_code), (2, "Denon AVR", None));
        let everything = change(json!({"event_type": "CHANGE"}));
        assert_eq!((everything.entity_id, everything.new_state), (None, None));
    }

    #[test]
    fn a_detail_written_otherwise_does_not_lose_the_state() {
        let odd: Entity = serde_json::from_value(json!({"name": "Watch TV", "attributes": {"state": "ERROR", "total_steps": "4", "step": {"index": 1, "error_code": "503", "error_message": {"en": "x"}, "entity": 7}}})).unwrap();
        assert_eq!((odd.name, odd.attributes.state, odd.attributes.total_steps), (None, Some(SequenceState::Error), None));
        assert_eq!(odd.attributes.step, Some(SequenceStep { index: 1, ..Default::default() }));
        let odd: ActivityAttributes = serde_json::from_value(json!({"state": "DANCING", "step": 3})).unwrap();
        assert_eq!(odd, ActivityAttributes { state: Some(SequenceState::Unknown), ..Default::default() });
    }

    #[test]
    fn what_an_activity_has_on_its_buttons() {
        let e: Entity = serde_json::from_value(json!({"entity_id": "uc.main.tv", "options": {"button_mapping": [
            {"button": "DPAD_UP", "short_press": {"entity_id": "tv.remote", "cmd_id": "CURSOR_UP"}, "long_press": {"entity_id": "tv.remote", "cmd_id": "PAGE_UP"}},
            {"button": "VOLUME_UP", "short_press": {"entity_id": "denon.avr", "cmd_id": "media_player.volume_up", "params": {"step": 2}}},
            {"button": "RED", "long_press": {"entity_id": "tv.remote", "cmd_id": "RED"}},
            {"button": "HOME", "short_press": {"cmd_id": "HOME"}},
            "nonsense",
        ]}})).unwrap();
        let sent: Vec<Value> = e.buttons().iter().map(|(button, command)| json!([button, command])).collect();
        assert_eq!(sent, [
            json!(["DPAD_UP", {"entity_id": "tv.remote", "cmd_id": "CURSOR_UP"}]),
            json!(["VOLUME_UP", {"entity_id": "denon.avr", "cmd_id": "media_player.volume_up", "params": {"step": 2}}]),
        ]);
        assert!(Entity::default().buttons().is_empty());
    }

    #[test]
    fn what_is_in_an_activity_and_the_codes_of_a_device() {
        let e: Entity = serde_json::from_value(json!({"options": {"included_entities": [
            {"entity_id": "box", "entity_type": "remote", "name": {"en": "Box"}, "simple_commands": ["NUMPAD_1", "MENU"]},
            {"entity_id": "avr", "simple_commands": 7},
            {"entity_type": "remote"},
        ]}})).unwrap();
        assert_eq!(e.included(), [Included { entity_id: EntityId::new("box"), entity_type: Some("remote".into()), simple_commands: Some(vec!["NUMPAD_1".into(), "MENU".into()]) }, Included { entity_id: EntityId::new("avr"), entity_type: None, simple_commands: None }]);
        let device: Entity = serde_json::from_value(json!({"options": {"simple_commands": ["UP"]}})).unwrap();
        assert_eq!((device.simple_commands(), device.included()), (vec!["UP".to_string()], vec![]));
        assert!(Entity::default().simple_commands().is_empty());
    }

    #[tokio::test]
    async fn every_page_of_the_activities_is_read_and_nothing_else() {
        let (server, state) = FakeCore::start("t").await;
        let (core, _events) = crate::connect(crate::Config { url: format!("ws://{}", server.addr()), token: "t".into(), basic_auth: None }).await.unwrap();
        assert_eq!(core.activities().await, Ok(vec![]));
        state.lock().unwrap().entities = (0..230).map(|n| json!({"entity_id": format!("a{n}"), "entity_type": if n % 2 == 0 { "activity" } else { "light" }, "name": {"en": "x"}, "features": ["on_off"], "attributes": {"state": "OFF"}, "options": {}})).collect();
        let all = core.activities().await.unwrap();
        assert_eq!((all.len(), all[114].entity_id.clone()), (115, Some(EntityId::new("a228"))));
        assert_eq!((all[0].attributes.state, all[0].options.clone()), (Some(SequenceState::Off), None), "the list leaves the options out");
        let one = core.call(&GetEntity { entity_id: EntityId::new("a2") }).await.unwrap();
        assert_eq!(one.options, Some(json!({})));
        assert!(matches!(core.call(&GetEntity { entity_id: EntityId::new("b1") }).await, Err(CallError::Refused { code: 404, .. })));
    }
}
