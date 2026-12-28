//! What the driver wants of a media server, and what a server says of the devices that have its app open.

use crate::browser::Run;
use crate::http::Result;
use crate::title::{Card, Contents, Place, Title};
use r3cui_sdk::api::{Links, Paired, Spec, Target, TargetKind, Track};
use r3cui_sdk::spot::{share_a_word, Spot};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// A device with the server's app open.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Player {
    /// What the server knows it by.
    pub id: String,
    pub name: String,
    /// Where the server hears it from: at home its own address, but maybe that of something in between.
    pub address: String,
    pub is_tv: bool,
    /// It takes a title from another device.
    pub starts: bool,
    /// It takes the rest: pause, stop, another place in the title, another track.
    pub obeys: bool,
    pub playing: Option<Playing>,
}

impl Player {
    fn is_at(&self, spot: &Spot) -> bool {
        !self.address.is_empty() && self.address == spot.address
    }

    fn is_called_like(&self, spot: &Spot) -> bool {
        share_a_word(&self.name, &spot.name)
    }

    fn is_called(&self, name: &str) -> bool {
        self.name.trim().eq_ignore_ascii_case(name.trim())
    }

    /// The one of these places it is: by its address, or else by its name.
    pub fn place<'a, T>(&self, all: &'a [T], spot: impl Fn(&T) -> Spot) -> Option<&'a T> {
        all.iter().find(|p| self.is_at(&spot(p))).or_else(|| all.iter().find(|p| self.is_called_like(&spot(p))))
    }
}

/// An audio or subtitle track, with what the server calls it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub id: i64,
    pub track: Track,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Playing {
    pub title: Title,
    pub paused: bool,
    /// Where it was at `at`, in seconds.
    pub position: f64,
    pub at: Instant,
    pub length: f64,
    pub format: String,
    pub audio: Vec<Stream>,
    pub audio_current: Option<usize>,
    pub subtitles: Vec<Stream>,
    pub subtitle_current: Option<usize>,
    /// The position as the server last gave it, which may be the same for many seconds.
    pub told: f64,
}

impl Playing {
    pub fn new(title: Title, paused: bool, position: f64) -> Self {
        let length = title.seconds();
        Self { title, paused, position, at: Instant::now(), length, format: String::new(), audio: Vec::new(), audio_current: None, subtitles: Vec::new(), subtitle_current: None, told: position }
    }

    pub fn position_at(&self, now: Instant) -> f64 {
        let at = if self.paused { self.position } else { self.position + now.saturating_duration_since(self.at).as_secs_f64() };
        if self.length > 0.0 { at.min(self.length.max(self.position)) } else { at }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Stop,
    /// To this second.
    Seek(f64),
    /// By their places in `Playing`.
    Audio(usize),
    Subtitle(Option<usize>),
}

/// What a link to a server's app does on a TV box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opens {
    /// Plays the title.
    Title,
    /// Shows the title, for the user to start it there.
    Page,
    /// Only opens the app. It can be told by the server then.
    App,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub address: String,
    pub opens: Opens,
}

impl Link {
    pub fn new(address: impl Into<String>, opens: Opens) -> Self {
        Self { address: address.into(), opens }
    }
}

/// The box a link is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Where<'a> {
    /// An Apple TV, whose apps go by other names and links than those of Android TV.
    pub is_apple: bool,
    /// Which of the server's apps the box has, once one was seen in front there.
    pub app: Option<&'a str>,
}

impl Where<'_> {
    /// What opens an app that has no link of its own: by its package through Google's store app, which starts what is
    /// installed, or by its bundle identifier.
    pub fn launch(&self, android: &str, apple: &str) -> Link {
        let address = if self.is_apple { self.app.unwrap_or(apple).to_string() } else { format!("market://launch?id={}", self.app.unwrap_or(android)) };
        Link { address, opens: Opens::App }
    }
}

/// One media server, or a service like one: its lists, its players, and what they can be told.
pub trait Server: Send + Sync + 'static {
    /// How often it is asked what its players do, while somebody looks.
    const PACE: Duration = Duration::from_secs(2);
    /// How long after the remote woke up it may still have to find out what plays. Until then, what played before stands.
    const WAKES_WITHIN: Duration = Duration::ZERO;

    fn spec(&self) -> &'static Spec;

    /// Signs on, or finds out whether the login still holds. Tried again until it works, unless the user has to do
    /// something first.
    fn connect(&self) -> impl Future<Output = Result<()>> + Send;

    /// The first list, as `title::home` makes it.
    fn home(&self) -> impl Future<Output = Result<Contents>> + Send;

    /// Opens a list. It may answer with another place, such as the only season of a series.
    fn open(&self, place: Place) -> impl Future<Output = Result<(Place, Contents)>> + Send;

    /// `browser::PAGE` more titles of a list too long to come as a whole.
    fn part(&self, _place: &Place, _offset: usize) -> impl Future<Output = Result<Vec<Card>>> + Send {
        async { Ok(Vec::new()) }
    }

    /// Where the letters start in a list in title order, when that is not known with the list.
    fn letters(&self, _place: &Place) -> impl Future<Output = Result<Vec<Run>>> + Send {
        async { Ok(Vec::new()) }
    }

    /// The title `id` with where it was left.
    fn title(&self, id: &str) -> impl Future<Output = Result<Title>> + Send;

    /// The episode after one, in its season or the next.
    fn next(&self, _episode: &Title) -> impl Future<Output = Result<Option<Title>>> + Send {
        async { Ok(None) }
    }

    /// The devices with its app open. A refusal says that this user may not know.
    fn players(&self) -> impl Future<Output = Result<Vec<Player>>> + Send;

    /// Plays a title on a device that `starts`, from this second on.
    fn start(&self, _on: &Player, _title: &Title, _from: f64) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }

    /// For a device that `obeys`.
    fn tell(&self, _player: &Player, _command: Command) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }

    /// The link to its app on a box: to a title, or to the app alone.
    fn link(&self, title: Option<&Title>, on: Where) -> Link;

    /// Login data it has renewed by itself, for the setup to keep.
    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        None
    }

    /// What a field of its setup can point at. The players are not asked of it.
    fn targets(&self, _kind: TargetKind) -> impl Future<Output = Vec<Target>> + Send {
        async { Vec::new() }
    }

    /// The TV boxes, for a service whose app says nothing of itself.
    fn boxes(&self, _links: Arc<dyn Links>) {}

    /// The remote was asleep: connections from before may be dead.
    fn woke(&self) {}

    /// Nobody asks what plays any more, for now.
    fn rest(&self) {}
}

/// Which device the remote is about: the one the setup names, itself or by the box it is on, or else the one at the box
/// that the input on now is about, or else the one it was last used with, before others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub set: Option<String>,
    pub at: Option<Spot>,
    pub watched: Option<Spot>,
    pub last: Option<String>,
}

impl Choice {
    fn find<'a>(&self, spot: &Spot, mut these: impl Iterator<Item = &'a Player> + Clone) -> Option<&'a Player> {
        these.clone().find(|p| p.is_at(spot)).or_else(|| these.find(|p| p.is_called_like(spot)))
    }

    /// What Now Playing follows.
    pub fn playing<'a>(&self, players: &'a [Player]) -> Option<&'a Player> {
        let playing = || players.iter().filter(|p| p.playing.is_some());
        if let Some(name) = &self.set {
            return playing().find(|p| p.is_called(name));
        }
        if let Some(spot) = &self.at {
            return self.find(spot, playing());
        }
        let watched = self.watched.as_ref().and_then(|spot| self.find(spot, playing()));
        let last = || self.last.as_deref().and_then(|name| playing().find(|p| p.is_called(name)));
        watched.or_else(last).or_else(|| playing().find(|p| p.is_tv)).or_else(|| playing().next())
    }

    /// Where a title picked on the remote goes: a TV, or what the setup names. With an input on that is about one box, no
    /// other TV will do: it may be in another room.
    pub fn target<'a>(&self, players: &'a [Player]) -> Option<&'a Player> {
        let ready = || players.iter().filter(|p| p.starts);
        if let Some(name) = &self.set {
            return ready().find(|p| p.is_called(name));
        }
        let tvs = || ready().filter(|p| p.is_tv);
        if let Some(spot) = self.at.as_ref().or(self.watched.as_ref()) {
            return self.find(spot, tvs());
        }
        let last = self.last.as_deref().and_then(|name| tvs().find(|p| p.is_called(name)));
        last.or_else(|| tvs().find(|p| p.playing.is_some())).or_else(|| tvs().next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(name: &str, address: &str, is_tv: bool, plays: bool) -> Player {
        let playing = plays.then(|| Playing::new(Title::default(), false, 0.0));
        Player { id: name.into(), name: name.into(), address: address.into(), is_tv, starts: true, obeys: true, playing }
    }

    fn name(p: Option<&Player>) -> Option<&str> {
        p.map(|p| p.name.as_str())
    }

    #[test]
    fn a_tv_comes_before_a_phone_and_the_last_one_used_before_another() {
        let all = [player("Phone", "", false, true), player("Bedroom", "", true, true), player("Living room", "", true, false)];
        let auto = Choice::default();
        assert_eq!((name(auto.playing(&all)), name(auto.target(&all))), (Some("Bedroom"), Some("Bedroom")));
        let last = Choice { last: Some("Living room".into()), ..Default::default() };
        assert_eq!((name(last.playing(&all)), name(last.target(&all))), (Some("Bedroom"), Some("Living room")));
        assert_eq!((name(auto.playing(&all[..1])), name(auto.target(&all[..1]))), (Some("Phone"), None), "a phone is not picked by itself");
        let set = Choice { set: Some("phone".into()), ..Default::default() };
        assert_eq!((name(set.playing(&all)), name(set.target(&all))), (Some("Phone"), Some("Phone")));
    }

    #[test]
    fn the_box_of_the_input_on_now_is_told_by_its_address_or_else_by_its_name() {
        let on = Choice { watched: Some(Spot::new("192.168.1.28", "Nvidia Shield")), last: Some("Bedroom".into()), ..Default::default() };
        let all = [player("SHIELD", "192.168.1.99", true, true), player("Bedroom", "", true, true), player("Den", "192.168.1.28", true, true)];
        assert_eq!((name(on.playing(&all)), name(on.target(&all))), (Some("Den"), Some("Den")), "of two that could be it, the one at its address");
        assert_eq!(name(on.target(&all[..2])), Some("SHIELD"), "the server may hear it from something in between");
        assert_eq!((name(on.playing(&all[1..2])), name(on.target(&all[1..2]))), (Some("Bedroom"), None), "what plays elsewhere is shown, and a title does not start there");
        let set = Choice { at: Some(Spot::new("192.168.1.28", "Nvidia Shield")), last: Some("Bedroom".into()), ..Default::default() };
        assert_eq!((name(set.playing(&all[1..2])), name(set.playing(&all))), (None, Some("Den")), "a box the setup names is the only one");
        let spots = [Spot::new("192.168.1.20", "Apple TV"), Spot::new("192.168.1.28", "Nvidia Shield")];
        assert_eq!(all[2].place(&spots, Clone::clone), Some(&spots[1]));
        assert_eq!(all[1].place(&spots, Clone::clone), None);
    }

    #[test]
    fn one_that_takes_no_title_is_no_place_for_one() {
        let deaf = Player { starts: false, ..player("SHIELD", "", true, true) };
        assert_eq!((name(Choice::default().playing(std::slice::from_ref(&deaf))), name(Choice::default().target(std::slice::from_ref(&deaf)))), (Some("SHIELD"), None));
    }

    #[test]
    fn an_app_without_a_link_is_launched_by_its_name_on_the_box() {
        let link = |is_apple, app| Where { is_apple, app }.launch("org.example.tv", "org.example.films").address;
        assert_eq!((link(false, None), link(false, Some("org.example.mobile"))), ("market://launch?id=org.example.tv".into(), "market://launch?id=org.example.mobile".into()));
        assert_eq!(link(true, None), "org.example.films");
    }

    #[test]
    fn a_position_runs_on_to_the_end_and_no_further() {
        let p = Playing::new(Title { length: 100.0, ..Default::default() }, false, 95.0);
        assert_eq!((p.position_at(p.at + Duration::from_secs(3)), p.position_at(p.at + Duration::from_secs(30))), (98.0, 100.0));
        assert_eq!(Playing { paused: true, ..p.clone() }.position_at(p.at + Duration::from_secs(3)), 95.0);
    }
}
