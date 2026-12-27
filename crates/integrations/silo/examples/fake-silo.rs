//! A made-up Silo server to try r3cui against: `fake-silo [address] [folder] [no-tv]`. The folder holds a `library.json` and
//! its pictures, as `crates/r3cui/ui/assets/onboarding` does. Any code the remote shows is approved after a moment.

use serde_json::Value;
use silo::testing::{FakeSilo, Film};
use std::path::PathBuf;

fn films(folder: &std::path::Path) -> Vec<Film> {
    let list: Value = std::fs::read(folder.join("library.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let film = |m: &Value| Film {
        title: text(&m["title"]),
        year: m["year"].as_i64().unwrap_or(0),
        minutes: m["runtime"].as_i64().unwrap_or(0) / 60,
        rating: m["rating"].as_f64().unwrap_or(0.0),
        certificate: text(&m["mpaa"]),
        genres: m["genre"].as_array().map(|g| g.iter().map(text).collect()).unwrap_or_default(),
        plot: text(&m["plot"]),
        file: text(&m["file"]),
    };
    list["movies"].as_array().map(|m| m.iter().map(film).collect()).unwrap_or_default()
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let mut args = std::env::args().skip(1);
    let addr = args.next().unwrap_or_else(|| "127.0.0.1:8097".into());
    let folder = args.next().map(PathBuf::from);
    let fake = FakeSilo::at(&addr, folder.as_deref().map(films).unwrap_or_default(), folder).await?;
    if args.next().as_deref() == Some("no-tv") {
        fake.tv_on(false);
    }
    println!("a made-up Silo on {}", fake.address());
    let mut seen = 0;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
        }
        let calls = fake.calls();
        for call in &calls[seen..] {
            println!("{call}");
            if call.contains("/auth/device/start") {
                let fake = fake.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
                    fake.approve();
                });
            }
        }
        seen = calls.len();
    }
}
