//! A fake core for tests: it signs a client in by its token and answers the requests the UI makes, from state the
//! test can read and change.

use crate::{messages, PowerMode};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use r3cui_sdk::ws::testing::{FakeServer, Peer, Reply};

pub struct FakeState {
    pub token: String,
    pub version: Value,
    pub installed_firmware: String,
    /// The update the core offers, if any.
    pub update: Option<Value>,
    pub update_downloaded: bool,
    pub battery_ok: bool,
    pub web_enabled: bool,
    pub web_pin: Option<String>,
    /// What `set_ui_info` was last told.
    pub ui_info: Option<Value>,
    /// Whether the last `check_system_update` forced a look.
    pub forced: Option<bool>,
    pub update_requests: u32,
    pub voice_cfg: Value,
    pub voice_assistants: Vec<Value>,
    /// The entities set up, whole, as `get_entity` gives them.
    pub entities: Vec<Value>,
    /// Each `execute_entity_command` received, in order.
    pub entity_commands: Vec<EntityCommand>,
    /// Every `execute_entity_command` is refused, with this code and message.
    pub commands_refused: Option<(i64, &'static str)>,
    /// Each `system_cmd`'s command, in order.
    pub system_commands: Vec<String>,
    /// The saved Wi-Fi networks, as (id, ssid).
    pub wifi_saved: Vec<(i64, String)>,
    /// What `get_wifi_status` answers.
    pub wifi_status: Value,
    /// Every saved network is switched off, as after `DISABLE_ALL_NETWORKS`.
    pub wifi_disabled: bool,
    /// The Wi-Fi commands and updates received, as (message, msg_data).
    pub wifi_calls: Vec<(String, Value)>,
    /// What infrared is sent with; none for a firmware that does not know the messages.
    pub ir_emitters: Option<Value>,
    /// Each `send_ir_cmd`, in order.
    pub ir_sent: Vec<Value>,
    /// A dock is learning.
    pub ir_learning: bool,
    /// What it heard since it began.
    pub ir_heard: Vec<Value>,
    pub power_mode: PowerMode,
    /// Each `set_button_cfg`, in order.
    pub button_cfgs: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EntityCommand {
    pub entity_id: String,
    pub cmd_id: String,
    pub params: Option<Value>,
}

pub type Shared = Arc<Mutex<FakeState>>;

impl FakeState {
    pub fn new(token: &str) -> Self {
        Self {
            token: token.into(),
            version: json!({"model": "UCR3", "device_name": "Remote", "hostname": "UC-Remote-3", "address": "192.168.1.40", "api": "0.50.5", "core": "0.60.0", "ui": "0.1.0", "os": "2.8.4"}),
            installed_firmware: "2.8.4".into(),
            update: Some(json!({
                "id": "u-2.9.0", "title": {"en": "Firmware 2.9.0"}, "description": {"en": "Faster Wi-Fi."}, "version": "2.9.0",
                "channel": "STABLE", "release_date": "2026-11-10T00:00:00Z", "size": 120_000_000u64, "download": "PENDING",
            })),
            update_downloaded: false,
            battery_ok: true,
            web_enabled: false,
            web_pin: None,
            ui_info: None,
            forced: None,
            update_requests: 0,
            voice_cfg: json!({"microphone": true, "voice_assistant": {"active": voice_assistant(), "profile_id": "p1", "speech_response": false}}),
            voice_assistants: vec![voice_assistant()],
            entities: Vec::new(),
            entity_commands: Vec::new(),
            commands_refused: None,
            system_commands: Vec::new(),
            wifi_saved: Vec::new(),
            wifi_status: json!({"wpa_state": "DISCONNECTED"}),
            wifi_disabled: false,
            wifi_calls: Vec::new(),
            ir_emitters: Some(json!([
                {"device_id": "remote", "type": "INTERNAL", "name": "Remote 3", "active": true, "ports": []},
                {"device_id": "dock-1", "type": "DOCK", "name": "Dock", "active": true, "capabilities": {"learning": {"formats": ["HEX"]}}, "ports": [
                    {"port_id": "1", "name": "Built in"}, {"port_id": "2", "name": "Left", "mode": "NONE"}, {"port_id": "3", "name": "Right", "mode": "IR_BLASTER", "state": "ACTIVE"},
                ]},
            ])),
            ir_sent: Vec::new(),
            ir_learning: false,
            ir_heard: Vec::new(),
            power_mode: PowerMode::Normal,
            button_cfgs: Vec::new(),
        }
    }

    /// The answer to an infrared request, as a code and its data.
    fn infrared(&mut self, message: &str, data: &Value) -> (i64, Value) {
        let Some(emitters) = &self.ir_emitters else { return (404, json!({"message": "nope"})) };
        let known = emitters.as_array().is_some_and(|all| all.iter().any(|e| e["device_id"] == data["device_id"]));
        let status = |s: &Self| json!({"device_id": data["device_id"], "learning_active": s.ir_learning, "codes": s.ir_heard});
        match message {
            messages::GET_IR_EMITTERS => return (200, json!({"paging": {"page": 1, "limit": 100, "count": 2}, "emitters": emitters})),
            _ if !known => return (404, json!({"code": "NOT_FOUND", "message": "no such emitter"})),
            messages::SEND_IR_CMD => self.ir_sent.push(data.clone()),
            messages::START_IR_LEARNING => self.ir_learning = true,
            messages::STOP_IR_LEARNING => {
                self.ir_learning = false;
                let last = status(self);
                self.ir_heard.clear();
                return (200, last);
            }
            _ => return (200, status(self)),
        }
        (200, json!({}))
    }

    /// One page of the entities of the types asked for, without their features and options, as the core lists them.
    fn page_of_entities(&self, asked: &Value) -> Value {
        let types = asked["filter"]["entity_types"].as_array().cloned();
        let (page, limit) = (asked["paging"]["page"].as_u64().unwrap_or(1) as usize, asked["paging"]["limit"].as_u64().unwrap_or(10) as usize);
        let found: Vec<&Value> = self.entities.iter().filter(|e| types.as_ref().is_none_or(|t| t.contains(&e["entity_type"]))).collect();
        let brief = |e: &Value| {
            let mut e = e.clone();
            e.as_object_mut().unwrap().retain(|key, _| key != "options" && key != "features");
            e
        };
        let entities: Vec<Value> = found.iter().skip((page - 1) * limit).take(limit).map(|e| brief(e)).collect();
        json!({"paging": {"page": page, "limit": entities.len(), "count": found.len()}, "entities": entities})
    }

    fn update_info(&self) -> Value {
        let available: Vec<Value> = self
            .update
            .iter()
            .map(|u| {
                let mut u = u.clone();
                u["download"] = json!(if self.update_downloaded { "DOWNLOADED" } else { "PENDING" });
                u
            })
            .collect();
        json!({"update_in_progress": false, "last_check_date": "2026-11-26T10:00:00Z", "installed_version": self.installed_firmware, "available": available})
    }
}

fn voice_assistant() -> Value {
    json!({
        "entity_id": "r3cui.voice", "name": {"en": "r3cui voice"}, "state": "ON", "features": ["transcription", "response_text"],
        "profiles": [{"id": "p1", "name": "English", "language": "en"}], "preferred_profile": "p1",
    })
}

pub struct FakeCore {
    shared: Shared,
    signed_in: bool,
}

impl FakeCore {
    pub fn new(shared: Shared) -> Self {
        Self { shared, signed_in: false }
    }

    /// A listening fake core and its state.
    pub async fn start(token: &str) -> (FakeServer<Value>, Shared) {
        let shared: Shared = Arc::new(Mutex::new(FakeState::new(token)));
        let server = FakeServer::start("127.0.0.1:0", {
            let shared = shared.clone();
            move |_| FakeCore::new(shared.clone())
        })
        .await;
        (server, shared)
    }
}

impl Peer<Value> for FakeCore {
    fn opened(&mut self) -> Reply {
        Reply::say(json!({"kind": "event", "msg": messages::AUTH_REQUIRED}).to_string())
    }

    /// A test's `FakeServer::broadcast` of a `msg` with its `msg_data` reaches the client as that event, and anything
    /// else as the data of an `assistant_event`.
    fn broadcast(&mut self, data: &Value) -> Reply {
        if let (Some(msg), Some(data)) = (data.get("msg"), data.get("msg_data")) {
            return Reply::say(json!({"kind": "event", "msg": msg, "cat": "ENTITY", "msg_data": data}).to_string());
        }
        Reply::say(json!({"kind": "event", "msg": messages::ASSISTANT_EVENT, "cat": "ENTITY", "msg_data": data}).to_string())
    }

    fn frame(&mut self, text: &str) -> Reply {
        let req: Value = serde_json::from_str(text).unwrap();
        let answer = |code: i64, data: Value| json!({"kind": "resp", "req_id": req["id"], "msg": req["msg"], "code": code, "msg_data": data}).to_string();
        let mut state = self.shared.lock().unwrap();
        if !self.signed_in {
            let good = req["msg_data"]["token"] == state.token.as_str();
            self.signed_in = good;
            let frame = json!({"kind": "resp", "req_id": req["id"], "msg": messages::AUTHENTICATION, "code": if good { 200 } else { 401 }}).to_string();
            return if good { Reply::say(frame) } else { Reply::say(frame).then_close() };
        }
        let data = &req["msg_data"];
        match req["msg"].as_str() {
            Some(messages::SUBSCRIBE_EVENTS) => Reply::nothing(),
            Some(messages::VERSION) => {
                let battery = json!({"kind": "event", "msg": messages::BATTERY_STATUS, "msg_data": {"capacity": 80}}).to_string();
                Reply::say_all(vec![battery, answer(200, state.version.clone())])
            }
            Some(messages::SET_UI_INFO) => {
                state.ui_info = Some(data.clone());
                Reply::say(answer(200, json!({})))
            }
            Some(messages::CHECK_SYSTEM_UPDATE) => {
                state.forced = data["force_update"].as_bool();
                Reply::say(answer(200, state.update_info()))
            }
            Some(messages::UPDATE_SYSTEM) => {
                state.update_requests += 1;
                if !state.battery_ok {
                    return Reply::say(answer(503, json!({"code": 503, "message": "battery too low"})));
                }
                let began = if state.update_downloaded { "START" } else { "DOWNLOAD" };
                state.update_downloaded = true;
                let event = json!({"kind": "event", "msg": messages::SOFTWARE_UPDATE, "msg_data": {"event_type": "START", "update_id": data["update_id"]}});
                Reply::say_all(vec![answer(200, json!({"state": began})), event.to_string()])
            }
            Some(messages::GET_API_ACCESS) => Reply::say(answer(200, json!({"web_configurator": {"enabled": state.web_enabled}}))),
            Some(messages::SET_API_ACCESS) => {
                let web = &data["web_configurator"];
                state.web_enabled = web["enabled"].as_bool().unwrap_or(false);
                if state.web_enabled {
                    state.web_pin = web["pin"].as_str().map(String::from);
                }
                Reply::say(answer(200, json!({"web_configurator": {"enabled": state.web_enabled}})))
            }
            Some(messages::GET_VOICE_CONTROL_CFG) => Reply::say(answer(200, state.voice_cfg.clone())),
            Some(messages::SET_VOICE_CONTROL_CFG) => {
                if let Some(mic) = data["microphone"].as_bool() {
                    state.voice_cfg["microphone"] = json!(mic);
                }
                let wanted = &data["voice_assistant"];
                if wanted.is_object() {
                    let active = state.voice_assistants.iter().find(|a| a["entity_id"] == wanted["entity_id"]).cloned();
                    let target = &mut state.voice_cfg["voice_assistant"];
                    target["active"] = active.unwrap_or(Value::Null);
                    for key in ["profile_id", "speech_response"] {
                        if !wanted[key].is_null() {
                            target[key] = wanted[key].clone();
                        }
                    }
                }
                Reply::say(answer(200, state.voice_cfg.clone()))
            }
            Some(messages::GET_VOICE_ASSISTANTS) => Reply::say(answer(200, json!({"entities": state.voice_assistants}))),
            Some(messages::GET_ENTITIES) => Reply::say(answer(200, state.page_of_entities(data))),
            Some(messages::GET_ENTITY) => match state.entities.iter().find(|e| e["entity_id"] == data["entity_id"]) {
                Some(entity) => Reply::say(answer(200, entity.clone())),
                None => Reply::say(answer(404, json!({"code": "NOT_FOUND", "message": "entity not found"}))),
            },
            Some(messages::EXECUTE_ENTITY_COMMAND) => {
                state.entity_commands.push(EntityCommand {
                    entity_id: data["entity_id"].as_str().unwrap_or_default().to_string(),
                    cmd_id: data["cmd_id"].as_str().unwrap_or_default().to_string(),
                    params: data.get("params").cloned(),
                });
                match state.commands_refused {
                    Some((code, why)) => Reply::say(answer(code, json!({"code": "ERROR", "message": why}))),
                    None => Reply::say(answer(200, json!({}))),
                }
            }
            Some(messages::GET_ALL_WIFI_NETWORKS) => {
                let wifi_state = if state.wifi_disabled { "DISABLED" } else { "OUT_OF_RANGE" };
                let saved: Vec<Value> = state.wifi_saved.iter().map(|(id, ssid)| json!({"id": id, "ssid": ssid, "state": wifi_state})).collect();
                Reply::say(answer(200, json!(saved)))
            }
            // Adding a network that is saved already gives back its id, as the core does.
            Some(messages::ADD_WIFI_NETWORK) => {
                let ssid = data["ssid"].as_str().unwrap_or_default().to_string();
                let known = state.wifi_saved.iter().find(|(_, s)| *s == ssid).map(|(id, _)| *id);
                let id = known.unwrap_or_else(|| state.wifi_saved.iter().map(|(id, _)| id + 1).max().unwrap_or(0));
                if known.is_none() {
                    state.wifi_saved.push((id, ssid));
                }
                Reply::say(answer(200, json!({"id": id})))
            }
            Some(messages::DEL_WIFI_NETWORK) => {
                let id = data["id"].as_i64();
                state.wifi_saved.retain(|(saved, _)| Some(*saved) != id);
                Reply::say(answer(200, json!({})))
            }
            Some(messages::WIFI_COMMAND) => {
                state.wifi_disabled = data["cmd"] == messages::wifi_cmd::DISABLE_ALL_NETWORKS;
                state.wifi_calls.push((messages::WIFI_COMMAND.into(), data.clone()));
                Reply::say(answer(200, json!({})))
            }
            Some(message @ (messages::WIFI_NETWORK_COMMAND | messages::UPDATE_WIFI_NETWORK)) => {
                state.wifi_calls.push((message.into(), data.clone()));
                Reply::say(answer(200, json!({})))
            }
            Some(messages::GET_WIFI_STATUS) => Reply::say(answer(200, state.wifi_status.clone())),
            Some(messages::SET_BUTTON_CFG) => {
                state.button_cfgs.push(data.clone());
                let done = answer(200, json!({}));
                // It counts as use, so the remote is back in its normal mode at once.
                if std::mem::replace(&mut state.power_mode, PowerMode::Normal) == PowerMode::Normal {
                    return Reply::say(done);
                }
                Reply::say_all(vec![json!({"kind": "event", "msg": messages::POWER_MODE_CHANGE, "msg_data": {"mode": "NORMAL"}}).to_string(), done])
            }
            Some(messages::SYSTEM_CMD) => {
                state.system_commands.push(data["command"].as_str().unwrap_or_default().to_string());
                Reply::say(answer(200, json!({}))).then_close()
            }
            Some(message @ (messages::GET_IR_EMITTERS | messages::SEND_IR_CMD | messages::START_IR_LEARNING | messages::GET_IR_LEARNING_STATUS | messages::STOP_IR_LEARNING)) => {
                let (code, data) = state.infrared(message, data);
                Reply::say(answer(code, data))
            }
            _ => Reply::say(answer(404, json!({"message": "nope"}))),
        }
    }
}
