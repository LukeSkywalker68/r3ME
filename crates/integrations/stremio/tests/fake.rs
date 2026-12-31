//! Stremio and Nuvio from the setup to the TV, against a made-up account, add-on and TV box.

use r3cui_sdk::api::*;
use r3cui_sdk::testing::{entry, until};
use shelf::driver::Shelf;
use shelf::testing::FakeBox;
use std::sync::Arc;
use std::time::Duration;
use stremio::driver::{field, nuvio, stremio, NUVIO, STREMIO};
use stremio::testing::{FakeStremio, KEY};

struct On {
    driver: Shelf,
    shield: FakeBox,
    ui: UiPort,
    stage: tokio::sync::watch::Receiver<Stage>,
}

async fn on(driver: Shelf) -> On {
    let shield = FakeBox::default();
    driver.links(Arc::new(shield.clone()));
    let ui = driver.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    let mut stage = ui.view.clone();
    until(&mut stage, |s| s.library.is_some() || s.media.is_some()).await;
    On { driver, shield, ui, stage }
}

fn with_account(fake: &FakeStremio) -> Shelf {
    stremio(&fake.services(), &entry(&STREMIO, &[(field::KEY, KEY)]))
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

    fn cards(&self) -> Vec<(String, String)> {
        self.stage.borrow().library.as_ref().unwrap().list.items.iter().map(|i| (i.title.clone(), i.meta.clone())).collect()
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

fn says(title: &str, subtitle: &str, seconds: u64, paused: bool) -> Option<Media> {
    Some(Media { subtitle: subtitle.into(), paused, position: Duration::from_secs(seconds), ..Media::titled(title) })
}

fn named(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

#[tokio::test]
async fn a_code_signs_in_and_the_accounts_library_and_add_ons_are_there() {
    let fake = FakeStremio::start().await;
    let driver = stremio(&fake.services(), &entry(&STREMIO, &[]));
    assert_eq!(driver.status().borrow().health, Health::NotPaired);
    let mut pairer = driver.pair().unwrap().await.unwrap();
    let shown = pairer.shown().unwrap();
    assert_eq!((shown.code.as_str(), shown.link.as_str()), ("R6ED", "https://link.stremio.com/R6ED"));
    fake.state().approved = true;
    assert_eq!(pairer.finish("").await.unwrap(), [(field::KEY, KEY.to_string())]);

    let mut on = on(with_account(&fake)).await;
    assert_eq!(on.cards(), named(&[("Continue watching", "2 titles"), ("Library", "2 titles"), ("Popular movies", "Catalogue"), ("Popular shows", "Catalogue")]), "and no list that has to be told something first");
    let started = on.open(0, "CONTINUE WATCHING").await;
    let lines: Vec<(&str, &str)> = started.list.items.iter().map(|i| (i.title.as_str(), i.meta.as_str())).collect();
    assert_eq!((lines[0], lines[1].0, started.list.items[0].progress > 0.19), (("Severance", "Season 2 · Episode 3"), "A film 004", true), "the last one watched goes first");
    on.back().await;
    let films = on.open(2, "POPULAR MOVIES").await;
    assert_eq!((films.list.items.len(), films.list.count.as_str(), films.list.items[0].meta.as_str(), films.list.items[0].rating.as_str()), (120, "120 movies", "1970 · 1h 40m", "7.5"), "in pages of fifty");

    fake.state().key = "another".into();
    let out = with_account(&fake);
    assert_eq!(until(&mut out.status(), |s| s.health == Health::NotPaired).await.word(), "Signed out");
}

#[tokio::test]
async fn an_add_on_that_refuses_its_key_is_not_the_account_signed_out() {
    let fake = FakeStremio::start().await;
    let mut on = on(with_account(&fake)).await;
    fake.state().addon_refuses = true;
    on.ui.send(UiIntent::Focus(2));
    on.ui.send(UiIntent::Select);
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.notice == "This add-on refuses its key")).await;
    assert_eq!(on.driver.status().borrow().health, Health::Up);
    on.open(1, "LIBRARY").await;
}

#[tokio::test]
async fn a_series_opens_on_the_episode_the_account_was_last_in() {
    let fake = FakeStremio::start().await;
    let mut on = on(with_account(&fake)).await;
    on.open(3, "POPULAR SHOWS").await;
    let seasons = on.open(0, "SEVERANCE").await;
    assert_eq!((seasons.list.items.iter().map(|i| (i.title.as_str(), i.meta.as_str())).collect::<Vec<_>>(), seasons.focus), (vec![("Season 1", "10 episodes"), ("Season 2", "10 episodes"), ("Specials", "1 episode")], 1));
    on.ui.send(UiIntent::Select);
    let season = until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.list.count.starts_with("Season 2"))).await.library.unwrap();
    assert_eq!((season.focus, season.list.items[2].title.as_str()), (2, "3. Part 3"));
}

#[tokio::test]
async fn a_title_is_opened_in_stremio_and_shown_with_its_poster_once_the_tv_plays_it() {
    let fake = FakeStremio::start().await;
    fake.state().films[4].file = "p.jpg".into();
    let mut on = on(with_account(&fake)).await;
    on.open(2, "POPULAR MOVIES").await;
    on.ui.send(UiIntent::Focus(4));
    on.ui.send(UiIntent::Select);
    eventually("its link is opened", || on.shield.opened() == ["stremio:///detail/movie/tt0000005/tt0000005?autoPlay=true"]).await;
    on.shield.shows("com.stremio.one", None);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(on.stage.borrow().media.is_none(), "it is only open");
    on.shield.shows("com.stremio.one", says("A film 004", "", 1805, false));
    let m = on.media(|_| true).await;
    assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.total.as_secs(), m.seekable), ("A film 004", "1974", 6060, false), "as long as the account says it is");
    assert!((1805..1810).contains(&m.position.as_secs()) && m.poster.ends_with("/pictures/p.jpg"));
    assert_eq!(m.on, Some(r3cui_sdk::spot::Spot::new("192.0.2.28", "Nvidia Shield")));
    on.ui.send(UiIntent::PlayPause);
    eventually("the key is pressed", || on.shield.keys() == [RemoteKey::PlayPause]).await;

    // The remote sleeps and wakes: what plays stays on its screen while the box is asked anew.
    on.ui.send(UiIntent::Shown(false));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    on.shield.shows("com.stremio.one", None);
    on.ui.send(UiIntent::Shown(true));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(on.stage.borrow().media.as_ref().map(|m| m.title.as_str()), Some("A film 004"));
    tokio::time::timeout(Duration::from_secs(8), on.stage.wait_for(|s| s.media.is_none())).await.expect("it is over after all").unwrap();
}

#[tokio::test]
async fn what_was_started_on_the_tv_is_recognised() {
    let fake = FakeStremio::start().await;
    let mut on = on(with_account(&fake)).await;
    // Out of the account's library, by the episode it is in.
    on.shield.shows("com.stremio.one", says("Severance - S2E3", "", 610, false));
    let m = on.media(|_| true).await;
    assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.total.as_secs()), ("Severance", "S2 E3 · Part 3", 2990));
    // Searched for among the add-ons' titles.
    on.shield.shows("com.stremio.one", says("Severance", "S1:E2 – Half Loop", 5, false));
    assert_eq!(on.media(|m| m.subtitle.starts_with("S1")).await.subtitle, "S1 E2 · Part 2");
    on.shield.shows("com.stremio.one", says("A film 007", "1977", 5, true));
    let m = on.media(|m| m.title == "A film 007").await;
    assert_eq!((m.subtitle.as_str(), m.total.as_secs(), m.paused), ("1977", 6000, true), "about as long as it is said to run");
    // Nobody knows it: as the TV has it.
    on.shield.shows("com.stremio.one", says("Home video", "Our garden", 5, false));
    let m = on.media(|m| m.title == "Home video").await;
    assert_eq!((m.subtitle.as_str(), m.total.as_secs()), ("Our garden", 0));
    let before = fake.asked_of_addon().len();
    tokio::time::sleep(Duration::from_millis(2300)).await;
    assert_eq!(fake.asked_of_addon().len(), before, "it is looked up once");
}

#[tokio::test]
async fn nuvio_needs_no_account_and_shows_the_title_for_the_user_to_play() {
    let fake = FakeStremio::start().await;
    let mut on = on(nuvio(&fake.services(), &entry(&NUVIO, &[]))).await;
    assert_eq!(on.cards(), named(&[("Popular movies", "Catalogue"), ("Popular shows", "Catalogue")]));
    on.open(1, "POPULAR SHOWS").await;
    on.open(0, "SEVERANCE").await;
    on.ui.send(UiIntent::Select);
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.list.count.starts_with("Season 1"))).await;
    on.ui.send(UiIntent::Focus(1));
    on.ui.send(UiIntent::Select);
    eventually("its page is opened", || on.shield.opened() == ["nuvio://meta?type=series&id=tt9000001"]).await;
    on.shield.shows("com.nuvio.tv", says("Severance", "S1:E2 – Part 2", 1, false));
    let m = on.media(|_| true).await;
    assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.total.as_secs()), ("Severance", "S1 E2 · Part 2", 3000));
    on.driver.remote().unwrap().send(RemoteKey::Next).unwrap();
    eventually("the series is shown again", || on.shield.opened().len() == 2).await;
}

#[tokio::test]
async fn nuvio_takes_more_add_ons_and_says_which_address_is_none() {
    let (fake, more) = (FakeStremio::start().await, FakeStremio::start().await);
    let bad = nuvio(&fake.services(), &entry(&NUVIO, &[(field::ADDONS, "a.example")]));
    assert_eq!(bad.status().borrow().word(), "An add-on's address begins with https://");
    let address = more.services().cinemeta;
    let on = on(nuvio(&fake.services(), &entry(&NUVIO, &[(field::ADDONS, &format!("{address}, http://127.0.0.1:1/manifest.json"))]))).await;
    assert_eq!(on.cards().len(), 4, "one's own lists beside the usual ones, and one that is away is left out");
    assert!(!more.asked_of_addon().is_empty());
}
