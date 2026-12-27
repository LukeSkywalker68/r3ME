//! The remote's own infrared, for the drivers that send with it: its core's emitters, codes and learning.

use coreapi::{CallError, Core, EmitterType, GetIrEmitters, GetIrLearning, IrEmitter, SendIr, StartIrLearning, StopIrLearning};
use r3cui_sdk::infrared::{Answer, Code, Emitter, Format, Infrared, Port};
use std::time::Duration;

/// Longer than any lesson, which ends it itself.
const LISTEN_SECONDS: u32 = 60;
const LOOK_EVERY: Duration = Duration::from_millis(250);

pub(crate) struct CoreInfrared(pub Core);

fn refused(e: CallError) -> String {
    match e {
        CallError::Refused { code: 503, .. } => i18n::tr("The dock does not answer").into(),
        CallError::Refused { code: 404, .. } => i18n::tr("The dock is no longer there").into(),
        CallError::Refused { code, message } => i18n::trf("The remote refused it: {}", &[&if message.is_empty() { code.to_string() } else { message }]),
        CallError::Lost(why) => {
            tracing::warn!("infrared: {why}");
            i18n::tr("The remote did not answer").into()
        }
    }
}

fn emitter(e: IrEmitter) -> Emitter {
    let ports = e.ports.into_iter().filter(|p| p.sends()).map(|p| Port { name: if p.name.is_empty() { p.port_id.clone() } else { p.name }, id: p.port_id }).collect();
    Emitter { own: e.kind == EmitterType::Internal, up: e.active, learns: e.capabilities.is_some_and(|c| c.learning.is_some()), name: if e.name.is_empty() { e.device_id.clone() } else { e.name }, id: e.device_id, ports }
}

/// A code worth keeping: not the "still held" some protocols send after the first, which has no bits of its own.
fn code(learned: &coreapi::LearnedIr) -> Option<Code> {
    let format = Format::named(&learned.format)?;
    let held = format == Format::Hex && learned.code.split(';').nth(2).is_none_or(|bits| bits == "0");
    (!held && !learned.code.is_empty()).then(|| Code { format, value: learned.code.clone() })
}

/// The dock listening; let go of early, it stops.
struct Listening {
    core: Core,
    device_id: String,
    over: bool,
}

impl Drop for Listening {
    fn drop(&mut self) {
        if !self.over {
            let (core, stop) = (self.core.clone(), StopIrLearning { device_id: std::mem::take(&mut self.device_id) });
            tokio::spawn(async move { drop(core.call(&stop).await) });
        }
    }
}

impl Infrared for CoreInfrared {
    fn emitters(&self) -> Answer<Vec<Emitter>> {
        let core = self.0.clone();
        Box::pin(async move {
            match core.call(&GetIrEmitters::all()).await {
                Ok(all) => Ok(all.emitters.into_iter().map(emitter).collect()),
                Err(e) => Err(match core.too_old_for_infrared().await {
                    Some(os) => i18n::trf("Infrared needs firmware 2.10.2 or newer; this remote has {}", &[&os]),
                    None => refused(e),
                }),
            }
        })
    }

    fn send(&self, emitter: &str, port: Option<&str>, code: &Code) -> Answer<()> {
        let core = self.0.clone();
        let send = SendIr { device_id: emitter.into(), port_id: port.map(Into::into), format: code.format.name().into(), code: code.value.clone() };
        Box::pin(async move { core.call(&send).await.map(drop).map_err(refused) })
    }

    fn learn(&self, emitter: &str) -> Answer<Code> {
        let (core, device_id) = (self.0.clone(), emitter.to_string());
        Box::pin(async move {
            // What an earlier session heard is still there until it is stopped.
            let _ = core.call(&StopIrLearning { device_id: device_id.clone() }).await;
            core.call(&StartIrLearning { device_id: device_id.clone(), timeout: LISTEN_SECONDS }).await.map_err(refused)?;
            let mut listening = Listening { core: core.clone(), device_id: device_id.clone(), over: false };
            loop {
                tokio::time::sleep(LOOK_EVERY).await;
                let now = core.call(&GetIrLearning { device_id: device_id.clone() }).await.map_err(refused)?;
                if let Some(code) = now.codes.iter().find_map(code) {
                    // It sends nothing while it listens, and the user will want to try the key.
                    listening.over = core.call(&StopIrLearning { device_id }).await.is_ok();
                    return Ok(code);
                }
                if !now.learning_active {
                    return Err(i18n::tr("The dock stopped listening").into());
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coreapi::testing::{FakeCore, Shared};
    use r3cui_sdk::ws::testing::FakeServer;
    use serde_json::{json, Value};

    async fn remote() -> (CoreInfrared, FakeServer<Value>, Shared) {
        let (server, state) = FakeCore::start("t").await;
        let cfg = coreapi::Config { url: format!("ws://{}", server.addr()), token: "t".into(), basic_auth: None };
        (CoreInfrared(coreapi::connect(cfg).await.unwrap().0), server, state)
    }

    #[tokio::test]
    async fn the_cores_emitters_are_listed_and_send() {
        let (ir, _server, state) = remote().await;
        let all = ir.emitters().await.unwrap();
        let seen: Vec<_> = all.iter().map(|e| (e.id.as_str(), e.name.as_str(), e.own, e.up, e.learns, e.ports.iter().map(|p| p.id.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(seen, [("remote", "Remote 3", true, true, false, vec![]), ("dock-1", "Dock", false, true, true, vec!["1", "3"])], "an output that is off is not offered");
        ir.send("dock-1", Some("3"), &"HEX:3;0x20DF10EF;32;0".parse().unwrap()).await.unwrap();
        assert_eq!(state.lock().unwrap().ir_sent, [json!({"device_id": "dock-1", "port_id": "3", "format": "HEX", "code": "3;0x20DF10EF;32;0"})]);
        assert_eq!(ir.send("dock-9", None, &"HEX:1".parse().unwrap()).await, Err("The dock is no longer there".into()));
    }

    #[tokio::test]
    async fn a_dock_is_listened_to_until_it_hears_a_key() {
        let (ir, _server, state) = remote().await;
        let heard = |code: &str| json!({"code": code, "format": "HEX", "timestamp": "2026-12-27T18:00:00Z"});
        state.lock().unwrap().ir_heard = vec![heard("3;0x1;32;0")];
        let lesson = tokio::spawn(ir.learn("dock-1"));
        tokio::time::sleep(LOOK_EVERY * 2).await;
        assert!(state.lock().unwrap().ir_learning, "what was heard before does not count");
        state.lock().unwrap().ir_heard.push(heard("3;0xFFFFFFFFFFFFFFFF;0;0"));
        state.lock().unwrap().ir_heard.push(heard("3;0x20DF10EF;32;0"));
        assert_eq!(lesson.await.unwrap().unwrap().to_string(), "HEX:3;0x20DF10EF;32;0", "not the key still held");
        assert!(!state.lock().unwrap().ir_learning, "free to send again");

        let lesson = tokio::spawn(ir.learn("dock-1"));
        tokio::time::sleep(LOOK_EVERY).await;
        lesson.abort();
        for _ in 0..100 {
            if !state.lock().unwrap().ir_learning {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!state.lock().unwrap().ir_learning, "given up, it stops");
    }

    #[tokio::test]
    async fn a_firmware_without_infrared_on_its_socket_is_named() {
        let (ir, _server, state) = remote().await;
        {
            let mut state = state.lock().unwrap();
            state.ir_emitters = None;
            state.version["os"] = json!("2.9.3");
        }
        assert_eq!(ir.emitters().await, Err("Infrared needs firmware 2.10.2 or newer; this remote has 2.9.3".into()));
        state.lock().unwrap().version["os"] = json!("2.15.0-beta");
        assert_eq!(ir.emitters().await, Err("The dock is no longer there".into()));
    }
}
