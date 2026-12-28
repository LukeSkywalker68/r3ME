//! A made-up Plex to try r3cui against: `fake-plex <server's address> <plex.tv's address> [folder] [TV's address] [film it
//! plays, by its number] [who watches there]`. The folder has a `library.json` with films, and their pictures. Start r3cui
//! with `R3CUI_PLEX_TV` set to the second address. "Kids" and "Bob", with the PIN 4321, are in the account's Plex Home, and
//! a friend watches something else in another house, on a box at the same address there and of the same name.

use plex::testing::{FakePlex, Film};
use serde_json::Value;
use std::time::Duration;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (server, plex_tv, folder) = (args.next().unwrap_or_else(|| "127.0.0.1:32400".into()), args.next().unwrap_or_else(|| "127.0.0.1:32401".into()), args.next());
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
    let fake = FakePlex::at(&server, &plex_tv, films, folder).await?;
    if let Some(at) = args.next() {
        let (film, here) = (args.next(), args.next());
        fake.tv_of("cid", "SHIELD", &at, false);
        fake.plays_for("cid", "2", 700.0);
        match &here {
            Some(who) => fake.tv_of(who, "SHIELD", &at, true),
            None => fake.tv("SHIELD", &at, true),
        }
        if let Some(film) = film {
            fake.plays_for(here.as_deref().unwrap_or("ann"), &film, 2700.0);
        }
    }
    println!("a made-up Plex on {}, and plex.tv on {}", fake.address(), fake.plex_tv());
    let mut seen = 0;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
        if fake.asked_of_plex_tv().iter().filter(|a| a.contains("/pins/77")).count() > 2 {
            fake.state().approved = true;
        }
        let told = fake.state().told.clone();
        told[seen..].iter().for_each(|t| println!("{t}"));
        seen = told.len();
    }
}
