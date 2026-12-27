//! The demo's dock: it sends to nothing, and hears a key soon after it starts to listen, another one each time.

use r3cui_sdk::infrared::{Answer, Code, Emitter, Format, Infrared, Port};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// How long whoever shows the demo takes to find the other remote.
const FIND: Duration = Duration::from_millis(2500);

#[derive(Default)]
pub(crate) struct Dock {
    heard: std::sync::Arc<AtomicU32>,
}

impl Infrared for Dock {
    fn emitters(&self) -> Answer<Vec<Emitter>> {
        let port = |id: &str, name: &str| Port { id: id.into(), name: name.into() };
        let all = vec![
            Emitter { id: "dock".into(), name: "Dock".into(), own: false, up: true, learns: true, ports: vec![port("1", "Built in"), port("2", "Output 1"), port("3", "Output 2")] },
            Emitter { id: "remote".into(), name: "Remote 3".into(), own: true, up: true, learns: false, ports: Vec::new() },
        ];
        Box::pin(async move { Ok(all) })
    }

    fn send(&self, emitter: &str, _port: Option<&str>, code: &Code) -> Answer<()> {
        tracing::info!("demo: {emitter} sends {code}");
        Box::pin(async { Ok(()) })
    }

    fn learn(&self, _emitter: &str) -> Answer<Code> {
        let heard = self.heard.clone();
        Box::pin(async move {
            tokio::time::sleep(FIND).await;
            let key = heard.fetch_add(1, Ordering::Relaxed) & 0xFF;
            // An NEC code: the key, then the key inverted.
            Ok(Code { format: Format::Hex, value: format!("3;0x20DF{key:02X}{:02X};32;0", !key & 0xFF) })
        })
    }
}
