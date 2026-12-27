//! The receiver's inputs. Each has a code, which port 23 knows it by, a name the web server knows it by, and the name the
//! user gave it.

use std::collections::HashMap;

/// An input as the receiver has it set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    /// `SAT/CBL`: what follows `SI` to select it.
    pub code: String,
    /// What the user calls it.
    pub name: String,
    /// It was not hidden in the receiver's setup.
    pub used: bool,
}

/// The web server's names of inputs whose codes are not the same.
const CODES: [(&str, &str); 23] = [
    ("CBL/SAT", "SAT/CBL"),
    ("Blu-ray", "BD"),
    ("Media Player", "MPLAY"),
    ("TV AUDIO", "TV"),
    ("AUX", "AUX1"),
    ("iPod/USB", "USB/IPOD"),
    ("Bluetooth", "BT"),
    ("NETWORK", "NET"),
    ("Online Music", "NET"),
    ("Tuner", "TUNER"),
    ("FM", "TUNER"),
    ("HD Radio", "HDRADIO"),
    ("Favorites", "FAVORITES"),
    ("Flickr", "FLICKR"),
    ("Internet Radio", "IRADIO"),
    ("Media Server", "SERVER"),
    ("Spotify", "SPOTIFY"),
    ("SpotifyConnect", "SPOTIFY"),
    ("Pandora", "PANDORA"),
    ("SiriusXM", "SIRIUSXM"),
    ("Last.fm", "LASTFM"),
    ("Napster", "NAPSTER"),
    ("M-XPort", "M-XPORT"),
];

/// What to call an input nobody named: those the network player goes to by itself are in no list.
const NAMES: [(&str, &str); 20] = [
    ("SAT/CBL", "CBL/SAT"),
    ("BD", "Blu-ray"),
    ("MPLAY", "Media Player"),
    ("TV", "TV Audio"),
    ("GAME", "Game"),
    ("PHONO", "Phono"),
    ("TUNER", "Tuner"),
    ("HDRADIO", "HD Radio"),
    ("NET", "Network"),
    ("BT", "Bluetooth"),
    ("USB/IPOD", "iPod/USB"),
    ("FAVORITES", "Favorites"),
    ("FLICKR", "Flickr"),
    ("IRADIO", "Internet Radio"),
    ("IRP", "Internet Radio"),
    ("SERVER", "Media Server"),
    ("SPOTIFY", "Spotify"),
    ("PANDORA", "Pandora"),
    ("SIRIUSXM", "SiriusXM"),
    ("LASTFM", "Last.fm"),
];

/// The inputs the receiver plays from the network, from Bluetooth or from a USB stick: its screen says what.
const NETWORK: [&str; 17] = ["NET", "BT", "USB/IPOD", "USB", "IPOD", "USB DIRECT", "IPOD DIRECT", "FAVORITES", "FLICKR", "IRADIO", "IRP", "SERVER", "SPOTIFY", "PANDORA", "SIRIUSXM", "LASTFM", "NAPSTER"];

/// The code of an input the web server calls `func`.
pub(crate) fn code(func: &str) -> &str {
    CODES.iter().find(|(f, _)| *f == func).map_or(func, |(_, code)| code)
}

pub(crate) fn plain_name(code: &str) -> &str {
    NAMES.iter().find(|(c, _)| *c == code).map_or(code, |(_, name)| name)
}

/// What the input `code` is called, whether it is listed or not.
pub(crate) fn name(all: &[Input], code: &str) -> String {
    all.iter().find(|i| i.code == code).map_or_else(|| plain_name(code).to_string(), |i| i.name.clone())
}

pub(crate) fn is_network(code: &str) -> bool {
    NETWORK.contains(&code)
}

/// Every input once, by its code, and no two by the same name: those go by their plain names.
pub(crate) fn tidy(all: Vec<Input>) -> Vec<Input> {
    let mut out: Vec<Input> = Vec::with_capacity(all.len());
    for input in all {
        match out.iter_mut().find(|i| i.code == input.code) {
            Some(known) if !known.used && input.used => *known = input,
            Some(_) => {}
            None => out.push(input),
        }
    }
    let mut called: HashMap<String, usize> = HashMap::new();
    out.iter().filter(|i| i.used).for_each(|i| *called.entry(i.name.clone()).or_default() += 1);
    for input in &mut out {
        if input.name.is_empty() || called.get(&input.name).is_some_and(|n| *n > 1) {
            input.name = plain_name(&input.code).to_string();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(code: &str, name: &str, used: bool) -> Input {
        Input { code: code.into(), name: name.into(), used }
    }

    #[test]
    fn inputs_have_codes_of_their_own() {
        assert_eq!(["Blu-ray", "CBL/SAT", "NETWORK", "AUX", "AUX2", "GAME1"].map(code), ["BD", "SAT/CBL", "NET", "AUX1", "AUX2", "GAME1"]);
        assert!(is_network("SPOTIFY") && is_network("BT") && !is_network("BD") && !is_network("TUNER"));
    }

    #[test]
    fn an_input_in_no_list_still_has_a_name() {
        let all = [input("BD", "Shield", true)];
        assert_eq!(["BD", "SPOTIFY", "IRADIO", "8K"].map(|c| name(&all, c)), ["Shield", "Spotify", "Internet Radio", "8K"]);
    }

    #[test]
    fn two_by_one_name_go_by_their_plain_ones() {
        let all = tidy(vec![input("BD", "Player", true), input("DVD", "Player", true), input("GAME", "", true), input("AUX1", "AUX", false), input("AUX1", "Record player", true), input("CD", "Player", false)]);
        let got: Vec<_> = all.iter().map(|i| (i.code.as_str(), i.name.as_str(), i.used)).collect();
        assert_eq!(got, [("BD", "Blu-ray", true), ("DVD", "DVD", true), ("GAME", "Game", true), ("AUX1", "Record player", true), ("CD", "CD", false)]);
    }
}
