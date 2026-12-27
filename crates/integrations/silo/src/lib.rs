//! r3cui's own client for Silo (siloserver.org), a self-hosted media server. The remote browses the server's library by
//! itself, starts titles on a TV that has the Silo app open, and follows and controls what that TV plays.
//!
//! The library comes from the server's public `/api/v2`, so the server may be anywhere. A TV at home is spoken to
//! directly, as Silo's phone apps do; one that is elsewhere, through the server. Layers, bottom up: `wire` (Silo's
//! values), `api` (requests, and the login session behind them), `signin` (the code shown on the remote), `catalog`
//! (lists of titles), `need` (whether anybody looks), `lan` (the TVs at home), `roster` (every device, and what it
//! plays), `entry` and `labels` (words for the screen), `browser` (where the user is in the library; no IO), then
//! `follow` (keeps the roster current), `player` (starting and restarting titles) and `driver`, which joins them for
//! r3cui.

pub mod api;
pub mod browser;
pub mod catalog;
pub mod driver;
pub mod entry;
mod follow;
pub mod labels;
pub mod lan;
pub mod need;
mod player;
pub mod roster;
mod signin;
#[cfg(feature = "testing")]
pub mod testing;
pub mod wire;

pub use api::{Api, Error, Result};
