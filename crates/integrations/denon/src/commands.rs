//! What a held key can be set to send, beside the keys and global control: the parts of the receiver's own remote that are
//! worth a key.

use crate::state::Brand;
use r3cui_sdk::api::Target;

/// Id, name, and what it says to the receiver.
pub(crate) const COMMANDS: [(&str, &str, &str); 25] = [
    ("command.sound.auto", "Sound: Auto", "MSAUTO"),
    ("command.sound.movie", "Sound: Movie", "MSMOVIE"),
    ("command.sound.music", "Sound: Music", "MSMUSIC"),
    ("command.sound.game", "Sound: Game", "MSGAME"),
    ("command.sound.dolby", "Sound: Dolby", "MSDOLBY DIGITAL"),
    ("command.sound.dts", "Sound: DTS", "MSDTS SURROUND"),
    ("command.sound.auro", "Sound: Auro-3D", "MSAURO3D"),
    ("command.sound.stereo", "Sound: Stereo", "MSSTEREO"),
    ("command.sound.all_stereo", "Sound: Multi-channel stereo", "MSMCH STEREO"),
    ("command.sound.direct", "Sound: Direct", "MSDIRECT"),
    ("command.sound.pure_direct", "Sound: Pure Direct", "MSPURE DIRECT"),
    ("command.sound.next", "Sound: Next mode", "MSRIGHT"),
    ("command.preset.1", "Speaker preset 1", "SPPR 1"),
    ("command.preset.2", "Speaker preset 2", "SPPR 2"),
    ("command.hdmi.1", "HDMI output 1", "VSMONI1"),
    ("command.hdmi.2", "HDMI output 2", "VSMONI2"),
    ("command.hdmi.auto", "HDMI output: Automatic", "VSMONIAUTO"),
    ("command.eco.auto", "Eco mode: Automatic", "ECOAUTO"),
    ("command.eco.on", "Eco mode: On", "ECOON"),
    ("command.eco.off", "Eco mode: Off", "ECOOFF"),
    ("command.display.next", "Display: Next brightness", "DIM SEL"),
    ("command.display.bright", "Display: Bright", "DIM BRI"),
    ("command.display.off", "Display: Off", "DIM OFF"),
    ("command.info", "Show information", "MNINF"),
    ("command.levels", "Speaker levels", "MNCHL"),
];

/// The receiver's own shortcuts, each an input with its sound: Quick Select on a Denon, Smart Select on a Marantz.
const QUICK: &str = "command.quick.";
const QUICKS: std::ops::RangeInclusive<u8> = 1..=5;

/// Everything there is to pick from.
pub(crate) fn list(brand: Brand) -> Vec<Target> {
    let word = if brand == Brand::Marantz { "Smart Select" } else { "Quick Select" };
    let quick = QUICKS.map(|n| Target { id: format!("{QUICK}{n}"), name: format!("{word} {n}") });
    quick.chain(COMMANDS.iter().map(|(id, name, _)| Target { id: (*id).into(), name: (*name).into() })).collect()
}

/// What the receiver is told for `id`.
pub(crate) fn line(id: &str, brand: Brand) -> Option<String> {
    if let Some(n) = id.strip_prefix(QUICK) {
        let n = n.parse().ok().filter(|n| QUICKS.contains(n))?;
        return Some(format!("{}{n}", if brand == Brand::Marantz { "MSSMART" } else { "MSQUICK" }));
    }
    COMMANDS.iter().find(|(known, ..)| *known == id).map(|(.., line)| (*line).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3cui_sdk::api::TargetKind;
    use std::collections::BTreeSet;

    #[test]
    fn every_command_listed_can_be_sent_and_each_has_an_id_and_a_name_of_its_own() {
        for brand in [Brand::Denon, Brand::Marantz] {
            let all = list(brand);
            assert!(all.iter().all(|t| t.id.split('.').next() == Some(TargetKind::Command.domain()) && line(&t.id, brand).is_some()));
            assert_eq!(all.iter().map(|t| &t.id).collect::<BTreeSet<_>>().len(), all.len());
            assert_eq!(all.iter().map(|t| &t.name).collect::<BTreeSet<_>>().len(), all.len());
        }
    }

    #[test]
    fn a_marantz_has_its_own_word_for_the_shortcuts() {
        assert_eq!((list(Brand::Denon)[0].name.as_str(), line("command.quick.1", Brand::Denon).as_deref()), ("Quick Select 1", Some("MSQUICK1")));
        assert_eq!((list(Brand::Marantz)[4].name.as_str(), line("command.quick.5", Brand::Marantz).as_deref()), ("Smart Select 5", Some("MSSMART5")));
        assert_eq!((line("command.quick.6", Brand::Denon), line("command.nothing", Brand::Denon), line("script.x", Brand::Denon)), (None, None, None));
    }
}
