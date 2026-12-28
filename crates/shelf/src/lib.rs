//! What r3cui's clients of media servers share, so that a library is browsed and a title played the same way whichever
//! server it comes from. A server's own crate is its requests, behind `server::Server`; the rest is here. Layers, bottom
//! up: `http` (requests), `words` (languages, lengths, numbers), `browser` (where the user is in the library; no IO),
//! `title` (a film or episode, and how it looks), `said` (which title it is that a TV box names), `need` (whether anybody
//! looks), `server` (what is asked of a server, and its players), `choice` (which of those the remote is about), `follow`
//! (keeps them current), `play` (starting titles on a TV) and `driver`, which joins them for r3cui.

pub mod browser;
pub mod choice;
pub mod driver;
pub mod follow;
pub mod http;
pub mod need;
mod play;
pub mod said;
pub mod server;
#[cfg(feature = "testing")]
pub mod testing;
pub mod title;
pub mod words;
