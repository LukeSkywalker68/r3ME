//! A playlist as TV apps take it: extended M3U, with each channel's group, logo and the name the guide has for it.

use crate::Channel;
use std::io::{BufRead, BufReader, Read, Result};

/// Lists run to tens of thousands of channels, films among them. Longer than this is none.
const MAX_BYTES: u64 = 96 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Playlist {
    /// Where the list says its guide is.
    pub guide: Option<String>,
    /// The groups, in the order they first come.
    pub groups: Vec<String>,
    /// The channels of the group asked for, or of the first one.
    pub channels: Vec<Channel>,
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

/// Reads a list line by line, and keeps only the channels of `group`.
pub fn read(from: &mut dyn Read, group: Option<&str>) -> Result<Playlist> {
    let mut list = Playlist::default();
    let mut lines = BufReader::with_capacity(64 << 10, from.take(MAX_BYTES));
    let (mut raw, mut next): (Vec<u8>, Option<(String, Channel)>) = (Vec::new(), None);
    let mut wanted = group.map(str::to_string);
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
            if !list.groups.contains(&group) {
                list.groups.push(group.clone());
            }
            if *wanted.get_or_insert_with(|| group.clone()) == group {
                list.channels.push(channel);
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
        read(&mut LIST.as_bytes(), group).unwrap().channels.into_iter().map(|c| c.name).collect()
    }

    #[test]
    fn a_list_gives_its_groups_and_the_channels_of_one() {
        let list = read(&mut LIST.as_bytes(), None).unwrap();
        assert_eq!(list.groups, ["Films, new", "Sport"]);
        assert_eq!(list.guide.as_deref(), Some("http://tv.example/guide.xml"));
        assert_eq!(list.channels[0], Channel { name: "US: One (East)".into(), logo: "http://tv.example/1.png".into(), guide: "one.x".into() });
        assert_eq!(names(None), ["US: One (East)", "Two, too"], "the first group, while none is set");
        assert_eq!(names(Some("Sport")), ["Rowing", "Four"]);
        assert!(names(Some("Gone")).is_empty());
    }

    #[test]
    fn what_is_no_list_gives_nothing() {
        for text in ["", "<html>Sign in</html>", "#EXTM3U\n"] {
            assert_eq!(read(&mut text.as_bytes(), None).unwrap(), Playlist::default(), "{text}");
        }
    }
}
