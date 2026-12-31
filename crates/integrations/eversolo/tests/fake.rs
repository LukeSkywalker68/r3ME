//! The driver against `FakeStreamer`.

use eversolo::driver::{field, Eversolo, Tempo, DISPLAY_OFF, DISPLAY_ON, METERS, SPEC, SPECTRUM};
use eversolo::testing::{FakeStreamer, CARD};
use r3cui_sdk::api::*;
use r3cui_sdk::testing::{entry, until};
use serde_json::json;
use std::time::Duration;

/// Everything twenty times as fast as on the remote.
fn quick() -> Tempo {
    let ms = Duration::from_millis;
    Tempo { close: ms(50), idle: ms(250), away: ms(500), rousing: ms(60), after: ms(20), eager: ms(400), boot: ms(4000), fresh: ms(300), stale: ms(150) }
}

fn start(fake: &FakeStreamer, card: Option<&str>) -> Eversolo {
    start_at(fake, card, quick())
}

fn start_at(fake: &FakeStreamer, card: Option<&str>, tempo: Tempo) -> Eversolo {
    let (host, port) = (fake.addr().ip().to_string(), fake.addr().port().to_string());
    let mut fields = vec![(field::HOST, host.as_str()), (field::PORT, port.as_str())];
    fields.extend(card.map(|c| (field::MAC, c)));
    Eversolo::at(&entry(&SPEC, &fields), fake.wake_at(), tempo)
}

async fn up() -> (FakeStreamer, Eversolo) {
    let fake = FakeStreamer::start().await;
    let d = start(&fake, None);
    until(&mut d.status(), |s| s.health == Health::Up).await;
    (fake, d)
}

async fn told(fake: &FakeStreamer, wanted: &[&str]) {
    for _ in 0..250 {
        if fake.told().len() >= wanted.len() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.told(), wanted);
}

fn volume_is(level: i32, muted: bool) -> Option<Volume> {
    Some(Volume { level, max: 100, muted, floor_db: None, blind: false })
}

#[tokio::test]
async fn no_address_is_not_set_up() {
    let d = Eversolo::start(&entry(&SPEC, &[]));
    assert_eq!((d.status().borrow().health, d.status().borrow().word()), (Health::NotSetUp, "Address missing"));
}

#[tokio::test]
async fn volume_goes_by_press_by_level_and_by_mute() {
    let (fake, d) = up().await;
    let port = d.volume("").unwrap();
    let mut view = port.view.clone();
    until(&mut view, |v| *v == volume_is(40, false)).await;
    port.send(VolumeIntent::Up);
    until(&mut view, |v| *v == volume_is(41, false)).await;
    port.send(VolumeIntent::Down);
    until(&mut view, |v| *v == volume_is(40, false)).await;
    port.send(VolumeIntent::Set(63));
    until(&mut view, |v| *v == volume_is(63, false)).await;
    port.send(VolumeIntent::Mute(true));
    until(&mut view, |v| *v == volume_is(63, true)).await;
    assert!(fake.with(|s| s.muted), "it says zero while muted, and the level it comes back to is shown");
    port.send(VolumeIntent::Mute(false));
    until(&mut view, |v| *v == volume_is(63, false)).await;
    let sendkey = "/ZidooControlCenter/RemoteControl/sendkey?key=";
    let wanted = [&format!("{sendkey}Key.VolumeUp"), &format!("{sendkey}Key.VolumeDown"), "/ZidooMusicControl/v2/setDevicesVolume?volume=126", "/ZidooMusicControl/v2/setMuteVolume?isMute=1", "/ZidooMusicControl/v2/setMuteVolume?isMute=0"];
    told(&fake, &wanted).await;
}

#[tokio::test]
async fn a_slide_ends_where_the_finger_did() {
    let (fake, d) = up().await;
    let port = d.volume("").unwrap();
    until(&mut port.view.clone(), Option::is_some).await;
    for level in 1..=60 {
        port.send(VolumeIntent::Set(level));
    }
    until(&mut port.view.clone(), |v| *v == volume_is(60, false)).await;
    let told = fake.told();
    assert!(told.len() < 60 && told.last().unwrap().ends_with("volume=120"), "the levels passed on the way are left out: {told:?}");
}

#[tokio::test]
async fn inputs_are_listed_chosen_and_followed_when_the_list_changes() {
    let (fake, d) = up().await;
    let port = d.source("").unwrap();
    let mut view = port.view.clone();
    let now = until(&mut view, Option::is_some).await.unwrap();
    assert_eq!((now.current.as_str(), now.list), ("Internal player", ["Internal player", "Bluetooth In", "USB-B In", "Optical In", "ARC In"].map(String::from).to_vec()));
    port.send(SourceIntent::Select("Optical In".into()));
    until(&mut view, |s| s.as_ref().is_some_and(|s| s.current == "Optical In")).await;
    told(&fake, &["/ZidooMusicControl/v2/setInputList?tag=SPDIF&index=3"]).await;
    // One is gone and another was given a name.
    fake.with(|s| {
        s.inputs.remove(1);
        s.inputs[2].1 = "TV".into();
        s.input = 2;
    });
    let now = until(&mut view, |s| s.as_ref().is_some_and(|s| s.list.len() == 4)).await.unwrap();
    assert_eq!((now.current.as_str(), now.list[2].as_str()), ("TV", "TV"));
    port.send(SourceIntent::Select("ARC In".into()));
    until(&mut view, |s| s.as_ref().is_some_and(|s| s.current == "ARC In")).await;
    assert_eq!(fake.told()[1], "/ZidooMusicControl/v2/setInputList?tag=EARC&index=3", "by its place now");
    port.send(SourceIntent::Select("Phono".into()));
    port.send(SourceIntent::Select("TV".into()));
    until(&mut view, |s| s.as_ref().is_some_and(|s| s.current == "TV")).await;
    assert_eq!(fake.told().len(), 3, "one it does not have is not asked for");
}

#[tokio::test]
async fn the_buttons_play_and_the_rest_do_nothing() {
    let (fake, d) = up().await;
    let keys = d.remote().unwrap();
    let all = [
        (RemoteKey::PlayPause, "/ZidooMusicControl/v2/playOrPause"),
        (RemoteKey::Select, "/ZidooMusicControl/v2/playOrPause"),
        (RemoteKey::Next, "/ZidooMusicControl/v2/playNext"),
        (RemoteKey::Right, "/ZidooMusicControl/v2/playNext"),
        (RemoteKey::Previous, "/ZidooMusicControl/v2/playLast"),
        (RemoteKey::Left, "/ZidooMusicControl/v2/playLast"),
        (RemoteKey::Menu, "/ZidooMusicControl/v2/changVUDisplay?openType=0"),
        (RemoteKey::Menu, "/ZidooMusicControl/v2/changVUDisplay?openType=1"),
        (RemoteKey::Menu, "/ZidooMusicControl/v2/changVUDisplay?openType=0"),
        (RemoteKey::Stop, "/ZidooMusicControl/v2/playOrPause"),
    ];
    for key in [RemoteKey::Up, RemoteKey::Down, RemoteKey::Back, RemoteKey::Home, RemoteKey::ChannelUp, RemoteKey::ChannelDown, RemoteKey::Record] {
        keys.send(key).unwrap();
    }
    for (key, _) in all {
        keys.send(key).unwrap();
    }
    told(&fake, &all.map(|(_, path)| path)).await;
    keys.send(RemoteKey::Stop).unwrap();
    keys.send(RemoteKey::Next).unwrap();
    let after = [&all.map(|(_, path)| path)[..], &["/ZidooMusicControl/v2/playNext"]].concat();
    told(&fake, &after).await;
}

#[tokio::test]
async fn the_screen_shows_the_track_and_moves_with_it() {
    let (fake, d) = up().await;
    let ui = d.ui().unwrap();
    let mut stage = ui.view.clone();
    ui.send(UiIntent::Shown(true));
    let m = until(&mut stage, |s| s.media.is_some()).await.media.unwrap();
    assert_eq!((m.title.as_str(), m.subtitle.as_str(), m.format.as_str(), m.paused), ("Blue in Green", "Miles Davis · Kind of Blue", "FLAC 96 kHz / 24 bit", false));
    assert_eq!((m.position.as_secs(), m.total.as_secs()), (60, 240));
    assert_eq!(m.poster, format!("http://{}/ZidooMusicControl/v2/getImage?id=100&musicType=0&type=0&target=16", fake.addr()));

    ui.send(UiIntent::Seek(30));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.position.as_secs() == 90)).await;
    ui.send(UiIntent::PlayPause);
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
    ui.send(UiIntent::Seek(-600));
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.position.is_zero())).await;
    let seeks: Vec<i64> = fake.told().iter().filter_map(|t| t.strip_prefix("/ZidooMusicControl/v2/seekTo?time=")?.parse().ok()).collect();
    assert!((90_000..92_000).contains(&seeks[0]) && seeks[1] == 0, "{seeks:?}");

    d.remote().unwrap().send(RemoteKey::Next).unwrap();
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "Teardrop")).await;
    d.source("").unwrap().send(SourceIntent::Select("Optical In".into()));
    let s = until(&mut stage, |s| s.media.is_none()).await;
    assert_eq!(s.app, Some(App { name: "Optical In".into(), ..App::default() }), "an input plays without saying what");
    fake.with(|s| s.state = 0);
    until(&mut stage, |s| *s == Stage::default()).await;
}

#[tokio::test]
async fn a_held_key_can_choose_an_output_or_the_display() {
    let (fake, d) = up().await;
    let list = d.targets(TargetKind::Command).await;
    assert_eq!(list.iter().map(|t| (t.id.as_str(), t.name.as_str())).collect::<Vec<_>>(), [
        ("command.output.XLR", "Output BAL-XLR"),
        ("command.output.RCA", "Output Analog-RCA"),
        ("command.output.XLRRCA", "Output XLR/RCA"),
        (DISPLAY_ON, "Display on"),
        (DISPLAY_OFF, "Display off"),
        (METERS, "VU meters"),
        (SPECTRUM, "Spectrum"),
    ]);
    assert!(list.iter().all(|t| t.id.starts_with(TargetKind::Command.domain())));
    assert!(d.targets(TargetKind::Script).await.is_empty());
    for target in ["command.output.XLRRCA", "command.output.USB", DISPLAY_OFF, DISPLAY_ON, SPECTRUM] {
        d.activate(target).unwrap().send(Activate).unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let key = "/ZidooControlCenter/RemoteControl/sendkey?key=Key.Screen.";
    told(&fake, &["/ZidooMusicControl/v2/setOutInputList?tag=XLRRCA&index=2", &format!("{key}OFF"), &format!("{key}ON"), "/ZidooMusicControl/v2/changVUDisplay?openType=1"]).await;
    assert_eq!(fake.with(|s| s.output), 2);
    d.remote().unwrap().send(RemoteKey::Menu).unwrap();
    until(&mut d.status(), |s| s.health == Health::Up).await;
    for _ in 0..100 {
        if fake.told().len() == 5 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(fake.told()[4].ends_with("openType=0"), "Menu goes on from what is on the display");
}

#[tokio::test]
async fn it_is_switched_off_and_woken_again() {
    let (fake, d) = up().await;
    assert_eq!(*d.renewed().unwrap().borrow(), [(field::MAC, CARD.to_string())], "what it is woken by is kept");
    let power = d.power("").unwrap();
    let (mut on, mut status, mut stage) = (power.view.clone(), d.status(), d.ui().unwrap().view);
    until(&mut on, |p| *p == Some(Power { on: true })).await;
    until(&mut stage, |s| s.media.is_some()).await;
    power.send(PowerIntent::Set(true));
    power.send(PowerIntent::Set(false));
    until(&mut on, |p| *p == Some(Power { on: false })).await;
    let off = until(&mut status, |s| s.word() == "Off, or out of reach").await;
    assert_eq!((off.health, fake.is_on()), (Health::Up, false), "the power key stays of use");
    assert_eq!((stage.borrow_and_update().clone(), d.volume("").unwrap().get()), (Stage::default(), None));
    assert_eq!(d.source("").unwrap().get().map(|s| s.list.len()), Some(5), "its inputs are still listed");
    assert_eq!(fake.told(), ["/ZidooMusicControl/v2/setPowerOption?tag=poweroff"], "on already: nothing was sent");

    d.remote().unwrap().send(RemoteKey::Next).unwrap();
    tokio::time::sleep(quick().stale).await;
    power.send(PowerIntent::Set(true));
    until(&mut on, |p| *p == Some(Power { on: true })).await;
    until(&mut stage, |s| s.media.is_some()).await;
    assert_eq!((status.borrow().word(), fake.is_on()), ("Connected", true));
    assert_eq!(fake.told().len(), 1, "a button pressed while it was off is not carried out afterwards");
}

#[tokio::test]
async fn one_that_is_off_from_the_start_is_woken_by_what_was_kept() {
    let fake = FakeStreamer::start().await;
    fake.switch_off();
    let d = start(&fake, Some(CARD));
    until(&mut d.status(), |s| s.word() == "Off, or out of reach").await;
    d.power("").unwrap().send(PowerIntent::Set(true));
    until(&mut d.status(), |s| s.word() == "Connected").await;
}

#[tokio::test]
async fn one_that_cannot_be_woken_is_unreachable_when_it_is_silent() {
    let fake = FakeStreamer::start().await;
    fake.with(|s| s.wakes = Some(false));
    let d = start(&fake, Some(CARD));
    until(&mut d.status(), |s| s.health == Health::Up).await;
    assert!(d.renewed().unwrap().borrow().is_empty());
    fake.switch_off();
    until(&mut d.status(), |s| s.health == Health::Down).await;
    assert_eq!((d.status().borrow().word(), d.power("").unwrap().get()), ("Unreachable", None));
    fake.switch_on().await;
    until(&mut d.status(), |s| s.health == Health::Up).await;
}

#[tokio::test]
async fn something_else_on_the_port_is_no_eversolo() {
    let fake = FakeStreamer::start().await;
    fake.with(|s| s.says = Some(json!({ "status": 805 })));
    let d = start(&fake, Some(CARD));
    let status = until(&mut d.status(), |s| s.health == Health::Down).await;
    assert_eq!(status.word(), "Not an Eversolo");
}

#[tokio::test]
async fn it_is_asked_often_only_while_somebody_looks() {
    let (fake, d) = up().await;
    let ui = d.ui().unwrap();
    // Let the hurry of starting pass.
    tokio::time::sleep(quick().eager).await;
    let count = |of: Duration| {
        let fake = fake.clone();
        async move {
            let before = fake.looks();
            tokio::time::sleep(of).await;
            fake.looks() - before
        }
    };
    let idle = count(Duration::from_secs(1)).await;
    ui.send(UiIntent::Shown(true));
    let shown = count(Duration::from_secs(1)).await;
    assert!((2..=6).contains(&idle) && shown > idle * 2, "{idle} against {shown}");
}

#[tokio::test]
async fn one_that_does_not_answer_is_asked_seldom_until_somebody_looks() {
    let fake = FakeStreamer::start().await;
    fake.switch_off();
    let d = start_at(&fake, Some(CARD), Tempo { away: Duration::from_secs(60), ..quick() });
    until(&mut d.status(), |s| s.word() == "Off, or out of reach").await;
    fake.switch_on().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(d.status().borrow().word(), "Off, or out of reach");
    d.ui().unwrap().send(UiIntent::Shown(true));
    until(&mut d.status(), |s| s.word() == "Connected").await;
}

#[tokio::test]
async fn the_first_press_after_the_remote_has_slept_still_counts() {
    let (fake, d) = up().await;
    d.renewed().unwrap().wait_for(|r| !r.is_empty()).await.unwrap();
    fake.switch_off();
    until(&mut d.status(), |s| s.word() == "Off, or out of reach").await;
    fake.switch_on().await;
    d.remote().unwrap().send(RemoteKey::Next).unwrap();
    told(&fake, &["/ZidooMusicControl/v2/playNext"]).await;
}

#[tokio::test]
async fn one_unanswered_question_is_not_the_end() {
    let (fake, d) = up().await;
    let mut status = d.status();
    d.ui().unwrap().send(UiIntent::Shown(true));
    status.borrow_and_update();
    let looks = fake.looks();
    fake.with(|s| s.deaf = 1);
    while fake.looks() < looks + 3 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!status.has_changed().unwrap(), "it was {:?} for a moment", status.borrow());
    fake.with(|s| s.deaf = 2);
    until(&mut status, |s| s.word() == "Off, or out of reach").await;
    until(&mut status, |s| s.word() == "Connected").await;
}

#[tokio::test]
async fn presses_are_dropped_rather_than_carried_out_late() {
    let (fake, d) = up().await;
    fake.with(|s| s.act_takes = Duration::from_millis(60));
    for _ in 0..20 {
        d.volume("").unwrap().send(VolumeIntent::Up);
    }
    tokio::time::sleep(quick().stale + Duration::from_millis(300)).await;
    let told = fake.told().len();
    assert!((2..=4).contains(&told), "{told} of 20");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.told().len(), told);
}

#[tokio::test]
async fn an_answer_from_before_a_command_does_not_undo_it() {
    let (fake, d) = up().await;
    let ui = d.ui().unwrap();
    let mut stage = ui.view.clone();
    ui.send(UiIntent::Shown(true));
    until(&mut stage, |s| s.media.is_some()).await;
    fake.with(|s| s.look_takes = Duration::from_millis(120));
    // Every look is now old by the time it is heard: one is on its way whenever a key is pressed.
    tokio::time::sleep(Duration::from_millis(100)).await;
    ui.send(UiIntent::PlayPause);
    until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
    let end = tokio::time::Instant::now() + Duration::from_millis(500);
    while tokio::time::timeout_at(end, stage.changed()).await.is_ok() {
        assert!(stage.borrow_and_update().media.as_ref().is_some_and(|m| m.paused), "it played again for a moment");
    }
}

#[tokio::test]
async fn it_goes_quiet_when_the_driver_is_gone() {
    let (fake, d) = up().await;
    let port = d.volume("").unwrap();
    d.ui().unwrap().send(UiIntent::Shown(true));
    drop(d);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let looks = fake.looks();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(fake.looks(), looks, "even with a port of it still about");
    port.send(VolumeIntent::Up);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(fake.told(), Vec::<String>::new());
}
