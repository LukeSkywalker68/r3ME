//! r3cui's own client for Silo (siloserver.org), a self-hosted media server. The remote browses the server's library by
//! itself, starts titles on a TV that has the Silo app open, and follows and controls what that TV plays.
//!
//! Everything goes through the server's public `/api/v2`; nothing talks to the TV directly, so the server may be
//! anywhere. Layers, bottom up: `wire` (Silo's values), `api` (requests, and the login session behind them), `signin`
//! (the code shown on the remote), `catalog` (lists of titles), `roster` (the devices on the profile, and what they
//! play), `entry` and `labels` (words for the screen), `browser` (where the user is in the library; no IO), then
//! `follow` (the one long poll), `player` (starting and restarting titles) and `driver`, which joins them for r3cui.

pub mod api;
pub mod browser;
pub mod catalog;
pub mod driver;
pub mod entry;
mod follow;
pub mod lan;
pub mod labels;
mod player;
pub mod roster;
mod signin;
#[cfg(feature = "testing")]
pub mod testing;
pub mod wire;

pub use api::{Api, Error, Result};
