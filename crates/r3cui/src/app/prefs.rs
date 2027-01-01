//! What the user switches on the remote itself and r3cui keeps: `prefs.json` beside `modules.json`, in the one
//! place the remote lets r3cui write. `settings.json` comes with the archive and is never written; it only says
//! what a switch is before the user has touched it.

use crate::{AppsLook, HomeLook, NowLook, OpensOn};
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

/// How the pinned apps look: `AppsLook` in the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Apps {
    #[default]
    Icons,
    Wide,
    Pairs,
}

impl From<Apps> for AppsLook {
    fn from(apps: Apps) -> Self {
        match apps {
            Apps::Icons => Self::Icons,
            Apps::Wide => Self::Wide,
            Apps::Pairs => Self::Pairs,
        }
    }
}

impl From<AppsLook> for Apps {
    fn from(apps: AppsLook) -> Self {
        match apps {
            AppsLook::Icons => Self::Icons,
            AppsLook::Wide => Self::Wide,
            AppsLook::Pairs => Self::Pairs,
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
    #[serde(default)]
    pub apps: Apps,
    /// The keyboard opens by itself when the TV asks for text.
    #[serde(default = "yes")]
    pub types_itself: bool,
    /// What was searched for with it is kept, to be offered again.
    #[serde(default = "yes")]
    pub searches: bool,
    /// The touch strip goes forward and back in what plays, and not the volume.
    #[serde(default)]
    pub strip_seeks: bool,
    /// How sensitive it is: low, normal or high (0, 1, 2).
    #[serde(default = "normal")]
    pub strip_speed: u8,
    /// On the charger the dark screen lights up for a moment when something new plays.
    #[serde(default = "yes")]
    pub glances: bool,
}

fn yes() -> bool {
    true
}

fn normal() -> u8 {
    1
}

impl Prefs {
    /// As r3cui comes: silent, with haptics, unless `settings.json` says otherwise.
    pub(crate) fn first(settings: &Settings) -> Self {
        Self { sound: settings.sound_enabled.unwrap_or(false), haptics: settings.haptics_enabled.unwrap_or(true), look: Look::default(), home: Home::default(), opens: Opens::default(), apps: Apps::default(), types_itself: true, searches: true, strip_seeks: false, strip_speed: normal(), glances: true }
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

    /// Puts the switches on the screen, and has the sounds follow.
    pub(crate) fn show(self, app: &crate::AppWindow) {
        use slint::ComponentHandle;
        let g = app.global::<crate::Prefs>();
        crate::hardware::feedback::set_user(self.sound, self.haptics);
        g.set_sound_on(self.sound);
        g.set_haptics_on(self.haptics);
        g.set_look(self.look.into());
        g.set_home(self.home.into());
        g.set_opens(self.opens.into());
        g.set_apps(self.apps.into());
        g.set_types_itself(self.types_itself);
        g.set_keeps_searches(self.searches);
        g.set_strip_seeks(self.strip_seeks);
        crate::input::slider::set_seeks(self.strip_seeks);
        g.set_strip_speed(self.strip_speed.into());
        crate::input::slider::set_speed(self.strip_speed);
        g.set_glances(self.glances);
        crate::view::idle::set_glances(self.glances);
    }

    /// As they are on the screen.
    pub(crate) fn shown(app: &crate::AppWindow) -> Self {
        use slint::ComponentHandle;
        let g = app.global::<crate::Prefs>();
        Self { sound: g.get_sound_on(), haptics: g.get_haptics_on(), look: g.get_look().into(), home: g.get_home().into(), opens: g.get_opens().into(), apps: g.get_apps().into(), types_itself: g.get_types_itself(), searches: g.get_keeps_searches(), strip_seeks: g.get_strip_seeks(), strip_speed: g.get_strip_speed() as u8, glances: g.get_glances() }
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
        assert_eq!(first, Prefs { sound: false, haptics: true, look: Look::Edge, home: Home::Tiles, opens: Opens::HomeScreen, apps: Apps::Icons, types_itself: true, searches: true, strip_seeks: false, strip_speed: 1, glances: true });
        assert_eq!(Prefs::load(&dir, first), first, "nothing saved yet");
        let left = Prefs { sound: true, haptics: false, look: Look::Whole, home: Home::Cards, opens: Opens::NowPlaying, apps: Apps::Wide, types_itself: false, searches: false, strip_seeks: true, strip_speed: 2, glances: false };
        left.save(&dir).unwrap();
        assert_eq!(Prefs::load(&dir, first), left);
        std::fs::write(dir.join(FILE), r#"{"sound":true,"haptics":false}"#).unwrap();
        assert_eq!(Prefs::load(&dir, first), Prefs { look: Look::Edge, home: Home::Tiles, opens: Opens::HomeScreen, apps: Apps::Icons, types_itself: true, searches: true, strip_seeks: false, strip_speed: 1, glances: true, ..left }, "from before there was a look to choose");
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert_eq!(Prefs::load(&dir, first), first, "a broken file is passed over");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
