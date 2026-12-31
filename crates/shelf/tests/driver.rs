//! The driver against a made-up server and a made-up TV box: browsing, starting titles, and telling what plays.

use r3cui_sdk::api::*;
use r3cui_sdk::testing::{entry, until};
use r3cui_sdk::DriverEntry;
use shelf::driver::{Shelf, PLAY_ON, SEEN};
use shelf::http::Error;
use shelf::server::{Link, Opens, Player, Playing, Stream};
use shelf::testing::{episode, film, FakeBox, FakeServer, FAKE};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

struct On {
    server: FakeServer,
    shield: FakeBox,
    driver: Shelf,
    ui: UiPort,
    stage: watch::Receiver<Stage>,
}

/// The driver on screen with its first list up.
async fn on(server: FakeServer) -> On {
    let (shield, driver) = (FakeBox::default(), Shelf::start(server.clone(), &DriverEntry::new("fake-server")));
    driver.links(Arc::new(shield.clone()));
    let ui = driver.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    let mut stage = ui.view.clone();
    until(&mut stage, |s| s.library.is_some() || s.media.is_some()).await;
    On { server, shield, driver, ui, stage }
}

impl On {
    fn library(&self) -> Library {
        self.stage.borrow().library.clone().expect("a list on show")
    }

    async fn notice(&mut self, has: &str) -> String {
        until(&mut self.stage, |s| s.library.as_ref().is_some_and(|l| l.notice.contains(has))).await.library.unwrap().notice
    }

    async fn heading(&mut self, is: &str) -> Library {
        until(&mut self.stage, |s| s.library.as_ref().is_some_and(|l| l.list.heading == is)).await.library.unwrap()
    }

    async fn media(&mut self, ok: impl Fn(&Media) -> bool) -> Media {
        until(&mut self.stage, |s| s.media.as_ref().is_some_and(&ok)).await.media.unwrap()
    }

    fn key(&self, key: RemoteKey) {
        self.driver.remote().unwrap().send(key).unwrap();
    }

    /// Highlights the first list's first card, and opens it.
    async fn films(&mut self) -> Library {
        self.ui.send(UiIntent::Focus(0));
        self.ui.send(UiIntent::Select);
        self.heading("FILMS").await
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
async fn a_library_is_browsed_by_letter_and_in_parts() {
    let mut on = on(FakeServer::default()).await;
    let first = on.library();
    assert_eq!((first.list.heading.as_str(), first.list.look, first.list.items.len(), first.back), ("LIBRARY", Look::Cards, 2, false));
    assert_eq!((first.list.items[0].named, first.list.items[0].scenes.len()), (true, 3));
    let films = on.films().await;
    assert_eq!((films.list.items.len(), films.back, films.list.items[0].title.as_str(), films.list.items[150].title.as_str()), (200, true, "A film 000", ""));
    tokio::time::sleep(Duration::from_millis(100)).await;
    on.key(RemoteKey::ChannelDown);
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.focus == 8)).await;
    on.ui.send(UiIntent::Focus(150));
    let there = until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.list.items[150].title == "T film 150")).await.library.unwrap();
    assert_eq!((there.list.id, there.focus), (films.list.id, 150), "the list on show stays");
    on.key(RemoteKey::Back);
    on.heading("LIBRARY").await;
    on.ui.send(UiIntent::Focus(1));
    on.ui.send(UiIntent::Select);
    on.heading("SHOWS").await;
    on.key(RemoteKey::Select);
    let season = on.heading("THE SHOW").await;
    assert_eq!((season.list.count.as_str(), season.focus, season.list.items[1].title.as_str()), ("Season 1 · 3 episodes", 1, "2. Part 2"), "its only season at once, on the first not watched");
}

#[tokio::test]
async fn one_touch_plays_a_title_where_it_was_left_and_shows_it() {
    let server = FakeServer::default();
    server.tv("SHIELD");
    let mut on = on(server).await;
    on.films().await;
    on.ui.send(UiIntent::Focus(4));
    on.ui.send(UiIntent::Select);
    let media = on.media(|_| true).await;
    assert_eq!((media.title.as_str(), media.subtitle.as_str(), media.poster.as_str(), media.backdrop.as_str()), ("A film 004", "2000", "poster-4", "wide-4"));
    assert_eq!((media.position.as_secs(), media.total.as_secs(), media.seekable, media.paused), (1800, 6000, true, false));
    assert_eq!(media.on, Some(r3cui_sdk::spot::Spot::new("192.0.2.28", "Nvidia Shield")), "at the box, by its address");
    assert_eq!(on.server.told(), ["SHIELD starts film-4 at 1800"]);
    assert!(on.shield.opened().is_empty(), "the app was open");
    assert!(on.stage.borrow().library.is_none());

    on.ui.send(UiIntent::PlayPause);
    on.media(|m| m.paused).await;
    on.ui.send(UiIntent::PlayPause);
    on.media(|m| !m.paused).await;
    for _ in 0..3 {
        on.ui.send(UiIntent::Seek(10));
    }
    let sought = on.media(|m| m.position.as_secs() >= 1830).await;
    assert!(sought.position.as_secs() < 1835);
    eventually("the presses went out as one", || on.server.told().iter().filter(|t| t.contains("Seek")).count() == 1).await;

    on.ui.send(UiIntent::Back);
    let over = on.heading("FILMS").await;
    assert!(over.back && on.stage.borrow().media.is_some(), "the library over what plays");
    on.key(RemoteKey::Stop);
    until(&mut on.stage, |s| s.media.is_none() && s.library.is_some()).await;
}

#[tokio::test]
async fn a_touch_does_not_end_what_plays_without_asking() {
    let server = FakeServer::default();
    server.tv("SHIELD");
    server.plays("SHIELD", Some(Playing::new(film(1), false, 60.0)));
    let mut on = on(server).await;
    on.media(|m| m.title == "A film 001").await;
    on.ui.send(UiIntent::Back);
    on.films().await;
    on.ui.send(UiIntent::Focus(2));
    on.ui.send(UiIntent::Select);
    assert_eq!(on.notice("again").await, "Tap again to play this instead");
    assert!(on.server.told().is_empty());
    on.ui.send(UiIntent::Select);
    on.media(|m| m.title == "A film 002").await;
}

#[tokio::test]
async fn a_closed_app_is_opened_by_the_tvs_box_and_told_then() {
    let mut on = on(FakeServer::default()).await;
    on.films().await;
    on.ui.send(UiIntent::Select);
    on.notice("Opening Films on Nvidia Shield").await;
    eventually("its app is opened", || on.shield.opened() == ["films://home"]).await;
    on.server.tv("SHIELD");
    on.media(|m| m.title == "A film 000").await;
    assert_eq!(on.server.told(), ["SHIELD starts film-0 at 0"]);
}

#[tokio::test]
async fn an_app_that_asks_who_is_watching_gets_the_keys_and_the_title_starts_after_all() {
    let mut on = on(FakeServer::default()).await;
    on.films().await;
    on.ui.send(UiIntent::Focus(5));
    on.ui.send(UiIntent::Select);
    eventually("its app is opened", || on.shield.opened() == ["films://home"]).await;
    // It gets a while to be ready by itself.
    tokio::time::timeout(Duration::from_secs(20), on.stage.wait_for(|s| s.library.as_ref().is_some_and(|l| l.notice.contains("who is watching")))).await.expect("the user is asked").unwrap();
    on.key(RemoteKey::Right);
    on.key(RemoteKey::Select);
    eventually("the keys arrive there", || on.shield.keys() == [RemoteKey::Right, RemoteKey::Select]).await;
    on.server.tv("SHIELD");
    on.media(|m| m.title == "A film 005").await;
    assert_eq!(on.server.told(), ["SHIELD starts film-5 at 0"], "without another touch");
}

#[tokio::test]
async fn a_title_of_an_impossible_length_is_still_shown() {
    let server = FakeServer::default();
    server.tv("SHIELD");
    server.plays("SHIELD", Some(Playing { length: 1e300, ..Playing::new(film(1), false, 1e300) }));
    let mut on = on(server).await;
    let media = on.media(|_| true).await;
    assert_eq!((media.title.as_str(), media.total), ("A film 001", Duration::ZERO));
}

#[tokio::test]
async fn a_link_may_play_the_title_by_itself() {
    let server = FakeServer::default();
    server.state().link = Some(Link::new("films://play/", Opens::Title));
    let mut on = on(server).await;
    on.films().await;
    on.ui.send(UiIntent::Select);
    eventually("the link is opened", || on.shield.opened() == ["films://play/film-0"]).await;
    on.server.tv("SHIELD");
    on.server.plays("SHIELD", Some(Playing::new(film(0), false, 0.0)));
    on.media(|m| m.title == "A film 000").await;
    assert!(on.server.told().is_empty(), "nobody else had to be told");
}

#[tokio::test]
async fn where_the_app_wants_a_choice_the_keys_go_to_the_tv_until_it_plays() {
    let server = FakeServer::default();
    server.state().link = Some(Link::new("films://page/", Opens::Page));
    let mut on = on(server).await;
    on.films().await;
    on.ui.send(UiIntent::Select);
    eventually("the link is opened", || on.shield.opened() == ["films://page/film-0"]).await;
    on.notice("Choose on the TV").await;
    for key in [RemoteKey::Down, RemoteKey::Select, RemoteKey::Back] {
        on.key(key);
    }
    eventually("the keys arrive there", || on.shield.keys() == [RemoteKey::Down, RemoteKey::Select, RemoteKey::Back]).await;
    assert_eq!(on.library().list.heading, "FILMS", "and move nothing here");
    on.key(RemoteKey::Home);
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.notice.is_empty())).await;
    on.key(RemoteKey::Down);
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.focus == 3)).await;
    assert_eq!(on.shield.keys().len(), 3);

    on.ui.send(UiIntent::Focus(0));
    on.ui.send(UiIntent::Select);
    on.notice("Choose on the TV").await;
    let tv = Player { obeys: false, starts: false, playing: Some(Playing::new(film(0), false, 0.0)), ..on.server.tv("SHIELD") };
    on.server.state().players = vec![tv];
    on.media(|_| true).await;
    on.key(RemoteKey::Right);
    eventually("the app on the TV moves on by itself", || on.shield.keys().last() == Some(&RemoteKey::Right)).await;
    on.key(RemoteKey::Back);
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.notice.is_empty())).await;
    assert_eq!(on.shield.keys().len(), 4, "keys are the library's again");
}

#[tokio::test]
async fn an_app_that_cannot_be_told_is_paused_by_the_keys_of_its_box() {
    let server = FakeServer::default();
    let tv = Player { obeys: false, starts: false, playing: Some(Playing { audio: vec![Stream { id: 1, track: Track { label: "English".into(), detail: String::new() } }], ..Playing::new(film(3), false, 60.0) }), ..server.tv("SHIELD") };
    server.state().players = vec![tv];
    let mut on = on(server).await;
    let media = on.media(|_| true).await;
    assert_eq!((media.seekable, media.audio.len(), media.total.as_secs()), (false, 0, 6000), "nothing is offered that it does not take");
    on.ui.send(UiIntent::PlayPause);
    eventually("the key is pressed", || on.shield.keys() == [RemoteKey::PlayPause]).await;
    assert!(on.media(|m| m.paused).await.paused && on.server.told().is_empty());
}

#[tokio::test]
async fn the_next_key_goes_on_to_the_next_episode() {
    let server = FakeServer::default();
    server.tv("SHIELD");
    server.plays("SHIELD", Some(Playing::new(episode(2), false, 60.0)));
    let mut on = on(server).await;
    let media = on.media(|_| true).await;
    assert_eq!((media.title.as_str(), media.subtitle.as_str()), ("The Show", "S1 E2 · Part 2"));
    on.key(RemoteKey::Next);
    on.media(|m| m.subtitle == "S1 E3 · Part 3").await;
    on.key(RemoteKey::Next);
    on.key(RemoteKey::Back);
    on.notice("No next episode").await;
}

#[tokio::test]
async fn a_server_that_is_away_is_tried_again_and_one_that_wants_a_login_is_not() {
    let server = FakeServer::default();
    server.state().fails = Some(Error::Unreachable("dns".into()));
    let driver = Shelf::start(server.clone(), &DriverEntry::new("fake-server"));
    let mut status = driver.status();
    until(&mut status, |s| s.health == Health::Down).await;
    server.state().fails = None;
    until(&mut status, |s| s.health == Health::Up).await;

    let server = FakeServer::default();
    server.state().fails = Some(Error::SignedOut);
    let driver = Shelf::start(server, &DriverEntry::new("fake-server"));
    assert_eq!(until(&mut driver.status(), |s| s.health == Health::NotPaired).await.word(), "Signed out");
}

#[tokio::test]
async fn a_server_that_answers_again_is_there_again() {
    let mut on = on(FakeServer::default()).await;
    let mut status = on.driver.status();
    {
        // Who asks what plays hears nothing meanwhile: the lists alone have to tell.
        let mut server = on.server.state();
        (server.holds, server.fails) = (true, Some(Error::Unreachable("dns".into())));
    }
    on.ui.send(UiIntent::Focus(0));
    on.ui.send(UiIntent::Select);
    until(&mut status, |s| s.health == Health::Down).await;
    on.server.state().fails = None;
    on.films().await;
    until(&mut status, |s| s.health == Health::Up).await;
}

#[tokio::test]
async fn a_user_who_may_not_know_what_plays_can_still_start_titles() {
    let server = FakeServer::default();
    (server.state().secret, server.state().link) = (true, Some(Link::new("films://play/", Opens::Title)));
    let mut on = on(server).await;
    on.films().await;
    on.ui.send(UiIntent::Select);
    on.notice("Nvidia Shield was told to play it").await;
    assert_eq!(on.driver.status().borrow().health, Health::Up);
}

#[tokio::test]
async fn going_to_the_input_opens_the_app_unless_it_is_open() {
    let on = on(FakeServer::default()).await;
    on.shield.shows("org.example.films", None);
    on.ui.send(UiIntent::Picked);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(on.shield.opened().is_empty(), "it is in front already");
    on.shield.shows("com.example.other", None);
    on.ui.send(UiIntent::Picked);
    eventually("it is opened", || on.shield.opened() == ["films://home"]).await;
}

#[tokio::test]
async fn the_players_to_pick_from_are_the_tvs_first() {
    let server = FakeServer::default();
    server.tv("Shield");
    let phone = Player { is_tv: false, name: "A phone".into(), id: "p".into(), ..server.tv("x") };
    server.state().players.retain(|p| p.name != "x");
    server.state().players.push(phone);
    let driver = Shelf::start(server, &DriverEntry::new("fake-server"));
    let names: Vec<String> = driver.targets(TargetKind::MediaPlayer).await.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Shield", "A phone"]);
}

fn two_boxes() -> FakeBox {
    let shield = FakeBox::default();
    let a_box = |id: &str, name: &str, address: &str| LinkBox { id: id.into(), name: name.into(), address: address.into(), ..Default::default() };
    // The first two are one device, set up as both kinds of it.
    shield.set(vec![a_box("shield", "Nvidia Shield", "192.0.2.28"), a_box("androidtv", "Android TV", "192.0.2.28"), a_box("appletv", "Apple TV", "192.0.2.29")]);
    shield
}

#[tokio::test]
async fn of_several_boxes_it_is_the_one_named_or_else_the_one_last_used() {
    let start = |fields: &[(&str, &str)]| {
        let (server, boxes) = (FakeServer::default(), two_boxes());
        server.state().link = Some(Link::new("films://play/", Opens::Title));
        let driver = Shelf::start(server.clone(), &entry(&FAKE, fields));
        driver.links(Arc::new(boxes.clone()));
        let ui = driver.ui().unwrap();
        ui.send(UiIntent::Shown(true));
        let stage = ui.view.clone();
        On { server, shield: boxes, driver, ui, stage }
    };
    let mut one = start(&[]);
    until(&mut one.stage, |s| s.library.is_some()).await;
    one.films().await;
    one.ui.send(UiIntent::Select);
    assert_eq!(until(&mut one.stage, |s| s.library.as_ref().is_some_and(|l| l.notice.starts_with("Which"))).await.library.unwrap().notice, "Which TV? Pick it under Integrations, Films, Play on.");
    let names: Vec<String> = one.driver.targets(TargetKind::MediaPlayer).await.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Nvidia Shield", "Apple TV"], "the boxes, each once");

    let mut set = start(&[(PLAY_ON, "Apple TV")]);
    until(&mut set.stage, |s| s.library.is_some()).await;
    set.films().await;
    set.ui.send(UiIntent::Select);
    set.notice("Opening Films on Apple TV").await;
    // It plays there: the one it is used on from now on, whatever plays on another.
    set.server.tv("Bedroom");
    set.server.plays("Bedroom", Some(Playing::new(film(7), false, 0.0)));
    let apple = Player { id: "a".into(), name: "Living room".into(), address: "192.0.2.29".into(), playing: Some(Playing::new(film(0), false, 0.0)), ..set.server.tv("x") };
    set.server.state().players.retain(|p| p.name != "x");
    set.server.state().players.push(apple);
    assert_eq!(set.media(|_| true).await.title, "A film 000");
    let kept = until(&mut set.driver.renewed().unwrap(), |k| !k.is_empty()).await;
    assert_eq!(kept, [(SEEN, "192.0.2.29 Apple TV".to_string())]);

    let mut last = start(&[(SEEN, "192.0.2.28 Nvidia Shield")]);
    until(&mut last.stage, |s| s.library.is_some()).await;
    last.films().await;
    last.ui.send(UiIntent::Select);
    last.notice("Opening Films on Nvidia Shield").await;
}

/// Somebody else's device, that plays this film. Its address is not known, as with a server behind a proxy.
fn of(who: &str, name: &str, i: usize) -> Player {
    Player { id: format!("{name} of {who}"), name: name.into(), is_tv: true, starts: true, obeys: true, viewers: vec![who.into()], playing: Some(Playing::new(film(i), false, 60.0)), ..Default::default() }
}

/// The driver on screen, set up like this, with these players on the server.
async fn on_with(fields: &[(&str, &str)], players: Vec<Player>, shield: FakeBox) -> On {
    let server = FakeServer::default();
    server.state().players = players;
    let driver = Shelf::start(server.clone(), &entry(&FAKE, fields));
    driver.links(Arc::new(shield.clone()));
    let ui = driver.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    let mut stage = ui.view.clone();
    until(&mut stage, |s| s.library.is_some() || s.media.is_some()).await;
    // What plays is known by then.
    tokio::time::sleep(Duration::from_millis(150)).await;
    On { server, shield, driver, ui, stage }
}

fn says(title: &str) -> Option<Media> {
    Some(Media::titled(title))
}

#[tokio::test]
async fn what_other_people_watch_elsewhere_stays_theirs() {
    let mut on = on_with(&[], vec![of("Bob", "SHIELD", 1), of("Cid", "SHIELD", 2), of("Bob", "Bedroom", 3)], FakeBox::default()).await;
    assert!(on.stage.borrow().media.is_none() && on.stage.borrow().library.is_some());
    let names: Vec<String> = on.driver.targets(TargetKind::MediaPlayer).await.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Nvidia Shield"], "nor are their devices offered to play on");
    let own = Player { address: String::new(), playing: Some(Playing::new(film(5), false, 0.0)), ..on.server.tv("SHIELD") };
    on.server.state().players.last_mut().unwrap().clone_from(&own);
    let media = on.media(|_| true).await;
    assert_eq!((media.title.as_str(), media.viewer.as_str()), ("A film 005", ""), "one's own is");
}

#[tokio::test]
async fn the_tvs_own_word_tells_who_of_them_is_watching_there() {
    let shield = FakeBox::default();
    shield.shows("org.example.films", says("A film 002"));
    let mut on = on_with(&[], vec![of("Bob", "SHIELD", 1), of("Cid", "SHIELD", 2)], shield).await;
    let media = on.media(|m| m.title == "A film 002").await;
    assert_eq!((media.viewer.as_str(), media.on.unwrap().name.as_str()), ("Cid", "Nvidia Shield"));
    on.shield.shows("org.example.films", says("A film 001"));
    assert_eq!(on.media(|m| m.title == "A film 001").await.viewer, "Bob", "as soon as it says something else");
    on.shield.shows("org.example.films", says("An app"));
    until(&mut on.stage, |s| s.media.is_none()).await;
    on.shield.shows("com.example.other", says("A film 001"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(on.stage.borrow().media.is_none(), "another app's title is none of this server's");
}

#[tokio::test]
async fn the_setup_can_say_whose_playback_is_shown() {
    let all = || vec![of("Bob", "Bedroom", 1), of("Cid", "Attic", 2), Player { playing: Some(Playing::new(film(3), false, 0.0)), mine: true, ..of("Ann", "SHIELD", 3) }];
    let mut ann = on_with(&[], all(), FakeBox::default()).await;
    assert_eq!(ann.media(|_| true).await.title, "A film 003");
    let mut cid = on_with(&[(VIEWER, "Cid")], all(), FakeBox::default()).await;
    let media = cid.media(|_| true).await;
    assert_eq!((media.title.as_str(), media.viewer.as_str(), media.on.unwrap().name.as_str()), ("A film 002", "", "Attic"));
    let names: Vec<String> = cid.driver.targets(TargetKind::Viewer).await.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Ann", "Bob", "Cid"]);

    // For this TV alone it is somebody else, and one the server does not know is another server's.
    let named = |who: &str| {
        let shield = FakeBox::default();
        shield.set(shield.boxes().into_iter().map(|b| LinkBox { viewer: Some(who.into()), ..b }).collect());
        shield
    };
    let mut bob = on_with(&[(VIEWER, "Cid")], all(), named("Bob")).await;
    assert_eq!(bob.media(|m| m.title == "A film 001").await.on.unwrap().name, "Bedroom");
    let mut other = on_with(&[(VIEWER, "Cid")], all(), named("Zoe")).await;
    assert_eq!(other.media(|_| true).await.title, "A film 002");
}

#[tokio::test]
async fn the_tv_looked_at_is_shown_also_where_titles_go_to_another() {
    let boxes = FakeBox::default();
    let a_box = |id: &str, name: &str, address: &str, watched| LinkBox { id: id.into(), name: name.into(), address: address.into(), watched, ..Default::default() };
    boxes.set(vec![a_box("shield", "Nvidia Shield", "192.0.2.28", false), a_box("appletv", "Apple TV", "192.0.2.29", true)]);
    boxes.shows("org.example.films", None);
    let at = |name: &str, address: &str, i| Player { address: address.into(), mine: true, ..of("Ann", name, i) };
    let mut on = on_with(&[(PLAY_ON, "Nvidia Shield")], vec![at("SHIELD", "192.0.2.28", 1), at("Den", "192.0.2.29", 2)], boxes).await;
    let media = on.media(|_| true).await;
    assert_eq!((media.title.as_str(), media.on.unwrap().name.as_str()), ("A film 002", "Apple TV"));
}

#[tokio::test]
async fn a_library_looked_at_over_a_tvs_own_screen_stays_up_and_is_for_that_tv() {
    let boxes = FakeBox::default();
    let a_box = |id: &str, name: &str, address: &str, here| LinkBox { id: id.into(), name: name.into(), address: address.into(), watched: here, here, ..Default::default() };
    boxes.set(vec![a_box("shield", "Nvidia Shield", "192.0.2.28", true), a_box("appletv", "Apple TV", "192.0.2.29", false)]);
    boxes.shows("org.example.films", None);
    let at = |name: &str, address: &str, i| Player { address: address.into(), mine: true, ..of("Ann", name, i) };
    // The setup names the other TV.
    let mut on = on_with(&[(PLAY_ON, "Apple TV")], vec![at("SHIELD", "192.0.2.28", 1), at("Den", "192.0.2.29", 2)], boxes).await;
    on.server.state().works = true;
    on.ui.send(UiIntent::Browse(true));
    let first = until(&mut on.stage, |s| s.library.is_some() && s.media.is_some()).await;
    assert_eq!((first.library.unwrap().back, first.media.unwrap().title.as_str()), (false, "A film 001"), "whatever plays, and at its top it leads nowhere by itself");
    on.films().await;
    on.ui.send(UiIntent::Focus(5));
    on.ui.send(UiIntent::Select);
    on.notice("again").await;
    on.ui.send(UiIntent::Select);
    let started = until(&mut on.stage, |s| s.left == 1).await;
    let media = started.media.unwrap();
    assert_eq!((media.title.as_str(), media.on.unwrap().name.as_str()), ("A film 005", "Nvidia Shield"));
    assert_eq!(on.server.told(), ["SHIELD starts film-5 at 0"]);
    assert_eq!(started.library.expect("over what plays").focus, 5);
    on.key(RemoteKey::Right);
    until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.focus == 6)).await;
    on.key(RemoteKey::PlayPause);
    on.media(|m| m.paused).await;
    on.ui.send(UiIntent::Browse(false));
    until(&mut on.stage, |s| s.library.is_none() && s.media.is_some()).await;
}

fn in_front_of(watched: &str) -> Vec<LinkBox> {
    let a_box = |id: &str, name: &str, address: &str| LinkBox { id: id.into(), name: name.into(), address: address.into(), watched: id == watched, ..Default::default() };
    vec![a_box("shield", "Nvidia Shield", "192.0.2.28"), a_box("appletv", "Apple TV", "192.0.2.29")]
}

#[tokio::test]
async fn the_app_opens_on_the_tv_in_use_whichever_has_it_open() {
    let boxes = FakeBox::default();
    boxes.set(in_front_of("appletv"));
    let at = |name: &str, address: &str| Player { address: address.into(), mine: true, playing: None, ..of("Ann", name, 1) };
    // It was last used on the other one, and is still open there.
    let mut on = on_with(&[(SEEN, "192.0.2.28 Nvidia Shield")], vec![at("SHIELD", "192.0.2.28")], boxes.clone()).await;
    on.ui.send(UiIntent::Picked);
    eventually("it is opened", || on.shield.opened_on() == [("appletv".to_string(), "films://home".to_string())]).await;
    on.films().await;
    on.ui.send(UiIntent::Select);
    eventually("for a title too", || on.shield.opened_on().len() == 2 && on.shield.opened_on()[1].0 == "appletv").await;
    assert!(on.server.told().is_empty(), "nothing is told to the other one");

    // Where the setup names one, that is where titles go, and the user is told.
    let mut on = on_with(&[(PLAY_ON, "Nvidia Shield")], vec![at("SHIELD", "192.0.2.28")], boxes).await;
    on.ui.send(UiIntent::Picked);
    assert_eq!(on.notice("Titles play").await, "Titles play on Nvidia Shield, as set under Play on");
}

#[tokio::test]
async fn a_title_starts_on_a_tv_the_server_knows_by_another_name() {
    let boxes = FakeBox::default();
    // As behind a proxy: the address is of that, and the name is the TV's own.
    let sony = LinkBox { id: "androidtv".into(), name: "Android TV".into(), address: "192.0.2.50".into(), watched: true, ..Default::default() };
    boxes.set(vec![sony.clone(), LinkBox { id: "shield".into(), name: "Nvidia Shield".into(), address: "192.0.2.28".into(), ..Default::default() }]);
    let idle = |name: &str| Player { address: "172.18.0.1".into(), mine: true, playing: None, ..of("Ann", name, 1) };
    let mut on = on_with(&[], vec![idle("Bedroom")], boxes.clone()).await;
    on.server.state().works = true;
    on.films().await;
    on.ui.send(UiIntent::Select);
    eventually("the app is opened there", || on.shield.opened_on().last().is_some_and(|(id, _)| id == "androidtv")).await;
    assert!(on.server.told().is_empty(), "nothing goes to the TV that was there before");
    on.server.state().players.push(idle("BRAVIA 4K VH22"));
    eventually("and the title starts", || on.server.told() == ["BRAVIA 4K VH22 starts film-0 at 0"]).await;
    // It is known from then on: also in the library beside that box's own screen, whatever plays in another room.
    boxes.set(vec![LinkBox { here: true, ..sony }]);
    boxes.shows("org.example.films", None);
    on.server.plays("Bedroom", Some(Playing::new(film(9), false, 0.0)));
    on.ui.send(UiIntent::Browse(true));
    let there = until(&mut on.stage, |s| s.library.is_some() && s.media.is_some()).await.media.unwrap();
    assert_eq!((there.title.as_str(), there.on.unwrap().name.as_str()), ("A film 000", "Android TV"));
    on.server.plays("BRAVIA 4K VH22", None);
    until(&mut on.stage, |s| s.media.is_none()).await;
    let opened = on.shield.opened().len();
    on.ui.send(UiIntent::Focus(5));
    on.ui.send(UiIntent::Select);
    eventually("the next one starts at once", || on.server.told().last().is_some_and(|t| t == "BRAVIA 4K VH22 starts film-5 at 0")).await;
    assert_eq!(on.shield.opened().len(), opened);
}

/// The box "Android TV", which the servers know by another name if at all, with this app in front.
fn sony(front: &str) -> FakeBox {
    let boxes = FakeBox::default();
    boxes.set(vec![LinkBox { id: "androidtv".into(), name: "Android TV".into(), address: "192.0.2.50".into(), watched: true, here: true, ..Default::default() }]);
    boxes.shows(front, None);
    boxes
}

/// Ann's TV in some room, which nothing says is this one.
fn some_tv(name: &str, address: &str) -> Player {
    Player { address: address.into(), mine: true, playing: None, ..of("Ann", name, 1) }
}

#[tokio::test]
async fn a_tv_in_another_room_is_not_taken_for_the_one_the_app_opens_on() {
    // Through a proxy, and with an address of its own.
    for address in ["172.18.0.1", "192.0.2.77"] {
        let mut on = on_with(&[], vec![some_tv("LG webOS TV", address)], sony("com.example.launcher")).await;
        on.server.state().works = true;
        let philips = some_tv("Philips", "172.18.0.1");
        on.server.state().idle.push(philips.id.clone());
        on.films().await;
        on.ui.send(UiIntent::Select);
        eventually("the app is opened there", || !on.shield.opened().is_empty()).await;
        // Somebody uses that one meanwhile, and goes back to another that nobody has used for a while. A third comes that is
        // known to be elsewhere.
        on.server.plays("LG webOS TV", Some(Playing::new(film(7), false, 0.0)));
        tokio::time::sleep(Duration::from_millis(200)).await;
        on.server.plays("LG webOS TV", None);
        on.server.state().players.push(philips);
        tokio::time::sleep(Duration::from_millis(200)).await;
        on.server.state().players.push(some_tv("Samsung", "192.0.2.78"));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(on.server.told().is_empty(), "{address}: {:?}", on.server.told());
    }
}

#[tokio::test]
async fn as_the_remote_wakes_no_tv_counts_as_one_that_has_just_come() {
    // What plays was never answered yet, or that was before the remote slept.
    for is_first in [true, false] {
        let mut on = on_with(&[], vec![], sony("com.example.launcher")).await;
        on.server.state().works = true;
        on.films().await;
        if is_first {
            let (server, boxes) = (FakeServer::default(), sony("com.example.launcher"));
            (server.state().works, server.state().holds) = (true, true);
            let driver = Shelf::start(server.clone(), &entry(&FAKE, &[]));
            driver.links(Arc::new(boxes.clone()));
            let ui = driver.ui().unwrap();
            ui.send(UiIntent::Shown(true));
            let mut stage = ui.view.clone();
            until(&mut stage, |s| s.library.is_some()).await;
            on = On { server, shield: boxes, driver, ui, stage };
            on.films().await;
        }
        on.server.state().holds = true;
        on.server.state().players.push(some_tv("LG webOS TV", "172.18.0.1"));
        on.ui.send(UiIntent::Select);
        eventually("the app is opened there", || !on.shield.opened().is_empty()).await;
        on.server.state().holds = false;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(on.server.told().is_empty(), "first: {is_first}, {:?}", on.server.told());
    }
}

#[tokio::test]
async fn what_plays_on_a_tv_in_another_room_goes_by_the_name_of_that() {
    // The app is in front here and plays nothing: the server lists that, or it does not.
    for here in [vec![some_tv("BRAVIA 4K VH22", "172.18.0.1")], vec![]] {
        for address in ["172.18.0.1", "192.0.2.77"] {
            let there = Player { playing: Some(Playing::new(film(7), false, 60.0)), ..some_tv("LG webOS TV", address) };
            let mut on = on_with(&[], [here.clone(), vec![there]].concat(), sony("org.example.films")).await;
            let media = on.media(|_| true).await;
            assert_eq!((media.title.as_str(), media.on.unwrap().name.as_str()), ("A film 007", "LG webOS TV"));
        }
    }
    // Where the server names one that is here, the others do not count.
    let there = Player { playing: Some(Playing::new(film(7), false, 60.0)), ..some_tv("LG webOS TV", "192.0.2.77") };
    let on = on_with(&[], vec![some_tv("BRAVIA 4K VH22", "192.0.2.50"), there], sony("org.example.films")).await;
    assert!(on.stage.borrow().media.is_none());
}

#[tokio::test]
async fn what_the_children_watch_on_another_tv_is_not_on_this_one() {
    let boxes = FakeBox::default();
    let shield = LinkBox { id: "shield".into(), name: "Nvidia Shield".into(), address: "192.0.2.28".into(), watched: true, here: true, ..Default::default() };
    boxes.set(vec![shield]);
    // The app is open on the Shield and plays nothing.
    boxes.shows("org.example.films", None);
    let kids = Player { address: "192.0.2.77".into(), near: true, ..of("Kids", "Samsung", 2) };
    let mut on = on_with(&[], vec![kids], boxes).await;
    on.server.state().works = true;
    on.ui.send(UiIntent::Browse(true));
    until(&mut on.stage, |s| s.library.is_some()).await;
    on.ui.send(UiIntent::PlayPause);
    on.key(RemoteKey::Stop);
    on.films().await;
    on.ui.send(UiIntent::Focus(5));
    on.ui.send(UiIntent::Select);
    eventually("the title is opened here", || on.shield.opened_on().last().is_some_and(|(id, _)| id == "shield")).await;
    assert_eq!((on.server.told(), on.stage.borrow().media.is_none()), (vec![], true), "and that TV is left alone");
}

#[tokio::test]
async fn a_server_tells_whether_its_app_is_open_on_the_tv_in_use() {
    let boxes = FakeBox::default();
    boxes.set(in_front_of("appletv"));
    let server = FakeServer::default();
    let driver = Shelf::start(server.clone(), &DriverEntry::new("fake-server"));
    driver.links(Arc::new(boxes.clone()));
    let (ui, mut status) = (driver.ui().unwrap(), driver.status());
    let mut stage = ui.view.clone();
    // Asked for before the server has answered.
    ui.send(UiIntent::Look(true));
    until(&mut status, |s| s.health == Health::Up).await;
    let idle = |who: &str, name: &str, address: &str| Player { address: address.into(), playing: None, ..of(who, name, 1) };
    server.state().players = vec![idle("Bob", "Apple TV", "203.0.113.7"), idle("Ann", "SHIELD", "192.0.2.28")];
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(stage.borrow().open.is_none(), "somebody else's TV of that name, and one's own other one");
    server.state().players.push(idle("Bob", "Living room", "192.0.2.29"));
    until(&mut stage, |s| s.open.is_some()).await;
    ui.send(UiIntent::Look(false));
    server.state().players.clear();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(stage.borrow().open.is_some(), "as it was when it was last looked for");
    ui.send(UiIntent::Look(true));
    until(&mut stage, |s| s.open.is_none()).await;
    assert!(stage.borrow().library.is_none() && stage.borrow().media.is_none(), "none of it is on the screen");

    // A server may list an app long after it was left, and others that only play from it.
    let used = |ago: u64| Some(Instant::now() - Duration::from_secs(ago));
    let there = |ago: u64, by_another: bool| Player { used: used(ago), by_another, ..idle("Ann", "Living room", "192.0.2.29") };
    let look_at = |player: Player| {
        server.state().players = vec![player];
        ui.send(UiIntent::Look(false));
        ui.send(UiIntent::Look(true));
    };
    for left in [there(301, false), there(1, true)] {
        look_at(left);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(stage.borrow().open, None);
    }
    let playing = Player { playing: of("Ann", "Living room", 1).playing, ..there(301, false) };
    for open in [playing, there(200, false), there(100, false), there(5, false)] {
        let (at, before) = (open.used.unwrap(), stage.borrow().open);
        look_at(open);
        let now = until(&mut stage, |s| s.open != before).await.open.unwrap();
        assert!(now.max(at) - now.min(at) < Duration::from_secs(1), "when it was last used");
    }
    // The same by another count.
    let before = stage.borrow().open;
    look_at(there(2, false));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(stage.borrow().open, before);
}

#[tokio::test]
async fn nothing_is_started_on_a_tv_that_may_be_somebody_elses() {
    let shield = FakeBox::default();
    shield.shows("org.example.films", None);
    let idle = Player { playing: None, ..of("Bob", "SHIELD", 1) };
    let mut on = on_with(&[], vec![idle], shield).await;
    on.films().await;
    on.ui.send(UiIntent::Select);
    let why = tokio::time::timeout(Duration::from_secs(8), on.stage.wait_for(|s| s.library.as_ref().is_some_and(|l| l.notice.starts_with("Who")))).await.expect("it says why").unwrap().library.clone().unwrap();
    assert_eq!(why.notice, "Who is on Nvidia Shield? Pick them under Integrations, Films, Now Playing shows.");
    assert!(on.server.told().is_empty() && on.shield.opened().is_empty());
}

#[tokio::test]
async fn a_title_started_from_here_is_shown_whoever_is_signed_in_there() {
    let server = FakeServer::default();
    server.state().link = Some(Link::new("films://play/", Opens::Title));
    let mut on = on(server).await;
    on.films().await;
    on.ui.send(UiIntent::Select);
    eventually("the link is opened", || on.shield.opened() == ["films://play/film-0"]).await;
    // Bob happens to watch the same elsewhere, and is signed in to the TV here as well.
    on.server.state().players = vec![of("Bob", "Attic", 0)];
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(on.stage.borrow().media.is_none());
    on.server.state().players.push(of("Bob", "SHIELD", 0));
    let media = on.media(|_| true).await;
    assert_eq!((media.title.as_str(), media.viewer.as_str(), media.on.unwrap().name.as_str()), ("A film 000", "", "Nvidia Shield"));
}

#[tokio::test]
async fn who_uses_the_server_is_asked_again_when_it_did_not_say() {
    let shield = FakeBox::default();
    shield.set(shield.boxes().into_iter().map(|b| LinkBox { viewer: Some("Bob".into()), ..b }).collect());
    let server = FakeServer::default();
    (server.state().shy, server.state().players) = (true, vec![of("Bob", "Bedroom", 1)]);
    let driver = Shelf::start(server.clone(), &DriverEntry::new("fake-server"));
    driver.links(Arc::new(shield));
    let ui = driver.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    let mut stage = ui.view.clone();
    until(&mut stage, |s| s.library.is_some()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(stage.borrow().media.is_none(), "Bob may be another server's");
    server.state().shy = false;
    // Once something of one's own has ended, the first list is read again.
    server.tv("SHIELD");
    server.plays("SHIELD", Some(Playing::new(film(3), false, 0.0)));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A film 003")).await;
    server.plays("SHIELD", None);
    assert_eq!(until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "A film 001")).await.media.unwrap().on.unwrap().name, "Bedroom");
}
