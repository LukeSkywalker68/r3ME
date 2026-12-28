//! r3cui's own client for Stremio (stremio.com), and for Nuvio (nuvio.tv), which takes Stremio's add-ons. An add-on is a
//! server of lists and descriptions; the apps find what to play by themselves, and this client never asks an add-on for
//! that. The remote shows the lists, and the account's library with what was started for Stremio, and has the TV's box
//! open a title in the app, with the app's own link. Neither app says over the network what it plays: that comes from the
//! box (`Links::look`), and is matched here with the title it is, for its poster and its length.
//!
//! Layers, bottom up: `wire` (values), `addons` (the lists), `account` (Stremio's), `signin` (its code), `playing` (which
//! title it is that the box names), `server` (both as `shelf` wants them) and `driver` (their entries in r3cui).
//!
//! Written from Stremio's add-on documentation (github.com/Stremio/stremio-addon-sdk) and its core (stremio-core, MIT),
//! and from Nuvio's TV app (github.com/NuvioMedia/NuvioTV, GPL-3.0) for the links it takes.

pub mod account;
pub mod addons;
pub mod driver;
pub mod playing;
pub mod server;
mod signin;
#[cfg(feature = "testing")]
pub mod testing;
pub mod wire;
