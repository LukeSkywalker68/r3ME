//! The devices with Silo open: those the server lists, which are on the remote's profile, and the TVs at home, whatever
//! profile they are on. Which one the remote is about, what it plays, and whose playback that is.

use crate::lan::AtHome;
use crate::wire::{Device, LiveViewer, Snapshot, Whose};
use r3cui_sdk::spot::Spot;
use std::collections::HashMap;
use std::time::Instant;

/// Whose playback the TVs at home show, by its session, as far as the server has told.
pub type Known = HashMap<String, Whose>;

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
    /// The profile the remote is on.
    me: Whose,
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

    /// Where it is, as far as known: the server does not say it.
    pub fn spot(&self) -> Spot {
        Spot::new(self.home.map(|at| at.ip().to_string()).unwrap_or_default(), &self.name)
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
/// it was last used with, before others. And whom it is for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub set: Option<String>,
    /// The box that the input on now has the buttons of, or is called after.
    pub watched: Option<Spot>,
    /// That has Silo in front, so it is what is looked at, whichever device titles go to.
    pub in_front: bool,
    pub last: Option<String>,
    /// Where Silo was last open at home.
    pub seen: Option<Spot>,
    /// Whose playback is wanted, by the profile's name. `None` is the remote's own profile, and whoever is at the TV.
    pub viewer: Option<String>,
    /// What was started from here, by the device and the title: that is wanted on whatever profile it plays.
    pub started: Option<(String, String)>,
}

/// Where a TV at home is.
pub fn spot_of(tv: &AtHome) -> Spot {
    Spot::new(tv.tv.at.ip().to_string(), &tv.tv.name)
}

impl Roster {
    /// The server's list, which is for the profile `own`, with the TVs at home in it: one that is in both is one device.
    /// `None` while nothing is known of either.
    pub fn of(listed: Option<Listed>, home: Vec<AtHome>, own: Whose, known: &Known) -> Option<Self> {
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
        for device in &mut snapshot.devices {
            // The server lists those on the remote's profile. A TV may play for another one all the same, that lent it.
            let listed = if device.is_listed() { own.clone() } else { Whose::Unknown };
            device.whose = known.get(&device.session_id).cloned().unwrap_or(listed);
        }
        Some(Self { snapshot, at, home, me: own })
    }

    /// Whether a TV with Silo open says that it plays nothing. It says so too while it shows a live channel. `None` while no TV
    /// is known.
    pub fn has_quiet_tv(&self) -> Option<bool> {
        self.others().filter(|d| d.is_tv()).map(|d| !d.plays()).reduce(|a, b| a || b)
    }

    /// Puts the live channels on the TVs that show them, as far as that can be told: the server names the kind of a TV and who
    /// watches, and not which one it is. So where either could be another one, nothing is said.
    pub fn tune_in(&mut self, viewers: &[LiveViewer]) {
        // One on the server's list is on the remote's profile, and its kind is known. Of any other neither is.
        let listed = |d: &Device, v: &LiveViewer, me: &Whose| d.is_listed() && d.platform == v.platform() && matches!(me, Whose::Of(id, _) if *id == v.profile_id);
        let unlisted = |d: &Device, v: &LiveViewer, _: &Whose| !d.is_listed() && matches!(v.platform().as_str(), "tvos" | "android_tv" | "roku");
        let mut left: Vec<&LiveViewer> = viewers.iter().collect();
        for fits in [&listed as &dyn Fn(&Device, &LiveViewer, &Whose) -> bool, &unlisted] {
            let (own, me) = (self.snapshot.self_id.clone(), self.me.clone());
            let mut quiet: Vec<&mut Device> = self.snapshot.devices.iter_mut().filter(|d| (!d.is_listed() || d.id != own) && d.is_tv() && !d.plays()).collect();
            let one = |mut all: Vec<usize>| all.pop().filter(|_| all.is_empty());
            let pairs: Vec<(usize, usize)> = (0..quiet.len())
                .filter_map(|d| {
                    let v = one((0..left.len()).filter(|v| fits(quiet[d], left[*v], &me)).collect())?;
                    one((0..quiet.len()).filter(|d| fits(quiet[*d], left[v], &me)).collect()).map(|d| (d, v))
                })
                .collect();
            for (d, v) in &pairs {
                let (device, v) = (&mut *quiet[*d], left[*v]);
                (device.session_id, device.content_id, device.paused) = (v.session_id.clone(), v.channel_id.clone(), v.paused);
                device.whose = Whose::Of(v.profile_id.clone(), v.profile_name.clone());
                device.live = Some(v.clone());
            }
            // Who may be in front of one of those is in front of none of the others.
            left = left.iter().enumerate().filter(|(_, v)| !quiet.iter().any(|d| d.live.as_ref() == Some(v) || fits(d, v, &me))).map(|(_, v)| *v).collect();
        }
    }

    /// Whether it is the playback of the profile wanted: named in the setup, or else the remote's own.
    pub fn is_ours(&self, device: &Device, choice: &Choice) -> bool {
        let started = choice.started.as_ref().is_some_and(|(on, title)| device.is_called(on) && device.content_id == *title);
        started || match (&choice.viewer, &device.whose) {
            (Some(name), Whose::Of(_, whose)) => alike(name, whose),
            (None, whose @ Whose::Of(..)) => *whose == self.me,
            _ => false,
        }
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
        let ours = |d: &&Device| self.is_ours(d, choice);
        // Where somebody is named it is theirs, or may be: the server does not tell everybody.
        let wanted = |d: &&Device| d.plays() && (choice.viewer.is_none() || ours(d) || d.whose == Whose::Unknown);
        let playing = || self.nearest().filter(wanted);
        if let Some(on) = choice.watched.as_ref().filter(|_| choice.in_front || choice.set.is_none()) {
            let there = playing().filter(|d| d.is_tv() && on.is(&d.spot())).min_by_key(|d| !ours(d));
            if there.is_some() {
                return there;
            }
        }
        if let Some(name) = &choice.set {
            return playing().filter(|d| d.is_called(name)).min_by_key(|d| !ours(d));
        }
        let order = |d: &&Device| (!choice.last.as_deref().is_some_and(|name| d.is_called(name)), !d.is_tv());
        let own = playing().filter(ours).min_by_key(order);
        // Where it is about no TV in particular, anybody's at home is better than nothing.
        own.or_else(|| playing().filter(|_| choice.watched.is_none()).min_by_key(order))
    }

    /// Where a title picked on the remote goes. A phone only when the setup names it: it asks whoever holds it first.
    /// With an input on that is about one box, no other TV will do: it may be in another room.
    pub fn target(&self, choice: &Choice) -> Option<&Device> {
        if let Some(name) = &choice.set {
            return self.others().find(|d| d.is_called(name));
        }
        let tvs = || self.nearest().filter(|d| d.is_tv());
        if let Some(on) = &choice.watched {
            return tvs().find(|d| on.is(&d.spot()));
        }
        let last = choice.last.as_deref().and_then(|name| tvs().find(|d| d.is_called(name)));
        let seen = || choice.seen.as_ref().and_then(|seen| tvs().find(|d| seen.is(&d.spot())));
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

    fn ann() -> Whose {
        Whose::Of("p1".into(), "Ann".into())
    }

    fn of(listed: Option<Listed>, home: Vec<AtHome>) -> Option<Roster> {
        Roster::of(listed, home, ann(), &Known::new())
    }

    fn roster(devices: Vec<Device>) -> Roster {
        let me = device("me", "android", false);
        of(Some(Listed { snapshot: Snapshot { self_id: "me".into(), devices: [vec![me], devices].concat(), ..Default::default() }, at: Instant::now() }), vec![]).unwrap()
    }

    fn name(d: Option<&Device>) -> Option<&str> {
        d.map(|d| d.name.as_str())
    }

    #[test]
    fn a_live_channel_is_put_on_the_tv_it_is_watched_on_or_on_none() {
        let by = |session: &str, on: &str, profile: &str| LiveViewer { session_id: session.into(), channel_id: "c1".into(), profile_id: profile.into(), profile_name: profile.into(), device_platform: on.into(), ..Default::default() };
        let viewer = |session: &str, on: &str| by(session, on, "p1");
        let shows = |devices: Vec<Device>, viewers: &[LiveViewer]| {
            let mut roster = roster(devices);
            roster.tune_in(viewers);
            let shown: Vec<(String, String)> = roster.others().filter(|d| d.live.is_some()).map(|d| (d.name.clone(), d.session_id.clone())).collect();
            shown
        };
        let on = |name: &str, session: &str| (name.to_string(), session.to_string());
        let (den, attic) = (|| device("Den", "tvos", false), || device("Attic", "android_tv", false));
        // One the server does not list is only known to be a TV.
        let unlisted = |name: &str| Device { home: Some("192.168.1.9:4000".parse().unwrap()), id: String::new(), ..device(name, "", false) };
        assert_eq!(shows(vec![den(), attic()], &[viewer("s1", "tvOS")]), [on("Den", "s1")]);
        assert_eq!(shows(vec![den(), attic()], &[viewer("s1", "tvOS"), viewer("s2", "android-tv")]), [on("Den", "s1"), on("Attic", "s2")]);
        assert_eq!(shows(vec![unlisted("Hall")], &[by("s1", "tvOS", "p2")]), [on("Hall", "s1")]);
        assert_eq!(shows(vec![den(), unlisted("Hall")], &[viewer("s1", "tvOS")]), [on("Den", "s1")]);
        assert_eq!(shows(vec![den(), unlisted("Hall")], &[viewer("s1", "tvOS"), by("s2", "tvOS", "p2")]), [on("Den", "s1"), on("Hall", "s2")]);
        // A phone's or a browser's is on no TV, nor is one on a TV that plays a title.
        for (devices, session) in [(vec![den()], viewer("s1", "iOS")), (vec![unlisted("Hall")], viewer("s1", "iOS")), (vec![unlisted("Hall")], viewer("s1", "web")), (vec![den()], viewer("s1", "")), (vec![device("Den", "tvos", true)], viewer("s1", "tvOS")), (vec![device("Phone", "ios", false)], viewer("s1", "iOS"))] {
            assert_eq!(shows(devices, std::slice::from_ref(&session)), [], "{session:?}");
        }
        // Which of two it is cannot be told, nor whose of two; and somebody else's is not on a TV of the remote's profile.
        assert_eq!(shows(vec![den(), device("Hall", "tvos", false)], &[viewer("s1", "tvOS")]), []);
        assert_eq!(shows(vec![den(), device("Hall", "tvos", false), unlisted("Loft")], &[viewer("s1", "tvOS")]), []);
        assert_eq!(shows(vec![den()], &[viewer("s1", "tvOS"), viewer("s2", "tvOS")]), []);
        assert_eq!(shows(vec![unlisted("Hall")], &[by("s1", "tvOS", "p2"), viewer("s2", "tvOS")]), []);
        assert_eq!(shows(vec![den()], &[by("s1", "tvOS", "p2")]), []);
        assert_eq!(shows(vec![den()], &[by("s1", "tvOS", "p2"), viewer("s2", "tvOS")]), [on("Den", "s2")]);
        assert_eq!((roster(vec![]).has_quiet_tv(), roster(vec![den()]).has_quiet_tv(), roster(vec![device("Den", "tvos", true)]).has_quiet_tv()), (None, Some(true), Some(false)));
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
    fn a_tv_at_home_is_known_by_its_address_and_one_the_server_lists_by_its_name() {
        let tv = Device { home: Some(([192, 168, 1, 28], 44673).into()), ..device("Living room", "", false) };
        assert!(Spot::new("192.168.1.28", "Nvidia Shield").is(&tv.spot()) && !Spot::new("192.168.1.29", "Living room").is(&tv.spot()));
        assert!(Spot::new("192.168.1.28", "Nvidia Shield").is(&device("SHIELD", "android_tv", false).spot()));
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
        assert!(of(None, vec![]).is_none());
        let shield = at_home("SHIELD", Some(("s1", "film-1"))).await;
        let alone = of(None, vec![shield.clone()]).unwrap();
        let playing = alone.playing(&Choice::default()).unwrap();
        assert_eq!((playing.name.as_str(), playing.content_id.as_str(), playing.is_tv(), playing.is_listed()), ("SHIELD", "film-1", true, false));
        assert!(alone.at_home(playing).is_some() && alone.only_home().is_some());

        let listed = |devices| Some(Listed { snapshot: Snapshot { devices, ..Default::default() }, at: Instant::now() });
        let idle = Device { file_id: "11".into(), ..device("Shield", "android_tv", false) };
        let both = of(listed(vec![idle, device("Phone", "ios", true)]), vec![shield.clone()]).unwrap();
        assert_eq!(both.others().count(), 2, "it is one device");
        let tv = both.target(&Choice::default()).unwrap();
        assert_eq!((tv.id.as_str(), tv.session_id.as_str(), tv.file_id.as_str()), ("Shield", "s1", ""), "the TV's own word is newer, and the file is the old title's");

        let same = Device { session_id: "s1".into(), file_id: "11".into(), ..device("Shield", "android_tv", true) };
        let other = Device { session_id: "s2".into(), ..device("SHIELD", "android_tv", true) };
        let two = of(listed(vec![other, same]), vec![shield]).unwrap();
        let homes: Vec<_> = two.others().map(|d| (d.session_id.as_str(), d.home.is_some(), d.file_id.as_str())).collect();
        assert_eq!(homes, [("s2", false, ""), ("s1", true, "11")], "of two by one name it is the one that plays the same");

        let elsewhere = of(listed(vec![device("Attic", "tvos", true)]), vec![at_home("SHIELD", None).await]).unwrap();
        assert_eq!((name(elsewhere.target(&Choice::default())), name(elsewhere.playing(&Choice::default()))), (Some("Attic"), Some("Attic")), "one that plays is the one in use");
        let idle = of(listed(vec![device("Attic", "tvos", false)]), vec![at_home("SHIELD", None).await]).unwrap();
        assert_eq!(name(idle.target(&Choice::default())), Some("SHIELD"), "else the one at home");

        let stopped = of(listed(vec![device("SHIELD", "android_tv", true)]), vec![at_home("SHIELD", None).await]).unwrap();
        assert!(stopped.playing(&Choice::default()).is_none(), "the server has not heard yet");
    }

    #[cfg(feature = "testing")]
    #[tokio::test]
    async fn of_two_tvs_at_home_it_is_the_one_whose_profile_is_wanted() {
        let homes = vec![at_home("SHIELD", Some(("s-kids", "film-1"))).await, at_home("Bedroom", Some(("s-ann", "film-2"))).await];
        let whose = |id: &str, name: &str| Whose::Of(id.into(), name.into());
        let known: Known = [("s-kids".to_string(), whose("p2", "Kids")), ("s-ann".into(), ann())].into();
        let told = Roster::of(None, homes.clone(), ann(), &known).unwrap();
        let auto = Choice::default();
        assert_eq!(name(told.playing(&auto)), Some("Bedroom"), "one's own comes first");
        let kids = Choice { viewer: Some("kids".into()), ..Default::default() };
        assert_eq!(name(told.playing(&kids)), Some("SHIELD"));
        assert_eq!(name(told.playing(&Choice { viewer: Some("Bob".into()), ..Default::default() })), None);
        let at = |tv: &AtHome, c: Choice| Choice { watched: Some(spot_of(tv)), in_front: true, ..c };
        assert_eq!(name(told.playing(&Choice { set: Some("Bedroom".into()), ..at(&homes[0], auto.clone()) })), Some("Bedroom"), "both are at one address here");
        assert!(told.is_ours(told.playing(&kids).unwrap(), &kids) && !told.is_ours(told.playing(&kids).unwrap(), &auto));
        let begun = Choice { started: Some(("shield".into(), "film-1".into())), ..Default::default() };
        assert!(told.is_ours(told.playing(&kids).unwrap(), &begun), "what was started from here is wanted on any profile");

        let untold = Roster::of(None, homes[..1].to_vec(), ann(), &Known::new()).unwrap();
        assert_eq!((name(untold.playing(&auto)), name(untold.playing(&kids))), (Some("SHIELD"), Some("SHIELD")), "nobody said whose it is, so it may be");
        let stranger = Roster::of(None, homes[..1].to_vec(), ann(), &[("s-kids".to_string(), Whose::Stranger)].into()).unwrap();
        assert_eq!((name(stranger.playing(&auto)), name(stranger.playing(&kids))), (Some("SHIELD"), None), "somebody else at home is shown unless one is named");
    }

    #[test]
    fn the_remote_itself_is_never_a_choice() {
        assert_eq!(name(roster(vec![]).target(&Choice { set: Some("me".into()), ..Default::default() })), None);
    }
}
