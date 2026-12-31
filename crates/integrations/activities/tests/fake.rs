//! The driver through its ports, against a stand-in for the remote's core.

use activities::driver::{field, Activities, SPEC};
use activities::testing::FakeActivities;
use r3cui_sdk::activities::{Play, Player, Plays, State, Step};
use r3cui_sdk::api::*;
use r3cui_sdk::testing::{entry, until};
use std::sync::Arc;

fn step(index: u32) -> State {
    State::Running(Step { index, of: 3, device: "TV".into() })
}

/// The driver, handed activities that are listed and all off.
async fn driver(last: Option<&str>) -> (Activities, FakeActivities) {
    let fields: Vec<(&str, &str)> = last.map(|id| (field::LAST, id)).into_iter().collect();
    let (driver, core) = (Activities::start(&entry(&SPEC, &fields)), FakeActivities::with(&["Film", "Music"]));
    driver.activities(Some(Arc::new(core.clone())));
    until(&mut driver.status(), |s| s.health == Health::Up).await;
    until(&mut driver.source("").unwrap().view, Option::is_some).await;
    (driver, core)
}

#[tokio::test]
async fn an_activity_is_an_input_that_starts_and_power_that_turns_it_off() {
    let (driver, core) = driver(None).await;
    let (mut source, mut power, mut progress) = (driver.source("").unwrap(), driver.power("").unwrap(), driver.progress().unwrap());
    assert_eq!(source.get(), Some(Sources { current: String::new(), list: vec!["Film".into(), "Music".into()] }));
    assert_eq!(power.get(), Some(Power { on: false }));

    source.send(SourceIntent::Select("Film".into()));
    assert_eq!(core.orders(1).await, [("film".into(), true)]);
    until(&mut source.view, |s| s.as_ref().is_some_and(|s| s.current == "Film")).await;
    let mut under_way = driver.under_way().unwrap();
    assert!(*under_way.borrow(), "it is the one on now, and not on yet");
    until(&mut power.view, |p| *p == Some(Power { on: true })).await;
    core.set_state("film", step(2));
    let p = until(&mut progress, Option::is_some).await.unwrap();
    assert_eq!((p.name.as_str(), p.off, p.step, p.of, p.device.as_str(), p.failed), ("Film", false, 2, 3, "TV", None));
    core.set_state("film", State::On);
    until(&mut progress, Option::is_none).await;
    until(&mut under_way, |busy| !busy).await;
    assert_eq!(driver.inputs_on().unwrap().borrow().len(), 1, "and says so for each of them");

    power.send(PowerIntent::Set(false));
    assert_eq!(core.orders(2).await[1], ("film".into(), false));
    core.set_state("film", step(1));
    assert!(until(&mut progress, Option::is_some).await.unwrap().off);
    core.set_state("film", State::Off);
    until(&mut power.view, |p| *p == Some(Power { on: false })).await;
    assert_eq!(source.get().unwrap().current, "Film", "the one power starts again");
    power.send(PowerIntent::Set(true));
    assert_eq!(core.orders(3).await[2], ("film".into(), true));
}

#[tokio::test]
async fn one_that_fails_or_is_refused_says_why() {
    let (driver, core) = driver(None).await;
    let (mut source, mut progress) = (driver.source("").unwrap(), driver.progress().unwrap());
    source.send(SourceIntent::Select("Film".into()));
    core.orders(1).await;
    core.set_state("film", State::Failed { at: Step { index: 2, of: 3, device: "TV".into() }, why: "The TV does not answer".into() });
    let p = until(&mut progress, Option::is_some).await.unwrap();
    assert_eq!((p.step, p.failed.as_deref()), (2, Some("The TV does not answer")));

    core.refuse_next("It is no longer there");
    source.send(SourceIntent::Select("Music".into()));
    let p = until(&mut progress, |p| p.as_ref().is_some_and(|p| p.name == "Music")).await.unwrap();
    assert_eq!(p.failed.as_deref(), Some("It is no longer there"));
    until(&mut source.view, |s| s.as_ref().is_some_and(|s| s.current == "Music")).await;
}

#[tokio::test]
async fn the_buttons_are_the_ones_the_activity_has() {
    let (driver, core) = driver(None).await;
    core.put_on("music", &["DPAD_UP", "VOLUME_UP", "MUTE"]);
    driver.remote().unwrap().send(RemoteKey::Up).unwrap();
    driver.source("").unwrap().send(SourceIntent::Select("Music".into()));
    core.orders(1).await;
    let mut volume = driver.volume("").unwrap();
    assert!(volume.get().unwrap().blind, "it never says how loud it is");
    for key in [RemoteKey::Up, RemoteKey::Select, RemoteKey::PlayPause] {
        driver.remote().unwrap().send(key).unwrap();
    }
    let on = |buttons: &[&str]| buttons.iter().map(|b| ("music".to_string(), b.to_string())).collect::<Vec<_>>();
    assert_eq!(core.presses(3).await, on(&["DPAD_UP", "DPAD_MIDDLE", "PLAY"]), "none while no activity was picked");
    volume.send(VolumeIntent::Up);
    volume.send(VolumeIntent::Set(40));
    volume.send(VolumeIntent::Mute(true));
    assert_eq!(core.presses(5).await[3..], on(&["VOLUME_UP", "MUTE"]));
    until(&mut volume.view, |v| v.as_ref().is_some_and(|v| v.muted)).await;
}

fn player(name: &str, title: &str) -> Player {
    Player {
        id: name.to_lowercase(),
        name: name.into(),
        plays: Plays::Playing,
        title: title.into(),
        artist: "PS5".into(),
        album: String::new(),
        picture: "https://x/game.png".into(),
        is_music: false,
        position: std::time::Duration::ZERO,
        measured_at: std::time::Instant::now(),
        length: std::time::Duration::ZERO,
        pauses: false,
        seeks: false,
    }
}

#[tokio::test]
async fn what_plays_in_the_activity_that_is_on_is_on_its_screen_while_that_is_looked_at() {
    let (driver, core) = driver(None).await;
    core.lists(&["Play PS5", "Music"]);
    core.plays("play ps5", vec![player("Denon AVR", "HDMI 1"), player("PS5 PRO", "Astro Bot")]);
    core.plays("music", vec![Player { pauses: true, seeks: true, length: std::time::Duration::from_secs(200), ..player("Streamer", "Oye Como Va") }]);
    let mut ui = driver.ui().unwrap();
    ui.send(UiIntent::Shown(true));
    driver.source("").unwrap().send(SourceIntent::Select("Play PS5".into()));
    core.orders(1).await;
    let stage = until(&mut ui.view, |s| s.media.is_some()).await;
    let media = stage.media.unwrap();
    assert_eq!((media.title.as_str(), media.subtitle.as_str(), media.poster.as_str(), stage.app.unwrap().name.as_str()), ("Astro Bot", "PS5", "https://x/game.png", "PS5 PRO"));
    assert!(ui.get().media.unwrap().runs_on, "nothing can pause it");

    core.set_state("play ps5", State::Off);
    driver.source("").unwrap().send(SourceIntent::Select("Music".into()));
    until(&mut ui.view, |s| s.media.as_ref().is_some_and(|m| m.title == "Oye Como Va" && m.seekable)).await;
    ui.send(UiIntent::PlayPause);
    ui.send(UiIntent::Seek(30));
    driver.remote().unwrap().send(RemoteKey::PlayPause).unwrap();
    let told = core.told(3).await;
    assert_eq!((told[0].clone(), told[2].clone()), (("streamer".into(), Play::Pause), ("streamer".into(), Play::Pause)), "nothing is on that key");
    assert!(matches!(told[1].1, Play::Seek(to) if (30..33).contains(&to.as_secs())));

    // Nobody looks, or nothing is on: nobody is followed. What was on the screen is there when somebody looks again.
    ui.send(UiIntent::Shown(false));
    until(&mut core.followed(), Option::is_none).await;
    assert!(ui.get().media.is_some());
    ui.send(UiIntent::Shown(true));
    until(&mut core.followed(), |f| f.as_deref() == Some("music")).await;
    core.set_state("music", State::Off);
    until(&mut core.followed(), Option::is_none).await;
    until(&mut ui.view, |s| s.media.is_none()).await;
}

#[tokio::test]
async fn a_key_the_activity_has_nothing_on_goes_to_who_has_the_screen() {
    let (driver, core) = driver(None).await;
    core.put_on("music", &["DPAD_UP"]);
    driver.source("").unwrap().send(SourceIntent::Select("Music".into()));
    core.orders(1).await;
    let (to, mut spare) = tokio::sync::mpsc::unbounded_channel();
    driver.spare_keys(Some(to));
    for key in [RemoteKey::Up, RemoteKey::Select, RemoteKey::Menu] {
        driver.remote().unwrap().send(key).unwrap();
    }
    assert_eq!((spare.recv().await, spare.recv().await), (Some(RemoteKey::Select), Some(RemoteKey::Menu)));
    driver.spare_keys(None);
    driver.remote().unwrap().send(RemoteKey::Select).unwrap();
    core.presses(4).await;
    assert!(spare.try_recv().is_err());
}

#[tokio::test]
async fn a_held_key_can_start_and_stop_one_or_all() {
    let (driver, core) = driver(None).await;
    let targets = driver.targets(TargetKind::Command).await;
    let offered: Vec<_> = targets.iter().map(|t| (t.id.as_str(), t.name.as_str())).collect();
    assert_eq!(offered, [("command.start/film", "Start Film"), ("command.start/music", "Start Music"), ("command.stop/film", "Stop Film"), ("command.stop/music", "Stop Music"), ("command.stop-all", "Stop everything")]);
    assert!(targets.iter().all(|t| t.id.starts_with(TargetKind::Command.domain())));
    assert!(driver.targets(TargetKind::Scene).await.is_empty() && driver.activate("command.dance").is_none());

    for (target, id) in [("command.start/film", "film"), ("command.start/music", "music")] {
        driver.activate(target).unwrap().send(Activate).unwrap();
        core.orders(if id == "film" { 1 } else { 2 }).await;
        core.set_state(id, State::On);
    }
    driver.activate("command.stop/film").unwrap().send(Activate).unwrap();
    assert_eq!(core.orders(3).await[2], ("film".into(), false));
    core.set_state("film", State::Off);
    driver.activate("command.stop-all").unwrap().send(Activate).unwrap();
    assert_eq!(core.orders(4).await[3], ("music".into(), false));
}

#[tokio::test]
async fn the_last_one_is_kept_for_the_next_time() {
    let (driver, core) = driver(Some("music")).await;
    assert_eq!(driver.source("").unwrap().get().unwrap().current, "Music");
    driver.power("").unwrap().send(PowerIntent::Set(true));
    assert_eq!(core.orders(1).await, [("music".into(), true)]);
    core.set_state("music", State::On);
    core.set_state("film", State::On);
    until(&mut driver.renewed().unwrap(), |kept| *kept == [(field::LAST, "film".to_string())]).await;
}

#[tokio::test]
async fn the_core_going_away_and_having_none_are_told_apart() {
    let (driver, core) = driver(None).await;
    core.set_state("film", State::On);
    let (mut status, mut source) = (driver.status(), driver.source("").unwrap());
    until(&mut source.view, |s| s.as_ref().is_some_and(|s| s.current == "Film")).await;
    driver.activities(None);
    until(&mut status, |s| s.health == Health::Connecting).await;
    assert_eq!(source.get().unwrap().list.len(), 2, "the inputs do not blink out");
    source.send(SourceIntent::Select("Music".into()));
    // Time for the driver's tasks to see it, on this test's one thread.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }

    driver.activities(Some(Arc::new(core.clone())));
    until(&mut status, |s| s.health == Health::Up).await;
    assert_eq!(core.orders(0).await, [], "what was picked while it was away is not done later");
    core.list_fails("The remote did not answer");
    assert_eq!(until(&mut status, |s| s.health == Health::Down).await.detail, "The remote did not answer");
    driver.activities(Some(Arc::new(FakeActivities::with(&[]))));
    assert_eq!(until(&mut status, |s| s.health == Health::NotSetUp).await.detail, "No activities yet");
    until(&mut source.view, |s| s.as_ref().is_some_and(|s| s.list.is_empty())).await;
}
