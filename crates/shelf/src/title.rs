//! A film, series, season or episode as every server's client hands it over, and how it looks on the wall and on Now
//! Playing.

use crate::browser::{self, Kind};
use crate::words::{certificate, count, dotted, length};
use r3cui_sdk::api::{LibraryItem, Scene};

pub type Card = browser::Card<Place>;
pub type Contents = browser::Contents<Place>;
pub type Open = browser::Open<Place>;

/// So many titles of a list the big picture over the first list goes through.
pub const SCENES: usize = 5;

/// A list of titles, or of lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Home,
    /// A list the server keeps for the user, such as what was started.
    List { id: String, name: String },
    Library { id: String, name: String, kind: Kind },
    Series { id: String, name: String },
    Season { series: String, id: String, name: String, number: i64 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum What {
    #[default]
    Film,
    Series,
    Season,
    Episode,
    /// Something else that plays, such as a home video or a song. `series` is what it is out of, or by whom.
    Other,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Title {
    /// What the server knows it by.
    pub id: String,
    pub what: What,
    pub name: String,
    pub year: i32,
    pub minutes: i64,
    /// Out of ten; 0 for none.
    pub rating: f32,
    pub certificate: String,
    pub genres: Vec<String>,
    pub plot: String,
    /// The upright picture: an episode's is its season's or series'.
    pub poster: String,
    /// A wide picture out of an episode.
    pub still: String,
    /// The wide picture of a film or series.
    pub backdrop: String,
    /// Of a season and an episode.
    pub series: String,
    pub series_id: String,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    /// Where it was left and how long it is, in seconds.
    pub position: f64,
    pub length: f64,
    pub watched: bool,
    /// Of a series and a season: its episodes, and those not watched yet.
    pub episodes: usize,
    pub unwatched: usize,
}

fn share(part: f64, whole: f64) -> f32 {
    if part > 0.0 && whole > 0.0 { (part / whole).clamp(0.0, 1.0) as f32 } else { 0.0 }
}

/// "Season 1 · Episode 4".
pub fn numbers(season: Option<i64>, episode: Option<i64>) -> String {
    let season = season.map(|s| if s == 0 { "Specials".to_string() } else { format!("Season {s}") });
    dotted(&[season.unwrap_or_default(), episode.map(|e| format!("Episode {e}")).unwrap_or_default()])
}

impl Title {
    fn year(&self) -> String {
        if self.year > 0 { self.year.to_string() } else { String::new() }
    }

    /// Its own length in seconds, or else what its running time comes to.
    pub fn seconds(&self) -> f64 {
        if self.length > 0.0 { self.length } else { self.minutes as f64 * 60.0 }
    }

    fn started(&self) -> f32 {
        if self.watched { 0.0 } else { share(self.position, self.seconds()) }
    }

    fn seen(&self) -> f32 {
        share(self.episodes.saturating_sub(self.unwatched) as f64, self.episodes as f64)
    }

    fn base(&self) -> LibraryItem {
        LibraryItem {
            title: self.name.clone(),
            rating: if self.rating > 0.0 { format!("{:.1}", self.rating) } else { String::new() },
            tail: certificate(&self.certificate),
            genre: self.genres.iter().take(3).cloned().collect::<Vec<_>>().join(" · "),
            plot: self.plot.clone(),
            poster: self.poster.clone(),
            ..Default::default()
        }
    }

    /// In a list: a film plays, a series opens, and an episode goes by its series' name and poster.
    pub fn card(&self) -> Card {
        let play = || Open::Play(self.id.clone());
        let (item, open) = match self.what {
            What::Film | What::Other => (LibraryItem { meta: dotted(&[self.year(), length(self.minutes)]), progress: self.started(), ..self.base() }, play()),
            What::Series => {
                let left = if self.unwatched > 0 && self.unwatched < self.episodes { format!("{} left", self.unwatched) } else { String::new() };
                (LibraryItem { meta: dotted(&[self.year(), left]), progress: self.seen(), ..self.base() }, Open::Place(Place::Series { id: self.id.clone(), name: self.name.clone() }))
            }
            What::Season => {
                let name = if self.name.is_empty() { numbers(self.season, None) } else { self.name.clone() };
                let episodes = if self.episodes > 0 { count(self.episodes, "episode", "episodes") } else { String::new() };
                let place = Place::Season { series: self.series_id.clone(), id: self.id.clone(), name: self.series.clone(), number: self.season.unwrap_or_default() };
                (LibraryItem { title: name, meta: episodes, progress: self.seen(), ..self.base() }, Open::Place(place))
            }
            What::Episode => {
                let show = if self.series.is_empty() { &self.name } else { &self.series };
                let poster = [&self.poster, &self.still].into_iter().find(|p| !p.is_empty()).cloned().unwrap_or_default();
                (LibraryItem { title: show.clone(), meta: numbers(self.season, self.episode), genre: self.name.clone(), poster, progress: self.started(), ..self.base() }, play())
            }
        };
        Card { item, open }
    }

    /// An episode in the list of its season: a picture from it, with its number and name.
    pub fn in_season(&self) -> Card {
        let title = self.episode.map_or_else(|| self.name.clone(), |n| format!("{n}. {}", self.name));
        let item = LibraryItem {
            title,
            meta: dotted(&[numbers(self.season, self.episode), length(self.minutes)]),
            poster: self.still.clone(),
            wide: true,
            progress: if self.watched { 1.0 } else { self.started() },
            genre: String::new(),
            ..self.base()
        };
        Card { item, open: Open::Play(self.id.clone()) }
    }

    fn which(&self) -> String {
        let (Some(season), Some(episode), What::Episode) = (self.season, self.episode, self.what) else { return self.name.clone() };
        dotted(&[if self.series.is_empty() { self.name.clone() } else { self.series.clone() }, format!("S{season} E{episode}")])
    }

    /// In a line: "Arrival (2016)", and an episode by its series, "Severance · S1 E2".
    pub fn line(&self) -> String {
        if self.what != What::Episode && self.year > 0 { format!("{} ({})", self.name, self.year) } else { self.which() }
    }

    /// With how much is left of a started one: "Arrival · 48 min left".
    pub fn line_left(&self) -> String {
        let left = self.seconds() - self.position;
        let started = self.position > 0.0 && left > 0.0 && !self.watched;
        dotted(&[self.which(), if started { format!("{} left", length((left / 60.0).ceil() as i64)) } else { String::new() }])
    }

    /// The two lines of Now Playing: an episode goes by its series, with its number and name under it.
    pub fn playing(&self) -> (String, String) {
        match (self.what, self.season, self.episode) {
            (What::Episode, Some(season), Some(episode)) if !self.series.is_empty() => (self.series.clone(), dotted(&[format!("S{season} E{episode}"), self.name.clone()])),
            (What::Episode, ..) if !self.series.is_empty() => (self.series.clone(), self.name.clone()),
            (What::Other, ..) if !self.series.is_empty() => (self.name.clone(), self.series.clone()),
            _ => (self.name.clone(), self.year()),
        }
    }

    /// The wide picture of it: for want of its own, a still.
    pub fn wide(&self) -> &str {
        if self.backdrop.is_empty() { &self.still } else { &self.backdrop }
    }
}

/// A list in the first one, as a card. Without a picture of its own it has its first title's, under its name.
pub fn tile(name: &str, meta: String, own: String, titles: &[Title], line: impl Fn(&Title) -> String, place: Place) -> Card {
    let wide = titles.iter().filter(|t| !t.wide().is_empty());
    let scenes: Vec<Scene> = wide.take(SCENES).map(|t| Scene { picture: t.wide().to_string(), line: line(t) }).collect();
    let named = own.is_empty();
    let first = || scenes.first().map(|s| s.picture.clone()).or_else(|| titles.first().map(|t| t.poster.clone()));
    let poster = if named { first().unwrap_or_default() } else { own };
    Card { item: LibraryItem { title: name.into(), meta, poster, wide: true, named, scenes, ..Default::default() }, open: Open::Place(place) }
}

/// A list of titles that is there as a whole.
pub fn whole(heading: &str, titles: &[Title]) -> Contents {
    let cards: Vec<Card> = titles.iter().map(Title::card).collect();
    Contents { heading: heading.to_uppercase(), count: count(cards.len(), "title", "titles"), total: cards.len(), cards, ..Default::default() }
}

/// The first list.
pub fn home(tiles: Vec<Card>) -> Contents {
    Contents { heading: "LIBRARY".into(), look: r3cui_sdk::api::Look::Cards, total: tiles.len(), cards: tiles, ..Default::default() }
}

/// The seasons of a series, on the first that is not watched to its end.
pub fn seasons(name: &str, seasons: &[Title]) -> Contents {
    let focus = seasons.iter().position(|s| s.season != Some(0) && s.unwatched > 0).unwrap_or(0);
    Contents { heading: name.to_uppercase(), count: count(seasons.len(), "season", "seasons"), total: seasons.len(), cards: seasons.iter().map(Title::card).collect(), focus, ..Default::default() }
}

/// The episodes of a season, on the first that is not watched.
pub fn season(name: &str, number: i64, episodes: &[Title]) -> Contents {
    let focus = episodes.iter().position(|e| !e.watched).unwrap_or(0);
    let count = dotted(&[numbers(Some(number), None), count(episodes.len(), "episode", "episodes")]);
    Contents { heading: name.to_uppercase(), count, total: episodes.len(), cards: episodes.iter().map(Title::in_season).collect(), focus, ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film() -> Title {
        Title { id: "m1".into(), name: "Arrival".into(), year: 2016, minutes: 116, rating: 7.94, certificate: "PG-13".into(), position: 696.0, length: 6960.0, poster: "p".into(), backdrop: "b".into(), ..Default::default() }
    }

    fn pilot() -> Title {
        Title { id: "e1".into(), what: What::Episode, name: "Pilot".into(), series: "Lost".into(), series_id: "s1".into(), season: Some(1), episode: Some(4), still: "still".into(), minutes: 42, ..Default::default() }
    }

    #[test]
    fn a_film_plays_and_a_series_opens() {
        let c = film().card();
        assert_eq!((c.item.meta.as_str(), c.item.rating.as_str(), c.item.tail.as_str(), c.item.progress), ("2016 · 1h 56m", "7.9", "PG-13", 0.1));
        assert_eq!(c.open, Open::Play("m1".into()));
        assert_eq!(Title { watched: true, ..film() }.card().item.progress, 0.0, "seen again from its start");
        let show = Title { id: "s1".into(), what: What::Series, name: "Severance".into(), year: 2022, episodes: 12, unwatched: 3, ..Default::default() };
        let c = show.card();
        assert_eq!((c.item.meta.as_str(), c.item.progress), ("2022 · 3 left", 0.75));
        assert_eq!(c.open, Open::Place(Place::Series { id: "s1".into(), name: "Severance".into() }));
        assert_eq!(Title { unwatched: 12, ..show }.card().item.meta, "2022", "one nobody began has nothing left to tell");
    }

    #[test]
    fn an_episode_goes_by_its_series_in_a_list_and_by_its_number_in_its_season() {
        let c = pilot().card();
        assert_eq!((c.item.title.as_str(), c.item.meta.as_str(), c.item.genre.as_str(), c.item.poster.as_str()), ("Lost", "Season 1 · Episode 4", "Pilot", "still"));
        let c = pilot().in_season();
        assert_eq!((c.item.title.as_str(), c.item.meta.as_str(), c.item.wide, c.open), ("4. Pilot", "Season 1 · Episode 4 · 42 min", true, Open::Play("e1".into())));
        let season = Title { id: "se".into(), what: What::Season, series: "Lost".into(), series_id: "s1".into(), season: Some(0), episodes: 1, ..Default::default() };
        assert_eq!((season.card().item.title.as_str(), season.card().item.meta.as_str()), ("Specials", "1 episode"));
    }

    #[test]
    fn a_title_in_a_line() {
        assert_eq!((film().line().as_str(), film().line_left().as_str()), ("Arrival (2016)", "Arrival · 1h 45m left"));
        assert_eq!((pilot().line().as_str(), pilot().line_left().as_str()), ("Lost · S1 E4", "Lost · S1 E4"));
        assert_eq!(film().playing(), ("Arrival".into(), "2016".into()));
        assert_eq!(pilot().playing(), ("Lost".into(), "S1 E4 · Pilot".into()));
        assert_eq!((film().wide(), pilot().wide()), ("b", "still"));
    }

    #[test]
    fn a_list_is_a_card_with_the_pictures_of_its_titles() {
        let place = Place::List { id: "x".into(), name: "Started".into() };
        let c = tile("Started", "2 titles".into(), String::new(), &[film(), pilot()], Title::line, place.clone());
        assert_eq!((c.item.poster.as_str(), c.item.named, c.item.scenes.len(), c.item.scenes[1].line.as_str()), ("b", true, 2, "Lost · S1 E4"));
        let own = tile("Films", String::new(), "own".into(), &[], Title::line, place);
        assert_eq!((own.item.poster.as_str(), own.item.named, own.item.scenes.len()), ("own", false, 0));
    }

    #[test]
    fn a_series_opens_where_the_user_is_in_it() {
        let of = |n: i64, unwatched| Title { what: What::Season, season: Some(n), episodes: 10, unwatched, ..Default::default() };
        assert_eq!(seasons("Lost", &[of(0, 3), of(1, 0), of(2, 4), of(3, 10)]).focus, 2);
        let e = |watched| Title { watched, ..pilot() };
        let s = season("Lost", 1, &[e(true), e(false), e(false)]);
        assert_eq!((s.focus, s.heading.as_str(), s.count.as_str()), (1, "LOST", "Season 1 · 3 episodes"));
    }
}
