//! r3cui's own client for the Android TV Remote protocol v2, the one Google's phone remote app speaks: no developer
//! options, just pairing once with a code shown on the TV. The design is in docs/androidtv-client.md.
//!
//! `Credentials::generate` makes the client certificate, `pair` and `Pairing::finish` introduce it to the TV, and
//! `connect` follows the TV on the remote channel and returns an `AndroidTvHandle`.
//!
//! The protobuf field numbers in `protocol` come from `polo.proto` and `remotemessage.proto` of androidtvremote2
//! (github.com/tronikos/androidtvremote2, Apache-2.0), which in turn derive from Google's pairing protocol and the
//! louis49/androidtv-remote project. The flow follows that library's `pairing.py` and `remote.py`. What its messages for text
//! really hold is known from the androidtv-remote crate of Unfolded Circle's
//! integration-androidtv (MPL-2.0).
//!
//! `adb` is an extra the user can turn on, for boxes whose developer options are: which apps the box has, and what
//! plays in those that do not speak Cast.
//!
//! With the default `driver` feature it is also the r3cui integration: `driver` holds its specs and its driver, on
//! `r3cui-sdk`, and `driver::INTEGRATION` and `driver::SHIELD_INTEGRATION` are what the app lists. See docs/drivers.md.

#[cfg(feature = "driver")]
pub mod driver;
pub mod adb;
pub mod apps;
pub mod cast;
mod channel;
mod credentials;
mod endpoint;
mod error;
mod names;
mod pairing;
pub mod protocol;
mod secret;
mod session;
mod state;
#[cfg(feature = "testing")]
pub mod testing;
mod tls;

pub use credentials::Credentials;
pub use endpoint::{Endpoint, PAIRING_PORT, REMOTE_PORT};
pub use error::{Error, Result};
pub use pairing::{pair, Pairing};
pub use protocol::{Direction, KeyCode};
pub use session::{connect, AndroidTvHandle};
pub use state::{Field, Link, TvState, Volume};
