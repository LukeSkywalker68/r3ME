//! The devices signed in to the profile with Silo open: which one the remote is about, and what it plays.

use crate::wire::{Device, Snapshot};
use std::time::Instant;

#[derive(Debug, Clone, PartialEq)]
pub struct Roster {
    pub snapshot: Snapshot,
    /// When the server's answer came: the positions in it are from then.
    pub at: Instant,
}

impl Device {
    pub fn is_tv(&self) -> bool {
        matches!(self.platform.as_str(), "tvos" | "android_tv" | "roku")
    }

    pub fn plays(&self) -> bool {
        !self.session_id.is_empty()
    }

    fn is_called(&self, name: &str) -> bool {
        self.name.trim().eq_ignore_ascii_case(name.trim())
    }
}

/// Which device the remote is for: the one named in its setup, or else the one it was last used with, before others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub set: Option<String>,
    pub last: Option<String>,
}

impl Roster {
    /// Every device but this remote.
    pub fn others(&self) -> impl Iterator<Item = &Device> {
        self.snapshot.devices.iter().filter(|d| d.id != self.snapshot.self_id)
    }

    /// What Now Playing follows.
    pub fn playing(&self, choice: &Choice) -> Option<&Device> {
        let playing = || self.others().filter(|d| d.plays());
        if let Some(name) = &choice.set {
            return playing().find(|d| d.is_called(name));
        }
        let last = choice.last.as_deref().and_then(|name| playing().find(|d| d.is_called(name)));
        last.or_else(|| playing().find(|d| d.is_tv())).or_else(|| playing().next())
    }

    /// Where a title picked on the remote goes. A phone only when the setup names it: it asks whoever holds it first.
    pub fn target(&self, choice: &Choice) -> Option<&Device> {
        if let Some(name) = &choice.set {
            return self.others().find(|d| d.is_called(name));
        }
        let tvs = || self.others().filter(|d| d.is_tv());
        let last = choice.last.as_deref().and_then(|name| tvs().find(|d| d.is_called(name)));
        tvs().find(|d| d.plays()).filter(|_| last.is_none()).or(last).or_else(|| tvs().next())
    }

    pub fn device(&self, id: &str) -> Option<&Device> {
        self.snapshot.devices.iter().find(|d| d.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, platform: &str, plays: bool) -> Device {
        Device { id: name.into(), name: name.into(), platform: platform.into(), session_id: if plays { "s".into() } else { String::new() }, ..Default::default() }
    }

    fn roster(devices: Vec<Device>) -> Roster {
        let me = device("me", "android", false);
        Roster { snapshot: Snapshot { self_id: "me".into(), devices: [vec![me], devices].concat(), ..Default::default() }, at: Instant::now() }
    }

    fn name(d: Option<&Device>) -> Option<&str> {
        d.map(|d| d.name.as_str())
    }

    #[test]
    fn a_tv_comes_before_a_phone_and_the_last_one_used_before_another() {
        let r = roster(vec![device("Phone", "ios", true), device("Bedroom", "tvos", true), device("Living room", "android_tv", false)]);
        let auto = Choice::default();
        assert_eq!((name(r.playing(&auto)), name(r.target(&auto))), (Some("Bedroom"), Some("Bedroom")));
        let last = Choice { last: Some("Living room".into()), ..Default::default() };
        assert_eq!((name(r.playing(&last)), name(r.target(&last))), (Some("Bedroom"), Some("Living room")));
        assert_eq!(name(roster(vec![device("Phone", "ios", true)]).playing(&auto)), Some("Phone"));
        assert_eq!(name(roster(vec![device("Phone", "ios", false)]).target(&auto)), None, "a phone is not picked by itself");
    }

    #[test]
    fn a_device_named_in_the_setup_is_the_only_one() {
        let r = roster(vec![device("Phone", "ios", false), device("Bedroom", "tvos", true)]);
        let phone = Choice { set: Some("phone".into()), last: Some("Bedroom".into()) };
        assert_eq!((name(r.playing(&phone)), name(r.target(&phone))), (None, Some("Phone")));
        assert_eq!(name(r.target(&Choice { set: Some("Attic".into()), ..Default::default() })), None);
    }

    #[test]
    fn the_remote_itself_is_never_a_choice() {
        assert_eq!(name(roster(vec![]).target(&Choice { set: Some("me".into()), ..Default::default() })), None);
    }
}
