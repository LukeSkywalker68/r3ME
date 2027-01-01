//! r3cui's own client for Denon and Marantz receivers. It follows the receiver on port 23, where the makers' control
//! protocol (they call it Telnet) says every change as it happens, and reads what the user calls the inputs from the
//! receiver's web server.
//!
//! The protocol is the makers' own; how it is used here follows Unfolded Circle's integration
//! (github.com/unfoldedcircle/integration-denonavr, MPL-2.0) and the library under it (github.com/ol-iver/denonavr,
//! MIT). Only the main zone is followed. Many older receivers take one connection to port 23 at a time.
//!
//! `connect` gives a `Receiver` that follows the receiver and takes orders for it; `driver` is the r3cui integration
//! on top, and `driver::INTEGRATION` is what the app lists.

mod commands;
pub mod driver;
mod endpoint;
mod inputs;
mod link;
mod message;
mod sound;
mod state;
#[cfg(feature = "testing")]
pub mod testing;
mod web;

pub use endpoint::{Endpoint, CONTROL_PORT, WEB_PORTS};
pub use inputs::Input;
pub use link::{connect, Order, Receiver};
pub use state::{Brand, Link, State, Track};
