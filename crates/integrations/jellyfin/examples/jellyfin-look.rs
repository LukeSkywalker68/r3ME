//! Looks at a real server: `jellyfin-look <address> <jellyfin|emby> <user> [password]`. Prints its first list, the first
//! titles of each library, where its letters start, and what plays. It changes nothing there.

use jellyfin::api::{Account, Api, Flavour, Login};
use jellyfin::driver::{EMBY, JELLYFIN};
use jellyfin::server::Library;
use shelf::browser::Open;
use shelf::server::Server;
use shelf::title::Place;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (address, flavour, name) = (args.next().ok_or("an address")?, args.next().ok_or("jellyfin or emby")?, args.next().ok_or("a user")?);
    let (flavour, spec) = if flavour == "emby" { (Flavour::Emby, &EMBY) } else { (Flavour::Jellyfin, &JELLYFIN) };
    let account = Account { name, password: args.next().unwrap_or_default() };
    let server = Library::new(spec, Api::new(flavour, shelf::http::base_url(&address), shelf::http::uuid(), Some(account), Login::default(), None));
    server.connect().await?;
    let home = server.home().await?;
    for card in &home.cards {
        println!("\n{} | {} | own picture: {} | {:?}", card.item.title, card.item.meta, !card.item.named, card.item.scenes.iter().map(|s| s.line.as_str()).collect::<Vec<_>>());
        let Open::Place(place) = &card.open else { continue };
        let (place, list) = server.open(place.clone()).await?;
        println!("  {} | {} | {} of {}", list.heading, list.count, list.cards.len(), list.total);
        for c in list.cards.iter().take(4) {
            println!("    {} | {} | {} | {} | {}", c.item.title, c.item.meta, c.item.rating, c.item.tail, c.item.poster);
        }
        if matches!(place, Place::Library { .. }) {
            println!("  letters: {:?}", server.letters(&place).await?.iter().map(|r| format!("{}{}", r.letter, r.position)).collect::<Vec<_>>());
            if let Some(Open::Place(series)) = list.cards.first().map(|c| c.open.clone()) {
                let (_, seasons) = server.open(series).await?;
                println!("  first series: {} | {} | {:?}", seasons.heading, seasons.count, seasons.cards.iter().take(3).map(|c| (&c.item.title, &c.item.meta)).collect::<Vec<_>>());
            }
        }
        if let Some(Open::Play(id)) = list.cards.first().map(|c| c.open.clone()) {
            let t = server.title(&id).await?;
            println!("  first title: {:?} {} s, left at {} s, wide: {}", t.playing(), t.length, t.position, t.backdrop);
        }
    }
    println!("\nplayers:");
    for p in server.players().await? {
        println!("  {} | tv {} | starts {} | {:?}", p.name, p.is_tv, p.starts, p.playing.map(|p| (p.title.playing(), p.position, p.paused)));
    }
    Ok(())
}
