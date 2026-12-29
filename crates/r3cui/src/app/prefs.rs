//! What the user switches on the remote itself and r3cui keeps: `prefs.json` beside `modules.json`, in the one
//! place the remote lets r3cui write. `settings.json` comes with the archive and is never written; it only says
//! what a switch is before the user has touched it.

use crate::{HomeLook, NowLook, OpensOn};
use crate::app::settings::Settings;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(crate) const FILE: &str = "prefs.json";

/// How Now Playing looks: `NowLook` in the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Look {
    #[default]
    Edge,
    Whole,
    Picture,
}

impl From<Look> for NowLook {
    fn from(look: Look) -> Self {
        match look {
            Look::Edge => Self::Edge,
            Look::Whole => Self::Whole,
            Look::Picture => Self::Picture,
        }
    }
}

impl From<NowLook> for Look {
    fn from(look: NowLook) -> Self {
        match look {
            NowLook::Edge => Self::Edge,
            NowLook::Whole => Self::Whole,
            NowLook::Picture => Self::Picture,
        }
    }
}

/// What holding Home opens: `HomeLook` in the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Home {
    #[default]
    Tiles,
    Cards,
}

impl From<Home> for HomeLook {
    fn from(home: Home) -> Self {
        match home {
            Home::Tiles => Self::Tiles,
            Home::Cards => Self::Cards,
        }
    }
}

impl From<HomeLook> for Home {
    fn from(home: HomeLook) -> Self {
        match home {
            HomeLook::Tiles => Self::Tiles,
            HomeLook::Cards => Self::Cards,
        }
    }
}

/// What the remote shows as it lights up: `OpensOn` in the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Opens {
    #[default]
    HomeScreen,
    NowPlaying,
}

impl From<Opens> for OpensOn {
    fn from(opens: Opens) -> Self {
        match opens {
            Opens::HomeScreen => Self::HomeScreen,
            Opens::NowPlaying => Self::NowPlaying,
        }
    }
}

impl From<OpensOn> for Opens {
    fn from(opens: OpensOn) -> Self {
        match opens {
            OpensOn::HomeScreen => Self::HomeScreen,
            OpensOn::NowPlaying => Self::NowPlaying,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Prefs {
    /// Cue sounds.
    pub sound: bool,
    pub haptics: bool,
    /// Not in a file from before there was a choice.
    #[serde(default)]
    pub look: Look,
    #[serde(default)]
    pub home: Home,
    #[serde(default)]
    pub opens: Opens,
}

impl Prefs {
    /// As r3cui comes: silent, with haptics, unless `settings.json` says otherwise.
    pub(crate) fn first(settings: &Settings) -> Self {
        Self { sound: settings.sound_enabled.unwrap_or(false), haptics: settings.haptics_enabled.unwrap_or(true), look: Look::default(), home: Home::default(), opens: Opens::default() }
    }

    /// What was saved in `dir`, or else `first`. A file that does not parse is said so and passed over.
    pub(crate) fn load(dir: &Path, first: Self) -> Self {
        let path = dir.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!("{}: {e}", path.display());
                first
            }),
            Err(_) => first,
        }
    }

    /// Written beside and renamed over, so a power loss leaves the old file or the new one.
    pub(crate) fn save(self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{FILE}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec(&self)?)?;
        std::fs::rename(tmp, dir.join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_come_silent_with_haptics_and_stay_as_they_were_left() {
        let dir = std::env::temp_dir().join(format!("r3cui-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = Prefs::first(&Settings::default());
        assert_eq!(first, Prefs { sound: false, haptics: true, look: Look::Edge, home: Home::Tiles, opens: Opens::HomeScreen });
        assert_eq!(Prefs::load(&dir, first), first, "nothing saved yet");
        let left = Prefs { sound: true, haptics: false, look: Look::Whole, home: Home::Cards, opens: Opens::NowPlaying };
        left.save(&dir).unwrap();
        assert_eq!(Prefs::load(&dir, first), left);
        std::fs::write(dir.join(FILE), r#"{"sound":true,"haptics":false}"#).unwrap();
        assert_eq!(Prefs::load(&dir, first), Prefs { look: Look::Edge, home: Home::Tiles, opens: Opens::HomeScreen, ..left }, "from before there was a look to choose");
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert_eq!(Prefs::load(&dir, first), first, "a broken file is passed over");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
