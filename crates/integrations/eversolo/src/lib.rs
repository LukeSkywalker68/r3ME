//! r3cui's own client for Eversolo music streamers (DMP-A6, A8, A10, T8), over the web interface the maker's app uses:
//! plain requests on port 9529, answered in JSON. It is not documented by its maker; what is asked and how the answers
//! read follows mase1981/uc-intg-eversolo (MPL-2.0) and hchris1/Eversolo (Apache-2.0), and answers that owners of the
//! devices have published.
//!
//! `http` asks, `wire` and `playing` read the answers, `wake` switches a sleeping one on, and `driver` is the r3cui
//! integration on top of them.

pub mod driver;
mod http;
mod playing;
#[cfg(feature = "testing")]
pub mod testing;
mod wake;
mod wire;

pub use wake::EVERYBODY;
