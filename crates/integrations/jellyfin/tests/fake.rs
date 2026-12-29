//! Jellyfin and Emby from the setup to the TV, against a made-up server of either kind.

use jellyfin::api::Flavour;
use jellyfin::driver::{field, start, EMBY, JELLYFIN};
use jellyfin::testing::{FakeJellyfin, PASSWORD, TOKEN, USER, USER_ID};
use r3cui_sdk::api::*;
use r3cui_sdk::testing::{entry, until};
use shelf::testing::FakeBox;
use std::sync::Arc;
use std::time::Duration;

const BOTH: [Flavour; 2] = [Flavour::Jellyfin, Flavour::Emby];

fn spec(flavour: Flavour) -> &'static Spec {
    if flavour == Flavour::Jellyfin { &JELLYFIN } else { &EMBY }
}

fn setup(fake: &FakeJellyfin, more: &[(&str, &str)]) -> r3cui_sdk::DriverEntry {
    let address = fake.address();
    entry(spec(fake.flavour()), &[&[(field::SERVER, address.as_str())], more].concat())
}

struct On {
    driver: shelf::driver::Shelf,
    shield: FakeBox,
    ui: UiPort,
    stage: tokio::sync::watch::Receiver<Stage>,
}

async fn on(fake: &FakeJellyfin) -> On {
    on_with(fake, &[]).await
}

async fn on_with(fake: &FakeJellyfin, more: &[(&str, &str)]) -> On {
    let driver = start(fake.flavour(), &setup(fake, &[&[(field::USER, USER), (field::PASSWORD, PASSWORD)], more].concat()));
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
async fn the_first_list_has_what_was_started_and_the_libraries_a_tv_can_play() {
    for flavour in BOTH {
        let fake = FakeJellyfin::start(flavour).await;
        let on = on(&fake).await;
        let list = on.stage.borrow().library.clone().unwrap().list;
        let cards: Vec<(&str, &str)> = list.items.iter().map(|i| (i.title.as_str(), i.meta.as_str())).collect();
        assert_eq!(cards, [("Continue watching", "2 titles"), ("Next up", "1 title"), ("Movies", "120 movies"), ("Shows", "1 show")], "{flavour:?}: no music, and no favorites while there are none");
        assert_eq!(list.items[0].scenes[0].line, "A film 004 · 1h 10m left");
        assert_eq!(list.items[1].scenes[0].line, "Severance · S2 E1");
        assert!(list.items[2].poster.contains("/Images/Primary") && list.items[3].named, "a library has its own picture, or its newest title's");
        assert_eq!(list.items[2].named, flavour == Flavour::Emby, "Jellyfin's own pictures say the name");
        assert_eq!(list.items[2].scenes[0].line, "New: A film 000 (1970)");
    }
}

#[tokio::test]
async fn a_library_goes_by_letters_and_comes_in_parts() {
    for flavour in BOTH {
        let fake = FakeJellyfin::start(flavour).await;
        let mut on = on(&fake).await;
        let movies = on.open(2, "MOVIES").await;
        assert_eq!((movies.list.items.len(), movies.list.count.as_str(), movies.list.items[0].meta.as_str(), movies.list.items[0].rating.as_str()), (120, "120 movies", "1970 · 1h 40m", "7.5"));
        eventually("the letters are asked for", || fake.asked().iter().any(|a| a.to_lowercase().contains("namelessthan=z"))).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let keys = on.driver.remote().unwrap();
        keys.send(RemoteKey::ChannelDown).unwrap();
        let focus = until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.focus > 0)).await.library.unwrap().focus;
        assert_eq!(focus, 5, "the first film with a B");
        on.ui.send(UiIntent::Focus(100));
        until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.list.items[100].title.ends_with("100"))).await;
        on.back().await;
        let shows = on.open(3, "SHOWS").await;
        assert_eq!((shows.list.items[0].meta.as_str(), shows.list.items[0].progress), ("2022 · 10 left", 0.5));
        let seasons = on.open(0, "SEVERANCE").await;
        assert_eq!((seasons.list.items.len(), seasons.focus, seasons.list.items[1].meta.as_str()), (2, 1, "10 episodes"), "on the season that is not watched yet");
        on.ui.send(UiIntent::Select);
        let season = until(&mut on.stage, |s| s.library.as_ref().is_some_and(|l| l.list.count.starts_with("Season 2"))).await.library.unwrap();
        assert_eq!((season.list.items[0].title.as_str(), season.list.items[0].wide, season.list.items.len()), ("1. Part 1", true, 10));
    }
}

#[tokio::test]
async fn a_title_plays_on_the_tv_where_it_was_left_and_can_be_told_everything() {
    for flavour in BOTH {
        let fake = FakeJellyfin::start(flavour).await;
        fake.tv("SHIELD", "192.0.2.28:51123");
        let mut on = on(&fake).await;
        on.open(2, "MOVIES").await;
        on.ui.send(UiIntent::Focus(4));
        on.ui.send(UiIntent::Select);
        let m = on.media(|_| true).await;
        assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.total.as_secs(), m.seekable), ("A film 004", "1974", 6000, true));
        assert!((1800..1805).contains(&m.position.as_secs()), "{:?}", m.position);
        assert_eq!((m.audio.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), m.audio_current, m.format.as_str()), (vec!["English (Atmos)", "Dutch"], Some(0), "truehd Atmos 8 channels"));
        assert_eq!((m.subtitles.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), m.subtitle_current), (vec!["English", "Dutch · Forced"], None));
        assert_eq!(m.on, Some(r3cui_sdk::spot::Spot::new("192.0.2.28", "Nvidia Shield")));
        assert!(m.poster.contains("MaxHeight=720") && m.backdrop.contains("Backdrop/0"));

        on.ui.send(UiIntent::PlayPause);
        eventually("paused", || fake.state().told.contains(&"Pause".to_string())).await;
        on.ui.send(UiIntent::PlayPause);
        on.ui.send(UiIntent::Seek(30));
        on.media(|m| m.position.as_secs() >= 1830).await;
        eventually("sought", || fake.state().told.contains(&"Seek".to_string())).await;
        on.ui.send(UiIntent::Audio(1));
        on.media(|m| m.audio_current == Some(1) && m.format.starts_with("ac3")).await;
        on.ui.send(UiIntent::Subtitle(Some(1)));
        on.media(|m| m.subtitle_current == Some(1)).await;
        on.ui.send(UiIntent::Subtitle(None));
        on.media(|m| m.subtitle_current.is_none()).await;
        on.driver.remote().unwrap().send(RemoteKey::Stop).unwrap();
        until(&mut on.stage, |s| s.media.is_none()).await;
        let told = fake.state().told.clone();
        assert_eq!(told.first().map(String::as_str), Some("plays 4 at 1800"));
        for one in ["Pause", "Unpause", "Seek", "SetAudioStreamIndex 2", "SetSubtitleStreamIndex 4", "SetSubtitleStreamIndex -1", "Stop"] {
            assert_eq!(told.iter().filter(|t| *t == one).count(), 1, "{flavour:?} {one}: {told:?}");
        }
    }
}

#[tokio::test]
async fn the_next_episode_may_be_in_the_next_season() {
    let fake = FakeJellyfin::start(Flavour::Jellyfin).await;
    fake.tv("SHIELD", "192.0.2.28");
    let id = "e0010000000000000000000000000010";
    fake.state().tvs[0].playing = Some(jellyfin::testing::Playing { item: id.into(), position: 60.0, since: std::time::Instant::now(), paused: false, audio: 1, subtitle: -1 });
    let mut on = on(&fake).await;
    let m = on.media(|_| true).await;
    assert_eq!((m.title.as_str(), m.subtitle.as_str()), ("Severance", "S1 E10 · Part 10"));
    on.driver.remote().unwrap().send(RemoteKey::Next).unwrap();
    on.media(|m| m.subtitle == "S2 E1 · Part 1").await;
}

#[tokio::test]
async fn a_closed_app_is_opened_on_the_box_and_told_then() {
    for (flavour, link) in [(Flavour::Jellyfin, "market://launch?id=org.jellyfin.androidtv"), (Flavour::Emby, "embyatv://tv.emby.embyatv/startapp")] {
        let fake = FakeJellyfin::start(flavour).await;
        let mut on = on(&fake).await;
        on.open(2, "MOVIES").await;
        on.ui.send(UiIntent::Select);
        eventually("its app is opened", || on.shield.opened() == [link]).await;
        fake.tv("SHIELD", "192.0.2.28");
        on.media(|m| m.title == "A film 000").await;
    }
}

#[tokio::test]
async fn a_tv_by_another_name_is_the_one_that_comes_and_not_one_that_was_idle() {
    for flavour in BOTH {
        let fake = FakeJellyfin::start(flavour).await;
        // Used an hour ago, in another room, so it is not listed any more. It is again while the app opens here.
        fake.tv("LG webOS TV", "172.18.0.1");
        fake.state().tvs[0].idle = 3600;
        let mut on = on(&fake).await;
        on.open(2, "MOVIES").await;
        on.ui.send(UiIntent::Select);
        eventually("the app is opened", || !on.shield.opened().is_empty()).await;
        fake.state().tvs[0].idle = 0;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(fake.state().told, Vec::<String>::new(), "{flavour:?}");
        fake.tv("BRAVIA 4K VH22", "172.18.0.1");
        on.media(|m| m.title == "A film 000").await;
        let started = fake.asked().into_iter().filter(|a| a.starts_with("POST") && a.contains("/Playing?")).collect::<Vec<_>>();
        assert!(matches!(&started[..], [one] if one.contains("/session-2/")), "{started:?}");
    }
}

#[tokio::test]
async fn on_an_apple_tv_the_app_goes_by_its_name_there() {
    for (flavour, app) in [(Flavour::Jellyfin, "org.jellyfin.swiftfin"), (Flavour::Emby, "emby.media.emby-tvos")] {
        let fake = FakeJellyfin::start(flavour).await;
        let mut on = on(&fake).await;
        let a_box = |id: &str, name: &str, address: &str, watched| LinkBox { id: id.into(), name: name.into(), address: address.into(), watched, ..Default::default() };
        on.shield.set(vec![a_box("shield", "Nvidia Shield", "192.0.2.28", false), a_box("appletv", "Apple TV", "192.0.2.40", true)]);
        on.ui.send(UiIntent::Picked);
        eventually("it is opened", || on.shield.opened_on() == [("appletv".to_string(), app.to_string())]).await;
        assert!(spec(flavour).speaks_for(app), "and is known by it");
        on.open(2, "MOVIES").await;
        on.ui.send(UiIntent::Select);
        eventually("for a title too", || on.shield.opened().len() == 2).await;
        fake.tv("Living room", "192.0.2.40");
        on.media(|m| m.title == "A film 000").await;
    }
}

#[tokio::test]
async fn its_app_is_open_on_a_tv_only_while_it_is_used_there() {
    for (flavour, own) in [(Flavour::Jellyfin, "Swiftfin tvOS"), (Flavour::Emby, "Emby for Apple TV")] {
        let fake = FakeJellyfin::start(flavour).await;
        fake.tv("Apple TV", "192.0.2.40");
        let set = |client: &str, idle: usize| {
            let tv = &mut fake.state().tvs[0];
            (tv.client, tv.idle) = (client.into(), idle);
        };
        // Left some while ago, and listed all the same.
        set(own, 600);
        let mut on = on(&fake).await;
        on.shield.set(vec![LinkBox { id: "appletv".into(), name: "Apple TV".into(), address: "192.0.2.40".into(), watched: true, ..Default::default() }]);
        on.ui.send(UiIntent::Look(true));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(on.stage.borrow().open, None, "{flavour:?}");
        // Another app that signs in to the same server.
        set("Infuse-Direct", 1);
        on.ui.send(UiIntent::Look(false));
        on.ui.send(UiIntent::Look(true));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(on.stage.borrow().open, None, "{flavour:?}");
        set(own, 60);
        on.ui.send(UiIntent::Look(false));
        on.ui.send(UiIntent::Look(true));
        let used = until(&mut on.stage, |s| s.open.is_some()).await.open.unwrap();
        assert!((55..75).contains(&used.elapsed().as_secs()), "{flavour:?}: by the server's clock, which is another day here");
    }
}

#[tokio::test]
async fn a_password_gives_a_token_that_is_kept_and_a_wrong_one_is_told() {
    for flavour in BOTH {
        let fake = FakeJellyfin::start(flavour).await;
        let driver = start(flavour, &setup(&fake, &[(field::USER, USER), (field::PASSWORD, PASSWORD)]));
        let kept = until(&mut driver.renewed().unwrap(), |k| !k.is_empty()).await;
        let of = |key: &str| kept.iter().find(|(k, _)| *k == key).unwrap().1.clone();
        assert_eq!((of(field::TOKEN), of(field::USER_ID), of(field::ACCOUNT)), (TOKEN.into(), USER_ID.into(), USER.into()));
        until(&mut driver.status(), |s| s.health == Health::Up).await;

        let asked = fake.asked().len();
        let (token, user, device) = (of(field::TOKEN), of(field::USER_ID), of(field::DEVICE));
        let again = [(field::USER, USER), (field::PASSWORD, PASSWORD), (field::TOKEN, token.as_str()), (field::USER_ID, &user), (field::ACCOUNT, USER), (field::DEVICE, &device)];
        let driver = start(flavour, &setup(&fake, &again));
        until(&mut driver.status(), |s| s.health == Health::Up).await;
        assert!(fake.asked()[asked..].iter().all(|a| !a.contains("AuthenticateByName")), "the token still holds");

        // Taken back on the server: a new one is asked for.
        fake.state().token = "token-2".into();
        let driver = start(flavour, &setup(&fake, &again));
        let kept = until(&mut driver.renewed().unwrap(), |k| !k.is_empty()).await;
        assert!(kept.contains(&(field::TOKEN, "token-2".to_string())));

        let driver = start(flavour, &setup(&fake, &[(field::USER, USER), (field::PASSWORD, "wrong")]));
        assert_eq!(until(&mut driver.status(), |s| s.health == Health::NotSetUp).await.word(), "Wrong user name or password");
        // Another account than the token was made with.
        let other = start(flavour, &setup(&fake, &[(field::USER, "leia"), (field::PASSWORD, "x"), (field::TOKEN, "token-2"), (field::USER_ID, &user), (field::ACCOUNT, USER)]));
        until(&mut other.status(), |s| s.health == Health::NotSetUp).await;
    }
}

#[tokio::test]
async fn jellyfin_signs_in_with_a_code_and_no_password() {
    let fake = FakeJellyfin::start(Flavour::Jellyfin).await;
    let driver = start(Flavour::Jellyfin, &setup(&fake, &[]));
    assert_eq!(driver.status().borrow().health, Health::NotPaired);
    let mut pairer = driver.pair().unwrap().await.unwrap();
    let shown = pairer.shown().unwrap();
    assert_eq!((shown.code.as_str(), shown.page), ("482 177", format!("{}/web/#/quickconnect", fake.address())));
    fake.state().approved = true;
    let paired = pairer.finish("").await.unwrap();
    let fields: Vec<(&str, &str)> = paired.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let driver = start(Flavour::Jellyfin, &setup(&fake, &fields));
    until(&mut driver.status(), |s| s.health == Health::Up).await;

    fake.state().token = "taken back".into();
    let driver = start(Flavour::Jellyfin, &setup(&fake, &fields));
    assert_eq!(until(&mut driver.status(), |s| s.health == Health::NotPaired).await.word(), "Signed out");
    fake.state().quick_connect = false;
    let refused = driver.pair().unwrap().await.err().unwrap();
    assert!(matches!(refused, PairError::Failed(why) if why.contains("Quick Connect is turned off")));
}

#[tokio::test]
async fn emby_wants_an_account_and_what_is_missing_is_said() {
    let fake = FakeJellyfin::start(Flavour::Emby).await;
    assert_eq!(start(Flavour::Emby, &setup(&fake, &[])).status().borrow().word(), "User name missing");
    assert!(start(Flavour::Emby, &setup(&fake, &[])).pair().is_none());
    assert_eq!(start(Flavour::Emby, &entry(&EMBY, &[])).status().borrow().word(), "Address missing");
}

#[tokio::test]
async fn of_everybody_on_the_server_ones_own_playback_is_shown_or_that_on_the_tv_here() {
    for flavour in BOTH {
        let fake = FakeJellyfin::start(flavour).await;
        fake.tv_of("Leia", "SHIELD", "198.51.100.7");
        fake.tv_of("Han", "Attic", "198.51.100.8");
        fake.plays("SHIELD", 1, 60.0);
        fake.plays("Attic", 2, 60.0);
        let mut on = on(&fake).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(on.stage.borrow().media.is_none(), "{flavour:?}: one of the same name in another house");
        fake.tv("Bedroom", "198.51.100.9");
        fake.plays("Bedroom", 3, 60.0);
        let own = on.media(|_| true).await;
        assert_eq!((own.title.as_str(), own.viewer.as_str()), ("A film 003", ""));
        fake.tv_of("Han", "Living room", "192.0.2.28:51123");
        fake.plays("Living room", 4, 60.0);
        let here = on.media(|m| m.title == "A film 004").await;
        assert_eq!((here.viewer.as_str(), here.on.unwrap().name.as_str()), ("Han", "Nvidia Shield"), "{flavour:?}: by its address");

        let mut leia = on_with(&fake, &[(VIEWER, "Leia")]).await;
        assert_eq!(leia.media(|_| true).await.title, "A film 001", "{flavour:?}: the one named in the setup");
        let names: Vec<String> = leia.driver.targets(TargetKind::Viewer).await.into_iter().map(|t| t.id).collect();
        assert_eq!(names, ["luke", "Han", "Leia"]);
    }
}

#[tokio::test]
async fn an_administrator_can_have_another_users_library() {
    for flavour in BOTH {
        let fake = FakeJellyfin::start(flavour).await;
        let on = on_with(&fake, &[(field::PROFILE, "Leia")]).await;
        let list = on.stage.borrow().library.clone().unwrap().list;
        assert_eq!((list.items[0].title.as_str(), list.items[0].scenes[0].line.as_str()), ("Continue watching", "B film 007"), "{flavour:?}: what she has started");
        let names: Vec<String> = on.driver.targets(TargetKind::Profile).await.into_iter().map(|t| t.id).collect();
        assert_eq!(names, ["Leia", "Han", "luke"]);
        fake.tv_of("Leia", "Bedroom", "");
        fake.plays("Bedroom", 3, 60.0);
        let mut on = on;
        assert_eq!(on.media(|_| true).await.viewer, "", "hers is what the remote is for now");

        let nobody = start(flavour, &setup(&fake, &[(field::USER, USER), (field::PASSWORD, PASSWORD), (field::PROFILE, "Yoda")]));
        assert_eq!(until(&mut nobody.status(), |s| s.health == Health::NotSetUp).await.word(), "There is no user Yoda");
        fake.state().admin = false;
        let refused = start(flavour, &setup(&fake, &[(field::USER, USER), (field::PASSWORD, PASSWORD), (field::PROFILE, "leia")]));
        assert_eq!(until(&mut refused.status(), |s| s.health == Health::NotSetUp).await.word(), "Only an administrator can use the profile leia");
        let own = start(flavour, &setup(&fake, &[(field::USER, USER), (field::PASSWORD, PASSWORD), (field::PROFILE, USER)]));
        until(&mut own.status(), |s| s.health == Health::Up).await;
        let names: Vec<String> = own.targets(TargetKind::Profile).await.into_iter().map(|t| t.id).collect();
        assert_eq!(names, [USER], "nobody else is offered to them");
    }
}
