//! A made-up Stremio account and add-on to try r3cui against: `fake-stremio <account's address> <add-on's address>
//! [folder]`. The folder has a `library.json` with films, and their pictures. Start r3cui with `R3CUI_STREMIO` set to the
//! first address and `R3CUI_CINEMETA` to the second one's `/manifest.json`. The code is approved after a while.

use serde_json::Value;
use std::time::{Duration, Instant};
use stremio::testing::{FakeStremio, Film};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (account, addon, folder) = (args.next().unwrap_or_else(|| "127.0.0.1:7001".into()), args.next().unwrap_or_else(|| "127.0.0.1:7002".into()), args.next());
    let films = match &folder {
        Some(folder) => {
            let library: Value = serde_json::from_str(&std::fs::read_to_string(format!("{folder}/library.json"))?)?;
            let text = |f: &Value, k: &str| f[k].as_str().unwrap_or_default().to_string();
            library["movies"].as_array().into_iter().flatten().map(|f| Film {
                title: text(f, "title"),
                year: f["year"].as_i64().unwrap_or(2020),
                minutes: f["minutes"].as_i64().unwrap_or(100),
                rating: f["rating"].as_f64().unwrap_or(0.0),
                genres: f["genres"].as_array().into_iter().flatten().filter_map(|g| g.as_str().map(str::to_string)).collect(),
                plot: text(f, "plot"),
                file: text(f, "file"),
                wide: text(f, "wide"),
            }).collect()
        }
        None => Vec::new(),
    };
    let fake = FakeStremio::at(&account, &addon, films, folder).await?;
    println!("a made-up Stremio: {:?}", fake.services());
    let since = Instant::now();
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        if since.elapsed() > Duration::from_secs(20) {
            fake.state().approved = true;
        }
    }
}
