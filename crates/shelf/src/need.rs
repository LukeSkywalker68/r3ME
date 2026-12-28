//! Who needs to know what the devices do: the screen while it shows, and work under way. The rest of the time the server
//! is left alone and no TV is spoken to.

use std::sync::Arc;
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    shown: bool,
    busy: u32,
}

impl Count {
    pub fn any(self) -> bool {
        self != Self::default()
    }
}

#[derive(Clone, Default)]
pub struct Need(Arc<watch::Sender<Count>>);

/// Keeps the devices followed until dropped.
pub struct Busy(Need);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0 .0.send_modify(|n| n.busy -= 1);
    }
}

impl Need {
    pub fn shown(&self, yes: bool) {
        self.0.send_if_modified(|n| std::mem::replace(&mut n.shown, yes) != yes);
    }

    pub fn busy(&self) -> Busy {
        self.0.send_modify(|n| n.busy += 1);
        Busy(self.clone())
    }

    pub fn watch(&self) -> watch::Receiver<Count> {
        self.0.subscribe()
    }
}
