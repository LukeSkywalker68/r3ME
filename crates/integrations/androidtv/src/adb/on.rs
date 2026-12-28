//! What is on, with all that is known of it: what `dumpsys` has, what the helper on the box adds to that, and of a song in
//! Spotify what Spotify itself says.

use super::helper::Details;
use super::shell::Session;
use crate::apps;
use crate::cast::CastMedia;
use lookup::{AtSpotify, NoAnswer};
use std::collections::VecDeque;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// When the helper is asked again about something it did not say the length of: many an app knows that later than the title.
/// The first is for the next look.
const AGAIN: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(5), Duration::from_secs(15)];
/// What is this far from where it should be by now may be another of the same name, or none. It is not asked about more often
/// than that, either.
const JUMP: Duration = Duration::from_secs(5);
/// So long the picture of something new is waited for, while the one before it stays on the screen.
const PATIENCE: Duration = Duration::from_secs(3);
/// So many songs are remembered, the latest first.
const KEPT: usize = 60;

pub(super) struct On {
    session: Session,
    since: Instant,
    measured_at: std::time::Instant,
    details: Option<Details>,
    /// How often the helper was asked about it, when it last was, and when it is to be asked next.
    asked: usize,
    last: Instant,
    next: Option<Instant>,
}

impl On {
    /// What a box says is on now, after what it said before.
    pub(super) fn now(before: Option<Self>, session: Session) -> Self {
        let (measured_at, now) = (std::time::Instant::now(), Instant::now());
        let is_same = |b: &Self| (&b.session.package, &b.session.described) == (&session.package, &session.described);
        let Some(mut same) = before.filter(is_same) else {
            // One that says nothing at all has nothing more to say either.
            return Self { next: (session.size > 0).then_some(now), session, since: now, measured_at, details: None, asked: 0, last: now };
        };
        let gone = if same.session.paused { Duration::ZERO } else { measured_at.saturating_duration_since(same.measured_at) };
        let is_whole = same.details.as_ref().is_some_and(|d| !d.length.is_zero() && !d.picture.is_empty());
        if session.size > 0 && (same.session.position + gone).abs_diff(session.position) >= JUMP {
            // What is known stays until it is known better.
            (same.asked, same.next) = (0, Some(now.max(same.last + JUMP)));
        } else if same.session.size != session.size && !is_whole && same.asked <= AGAIN.len() {
            // There is more of it now, as when its picture has come.
            same.next = Some(now);
        }
        Self { session, measured_at, ..same }
    }

    /// Whether the helper may have something to say that is not known yet.
    pub(super) fn is_to_be_asked(&self) -> bool {
        self.next.is_some_and(|at| Instant::now() >= at)
    }

    pub(super) fn package(&self) -> &str {
        &self.session.package
    }

    /// In the words of `dumpsys`.
    pub(super) fn described(&self) -> &str {
        &self.session.described
    }

    /// Takes what the helper said of it, which is nothing when something else is on by now.
    pub(super) fn told(&mut self, details: Option<Details>) {
        self.details = details.or(self.details.take());
        let is_enough = self.details.as_ref().is_some_and(|d| !d.length.is_zero());
        self.last = Instant::now();
        self.next = AGAIN.get(self.asked).filter(|_| !is_enough).map(|after| self.last + *after);
        self.asked += 1;
    }

    /// The song to ask Spotify about: one that its app does not say whose it is, or shows a still of its video for.
    fn song_at_spotify(&self) -> Option<&Details> {
        self.details.as_ref().filter(|d| !d.track.is_empty() && (d.song().artist.is_empty() || !lookup::is_cover_at_spotify(&d.picture)))
    }

    /// What is shown of it. While the helper `is_asked` about something new, there is more to come.
    pub(super) fn media(&self, songs: &Songs, is_asked: bool) -> CastMedia {
        let s = &self.session;
        // Its first answer may have been about something else, as one that was skipped to in between.
        let is_awaited = self.details.is_none() && (is_asked || self.asked == 1);
        let mut media = CastMedia {
            title: s.title.clone(),
            subtitle: s.subtitle.clone(),
            paused: s.paused,
            position: s.position,
            measured_at: self.measured_at,
            total: Duration::ZERO,
            seekable: false,
            image: String::new(),
            is_partial: is_awaited,
            package: Some(s.package.clone()),
            song: s.song.clone(),
        };
        if let Some(details) = &self.details {
            media.title.clone_from(&details.lines[0]);
            // What goes on after its end has another one.
            media.total = Some(details.length).filter(|length| *length + JUMP > s.position).unwrap_or_default();
            media.image = lookup::large_at_spotify(&details.picture);
            if s.song.is_some() {
                self.tell_song(&mut media, details, songs);
            } else {
                media.subtitle.clone_from(&details.lines[1]);
            }
        }
        media.is_partial &= self.since.elapsed() < PATIENCE;
        if media.title.is_empty() {
            media.title = apps::name(&s.package);
        } else if media.subtitle.is_empty() && !(media.is_partial && s.song.is_some()) {
            // Whose a song is may be among what is still to come.
            media.subtitle = apps::name(&s.package);
        }
        media
    }

    fn tell_song(&self, media: &mut CastMedia, details: &Details, songs: &Songs) {
        let mut song = details.song();
        let mut is_its_own = false;
        if self.song_at_spotify().is_some() {
            media.is_partial |= songs.is_asking_about(&details.track);
            if let Some(said) = songs.said(&details.track) {
                if song.artist.is_empty() {
                    song.artist = said.artist.clone().unwrap_or_default();
                }
                if let Some(cover) = &said.cover {
                    (media.image, is_its_own) = (cover.clone(), true);
                }
            }
        }
        // A podcast has one name for both.
        let album = Some(&song.album).filter(|album| **album != song.artist);
        media.subtitle = [Some(&song.artist), album].into_iter().flatten().filter(|part| !part.is_empty()).cloned().collect::<Vec<_>>().join(" \u{00B7} ");
        // The cover Spotify has for the very song is right, whoever it is by.
        media.song = Some(song).filter(|song| !(is_its_own && song.artist.is_empty()));
    }
}

/// What Spotify says of songs. It is asked about each once.
#[derive(Default)]
pub(super) struct Songs {
    /// With nothing for one it gave no answer about.
    known: VecDeque<(String, Option<AtSpotify>)>,
    asking: Option<(String, JoinHandle<Result<AtSpotify, NoAnswer>>)>,
}

impl Songs {
    /// Asks about the song that is on, if there is something to ask. `look` waits for the net.
    pub(super) fn ask(&mut self, on: &On, look: fn(&str, &str) -> Result<AtSpotify, NoAnswer>) {
        let Some(Details { track, by, .. }) = on.song_at_spotify() else { return };
        if self.is_asking_about(track) || self.known.iter().any(|(of, _)| of == track) {
            return;
        }
        // Another without an answer is asked about again the next time it is on.
        self.known.retain(|(_, said)| said.is_some());
        let (song, artist) = (track.clone(), by.clone());
        self.asking = Some((track.clone(), tokio::task::spawn_blocking(move || look(&song, &artist))));
    }

    pub(super) fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    fn is_asking_about(&self, track: &str) -> bool {
        self.asking.as_ref().is_some_and(|(of, _)| of == track)
    }

    fn said(&self, track: &str) -> Option<&AtSpotify> {
        self.known.iter().find(|(of, _)| of == track).and_then(|(_, said)| said.as_ref())
    }

    /// Waits for the answer, which never comes when nothing was asked. It may be dropped halfway.
    pub(super) async fn answered(&mut self) {
        let Some((_, answer)) = &mut self.asking else { return std::future::pending().await };
        let said = answer.await.unwrap_or(Err(NoAnswer));
        if let Some((track, _)) = self.asking.take() {
            self.known.push_front((track, said.ok()));
            self.known.truncate(KEPT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{helper, shell};
    use super::*;
    use r3cui_sdk::api::Song;
    use tokio::time::advance;

    const SPOTIFY: &str = "com.spotify.tv.android";

    fn session(package: &str, size: u32, described: &str, position: u64) -> Session {
        let answer = format!("5000.00 9.00\npackage={package}\nstate=PlaybackState {{state=3, position={}, speed=1.0, updated=0}}\nmetadata: size={size}, description={described}\n", position * 1000);
        shell::playing(&answer, Some(package)).unwrap()
    }

    fn details(more: &str, described: &str) -> Option<Details> {
        let more = more.lines().map(|line| format!("android.media.metadata.{line}\n")).collect::<String>();
        helper::read(&format!("sessions=1\npackage=a.b\n{more}"), "a.b", described)
    }

    /// A video in Spotify, as the box and its helper tell of it.
    fn video() -> On {
        let mut on = On::now(None, session(SPOTIFY, 23, "Oye Como Va, Oye Como Va, null", 3));
        on.told(helper::read(helper::VIDEO, SPOTIFY, on.described()));
        on
    }

    fn known(answer: Option<AtSpotify>) -> Songs {
        Songs { known: [("spotify:track:0m2bl5wAuJ".to_string(), answer)].into(), asking: None }
    }

    #[test]
    fn a_video_is_shown_as_the_song_it_is_of() {
        let new = On::now(None, session(SPOTIFY, 23, "Oye Como Va, Oye Como Va, null", 3)).media(&Songs::default(), true);
        assert_eq!((new.title.as_str(), new.subtitle.as_str(), new.is_partial, new.total), ("Oye Como Va", "", true, Duration::ZERO), "at once, with more to come");
        let santana = AtSpotify { cover: Some("https://i.example/cover".into()), artist: Some("Santana".into()) };
        let shown = video().media(&known(Some(santana.clone())), false);
        assert_eq!((shown.title.as_str(), shown.subtitle.as_str(), shown.image.as_str(), shown.is_partial), ("Oye Como Va", "Santana", "https://i.example/cover", false));
        assert_eq!((shown.total.as_secs(), shown.seekable, shown.song), (219, false, Some(Song { artist: "Santana".into(), album: String::new() })));
        let nobodys = video().media(&known(Some(AtSpotify { artist: None, ..santana.clone() })), false);
        assert_eq!((nobodys.subtitle.as_str(), nobodys.image.as_str(), nobodys.song), ("Spotify", "https://i.example/cover", None), "that it is the right one is known all the same");
        // Without an answer there is the still of the video, unless a cover is found by the names.
        for (songs, artist) in [(known(None), ""), (known(Some(AtSpotify { cover: None, ..santana })), "Santana")] {
            let without = video().media(&songs, false);
            assert_eq!((without.image.as_str(), without.song), ("https://image-cdn.spotifycdn.com/image/ab6742d3000053b7b8ab0f1d", Some(Song { artist: artist.into(), album: String::new() })));
        }
    }

    #[test]
    fn a_song_that_brings_its_cover_needs_nothing_more() {
        let mut on = On::now(None, session(SPOTIFY, 23, "Hello, Goodbye, The Beatles, 1", 3));
        let said = "sessions=1\npackage=com.spotify.tv.android\nandroid.media.metadata.TITLE=Hello, Goodbye\nandroid.media.metadata.ARTIST=The Beatles\nandroid.media.metadata.ALBUM=1\nandroid.media.metadata.DURATION=208000\nandroid.media.metadata.MEDIA_ID=spotify:track:1\nandroid.media.metadata.ART_URI=https://i.scdn.co/image/ab67616d00001e02ca85\n";
        on.told(helper::read(said, SPOTIFY, on.described()));
        assert!(on.song_at_spotify().is_none() && !on.is_to_be_asked());
        let shown = on.media(&Songs::default(), false);
        assert_eq!((shown.title.as_str(), shown.subtitle.as_str(), shown.image.as_str()), ("Hello, Goodbye", "The Beatles \u{00B7} 1", "https://i.scdn.co/image/ab67616d0000b273ca85"), "a large one");
        // A podcast's episode is no song there.
        let mut on = On::now(None, session(SPOTIFY, 23, "Episode 1, A show, null", 3));
        on.told(helper::read("sessions=1\npackage=com.spotify.tv.android\nandroid.media.metadata.TITLE=Episode 1\nandroid.media.metadata.ARTIST=A show\nandroid.media.metadata.ALBUM=A show\nandroid.media.metadata.MEDIA_ID=spotify:episode:1\nandroid.media.metadata.ART_URI=https://i.scdn.co/image/ab67656300005f1f11\n", SPOTIFY, on.described()));
        let shown = on.media(&Songs::default(), false);
        assert_eq!((on.song_at_spotify().is_none(), shown.subtitle.as_str(), shown.image.as_str()), (true, "A show", "https://i.scdn.co/image/ab67656300005f1f11"));
    }

    #[test]
    fn a_film_has_its_length_and_its_picture_where_the_app_says_them() {
        let mut on = On::now(None, session("a.b", 4, "Hello, Dolly!, Gene Kelly, null", 60));
        assert_eq!(on.media(&Songs::default(), false).total, Duration::ZERO, "a box without the helper");
        on.told(details("TITLE=Hello, Dolly!\nARTIST=Gene Kelly\nDURATION=8760000\nART_URI=https://a.example/dolly.jpg", on.described()));
        let shown = on.media(&Songs::default(), false);
        assert_eq!((shown.title.as_str(), shown.subtitle.as_str(), shown.total.as_secs(), shown.image.as_str(), shown.song), ("Hello, Dolly!", "Gene Kelly", 8760, "https://a.example/dolly.jpg", None));
        let mut quiet = On::now(None, session("com.netflix.ninja", 1, "null, null, null", 60));
        quiet.told(helper::read("sessions=1\npackage=com.netflix.ninja\nandroid.media.metadata.DURATION=6000000\n", "com.netflix.ninja", quiet.described()));
        let shown = quiet.media(&Songs::default(), false);
        assert_eq!((shown.title.as_str(), shown.subtitle.as_str(), shown.total.as_secs()), ("Netflix", "", 6000));
        let mut live = On::now(None, session("a.b", 1, "News, null, null", 6010));
        live.told(details("TITLE=News\nDURATION=6000000", live.described()));
        assert_eq!(live.media(&Songs::default(), false).total, Duration::ZERO, "it goes on after its end");
    }

    #[test]
    fn a_song_that_was_skipped_leaves_the_screen_as_it_is_until_the_next_is_known() {
        let mut on = On::now(None, session(SPOTIFY, 23, "Samba Pa Ti, Samba Pa Ti, null", 0));
        on.told(helper::read(helper::VIDEO, SPOTIFY, on.described()));
        assert!(on.details.is_none() && on.media(&Songs::default(), false).is_partial);
        let next = On::now(Some(on), session(SPOTIFY, 23, "Oye Como Va, Oye Como Va, null", 1));
        assert!(next.asked == 0 && next.is_to_be_asked());
        // Should it stay the one, there is a cover to be found by its name.
        let mut on = On::now(None, session(SPOTIFY, 23, "Samba Pa Ti, Samba Pa Ti, null", 0));
        (0..2).for_each(|_| on.told(None));
        let shown = on.media(&Songs::default(), false);
        assert_eq!((shown.is_partial, shown.song), (false, Some(Song::default())));
    }

    #[tokio::test(start_paused = true)]
    async fn a_picture_that_takes_its_time_is_not_waited_for() {
        let on = On::now(None, session(SPOTIFY, 23, "Samba Pa Ti, Samba Pa Ti, null", 0));
        assert!(on.media(&Songs::default(), true).is_partial);
        advance(PATIENCE).await;
        let shown = on.media(&Songs::default(), true);
        assert_eq!((shown.is_partial, shown.subtitle.as_str(), shown.song), (false, "Spotify", Some(Song::default())), "there may be one by its name");
    }

    #[test]
    fn what_says_nothing_is_not_asked_about() {
        let quiet = On::now(None, session("a.b", 0, "null, null, null", 60));
        assert!(!quiet.is_to_be_asked() && !quiet.media(&Songs::default(), false).is_partial);
        assert!(On::now(Some(quiet), session("a.b", 1, "null, null, null", 62)).is_to_be_asked(), "now it does");
    }

    #[tokio::test(start_paused = true)]
    async fn the_helper_is_asked_about_what_is_new_or_not_told_whole() {
        let up = |size: u32, position: u64| session("a.b", size, "Up, null, null", position);
        let mut on = On::now(None, up(1, 0));
        assert!(on.is_to_be_asked());
        // It does not say how long it is: a few times more, and then no more.
        let mut asked = 0;
        for second in 0..60 {
            if on.is_to_be_asked() {
                on.told(details("TITLE=Up", on.described()));
                asked += 1;
            }
            advance(Duration::from_secs(1)).await;
            on = On::now(Some(on), up(1, second));
        }
        assert_eq!(asked, 4);
        // Once it does, it is enough, until more of it comes that may be its picture.
        let mut on = On::now(None, up(2, 0));
        on.told(details("TITLE=Up\nDURATION=6000000", on.described()));
        advance(Duration::from_secs(60)).await;
        on = On::now(Some(on), up(2, 2));
        assert!(!on.is_to_be_asked());
        on = On::now(Some(on), up(3, 4));
        assert!(on.is_to_be_asked() && on.media(&Songs::default(), false).total.as_secs() == 6000, "what is known stays");
        on.told(None);
        assert!(!on.is_to_be_asked() && on.details.is_some());
        on.told(details("TITLE=Up\nDURATION=6000000\nART_URI=https://a.example/up.jpg", on.described()));
        on = On::now(Some(on), up(4, 6));
        assert!(!on.is_to_be_asked(), "nothing is missing");
        assert!(On::now(Some(on), session("a.b", 4, "Down, null, null", 0)).is_to_be_asked());
    }

    #[tokio::test(start_paused = true)]
    async fn another_of_the_same_name_is_told_by_where_it_is() {
        for described in ["Hello, Hello, null", "null, null, null"] {
            let at = |position: u64| session("a.b", 2, described, position);
            let said = |seconds: u32| if described.starts_with('n') { format!("DURATION={seconds}000") } else { format!("TITLE=Hello\nARTIST=Hello\nDURATION={seconds}000") };
            let seconds = |on: &On| on.media(&Songs::default(), false).total.as_secs();
            let mut on = On::now(None, at(200));
            on.told(details(&said(295), described));
            on = On::now(Some(on), at(202));
            assert!(!on.is_to_be_asked(), "{described}");
            advance(Duration::from_secs(30)).await;
            on = On::now(Some(on), at(1));
            assert!(on.is_to_be_asked() && !on.media(&Songs::default(), true).is_partial);
            assert_eq!(seconds(&on), 295, "the screen stays as it is until that is known better");
            on.told(details(&said(251), described));
            assert_eq!((seconds(&on), on.is_to_be_asked()), (251, false));
            // One that jumps about all the time is not asked about at every look.
            on = On::now(Some(on), at(100));
            assert!(!on.is_to_be_asked());
            advance(JUMP).await;
            assert!(on.is_to_be_asked());
        }
    }

    #[tokio::test]
    async fn spotify_is_asked_about_a_song_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        fn look(song: &str, artist: &str) -> Result<AtSpotify, NoAnswer> {
            assert_eq!((song, artist), ("spotify:track:0m2bl5wAuJ", "spotify:artist:4ghjRm4M2v"));
            // The net is away the first time.
            if ASKED.fetch_add(1, Ordering::SeqCst) == 0 { Err(NoAnswer) } else { Ok(AtSpotify { cover: None, artist: Some("Santana".into()) }) }
        }
        let (mut songs, on) = (Songs::default(), video());
        songs.ask(&on, look);
        songs.ask(&on, look);
        assert!(songs.is_asking() && on.media(&songs, false).is_partial);
        songs.answered().await;
        songs.ask(&on, look);
        assert_eq!((songs.is_asking(), on.media(&songs, false).subtitle.as_str(), ASKED.load(Ordering::SeqCst)), (false, "Spotify", 1), "not over and over while it is on");
        // Another was on since.
        songs.known.retain(|(_, said)| said.is_some());
        songs.ask(&on, look);
        songs.answered().await;
        songs.ask(&on, look);
        assert_eq!((songs.is_asking(), on.media(&songs, false).subtitle.as_str(), ASKED.load(Ordering::SeqCst)), (false, "Santana", 2));
        assert!(tokio::time::timeout(Duration::from_millis(20), songs.answered()).await.is_err(), "nothing was asked");
    }
}
