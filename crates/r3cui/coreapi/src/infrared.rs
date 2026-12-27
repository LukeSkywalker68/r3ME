//! Infrared: what the core can send with (the remote itself, its docks, blasters), sending a code, and learning one from
//! another remote at a dock. On the WebSocket since firmware 2.10.2; before that the core has it over REST only.

use crate::{messages, Core, GetVersion, Request};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The first firmware whose WebSocket has these messages.
pub const INFRARED_SINCE: [u32; 3] = [2, 10, 2];
/// The most the core gives at once, and more than anyone has docks.
const ALL: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EmitterType {
    Dock,
    Internal,
    IrBlaster,
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct IrPort {
    pub port_id: String,
    #[serde(default)]
    pub name: String,
    /// `INFRARED` when not said.
    #[serde(default)]
    pub mode: Option<String>,
    /// `ACTIVE` when not said.
    #[serde(default)]
    pub state: Option<String>,
}

impl IrPort {
    /// Whether it sends infrared now: a dock's outputs can be set to something else, or to nothing.
    pub fn sends(&self) -> bool {
        !matches!(self.mode.as_deref(), Some("NONE" | "OTHER")) && matches!(self.state.as_deref(), None | Some("ACTIVE"))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct IrCapabilities {
    /// How it learns; it does when this is there.
    #[serde(default)]
    pub learning: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct IrEmitter {
    pub device_id: String,
    #[serde(default, rename = "type")]
    pub kind: EmitterType,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub capabilities: Option<IrCapabilities>,
    #[serde(default)]
    pub ports: Vec<IrPort>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct IrEmitters {
    #[serde(default)]
    pub emitters: Vec<IrEmitter>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Paging {
    page: u32,
    limit: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetIrEmitters {
    paging: Paging,
}

impl GetIrEmitters {
    pub fn all() -> Self {
        Self { paging: Paging { page: 1, limit: ALL } }
    }
}

impl Request for GetIrEmitters {
    const MSG: &'static str = messages::GET_IR_EMITTERS;
    type Reply = IrEmitters;
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SendIr {
    pub device_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port_id: Option<String>,
    /// `HEX` or `PRONTO`.
    pub format: String,
    pub code: String,
}

impl Request for SendIr {
    const MSG: &'static str = messages::SEND_IR_CMD;
    type Reply = Value;
}

/// Learned codes are kept until `StopIrLearning`, and are read with `GetIrLearning`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StartIrLearning {
    pub device_id: String,
    /// In seconds; up to 300.
    pub timeout: u32,
}

impl Request for StartIrLearning {
    const MSG: &'static str = messages::START_IR_LEARNING;
    type Reply = Value;
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LearnedIr {
    pub code: String,
    pub format: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct IrLearning {
    #[serde(default)]
    pub learning_active: bool,
    #[serde(default)]
    pub codes: Vec<LearnedIr>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetIrLearning {
    pub device_id: String,
}

impl Request for GetIrLearning {
    const MSG: &'static str = messages::GET_IR_LEARNING_STATUS;
    type Reply = IrLearning;
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StopIrLearning {
    pub device_id: String,
}

impl Request for StopIrLearning {
    const MSG: &'static str = messages::STOP_IR_LEARNING;
    type Reply = IrLearning;
}

impl Core {
    /// The firmware, when it is too old for these messages.
    pub async fn too_old_for_infrared(&self) -> Option<String> {
        let os = self.call(&GetVersion {}).await.ok()?.os;
        let mut parts = os.split(['.', '-']).map_while(|p| p.parse::<u32>().ok());
        let version = [parts.next()?, parts.next().unwrap_or(0), parts.next().unwrap_or(0)];
        (version < INFRARED_SINCE).then_some(os)
    }
}
