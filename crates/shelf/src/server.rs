//! What the driver wants of a media server, and what a server says of the devices that have its app open.

use crate::browser::Run;
use crate::http::Result;
use crate::title::{Card, Contents, Place, Title};
use r3cui_sdk::api::{Links, Paired, Spec, Target, TargetKind, Track};
use r3cui_sdk::spot::{share_a_word, share_an_own_word, Spot};
use std::future::Future;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Whether two names are the same to people.
pub fn alike(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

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
    /// Who is signed in there, by name, and who watches along; nobody before anyone is.
    pub viewers: Vec<String>,
    /// One of them is whom the remote is for.
    pub mine: bool,
    /// The server says that it is in the same house.
    pub near: bool,
    /// It is an app of somebody else's that plays from this server, such as Infuse. The server's own is not open then.
    pub by_another: bool,
    /// When it was last used, for a server that says so: some list an app long after it was left.
    pub used: Option<Instant>,
    pub playing: Option<Playing>,
}

impl Player {
    pub(crate) fn is_at(&self, spot: &Spot) -> bool {
        !self.address.is_empty() && self.address == spot.address
    }

    /// Whether its address says that it is another device: one of its own in the same network as this one. An address that
    /// several have is that of a proxy, and tells nothing.
    pub(crate) fn is_elsewhere(&self, spot: &Spot, players: &[Player]) -> bool {
        let network = |address: &str| address.parse::<Ipv4Addr>().ok().map(|a| [a.octets()[0], a.octets()[1], a.octets()[2]]);
        let is_near = network(&self.address).is_some_and(|own| network(&spot.address) == Some(own));
        is_near && !self.is_at(spot) && !players.iter().any(|p| p.id != self.id && p.address == self.address)
    }

    pub(crate) fn is_called_like(&self, spot: &Spot) -> bool {
        share_a_word(&self.name, &spot.name)
    }

    /// The same, by more than the kind of box it is.
    pub(crate) fn is_named_like(&self, spot: &Spot) -> bool {
        share_an_own_word(&self.name, &spot.name)
    }

    pub(crate) fn is_called(&self, name: &str) -> bool {
        alike(&self.name, name)
    }

    pub(crate) fn is_watched_by(&self, name: &str) -> bool {
        self.viewers.iter().any(|v| alike(v, name))
    }

    pub(crate) fn plays(&self, title: &Title) -> bool {
        self.playing.as_ref().is_some_and(|now| now.title.id == title.id)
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
    /// It lists a device with its app open also while that plays nothing.
    const LISTS_IDLE: bool = true;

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

    /// The ids of the devices it has heard from for hours, where `players` leaves out those that nobody has used for a while:
    /// one of them is no news when it is back.
    fn heard_of(&self) -> impl Future<Output = Result<Vec<String>>> + Send {
        async { Ok(Vec::new()) }
    }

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

    /// The people who use it, by name, whom the remote is for first. One who may not know is told of nobody.
    fn viewers(&self) -> impl Future<Output = Vec<String>> + Send {
        async { Vec::new() }
    }

    /// What a field of its setup can point at. The players and the viewers are not asked of it.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_is_placed_by_its_address_or_else_by_its_name() {
        let spots = [Spot::new("192.168.1.20", "Apple TV"), Spot::new("192.168.1.28", "Nvidia Shield")];
        let of = |name: &str, address: &str| Player { name: name.into(), address: address.into(), ..Default::default() }.place(&spots, Clone::clone).cloned();
        assert_eq!((of("Den", "192.168.1.28"), of("SHIELD", ""), of("Bedroom", "")), (Some(spots[1].clone()), Some(spots[1].clone()), None));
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
