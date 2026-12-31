//! The activities set up in the remote's own web configurator: its core keeps them, and runs their steps. The app hands
//! them to the driver that offers them (`Driver::activities`); what is made of them is the driver's.

pub use crate::infrared::Answer;
use std::time::{Duration, Instant};
use tokio::sync::watch;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    pub id: String,
    pub name: String,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum State {
    /// The core does not say.
    #[default]
    Unknown,
    Off,
    /// Asked for, and not taken up by the core yet.
    Asked,
    /// Its steps are being run, to start it or to turn it off.
    Running(Step),
    On,
    /// Its steps were stopped on request, which leaves what they switch as it was then.
    Stopped,
    /// Its steps ended early, which leaves what they switch as it was then; `why` in words for the user.
    Failed { at: Step, why: String },
}

/// Where in its steps an activity is; all of it empty while the core has not said.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Step {
    /// From 1.
    pub index: u32,
    pub of: u32,
    /// What the step switches, by name; empty for a pause.
    pub device: String,
}

/// Something in an activity that can be sent codes, such as a box that knows only infrared.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Device {
    pub id: String,
    /// The codes it can be sent, in the core's words or the user's own (`NUMPAD_5`).
    pub codes: Vec<String>,
    /// The activity's buttons that are for it, by the core's names (`CHANNEL_UP`).
    pub buttons: Vec<String>,
}

/// A media player in an activity, as the integration it belongs to tells the core of it: one set up in the web configurator, and
/// none of ours.
#[derive(Debug, Clone, PartialEq)]
pub struct Player {
    pub id: String,
    pub name: String,
    pub plays: Plays,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Where its picture is, or the picture itself in a `data:` address.
    pub picture: String,
    pub is_music: bool,
    pub position: Duration,
    /// When `position` was true.
    pub measured_at: Instant,
    /// Zero when it is not known.
    pub length: Duration,
    /// It can be told to pause, itself or by what the activity has on that key, and to go to another place.
    pub pauses: bool,
    pub seeks: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Plays {
    /// Its integration does not reach it, or is not signed in.
    Away,
    /// It is off, or has nothing on.
    #[default]
    Nothing,
    Playing,
    Paused,
}

/// What a player can be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Play {
    /// To pause, or to go on.
    Pause,
    /// To go to this place.
    Seek(Duration),
}

/// The activities as the core lists them, by name: none until it has, or why it did not.
pub type List = Option<Result<Vec<Activity>, String>>;

/// What each is called, in the list's order. Inputs go by their names, so two alike are told apart by a number.
pub fn names(list: &[Activity]) -> Vec<String> {
    let mut names: Vec<String> = Vec::with_capacity(list.len());
    for a in list {
        let numbered = (2..).map(|n| format!("{} ({n})", a.name));
        let name = std::iter::once(a.name.clone()).chain(numbered).find(|n| !names.contains(n));
        names.extend(name);
    }
    names
}

pub trait Activities: Send + Sync {
    fn list(&self) -> watch::Receiver<List>;
    /// Changes when what is in an activity, or on its buttons, may be another than before.
    fn edits(&self) -> watch::Receiver<u64>;
    /// Runs the steps that start it, or those that turn it off. The list says how that goes, from `State::Asked` on: it
    /// has it by the time this returns. The answer is only whether the core would.
    fn set(&self, id: &str, on: bool) -> Answer<()>;
    /// Sends what the activity has on `button`, by the core's name for it (`DPAD_UP`). Whether it has anything on it.
    fn press(&self, id: &str, button: &str) -> Answer<bool>;
    /// What is in the activity, and which codes each can be sent.
    fn devices(&self, id: &str) -> Answer<Vec<Device>>;
    /// Sends a device one of its codes, whether or not its activity is on.
    fn send(&self, device: &str, code: &str) -> Answer<()>;
    /// The players in the activity that is followed; `None` until they were read.
    fn players(&self) -> watch::Receiver<Option<Vec<Player>>> {
        watch::channel(None).1
    }
    /// Whose players to follow from now on: this activity's, or nobody's.
    fn follow(&self, _id: Option<&str>) {}
    fn play(&self, _player: &str, _what: Play) -> Answer<()> {
        Box::pin(async { Ok(()) })
    }
}
