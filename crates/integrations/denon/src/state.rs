use crate::inputs::{self, Input};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    Connecting,
    Up,
    /// It is there and takes no connection: many receivers have room for one, which another program may hold.
    Refused,
    Down,
}

/// Whose receiver it is: a few keys have other codes on a Marantz.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Brand {
    #[default]
    Denon,
    Marantz,
}

/// What the network player plays, as its screen shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Where its cover is; empty when the receiver's web server does not answer.
    pub cover: String,
    pub since: Instant,
}

/// What the receiver last told of its main zone. It is kept over a lost connection, but for the track.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub link: Link,
    pub brand: Brand,
    pub on: Option<bool>,
    /// 0 to 980 tenths, in steps of 5; 800 is 0 dB.
    pub volume: Option<i32>,
    /// The highest level allowed, when one is set.
    pub limit: Option<i32>,
    pub muted: bool,
    /// The input on now, by its code.
    pub input: Option<String>,
    pub inputs: Vec<Input>,
    /// The sound it plays in, in its own words; empty until it has said so.
    pub sound: String,
    /// The speaker preset, 1 or 2; never said by a receiver that has none.
    pub preset: Option<u8>,
    /// The receiver's own menu is on the TV.
    pub menu: bool,
    pub track: Option<Track>,
    /// As far as the keys pressed here tell: the receiver does not say.
    pub paused: bool,
}

impl State {
    /// What the input on now is called.
    pub fn input_name(&self) -> Option<String> {
        self.input.as_deref().map(|code| inputs::name(&self.inputs, code))
    }

    /// Whether the input on now is one the receiver's own network player fills.
    pub(crate) fn on_network(&self) -> bool {
        self.on == Some(true) && self.input.as_deref().is_some_and(inputs::is_network)
    }
}
