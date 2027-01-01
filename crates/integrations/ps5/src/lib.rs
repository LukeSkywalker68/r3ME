//! r3cui's own client for a PlayStation 5: how it is, pairing, waking, rest mode, and the buttons of a controller. Sony publishes no
//! interface for that; this is Remote Play as pyremoteplay speaks it (github.com/ktnrg45/pyremoteplay, GPL-3.0), in the form of
//! playdirector 0.4.2 by JackJPowell, which Unfolded Circle's users have it in. Nothing of the picture or the sound is taken in.
//!
//! `pair` introduces this remote to the console with the digits it shows, giving `Credentials`; `Session::open` is for the buttons.
//! `driver` has the r3cui integration.

pub mod account;
mod credentials;
mod crypt;
pub mod discovery;
pub mod driver;
mod endpoint;
mod error;
mod http;
mod keys;
mod message;
mod pairing;
mod session;
#[cfg(feature = "testing")]
pub mod testing;

pub use credentials::Credentials;
pub use discovery::Console;
pub use endpoint::{Endpoint, Ports};
pub use error::{Error, Result};
pub use pairing::{pair, PIN_LEN};
pub use session::{Button, Session};
