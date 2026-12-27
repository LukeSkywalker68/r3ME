//! The devices with Silo open: those the server lists, which are on the remote's profile, and the TVs at home, whatever
//! profile they are on. Which one the remote is about, and what it plays.

use crate::lan::AtHome;
use crate::wire::{Device, Snapshot};
use std::net::IpAddr;
use std::time::Instant;

/// What the server lists.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub snapshot: Snapshot,
    /// When the server's answer came: the positions in it are from then.
    pub at: Instant,
}

/// Every device there is.
#[derive(Clone)]
pub struct Roster {
    /// The server's answer, with the TVs at home among its devices.
    pub snapshot: Snapshot,
    pub at: Instant,
    home: Vec<AtHome>,
}

fn alike(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

impl Device {
    pub fn is_tv(&self) -> bool {
        self.home.is_some() || matches!(self.platform.as_str(), "tvos" | "android_tv" | "roku")
    }

    pub fn plays(&self) -> bool {
        !self.session_id.is_empty()
    }

    /// The server knows it, and passes on what it is told.
    pub fn is_listed(&self) -> bool {
        !self.id.is_empty()
    }

    fn is_called(&self, name: &str) -> bool {
        alike(&self.name, name)
    }

    /// What it plays, in the words of the TV itself, which come as it happens: the server hears of it seconds later.
    fn hear(&mut self, tv: &AtHome) {
        self.home = Some(tv.tv.at);
        let playing = tv.playing.as_ref().map(|p| &p.state);
        // One that names no session although it plays goes by its title.
        let session = playing.and_then(|s| s.session_id.clone().or_else(|| s.content_id.clone().filter(|_| !s.is_loading))).unwrap_or_default();
        if session != self.session_id {
            // The server's word is about something else: the file and the tracks are not known.
            *self = Self { id: std::mem::take(&mut self.id), name: std::mem::take(&mut self.name), platform: std::mem::take(&mut self.platform), home: self.home, session_id: session, ..Self::default() };
        }
        if let Some(state) = playing {
            (self.content_id, self.position, self.paused) = (state.content_id.clone().unwrap_or_default(), state.current_time, !state.is_playing);
        }
    }
}

/// Which device the remote is for: the one named in its setup, or else the one the input on now is about, or else the one
/// it was last used with, before others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub set: Option<String>,
    /// The box that the input on now has the buttons of, or is called after.
    pub watched: Option<Spot>,
    pub last: Option<String>,
    /// Where Silo was last open at home.
    pub seen: Option<Spot>,
}

/// A TV, or the box at it, by where it is and by its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub address: String,
    pub name: String,
}

impl Spot {
    pub fn of(tv: &AtHome) -> Self {
        Self { address: tv.tv.at.ip().to_string(), name: tv.tv.name.clone() }
    }

    /// Whether Silo on this device is Silo on that box. Where both are known by number, that decides; else the names do,
    /// which hardly are the same: "SHIELD" and "Nvidia Shield".
    pub fn is(&self, device: &Device) -> bool {
        match (device.home, self.address.parse::<IpAddr>()) {
            (Some(at), Ok(own)) => at.ip() == own,
            _ => share_a_word(&self.name, &device.name),
        }
    }

    /// As it is kept: the address first, which has no space in it.
    pub fn read(text: &str) -> Option<Self> {
        text.split_once(' ').map(|(address, name)| Self { address: address.into(), name: name.into() })
    }

    pub fn write(&self) -> String {
        format!("{} {}", self.address, self.name)
    }
}

/// That something is a TV tells nothing, so words of one or two letters do not count.
pub fn share_a_word(a: &str, b: &str) -> bool {
    let words = |t: &str| t.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 2).map(str::to_string).collect::<Vec<_>>();
    let b = words(b);
    words(a).iter().any(|w| b.contains(w))
}

impl Roster {
    /// The server's list with the TVs at home in it: one that is in both is one device. `None` while nothing is known
    /// of either.
    pub fn of(listed: Option<Listed>, home: Vec<AtHome>) -> Option<Self> {
        if listed.is_none() && home.is_empty() {
            return None;
        }
        let Listed { mut snapshot, at } = listed.unwrap_or_else(|| Listed { snapshot: Snapshot::default(), at: Instant::now() });
        let me = snapshot.self_id.clone();
        let mut hear = |tv: &AtHome, by_name: bool| {
            let session = tv.playing.as_ref().and_then(|p| p.state.session_id.as_deref()).unwrap_or_default();
            let is_it = |d: &&mut Device| d.home.is_none() && d.id != me && if by_name { d.is_tv() && d.is_called(&tv.tv.name) } else { d.plays() && d.session_id == session };
            snapshot.devices.iter_mut().find(is_it).map(|d| d.hear(tv)).is_some()
        };
        // What it plays tells two of one name apart.
        let others: Vec<&AtHome> = home.iter().filter(|tv| !hear(tv, false)).collect();
        let unlisted: Vec<&AtHome> = others.into_iter().filter(|tv| !hear(tv, true)).collect();
        for tv in unlisted {
            let mut device = Device { name: tv.tv.name.clone(), ..Default::default() };
            device.hear(tv);
            snapshot.devices.push(device);
        }
        Some(Self { snapshot, at, home })
    }

    /// The TV itself, when it can be reached at home.
    pub fn at_home(&self, device: &Device) -> Option<&AtHome> {
        self.home.iter().find(|tv| Some(tv.tv.at) == device.home)
    }

    /// The only TV at home with Silo open.
    pub fn only_home(&self) -> Option<&AtHome> {
        if let [tv] = &self.home[..] { Some(tv) } else { None }
    }

    /// Every device but this remote.
    pub fn others(&self) -> impl Iterator<Item = &Device> {
        self.snapshot.devices.iter().filter(|d| !d.is_listed() || d.id != self.snapshot.self_id)
    }

    /// Those at home first: a TV that is only on the server's list may be in another house.
    fn nearest(&self) -> impl Iterator<Item = &Device> {
        self.others().filter(|d| d.home.is_some()).chain(self.others().filter(|d| d.home.is_none()))
    }

    /// What Now Playing follows.
    pub fn playing(&self, choice: &Choice) -> Option<&Device> {
        let playing = || self.nearest().filter(|d| d.plays());
        if let Some(name) = &choice.set {
            return playing().find(|d| d.is_called(name));
        }
        let watched = choice.watched.as_ref().and_then(|on| playing().find(|d| d.is_tv() && on.is(d)));
        let last = || choice.last.as_deref().and_then(|name| playing().find(|d| d.is_called(name)));
        watched.or_else(last).or_else(|| playing().find(|d| d.is_tv())).or_else(|| playing().next())
    }

    /// Where a title picked on the remote goes. A phone only when the setup names it: it asks whoever holds it first.
    /// With an input on that is about one box, no other TV will do: it may be in another room.
    pub fn target(&self, choice: &Choice) -> Option<&Device> {
        if let Some(name) = &choice.set {
            return self.others().find(|d| d.is_called(name));
        }
        let tvs = || self.nearest().filter(|d| d.is_tv());
        if let Some(on) = &choice.watched {
            return tvs().find(|d| on.is(d));
        }
        let last = choice.last.as_deref().and_then(|name| tvs().find(|d| d.is_called(name)));
        let seen = || choice.seen.as_ref().and_then(|seen| tvs().find(|d| seen.is(d)));
        tvs().find(|d| d.plays()).filter(|_| last.is_none()).or(last).or_else(seen).or_else(|| tvs().next())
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
        Roster::of(Some(Listed { snapshot: Snapshot { self_id: "me".into(), devices: [vec![me], devices].concat(), ..Default::default() }, at: Instant::now() }), vec![]).unwrap()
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
    fn a_box_and_the_tv_on_it_are_told_by_their_address_or_else_by_a_word() {
        for (a, b, same) in [("Nvidia Shield", "SHIELD", true), ("Apple TV", "Living room Apple TV", true), ("Android TV", "BRAVIA 4K VH22", false), ("Apple TV", "Android TV", false), ("", "", false)] {
            assert_eq!(share_a_word(a, b), same, "{a} and {b}");
        }
        let at = |address: &str| Spot { address: address.into(), name: "Nvidia Shield".into() };
        let tv = |name: &str| Device { home: Some(([192, 168, 1, 28], 44673).into()), ..device(name, "", false) };
        assert!(at("192.168.1.28").is(&tv("Living room")) && !at("192.168.1.29").is(&tv("SHIELD")));
        assert!(at("shield.local").is(&tv("SHIELD")) && at("192.168.1.28").is(&device("SHIELD", "android_tv", false)), "with a name for the address, or none");
        assert_eq!(Spot::read(&Spot { address: "192.168.1.28".into(), name: "Living room TV".into() }.write()).unwrap().name, "Living room TV");
    }

    #[test]
    fn the_tv_of_the_input_on_now_is_the_only_one_a_title_goes_to() {
        let r = roster(vec![device("Bedroom", "tvos", true), device("SHIELD", "android_tv", false)]);
        let on = |name: &str| Choice { watched: Some(Spot { address: "192.168.1.28".into(), name: name.into() }), last: Some("Bedroom".into()), ..Default::default() };
        assert_eq!(name(r.target(&on("Nvidia Shield"))), Some("SHIELD"));
        assert_eq!((name(r.target(&on("Apple TV"))), name(r.playing(&on("Apple TV")))), (None, Some("Bedroom")), "it may be told to open Silo, and what plays elsewhere is still shown");
        let seen = Choice { seen: Some(Spot { address: String::new(), name: "SHIELD".into() }), ..Default::default() };
        let idle = roster(vec![device("Bedroom", "tvos", false), device("SHIELD", "android_tv", false)]);
        assert_eq!(name(idle.target(&seen)), Some("SHIELD"));
    }

    #[test]
    fn a_device_named_in_the_setup_is_the_only_one() {
        let r = roster(vec![device("Phone", "ios", false), device("Bedroom", "tvos", true)]);
        let phone = Choice { set: Some("phone".into()), last: Some("Bedroom".into()), ..Default::default() };
        assert_eq!((name(r.playing(&phone)), name(r.target(&phone))), (None, Some("Phone")));
        assert_eq!(name(r.target(&Choice { set: Some("Attic".into()), ..Default::default() })), None);
    }

    /// A TV at home by this name, playing this session.
    #[cfg(feature = "testing")]
    async fn at_home(name: &str, plays: Option<(&str, &str)>) -> AtHome {
        use crate::lan::link::{connect, Who};
        let tv = crate::lan::testing::FakeTv::start(name, "home").await;
        if let Some((session, content)) = plays {
            tv.play(session, content, 60.0);
        }
        let tv = connect(tv.whereabouts(), &Who { identity: "home".into(), ..Default::default() }).await.unwrap();
        let playing = tv.state().borrow().clone().filter(|p| p.state.content_id.is_some());
        AtHome { tv, playing }
    }

    #[cfg(feature = "testing")]
    #[tokio::test]
    async fn a_tv_at_home_is_there_whether_or_not_the_server_lists_it() {
        assert!(Roster::of(None, vec![]).is_none());
        let shield = at_home("SHIELD", Some(("s1", "film-1"))).await;
        let alone = Roster::of(None, vec![shield.clone()]).unwrap();
        let playing = alone.playing(&Choice::default()).unwrap();
        assert_eq!((playing.name.as_str(), playing.content_id.as_str(), playing.is_tv(), playing.is_listed()), ("SHIELD", "film-1", true, false));
        assert!(alone.at_home(playing).is_some() && alone.only_home().is_some());

        let listed = |devices| Some(Listed { snapshot: Snapshot { devices, ..Default::default() }, at: Instant::now() });
        let idle = Device { file_id: "11".into(), ..device("Shield", "android_tv", false) };
        let both = Roster::of(listed(vec![idle, device("Phone", "ios", true)]), vec![shield.clone()]).unwrap();
        assert_eq!(both.others().count(), 2, "it is one device");
        let tv = both.target(&Choice::default()).unwrap();
        assert_eq!((tv.id.as_str(), tv.session_id.as_str(), tv.file_id.as_str()), ("Shield", "s1", ""), "the TV's own word is newer, and the file is the old title's");

        let same = Device { session_id: "s1".into(), file_id: "11".into(), ..device("Shield", "android_tv", true) };
        let other = Device { session_id: "s2".into(), ..device("SHIELD", "android_tv", true) };
        let two = Roster::of(listed(vec![other, same]), vec![shield]).unwrap();
        let homes: Vec<_> = two.others().map(|d| (d.session_id.as_str(), d.home.is_some(), d.file_id.as_str())).collect();
        assert_eq!(homes, [("s2", false, ""), ("s1", true, "11")], "of two by one name it is the one that plays the same");

        let elsewhere = Roster::of(listed(vec![device("Attic", "tvos", true)]), vec![at_home("SHIELD", None).await]).unwrap();
        assert_eq!((name(elsewhere.target(&Choice::default())), name(elsewhere.playing(&Choice::default()))), (Some("Attic"), Some("Attic")), "one that plays is the one in use");
        let idle = Roster::of(listed(vec![device("Attic", "tvos", false)]), vec![at_home("SHIELD", None).await]).unwrap();
        assert_eq!(name(idle.target(&Choice::default())), Some("SHIELD"), "else the one at home");

        let stopped = Roster::of(listed(vec![device("SHIELD", "android_tv", true)]), vec![at_home("SHIELD", None).await]).unwrap();
        assert!(stopped.playing(&Choice::default()).is_none(), "the server has not heard yet");
    }

    #[test]
    fn the_remote_itself_is_never_a_choice() {
        assert_eq!(name(roster(vec![]).target(&Choice { set: Some("me".into()), ..Default::default() })), None);
    }
}
