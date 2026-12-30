//! Silo's titles turned into what the wall shows, and what opening each one does.

use crate::browser::{Card, Open, Place};
use crate::labels::{certificate, dotted, length};
use crate::wire::{Episode, Item, LiveViewer, Season, UserData};
use r3cui_sdk::api::{LibraryItem, Media};

fn year(y: i32) -> String {
    if y > 0 { y.to_string() } else { String::new() }
}

fn share(part: f64, whole: f64) -> f32 {
    if part > 0.0 && whole > 0.0 { (part / whole).clamp(0.0, 1.0) as f32 } else { 0.0 }
}

fn seen(d: &UserData) -> f32 {
    share(d.watched_count as f64, (d.watched_count + d.unplayed_count) as f64)
}

fn left_off(d: &UserData) -> f32 {
    if d.played { 1.0 } else { share(d.position_seconds, d.duration_seconds) }
}

fn rating(it: &Item) -> String {
    [it.rating_imdb, it.rating_tmdb].into_iter().find(|r| *r > 0.0).map(|r| format!("{r:.1}")).unwrap_or_default()
}

/// The upright picture of a title: an episode's is its series'.
pub fn poster(it: &Item) -> &str {
    let own = if it.poster_is_episode_still || it.kind == "episode" { "" } else { it.poster_url.as_str() };
    [own, &it.series_poster_url, &it.season_poster_url, &it.poster_url].into_iter().find(|u| !u.is_empty()).unwrap_or_default()
}

/// The wide picture of a title: an episode's is its season's or series', and only for want of one a still from it.
pub fn backdrop(it: &Item) -> &str {
    let own = if it.backdrop_is_episode_still { "" } else { it.backdrop_url.as_str() };
    [own, &it.series_backdrop_url, &it.backdrop_url].into_iter().find(|u| !u.is_empty()).unwrap_or_default()
}

/// A title in a line: "Arrival (2016)", and an episode by its series, "Severance · S1 E2".
pub fn line(it: &Item) -> String {
    if it.kind == "episode" {
        return which(it);
    }
    if it.year > 0 { format!("{} ({})", it.title, it.year) } else { it.title.clone() }
}

/// A started title and how much is left of it: "Arrival · 48 min left".
pub fn line_left(it: &Item) -> String {
    let left = it.duration_seconds - it.position_seconds;
    let started = it.position_seconds > 0.0 && left > 0.0 && !it.user_state.played;
    dotted(&[which(it), if started { format!("{} left", length((left / 60.0).ceil() as i64)) } else { String::new() }])
}

fn which(it: &Item) -> String {
    let (Some(season), Some(episode), "episode") = (it.season_number, it.episode_number, it.kind.as_str()) else { return it.title.clone() };
    let show = if it.series_title.is_empty() { &it.title } else { &it.series_title };
    dotted(&[show.clone(), format!("S{season} E{episode}")])
}

/// A film, series or episode from one of Silo's lists; `None` for what a TV cannot be sent (books and the like).
pub fn card(it: &Item) -> Option<Card> {
    let play = if it.play_content_id.is_empty() { &it.content_id } else { &it.play_content_id };
    let base = LibraryItem {
        title: it.title.clone(),
        rating: rating(it),
        tail: certificate(&it.content_rating),
        genre: it.genres.iter().take(3).cloned().collect::<Vec<_>>().join(" · "),
        plot: it.overview.clone(),
        poster: poster(it).to_string(),
        ..Default::default()
    };
    let started = if it.user_state.played { 0.0 } else { share(it.position_seconds, it.duration_seconds) };
    Some(match it.kind.as_str() {
        "movie" => Card { item: LibraryItem { meta: dotted(&[year(it.year), length(it.runtime)]), progress: started, ..base }, open: Open::Play(play.clone()) },
        "series" => {
            let (seen, left) = (it.user_state.watched_count, it.user_state.unplayed_count);
            let unwatched = if seen > 0 && left > 0 { format!("{left} left") } else { String::new() };
            let item = LibraryItem { meta: dotted(&[year(it.year), unwatched]), progress: share(seen as f64, (seen + left) as f64), ..base };
            Card { item, open: Open::Place(Place::Series { id: it.content_id.clone(), title: it.title.clone() }) }
        }
        "episode" => {
            let show = if it.series_title.is_empty() { &it.title } else { &it.series_title };
            Card { item: LibraryItem { title: show.clone(), meta: numbers(it.season_number, it.episode_number), genre: it.title.clone(), progress: started, ..base }, open: Open::Play(play.clone()) }
        }
        _ => return None,
    })
}

/// A live channel as Now Playing: what is on, over the channel, or the channel alone where the guide has nothing.
pub fn live(v: &LiveViewer) -> Media {
    let channel = dotted(&[v.channel_number.clone(), v.channel_name.clone()]);
    let (title, subtitle) = match (v.program_title.as_str(), v.channel_number.as_str()) {
        ("", "") => (v.channel_name.clone(), String::new()),
        ("", number) => (v.channel_name.clone(), format!("Channel {number}")),
        (programme, _) => (programme.to_string(), channel),
    };
    Media { subtitle, paused: v.paused, poster: v.channel_logo_url.clone(), poster_is_logo: !v.channel_logo_url.is_empty(), ..Media::titled(title) }
}

/// "Season 1 · Episode 4".
pub fn numbers(season: Option<i64>, episode: Option<i64>) -> String {
    let season = season.map(|s| if s == 0 { "Specials".to_string() } else { format!("Season {s}") });
    dotted(&[season.unwrap_or_default(), episode.map(|e| format!("Episode {e}")).unwrap_or_default()])
}

pub fn season(series: &str, show: &str, s: &Season) -> Card {
    let title = if s.title.is_empty() { numbers(Some(s.season_number), None) } else { s.title.clone() };
    let episodes = crate::labels::count(s.episode_count.max(0) as usize, "episode", "episodes");
    Card {
        item: LibraryItem { title, meta: episodes, plot: s.overview.clone(), poster: s.poster_url.clone(), progress: seen(&s.user_data), ..Default::default() },
        open: Open::Place(Place::Season { series: series.into(), title: show.into(), number: s.season_number }),
    }
}

pub fn episode(e: &Episode) -> Card {
    Card {
        item: LibraryItem {
            title: format!("{}. {}", e.episode_number, e.title),
            meta: dotted(&[numbers(Some(e.season_number), Some(e.episode_number)), length(e.runtime)]),
            plot: e.overview.clone(),
            poster: e.still_url.clone(),
            wide: true,
            progress: left_off(&e.user_data),
            ..Default::default()
        },
        open: Open::Play(e.content_id.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::UserState;

    #[test]
    fn a_film_plays_and_a_series_opens() {
        let film = Item { content_id: "m1".into(), kind: "movie".into(), title: "Arrival".into(), year: 2016, runtime: 116, rating_imdb: 7.9, content_rating: "PG-13".into(), position_seconds: 696.0, duration_seconds: 6960.0, ..Default::default() };
        let c = card(&film).unwrap();
        assert_eq!((c.item.meta.as_str(), c.item.rating.as_str(), c.item.tail.as_str(), c.item.progress), ("2016 · 1h 56m", "7.9", "PG-13", 0.1));
        assert_eq!(c.open, Open::Play("m1".into()));
        let show = Item { content_id: "s1".into(), kind: "series".into(), title: "Severance".into(), year: 2022, user_state: UserState { watched_count: 9, unplayed_count: 3, ..Default::default() }, ..Default::default() };
        let c = card(&show).unwrap();
        assert_eq!((c.item.meta.as_str(), c.item.progress), ("2022 · 3 left", 0.75));
        assert!(matches!(c.open, Open::Place(Place::Series { .. })));
        assert!(card(&Item { kind: "ebook".into(), ..Default::default() }).is_none());
    }

    #[test]
    fn an_episode_goes_by_its_series_name_and_poster() {
        let it = Item {
            kind: "episode".into(),
            title: "Pilot".into(),
            series_title: "Lost".into(),
            season_number: Some(1),
            episode_number: Some(1),
            poster_url: "still".into(),
            poster_is_episode_still: true,
            series_poster_url: "poster".into(),
            ..Default::default()
        };
        let c = card(&it).unwrap();
        assert_eq!((c.item.title.as_str(), c.item.meta.as_str(), c.item.genre.as_str(), c.item.poster.as_str()), ("Lost", "Season 1 · Episode 1", "Pilot", "poster"));
        assert_eq!(poster(&Item { series_poster_url: String::new(), ..it }), "still", "better than nothing");
    }

    #[test]
    fn the_big_picture_is_the_titles_own_rather_than_a_still() {
        let film = Item { kind: "movie".into(), title: "Arrival".into(), year: 2016, backdrop_url: "wide".into(), ..Default::default() };
        assert_eq!((backdrop(&film), line(&film).as_str(), line_left(&film).as_str()), ("wide", "Arrival (2016)", "Arrival"));
        let started = Item { position_seconds: 4100.0, duration_seconds: 6960.0, ..film };
        assert_eq!(line_left(&started), "Arrival · 48 min left");
        let episode = Item { kind: "episode".into(), title: "Pilot".into(), series_title: "Lost".into(), season_number: Some(1), episode_number: Some(4), backdrop_url: "still".into(), backdrop_is_episode_still: true, series_backdrop_url: "series".into(), ..Default::default() };
        assert_eq!((backdrop(&episode), line(&episode).as_str(), line_left(&episode).as_str()), ("series", "Lost · S1 E4", "Lost · S1 E4"), "one that is up next has nothing left to tell");
        assert_eq!(backdrop(&Item { series_backdrop_url: String::new(), ..episode.clone() }), "still", "better than nothing");
        assert_eq!(backdrop(&Item { backdrop_url: "season".into(), backdrop_is_episode_still: false, ..episode }), "season");
    }
}
