//! A made-up Jellyfin or Emby to try r3cui against: `fake-jellyfin <address> <jellyfin|emby> [folder] [TV's address]
//! [film it plays, by its number]`.
//! The folder has a `library.json` with films, and their pictures. Sign in as "luke" with the password "secret"; a code
//! is approved after five seconds.

use jellyfin::api::Flavour;
use jellyfin::testing::{FakeJellyfin, Film};
use serde_json::Value;
use std::time::Duration;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let addr = args.next().unwrap_or_else(|| "127.0.0.1:8096".into());
    let flavour = if args.next().is_some_and(|f| f == "emby") { Flavour::Emby } else { Flavour::Jellyfin };
    let folder = args.next();
    let films = match &folder {
        Some(folder) => {
            let library: Value = serde_json::from_str(&std::fs::read_to_string(format!("{folder}/library.json"))?)?;
            let text = |f: &Value, k: &str| f[k].as_str().unwrap_or_default().to_string();
            let mut films: Vec<Film> = library["movies"].as_array().into_iter().flatten().map(|f| Film {
                title: text(f, "title"),
                year: f["year"].as_i64().unwrap_or(2020),
                minutes: f["minutes"].as_i64().unwrap_or(100),
                rating: f["rating"].as_f64().unwrap_or(0.0),
                certificate: text(f, "certificate"),
                genres: f["genres"].as_array().into_iter().flatten().filter_map(|g| g.as_str().map(str::to_string)).collect(),
                plot: text(f, "plot"),
                file: text(f, "file"),
                wide: text(f, "wide"),
            }).collect();
            films.sort_by_key(|f| f.title.to_lowercase());
            films
        }
        None => Vec::new(),
    };
    let fake = FakeJellyfin::at(&addr, flavour, films, folder).await?;
    if let Some(at) = args.next() {
        fake.tv("SHIELD", &at);
        if let Some(film) = args.next().and_then(|n| n.parse().ok()) {
            fake.plays("SHIELD", film, 1500.0);
        }
    }
    println!("a made-up {flavour:?} on {}", fake.address());
    let mut seen = 0;
    let mut asked_at = None;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
        if fake.asked().iter().any(|a| a.contains("QuickConnect/Initiate")) {
            let at = *asked_at.get_or_insert_with(std::time::Instant::now);
            fake.state().approved |= at.elapsed() > Duration::from_secs(5);
        }
        let told = fake.state().told.clone();
        told[seen..].iter().for_each(|t| println!("{t}"));
        seen = told.len();
    }
}
