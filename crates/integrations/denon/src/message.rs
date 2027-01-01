//! What the receiver says on port 23, one line at a time.

/// A line that means something here. Everything else, such as what the other zones do, is `Other`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Message<'a> {
    /// The whole receiver: on, or in standby.
    Power(bool),
    MainZone(bool),
    /// In tenths, 0 to 980.
    Volume(i32),
    /// The highest level allowed; none when none is set.
    Limit(Option<i32>),
    Muted(bool),
    Input(&'a str),
    /// The sound it plays in: said when that is changed, and when another film or song brings one.
    Sound(&'a str),
    /// The speaker preset, 1 or 2.
    Preset(u8),
    Menu(bool),
    /// What the user calls an input.
    Named { code: &'a str, name: &'a str },
    NamedEnd,
    /// Whether an input is used, or hidden in the receiver's setup.
    Used { code: &'a str, used: bool },
    UsedEnd,
    /// One line of the network player's screen.
    Screen { line: u8, text: &'a str },
    Other,
}

const TOP: i32 = 980;

pub(crate) fn parse(line: &str) -> Message<'_> {
    parsed(line).unwrap_or(Message::Other)
}

fn parsed(line: &str) -> Option<Message<'_>> {
    let after = |prefix: &str| line.strip_prefix(prefix);
    Some(match line {
        "PWON" => Message::Power(true),
        "PWSTANDBY" | "PWOFF" => Message::Power(false),
        "ZMON" => Message::MainZone(true),
        "ZMOFF" | "ZMSTANDBY" => Message::MainZone(false),
        "MUON" => Message::Muted(true),
        "MUOFF" => Message::Muted(false),
        "MNMEN ON" => Message::Menu(true),
        "MNMEN OFF" => Message::Menu(false),
        "SSFUN END" => Message::NamedEnd,
        "SSSOD END" => Message::UsedEnd,
        _ => {
            if let Some(level) = after("MV") {
                // `MVMAX` is no limit the user set, and not said reliably.
                Message::Volume(tenths(level)?)
            } else if let Some(limit) = after("SSVCTZMALIM") {
                Message::Limit(limit.trim().parse::<f32>().ok().map(|l| (l as i32).clamp(0, TOP / 10)))
            } else if let Some(named) = after("SSFUN") {
                let (code, name) = named.split_once(' ').unwrap_or((named, ""));
                Message::Named { code, name: name.trim() }
            } else if let Some(used) = after("SSSOD") {
                let (code, used) = used.split_once(' ')?;
                Message::Used { code, used: used.trim() != "DEL" }
            } else if let Some(input) = after("SI").map(str::trim).filter(|i| !i.is_empty()) {
                Message::Input(input)
            } else if let Some(preset) = after("SPPR") {
                Message::Preset(preset.trim().parse().ok().filter(|n| matches!(n, 1 | 2))?)
            } else if let Some(sound) = after("MS").map(str::trim) {
                // The shortcuts are told in the same place, and are no sound.
                Message::Sound(Some(sound).filter(|s| !s.is_empty() && !s.starts_with("QUICK") && !s.starts_with("SMART"))?)
            } else {
                let screen = after("NSE")?;
                let line = screen.chars().next()?.to_digit(10)? as u8;
                // The text may begin with a byte that is a flag for the line, and not part of it.
                Message::Screen { line, text: screen[1..].trim_matches(|c: char| c.is_control() || c.is_whitespace()) }
            }
        }
    })
}

/// `45` is 45.0 and `455` is 45.5; `--` and, on older receivers, `99` are silence.
fn tenths(level: &str) -> Option<i32> {
    let level = level.trim();
    if matches!(level, "--" | "---" | "99") {
        return Some(0);
    }
    let number: i32 = level.parse().ok().filter(|_| level.bytes().all(|b| b.is_ascii_digit()))?;
    match level.len() {
        1 | 2 => Some(number * 10),
        3 => Some(number),
        _ => None,
    }
    .map(|t| t.min(TOP))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_has_half_steps_and_a_bottom() {
        let level = |line| match parse(line) {
            Message::Volume(t) => Some(t),
            _ => None,
        };
        assert_eq!(["MV45", "MV455", "MV00", "MV--", "MV99", "MV98"].map(level), [Some(450), Some(455), Some(0), Some(0), Some(0), Some(980)]);
        assert_eq!(["MVMAX 98", "MVMAX 735", "MV", "MV4550", "MVUP"].map(level), [None; 5], "the top the receiver says is not the user's limit");
    }

    #[test]
    fn each_line_says_one_thing() {
        assert_eq!(["PWON", "PWSTANDBY", "ZMOFF", "MUON", "SISAT/CBL", "MNMEN ON"].map(parse), [Message::Power(true), Message::Power(false), Message::MainZone(false), Message::Muted(true), Message::Input("SAT/CBL"), Message::Menu(true)]);
        assert_eq!(["MSSTEREO", "MSDOLBY AUDIO-DD  ", "SPPR 2"].map(parse), [Message::Sound("STEREO"), Message::Sound("DOLBY AUDIO-DD"), Message::Preset(2)]);
        assert_eq!(["SSVCTZMALIM 070", "SSVCTZMALIM OFF"].map(parse), [Message::Limit(Some(70)), Message::Limit(None)]);
        for other in ["", "Z2ON", "Z2SITV", "Z2MU", "MS", "MSQUICK1", "MSSMART2 MEMORY", "SPPR 3", "CVFL 50", "PSDELAY 000", "SVOFF", "MNZST OFF", "NSE", "NSEx", "SSSODTV", "é"] {
            assert_eq!(parse(other), Message::Other, "{other:?}");
        }
    }

    #[test]
    fn names_and_hidden_inputs_are_listed() {
        assert_eq!(parse("SSFUNSAT/CBL Cable box  "), Message::Named { code: "SAT/CBL", name: "Cable box" });
        assert_eq!(parse("SSFUNGAME"), Message::Named { code: "GAME", name: "" });
        assert_eq!([parse("SSSODTV USE"), parse("SSSODPHONO DEL")], [Message::Used { code: "TV", used: true }, Message::Used { code: "PHONO", used: false }]);
        assert_eq!([parse("SSFUN END"), parse("SSSOD END")], [Message::NamedEnd, Message::UsedEnd]);
    }

    #[test]
    fn the_players_screen_comes_in_lines() {
        assert_eq!(parse("NSE0Now Playing HEOS"), Message::Screen { line: 0, text: "Now Playing HEOS" });
        assert_eq!(parse("NSE1\u{1}Für Elise \u{0}"), Message::Screen { line: 1, text: "Für Elise" });
        assert_eq!(parse("NSE2"), Message::Screen { line: 2, text: "" });
    }
}
