//! r3cui's side of its drivers: `modules.json` (which drivers are set up, what global control points at, the input
//! list), the host that runs them, and the targets they last offered. The drivers themselves are integrations, each
//! its own crate on `r3cui-sdk`, listed by the app; nothing here names one. See `docs/drivers.md`.

mod amp;
mod beside;
mod boxes;
pub mod config;
#[allow(clippy::module_inception)]
pub mod home;
pub mod host;
pub mod inputs;
pub mod known;
pub mod pages;
pub mod registry;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use amp::{Amp, AmpIntent};
pub use config::{Background, Binding, Modules, Role, Slot, Store};
pub use beside::Page;
pub use config::{HoldAction, Pin};
pub use home::Home;
pub use host::{Elsewhere, Host, KeyHold};
pub use inputs::Input;
pub use known::KnownTargets;
pub use pages::{Does, OwnPage, OwnTile, TileShows, TileSize};
pub use registry::Registry;
