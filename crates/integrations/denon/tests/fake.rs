//! The driver against a stand-in receiver, over real sockets on this machine.

use denon::driver::Denon;
use denon::testing::{FakeOptions, FakeReceiver};
use denon::Endpoint;
use r3cui_sdk::api::*;
use r3cui_sdk::testing::until;
use std::time::Duration;

async fn driver(receiver: &FakeReceiver) -> Denon {
    let d = Denon::at(Some(receiver.endpoint()), false);
    until(&mut d.status(), |s| s.health == Health::Up).await;
    d
}

/// Waits up to five seconds for something the receiver keeps.
async fn eventually<T: PartialEq + std::fmt::Debug>(what: impl Fn() -> T, wanted: T) {
    for _ in 0..250 {
        if what() == wanted {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(what(), wanted);
}

async fn shown<V: Clone, I>(port: &Port<V, I>, ok: impl Fn(&V) -> bool) -> V {
    until(&mut port.view.clone(), ok).await
}

fn level(level: i32, max: i32, muted: bool) -> Option<Volume> {
    Some(Volume { level, max, muted, floor_db: Some(-80), blind: false })
}

const LISTED: [&str; 7] = ["Shield", "PlayStation 5", "Apple TV", "TV Audio", "Eversolo", "HEOS Music", "Bluetooth"];

#[tokio::test]
async fn what_the_receiver_says_is_shown_once_it_answers() {
    let receiver = FakeReceiver::start().await;
    let d = Denon::at(Some(receiver.endpoint()), false);
    assert_eq!(d.status().borrow().health, Health::Connecting);
    assert_eq!((d.volume("").unwrap().get(), d.source("").unwrap().get(), d.power("").unwrap().get()), (None, None, None), "nothing is made up");
    until(&mut d.status(), |s| s.health == Health::Up).await;
    shown(&d.volume("").unwrap(), |v| *v == level(45, 98, false)).await;
    shown(&d.power("").unwrap(), |p| *p == Some(Power { on: true })).await;
    let sources = shown(&d.source("").unwrap(), |s| s.as_ref().is_some_and(|s| !s.list.is_empty() && s.current == "Shield")).await.unwrap();
    assert_eq!(sources.list, LISTED, "by the user's names, without the hidden ones");
    assert_eq!(receiver.asked("SSFUN ?"), 0, "its web server said so");
}

#[tokio::test]
async fn volume_goes_up_down_and_to_a_level_within_the_limit() {
    let receiver = FakeReceiver::start().await;
    receiver.set_limit(Some(60));
    let d = driver(&receiver).await;
    let volume = d.volume("").unwrap();
    shown(&volume, |v| *v == level(45, 60, false)).await;
    // Each press is two of the receiver's own steps, and so never leads anywhere else than a little up or down.
    (0..2).for_each(|_| volume.send(VolumeIntent::Up));
    shown(&volume, |v| *v == level(47, 60, false)).await;
    volume.send(VolumeIntent::Down);
    shown(&volume, |v| *v == level(46, 60, false)).await;
    volume.send(VolumeIntent::Set(75));
    shown(&volume, |v| *v == level(60, 60, false)).await;
    volume.send(VolumeIntent::Set(7));
    volume.send(VolumeIntent::Mute(true));
    shown(&volume, |v| *v == level(7, 60, true)).await;
    volume.send(VolumeIntent::Mute(false));
    shown(&volume, |v| *v == level(7, 60, false)).await;
    assert_eq!(receiver.said(), ["MVUP", "MVUP", "MVUP", "MVUP", "MVDOWN", "MVDOWN", "MV60", "MV07", "MUON", "MUOFF"]);
    // Someone turns the knob, and lifts the limit.
    receiver.set_volume(725);
    receiver.set_limit(None);
    shown(&volume, |v| *v == level(72, 98, false)).await;
}

#[tokio::test]
async fn the_volume_can_go_by_half_steps() {
    let receiver = FakeReceiver::start().await;
    let d = Denon::at(Some(receiver.endpoint()), true);
    until(&mut d.status(), |s| s.health == Health::Up).await;
    let volume = d.volume("").unwrap();
    shown(&volume, |v| *v == level(45, 98, false)).await;
    volume.send(VolumeIntent::Up);
    shown(&volume, |v| *v == level(46, 98, false)).await;
    volume.send(VolumeIntent::Down);
    eventually(|| receiver.said(), ["MVUP", "MVDOWN"].map(String::from).to_vec()).await;
}

/// While the remote was away somebody turned it down: a press does not bring back what was heard before that.
#[tokio::test]
async fn a_press_never_jumps_to_a_volume_from_before() {
    let receiver = FakeReceiver::start().await;
    receiver.set_volume(700);
    let d = driver(&receiver).await;
    let volume = d.volume("").unwrap();
    shown(&volume, |v| *v == level(70, 98, false)).await;
    receiver.kick();
    until(&mut d.status(), |s| s.health != Health::Up).await;
    receiver.set_volume(300);
    volume.send(VolumeIntent::Set(71));
    volume.send(VolumeIntent::Up);
    shown(&volume, |v| v.as_ref().is_some_and(|v| v.level == 31)).await;
    assert_eq!(receiver.said(), ["MVUP", "MVUP"], "nor does the slider");
    volume.send(VolumeIntent::Set(33));
    shown(&volume, |v| *v == level(33, 98, false)).await;
}

#[tokio::test]
async fn a_level_is_overtaken_by_the_next_one_while_it_waits() {
    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    let volume = d.volume("").unwrap();
    shown(&volume, |v| *v == level(45, 98, false)).await;
    (10..=40).for_each(|l| volume.send(VolumeIntent::Set(l)));
    shown(&volume, |v| *v == level(40, 98, false)).await;
    assert!(receiver.said().len() <= 3, "{:?}", receiver.said());
}

#[tokio::test]
async fn inputs_are_named_over_port_23_when_the_web_server_knows_none() {
    let receiver = FakeReceiver::start_with(FakeOptions { web: false, ..FakeOptions::default() }).await;
    let d = driver(&receiver).await;
    let sources = shown(&d.source("").unwrap(), |s| s.as_ref().is_some_and(|s| !s.list.is_empty())).await.unwrap();
    assert_eq!((sources.current.as_str(), sources.list), ("Shield", LISTED.map(String::from).to_vec()));
    assert_eq!((receiver.asked("SSFUN ?"), receiver.asked("SSSOD ?")), (1, 1));
}

#[tokio::test]
async fn an_input_is_picked_by_its_name_and_a_new_name_is_taken() {
    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    let source = d.source("").unwrap();
    shown(&source, |s| s.as_ref().is_some_and(|s| !s.list.is_empty())).await;
    source.send(SourceIntent::Select("Apple TV".into()));
    source.send(SourceIntent::Select("No such input".into()));
    shown(&source, |s| s.as_ref().is_some_and(|s| s.current == "Apple TV")).await;
    assert_eq!(receiver.said(), ["SIMPLAY"]);
    receiver.rename("Media Player", "Cinema");
    let renamed = shown(&source, |s| s.as_ref().is_some_and(|s| s.current == "Cinema")).await.unwrap();
    assert!(renamed.list.contains(&"Cinema".to_string()) && !renamed.list.contains(&"Apple TV".to_string()));
    receiver.select("SPOTIFY");
    let odd = shown(&source, |s| s.as_ref().is_some_and(|s| s.current == "Spotify")).await.unwrap();
    assert!(!odd.list.contains(&"Spotify".to_string()), "one the receiver went to by itself is shown, not listed");
}

#[tokio::test]
async fn an_input_picked_while_it_is_off_waits_for_it_to_come_on() {
    let receiver = FakeReceiver::start().await;
    receiver.turn(false);
    let d = driver(&receiver).await;
    let (source, power) = (d.source("").unwrap(), d.power("").unwrap());
    shown(&power, |p| *p == Some(Power { on: false })).await;
    shown(&source, |s| s.as_ref().is_some_and(|s| !s.list.is_empty())).await;
    source.send(SourceIntent::Select("PlayStation 5".into()));
    shown(&source, |s| s.as_ref().is_some_and(|s| s.current == "PlayStation 5")).await;
    assert_eq!(receiver.said(), ["ZMON", "SIGAME"], "once, when it can take it");
    assert_eq!(power.get(), Some(Power { on: true }));
    power.send(PowerIntent::Set(false));
    shown(&power, |p| *p == Some(Power { on: false })).await;
    assert_eq!(receiver.said().last().unwrap(), "ZMOFF", "only the main zone");
}

#[tokio::test]
async fn a_receiver_with_one_zone_is_switched_by_its_power() {
    let receiver = FakeReceiver::start_with(FakeOptions { one_zone: true, ..FakeOptions::default() }).await;
    let d = driver(&receiver).await;
    let power = d.power("").unwrap();
    shown(&power, |p| *p == Some(Power { on: true })).await;
    power.send(PowerIntent::Set(false));
    shown(&power, |p| *p == Some(Power { on: false })).await;
    power.send(PowerIntent::Set(true));
    shown(&power, |p| *p == Some(Power { on: true })).await;
    assert_eq!(receiver.said(), ["PWSTANDBY", "PWON"]);
}

const KEYS: [RemoteKey; 11] =
    [RemoteKey::Up, RemoteKey::Select, RemoteKey::Back, RemoteKey::Home, RemoteKey::Menu, RemoteKey::ChannelUp, RemoteKey::PlayPause, RemoteKey::Stop, RemoteKey::Next, RemoteKey::Record, RemoteKey::Menu];

async fn press(d: &Denon, keys: &[RemoteKey]) {
    for key in keys {
        d.remote().unwrap().send(*key).unwrap();
        // As fast as a person can.
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test]
async fn keys_are_the_receivers_own_remote() {
    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    shown(&d.source("").unwrap(), |s| s.as_ref().is_some_and(|s| !s.list.is_empty())).await;
    press(&d, &KEYS).await;
    let wanted = ["MNCUP", "MNENT", "MNRTN", "MNOPT", "MNMEN ON", "RCKSK0410945", "RCKSK0410992", "RCKSK0410993", "RCKSK0470776", "MNMEN OFF"];
    eventually(|| receiver.said(), wanted.map(String::from).to_vec()).await;
    assert_eq!(receiver.posted(), Vec::<String>::new());
}

#[tokio::test]
async fn a_marantz_has_codes_of_its_own_and_skips_on_its_web_page() {
    let receiver = FakeReceiver::start_with(FakeOptions { marantz: true, ..FakeOptions::default() }).await;
    let d = driver(&receiver).await;
    shown(&d.source("").unwrap(), |s| s.as_ref().is_some_and(|s| !s.list.is_empty())).await;
    press(&d, &[RemoteKey::ChannelDown, RemoteKey::PlayPause, RemoteKey::PlayPause, RemoteKey::Stop, RemoteKey::Previous]).await;
    eventually(|| receiver.said(), ["RCRC52708005", "NS9B", "NS9A", "NS9C"].map(String::from).to_vec()).await;
    eventually(|| receiver.posted().len(), 1).await;
    assert!(receiver.posted()[0].contains("CurUp"), "{:?}", receiver.posted());
    assert_eq!(d.targets(TargetKind::Command).await[0], Target { id: "command.quick.1".into(), name: "Smart Select 1".into() });
}

#[tokio::test]
async fn a_held_key_sends_what_was_picked_for_it() {
    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    assert!(d.targets(TargetKind::Script).await.is_empty() && d.targets(TargetKind::Command).await.len() > 20);
    for id in ["command.sound.pure_direct", "command.quick.2", "command.hdmi.auto"] {
        d.activate(id).unwrap().send(Activate).unwrap();
    }
    eventually(|| receiver.said().len(), 3).await;
    let mut said = receiver.said();
    said.sort();
    assert_eq!(said, ["MSPURE DIRECT", "MSQUICK2", "VSMONIAUTO"]);
    assert!(d.activate("command.nothing").is_none());
}

#[tokio::test]
async fn the_sound_and_the_preset_are_told_and_changed() {
    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    let sound = d.sound().unwrap();
    let told = |ok: fn(&Sound) -> bool| { let mut sound = sound.clone(); async move { until(&mut sound, ok).await } };
    let first = told(|s| !s.now.is_empty() && s.preset.is_some()).await;
    assert_eq!((first.now.as_str(), first.mode, first.preset, first.modes.len()), ("Dolby Atmos", None, Some(0), 11));
    let press = |target: &Target| assert!(d.activate(&target.id).unwrap().send(Activate).is_ok());
    let mode = |name: &str| first.modes.iter().position(|m| m.target.name == name).unwrap();
    press(&first.modes[mode("Music")].target);
    assert_eq!(told(|s| s.now != "Dolby Atmos").await.now, "Dolby Audio-DSur", "what it made of it");
    press(&first.modes[mode("Pure Direct")].target);
    assert_eq!(told(|s| s.mode.is_some()).await.mode, Some(mode("Pure Direct")));
    press(&first.presets[1]);
    told(|s| s.preset == Some(1)).await;
    assert_eq!(receiver.said(), ["MSMUSIC", "MSPURE DIRECT", "SPPR 2"]);

    let small = FakeReceiver::start_with(FakeOptions { presets: false, ..FakeOptions::default() }).await;
    let d = driver(&small).await;
    eventually(|| small.asked("SPPR ?"), 1).await;
    let s = until(&mut d.sound().unwrap(), |s| !s.now.is_empty()).await;
    assert!(s.presets.is_empty() && s.preset.is_none(), "it has none, and says nothing");
}

#[tokio::test]
async fn the_track_and_its_cover_are_shown_while_anyone_looks() {
    let receiver = FakeReceiver::start().await;
    receiver.select("NET");
    receiver.play(Some(["So What", "Miles Davis", "Kind of Blue"]));
    let d = driver(&receiver).await;
    let ui = d.ui().unwrap();
    shown(&d.source("").unwrap(), |s| s.as_ref().is_some_and(|s| s.current == "HEOS Music" && !s.list.is_empty())).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!((ui.get(), receiver.asked("NSE")), (Stage::default(), 0), "nobody looks");

    ui.send(UiIntent::Shown(true));
    let media = shown(&ui, |s| s.media.as_ref().is_some_and(|m| !m.poster.is_empty())).await.media.unwrap();
    assert_eq!((media.title.as_str(), media.subtitle.as_str(), media.paused), ("So What", "Miles Davis · Kind of Blue", false));
    assert_eq!((media.position_at(std::time::Instant::now() + Duration::from_secs(60)), media.total), (Duration::ZERO, Duration::ZERO), "it tells no position, and none is made up");
    // The first cover may still be the last track's: it is fetched once more, under another address, and then no more.
    let again = shown(&ui, |s| s.media.as_ref().is_some_and(|m| m.poster != media.poster)).await.media.unwrap();
    assert!(again.poster.contains("/NetAudio/art.asp-jpg?"), "{}", again.poster);
    let looks = receiver.asked("NSE");
    eventually(|| receiver.asked("NSE") >= looks + 2, true).await;
    assert_eq!(ui.get().media, Some(again.clone()), "the same track is the same");

    ui.send(UiIntent::PlayPause);
    shown(&ui, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
    receiver.play(Some(["Blue in Green", "Miles Davis", ""]));
    let next = shown(&ui, |s| s.media.as_ref().is_some_and(|m| m.title == "Blue in Green")).await.media.unwrap();
    assert_eq!((next.subtitle.as_str(), next.paused), ("Miles Davis", false));
    assert_ne!(next.poster, again.poster);
    receiver.play(None);
    shown(&ui, |s| *s == Stage::default()).await;
    receiver.play(Some(["Freddie Freeloader", "Miles Davis", ""]));
    shown(&ui, |s| s.media.is_some()).await;
    receiver.select("BD");
    shown(&ui, |s| *s == Stage::default()).await;
    let looks = receiver.asked("NSE");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(receiver.asked("NSE"), looks, "nothing to look at on this input");
}

#[tokio::test]
async fn a_lost_connection_comes_back_and_the_inputs_never_blink_out() {
    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    let source = d.source("").unwrap();
    shown(&source, |s| s.as_ref().is_some_and(|s| !s.list.is_empty())).await;
    receiver.kick();
    until(&mut d.status(), |s| s.health == Health::Down).await;
    assert!(source.get().is_some_and(|s| s.list == LISTED), "still listed");
    receiver.set_volume(300);
    until(&mut d.status(), |s| s.health == Health::Up).await;
    shown(&d.volume("").unwrap(), |v| *v == level(30, 98, false)).await;
    assert_eq!(receiver.connections().0, 2);
}

#[tokio::test]
async fn a_press_while_it_is_away_brings_it_back_at_once() {
    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    receiver.kick();
    until(&mut d.status(), |s| s.health == Health::Down).await;
    d.volume("").unwrap().send(VolumeIntent::Up);
    until(&mut d.status(), |s| s.health == Health::Up).await;
    eventually(|| receiver.said(), vec!["MVUP".into()]).await;
}

#[tokio::test]
async fn an_old_press_is_not_sent_when_it_comes_back() {
    let receiver = FakeReceiver::start().await;
    let at = receiver.endpoint();
    let d = driver(&receiver).await;
    drop(receiver);
    until(&mut d.status(), |s| s.health == Health::Down).await;
    d.volume("").unwrap().send(VolumeIntent::Up);
    tokio::time::sleep(Duration::from_millis(1700)).await;
    let back = FakeReceiver::start_with(FakeOptions { control_addr: format!("127.0.0.1:{}", at.control_port), ..FakeOptions::default() }).await;
    d.volume("").unwrap().send(VolumeIntent::Mute(true));
    until(&mut d.status(), |s| s.health == Health::Up).await;
    eventually(|| back.said(), vec!["MUON".into()]).await;
}

#[tokio::test]
async fn a_receiver_in_another_programs_hands_says_so_until_it_is_free() {
    let receiver = FakeReceiver::start_with(FakeOptions { room: 1, ..FakeOptions::default() }).await;
    let first = driver(&receiver).await;
    let second = Denon::at(Some(receiver.endpoint()), false);
    let refused = until(&mut second.status(), |s| s.health == Health::Down).await;
    assert_eq!(refused.word(), "Refused, maybe in use");
    drop(first);
    until(&mut second.status(), |s| s.health == Health::Up).await;
}

#[tokio::test]
async fn silence_is_asked_about_and_then_given_up() {
    // It takes the connection and never says a word.
    let mute = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let d = Denon::at(Some(Endpoint::new("127.0.0.1").with_ports(mute.local_addr().unwrap().port(), vec![]).hurried()), false);
    let (_held, _) = mute.accept().await.unwrap();
    assert_eq!(d.status().borrow().health, Health::Connecting, "a connection is no answer");
    until(&mut d.status(), |s| s.health == Health::Down).await;

    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    eventually(|| receiver.asked("MNMEN?"), 1).await;
    assert_eq!(receiver.asked("PW?"), 1, "among the first questions");
    eventually(|| receiver.asked("PW?"), 2).await;
    assert_eq!((d.status().borrow().health, receiver.connections()), (Health::Up, (1, 1)), "it is there, only quiet");
}

#[tokio::test]
async fn dropping_the_driver_hangs_up() {
    let receiver = FakeReceiver::start().await;
    let d = driver(&receiver).await;
    assert_eq!(receiver.connections(), (1, 1));
    drop(d);
    eventually(|| receiver.connections(), (1, 0)).await;
}

#[tokio::test]
async fn no_address_is_not_set_up() {
    let d = Denon::at(None, false);
    assert_eq!((d.status().borrow().health, d.status().borrow().word().to_string()), (Health::NotSetUp, "Address missing".into()));
    assert!(d.activate("command.info").is_none());
    let nobody = Denon::at(Some(Endpoint::new("127.0.0.1").with_ports(1, vec![1]).hurried()), false);
    until(&mut nobody.status(), |s| s.health == Health::Down).await;
}
