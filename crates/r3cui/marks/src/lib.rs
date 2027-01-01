//! The marks an input can wear: one file per section of the picker, each mark named once. All are 24x24 filled SVG
//! path data, drawn by `Logo`. Most are from the simple-icons set (CC0); Bazzite's is its own (Apache-2.0); the
//! Nintendo 64 and Dreamcast marks are traced from their logos; the Plex, HDMI, TV and controller marks are r3cui's
//! drawings. Those with several colours are no paths but pictures, see `SILO_ART`, `NUVIO_ART` and `EMBY_ART`. Trademarks
//! belong to their owners.
//!
//! A new mark is a `const` in its section's file, added to that file's `SECTION`. A new section is a file and a line
//! in `SECTIONS`. Ids are kept in `modules.json`, so one in use is never renamed.

use std::sync::{Mutex, PoisonError};

mod app_store;
mod apps;
mod consoles;
mod general;
mod linux;
mod media;
mod official;
mod pc;

#[derive(Debug, PartialEq, Eq)]
pub struct Mark {
    /// What `modules.json` keeps.
    pub id: &'static str,
    pub name: &'static str,
    /// Path data, artwork (`ART` and its name), or the id of an uploaded logo.
    pub path: &'static str,
}

/// What stands in a path's place for a logo of several colours, which is a picture, begins with this.
const ART: &str = "art:";

/// Nuvio's own logo: `ui/assets/nuvio`.
pub const NUVIO_ART: &str = "art:nuvio";
/// Emby's logo in its colours: `ui/assets/emby`.
pub const EMBY_ART: &str = "art:emby";

/// In a path's place: Silo's own artwork. Silo allows its logo only as supplied (<https://siloserver.org/brand#usage>),
/// so it is never filled in one colour, dimmed or covered as the paths are. `Logo` and the web configurator show the
/// files in `ui/assets/silo` instead, which are Silo's, byte for byte.
pub const SILO_ART: &str = "art:silo";

/// What the id of a logo the user uploaded begins with. The app keeps its picture; `Logo` and the web configurator find
/// it by the id, which stands in the path's place too.
pub const OWN: &str = "own:";

/// The section of the picker the uploaded ones are under.
pub fn own_section() -> &'static str {
    i18n::tr("Your own")
}

/// An uploaded logo as a mark. A mark lives as long as the program, so each is made only once.
pub fn own(id: &str, name: &str) -> &'static Mark {
    static MADE: Mutex<Vec<&'static Mark>> = Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(mark) = made.iter().find(|m| m.id == id && m.name == name) {
        return mark;
    }
    let keep = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
    let id = keep(id);
    let mark: &'static Mark = Box::leak(Box::new(Mark { id, name: keep(name), path: id }));
    made.push(mark);
    mark
}

/// Whether this is a brand's artwork, in a path's place.
pub fn is_art(path: &str) -> bool {
    path.starts_with(ART)
}

pub struct Section {
    pub name: &'static str,
    pub marks: &'static [Mark],
}

/// The picker's sections, in its order.
pub const SECTIONS: [Section; 5] = [general::SECTION, consoles::SECTION, pc::SECTION, linux::SECTION, media::SECTION];

impl Mark {
    /// Whether it is artwork, a brand's or the user's, rather than a path to fill.
    pub fn is_art(&self) -> bool {
        is_art(self.path) || self.path.starts_with(OWN)
    }

    /// The name in the current language: brands keep theirs.
    pub fn label(&self) -> &'static str {
        match self.name {
            "Generic" => i18n::tr("Generic"),
            "Controller" => i18n::tr("Controller"),
            "Music" => i18n::tr("Music"),
            name => name,
        }
    }
}

impl Section {
    pub fn label(&self) -> &'static str {
        match self.name {
            "General" => i18n::tr("General"),
            "Consoles" => i18n::tr("Consoles"),
            "PC and emulation" => i18n::tr("PC and emulation"),
            "Media" => i18n::tr("Media"),
            name => name,
        }
    }
}

pub use app_store::{app_store, logo_says_name, names as names_in_store, on_apple_tv};
pub use apps::{app, colour, names as app_names, App, ANY_APP};
pub use official::{is_png, sign, wordmark};
pub use consoles::{PLAYSTATION, XBOX};
pub use general::{CONTROLLER, TV};
pub use media::{EMBY, JELLYFIN, KODI, NUVIO, PLEX, SILO, STREMIO};

/// The mark for an input nothing else is known about.
pub const GENERIC: &Mark = &general::GENERIC;

pub fn all() -> impl Iterator<Item = &'static Mark> {
    SECTIONS.iter().flat_map(|s| s.marks)
}

pub fn by_id(id: &str) -> Option<&'static Mark> {
    all().find(|m| m.id == id)
}

/// A mark found from an input's name, for an input given none and with no driver to give one.
pub fn guess(name: &str) -> &'static Mark {
    const WORDS: [(&[&str], &Mark); 15] = [
        (&["silo"], &media::SILO),
        (&["plex"], &media::PLEX),
        (&["jellyfin"], &media::JELLYFIN),
        (&["emby"], &media::EMBY),
        (&["stremio"], &media::STREMIO),
        (&["nuvio"], &media::NUVIO),
        (&["playstation", "ps4", "ps5"], &consoles::PLAYSTATION),
        (&["xbox"], &consoles::XBOX),
        (&["shield", "nvidia"], &media::NVIDIA),
        (&["android", "google"], &media::ANDROID),
        (&["apple"], &media::APPLE),
        (&["bluetooth"], &general::BLUETOOTH),
        (&["heos", "music", "tuner", "phono", "cd", "listen"], &general::MUSIC),
        (&["game", "gaming"], &general::CONTROLLER),
        // An activity's name. A receiver's input that is only "TV" keeps the generic mark, which shows its name.
        (&["watch tv"], &general::TV),
    ];
    let name = name.to_lowercase();
    WORDS.iter().find(|(words, _)| words.iter().any(|w| name.contains(w))).map_or(GENERIC, |(_, mark)| mark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mark_has_its_own_id_a_name_and_a_path() {
        let ids: std::collections::BTreeSet<_> = all().map(|m| m.id).collect();
        assert_eq!(ids.len(), all().count(), "an id is used twice");
        assert!(all().all(|m| !m.name.is_empty() && (m.is_art() || m.path.starts_with(['M', 'm']))));
        assert!(all().all(|m| by_id(m.id) == Some(m)));
    }

    #[test]
    fn an_uploaded_logo_is_a_mark_made_once() {
        let logo = own("own:1", "My TV");
        assert_eq!((logo.id, logo.name, logo.path, logo.is_art(), logo.label()), ("own:1", "My TV", "own:1", true, "My TV"));
        assert!(std::ptr::eq(logo, own("own:1", "My TV")) && !std::ptr::eq(logo, own("own:1", "Our TV")));
        assert_eq!(by_id("own:1"), None, "only the settings say which there are");
    }

    #[test]
    fn a_name_finds_its_brand_or_else_the_generic_mark() {
        assert_eq!(guess("PLAYSTATION 5").id, "playstation");
        assert_eq!(guess("Nvidia Shield").id, "nvidia");
        assert_eq!(guess("Apple TV").id, "apple");
        assert_eq!(guess("Silo").id, "silo");
        assert_eq!([guess("Watch TV").id, guess("Play a game").id, guess("Listen to records").id], ["tv", "controller", "music"], "as activities are called");
        assert_eq!([guess("CBL/SAT"), guess("TV")], [GENERIC; 2]);
    }
}
