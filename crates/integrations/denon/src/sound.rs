//! What the receiver makes of the sound: what it can be told to play in, what it says it plays in, and its speaker presets.

use crate::commands::COMMANDS;
use crate::state::State;
use r3cui_sdk::api::{Sound, SoundMode, Target};

const MODE: &str = "command.sound.";
const PRESET: &str = "command.preset.";
/// For a key alone: on its page each has a row.
const NEXT: &str = "command.sound.next";
const QUICK: [&str; 4] = ["command.sound.movie", "command.sound.music", "command.sound.game", "command.sound.direct"];

/// Its own words that are more than a word in capitals.
const WORDS: [(&str, &str); 6] = [("AURO3D", "Auro-3D"), ("AURO2DSURR", "Auro-2D Surround"), ("DSUR", "DSur"), ("MCH", "Multi-channel"), ("MSTR", "Master"), ("TRUEHD", "TrueHD")];
/// And those that are written so.
const CAPITALS: [&str; 10] = ["AAC", "DD", "DS", "DSD", "DTS", "ES", "HD", "IMAX", "PCM", "PLII"];

/// What it says it plays in, for people: `DOLBY ATMOS` is "Dolby Atmos", and `DTS:X MSTR` "DTS:X Master".
fn plain(said: &str) -> String {
    let word = |w: &str| {
        let is_short = w.len() < 2 || CAPITALS.contains(&w) || w.bytes().any(|b| b.is_ascii_digit());
        match WORDS.iter().find(|(own, _)| *own == w) {
            Some((_, written)) => (*written).to_string(),
            None if is_short => w.into(),
            None => w.char_indices().map(|(i, c)| if i == 0 { c } else { c.to_ascii_lowercase() }).collect(),
        }
    };
    let (mut out, mut rest) = (String::new(), said);
    while let Some(first) = rest.chars().next() {
        let is_word = first.is_alphanumeric();
        let end = rest.find(|c: char| c.is_alphanumeric() != is_word).unwrap_or(rest.len());
        out.push_str(&if is_word { word(&rest[..end]) } else { rest[..end].to_string() });
        rest = &rest[end..];
    }
    out
}

pub(crate) fn of(s: &State) -> Sound {
    let all = |group: &'static str| COMMANDS.iter().filter(move |(id, ..)| id.starts_with(group) && *id != NEXT);
    let target = |id: &str, name: &str| Target { id: id.into(), name: name.trim_start_matches("Sound: ").into() };
    let about = |id: &str| match id {
        "command.sound.auto" => "As the film or song has it",
        "command.sound.pure_direct" => "Display off",
        _ => "",
    };
    Sound {
        now: plain(&s.sound),
        modes: all(MODE).map(|(id, name, _)| SoundMode { target: target(id, name), about: about(id), quick: QUICK.contains(id) }).collect(),
        mode: all(MODE).position(|(.., line)| line.strip_prefix("MS") == Some(&s.sound)),
        presets: s.preset.iter().flat_map(|_| all(PRESET)).map(|(id, name, _)| target(id, name)).collect(),
        preset: s.preset.map(|n| usize::from(n) - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_words_are_written_as_people_do() {
        let all = ["DOLBY ATMOS", "DOLBY AUDIO-DD+ +DSUR", "DTS:X MSTR", "DTS HD MSTR", "AURO3D", "MCH STEREO", "MULTI CH IN", "NEURAL:X", "PURE DIRECT", "DOLBY PL2X C", "É-", ""];
        assert_eq!(all.map(plain), ["Dolby Atmos", "Dolby Audio-DD+ +DSur", "DTS:X Master", "DTS HD Master", "Auro-3D", "Multi-channel Stereo", "Multi Ch In", "Neural:X", "Pure Direct", "Dolby PL2X C", "É-", ""]);
    }

    #[test]
    fn only_a_mode_it_names_itself_is_known_to_be_on() {
        let on = |sound: &str| {
            let s = of(&State { sound: sound.into(), ..State::default() });
            s.mode.map(|i| s.modes[i].target.name.clone())
        };
        assert_eq!(["STEREO", "PURE DIRECT", "DOLBY ATMOS", ""].map(on), [Some("Stereo".into()), Some("Pure Direct".into()), None, None]);
        let s = of(&State { preset: Some(2), ..State::default() });
        assert_eq!((s.modes.len(), s.modes.iter().filter(|m| m.quick).count(), s.modes[0].target.name.as_str()), (11, 4, "Auto"));
        assert_eq!((s.presets.len(), s.preset, of(&State::default()).presets.len()), (2, Some(1), 0));
    }
}
