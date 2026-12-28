//! Silo's lists in the browser shared with the other media servers.

pub use shelf::browser::{Kind, PAGE};

pub type Browser = shelf::browser::Browser<Place>;
pub type Card = shelf::browser::Card<Place>;
pub type Contents = shelf::browser::Contents<Place>;
pub type Open = shelf::browser::Open<Place>;
pub type Want = shelf::browser::Want<Place>;

/// A list of titles, or of lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Home,
    /// Silo's Continue Watching row, by its section.
    Continue { section: String },
    Watchlist,
    Library { id: String, name: String, kind: Kind },
    Series { id: String, title: String },
    Season { series: String, title: String, number: i64 },
}

/// The titles of such a library, as Silo's requests name them.
pub fn scope(kind: Kind) -> &'static str {
    match kind {
        Kind::Films => "movie",
        Kind::Series => "series",
        Kind::Mixed => "video",
    }
}
