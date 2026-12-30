//! A playlist as TV apps take it: extended M3U, with each channel's group, logo and the name the guide has for it.

use crate::Channel;
use std::io::{BufRead, BufReader, Read, Result};

/// Lists run to tens of thousands of channels, films among them. Longer than this is none.
const MAX_BYTES: u64 = 96 << 20;
/// So many channels are kept when all groups are.
const MOST: usize = 60_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Playlist {
    /// Where the list says its guide is.
    pub guide: Option<String>,
    /// The groups, in the order they first come.
    pub groups: Vec<String>,
    /// The channels of each group, in the order of those. Of the others there are none when one was asked for.
    pub channels: Vec<Vec<Channel>>,
}

/// Films and series stand in some lists too. The TV apps have them in another place, not among the channels.
fn is_film(url: &str) -> bool {
    url.contains("/movie/") || url.contains("/series/")
}

/// The value of an attribute of an `#EXTINF` line: `tvg-id="one"`.
fn attribute<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let at = line.match_indices(name).find(|(i, _)| line[i + name.len()..].starts_with("=\"") && line[..*i].ends_with([' ', '\t']))?.0;
    line[at + name.len() + 2..].split('"').next().map(str::trim).filter(|v| !v.is_empty())
}

/// What stands after the last comma that is in no quotes: the name to show.
fn title(line: &str) -> &str {
    let mut quoted = false;
    let comma = line.char_indices().filter(|(_, c)| {
        quoted ^= *c == '"';
        *c == ',' && !quoted
    });
    comma.map(|(i, _)| i).next().map_or("", |i| line[i + 1..].trim())
}

/// Reads a list line by line, and keeps the channels of `group`, or else those of all.
pub fn read(from: &mut dyn Read, wanted: Option<&str>) -> Result<Playlist> {
    let mut list = Playlist::default();
    let mut lines = BufReader::with_capacity(64 << 10, from.take(MAX_BYTES));
    let (mut raw, mut next): (Vec<u8>, Option<(String, Channel)>) = (Vec::new(), None);
    let mut kept = 0;
    while lines.read_until(b'\n', &mut raw)? > 0 {
        let line = String::from_utf8_lossy(&raw).trim().trim_start_matches('\u{feff}').to_string();
        raw.clear();
        if line.starts_with("#EXTM3U") {
            list.guide = attribute(&line, "x-tvg-url").or_else(|| attribute(&line, "url-tvg")).map(|all| all.split(',').next().unwrap_or(all).trim().to_string());
        } else if line.starts_with("#EXTINF") {
            let own = title(&line);
            let name = if own.is_empty() { attribute(&line, "tvg-name").unwrap_or_default() } else { own };
            let channel = Channel { name: name.into(), logo: attribute(&line, "tvg-logo").unwrap_or_default().into(), guide: attribute(&line, "tvg-id").unwrap_or_default().into() };
            next = Some((attribute(&line, "group-title").unwrap_or_default().into(), channel));
        } else if let Some(name) = line.strip_prefix("#EXTGRP:") {
            if let Some((group, _)) = next.as_mut().filter(|(group, _)| group.is_empty()) {
                *group = name.trim().into();
            }
        } else if !line.is_empty() && !line.starts_with('#') {
            let Some((group, channel)) = next.take() else { continue };
            // Most of the time it is the one of the channel before.
            let at = list.groups.iter().rposition(|g| *g == group).unwrap_or_else(|| {
                list.groups.push(group);
                list.channels.push(Vec::new());
                list.groups.len() - 1
            });
            if wanted.map_or(kept < MOST && !is_film(&line), |wanted| wanted == list.groups[at]) {
                list.channels[at].push(channel);
                kept += 1;
            }
        }
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "\u{feff}#EXTM3U x-tvg-url=\"http://tv.example/guide.xml,http://other.example/x\" url-tvg=\"\"\r\n\
#EXTINF:-1 tvg-id=\"one.x\" tvg-name=\"One\" tvg-logo=\"http://tv.example/1.png\" tvg-chno=\"12\" group-title=\"Films, new\",US: One (East)\r\n\
http://tv.example/live/1.ts\r\n\
#EXTINF:-1 group-title=\"Sport\",Rowing\n#EXTVLCOPT:network-caching=1000\nhttp://tv.example/live/2.ts\n\
#EXTINF:-1 tvg-name=\"Two, too\" group-title=\"Films, new\",\nhttp://tv.example/live/3.ts\n\
#EXTINF:-1,Four\n#EXTGRP:Sport\nhttp://tv.example/live/4.ts\n\nhttp://tv.example/live/of-nothing.ts\n";

    fn names(group: Option<&str>) -> Vec<String> {
        read(&mut LIST.as_bytes(), group).unwrap().channels.into_iter().flatten().map(|c| c.name).collect()
    }

    #[test]
    fn a_list_gives_its_groups_and_their_channels() {
        let list = read(&mut LIST.as_bytes(), None).unwrap();
        assert_eq!(list.groups, ["Films, new", "Sport"]);
        assert_eq!(list.guide.as_deref(), Some("http://tv.example/guide.xml"));
        assert_eq!(list.channels[0][0], Channel { name: "US: One (East)".into(), logo: "http://tv.example/1.png".into(), guide: "one.x".into() });
        assert_eq!(list.channels.iter().map(|all| all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>()).collect::<Vec<_>>(), [["US: One (East)", "Two, too"], ["Rowing", "Four"]]);
        assert_eq!(names(Some("Sport")), ["Rowing", "Four"]);
        assert!(names(Some("Gone")).is_empty());
        let films = "#EXTINF:-1 group-title=\"Films\",Rain Man\nhttp://x/movie/me/secret/7.mkv\n#EXTINF:-1 group-title=\"Sport\",Rowing\nhttp://x/me/secret/8\n";
        let list = read(&mut films.as_bytes(), None).unwrap();
        assert_eq!((list.groups.len(), list.channels[0].len(), list.channels[1].len()), (2, 0, 1), "a film is no channel");
    }

    #[test]
    fn what_is_no_list_gives_nothing() {
        for text in ["", "<html>Sign in</html>", "#EXTM3U\n"] {
            assert_eq!(read(&mut text.as_bytes(), None).unwrap(), Playlist::default(), "{text}");
        }
    }
}
