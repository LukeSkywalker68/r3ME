//! The cover of a song that came without one, as from a TV box that only names what plays. It is found by the song's name,
//! once: what was found is remembered while the app runs.

use lookup::{Cover, NoAnswer};
use r3cui_sdk::api::Song;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// So many are remembered, the latest first.
const KEPT: usize = 60;

struct Known {
    title: String,
    song: Song,
    /// Of one that nobody says whose it is: that tells it from others of its name.
    length: Duration,
    /// `None` when there is none to be found.
    cover: Option<Cover>,
}

/// The cover of a song that is so long, or zero if nobody says. It waits for the net.
pub(crate) fn find(title: &str, song: &Song, length: Duration) -> Option<Cover> {
    static KNOWN: Mutex<VecDeque<Known>> = Mutex::new(VecDeque::new());
    remembered(&KNOWN, title, song, length, || lookup::cover(title, &song.artist, &song.album, length))
}

fn remembered(all: &Mutex<VecDeque<Known>>, title: &str, song: &Song, length: Duration, look: impl FnOnce() -> Result<Option<Cover>, NoAnswer>) -> Option<Cover> {
    let is_nobodys = song.artist.is_empty();
    let length = if is_nobodys { length } else { Duration::ZERO };
    let same = |k: &&Known| k.title == title && k.song == *song && k.length == length;
    // Every song of an album has the same one.
    let on_it = |k: &&Known| k.cover.is_some() && !song.album.is_empty() && k.song == *song;
    // It was on a moment ago with its artist, as in Spotify when that goes over to the song's video.
    let was_named = |k: &&Known| is_nobodys && k.cover.is_some() && !k.song.artist.is_empty() && lookup::is_same_title(&k.title, title);
    // Then that says whose the video is, too.
    let by_them = |k: &Known| k.cover.clone().map(|cover| Cover { artist: Some(k.song.artist.clone()), ..cover });
    let known = |all: &VecDeque<Known>| all.iter().find(was_named).map(by_them).or_else(|| all.iter().find(same).or_else(|| all.iter().find(on_it)).map(|k| k.cover.clone()));
    let lock = || all.lock().unwrap_or_else(PoisonError::into_inner);
    let before = known(&lock());
    if let Some(cover) = before {
        return cover;
    }
    // Without an answer it is asked for again the next time.
    let cover = look().ok()?;
    let mut all = lock();
    all.push_front(Known { title: title.into(), song: song.clone(), length, cover: cover.clone() });
    all.truncate(KEPT);
    cover
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn at(address: &str) -> Cover {
        Cover { address: address.into(), is_sure: true, artist: None }
    }

    #[test]
    fn a_song_is_looked_for_once_and_an_album_too() {
        let (all, asked) = (Mutex::default(), Cell::new(0));
        let song = |album: &str| Song { artist: "Santana".into(), album: album.into() };
        let find = |title: &str, song: Song, answer: Result<Option<&str>, NoAnswer>| {
            let found = remembered(&all, title, &song, Duration::ZERO, || {
                asked.set(asked.get() + 1);
                answer.map(|a| a.map(at))
            });
            found.map(|c| c.address)
        };
        assert_eq!(find("Oye Como Va", song("Abraxas"), Err(NoAnswer)), None);
        assert_eq!(find("Oye Como Va", song("Abraxas"), Ok(Some("a.jpg"))).as_deref(), Some("a.jpg"), "the net was away");
        assert_eq!(find("Samba Pa Ti", song("Abraxas"), Ok(None)).as_deref(), Some("a.jpg"));
        assert_eq!((find("Europa", song(""), Ok(None)), find("Europa", song(""), Ok(Some("b.jpg")))), (None, None), "that there is none is known as well");
        assert_eq!(asked.get(), 3);
        for n in 0..2 * KEPT {
            find(&n.to_string(), song(""), Ok(None));
        }
        assert_eq!(all.lock().unwrap().len(), KEPT);
    }

    #[test]
    fn a_video_has_the_cover_of_the_song_that_was_just_on() {
        let all = Mutex::default();
        let find = |title: &str, artist: &str, seconds: u64, answer: Option<&str>| {
            let song = Song { artist: artist.into(), album: String::new() };
            let found = remembered(&all, title, &song, Duration::from_secs(seconds), || Ok(answer.map(at)));
            assert_eq!(found.as_ref().and_then(|c| c.artist.as_deref()), found.as_ref().filter(|c| c.address == "zedd.jpg" && artist.is_empty()).map(|_| "Zedd"));
            found.map(|c| c.address)
        };
        assert_eq!(find("Stay", "", 0, None), None);
        assert_eq!(find("Stay", "Zedd", 210, Some("zedd.jpg")).as_deref(), Some("zedd.jpg"));
        assert_eq!((find("Stay", "", 0, None).as_deref(), find("Stay (Official Video)", "", 230, None).as_deref()), (Some("zedd.jpg"), Some("zedd.jpg")));
        assert_eq!((find("Hello", "", 295, Some("adele.jpg")).as_deref(), find("Hello", "", 196, Some("other.jpg")).as_deref()), (Some("adele.jpg"), Some("other.jpg")), "of one name, but not one song");
    }
}
