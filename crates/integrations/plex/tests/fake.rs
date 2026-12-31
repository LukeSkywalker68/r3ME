//! Plex from the code to the TV, against a made-up plex.tv and server.

use plex::driver::{field, start, SPEC};
use plex::testing::{FakePlex, ACCOUNT, MACHINE, TOKEN};
use r3cui_sdk::api::*;
use r3cui_sdk::testing::{entry, until};
use shelf::driver::Shelf;
use shelf::testing::FakeBox;
use std::sync::Arc;
use std::time::Duration;

struct On {
    driver: Shelf,
    shield: FakeBox,
    ui: UiPort,
    stage: tokio::sync::watch::Receiver<Stage>,
}

fn signed_in(fake: &FakePlex, more: &[(&str, &str)]) -> Shelf {
    start(&fake.plex_tv(), &entry(&SPEC, &[&[(field::TOKEN, ACCOUNT), (field::CLIENT, "me")], more].concat()))
}

async fn on(fake: &FakePlex) -> On {
    on_with(fake, &[]).await
}

async fn on_with(fake: &FakePlex, more: &[(&str, &str)]) -> On {
    let driver = signed_in(fake, more);
    let shield = FakeBox::default();
    driver.links(Arc::new(shield.clone()));
    let ui = driver.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    let mut stage = ui.view.clone();
    until(&mut stage, |s| s.library.is_some() || s.media.is_some()).await;
    On { driver, shield, ui, stage }
}

impl On {
    async fn open(&mut self, at: usize, heading: &str) -> Library {
        self.ui.send(UiIntent::Focus(at));
        self.ui.send(UiIntent::Select);
        until(&mut self.stage, |s| s.library.as_ref().is_some_and(|l| l.list.heading == heading)).await.library.unwrap()
    }

    /// To the first list. A key and a touch come by ways of their own, so one waits for the other here.
    async fn back(&mut self) {
        self.driver.remote().unwrap().send(RemoteKey::Back).unwrap();
        until(&mut self.stage, |s| s.library.as_ref().is_some_and(|l| l.list.heading == "LIBRARY")).await;
    }

    async fn media(&mut self, ok: impl Fn(&Media) -> bool) -> Media {
        until(&mut self.stage, |s| s.media.as_ref().is_some_and(&ok)).await.media.unwrap()
    }
}

async fn eventually(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what}");
}

#[tokio::test]
async fn a_code_approves_the_remote_and_the_server_is_found_by_itself() {
    let fake = FakePlex::start().await;
    let driver = start(&fake.plex_tv(), &entry(&SPEC, &[]));
    assert_eq!(driver.status().borrow().health, Health::NotPaired);
    let mut pairer = driver.pair().unwrap().await.unwrap();
    assert_eq!(pairer.shown().unwrap(), ShownCode { code: "6WDL".into(), page: "https://plex.tv/link".into(), link: "https://plex.tv/link?pin=6WDL".into() });
    fake.state().approved = true;
    let paired = pairer.finish("").await.unwrap();
    let fields: Vec<(&str, &str)> = paired.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let driver = start(&fake.plex_tv(), &entry(&SPEC, &fields));
    let kept = until(&mut driver.renewed().unwrap(), |k| !k.is_empty()).await;
    assert_eq!(kept, [(field::ADDRESS, fake.address()), (field::MACHINE, MACHINE.into()), (field::SERVER_TOKEN, TOKEN.into())], "at home, by the one of its addresses that works");
    until(&mut driver.status(), |s| s.health == Health::Up).await;

    let asked = fake.asked_of_plex_tv().len();
    let more: Vec<(&str, &str)> = fields.iter().copied().chain(kept.iter().map(|(k, v)| (*k, v.as_str()))).collect();
    let driver = start(&fake.plex_tv(), &entry(&SPEC, &more));
    until(&mut driver.status(), |s| s.health == Health::Up).await;
    assert_eq!(fake.asked_of_plex_tv().len(), asked, "the way there is known: plex.tv is not asked again");

    // The server's token was taken back: plex.tv has the new one.
    fake.state().token = "another".into();
    let driver = start(&fake.plex_tv(), &entry(&SPEC, &more));
    let kept = until(&mut driver.renewed().unwrap(), |k| !k.is_empty()).await;
    assert!(kept.contains(&(field::SERVER_TOKEN, "another".to_string())));
}

#[tokio::test]
async fn the_first_list_and_a_library_by_its_letters() {
    let fake = FakePlex::start().await;
    let mut on = on(&fake).await;
    let list = on.stage.borrow().library.clone().unwrap().list;
    let cards: Vec<(&str, &str)> = list.items.iter().map(|i| (i.title.as_str(), i.meta.as_str())).collect();
    assert_eq!(cards, [("Continue watching", "2 titles"), ("Movies", "120 movies"), ("TV Shows", "1 show")]);
    assert_eq!((list.items[0].scenes[0].line.as_str(), list.items[0].scenes[1].line.as_str()), ("A film 004 · 1h 10m left", "Severance · S2 E1"));
    assert!(list.items[1].poster.contains("/photo/:/transcode?width=680&height=383") && list.items[1].poster.contains("X-Plex-Token=server-token"));
    let movies = on.open(1, "MOVIES").await;
    assert_eq!((movies.list.items.len(), movies.list.items[0].meta.as_str(), movies.list.items[0].rating.as_str(), movies.list.items[0].genre.as_str()), (120, "1970 · 1h 40m", "7.5", "Drama"));
    eventually("the letters are asked for", || fake.asked().iter().any(|a| a.contains("/firstCharacter?"))).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let keys = on.driver.remote().unwrap();
    keys.send(RemoteKey::ChannelDown).unwrap();
    assert_eq!(until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.focus > 0)).await.library.unwrap().focus, 5);
    on.ui.send(UiIntent::Focus(110));
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.list.items[110].title.ends_with("110"))).await;
    on.back().await;
    let shows = on.open(2, "TV SHOWS").await;
    assert_eq!((shows.list.items[0].meta.as_str(), shows.list.items[0].progress), ("2022 · 10 left", 0.5));
    let seasons = on.open(0, "SEVERANCE").await;
    assert_eq!((seasons.list.items.len(), seasons.focus), (2, 1));
    on.ui.send(UiIntent::Select);
    let season = until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.list.count.starts_with("Season 2"))).await.library.unwrap();
    assert_eq!((season.list.items[0].title.as_str(), season.list.items[0].wide), ("1. Part 1", true));
}

#[tokio::test]
async fn a_title_is_played_by_its_link_and_followed_and_paused_by_the_boxs_keys() {
    let fake = FakePlex::start().await;
    let mut on = on(&fake).await;
    on.open(1, "MOVIES").await;
    on.ui.send(UiIntent::Focus(4));
    on.ui.send(UiIntent::Select);
    eventually("its link is opened", || on.shield.opened() == [format!("plex://server://{MACHINE}/com.plexapp.plugins.library/library/metadata/5?viewOffset=1800000&autoPlay=1")]).await;
    fake.tv("SHIELD Android TV", "192.0.2.28", false);
    fake.plays("SHIELD Android TV", "5", 1800.0);
    let m = on.media(|_| true).await;
    assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.total.as_secs(), m.format.as_str()), ("A film 004", "1974", 6000, "truehd Atmos 8 channels"));
    assert_eq!((m.seekable, m.audio.len()), (false, 0), "it is not told over the network");
    assert!(m.poster.contains("width=480&height=720") && m.poster.contains("%2Flibrary%2Fmetadata%2F5%2Fthumb%2F1"));
    on.ui.send(UiIntent::PlayPause);
    eventually("the key is pressed", || on.shield.keys() == [RemoteKey::PlayPause]).await;
    assert!(fake.state().told.is_empty());
}

#[tokio::test]
async fn a_player_that_offers_it_is_told_over_the_network() {
    let fake = FakePlex::start().await;
    fake.tv("SHIELD", "192.0.2.28", true);
    let mut on = on(&fake).await;
    on.open(1, "MOVIES").await;
    on.ui.send(UiIntent::Focus(4));
    on.ui.send(UiIntent::Select);
    let m = on.media(|_| true).await;
    assert!((1800..1806).contains(&m.position.as_secs()) && m.seekable);
    assert_eq!((m.audio.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), m.audio_current, m.subtitles.len(), m.subtitle_current), (vec!["English", "Dutch"], Some(0), 1, None));
    on.ui.send(UiIntent::Audio(1));
    on.media(|m| m.audio_current == Some(1)).await;
    on.ui.send(UiIntent::Subtitle(Some(0)));
    on.media(|m| m.subtitle_current == Some(0)).await;
    on.ui.send(UiIntent::Subtitle(None));
    on.media(|m| m.subtitle_current.is_none()).await;
    on.ui.send(UiIntent::Seek(30));
    eventually("sought", || fake.state().told.contains(&"seekTo".to_string())).await;
    on.ui.send(UiIntent::PlayPause);
    eventually("paused", || fake.state().told.contains(&"pause".to_string())).await;
    on.driver.remote().unwrap().send(RemoteKey::Stop).unwrap();
    until(&mut on.stage, |s| s.media.is_none()).await;
    assert_eq!(fake.state().told, ["playMedia", "setStreams", "setStreams", "setStreams", "seekTo", "pause", "stop"]);
    assert!(on.shield.opened().is_empty() && on.shield.keys().is_empty());
}

#[tokio::test]
async fn the_next_episode_may_be_in_the_next_season() {
    let fake = FakePlex::start().await;
    fake.tv("SHIELD", "192.0.2.28", true);
    fake.plays("SHIELD", "1110", 60.0);
    let mut on = on(&fake).await;
    assert_eq!(on.media(|_| true).await.subtitle, "S1 E10 · Part 10");
    on.driver.remote().unwrap().send(RemoteKey::Next).unwrap();
    on.media(|m| m.subtitle == "S2 E1 · Part 1").await;
}

#[tokio::test]
async fn on_a_friends_server_nobody_says_what_plays_but_titles_start() {
    let fake = FakePlex::start().await;
    fake.state().owner = false;
    let mut on = on(&fake).await;
    on.open(1, "MOVIES").await;
    on.ui.send(UiIntent::Select);
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.notice.contains("was told to play it"))).await;
    assert_eq!((on.shield.opened().len(), on.driver.status().borrow().health), (1, Health::Up));
}

#[tokio::test]
async fn the_server_is_picked_by_name_from_those_of_the_account() {
    let fake = FakePlex::start().await;
    fake.state().others = vec!["A friend's".into()];
    let driver = signed_in(&fake, &[]);
    let names: Vec<String> = driver.targets(TargetKind::Server).await.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Home", "A friend's"], "one's own first, and no players");
    let away = signed_in(&fake, &[(field::SERVER, "a friend's")]);
    until(&mut away.status(), |s| s.health == Health::Down).await;
    let gone = signed_in(&fake, &[(field::SERVER, "Attic")]);
    assert_eq!(until(&mut gone.status(), |s| s.health == Health::NotSetUp).await.word(), "The chosen server is not on this Plex account");
    let out = start(&fake.plex_tv(), &entry(&SPEC, &[(field::TOKEN, "old")]));
    until(&mut out.status(), |s| s.health == Health::NotPaired).await;
}

fn names(all: Vec<Target>) -> Vec<String> {
    all.into_iter().map(|t| t.name).collect()
}

#[tokio::test]
async fn of_everybody_on_the_server_ones_own_playback_is_shown_or_that_on_the_tv_here() {
    let fake = FakePlex::start().await;
    // A friend's house has the same addresses, and a TV box of the same name.
    fake.tv_of("cid", "SHIELD", "192.0.2.28", false);
    fake.plays("SHIELD", "2", 60.0);
    let mut on = on(&fake).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(on.stage.borrow().media.is_none());
    assert_eq!(names(on.driver.targets(TargetKind::MediaPlayer).await), ["Nvidia Shield"], "nor is theirs offered to play on");
    fake.tv_of("Kids", "Den", "192.0.2.28", true);
    fake.plays("Den", "3", 60.0);
    let here = on.media(|_| true).await;
    assert_eq!((here.title.as_str(), here.viewer.as_str(), here.on.unwrap().name.as_str()), ("A film 002", "Kids", "Nvidia Shield"));
    assert_eq!(names(on.driver.targets(TargetKind::Viewer).await), ["ann", "Bob", "cid", "Kids"], "whom it is for first, and nobody without a name");

    let mut cid = on_with(&fake, &[(VIEWER, "CID")]).await;
    assert_eq!(cid.media(|_| true).await.title, "A film 001", "the one named in the setup");
}

#[tokio::test]
async fn the_library_can_be_that_of_another_profile_of_the_home() {
    let fake = FakePlex::start().await;
    let mut kids = on_with(&fake, &[(field::PROFILE, "kids")]).await;
    let list = kids.stage.borrow().library.clone().unwrap().list;
    assert_eq!((list.items[0].meta.as_str(), list.items[0].scenes[0].line.as_str()), ("1 title", "B film 007"), "what they have started");
    assert!(list.items[1].poster.contains("X-Plex-Token=kids-token"));
    assert_eq!(names(kids.driver.targets(TargetKind::Profile).await), ["ann", "Bob", "Kids"]);
    fake.tv_of("Kids", "Bedroom", "192.0.2.30", true);
    fake.tv("Attic", "192.0.2.31", false);
    fake.plays("Bedroom", "3", 60.0);
    fake.plays("Attic", "4", 60.0);
    let theirs = kids.media(|_| true).await;
    assert_eq!((theirs.title.as_str(), theirs.viewer.as_str()), ("A film 002", ""), "what plays is still asked as the owner, and is about them");

    // It is kept, so plex.tv is not asked again.
    let kept = kids.driver.renewed().unwrap().borrow().clone();
    let asked = fake.asked_of_plex_tv().len();
    let more: Vec<(&str, &str)> = kept.iter().map(|(k, v)| (*k, v.as_str())).chain([(field::PROFILE, "Kids")]).collect();
    let again = signed_in(&fake, &more);
    until(&mut again.status(), |s| s.health == Health::Up).await;
    assert_eq!(fake.asked_of_plex_tv().len(), asked);
    // Another profile does not go by the login of that one.
    let other: Vec<(&str, &str)> = kept.iter().map(|(k, v)| (*k, v.as_str())).chain([(field::PROFILE, "Bob"), (field::PIN, "4321")]).collect();
    let bob = signed_in(&fake, &other);
    let kept = until(&mut bob.renewed().unwrap(), |k| k.iter().any(|(k, v)| *k == field::PROFILE_LOGIN && v.ends_with("Bob"))).await;
    assert!(kept.contains(&(field::PROFILE_LOGIN, "78 bob-token Bob".to_string())));
}

#[tokio::test]
async fn a_profile_that_cannot_be_had_is_said_and_asked_for_once() {
    let fake = FakePlex::start().await;
    let word = |more: Vec<(&'static str, &'static str)>| {
        let driver = signed_in(&fake, &more);
        async move { until(&mut driver.status(), |s| s.health == Health::NotSetUp).await.word().to_string() }
    };
    assert_eq!(word(vec![(field::PROFILE, "Bob")]).await, "Profile PIN missing");
    assert_eq!(word(vec![(field::PROFILE, "Bob"), (field::PIN, "1111")]).await, "Wrong profile PIN");
    assert_eq!(word(vec![(field::PROFILE, "Zoe")]).await, "There is no profile Zoe in this Plex Home");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let tries = fake.asked_of_plex_tv().iter().filter(|a| a.contains("/switch?pin=1111")).count();
    assert_eq!(tries, 1, "wrong ones are counted");
    // One's own needs no switching, and so no PIN; and an account may be in no Home at all.
    let own = signed_in(&fake, &[(field::PROFILE, "Ann")]);
    until(&mut own.status(), |s| s.health == Health::Up).await;
    fake.state().no_home = true;
    let alone = signed_in(&fake, &[]);
    until(&mut alone.status(), |s| s.health == Health::Up).await;
    assert!(alone.targets(TargetKind::Profile).await.is_empty());
}
