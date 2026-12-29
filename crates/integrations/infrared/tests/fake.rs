//! The driver against a blaster on this machine, and against the remote's own infrared made up.

use infrared::driver::{field, key, Infrared, SPEC};
use infrared::local::{self, LocalTv};
use infrared::testing::{FakeBlaster, FakeInfrared};
use r3cui_sdk::api::*;
use r3cui_sdk::testing::{entry, until};
use r3cui_sdk::DriverEntry;
use std::sync::Arc;
use std::time::{Duration, Instant};

const NEC: &str = "HEX:3;0x20DF10EF;32;0";
const OFF: &str = "HEX:3;0x20DFA35C;32;0";
const PRONTO: &str = "PRONTO:0000 006D 0002 0000 0155 00AB 0015 0626";
const SENT: &str = "38029,1,1,341,171,21,1574";

fn device(fields: &[(&str, &str)], codes: &[(&str, &str)]) -> DriverEntry {
    let mut e = entry(&SPEC, fields);
    codes.iter().for_each(|(id, code)| e.set_code(id, Some(code)));
    e
}

/// A device sent with the remote's own infrared.
async fn with_remote(fields: &[(&str, &str)], codes: &[(&str, &str)]) -> (Infrared, FakeInfrared) {
    let (d, remote) = (Infrared::start(&device(fields, codes)), FakeInfrared::default());
    d.infrared(Some(Arc::new(remote.clone())));
    until(&mut d.status(), |s| s.health == Health::Up).await;
    (d, remote)
}

fn by_dock(code: &str) -> (String, Option<String>, String) {
    ("dock-1".into(), None, code.into())
}

#[tokio::test]
async fn learned_keys_go_out_by_the_dock_in_the_order_pressed() {
    let (d, remote) = with_remote(&[], &[(key::UP, NEC), (key::SELECT, PRONTO)]).await;
    for k in [RemoteKey::Up, RemoteKey::Record, RemoteKey::Select] {
        d.remote().unwrap().send(k).unwrap();
    }
    assert_eq!(remote.sent(2).await, [by_dock(NEC), by_dock(PRONTO)], "a key that was not learned sends nothing");
}

#[tokio::test]
async fn a_number_is_whole_however_much_is_sent_before_it() {
    let mut e = entry(&local::SPEC, &[(local::CHANNELS, "TV5 5.01")]);
    let codes = [("digit_5", "HEX:3;0x5;32;0"), ("digit_0", "HEX:3;0xA;32;0"), ("digit_1", "HEX:3;0x1;32;0"), (key::VOLUME_UP, NEC)];
    codes.iter().for_each(|(id, code)| e.set_code(id, Some(code)));
    let (tv, remote) = (LocalTv::start(&e), FakeInfrared::default());
    remote.slow(Duration::from_millis(100));
    tv.infrared(Some(Arc::new(remote.clone())));
    until(&mut tv.status(), |s| s.health == Health::Up).await;
    // Volume is held: that is more than it can send, and what is late of it is left out.
    let volume = tv.volume("").unwrap();
    for _ in 0..30 {
        volume.send(VolumeIntent::Up);
    }
    tv.remote().unwrap().send(RemoteKey::Select).unwrap();
    let is_digit = |(_, _, code): &(String, Option<String>, String)| codes[..3].iter().any(|(_, digit)| code == digit);
    let mut sent = remote.sent(4).await;
    while sent.iter().filter(|s| is_digit(s)).count() < 3 {
        sent = remote.sent(sent.len() + 1).await;
    }
    assert_eq!(sent.iter().filter(|s| is_digit(s)).map(|(_, _, code)| code.as_str()).collect::<Vec<_>>(), [codes[0].1, codes[1].1, codes[2].1]);
    assert!(sent.len() < 33, "{}", sent.len());
}

#[tokio::test]
async fn an_output_picked_is_the_one_used_and_one_that_is_gone_is_said() {
    let (d, remote) = with_remote(&[(field::EMITTER, "dock-1/2")], &[(key::UP, NEC)]).await;
    d.remote().unwrap().send(RemoteKey::Up).unwrap();
    assert_eq!(remote.sent(1).await, [("dock-1".into(), Some("2".into()), NEC.into())]);
    remote.set_up("dock-1", false);
    d.remote().unwrap().send(RemoteKey::Up).unwrap();
    until(&mut d.status(), |s| s.health == Health::Down && s.word().contains("not there")).await;
    remote.set_up("dock-1", true);
    until(&mut d.status(), |s| s.health == Health::Up).await;
    d.infrared(None);
    until(&mut d.status(), |s| s.health == Health::Connecting).await;
}

#[tokio::test]
async fn with_no_dock_the_remote_sends_itself() {
    let (d, remote) = (Infrared::start(&device(&[], &[(key::UP, NEC)])), FakeInfrared::default());
    remote.set_up("dock-1", false);
    d.infrared(Some(Arc::new(remote.clone())));
    until(&mut d.status(), |s| s.health == Health::Up).await;
    d.try_key(key::UP).unwrap().await.unwrap();
    assert_eq!(remote.sent(1).await[0].0, "internal");
    assert_eq!(d.learn().unwrap().await, Err("Learning needs a dock or a Global Caché blaster".into()), "the remote itself hears nothing");
}

#[tokio::test]
async fn volume_goes_up_and_down_blind_and_mute_is_what_was_sent() {
    let (d, remote) = with_remote(&[], &[(key::VOLUME_UP, NEC), (key::VOLUME_DOWN, OFF), (key::MUTE, PRONTO)]).await;
    let volume = d.volume("").unwrap();
    assert!(volume.get().unwrap().blind);
    volume.send(VolumeIntent::Mute(true));
    until(&mut volume.view.clone(), |v| v.as_ref().unwrap().muted).await;
    volume.send(VolumeIntent::Up);
    until(&mut volume.view.clone(), |v| !v.as_ref().unwrap().muted).await;
    volume.send(VolumeIntent::Set(40));
    volume.send(VolumeIntent::Down);
    assert_eq!(remote.sent(3).await, [by_dock(PRONTO), by_dock(NEC), by_dock(OFF)], "there is no level to set");
}

#[tokio::test]
async fn power_uses_its_own_keys_when_it_has_them_and_else_the_one() {
    let (d, remote) = with_remote(&[], &[(key::POWER, NEC), (key::POWER_OFF, OFF)]).await;
    let power = d.power("").unwrap();
    assert_eq!(power.get(), Some(Power { on: true }));
    power.send(PowerIntent::Set(false));
    until(&mut power.view.clone(), |p| *p == Some(Power { on: false })).await;
    power.send(PowerIntent::Set(true));
    assert_eq!(remote.sent(2).await, [by_dock(OFF), by_dock(NEC)]);
}

#[tokio::test]
async fn inputs_learned_are_the_input_list_and_every_key_can_be_held() {
    let (d, remote) = with_remote(&[], &[("input.HDMI 1", NEC), ("input.HDMI 2", OFF), (key::POWER_ON, PRONTO), ("key.Zoom", NEC)]).await;
    let source = d.source("").unwrap();
    assert_eq!(source.get(), Some(Sources { current: "HDMI 1".into(), list: vec!["HDMI 1".into(), "HDMI 2".into()] }));
    source.send(SourceIntent::Select("HDMI 2".into()));
    until(&mut source.view.clone(), |s| s.as_ref().unwrap().current == "HDMI 2").await;
    let commands = d.targets(TargetKind::Command).await;
    assert_eq!(commands.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["HDMI 1", "HDMI 2", "Zoom", "Power on"]);
    d.activate(&commands[3].id).unwrap().send(Activate).unwrap();
    assert_eq!(remote.sent(2).await, [by_dock(OFF), by_dock(PRONTO)]);
    assert!(d.activate("command.nothing").is_none());
}

#[tokio::test]
async fn a_dock_learns_a_key_and_leaving_ends_it() {
    let (d, remote) = (Infrared::start(&device(&[], &[])), FakeInfrared::default());
    d.infrared(Some(Arc::new(remote.clone())));
    until(&mut d.status(), |s| s.word() == "No keys learned yet").await;
    let (heard, ()) = tokio::join!(d.learn().unwrap(), remote.press(NEC));
    assert_eq!((heard, remote.learning()), (Ok(NEC.into()), 0));
    let lesson = tokio::spawn(d.learn().unwrap());
    while remote.learning() == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    lesson.abort();
    let _ = lesson.await;
    assert_eq!(remote.learning(), 0, "the dock is free again");
    assert_eq!(d.try_key(key::UP).unwrap().await, Err("This key is not learned yet".into()));
}

#[tokio::test]
async fn a_blaster_learns_sends_and_lists_its_outputs() {
    let blaster = FakeBlaster::start().await;
    let d = Infrared::start(&device(&[(field::BLASTER, &blaster.address())], &[(key::UP, PRONTO), (key::DOWN, NEC)]));
    until(&mut d.status(), |s| s.health == Health::Up).await;
    let line = format!("sendir,1:1,1,{SENT}");
    let (heard, ()) = tokio::join!(d.learn().unwrap(), blaster.press(&line));
    assert_eq!(heard, Ok(PRONTO.into()));
    d.remote().unwrap().send(RemoteKey::Up).unwrap();
    assert_eq!(blaster.sent(1).await, [format!("1:1,1,{SENT}")]);
    blaster.hang_up();
    d.try_key(key::UP).unwrap().await.unwrap();
    assert_eq!(blaster.sent(2).await.len(), 2, "a lost connection is made again");
    assert!(d.try_key(key::DOWN).unwrap().await.unwrap_err().contains("Learn it again"), "a dock's code is not for a blaster");
    blaster.refuse(Some("ERR_1:1,014"));
    assert_eq!(d.try_key(key::UP).unwrap().await, Err("The blaster refused: ERR_1:1,014".into()));
    let ports: Vec<_> = d.targets(TargetKind::Emitter).await.into_iter().map(|t| (t.id, t.name)).collect();
    assert_eq!(ports, ["1:1", "1:2", "1:3"].map(|p| (format!("gc/{p}"), format!("Global Caché · {p}"))));
}

#[tokio::test]
async fn emitters_of_both_kinds_are_offered_and_one_picked_wins() {
    let (blaster, remote) = (FakeBlaster::start().await, FakeInfrared::default());
    let address = blaster.address();
    let start = |emitter: &str| {
        let d = Infrared::start(&device(&[(field::BLASTER, &address), (field::EMITTER, emitter)], &[(key::UP, PRONTO)]));
        d.infrared(Some(Arc::new(remote.clone())));
        d
    };
    let d = start("");
    let ids: Vec<_> = d.targets(TargetKind::Emitter).await.into_iter().map(|t| t.id).collect();
    assert_eq!(ids, ["internal", "dock-1", "dock-1/1", "dock-1/2", "gc/1:1", "gc/1:2", "gc/1:3"]);
    start("gc/1:3").try_key(key::UP).unwrap().await.unwrap();
    assert_eq!(blaster.sent(1).await, [format!("1:3,1,{SENT}")]);
    start("internal").try_key(key::UP).unwrap().await.unwrap();
    assert_eq!(remote.sent(1).await[0].0, "internal");
    let d = start("internal");
    let (heard, ()) = tokio::join!(d.learn().unwrap(), remote.press(NEC));
    assert_eq!(heard, Ok(NEC.into()), "learned at the dock when the one picked cannot hear");
    assert_eq!(start("gc/9:1").try_key(key::UP).unwrap().await, Err("The dock or blaster it is sent from is not there".into()));
}

#[tokio::test]
async fn a_blaster_that_is_not_there_is_down_and_comes_back() {
    let gone = FakeBlaster::start().await;
    let address = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    drop(gone);
    let d = Infrared::start(&device(&[(field::BLASTER, &address)], &[(key::UP, PRONTO)]));
    until(&mut d.status(), |s| *s == Status::with(Health::Down, "The blaster does not answer")).await;
    let started = Instant::now();
    let blaster = FakeBlaster::on(&address).await;
    until(&mut d.status(), |s| s.health == Health::Up).await;
    d.try_key(key::UP).unwrap().await.unwrap();
    assert_eq!(blaster.sent(1).await.len(), 1);
    assert!(started.elapsed() < Duration::from_secs(5));
}
