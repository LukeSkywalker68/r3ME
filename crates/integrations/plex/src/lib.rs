//! r3cui's own client for Plex (plex.tv), a media server. The user approves the remote with a code on Plex's site; the
//! account then names the servers and how to reach them, at home or from outside. The library and what plays come from
//! the server itself. Titles are started in the Plex app by the TV's own box, with a link, unless a player offers to be
//! told over the network (Plex Companion). Layers, bottom up: `wire` (Plex's values), `api` (the account, the way to the
//! server, and requests to it), `signin` (the code), `server` (Plex as `shelf` wants it) and `driver` (its entry in r3cui).
//!
//! Written from Plex's own description of its server (developer.plex.tv/pms) and python-plexapi for what that leaves out:
//! the account and the players.

pub mod api;
pub mod driver;
pub mod server;
mod signin;
#[cfg(feature = "testing")]
pub mod testing;
pub mod wire;
