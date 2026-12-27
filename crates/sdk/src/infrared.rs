//! Infrared as the remote itself does it: with its own emitter, and with the docks and blasters its core knows. The app
//! hands it to the drivers that send with it (`Driver::infrared`); what a code means is theirs.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;

/// How a code is written. The remote's core takes both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Unfolded Circle's own: `<protocol>;<hex code>;<bits>;<repeats>`, as a dock hears it.
    Hex,
    /// Pronto hex, raw: `0000 006D 0022 0002 …`.
    Pronto,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Self::Hex => "HEX",
            Self::Pronto => "PRONTO",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Hex, Self::Pronto].into_iter().find(|f| f.name().eq_ignore_ascii_case(name))
    }
}

/// One key's code. As text it is its format and itself: `HEX:3;0x20DF10EF;32;0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub format: Format,
    pub value: String,
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.format.name(), self.value)
    }
}

impl FromStr for Code {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let (format, value) = text.split_once(':').ok_or(())?;
        let format = Format::named(format).ok_or(())?;
        Some(Self { format, value: value.trim().to_string() }).filter(|c| !c.value.is_empty()).ok_or(())
    }
}

/// Something that sends infrared: the remote, a dock, a blaster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emitter {
    pub id: String,
    pub name: String,
    /// It is the remote itself, which only reaches what it is pointed at.
    pub own: bool,
    /// It is there to send.
    pub up: bool,
    /// It can also hear another remote.
    pub learns: bool,
    pub ports: Vec<Port>,
}

/// One output of an emitter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub id: String,
    pub name: String,
}

/// An answer, or why there is none, in words for the user.
pub type Answer<T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send>>;

pub trait Infrared: Send + Sync {
    fn emitters(&self) -> Answer<Vec<Emitter>>;
    /// `port` is one of the emitter's, or its usual output.
    fn send(&self, emitter: &str, port: Option<&str>, code: &Code) -> Answer<()>;
    /// Waits for one key of another remote. Dropping it ends the learning.
    fn learn(&self, emitter: &str) -> Answer<Code>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_back_as_it_was_written() {
        let dock = Code { format: Format::Hex, value: "3;0x20DF10EF;32;0".into() };
        assert_eq!(dock.to_string(), "HEX:3;0x20DF10EF;32;0");
        assert_eq!(dock.to_string().parse(), Ok(dock));
        assert_eq!("pronto: 0000 006D".parse(), Ok(Code { format: Format::Pronto, value: "0000 006D".into() }));
        for none in ["", "HEX", "HEX:", "RAW:1", "0000 006D"] {
            assert_eq!(none.parse::<Code>(), Err(()), "{none:?}");
        }
    }
}
