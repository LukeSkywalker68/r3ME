//! What Spotify says of the songs that are on, for boxes that say which those are by Spotify's own number, and YouTube of its
//! videos.

use crate::{Said, NoAnswer};
use std::collections::VecDeque;
use tokio::task::JoinHandle;

/// So many songs are remembered, the latest first.
const KEPT: usize = 60;

/// What is said of songs, or of videos. It is asked about each once, unless what had no answer is forgotten.
#[derive(Default)]
pub struct Songs {
    /// With nothing for one it gave no answer about.
    known: VecDeque<(String, Option<Said>)>,
    asking: Option<(String, JoinHandle<Result<Said, NoAnswer>>)>,
}

impl Songs {
    /// Asks about the song that is on, unless that was done, and says whether it does so now. It goes by what Spotify calls
    /// the song and its artist, as in `at_spotify`, which is what `look` is but in tests: it waits for the net.
    pub fn ask(&mut self, track: &str, by: &str, look: impl FnOnce(&str, &str) -> Result<Said, NoAnswer> + Send + 'static) -> bool {
        if self.is_asking_about(track) || self.known.iter().any(|(of, _)| of == track) {
            return false;
        }
        // Another without an answer is asked about again the next time it is on.
        self.forget_unanswered();
        let (song, artist) = (track.to_string(), by.to_string());
        self.asking = Some((track.to_string(), tokio::task::spawn_blocking(move || look(&song, &artist))));
        true
    }

    /// What there was no answer about can be asked again.
    pub fn forget_unanswered(&mut self) {
        self.known.retain(|(_, said)| said.is_some());
    }

    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    pub fn is_asking_about(&self, track: &str) -> bool {
        self.asking.as_ref().is_some_and(|(of, _)| of == track)
    }

    pub fn said(&self, track: &str) -> Option<&Said> {
        self.known.iter().find(|(of, _)| of == track).and_then(|(_, said)| said.as_ref())
    }

    /// Waits for the answer, which never comes when nothing was asked. It may be dropped halfway.
    pub async fn answered(&mut self) {
        let Some((_, answer)) = &mut self.asking else { return std::future::pending().await };
        let said = answer.await.unwrap_or(Err(NoAnswer));
        if let Some((track, _)) = self.asking.take() {
            self.tell(&track, said.ok());
        }
    }

    /// Takes in what Spotify said of a song, which is nothing where it gave no answer.
    pub fn tell(&mut self, track: &str, said: Option<Said>) {
        self.known.push_front((track.into(), said));
        self.known.truncate(KEPT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn spotify_is_asked_about_a_song_once() {
        const ONE: &str = "spotify:track:0m2bl5wAuJ";
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        fn look(song: &str, artist: &str) -> Result<Said, NoAnswer> {
            // The net is away the first time.
            if ASKED.fetch_add(1, Ordering::SeqCst) == 0 { Err(NoAnswer) } else { Ok(Said { cover: Some(song.into()), artist: Some(artist.into()) }) }
        }
        let mut songs = Songs::default();
        let asked = || ASKED.load(Ordering::SeqCst);
        assert!(songs.ask(ONE, "Santana", look) && !songs.ask(ONE, "Santana", look));
        assert!(songs.is_asking() && songs.is_asking_about(ONE) && !songs.is_asking_about("another"));
        songs.answered().await;
        songs.ask(ONE, "Santana", look);
        assert_eq!((songs.is_asking(), songs.said(ONE), asked()), (false, None, 1), "not over and over while it is on");
        songs.ask("another", "", look);
        songs.answered().await;
        for _ in 0..2 {
            songs.ask(ONE, "Santana", look);
            if songs.is_asking() {
                songs.answered().await;
            }
        }
        assert_eq!((songs.said(ONE).and_then(|said| said.artist.as_deref()), asked()), (Some("Santana"), 3), "another was on since");
        assert!(tokio::time::timeout(Duration::from_millis(20), songs.answered()).await.is_err(), "nothing was asked");
    }
}
