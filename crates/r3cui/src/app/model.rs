//! Everything the screen shows, independent of where it came from.

use crate::app::swatch::Swatch;
use r3cui_sdk::api::{KeyLight, Status};
use crate::TileKind;
use host::{KeyHold, TileShows, TileSize};
use crate::remote::wifi;

/// Everything the screen shows, independent of where it came from.
#[derive(Clone, Debug, Default)]
pub(crate) struct Model {
    pub volume: i32,
    /// Something is set up as global volume.
    pub has_volume: bool,
    /// The volume only goes up and down.
    pub volume_blind: bool,
    pub floor_db: Option<i32>,
    /// Whether global control's volume, power and voice can be used, or why not.
    pub volume_reach: Reach,
    pub power_reach: Reach,
    pub voice_reach: Reach,
    pub muted: bool,
    /// The input on now, by id.
    pub input: String,
    /// The inputs to choose from, in order, hidden ones left out.
    pub inputs: Vec<InputEntry>,
    /// Those of the device are activities, and are called so.
    pub activities: bool,
    /// Why `inputs` is empty.
    pub no_inputs: NoInputs,
    /// Something takes voice: the voice key talks instead of opening the inputs.
    pub has_voice: bool,
    /// The keys that run something when held.
    pub holds: Vec<KeyHold>,
    /// The voice session on screen.
    pub voice: Option<r3cui_sdk::api::Voice>,
    /// An activity started or turned off from here, until it is done or put away.
    pub progress: Option<r3cui_sdk::api::Progress>,
    /// The input on now has something in its UI slot: the home page is its stage.
    pub staged: bool,
    /// That stage is a library, whatever plays under it.
    pub library: bool,
    /// That stage has a library to go to, also while it shows what plays.
    pub own_library: bool,
    /// The input was just picked here and the source has not confirmed it yet.
    pub switching: bool,
    pub title: String,
    pub paused: bool,
    pub duration: f64,
    pub position: f64,
    pub media_format: String,
    pub media_sub: String,
    /// Who watches it, when that is somebody else than whom the remote is for.
    pub viewer: String,
    /// There are tracks to pick from.
    pub has_audio: bool,
    pub has_subtitles: bool,
    /// It can be told to go to another place in it.
    pub seekable: bool,
    pub runs_on: bool,
    /// What there is beside the input's own screen.
    pub pages: Pages,
    pub home: HomeScreen,
    /// The app in front on the input's screen slot, when it has one, and its logo.
    pub app: String,
    pub app_mark: Option<&'static marks::App>,
    pub battery: i32,
    /// On the dock or a cable.
    pub charging: bool,
    /// The highest volume allowed (the device's own volume limit), on the same scale as `volume`.
    pub volume_max: i32,
    pub awake: bool,
    pub power_on: bool,
    pub wifi_ssid: String,
    pub wifi: Vec<wifi::Network>,
    /// The saved networks, in range or not.
    pub wifi_saved: Vec<wifi::Network>,
    /// The link to the connected network.
    pub wifi_link: Option<wifi::LinkInfo>,
    /// The preferred Wi-Fi band as the core names it: "a" 5 GHz, "b" 2.4 GHz; empty when unknown.
    pub wifi_band: String,
    pub scanning: bool,
    pub warning: String,
    pub key_light: KeyLight,
}

/// The pages beside an input's own screen. There are some when that is a TV box's.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pages {
    /// The box, by its name.
    pub on: String,
    /// Whose library there is: that of the app open on it.
    pub library: Option<Owner>,
    /// It has channels, and the user keeps some.
    pub favourites: bool,
    /// The apps pinned for it, if it tells of its apps.
    pub apps: Option<Vec<PinnedApp>>,
    /// The pages of buttons the user made that are beside this input, whether that is a box's or not.
    pub own: Vec<OwnPage>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OwnPage {
    pub id: String,
    pub name: String,
    pub tiles: Vec<Tile>,
}

/// A place on a page of the user's: what it looks like, and how what it stands for is now.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Tile {
    pub kind: TileKind,
    pub name: String,
    /// What it runs, which an app is known by.
    pub target: String,
    /// The mark the user gave it, or that of its input.
    pub mark: Option<&'static str>,
    pub shows: TileShows,
    pub size: TileSize,
    pub colour: Option<(u8, u8, u8)>,
    /// The input it leads to is the one here, or the lamp is on, and that so bright.
    pub on: bool,
    pub level: u8,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Owner {
    pub name: String,
    pub icon: &'static str,
    /// Why its library is not to be had now; empty when it is.
    pub trouble: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PinnedApp {
    /// As its box lists it.
    pub target: String,
    pub name: String,
}

/// What the home screen has beside the inputs.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HomeScreen {
    pub apps: Vec<HomeApp>,
    /// How the user has the tiles.
    pub arranged: host::Home,
    /// What plays on another device.
    pub other: Option<Other>,
}

/// An app that is pinned for a TV box, or for several.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HomeApp {
    /// The box it opens on, and how that lists it.
    pub on: String,
    pub target: String,
    pub name: String,
    /// The box by its name, where several have apps.
    pub place: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Other {
    pub title: String,
    pub place: String,
    pub paused: bool,
    /// There is an input to go to for it.
    pub leads: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct InputEntry {
    pub id: String,
    pub name: String,
    /// Its mark, as SVG path data: the one the user gave it, or the mark of the driver in its slots, or one found
    /// from its name.
    pub icon: &'static str,
    /// The colour the user gave it.
    pub colour: Option<&'static Swatch>,
    pub on: bool,
}

/// Why there are no inputs to choose from.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum NoInputs {
    /// There are some.
    #[default]
    No,
    /// No Inputs device and nothing made by hand.
    Nothing,
    /// There are inputs, and every one is hidden.
    Hidden,
    /// The integration the inputs come from has not listed them: it is down, connecting or not set up.
    Source(Source),
}

/// Whether a global control role (volume, power, voice) can be used, and if not, why.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Reach {
    #[default]
    Ready,
    /// Nothing is bound to it in Global control.
    NotSetUp,
    /// Bound, but its integration is unreachable, or not set up or paired yet.
    Source(Source),
}

/// The integration something relies on, as a notice names it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Source {
    pub name: String,
    pub icon: &'static str,
    pub address: Option<String>,
    pub status: Status,
}
