//! The streamer's answers. Its fields drift between versions (a number here is a text there, a flag is `true` or 1), so
//! everything is read for what it means, and what is not there is simply not known.

use crate::wake::{self, Card};
use serde_json::Value;

/// A number, also one written as text (`"96000"`, `"912,99"`).
pub fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().replace(',', ".").parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

/// A text that says something.
pub fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn flag(v: &Value) -> Option<bool> {
    v.as_bool().or_else(|| number(v).map(|n| n != 0.0))
}

/// Whether this is the answer of an Eversolo to `getState`, and not of something else that has the port.
pub fn is_state(state: &Value) -> bool {
    ["state", "playType", "volumeData"].iter().any(|key| state.get(key).is_some())
}

/// The volume in the streamer's own steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loudness {
    pub now: i64,
    pub max: i64,
    pub muted: bool,
}

/// The top of r3cui's scale.
const FULL: i64 = 100;

impl Loudness {
    pub fn read(state: &Value) -> Option<Self> {
        let v = &state["volumeData"];
        // Spelled as they spell it.
        let (now, max) = (number(&v["currenttVolume"])? as i64, number(&v["maxVolume"])? as i64);
        (max > 0).then_some(Self { now: now.clamp(0, max), max, muted: flag(&v["isMute"]).unwrap_or(false) })
    }

    /// 0–100, to the nearest.
    pub fn level(&self) -> i32 {
        ((self.now * FULL * 2 + self.max) / (self.max * 2)) as i32
    }

    /// The step that `level` reads back from.
    pub fn step(level: i32, max: i64) -> i64 {
        (i64::from(level).clamp(0, FULL) * max * 2 + FULL) / (FULL * 2)
    }
}

/// An input or an output: what it is told by, and what people call it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Socket {
    pub tag: String,
    pub name: String,
    /// Its place in the list it is chosen from, which goes with the tag.
    pub index: usize,
}

/// What it can play from and to, and what is on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sockets {
    pub inputs: Vec<Socket>,
    pub input: Option<String>,
    /// Those in use on this model: the rest are listed switched off.
    pub outputs: Vec<Socket>,
}

impl Sockets {
    /// None when the answer holds no lists.
    pub fn read(lists: &Value) -> Option<Self> {
        let named = |list: Vec<&Value>| -> Vec<Socket> {
            let socket = |(index, v): (usize, &Value)| Some(Socket { tag: text(&v["tag"])?.replace('/', ""), name: text(&v["name"])?.to_string(), index });
            list.into_iter().enumerate().filter_map(socket).collect()
        };
        let inputs = named(lists["inputData"].as_array()?.iter().collect());
        // An output's place is counted among those switched on.
        let outputs = named(lists["outputData"].as_array().into_iter().flatten().filter(|o| flag(&o["enable"]) == Some(true)).collect());
        let on = number(&lists["inputIndex"]).filter(|i| *i >= 0.0).map(|i| i as usize);
        let input = inputs.iter().find(|i| Some(i.index) == on).map(|i| i.name.clone());
        Some(Self { inputs, input, outputs })
    }
}

/// Whether the streamer can be woken over the network, by its own account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waking {
    By(Card),
    /// It has that switched off.
    Never,
    Unsaid,
}

pub fn waking(state: &Value, model: Option<&Value>) -> Waking {
    let model = model.unwrap_or(&Value::Null);
    if flag(&model["ableRemoteBoot"]) == Some(false) {
        return Waking::Never;
    }
    let card = [&model["net_mac"], &state["deviceInfo"]["net_mac"]].into_iter().find_map(|v| wake::card(text(v)?));
    card.map_or(Waking::Unsaid, Waking::By)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_and_flags_are_read_in_either_form() {
        assert_eq!([json!(44100), json!("96000"), json!("912,99"), json!("flac"), json!(null)].map(|v| number(&v)), [Some(44100.0), Some(96000.0), Some(912.99), None, None]);
        assert_eq!([json!(true), json!(1), json!(0), json!("1"), json!("on")].map(|v| flag(&v)), [Some(true), Some(true), Some(false), Some(true), None]);
        assert_eq!([json!(" Load "), json!(" "), json!(3)].map(|v| text(&v).map(str::to_string)), [Some("Load".into()), None, None]);
    }

    #[test]
    fn every_level_reads_back_as_it_was_set() {
        for max in [100, 160, 200, 255] {
            for level in 0..=100 {
                let now = Loudness::step(level, max);
                assert_eq!(Loudness { now, max, muted: false }.level(), level, "{level} of 100 is {now} of {max}");
            }
        }
        // Fewer steps than levels: the nearest there is, and it stays there when it is set again.
        for level in 0..=100 {
            let there = Loudness { now: Loudness::step(level, 60), max: 60, muted: false }.level();
            assert!((there - level).abs() <= 1);
            assert_eq!(Loudness { now: Loudness::step(there, 60), max: 60, muted: false }.level(), there);
        }
    }

    #[test]
    fn the_volume_is_read_from_its_own_scale() {
        let read = |v: Value| Loudness::read(&json!({ "volumeData": v }));
        assert_eq!(read(json!({ "currenttVolume": 120, "maxVolume": 200, "isMute": false })).map(|l| (l.level(), l.muted)), Some((60, false)));
        assert_eq!(read(json!({ "currenttVolume": 0, "maxVolume": 200, "isMute": 1 })).map(|l| (l.level(), l.muted)), Some((0, true)));
        assert_eq!(read(json!({ "currenttVolume": 10, "maxVolume": 0 })), None);
        assert_eq!(read(json!({ "display": "0 dB", "isLock": true })), None, "some versions say it in decibels alone");
    }

    #[test]
    fn inputs_keep_their_places_and_outputs_are_counted_among_those_in_use() {
        let lists = json!({
            "inputIndex": 3,
            "inputData": [{ "tag": "XMOS", "name": "Internal player" }, { "tag": "", "name": "Nameless" }, { "tag": "BT", "name": "Bluetooth In" }, { "tag": "SPD/IF", "name": "Optical In" }],
            "outputIndex": 1,
            "outputData": [{ "tag": "XLR", "name": "BAL-XLR", "enable": true }, { "tag": "USB", "name": "USB DAC", "enable": false }, { "tag": "XLR/RCA", "name": "XLR/RCA", "enable": 1 }],
        });
        let s = Sockets::read(&lists).unwrap();
        let of = |list: &[Socket]| list.iter().map(|s| (s.tag.clone(), s.index)).collect::<Vec<_>>();
        assert_eq!(of(&s.inputs), [("XMOS".into(), 0), ("BT".into(), 2), ("SPDIF".into(), 3)]);
        assert_eq!(s.input.as_deref(), Some("Optical In"));
        assert_eq!(of(&s.outputs), [("XLR".into(), 0), ("XLRRCA".into(), 1)]);
        assert_eq!(Sockets::read(&json!({ "status": 805 })), None);
        assert_eq!(Sockets::read(&json!({ "inputIndex": -1, "inputData": [] })), Some(Sockets::default()));
    }

    #[test]
    fn it_is_woken_by_the_address_it_gives_unless_it_says_it_cannot_be() {
        let state = json!({ "deviceInfo": { "net_mac": "80:0A:80:5F:01:C2" } });
        let by = Waking::By([0x80, 0x0A, 0x80, 0x5F, 0x01, 0xC2]);
        assert_eq!(waking(&state, None), by);
        assert_eq!(waking(&Value::Null, Some(&json!({ "net_mac": "80:0A:80:5F:01:C2", "ableRemoteBoot": true }))), by);
        assert_eq!(waking(&state, Some(&json!({ "ableRemoteBoot": false }))), Waking::Never);
        assert_eq!(waking(&Value::Null, Some(&json!({ "model": "DMP-A6" }))), Waking::Unsaid);
    }
}
