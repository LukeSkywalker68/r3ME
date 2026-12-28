//! r3cui's own client for Jellyfin (jellyfin.org), a self-hosted media server, and for Emby (emby.media), which Jellyfin
//! was made from: what the remote needs of either differs in a few addresses, the way to sign in and the names of the TV
//! apps. The library and what plays come from the server; titles are started on the TV through it too, as its own apps
//! do. Layers, bottom up: `wire` (the server's values), `api` (requests, and the login behind them), `signin` (the code of
//! Jellyfin's Quick Connect), `server` (both as `shelf` wants them) and `driver` (their entries in r3cui).
//!
//! Written from the servers' own descriptions of their interfaces: Jellyfin's OpenAPI (12.4) and Emby's (4.1).

pub mod api;
pub mod driver;
pub mod server;
mod signin;
#[cfg(feature = "testing")]
pub mod testing;
pub mod wire;
