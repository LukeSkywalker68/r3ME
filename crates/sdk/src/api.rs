//! The contract between r3cui's frontend and its drivers. A driver offers ports; each port is state out on a
//! `watch` and intents in on a channel. Nothing here names a driver.

use crate::infrared::Answer;
use crate::spot::Spot;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

pub struct Port<V, I> {
    pub view: watch::Receiver<V>,
    pub tx: mpsc::UnboundedSender<I>,
}

impl<V, I> Clone for Port<V, I> {
    fn clone(&self) -> Self {
        Self { view: self.view.clone(), tx: self.tx.clone() }
    }
}

impl<V: Clone, I> Port<V, I> {
    pub fn get(&self) -> V {
        self.view.borrow().clone()
    }

    pub fn send(&self, intent: I) {
        let _ = self.tx.send(intent);
    }
}

/// A new port: the driver keeps the sender and the receiver, and hands out the port.
pub fn port<V, I>(initial: V) -> (watch::Sender<V>, mpsc::UnboundedReceiver<I>, Port<V, I>) {
    let (view_tx, view) = watch::channel(initial);
    let (tx, rx) = mpsc::unbounded_channel();
    (view_tx, rx, Port { view, tx })
}

/// On a 0–100 scale. `max` is the highest level allowed (a receiver's own volume limit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    pub level: i32,
    pub max: i32,
    pub muted: bool,
    /// What level 0 is in decibels, for a device that shows its volume so.
    pub floor_db: Option<i32>,
    /// The device only takes up and down and never says where it is, as over infrared: `level` means nothing, and
    /// `VolumeIntent::Set` is not sent.
    pub blind: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeIntent {
    Up,
    Down,
    Set(i32),
    Mute(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sources {
    pub current: String,
    pub list: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceIntent {
    Select(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Power {
    pub on: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerIntent {
    Set(bool),
}

/// A voice session: what was heard and the answer, as the destination reports them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Voice {
    pub session: u32,
    pub phase: VoicePhase,
    pub heard: String,
    pub answer: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VoicePhase {
    #[default]
    Listening,
    /// The audio has ended; waiting for the answer.
    Thinking,
    Answered { success: bool },
    Failed(VoiceFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceFailure {
    Timeout,
    NoTextRecognized,
    InvalidAudio,
    ServiceUnavailable,
    Unexpected,
}

/// Audio is PCM as the remote records it: signed 16-bit, mono, at `sample_rate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceIntent {
    Start { session: u32, sample_rate: u32 },
    Audio { session: u32, pcm: Vec<u8> },
    End { session: u32 },
    /// Dropped before it said anything worth sending.
    Cancel { session: u32 },
}

/// An air conditioner. The words for how it runs, blows and swings are its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Climate {
    pub name: String,
    /// It answers.
    pub there: bool,
    pub on: bool,
    /// Empty while it is off.
    pub mode: String,
    /// Without "off".
    pub modes: Vec<String>,
    /// What it is set to, for one that takes a temperature in this mode.
    pub target: Option<f32>,
    pub least: f32,
    pub most: f32,
    pub step: f32,
    /// How warm it is there.
    pub now: Option<f32>,
    /// In percent.
    pub humidity: Option<f32>,
    pub fan: String,
    pub fans: Vec<String>,
    pub swing: String,
    pub swings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClimateIntent {
    On(bool),
    Mode(String),
    Target(f32),
    Fan(String),
    Swing(String),
}

pub type ClimatePort = Port<Option<Climate>, ClimateIntent>;

/// What an AV receiver makes of the sound. `SoundMode::target` and `presets` are commands of its own, for `Driver::activate`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sound {
    /// What it plays in, for people: "Dolby Atmos". Empty until it has said so.
    pub now: String,
    /// What it can be told to play in. Which sound comes of most of them is up to the film or song, so that only some of them can
    /// be told to be on, by their place in `mode`.
    pub modes: Vec<SoundMode>,
    pub mode: Option<usize>,
    /// The settings for its speakers, and the place of the one it has now. There are none until it has said which.
    pub presets: Vec<Target>,
    pub preset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundMode {
    pub target: Target,
    /// What there is to know of it; mostly empty.
    pub about: &'static str,
    /// One of the few that are used most.
    pub quick: bool,
}

/// A lamp, or several that are switched as one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Light {
    pub id: String,
    pub name: String,
    /// It answers.
    pub there: bool,
    pub on: bool,
    /// How bright it is, in percent; 0 while it is off.
    pub level: u8,
    /// It can be dimmed.
    pub dims: bool,
    /// The colour it shines in, as far as that is known.
    pub colour: Option<Rgb>,
    /// It takes any colour.
    pub colours: bool,
    /// The whites it has, from the warmest to the coldest, in kelvin.
    pub whites: Option<(u16, u16)>,
    /// The white it shines in now, unless that is a colour or an effect.
    pub white: Option<u16>,
    pub effect: String,
    pub effects: Vec<String>,
    /// Others that are listed too are switched by it.
    pub group: bool,
}

pub type Rgb = (u8, u8, u8);

impl Light {
    /// How a white of so many kelvin looks beside others: candles are amber, and an overcast sky is blue.
    pub fn white_of(kelvin: u16) -> Rgb {
        let steps: [(f32, [f32; 3]); 3] = [(2700.0, [255.0, 196.0, 128.0]), (4800.0, [255.0, 243.0, 226.0]), (6500.0, [214.0, 230.0, 255.0])];
        let k = f32::from(kelvin).clamp(steps[0].0, steps[2].0);
        let (from, to) = if k < steps[1].0 { (steps[0], steps[1]) } else { (steps[1], steps[2]) };
        let part = (k - from.0) / (to.0 - from.0);
        let of = |i: usize| (from.1[i] + (to.1[i] - from.1[i]) * part).round() as u8;
        (of(0), of(1), of(2))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LightIntent {
    On(bool),
    /// In percent; 0 turns it off.
    Level(u8),
    Colour(Rgb),
    /// In kelvin.
    White(u16),
    Effect(String),
}

/// What is asked of these lamps, by their ids.
#[derive(Debug, Clone, PartialEq)]
pub struct LightsIntent {
    pub of: Vec<String>,
    pub what: LightIntent,
}

/// All the lamps it has; `None` until that is known.
pub type LightsPort = Port<Option<Vec<Light>>, LightsIntent>;

/// What can be typed on a box now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Typing {
    /// The text field that has the focus there, as far as the box tells of it.
    pub field: Option<TextField>,
    /// Without one, letters still get there as from a keyboard: an app may take them and tell nothing of its field.
    pub blind: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct TextField {
    /// Tells it from all others, on whichever box (`TextField::next_id`).
    pub id: u32,
    pub text: String,
    /// What it is for, in its app's words; empty when that says nothing.
    pub hint: String,
    pub sort: FieldSort,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FieldSort {
    /// Nobody says what it takes: it may be a password.
    #[default]
    Unknown,
    Plain,
    Search,
    Password,
}

impl TextField {
    /// For one that gets the focus. None has 0.
    pub fn next_id() -> u32 {
        static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
    }
}

/// What is typed is nobody else's to read, in a log least of all.
impl std::fmt::Debug for TextField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextField").field("id", &self.id).field("sort", &self.sort).finish_non_exhaustive()
    }
}

/// What the user does with that field, or without one.
#[derive(Clone, PartialEq, Eq)]
pub enum TypingIntent {
    /// A keyboard opens: what was typed without a field before is not its to take back.
    Begin,
    /// This is all that is to be in the field of this id, or 0 where there is none. Another may have the focus by now: it is not for
    /// that.
    Text(u32, String),
    /// The key that ends it: Search, Next or Done, as the field has it.
    Enter(u32),
}

impl std::fmt::Debug for TypingIntent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Begin => "Begin",
            Self::Text(..) => "Text",
            Self::Enter(_) => "Enter",
        })
    }
}

pub type TypingPort = Port<Typing, TypingIntent>;
pub type VolumePort = Port<Option<Volume>, VolumeIntent>;
pub type SourcePort = Port<Option<Sources>, SourceIntent>;
pub type PowerPort = Port<Option<Power>, PowerIntent>;
pub type VoicePort = Port<Option<Voice>, VoiceIntent>;

/// Run the script, press the button or activate the scene a port was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activate;

pub type ActivatePort = mpsc::UnboundedSender<Activate>;
pub type UiPort = Port<Stage, UiIntent>;

/// The buttons that go to the current input's remote slot. Volume, mute, power and the input key are the remote's own
/// and never reach a driver. Home arrives only as a tap on r3cui's home screen: held, or elsewhere, it is r3cui's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteKey {
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
    Home,
    Menu,
    ChannelUp,
    ChannelDown,
    Previous,
    PlayPause,
    Next,
    Stop,
    Record,
}

/// What an input's UI slot puts on the stage. Neither part: a blank stage. A library is looked at over what plays, which
/// is then a line at the foot of it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stage {
    pub media: Option<Media>,
    pub library: Option<Library>,
    /// The app that plays, or the one in front while none does, of a box that always says which that is.
    pub app: Option<App>,
    /// The app in front, by its id, as far as it is known and where it is not `app`: music plays on behind it, a
    /// screensaver lies over it, or the box does not always say, and this was opened there last.
    pub front: Option<String>,
    /// Of a driver with a library: when its app was last used on the box the user watches, while it is open there so far as
    /// its server knows. Where that knows only that it is open, since when. As it was when that was last to be found out
    /// (`UiIntent::Look`).
    pub open: Option<Instant>,
    /// The channels the user keeps of its list, whichever part of that is open (`Driver::keep`): while the library is beside a box.
    pub favourites: Option<Library>,
    /// How many titles were started from the library while that was beside the screen of a box (`UiIntent::Browse`): with
    /// each of them the user goes on to what plays.
    pub left: u32,
}

/// The program in front on a box that runs apps, or what a device with inputs plays from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct App {
    /// What the box calls it: its package, or its bundle identifier. Empty for what is no app.
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub title: String,
    /// "Season 1 · Episode 4", a film's year, or nothing.
    pub subtitle: String,
    pub paused: bool,
    pub position: Duration,
    /// When `position` was true; it runs on from there unless paused.
    pub measured_at: Instant,
    pub total: Duration,
    /// `UiIntent::Seek` does something here. Only one whose length is known is offered it.
    pub seekable: bool,
    /// The audio format as the codec badges name it ("TrueHD Atmos 7.1").
    pub format: String,
    /// Any shape: a poster, a square cover, or a wide still.
    pub poster: String,
    /// Where else there is one, if `poster` leads nowhere.
    pub poster_else: String,
    /// It is a logo, such as a channel's: shown whole, on a ground of its own.
    pub poster_is_logo: bool,
    pub backdrop: String,
    pub audio: Vec<Track>,
    pub audio_current: Option<usize>,
    pub subtitles: Vec<Track>,
    pub subtitle_current: Option<usize>,
    /// The device it plays on, when that is not the driver's own: a media server's titles play on a TV.
    pub on: Option<Spot>,
    /// Who watches it, when that is somebody else than whom the remote is for; else empty.
    pub viewer: String,
    /// Whose music it is, for its cover to be found by while there is no `poster`, or where nobody says whose it is: then the
    /// `poster` is not taken on trust. `None` for what is no music.
    pub song: Option<Song>,
    /// The `poster` may be that of the song before: a cover that is found for this one goes before it.
    pub poster_in_doubt: bool,
    /// It goes on whatever it is told, as a game does: there is nothing to pause.
    pub runs_on: bool,
    /// Its picture is still being found out. The one before it stays that long, so that the screen does not go bare in between.
    pub poster_pending: bool,
}

/// A piece of music, beside its title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Song {
    /// Empty when nobody says whose it is, as is `album`.
    pub artist: String,
    /// Empty when it is not known.
    pub album: String,
}

impl Media {
    /// Something that plays, of which no more than its title is known.
    pub fn titled(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: String::new(),
            paused: false,
            position: Duration::ZERO,
            measured_at: Instant::now(),
            total: Duration::ZERO,
            seekable: false,
            format: String::new(),
            poster: String::new(),
            poster_else: String::new(),
            poster_is_logo: false,
            backdrop: String::new(),
            audio: Vec::new(),
            audio_current: None,
            subtitles: Vec::new(),
            subtitle_current: None,
            on: None,
            viewer: String::new(),
            song: None,
            poster_in_doubt: false,
            runs_on: false,
            poster_pending: false,
        }
    }

    pub fn position_at(&self, now: Instant) -> Duration {
        if self.paused {
            return self.position;
        }
        let at = self.position + now.saturating_duration_since(self.measured_at);
        match (self.position.is_zero(), self.total.is_zero()) {
            // Neither is known: there is nothing to count.
            (true, true) => Duration::ZERO,
            // Of unknown length, it has no end to stop at.
            (false, true) => at,
            _ => at.min(self.total.max(self.position)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub label: String,
    pub detail: String,
}

/// A browsable list on the stage, with the highlighted entry lifted out.
#[derive(Debug, Clone, PartialEq)]
pub struct Library {
    pub list: Arc<LibraryList>,
    pub focus: usize,
    /// A line for the user over the wall, such as why a title did not start; empty for none.
    pub notice: String,
    /// There is something `UiIntent::Back` returns to: the list this one was opened from, or what plays.
    pub back: bool,
}

pub const MOVIES_HEADING: &str = "MOVIES";
pub const TV_SHOWS_HEADING: &str = "TV SHOWS";

#[derive(Debug)]
pub struct LibraryList {
    /// Changes whenever the list is another one, so the frontend reloads only then.
    pub id: u64,
    /// Goes up as titles of the same list arrive: the ones not there yet are default items, in their places.
    pub revision: u64,
    pub heading: String,
    pub count: String,
    pub look: Look,
    pub items: Vec<LibraryItem>,
}

/// How a list is laid out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    /// A wall of posters, with what the highlighted title is about under it.
    #[default]
    Posters,
    /// For a list of lists: wide cards, under a big picture that goes through the highlighted one's scenes.
    Cards,
    /// Channels: a row each, with its number (`rating`), its logo, what is on (`meta`) and what comes then (`detail`).
    Channels,
}

impl Look {
    /// So many stand side by side.
    pub const fn columns(self) -> usize {
        match self {
            Self::Posters => 3,
            Self::Cards => 2,
            Self::Channels => 1,
        }
    }
}

/// By id and revision: a library runs to thousands of titles, and it is compared on every change on screen.
impl PartialEq for LibraryList {
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.revision) == (other.id, other.revision)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibraryItem {
    pub title: String,
    pub meta: String,
    pub rating: String,
    /// The certificate, named as the badges are ("PG-13").
    pub tail: String,
    pub genre: String,
    pub plot: String,
    pub detail: String,
    pub progress: f32,
    pub poster: String,
    /// Where else there is one, if `poster` leads nowhere.
    pub poster_else: String,
    /// `poster` is a wide picture, such as an episode's still: the wall shows it whole, over the title.
    pub wide: bool,
    /// A card whose picture does not say what it is, so its name is written on it.
    pub named: bool,
    /// It is what plays now.
    pub on: bool,
    /// A channel can be kept as a favourite by this, and gone to (`Driver::activate`). Empty for what cannot.
    pub target: String,
    /// What the big picture over a list of cards goes through while this one is highlighted.
    pub scenes: Vec<Scene>,
}

/// A wide picture out of a list, and a line about it ("New: Arrival (2016)").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scene {
    pub picture: String,
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiIntent {
    /// Whether the slot is on screen and the remote awake: a driver only follows its program while it is.
    Shown(bool),
    PlayPause,
    Seek(i32),
    Audio(usize),
    Subtitle(Option<usize>),
    /// The library was touched: highlight this entry.
    Focus(usize),
    /// The library was touched: open or play the highlighted entry.
    Select,
    /// Leave the list on show for the one it was opened from; on Now Playing, open the library over it.
    Back,
    /// From the library to what plays.
    NowPlaying,
    /// The user has just gone to this input, and what it takes is on: the driver's program can be opened there.
    Picked,
    /// The library is to be there beside the screen of a box that has another input (`LinkBox::here`), or no more. While
    /// it is, it stays whatever plays.
    Browse(bool),
    /// Whether to find out if the driver's app is open on the box the user watches, which cannot say so itself:
    /// `Stage::open`.
    Look(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyMode {
    #[default]
    Follow,
    Custom,
    Off,
}

/// How far something that takes several steps has got, such as starting an activity.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Progress {
    /// Tells one from the next, so that one the user has put away stays away.
    pub run: u32,
    /// What is started or turned off, by name.
    pub name: String,
    /// It is being turned off, not started.
    pub off: bool,
    /// The step under way, from 1, and of how many; 0 while not known.
    pub step: u32,
    pub of: u32,
    /// What that step switches, by name; empty for a pause.
    pub device: String,
    /// It ended early: why, in words for the user.
    pub failed: Option<String>,
}

/// The key backlight as another program asks for it: follow the remote, a colour, or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyLight {
    pub mode: KeyMode,
    /// Already scaled by brightness; `None` while the light is off.
    pub colour: Option<(u8, u8, u8)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Connecting,
    Up,
    Down,
    NotSetUp,
    /// Reachable, but the device has to be paired with first.
    NotPaired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub health: Health,
    /// What to show instead of the health's own word, such as "Token rejected".
    pub detail: String,
}

impl Status {
    pub fn new(health: Health) -> Self {
        Self { health, detail: String::new() }
    }

    pub fn with(health: Health, detail: impl Into<String>) -> Self {
        Self { health, detail: detail.into() }
    }

    pub fn word(&self) -> &str {
        if !self.detail.is_empty() {
            return &self.detail;
        }
        match self.health {
            Health::Connecting => "Connecting",
            Health::Up => "Connected",
            Health::Down => "Unreachable",
            Health::NotSetUp => "Not set up",
            Health::NotPaired => "Needs pairing",
        }
    }
}

/// What a target field picks from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    MediaPlayer,
    Light,
    Select,
    Sensor,
    /// A voice pipeline: where speech is understood and answered.
    Pipeline,
    Script,
    Button,
    Scene,
    /// An air conditioner.
    Climate,
    /// Whose library and history a media server shows.
    Profile,
    /// Whose playback Now Playing is about: one of those who use a media server.
    Viewer,
    /// Which of an account's media servers.
    Server,
    /// Which part of a list of channels.
    Group,
    /// Where channels are from.
    Country,
    /// A program on a box that runs them.
    App,
    /// Anything else a device can be told: an output, a sound mode, a key it was taught.
    Command,
    /// What infrared is sent from.
    Emitter,
    /// One of the activities set up in the remote's own web configurator.
    Activity,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Target {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Url,
    Email,
    Port,
    /// Never shown back once set.
    Secret,
    /// Written by pairing and by nothing else: not listed, never typed.
    Credential,
    Target(TargetKind),
    /// All there are of a kind, but for some: what is kept is the ids of those left out, with commas between them.
    AllBut(TargetKind),
    /// On or off; off unless set. A default is written `"true"`.
    Toggle,
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    pub required: bool,
    pub default: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provides {
    /// Lists media players, any of which can be global volume, inputs and power.
    pub global: bool,
    pub remote: bool,
    pub ui: bool,
    /// Can be global volume by itself, with nothing to pick.
    pub volume: bool,
    /// Can be the inputs device by itself.
    pub source: bool,
    /// Can be global power by itself.
    pub power: bool,
    /// Takes voice: where the remote's microphone goes.
    pub voice: bool,
    /// Its inputs bring their own buttons: they go to this driver until the user sends them elsewhere.
    pub own_keys: bool,
    /// It is a box that opens links in its apps (`Driver::open_link`).
    pub links: bool,
    /// Such a box always says which app is in front (`Stage::app`), and not only which one plays.
    pub names_front: bool,
    /// It has a library to be looked at beside the screen of a box that has one of its `Spec::apps` in front, whose titles
    /// start there (`UiIntent::Browse`).
    pub library: bool,
    /// Such a box takes digits, so that a TV app goes to a channel by its number. Without them it is led through the app's list.
    pub digits: bool,
    /// Its library is of channels: the keys for one up and one down go to it, also from the screen of the box.
    pub channels: bool,
    /// What it lists that a key can be set to run when held. A target's id begins with its kind's `domain`.
    pub actions: &'static [TargetKind],
}

impl Provides {
    /// To name only what a driver does provide.
    pub const NOTHING: Self = Self { global: false, remote: false, ui: false, volume: false, source: false, power: false, voice: false, own_keys: false, links: false, names_front: false, library: false, digits: false, channels: false, actions: &[] };
}

impl TargetKind {
    /// What the id of something a key can run begins with, up to a dot: it says which kind it is.
    pub fn domain(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Button => "button",
            Self::Scene => "scene",
            Self::App => "app",
            Self::Command => "command",
            _ => "",
        }
    }

    /// What a target of this kind is called after that dot: `app.com.netflix.ninja` opens the app `com.netflix.ninja`.
    pub fn name_in(self, target: &str) -> Option<&str> {
        target.strip_prefix(self.domain())?.strip_prefix('.').filter(|name| !name.is_empty())
    }
}

/// A key a device only has once it was taught it, from another remote: what its setup keeps the code under, and what it
/// is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaughtKey {
    pub id: &'static str,
    pub label: &'static str,
    /// The caption of the section it starts; empty for none.
    pub section: &'static str,
}

/// The keys a device is taught.
#[derive(Debug, Clone, Copy)]
pub struct Taught {
    pub keys: &'static [TaughtKey],
}

/// Waits for one key of the other remote, and gives the code for the setup to keep; dropping it ends the waiting.
pub type Lesson = Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;

/// Sends one code, to see whether the device takes it.
pub type Trial = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// How a driver is paired with its device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// The device shows a code, the user types it in.
    Typed { code_len: usize },
    /// r3cui shows a code (`Pairer::shown`), the user approves it where they are signed in already.
    Shown,
}

/// The code of a `Pairing::Shown`, and where to approve it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownCode {
    pub code: String,
    /// The page that takes the code.
    pub page: String,
    /// The same page with the code filled in, for a QR code.
    pub link: String,
}

/// Whose name an integration carries, marked where it stands as a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trademark {
    None,
    /// ™
    Unregistered,
    /// ®
    Registered,
}

impl Trademark {
    pub fn sign(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Unregistered => "™",
            Self::Registered => "®",
        }
    }
}

/// A driver type: what it is called, what setting it up asks for, and which jobs it can do.
#[derive(Debug)]
pub struct Spec {
    pub id: &'static str,
    /// Plain, for sentences and matching; `title` carries the trademark sign.
    pub name: &'static str,
    pub trademark: Trademark,
    /// Its mark: 24×24 SVG path data, filled in one colour. Or `art:<name>`, for a mark its owner allows only as
    /// supplied: artwork the app carries (`Art` in `ui/marks/icons.slint`).
    pub icon: &'static str,
    pub fields: &'static [Field],
    /// The field that says where the device is, named when it cannot be reached.
    pub address: Option<&'static str>,
    pub provides: Provides,
    pub pairing: Option<Pairing>,
    /// It can be added again for another device: each then goes by its own name, the field `NAME`.
    pub many: bool,
    /// Its keys are taught rather than known.
    pub taught: Option<Taught>,
    /// The apps on a box whose titles this driver knows, by what the box calls them (`App::id`): while one is in front,
    /// the screen of the box shows what this driver says of it.
    pub apps: &'static [&'static str],
}

/// The field a `Spec::many` driver keeps its name in.
pub const NAME: &str = "name";

/// Whose playback Now Playing is about, by name: a field of a media server, and of a TV box for what is watched there.
/// Left empty, that is found out.
pub const VIEWER: &str = "viewer";
pub const VIEWER_FIELD: Field = Field { key: VIEWER, label: "Now Playing shows", kind: FieldKind::Target(TargetKind::Viewer), required: false, default: None };

/// The switch of a box that has to be on for it to tell which apps it has, where that takes one. While it is off,
/// `Driver::targets` offers the ones most have.
pub const TELLS_APPS: &str = "adb";

/// What the ids of the keys the user names begin with, before the name: an input of the device, and any other key.
pub const TAUGHT_INPUT: &str = "input.";
pub const TAUGHT_KEY: &str = "key.";

impl Spec {
    /// The name where it stands as a title: in a list of integrations, never in a sentence.
    pub fn title(&self) -> String {
        format!("{}{}", self.name, self.trademark.sign())
    }

    pub fn field(&self, key: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.key == key)
    }

    /// Whether it knows the titles of the app a box calls `id`. One made for a certain box has something added to its
    /// usual id.
    pub fn speaks_for(&self, id: &str) -> bool {
        self.apps.iter().any(|app| id.strip_prefix(app).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
    }

    /// The fields the user can see and change: all but the credentials.
    pub fn visible_fields(&self) -> impl Iterator<Item = &Field> {
        self.fields.iter().filter(|f| f.kind != FieldKind::Credential)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairError {
    /// Type it again.
    WrongCode,
    /// Start over.
    Failed(String),
}

/// What a finished pairing leaves in the driver's setup, by field key.
pub type Paired = Vec<(&'static str, String)>;

/// A pairing under way: the device is showing its code, or r3cui is to show `shown`.
pub trait Pairer: Send {
    /// The code to show, for a `Pairing::Shown`. `finish` is then called at once, with no code, and waits for the
    /// approval; dropping it gives the pairing up.
    fn shown(&self) -> Option<ShownCode> {
        None
    }
    fn finish<'a>(&'a mut self, code: &'a str) -> Pin<Box<dyn Future<Output = Result<Paired, PairError>> + Send + 'a>>;
}

pub type PairStart = Pin<Box<dyn Future<Output = Result<Box<dyn Pairer>, PairError>> + Send>>;

pub type Targets<'a> = Pin<Box<dyn Future<Output = Vec<Target>> + Send + 'a>>;

/// Finds a picture: where it is to be fetched, or itself as a `data:` address. `None` when there is none.
pub type Picture = Pin<Box<dyn Future<Output = Result<Option<String>, NoAnswer>> + Send>>;

/// Whoever was asked did not answer, so it may be worth asking again. That there is none is an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

/// A channel to go to in the TV app that is in front on a box. How it gets there is the box's: some take digits, others
/// have none and are led through the app's own list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tune {
    /// Its number in the group that is open in the app, from 1.
    pub number: u32,
    /// How far down the app's list it is from the one that is on; up when negative. `None` while that one is not known.
    pub steps: Option<i32>,
    pub list: AppList,
}

/// How it is with the app's own list of channels, where a box is led through that.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AppList {
    /// Nobody knows what opens the one of this app, or how fast it follows.
    #[default]
    Unknown,
    /// Back opens it, and it is not up yet.
    OpensByBack,
    /// It is up, and follows fast.
    Up,
}

/// A box that opens links in its apps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkBox {
    pub id: String,
    pub name: String,
    /// Where it is reached, as set up.
    pub address: String,
    /// It is the one the user watches: what the input on now is about, which has its buttons or is called after it, or the
    /// last input that was about a box. Of one box at most.
    pub watched: bool,
    /// Whose playback is to be shown of what plays there, by name, as set up.
    pub viewer: Option<String>,
    /// The library of the app in front is there beside this box's own screen: its titles go here, whatever its setup says.
    pub here: bool,
    /// `Provides::digits`.
    pub digits: bool,
}

impl LinkBox {
    pub fn spot(&self) -> Spot {
        Spot::new(&self.address, &self.name)
    }
}

/// What a box shows, kept up to date for as long as this is held. It ends when the box's driver does.
pub struct Showing {
    pub stage: watch::Receiver<Stage>,
    /// Lets the box go again once dropped.
    pub held: Box<dyn std::any::Any + Send + Sync>,
}

/// The boxes set up, through their own drivers.
pub trait Links: Send + Sync {
    /// The boxes that can be told.
    fn boxes(&self) -> Vec<LinkBox>;
    /// Opens a link on the box `id`, or gives the reason why not, in words for the user: `silo://play/…` starts a title in
    /// its app, whether or not that is open. `None` when that box is gone.
    fn open(&self, id: &str, link: &str) -> Option<Answer<()>>;
    /// The app in front on the box `id`, as far as it is known.
    fn front(&self, _id: &str) -> Option<App> {
        None
    }
    /// Looks at what the box `id` shows, for a driver whose app says nothing of itself. `None` when that box is gone.
    fn look(&self, _id: &str) -> Option<Showing> {
        None
    }
    /// Presses a key on the box `id`. `false` when that box is gone.
    fn press(&self, _id: &str, _key: RemoteKey) -> bool {
        false
    }
    /// Goes to a channel in the TV app in front on the box `id`, or gives the reason why not. `None` when that box is gone,
    /// or knows no way.
    fn tune(&self, _id: &str, _to: Tune) -> Option<Answer<()>> {
        None
    }
}

/// A running driver.
pub trait Driver: Send + Sync {
    fn spec(&self) -> &'static Spec;
    fn status(&self) -> watch::Receiver<Status>;
    fn volume(&self, _target: &str) -> Option<VolumePort> {
        None
    }
    fn source(&self, _target: &str) -> Option<SourcePort> {
        None
    }
    fn power(&self, _target: &str) -> Option<PowerPort> {
        None
    }
    fn voice(&self, _target: &str) -> Option<VoicePort> {
        None
    }
    /// The air conditioner its setup names.
    fn climate(&self) -> Option<ClimatePort> {
        None
    }
    /// What it makes of the sound, for an AV receiver: that has a page of its own, with its volume and its inputs.
    fn sound(&self) -> Option<watch::Receiver<Sound>> {
        None
    }
    /// The lamps it switches.
    fn lights(&self) -> Option<LightsPort> {
        None
    }

    /// Hands over the channels the user keeps of its list, in their order: by what each is known by (`LibraryItem::target`).
    fn keep(&self, _favourites: Vec<Target>) {}
    /// Where text for the box goes.
    fn typing(&self) -> Option<TypingPort> {
        None
    }
    /// `target` is a script, button or scene from `targets`.
    fn activate(&self, _target: &str) -> Option<ActivatePort> {
        None
    }
    fn remote(&self) -> Option<mpsc::UnboundedSender<RemoteKey>> {
        None
    }
    /// Who takes the keys this one has nothing for, or nobody.
    fn spare_keys(&self, _to: Option<mpsc::UnboundedSender<RemoteKey>>) {}
    fn ui(&self) -> Option<UiPort> {
        None
    }
    /// Starts pairing, for a driver whose spec has `pairing`.
    fn pair(&self) -> Option<PairStart> {
        None
    }
    fn key_light(&self) -> Option<watch::Receiver<Option<KeyLight>>> {
        None
    }
    /// Credentials the driver has renewed by itself, for its setup to keep. It goes on running with them.
    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        None
    }
    /// For a driver whose keys are taught: learns the next key pressed on another remote.
    fn learn(&self) -> Option<Lesson> {
        None
    }
    /// Sends the code its setup keeps for the key `id`.
    fn try_key(&self, _id: &str) -> Option<Trial> {
        None
    }
    /// The remote's own infrared, for a driver that sends with it: handed over as the remote's core comes and goes.
    fn infrared(&self, _remote: Option<Arc<dyn crate::infrared::Infrared>>) {}
    /// The remote's own activities, for a driver that offers them or sends with them: handed over as `infrared` is.
    fn activities(&self, _remote: Option<Arc<dyn crate::activities::Activities>>) {}
    /// The activity this device is watched with, by its name as it is now, where the user picked one: that has its screen and
    /// its keys unless something else is set.
    fn activity(&self) -> Option<String> {
        None
    }
    /// Opens a link in the app that takes it, waking the box up first; for a driver whose spec provides `links`. `None`
    /// while it is not set up.
    fn open_link(&self, _link: &str) -> Option<Answer<()>> {
        None
    }
    /// Opens an app out of `targets`, by its id there, waking the box up first, or gives the reason why not, in words for
    /// the user. `None` while the box is not set up, or when it opens none.
    fn open_app(&self, _target: &str) -> Option<Answer<()>> {
        None
    }
    /// Goes to a channel in the TV app in front, for a box with keys for that. It ends once they are pressed: that the app
    /// went there is seen by what it then plays.
    fn tune(&self, _to: Tune) -> Option<Answer<()>> {
        None
    }
    /// The boxes that open links, for a driver whose own app runs on one.
    fn links(&self, _boxes: Arc<dyn Links>) {}
    /// The inputs that are on, by name, for a driver that can have several on at once, as activities can.
    fn inputs_on(&self) -> Option<watch::Receiver<Vec<String>>> {
        None
    }
    /// Whether what was asked for here is still being done, such as the steps that bring an activity on.
    fn under_way(&self) -> Option<watch::Receiver<bool>> {
        None
    }
    /// How far what this remote last asked for has got, for a driver that takes several steps to it. One that failed is
    /// said until something else is asked for.
    fn progress(&self) -> Option<watch::Receiver<Option<Progress>>> {
        None
    }
    /// The mark shown for `input` while this driver fills its slot; by default the driver's own, empty for none.
    fn mark(&self, _input: &str) -> &'static str {
        self.spec().icon
    }
    /// What an app out of `targets` is really called, by its id there, when it was `called` something else by a guess.
    fn app_name(&self, _target: &str, _called: &str) -> Option<String> {
        None
    }
    /// The same for one that is pinned, which nobody but the box, the app's store or a guess can have `called` anything.
    fn pinned_name(&self, target: &str, called: &str) -> Option<String> {
        self.app_name(target, called)
    }
    /// Goes up as it learns what apps are called, so that `app_name` may know more.
    fn learned(&self) -> Option<watch::Receiver<u64>> {
        None
    }
    /// The icon of an app out of `targets`, by its id there. `None` when this driver knows of none.
    fn app_icon(&self, _target: &str) -> Option<Picture> {
        None
    }
    /// What a target field of this driver can point at, for the pickers.
    fn targets(&self, _kind: TargetKind) -> Targets<'_> {
        Box::pin(async { Vec::new() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_carries_the_trademark_and_the_name_does_not() {
        let spec = |trademark| Spec { id: "x", name: "Box", trademark, icon: "", fields: &[], address: None, provides: Provides::NOTHING, pairing: None, many: false, taught: None, apps: &[] };
        let titles = [Trademark::None, Trademark::Unregistered, Trademark::Registered].map(|t| spec(t).title());
        assert_eq!(titles, ["Box".to_string(), "Box™".into(), "Box®".into()]);
        assert_eq!(spec(Trademark::Registered).name, "Box");
    }

    #[test]
    fn a_driver_speaks_for_its_apps_and_those_made_of_them() {
        let spec = Spec { id: "x", name: "X", trademark: Trademark::None, icon: "", fields: &[], address: None, provides: Provides::NOTHING, pairing: None, many: false, taught: None, apps: &["org.example.tv"] };
        let told = ["org.example.tv", "org.example.tv.nvidia", "org.example.tvguide", "org.example", ""].map(|id| spec.speaks_for(id));
        assert_eq!(told, [true, true, false, false, false]);
    }

    #[test]
    fn media_runs_on_unless_paused() {
        let t = Instant::now();
        let mut m = Media { position: Duration::from_secs(10), measured_at: t, total: Duration::from_secs(12), ..Media::titled("x") };
        assert_eq!(m.position_at(t + Duration::from_secs(1)), Duration::from_secs(11));
        assert_eq!(m.position_at(t + Duration::from_secs(9)), Duration::from_secs(12), "stops at the end");
        m.paused = true;
        assert_eq!(m.position_at(t + Duration::from_secs(1)), Duration::from_secs(10));
        (m.paused, m.total) = (false, Duration::ZERO);
        assert_eq!(m.position_at(t + Duration::from_secs(9)), Duration::from_secs(19), "a live one runs on");
        m.position = Duration::ZERO;
        assert_eq!(m.position_at(t + Duration::from_secs(9)), Duration::ZERO, "one that says neither is not given a time");
    }
}
