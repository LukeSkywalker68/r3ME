//! Silo's lists, read as the wall wants them.

use crate::api::{escape, Api, Result};
use crate::browser::{scope, Card, Contents, Kind, Open, Place, Want, PAGE};
use crate::entry;
use crate::labels;
use crate::wire::{Episode, HomeLayout, Item, Letters, Page, Season, UserLibrary};
use r3cui_sdk::api::{LibraryItem, Look, Scene};
use tokio::task::JoinSet;

/// The widths the pictures are drawn at, so the server sends its nearest size up.
const WALL_POSTER: &str = "136";
const WALL_STILL: &str = "272";
const STAGE_POSTER: &str = "480";
const STAGE_BACKDROP: &str = "300";
/// The big picture over the first list is 372 high, and only its sides are cut.
const BIG_PICTURE: &str = "661";
/// So many titles of a list the big picture goes through, the newest first.
const SCENES: usize = 5;
const NEWEST: &str = "5";
const _: () = assert!(SCENES == 5);
const PAGE_LIMIT: &str = "60";
const _: () = assert!(PAGE == 60);
const CONTINUE: &str = "continue_watching";
/// A watchlist longer than this many pages is shown from its beginning.
const WATCHLIST_PAGES: usize = 20;

/// The first list: what was started, the libraries, and the watchlist.
pub async fn home(api: &Api) -> Result<Contents> {
    let libraries: Page<UserLibrary> = api.get("/user/libraries", &[]).await?;
    let libraries: Vec<(UserLibrary, Kind)> = libraries.items.into_iter().filter_map(|l| Kind::of(&l.kind).map(|k| (l, k))).collect();
    let mut tiles = JoinSet::new();
    for (i, (library, kind)) in libraries.into_iter().enumerate() {
        let api = api.clone();
        tiles.spawn(async move { (i + 1, Some(library_tile(&api, library, kind).await)) });
    }
    tiles.spawn({
        let api = api.clone();
        async move { (0, continue_tile(&api).await.unwrap_or_default()) }
    });
    tiles.spawn({
        let api = api.clone();
        async move { (usize::MAX, watchlist_tile(&api).await.unwrap_or_default()) }
    });
    let mut found: Vec<(usize, Card)> = Vec::new();
    while let Some(tile) = tiles.join_next().await {
        if let Ok((i, Some(card))) = tile {
            found.push((i, card));
        }
    }
    found.sort_by_key(|(i, _)| *i);
    let cards: Vec<Card> = found.into_iter().map(|(_, c)| c).collect();
    Ok(Contents { heading: "LIBRARY".into(), look: Look::Cards, total: cards.len(), cards, ..Default::default() })
}

/// A library as a tile: its own picture, or else one of its newest titles'.
async fn library_tile(api: &Api, l: UserLibrary, kind: Kind) -> Card {
    let query = [("library_id", l.id.as_str()), ("type", scope(kind)), ("sort", "-added_at"), ("limit", NEWEST), ("poster_width", WALL_POSTER), ("backdrop_width", BIG_PICTURE)];
    let newest: Page<Item> = api.get("/catalog", &query).await.map_err(|e| tracing::debug!("silo library {}: {e}", l.name)).unwrap_or_default();
    let meta = if newest.total > 0 { kind.count(newest.total) } else { String::new() };
    let name = l.name.clone();
    tile(api, name, meta, api.link(&l.poster_url), &newest.items, |i| format!("New: {}", entry::line(i)), Place::Library { id: l.id, name: l.name, kind })
}

async fn continue_tile(api: &Api) -> Result<Option<Card>> {
    let layout: HomeLayout = api.get("/home/layout", &[]).await?;
    let Some(section) = layout.sections.into_iter().find(|s| s.section_type == CONTINUE) else { return Ok(None) };
    let started = continue_watching(api, &section.id).await?;
    Ok(list_tile(api, "Continue watching", &started, entry::line_left, Place::Continue { section: section.id }))
}

async fn watchlist_tile(api: &Api) -> Result<Option<Card>> {
    Ok(list_tile(api, "Watchlist", &watchlist(api).await?, entry::line, Place::Watchlist))
}

/// A list of titles as a tile; an empty one has none.
fn list_tile(api: &Api, name: &str, titles: &[Item], line: fn(&Item) -> String, place: Place) -> Option<Card> {
    (!titles.is_empty()).then(|| tile(api, name.into(), labels::count(titles.len(), "title", "titles"), String::new(), titles, line, place))
}

/// A list as a tile. Without a picture of its own it has its first title's, under its name.
fn tile(api: &Api, name: String, meta: String, own: String, titles: &[Item], line: impl Fn(&Item) -> String, place: Place) -> Card {
    let wide = titles.iter().filter(|i| !entry::backdrop(i).is_empty());
    let scenes: Vec<Scene> = wide.take(SCENES).map(|i| Scene { picture: api.link(entry::backdrop(i)), line: line(i) }).collect();
    let named = own.is_empty();
    let first = || scenes.first().map(|s| s.picture.clone()).or_else(|| titles.first().map(|i| api.link(entry::poster(i))));
    let poster = if named { first().unwrap_or_default() } else { own };
    Card { item: LibraryItem { title: name, meta, poster, wide: true, named, scenes, ..Default::default() }, open: Open::Place(place) }
}

/// The titles a TV can be sent, out of a list with others among them.
fn playable(items: Vec<Item>) -> impl Iterator<Item = Item> {
    items.into_iter().filter(|i| entry::card(i).is_some())
}

async fn continue_watching(api: &Api, section: &str) -> Result<Vec<Item>> {
    // Only a server that says how many it gives takes a wish; an older one refuses the request for it.
    let limit = api.abilities().row_limit.map(|most| most.min(PAGE as u32).to_string());
    let mut query = vec![("poster_width", WALL_POSTER), ("backdrop_width", BIG_PICTURE)];
    query.extend(limit.as_deref().map(|l| ("item_limit", l)));
    let page: Page<Item> = api.get(&format!("/home/sections/{}/items", escape(section)), &query).await?;
    Ok(playable(page.items).collect())
}

/// The whole watchlist, a page at a time.
async fn watchlist(api: &Api) -> Result<Vec<Item>> {
    let (mut all, mut cursor) = (Vec::new(), String::new());
    for _ in 0..WATCHLIST_PAGES {
        let mut query = vec![("source", "watchlist"), ("limit", PAGE_LIMIT), ("poster_width", WALL_POSTER), ("backdrop_width", BIG_PICTURE)];
        if !cursor.is_empty() {
            query.push(("cursor", &cursor));
        }
        let page: Page<Item> = api.get("/catalog", &query).await?;
        all.extend(playable(page.items));
        if !page.page.has_more || page.page.next_cursor.is_empty() || page.page.next_cursor == cursor {
            break;
        }
        cursor = page.page.next_cursor;
    }
    Ok(all)
}

fn linked(api: &Api, mut card: Card) -> Card {
    card.item.poster = api.link(&card.item.poster);
    card
}

fn cards(api: &Api, items: &[Item]) -> Vec<Card> {
    items.iter().filter_map(entry::card).map(|c| linked(api, c)).collect()
}

/// Opens a list. A series with one season is that season at once, so the place opened may be another one.
pub async fn open(api: &Api, place: Place) -> Result<(Place, Contents)> {
    let contents = match &place {
        Place::Home => home(api).await?,
        Place::Continue { section } => whole("CONTINUE WATCHING", cards(api, &continue_watching(api, section).await?)),
        Place::Watchlist => whole("WATCHLIST", cards(api, &watchlist(api).await?)),
        Place::Library { id, name, kind } => library(api, id, name, *kind).await?,
        Place::Series { id, title } => {
            let seasons: Page<Season> = api.get(&format!("/catalog/series/{}/seasons", escape(id)), &[("poster_width", WALL_POSTER)]).await?;
            if let [only] = seasons.items.as_slice() {
                let place = Place::Season { series: id.clone(), title: title.clone(), number: only.season_number };
                return Ok((place.clone(), season(api, id, title, only.season_number).await?));
            }
            let focus = seasons.items.iter().position(|s| s.season_number > 0 && s.user_data.unplayed_count > 0).unwrap_or(0);
            let cards = seasons.items.iter().map(|s| linked(api, entry::season(id, title, s))).collect::<Vec<_>>();
            Contents { heading: title.to_uppercase(), count: labels::count(cards.len(), "season", "seasons"), total: cards.len(), cards, focus, ..Default::default() }
        }
        Place::Season { series, title, number } => season(api, series, title, *number).await?,
    };
    Ok((place, contents))
}

fn whole(heading: &str, cards: Vec<Card>) -> Contents {
    Contents { heading: heading.into(), count: labels::count(cards.len(), "title", "titles"), total: cards.len(), cards, ..Default::default() }
}

fn library_query(id: &str, kind: Kind) -> Vec<(&'static str, &str)> {
    vec![("library_id", id), ("type", scope(kind)), ("sort", "title"), ("limit", PAGE_LIMIT), ("poster_width", WALL_POSTER)]
}

async fn library(api: &Api, id: &str, name: &str, kind: Kind) -> Result<Contents> {
    let letters = serde_json::json!({ "library_id": id, "type": scope(kind) });
    let query = library_query(id, kind);
    let letters = async {
        match api.abilities().letters {
            true => api.post::<Letters>("/catalog/letters", &letters, crate::api::TIMEOUT).await.map_err(|e| tracing::debug!("silo letters of {name}: {e}")).unwrap_or_default(),
            // Without the letters the channel keys move by rows instead.
            false => Letters::default(),
        }
    };
    let (page, letters) = tokio::join!(api.get::<Page<Item>>("/catalog", &query), letters);
    let page = page?;
    let total = page.total.max(letters.total);
    Ok(Contents { heading: name.to_uppercase(), count: kind.count(total), total, cards: in_place(api, &page.items), runs: letters.runs, cursor: page.window_cursor, ..Default::default() })
}

/// A part of a library: every title keeps its place, so one that cannot be opened stays as a blank.
fn in_place(api: &Api, items: &[Item]) -> Vec<Card> {
    items.iter().map(|i| entry::card(i).map(|c| linked(api, c)).unwrap_or_default()).collect()
}

/// More of a list, for what `Browser::wants`.
pub async fn part(api: &Api, want: &Want) -> Result<Vec<Card>> {
    let Place::Library { id, kind, .. } = &want.place else {
        let (_, contents) = open(api, want.place.clone()).await?;
        return Ok(contents.cards.into_iter().skip(want.offset).take(PAGE).collect());
    };
    let offset = want.offset.to_string();
    let mut query = library_query(id, *kind);
    query.push(("seek", &offset));
    if !want.cursor.is_empty() {
        query.push(("cursor", &want.cursor));
    }
    let page: Page<Item> = api.get("/catalog", &query).await?;
    Ok(in_place(api, &page.items))
}

async fn episodes(api: &Api, series: &str, number: i64) -> Result<Vec<Episode>> {
    let path = format!("/catalog/series/{}/seasons/{number}/episodes", escape(series));
    let page: Page<Episode> = api.get(&path, &[("still_width", WALL_STILL)]).await?;
    Ok(page.items)
}

async fn season(api: &Api, series: &str, title: &str, number: i64) -> Result<Contents> {
    let episodes = episodes(api, series, number).await?;
    let focus = episodes.iter().position(|e| !e.user_data.played).unwrap_or(0);
    let cards: Vec<Card> = episodes.iter().map(|e| linked(api, entry::episode(e))).collect();
    let count = labels::dotted(&[entry::numbers(Some(number), None), labels::count(cards.len(), "episode", "episodes")]);
    Ok(Contents { heading: title.to_uppercase(), count, total: cards.len(), cards, focus, ..Default::default() })
}

/// A title's own page: what Now Playing shows of it, where it was left, and its files.
pub async fn details(api: &Api, id: &str) -> Result<Item> {
    let mut item: Item = api.get(&format!("/catalog/items/{}", escape(id)), &[("poster_width", STAGE_POSTER), ("backdrop_width", STAGE_BACKDROP)]).await?;
    for url in [&mut item.poster_url, &mut item.season_poster_url, &mut item.series_poster_url, &mut item.backdrop_url, &mut item.series_backdrop_url] {
        *url = api.link(url);
    }
    // An episode's page may leave its series' pictures to the series.
    if item.kind == "episode" && item.series_poster_url.is_empty() && !item.series_id.is_empty() {
        let series: Result<Item> = api.get(&format!("/catalog/items/{}", escape(&item.series_id)), &[("poster_width", STAGE_POSTER), ("backdrop_width", STAGE_BACKDROP)]).await;
        if let Ok(series) = series {
            (item.series_poster_url, item.series_backdrop_url) = (api.link(&series.poster_url), api.link(&series.backdrop_url));
        }
    }
    Ok(item)
}

/// The episode after `item`, in its season or the next.
pub async fn next_episode(api: &Api, item: &Item) -> Result<Option<String>> {
    let (Some(season), Some(number), false) = (item.season_number, item.episode_number, item.series_id.is_empty()) else { return Ok(None) };
    let after = episodes(api, &item.series_id, season).await?.into_iter().find(|e| e.episode_number > number);
    if after.is_some() || season == 0 {
        return Ok(after.map(|e| e.content_id));
    }
    let seasons: Page<Season> = api.get(&format!("/catalog/series/{}/seasons", escape(&item.series_id)), &[("include_artwork", "false")]).await?;
    match seasons.items.iter().map(|s| s.season_number).filter(|n| *n > season).min() {
        Some(next) => Ok(episodes(api, &item.series_id, next).await?.into_iter().next().map(|e| e.content_id)),
        None => Ok(None),
    }
}
