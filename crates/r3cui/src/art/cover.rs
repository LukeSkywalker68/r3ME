//! The cover of a song that came without one, as from a TV box that only names what plays. It is found by the song's name,
//! once: what was found is remembered while the app runs.

use r3cui_sdk::api::Song;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

/// So many are remembered, the latest first.
const KEPT: usize = 60;

struct Known {
    title: String,
    song: Song,
    /// Where it is; `None` when there is none to be found.
    cover: Option<String>,
}

/// Where the cover of a song is. It waits for the net.
pub(crate) fn find(title: &str, song: &Song) -> Option<String> {
    static KNOWN: Mutex<VecDeque<Known>> = Mutex::new(VecDeque::new());
    remembered(&KNOWN, title, song, || lookup::cover(title, &song.artist, &song.album))
}

fn remembered(all: &Mutex<VecDeque<Known>>, title: &str, song: &Song, look: impl FnOnce() -> lookup::Found) -> Option<String> {
    let same = |k: &&Known| k.title == title && k.song == *song;
    // Every song of an album has the same one.
    let on_it = |k: &&Known| k.cover.is_some() && !song.album.is_empty() && k.song == *song;
    let known = |all: &VecDeque<Known>| all.iter().find(same).or_else(|| all.iter().find(on_it)).map(|k| k.cover.clone());
    let lock = || all.lock().unwrap_or_else(PoisonError::into_inner);
    let before = known(&lock());
    if let Some(cover) = before {
        return cover;
    }
    // Without an answer it is asked for again the next time.
    let cover = look().ok()?;
    let mut all = lock();
    all.push_front(Known { title: title.into(), song: song.clone(), cover: cover.clone() });
    all.truncate(KEPT);
    cover
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_song_is_looked_for_once_and_an_album_too() {
        let (all, asked) = (Mutex::default(), Cell::new(0));
        let song = |album: &str| Song { artist: "Santana".into(), album: album.into() };
        let find = |title: &str, song: Song, answer: lookup::Found| {
            remembered(&all, title, &song, || {
                asked.set(asked.get() + 1);
                answer
            })
        };
        assert_eq!(find("Oye Como Va", song("Abraxas"), Err(lookup::NoAnswer)), None);
        assert_eq!(find("Oye Como Va", song("Abraxas"), Ok(Some("a.jpg".into()))).as_deref(), Some("a.jpg"), "the net was away");
        assert_eq!(find("Samba Pa Ti", song("Abraxas"), Ok(None)).as_deref(), Some("a.jpg"));
        assert_eq!((find("Europa", song(""), Ok(None)), find("Europa", song(""), Ok(Some("b.jpg".into())))), (None, None), "that there is none is known as well");
        assert_eq!(asked.get(), 3);
        for n in 0..2 * KEPT {
            find(&n.to_string(), song(""), Ok(None));
        }
        assert_eq!(all.lock().unwrap().len(), KEPT);
    }
}
