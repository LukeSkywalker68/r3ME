//! A stand-in Android TV for the desktop UI:
//! `cargo run -p androidtv --features testing --example fake-androidtv [cast port] [poster address] [--adb]`.
//! It listens on 127.0.0.1 and prints the pairing code whenever a client starts pairing. Its Cast receiver (port
//! 8009 unless another is given) says it is playing a film, with the poster at the address if one is given.
//!
//! With `--adb`, debugging is on too (port 5555): its user allows a client three seconds after being asked, it has four
//! apps, and what plays is an app's media session, as the Cast receiver has nothing to say.
//!
//! With `--tv`, iMPlayer is in front there and plays the third of the channels US: One to US: Eight. It goes to another by
//! its number, or by the keys for one up and one down. `--tv="US: One,US: Two,US: Three"` gives them other names.
//!
//! With `--search=12` a text field to search with gets the focus after 12 seconds. What is typed into it is printed.

use androidtv::adb::testing::{FakeAdb, FakeSession, FakeUser};
use androidtv::adb::ADB_PORT;
use androidtv::cast::CAST_PORT;
use androidtv::testing::{FakeCasting, FakeField, FakeOptions, FakeTv};
use androidtv::{KeyCode, PAIRING_PORT, REMOTE_PORT};

const IMPLAYER: &str = "com.myiptvonline.implayer";
const CHANNELS: [&str; 8] = ["One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight"];

/// What iMPlayer says of a channel: no more than its name.
fn channel(name: &str) -> FakeSession {
    FakeSession { package: IMPLAYER.into(), title: name.into(), ..Default::default() }
}

#[tokio::main]
async fn main() {
    let (flags, args): (Vec<String>, Vec<String>) = std::env::args().skip(1).partition(|arg| arg.starts_with("--"));
    let mut args = args.into_iter();
    let cast_port = args.next().and_then(|port| port.parse().ok()).unwrap_or(CAST_PORT);
    let image = args.next().unwrap_or_default();
    let tv = FakeTv::start_with(FakeOptions { remote_addr: format!("127.0.0.1:{REMOTE_PORT}"), pairing_addr: format!("127.0.0.1:{PAIRING_PORT}"), cast_addr: format!("127.0.0.1:{cast_port}"), ..FakeOptions::default() }).await;
    let live = flags.iter().find_map(|flag| flag.strip_prefix("--tv"));
    let is_live = live.is_some();
    let named = live.and_then(|names| names.strip_prefix('=')).map(|names| names.split(',').map(str::to_string).collect::<Vec<_>>());
    let channels = named.unwrap_or_else(|| CHANNELS.map(|name| format!("US: {name}")).to_vec());
    let adb = if is_live || flags.iter().any(|flag| flag == "--adb") { Some(FakeAdb::start_at(&format!("127.0.0.1:{ADB_PORT}")).await) } else { None };
    if let Some(adb) = &adb {
        adb.set_apps(&["org.siloserver.silo/.tv.MainTvActivity", "com.netflix.ninja/.MainActivity", "com.google.android.youtube.tv/.MainActivity", "com.example.weatherbox/.Main"]);
        adb.play(Some(FakeSession { package: "org.siloserver.silo".into(), title: "Big Buck Bunny".into(), subtitle: "Blender Foundation".into(), position_seconds: 60, ..Default::default() }));
        tv.set_app("org.siloserver.silo");
        if is_live {
            adb.play(Some(channel(&channels[2])));
            tv.set_app(IMPLAYER);
        }
    } else {
        tv.set_app("com.google.android.youtube.tv");
        tv.cast(FakeCasting { app: "YouTube".into(), title: "Big Buck Bunny".into(), subtitle: "Blender Foundation".into(), image, total_seconds: 596.0, position_seconds: 60.0, paused: false });
    }
    println!("FakeTv on 127.0.0.1 (remote {REMOTE_PORT}, pairing {PAIRING_PORT}, cast {cast_port}{})", if adb.is_some() { format!(", adb {ADB_PORT}") } else { String::new() });
    let mut code = tv.code();
    let mut seeks = 0;
    let (mut launches, mut opened, mut asked_at) = (0, 0, None);
    let (mut keys, mut on, mut typed) = (0, 3, None::<(usize, std::time::Instant)>);
    let mut searches_at = flags.iter().find_map(|flag| flag.strip_prefix("--search=")?.parse().ok()).map(|after| std::time::Instant::now() + std::time::Duration::from_secs(after));
    let mut text = None;
    let mut poll = tokio::time::interval(std::time::Duration::from_millis(100));
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return,
            changed = code.changed() => {
                if changed.is_err() {
                    return;
                }
                if let Some(code) = code.borrow().as_deref() {
                    println!("pairing code: {code}");
                }
            }
            _ = poll.tick() => {
                if searches_at.take_if(|at| *at <= std::time::Instant::now()).is_some() {
                    tv.set_field(Some(FakeField { input_type: 1, action: 3, hint: "Search".into(), ..FakeField::default() }));
                }
                let now = tv.text();
                if now != text {
                    println!("in its text field: {}", now.as_deref().unwrap_or("there is none"));
                    text = now;
                }
                let all = tv.seeks();
                all[seeks..].iter().for_each(|to| println!("seek to {to}"));
                seeks = all.len();
                let links = tv.launches();
                links[launches..].iter().for_each(|link| println!("opened by link: {link}"));
                launches = links.len();
                let pressed = tv.keys();
                for (key, _) in pressed[keys..].iter().filter(|_| is_live) {
                    let digit = (0..10).find(|n| KeyCode::digit(*n) == Some(*key));
                    let to = match (digit, key) {
                        (Some(digit), _) => {
                            typed = Some((typed.map_or(0, |(n, _)| n * 10) + digit as usize, std::time::Instant::now()));
                            None
                        }
                        (_, KeyCode::ChannelUp) => Some(on + 1),
                        (_, KeyCode::ChannelDown) => Some(on - 1),
                        _ => None,
                    };
                    on = to.filter(|to| (1..=channels.len()).contains(to)).unwrap_or(on);
                    adb.iter().for_each(|adb| adb.play(Some(channel(&channels[on - 1]))));
                }
                keys = pressed.len();
                if let Some((number, _)) = typed.take_if(|(_, at)| at.elapsed().as_millis() > 2500) {
                    println!("typed: channel {number}");
                    on = Some(number).filter(|to| (1..=channels.len()).contains(to)).unwrap_or(on);
                    adb.iter().for_each(|adb| adb.play(Some(channel(&channels[on - 1]))));
                }
                if let Some(adb) = &adb {
                    let apps = adb.opened();
                    apps[opened..].iter().for_each(|app| println!("opened over adb: {app}"));
                    opened = apps.len();
                    if adb.asked() > 0 && asked_at.is_none() {
                        println!("the TV asks its user whether to allow debugging");
                        asked_at = Some(std::time::Instant::now());
                    }
                    if asked_at.is_some_and(|at| at.elapsed().as_secs() >= 3) {
                        adb.set_user(FakeUser::Allows);
                    }
                }
            }
        }
    }
}
