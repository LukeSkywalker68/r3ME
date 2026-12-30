//! Live TV: the channels of a playlist (M3U), of a server that speaks Xtream's API, or of a Dispatcharr, which does both. The
//! TV app that plays them, such as iMPlayer, is given the same list, and says over the box what it plays by its name. This
//! finds that channel again in the list, for its number, its logo and what is on, and has the box go to another one: the
//! app counts the channels within the group that is open there, and so does this.
//!
//! Layers, bottom up: `playlist` and `xtream` (what the sources answer), `guide` (what is on, out of XMLTV or a server's own
//! words), `source` (asking for both), `way` (going to a channel, whatever the TV is slow to do) and `driver` (its entry in
//! r3cui).

pub mod driver;
pub mod guide;
pub mod playlist;
pub mod source;
#[cfg(test)]
mod testing;
pub mod way;
pub mod xtream;

/// A channel, in its place in its group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Channel {
    pub name: String,
    pub logo: String,
    /// What the guide knows it by.
    pub guide: String,
}

/// A name as it is compared.
pub(crate) fn plain(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Whether the name a TV app gives is this one: it is out of the same list, but may be trimmed.
pub fn same_name(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && plain(a) == plain(b)
}
