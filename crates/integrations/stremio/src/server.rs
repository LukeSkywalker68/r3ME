//! Stremio and Nuvio as the driver of any media server wants them. There is no server: the lists are the add-ons', what
//! was started is the Stremio account's, and what plays is heard from the TV's box.

use crate::account::Account;
use crate::addons::{describe, Addon};
use crate::driver::NUVIO;
use crate::playing::best;
use crate::wire::{larger, Catalog, Key, LibraryItem, Meta};
use r3cui_sdk::api::{LinkBox, Links, Media, Showing, Spec};
use r3cui_sdk::run::is_over;
use shelf::browser::Kind;
use shelf::http::{escape, with_query, Error, Http, Result};
use shelf::said::Said;
use shelf::server::{Link, Opens, Player, Playing, Server, Where};
use shelf::title::{home, season, seasons, tile, whole, Card, Contents, Place, Title, What};
use shelf::words::count;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, SystemTime};
use tokio::task::JoinSet;

/// The lists of a Stremio account.
const CONTINUE: &str = "continue";
const LIBRARY: &str = "library";
/// So many of the add-ons' lists stand in the first one.
const LISTS: usize = 12;
/// The first titles of a list are read again after this long: it changes from day to day.
const LIST_OLD: Duration = Duration::from_secs(3600);
/// How long after it was sent to the TV a title is still taken for the one that plays there.
const SENT_FOR: Duration = Duration::from_secs(8 * 3600);

pub struct Apps {
    spec: &'static Spec,
    http: Http,
    account: Option<Account>,
    /// The addresses of more add-ons, out of the setup.
    manifests: Vec<String>,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    addons: RwLock<Arc<Vec<Addon>>>,
    library: RwLock<Arc<Vec<LibraryItem>>>,
    /// The first titles of each list, by its place among the add-ons'.
    first: Mutex<BTreeMap<String, (SystemTime, Vec<Title>)>>,
    links: Mutex<Option<Arc<dyn Links>>>,
    /// The boxes that are looked at, by their ids.
    looks: Mutex<BTreeMap<String, Showing>>,
    /// The title last sent to the TV from here.
    sent: Mutex<Option<(Title, SystemTime)>>,
    /// What a box said last, and which title that was.
    known: Mutex<Option<(Said, Title)>>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

fn get<T>(of: &RwLock<Arc<T>>) -> Arc<T> {
    of.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set<T>(of: &RwLock<Arc<T>>, to: T) {
    *of.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(to);
}

fn kind_of(catalog: &Catalog) -> Kind {
    match catalog.kind.as_str() {
        "movie" => Kind::Films,
        "series" => Kind::Series,
        _ => Kind::Mixed,
    }
}

/// "Popular movies": an add-on names its lists for one kind of title at a time.
fn name_of(addon: &Addon, catalog: &Catalog) -> String {
    let name = if catalog.name.is_empty() { &addon.manifest.name } else { &catalog.name };
    let (one, all) = match catalog.kind.as_str() {
        "movie" => ("movie", "movies"),
        "series" => ("show", "shows"),
        "channel" => ("channel", "channels"),
        other => (other, other),
    };
    let lower = name.to_lowercase();
    if lower.contains(one) || lower.contains(&catalog.kind) { name.clone() } else { format!("{name} {all}") }
}

impl Apps {
    pub fn new(spec: &'static Spec, account: Option<Account>, manifests: Vec<String>) -> Self {
        Self { spec, http: Http::default(), account, manifests, state: Arc::default() }
    }

    fn again(&self) -> Self {
        Self { spec: self.spec, http: self.http.clone(), account: self.account.clone(), manifests: self.manifests.clone(), state: self.state.clone() }
    }

    fn addons(&self) -> Arc<Vec<Addon>> {
        get(&self.state.addons)
    }

    async fn read_library(&self) -> Result<Arc<Vec<LibraryItem>>> {
        if let Some(account) = &self.account {
            set(&self.state.library, account.library(&self.http).await?);
        }
        Ok(get(&self.state.library))
    }

    async fn list(&self, id: &str) -> Result<Vec<Title>> {
        let library = self.read_library().await?;
        Ok(match id {
            CONTINUE => library.iter().filter(|i| i.was_started()).map(LibraryItem::started).collect(),
            _ => library.iter().filter(|i| i.is_kept()).map(LibraryItem::title).collect(),
        })
    }

    /// A list of an add-on, by its place among them.
    fn catalog(&self, id: &str) -> Result<(Addon, Catalog)> {
        let gone = || Error::Refused { status: 404, said: "This list is gone".into() };
        let (addon, catalog) = id.split_once('/').and_then(|(a, c)| Some((a.parse::<usize>().ok()?, c.parse::<usize>().ok()?))).ok_or_else(gone)?;
        let addons = self.addons();
        let addon = addons.get(addon).ok_or_else(gone)?;
        Ok((addon.clone(), addon.manifest.catalogs.get(catalog).ok_or_else(gone)?.clone()))
    }

    async fn catalog_tile(&self, id: String, name: String) -> Option<Card> {
        let kept = lock(&self.state.first).get(&id).filter(|(at, _)| !is_over(*at, LIST_OLD)).map(|(_, titles)| titles.clone());
        let (addon, catalog) = self.catalog(&id).ok()?;
        let titles = match kept {
            Some(titles) => titles,
            None => {
                let found = addon.first(&self.http, &catalog).await.map_err(|e| tracing::debug!("{}, {name}: {e}", addon.manifest.name)).ok()?;
                let titles: Vec<Title> = found.iter().take(shelf::title::SCENES).map(Meta::title).collect();
                lock(&self.state.first).insert(id.clone(), (SystemTime::now(), titles.clone()));
                titles
            }
        };
        (!titles.is_empty()).then(|| tile(&name, addon.manifest.name.clone(), String::new(), &titles, Title::line, Place::Library { id, name: name.clone(), kind: kind_of(&catalog) }))
    }

    async fn list_tile(&self, id: &str, name: &str, line: fn(&Title) -> String) -> Option<Card> {
        let titles = self.list(id).await.map_err(|e| tracing::debug!("{} {name}: {e}", self.spec.id)).ok()?;
        (!titles.is_empty()).then(|| tile(name, count(titles.len(), "title", "titles"), String::new(), &titles, line, Place::List { id: id.into(), name: name.into() }))
    }

    async fn describe(&self, key: &Key) -> Result<Meta> {
        let found = describe(&self.http, &self.addons(), &key.kind, &key.id).await;
        found.ok_or(Error::Refused { status: 404, said: "No add-on knows this title".into() })
    }

    /// With where the account has it left.
    fn left(&self, title: Title) -> Title {
        let started = get(&self.state.library).iter().filter(|i| i.was_started()).map(LibraryItem::started).find(|t| t.id == title.id);
        started.map_or(title.clone(), |s| Title { position: s.position, length: s.length, ..title })
    }

    /// The season and episode of a series the account was last in.
    fn last_in(&self, key: &Key) -> Option<(i64, i64)> {
        let library = get(&self.state.library);
        library.iter().find(|i| i.id == key.id).and_then(|i| crate::wire::numbers(&i.state.video))
    }

    /// Which title it is that a box says plays.
    async fn identify(&self, said: Said, is_named: bool) -> Title {
        let sent = lock(&self.state.sent).clone().filter(|(title, at)| !is_over(*at, SENT_FOR) && (!is_named || said.is(title)));
        if let Some((title, _)) = sent {
            return title;
        }
        let known = lock(&self.state.known).clone().filter(|(before, _)| *before == said);
        if let Some((_, title)) = known {
            return title;
        }
        let started = self.read_library().await.unwrap_or_default();
        let started = started.iter().filter(|i| i.was_started()).map(LibraryItem::started).find(|t| !is_named || said.is(t));
        let title = match started {
            Some(t) => self.title(&t.id).await.unwrap_or(t),
            None if is_named => self.search(&said).await.unwrap_or_else(|| said.plain()),
            None => said.plain(),
        };
        *lock(&self.state.known) = Some((said, title.clone()));
        title
    }

    async fn search(&self, said: &Said) -> Option<Title> {
        let numbers = said.numbers();
        let kinds = if numbers.is_some() { ["series", "movie"] } else { ["movie", "series"] };
        let mut found = Vec::new();
        for kind in kinds {
            for addon in self.addons().iter().filter(|a| a.manifest.resources.iter().any(|r| matches!(r, crate::wire::Resource::Name(n) if n == "meta"))) {
                let Some(catalog) = addon.manifest.catalogs.iter().find(|c| c.kind == kind && c.takes("search")) else { continue };
                found.extend(addon.search(&self.http, catalog, &said.words()).await.unwrap_or_default());
                break;
            }
            if let Some(meta) = best(said, &found) {
                let title = meta.title();
                let Some((season, episode)) = numbers.filter(|_| title.what == What::Series) else { return Some(title) };
                let whole = self.describe(&Key::read(&title.id)?).await.ok()?;
                let here = whole.episodes().into_iter().find(|e| (e.season, e.episode) == (Some(season), Some(episode)));
                return Some(here.unwrap_or(title));
            }
        }
        None
    }

    async fn playing(&self, on: &LinkBox, media: Media) -> Playing {
        let app = self.links().and_then(|l| l.front(&on.id)).map(|a| a.name).unwrap_or_default();
        // An app that does not say what it plays goes by its own name.
        let is_named = media.title != app;
        let title = self.identify(Said::from(&media), is_named).await;
        let length = if media.total.is_zero() { title.seconds() } else { media.total.as_secs_f64() };
        let poster = if title.poster.is_empty() { media.poster } else { title.poster.clone() };
        let position = media.position.as_secs_f64();
        Playing { at: media.measured_at, length, ..Playing::new(Title { poster: larger(poster), ..title }, media.paused, position) }
    }

    fn links(&self) -> Option<Arc<dyn Links>> {
        lock(&self.state.links).clone()
    }

    /// What a box shows, while it has the app in front.
    fn look(&self, links: &Arc<dyn Links>, id: &str) -> Option<Option<Media>> {
        let is_here = links.front(id).is_some_and(|app| self.spec.speaks_for(&app.id));
        let mut looks = lock(&self.state.looks);
        // One whose driver has ended is looked at anew.
        if !is_here || looks.get(id).is_some_and(|l| l.stage.has_changed().is_err()) {
            looks.remove(id);
        }
        if !is_here {
            return None;
        }
        if !looks.contains_key(id) {
            looks.insert(id.into(), links.look(id)?);
        }
        looks.get(id).map(|l| l.stage.borrow().media.clone())
    }
}

impl Server for Apps {
    const PACE: Duration = Duration::from_secs(1);
    /// The box is asked anew what plays, over a connection that has to be made first.
    const WAKES_WITHIN: Duration = Duration::from_secs(6);

    fn spec(&self) -> &'static Spec {
        self.spec
    }

    async fn connect(&self) -> Result<()> {
        let mut addons = match &self.account {
            Some(account) => account.addons(&self.http).await?,
            None => Vec::new(),
        };
        let mut asked = JoinSet::new();
        for (i, manifest) in self.manifests.iter().cloned().enumerate() {
            let http = self.http.clone();
            asked.spawn(async move { (i, Addon::fetch(&http, &manifest).await) });
        }
        let mut found = asked.join_all().await;
        found.sort_by_key(|(i, _)| *i);
        let mut failed = None;
        for (i, addon) in found {
            match addon {
                Ok(addon) if addons.iter().all(|known| known.base != addon.base) => addons.push(addon),
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("{}: add-on {}: {e}", self.spec.id, i + 1);
                    failed = Some(e);
                }
            }
        }
        if let Some(e) = failed.filter(|_| addons.is_empty()) {
            return Err(e);
        }
        tracing::info!("{}: {} add-ons", self.spec.id, addons.len());
        set(&self.state.addons, addons);
        Ok(())
    }

    async fn home(&self) -> Result<Contents> {
        let mut tiles = JoinSet::new();
        if self.account.is_some() {
            self.read_library().await?;
            for (at, id, name, line) in [(0, CONTINUE, "Continue watching", Title::line_left as fn(&Title) -> String), (1, LIBRARY, "Library", Title::line)] {
                let this = self.again();
                tiles.spawn(async move { (at, this.list_tile(id, name, line).await) });
            }
        }
        let addons = self.addons();
        let lists = addons.iter().enumerate().flat_map(|(a, addon)| addon.manifest.catalogs.iter().enumerate().filter(|(_, c)| c.is_plain()).map(move |(c, catalog)| (format!("{a}/{c}"), name_of(addon, catalog))));
        for (i, (id, name)) in lists.take(LISTS).enumerate() {
            let this = self.again();
            tiles.spawn(async move { (i + 2, this.catalog_tile(id, name).await) });
        }
        let mut found: Vec<(usize, Card)> = tiles.join_all().await.into_iter().filter_map(|(at, card)| Some((at, card?))).collect();
        found.sort_by_key(|(at, _)| *at);
        Ok(home(found.into_iter().map(|(_, card)| card).collect()))
    }

    async fn open(&self, place: Place) -> Result<(Place, Contents)> {
        let contents = match &place {
            Place::Home => self.home().await?,
            Place::List { id, name } => whole(name, &self.list(id).await?),
            Place::Library { id, name, kind } => {
                let (addon, catalog) = self.catalog(id)?;
                let titles: Vec<Title> = addon.list(&self.http, &catalog).await?.iter().map(Meta::title).collect();
                Contents { count: kind.count(titles.len()), ..whole(name, &titles) }
            }
            Place::Series { id, name } => {
                let key = Key::read(id).unwrap_or_default();
                let meta = self.describe(&key).await?;
                let episodes = meta.episodes();
                let mut all: Vec<Title> = Vec::new();
                for e in &episodes {
                    match all.iter_mut().find(|s| s.season == e.season) {
                        Some(s) => s.episodes += 1,
                        None => all.push(Title { id: e.season.unwrap_or(1).to_string(), what: What::Season, series: name.clone(), series_id: id.clone(), season: e.season, episodes: 1, poster: meta.poster.clone(), ..Default::default() }),
                    }
                }
                let last = self.last_in(&key);
                if let [only] = all.as_slice() {
                    let number = only.season.unwrap_or(1);
                    return Ok((Place::Season { series: id.clone(), id: only.id.clone(), name: name.clone(), number }, in_season(name, number, episodes, last)));
                }
                let focus = last.and_then(|(season, _)| all.iter().position(|s| s.season == Some(season))).unwrap_or(0);
                Contents { focus, ..seasons(name, &all) }
            }
            Place::Season { series, name, number, .. } => {
                let key = Key::read(series).unwrap_or_default();
                in_season(name, *number, self.describe(&key).await?.episodes(), self.last_in(&key))
            }
        };
        Ok((place, contents))
    }

    async fn title(&self, id: &str) -> Result<Title> {
        let key = Key::read(id).ok_or(Error::Refused { status: 404, said: "No such title".into() })?;
        let meta = self.describe(&key).await?;
        let episode = || meta.episodes().into_iter().find(|e| e.id == id);
        Ok(self.left(if key.video == key.id { meta.title() } else { episode().unwrap_or_else(|| meta.title()) }))
    }

    async fn next(&self, episode: &Title) -> Result<Option<Title>> {
        let key = Key::read(&episode.id).unwrap_or_default();
        Ok(self.describe(&key).await?.episodes().into_iter().skip_while(|e| e.id != episode.id).nth(1).filter(|e| e.season != Some(0)))
    }

    async fn players(&self) -> Result<Vec<Player>> {
        let Some(links) = self.links() else { return Ok(Vec::new()) };
        let mut all = Vec::new();
        for on in links.boxes() {
            let Some(media) = self.look(&links, &on.id) else { continue };
            let playing = match media {
                Some(media) => Some(self.playing(&on, media).await),
                None => None,
            };
            all.push(Player { id: on.id, name: on.name, address: on.address, is_tv: true, mine: true, near: true, playing, ..Default::default() });
        }
        Ok(all)
    }

    fn link(&self, title: Option<&Title>, on: Where) -> Link {
        let is_nuvio = self.spec.id == NUVIO.id;
        if is_nuvio && on.is_apple {
            return Link::new("", Opens::App);
        }
        let Some((title, key)) = title.and_then(|t| Some((t, Key::read(&t.id)?))) else {
            return Link::new(if is_nuvio { "nuvio://open" } else { "stremio:///board" }, Opens::App);
        };
        *lock(&self.state.sent) = Some((title.clone(), SystemTime::now()));
        // Both apps show the title, and Stremio plays it if it has something it played it from before.
        let address = if is_nuvio { with_query("nuvio://meta", &[("type", &key.kind), ("id", &key.id)]) } else { format!("stremio:///detail/{}/{}/{}?autoPlay=true", escape(&key.kind), escape(&key.id), escape(&key.video)) };
        Link::new(address, Opens::Page)
    }

    fn boxes(&self, links: Arc<dyn Links>) {
        *lock(&self.state.links) = Some(links);
    }

    fn woke(&self) {
        self.http.reconnect();
    }

    fn rest(&self) {
        lock(&self.state.looks).clear();
    }
}

/// The episodes of a season, on the one the user was last in.
fn in_season(name: &str, number: i64, episodes: Vec<Title>, last: Option<(i64, i64)>) -> Contents {
    let these: Vec<Title> = episodes.into_iter().filter(|e| e.season == Some(number)).collect();
    let focus = last.filter(|(season, _)| *season == number).and_then(|(_, n)| these.iter().position(|e| e.episode == Some(n))).unwrap_or(0);
    Contents { focus, ..season(name, number, &these) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Manifest;

    #[test]
    fn a_list_says_what_it_is_of() {
        let addon = Addon { base: String::new(), manifest: Manifest { name: "Cinemeta".into(), ..Default::default() } };
        let of = |kind: &str, name: &str| name_of(&addon, &Catalog { kind: kind.into(), name: name.into(), ..Default::default() });
        assert_eq!([of("movie", "Popular"), of("series", "Popular"), of("series", "Trending Shows"), of("movie", "Top Movies"), of("anime", ""), of("channel", "News")], ["Popular movies", "Popular shows", "Trending Shows", "Top Movies", "Cinemeta anime", "News channels"]);
    }
}
