//! What plays in the activity that is on. Many a device in it is a player: the console, the TV and the receiver, each as far as
//! its integration tells. The screen has room for one.

use r3cui_sdk::activities::{Player, Plays};
use r3cui_sdk::api::{App, Media, Song, Stage};
use r3cui_sdk::spot::is_called_after;
use std::time::Duration;

/// The one to show of the players in the activity called `activity`: that it is called after, "Play PS5" after the "PS5", or else
/// one that plays, before one that is paused. What has no title has nothing to show.
pub fn pick<'a>(players: &'a [Player], activity: &str) -> Option<&'a Player> {
    let tells = |p: &&Player| matches!(p.plays, Plays::Playing | Plays::Paused) && !p.title.is_empty();
    let telling = || players.iter().filter(tells);
    let own = telling().find(|p| is_called_after(activity, &p.name));
    own.or_else(|| telling().find(|p| p.plays == Plays::Playing)).or_else(|| telling().next())
}

pub fn stage(players: &[Player], activity: &str) -> Stage {
    let Some(p) = pick(players, activity) else { return Stage::default() };
    let line: Vec<&str> = [&p.artist, &p.album].into_iter().map(String::as_str).filter(|t| !t.is_empty() && *t != p.title).collect();
    let media = Media {
        subtitle: line.join(" \u{B7} "),
        paused: p.plays == Plays::Paused,
        position: if p.length.is_zero() { p.position } else { p.position.min(p.length) },
        measured_at: p.measured_at,
        total: p.length,
        seekable: p.seeks && !p.length.is_zero(),
        runs_on: !p.pauses,
        poster: p.picture.clone(),
        song: p.is_music.then(|| Song { artist: p.artist.clone(), album: p.album.clone() }),
        ..Media::titled(&p.title)
    };
    Stage { media: Some(media), app: Some(App { id: String::new(), name: p.name.clone() }), ..Stage::default() }
}

/// Where a player is after going on, or back, by so many seconds.
pub fn moved(p: &Player, by: i32) -> Duration {
    let now = p.position + if p.plays == Plays::Playing { p.measured_at.elapsed() } else { Duration::ZERO };
    let step = Duration::from_secs(by.unsigned_abs().into());
    let to = if by < 0 { now.saturating_sub(step) } else { now + step };
    if p.length.is_zero() { to } else { to.min(p.length) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::Instant;

    pub(crate) fn player(name: &str, plays: Plays, title: &str) -> Player {
        Player {
            id: name.to_lowercase(),
            name: name.into(),
            plays,
            title: title.into(),
            artist: String::new(),
            album: String::new(),
            picture: String::new(),
            is_music: false,
            position: Duration::ZERO,
            measured_at: Instant::now(),
            length: Duration::ZERO,
            pauses: false,
            seeks: false,
        }
    }

    #[test]
    fn the_one_the_activity_is_called_after_goes_first() {
        let all = [player("Denon AVR", Plays::Playing, "HDMI 3"), player("PS5 PRO", Plays::Playing, "Astro Bot"), player("TV", Plays::Nothing, "")];
        let name = |activity: &str, all: &[Player]| pick(all, activity).map(|p| p.name.clone());
        assert_eq!(name("Play PS5 Pro", &all).as_deref(), Some("PS5 PRO"));
        assert_eq!(name("Watch a film", &all).as_deref(), Some("Denon AVR"));
        let off = [all[0].clone(), player("PS5 PRO", Plays::Away, "Astro Bot")];
        assert_eq!(name("Play PS5 Pro", &off).as_deref(), Some("Denon AVR"), "it says nothing");
        let paused = [player("A", Plays::Paused, "One"), player("B", Plays::Playing, "Two"), player("C", Plays::Playing, "")];
        assert_eq!(name("Music", &paused).as_deref(), Some("B"));
        assert_eq!((name("Music", &paused[..1]).as_deref(), name("Music", &[])), (Some("A"), None));
    }

    #[test]
    fn a_game_has_a_picture_and_no_end_and_a_song_has_both() {
        let game = Player { artist: "PS5".into(), picture: "https://x/a.png".into(), ..player("PS5 PRO", Plays::Playing, "Astro Bot") };
        let shown = stage(&[game], "Play PS5").media.unwrap();
        assert_eq!((shown.title.as_str(), shown.subtitle.as_str(), shown.poster.as_str(), shown.seekable, shown.song), ("Astro Bot", "PS5", "https://x/a.png", false, None));
        let song = Player { artist: "Santana".into(), album: "Abraxas".into(), is_music: true, seeks: true, position: Duration::from_secs(90), length: Duration::from_secs(80), ..player("Eversolo", Plays::Paused, "Oye Como Va") };
        let shown = stage(std::slice::from_ref(&song), "Listen").media.unwrap();
        assert_eq!((shown.subtitle.as_str(), shown.paused, shown.seekable, shown.position.as_secs()), ("Santana \u{B7} Abraxas", true, true, 80));
        assert_eq!(shown.song.unwrap().artist, "Santana");
        assert_eq!((moved(&song, 30).as_secs(), moved(&song, -30).as_secs(), moved(&song, -200).as_secs()), (80, 60, 0));
        assert_eq!(stage(&[], "Listen"), Stage::default());
    }
}
