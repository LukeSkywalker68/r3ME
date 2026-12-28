//! A stand-in Android TV for the desktop UI:
//! `cargo run -p androidtv --features testing --example fake-androidtv [cast port] [poster address] [--adb]`.
//! It listens on 127.0.0.1 and prints the pairing code whenever a client starts pairing. Its Cast receiver (port
//! 8009 unless another is given) says it is playing a film, with the poster at the address if one is given.
//!
//! With `--adb`, debugging is on too (port 5555): its user allows a client three seconds after being asked, it has four
//! apps, and what plays is an app's media session, as the Cast receiver has nothing to say.

use androidtv::adb::testing::{FakeAdb, FakeSession, FakeUser};
use androidtv::adb::ADB_PORT;
use androidtv::cast::CAST_PORT;
use androidtv::testing::{FakeCasting, FakeOptions, FakeTv};
use androidtv::{PAIRING_PORT, REMOTE_PORT};

#[tokio::main]
async fn main() {
    let (flags, args): (Vec<String>, Vec<String>) = std::env::args().skip(1).partition(|arg| arg.starts_with("--"));
    let mut args = args.into_iter();
    let cast_port = args.next().and_then(|port| port.parse().ok()).unwrap_or(CAST_PORT);
    let image = args.next().unwrap_or_default();
    let tv = FakeTv::start_with(FakeOptions { remote_addr: format!("127.0.0.1:{REMOTE_PORT}"), pairing_addr: format!("127.0.0.1:{PAIRING_PORT}"), cast_addr: format!("127.0.0.1:{cast_port}"), ..FakeOptions::default() }).await;
    let adb = if flags.iter().any(|flag| flag == "--adb") { Some(FakeAdb::start_at(&format!("127.0.0.1:{ADB_PORT}")).await) } else { None };
    if let Some(adb) = &adb {
        adb.set_apps(&["org.siloserver.silo/.tv.MainTvActivity", "com.netflix.ninja/.MainActivity", "com.google.android.youtube.tv/.MainActivity", "com.example.weatherbox/.Main"]);
        adb.play(Some(FakeSession { package: "org.siloserver.silo".into(), title: "Big Buck Bunny".into(), subtitle: "Blender Foundation".into(), position_seconds: 60, ..Default::default() }));
        tv.set_app("org.siloserver.silo");
    } else {
        tv.set_app("com.google.android.youtube.tv");
        tv.cast(FakeCasting { app: "YouTube".into(), title: "Big Buck Bunny".into(), subtitle: "Blender Foundation".into(), image, total_seconds: 596.0, position_seconds: 60.0, paused: false });
    }
    println!("FakeTv on 127.0.0.1 (remote {REMOTE_PORT}, pairing {PAIRING_PORT}, cast {cast_port}{})", if adb.is_some() { format!(", adb {ADB_PORT}") } else { String::new() });
    let mut code = tv.code();
    let mut seeks = 0;
    let (mut launches, mut opened, mut asked_at) = (0, 0, None);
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
                let all = tv.seeks();
                all[seeks..].iter().for_each(|to| println!("seek to {to}"));
                seeks = all.len();
                let links = tv.launches();
                links[launches..].iter().for_each(|link| println!("opened by link: {link}"));
                launches = links.len();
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
