//! What is on: the programmes of the channels shown, out of an XMLTV file or a server's own answers.

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read, Result};

/// Seconds since 1970, as clocks count them everywhere.
pub type Time = i64;

/// A guide for every channel of a provider can be very long. After so much of it, what was found has to do.
const MAX_BYTES: u64 = 400 << 20;
/// Kept: what is on now, and what comes in so many hours.
const AHEAD: Time = 12 * 3600;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Programme {
    pub title: String,
    pub from: Time,
    pub to: Time,
}

/// The programmes by channel (`Channel::guide`), each in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guide(BTreeMap<String, Vec<Programme>>);

impl Guide {
    pub fn put(&mut self, channel: &str, mut programmes: Vec<Programme>) {
        programmes.retain(|p| p.to > p.from && !p.title.is_empty());
        programmes.sort_by_key(|p| p.from);
        programmes.dedup_by_key(|p| p.from);
        self.0.insert(channel.into(), programmes);
    }

    /// What is on at `now`, and what comes after it.
    pub fn at(&self, channel: &str, now: Time) -> (Option<&Programme>, Option<&Programme>) {
        let all = self.0.get(channel).map(Vec::as_slice).unwrap_or_default();
        let on = all.iter().rev().find(|p| p.from <= now && now < p.to);
        (on, all.iter().find(|p| p.from > now))
    }

    /// Whether it says what is on at `now` for at least one channel.
    pub fn knows(&self, now: Time) -> bool {
        self.0.keys().any(|c| self.at(c, now).0.is_some())
    }

    /// When the next programme begins or ends on one of `channels`: until then nothing changes.
    pub fn next_change<'a>(&self, channels: impl Iterator<Item = &'a str>, now: Time) -> Option<Time> {
        channels.filter_map(|c| match self.at(c, now) {
            (Some(on), _) => Some(on.to),
            (None, next) => next.map(|n| n.from),
        }).min()
    }
}

/// Days from 1970 to a date, in the calendar everybody uses (Howard Hinnant's `days_from_civil`).
fn days(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let of_era = y - era * 400;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// `20261229213000 +0800`: the time as XMLTV writes it. Without a zone it is that of Greenwich.
pub fn time(text: &str) -> Option<Time> {
    let (stamp, zone) = text.trim().split_once(' ').unwrap_or((text.trim(), "+0000"));
    let two = |at: usize| stamp.get(at..at + 2).and_then(|t| t.parse::<i64>().ok());
    let (year, month, day) = (stamp.get(..4)?.parse::<i64>().ok()?, two(4)?, two(6)?);
    let of_day = two(8).unwrap_or(0) * 3600 + two(10).unwrap_or(0) * 60 + two(12).unwrap_or(0);
    let zone = zone.trim();
    let off = zone.get(1..5).and_then(|z| Some(z.get(..2)?.parse::<i64>().ok()? * 3600 + z.get(2..)?.parse::<i64>().ok()? * 60)).unwrap_or(0);
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then(|| days(year, month, day) * 86_400 + of_day - if zone.starts_with('-') { -off } else { off })
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let rest = tag.split_once(&format!(" {name}="))?.1;
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    rest[1..].split(quote).next()
}

/// Text out of XML, with its few signs written out.
pub fn plain(text: &str) -> String {
    let text = text.trim();
    let text = text.strip_prefix("<![CDATA[").and_then(|t| t.strip_suffix("]]>")).unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[1..].find([';', '&']).map(|end| end + 1).filter(|end| rest[*end..].starts_with(';')) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let sign = match &rest[1..end] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            code => code.strip_prefix('#').and_then(|n| n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |hex| u32::from_str_radix(hex, 16).ok())).and_then(char::from_u32),
        };
        match sign {
            Some(sign) => out.push(sign),
            None => out.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// Reads an XMLTV file as it comes, and keeps the next hours of `wanted` alone: the whole one may not fit in the remote.
pub fn read(from: &mut dyn Read, wanted: &HashSet<String>, now: Time) -> Result<Guide> {
    let mut all: BTreeMap<String, Vec<Programme>> = BTreeMap::new();
    let mut text = BufReader::with_capacity(64 << 10, from.take(MAX_BYTES));
    // Up to each `>`: a tag, and before it the text of the one it ends.
    let (mut raw, mut current, mut in_title) = (Vec::new(), None::<(String, Programme)>, false);
    while text.read_until(b'>', &mut raw)? > 0 {
        // Most of it is of channels nobody asked for, which is not worth a copy.
        if current.is_some() || raw.windows(10).any(|w| w == b"<programme") {
            let piece = String::from_utf8_lossy(&raw);
            let (before, tag) = piece.rfind('<').map_or((piece.as_ref(), ""), |at| piece.split_at(at));
            // A title may have a `>` of its own, as `<![CDATA[News]]>` has: it goes on up to its end.
            if in_title && !tag.starts_with("</title") && !tag.starts_with("</programme") {
                continue;
            }
            if tag.starts_with("<programme") {
                let channel = attribute(tag, "channel").map(plain).unwrap_or_default();
                let times = attribute(tag, "start").and_then(time).zip(attribute(tag, "stop").and_then(time));
                current = times.filter(|(from, to)| wanted.contains(&channel) && *to > now && *from < now + AHEAD).map(|(from, to)| (channel, Programme { from, to, ..Default::default() }));
                in_title = false;
            } else if tag.starts_with("</programme") {
                if let Some((channel, programme)) = current.take() {
                    all.entry(channel).or_default().push(programme);
                }
                in_title = false;
            } else if tag.starts_with("<title") {
                in_title = !tag.ends_with("/>");
            } else if tag.starts_with("</title") {
                // It may be there in several languages: the first is the channel's own.
                if let Some((_, p)) = current.as_mut().filter(|(_, p)| in_title && p.title.is_empty()) {
                    p.title = plain(before);
                }
                in_title = false;
            }
        }
        raw.clear();
    }
    let mut guide = Guide::default();
    for (channel, programmes) in all {
        guide.put(&channel, programmes);
    }
    Ok(guide)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_with_their_zones() {
        assert_eq!(time("19700101000000 +0000"), Some(0));
        assert_eq!(time("20261229213000 +0800"), Some(1_798_551_000));
        assert_eq!(time("20261229083000 -0500"), Some(1_798_551_000));
        assert_eq!((time("20261229133000"), time("202612291330")), (Some(1_798_551_000), Some(1_798_551_000)));
        assert_eq!((time("20240229000000 +0000"), time("20001301"), time("soon")), (Some(1_709_164_800), None, None));
    }

    #[test]
    fn signs_are_written_out() {
        assert_eq!(plain(" Tom &amp; Jerry&#39;s &#x201C;R&D&#x201D; &lt;3 "), "Tom & Jerry's “R&D” <3");
        assert_eq!(plain("<![CDATA[Law & Order]]>"), "Law & Order");
    }

    const FILE: &str = r#"<?xml version="1.0"?><tv><channel id="one"><display-name>One</display-name></channel>
<programme start="20261229120000 +0000" stop="20261229130000 +0000" channel="one"><title>Over</title></programme>
<programme channel="one" start="20261229143000 +0000" stop="20261229150000 +0000"><title lang="en">Later &amp; more</title></programme>
<programme start="20261229130000 +0000" stop="20261229143000 +0000" channel="one"><title lang="en">Now</title><title lang="de">Jetzt</title><desc>A <b>film</b></desc></programme>
<programme start="20261229130000 +0000" stop="20261229143000 +0000" channel="other"><title>Not asked for</title></programme>
<programme start="20261230130000 +0000" stop="20261230143000 +0000" channel="one"><title>Tomorrow</title></programme></tv>"#;

    #[test]
    fn a_guide_keeps_the_next_hours_of_the_channels_asked_for() {
        let now = time("20261229133000").unwrap();
        let guide = read(&mut FILE.as_bytes(), &HashSet::from(["one".to_string(), "none".into()]), now).unwrap();
        let titles = |now| {
            let (on, next) = guide.at("one", now);
            (on.map(|p| p.title.as_str()), next.map(|p| p.title.as_str()))
        };
        assert_eq!(titles(now), (Some("Now"), Some("Later & more")));
        assert_eq!(titles(now + 3600), (Some("Later & more"), None), "what is over a day away is not kept");
        assert_eq!(guide.at("other", now), (None, None));
        assert!(guide.knows(now) && !guide.knows(now + 7 * 3600));
        assert_eq!(guide.next_change(["one", "none"].into_iter(), now), time("20261229143000"));
        assert_eq!(read(&mut "<html>no".as_bytes(), &HashSet::new(), now).unwrap(), Guide::default());
    }

    #[test]
    fn a_title_goes_on_up_to_its_end() {
        let now = time("20261229133000").unwrap();
        for (title, shown) in [("<![CDATA[Law & Order]]>", Some("Law & Order")), ("A > B", Some("A > B")), ("<![CDATA[A > B]]>", Some("A > B")), ("<i>News</i>", Some("<i>News</i>")), ("", None)] {
            // One before it whose title has no end takes nothing from it.
            let broken = r#"<programme start="20261229120000" stop="20261229140000" channel="two"><title>Broken</programme>"#;
            let file = format!(r#"<tv>{broken}<programme start="20261229130000" stop="20261229143000" channel="one"><title>{title}</title><desc>x</desc></programme></tv>"#);
            let guide = read(&mut file.as_bytes(), &HashSet::from(["one".to_string(), "two".into()]), now).unwrap();
            assert_eq!(guide.at("one", now).0.map(|p| p.title.as_str()), shown, "{title}");
        }
    }
}
