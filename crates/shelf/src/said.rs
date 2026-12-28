//! What a TV box says plays: a name and a line under it, each app in its own way. And which title that is.

use crate::title::{Title, What};
use r3cui_sdk::api::Media;

/// A name as two are compared: letters and digits alone.
pub fn bare(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The season and episode somewhere in a line: "S1:E2 – Half Loop", "s01e02", "1x02", "Season 1 Episode 2".
pub fn numbers_in(line: &str) -> Option<(i64, i64)> {
    let line = line.to_lowercase().replace("season", "s").replace("episode", "e");
    let bytes = line.as_bytes();
    let digits = |from: usize| {
        let text: String = line[from..].chars().take_while(char::is_ascii_digit).collect();
        (!text.is_empty() && text.len() < 5).then(|| (text.parse::<i64>().unwrap_or(0), from + text.len()))
    };
    let skip = |mut at: usize| {
        while bytes.get(at).is_some_and(|b| b" :.-,".contains(b)) {
            at += 1;
        }
        at
    };
    for (at, b) in bytes.iter().enumerate() {
        let starts_word = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        if !starts_word {
            continue;
        }
        let (season, after) = match b {
            b's' => match digits(skip(at + 1)) {
                Some(found) => found,
                None => continue,
            },
            b'0'..=b'9' => match digits(at) {
                // 1x02, and not a film's 1920x1080.
                Some((n, after)) if bytes.get(after) == Some(&b'x') && n < 100 => (n, after),
                _ => continue,
            },
            _ => continue,
        };
        let e = skip(after);
        if bytes.get(e).is_some_and(|b| *b == b'e' || (*b == b'x' && e == after)) {
            if let Some((episode, _)) = digits(skip(e + 1)) {
                return Some((season, episode));
            }
        }
    }
    None
}

pub fn year_in(line: &str) -> Option<i32> {
    line.split(|c: char| !c.is_ascii_digit()).filter(|n| n.len() == 4).filter_map(|n| n.parse().ok()).find(|y| (1900..2100).contains(y))
}

/// What a box says: the title's name, and the line under it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub name: String,
    pub under: String,
}

impl From<&Media> for Said {
    fn from(media: &Media) -> Self {
        Self { name: media.title.clone(), under: media.subtitle.clone() }
    }
}

impl Said {
    /// Whether this may be that title: its name, or its series', is what is said or begins it. An episode may also go by
    /// its own name alone.
    pub fn is(&self, title: &Title) -> bool {
        let (said, under) = (bare(&self.name), bare(&self.under));
        let own = bare(&title.name);
        let name = if title.series.is_empty() { own.clone() } else { bare(&title.series) };
        let tells = |name: &str| name.chars().count() > 1;
        let named = tells(&name) && (said == name || said.starts_with(&name) || under == name) || tells(&own) && said == own;
        // Another episode of the same series is another title.
        named && self.numbers().is_none_or(|n| title.season.zip(title.episode).is_none_or(|own| own == n))
    }

    pub fn numbers(&self) -> Option<(i64, i64)> {
        numbers_in(&self.under).or_else(|| numbers_in(&self.name))
    }

    /// What to look the title up by: its name without the season and what follows.
    pub fn words(&self) -> String {
        let cut = |c: char| c == ':' || c == '-' || c == '–' || c == '|';
        let first = self.name.split(" - ").next().unwrap_or_default();
        if numbers_in(&self.name).is_some() { first.trim_end_matches(cut).trim().to_string() } else { self.name.trim().to_string() }
    }

    /// As it stands, for want of anything better.
    pub fn plain(&self) -> Title {
        Title { id: format!("said/{}/{}", bare(&self.name), bare(&self.under)), what: What::Other, name: self.name.clone(), series: self.under.clone(), ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(name: &str, under: &str) -> Said {
        Said { name: name.into(), under: under.into() }
    }

    #[test]
    fn an_episode_is_found_in_a_line_however_it_is_written() {
        for (line, found) in [("S1:E2 – Half Loop", Some((1, 2))), ("Severance s01e02", Some((1, 2))), ("1x02 Half Loop", Some((1, 2))), ("Season 2, Episode 10", Some((2, 10))), ("S2 E3", Some((2, 3))), ("1920x1080", None), ("Apollo 13", None), ("2001: A Space Odyssey", None), ("Class of 1999", None), ("", None)] {
            assert_eq!(numbers_in(line), found, "{line}");
        }
    }

    #[test]
    fn what_a_box_says_is_matched_with_a_title() {
        let film = Title { name: "Dune: Part Two".into(), year: 2024, ..Default::default() };
        assert!(said("Dune Part Two", "2024").is(&film) && !said("Dune", "").is(&film));
        let episode = Title { what: What::Episode, name: "Half Loop".into(), series: "Severance".into(), season: Some(1), episode: Some(2), ..Default::default() };
        assert!(said("Severance", "S1:E2 – Half Loop").is(&episode) && said("Severance S01E02", "").is(&episode) && said("Half Loop", "Severance").is(&episode));
        assert!(said("Half Loop", "Plex").is(&episode), "an app may give no more than the episode's name");
        assert!(!said("Severance", "S1:E3 – In Perpetuity").is(&episode), "it has gone on to the next");
        assert!(!said("Netflix", "").is(&Title::default()));
    }
}
