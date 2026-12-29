//! Plex as the driver of any media server wants it.

use crate::api::{link, Api, Way};
use crate::driver::SPEC;
use crate::wire::{Client, Container, Item, PlayerInfo, Size};
use r3cui_sdk::api::{Paired, Spec, Target, TargetKind, Track};
use shelf::browser::{Kind, Run, PAGE};
use shelf::http::{escape, Error, Result};
use shelf::server::{Command, Link, Opens, Player, Playing, Server, Stream, Where};
use shelf::title::{home, season, seasons, tile, whole, Card, Contents, Place, Title, What};
use shelf::words::{count, named};
use tokio::sync::watch;
use tokio::task::JoinSet;

const PAGE_LIMIT: &str = "60";
const _: () = assert!(PAGE == 60);
const NEWEST: &str = "5";
/// The one list a server keeps for its user: what was started, and what comes next of it.
const CONTINUE: &str = "continue";
const PROVIDER: &str = "com.plexapp.plugins.library";

pub struct Plex {
    api: Api,
}

/// What Plex calls a library's titles in a request.
fn number(kind: Kind) -> &'static str {
    if kind == Kind::Series { "2" } else { "1" }
}

fn is_title(item: &Item) -> bool {
    matches!(item.kind.as_str(), "movie" | "show" | "season" | "episode" | "clip")
}

fn ms(seconds: f64) -> String {
    ((seconds * 1000.0) as i64).to_string()
}

impl Plex {
    pub fn new(api: Api) -> Self {
        Self { api }
    }

    fn titles(&self, items: &[Item]) -> Vec<Title> {
        items.iter().filter(|i| is_title(i)).map(|i| i.title(&self.api, Size::Wall)).collect()
    }

    async fn page(&self, id: &str, kind: Kind, sort: &str, offset: usize, limit: &str) -> Result<Container> {
        self.api.get(&format!("/library/sections/{}/all", escape(id)), &[("type", number(kind)), ("sort", sort), ("X-Plex-Container-Start", &offset.to_string()), ("X-Plex-Container-Size", limit)]).await
    }

    async fn started(&self) -> Result<Vec<Title>> {
        let hubs = self.api.get("/hubs/continueWatching", &[("count", PAGE_LIMIT)]).await;
        let found = hubs.map(|c| c.hub.into_iter().find(|h| h.hub_identifier.contains("continue")).map(|h| h.metadata).unwrap_or_default());
        let items = match found {
            Ok(items) if !items.is_empty() => items,
            // An older server keeps it here.
            Ok(_) | Err(Error::Refused { .. }) => self.api.get("/library/onDeck", &[]).await?.metadata,
            Err(e) => return Err(e),
        };
        Ok(self.titles(&items))
    }

    async fn library_tile(&self, id: String, name: String, kind: Kind) -> Card {
        // A series counts as new by its newest episode, where the server can sort by that.
        let by = if kind == Kind::Series { "episode.addedAt:desc" } else { "addedAt:desc" };
        let page = match self.page(&id, kind, by, 0, NEWEST).await {
            Err(Error::Refused { .. }) if kind == Kind::Series => self.page(&id, kind, "addedAt:desc", 0, NEWEST).await,
            other => other,
        };
        let page = page.map_err(|e| tracing::debug!("plex {name}: {e}")).unwrap_or_default();
        let meta = if page.total_size > 0 { kind.count(page.total_size) } else { String::new() };
        tile(&name, meta, String::new(), &self.titles(&page.metadata), |t| format!("New: {}", t.line()), Place::Library { id, name: name.clone(), kind })
    }

    /// What is in a series or a season.
    async fn children(&self, id: &str) -> Result<Vec<Item>> {
        Ok(self.api.get(&format!("/library/metadata/{}/children", escape(id)), &[("excludeAllLeaves", "1")]).await?.metadata)
    }

    async fn season(&self, id: &str, name: &str, number: i64) -> Result<Contents> {
        Ok(season(name, number, &self.titles(&self.children(id).await?)))
    }

    async fn item(&self, id: &str) -> Result<Item> {
        let found = self.api.get(&format!("/library/metadata/{}", escape(id)), &[]).await?;
        found.metadata.into_iter().next().ok_or(Error::Refused { status: 404, said: "This title is gone".into() })
    }

    fn playing(&self, item: &Item, player: &PlayerInfo) -> Playing {
        let media = item.media.iter().find(|m| m.selected).or(item.media.first());
        let all: Vec<_> = media.and_then(|m| m.part.first()).map(|p| p.stream.iter().collect()).unwrap_or_default();
        let of = |kind: i64| all.iter().filter(|s| s.stream_type == kind).copied().collect::<Vec<_>>();
        let (audio, subtitles) = (of(2), of(3));
        let tag = |s: &crate::wire::Stream| if s.language_tag.is_empty() { s.language_code.clone() } else { s.language_tag.clone() };
        let sound = |s: &crate::wire::Stream| {
            let told = format!("{} {}", s.extended_display_title, s.title).to_lowercase();
            let mut words = vec![s.codec.clone(), s.profile.clone()];
            words.extend(told.contains("atmos").then(|| "Atmos".to_string()));
            words.extend((s.channels > 0).then(|| format!("{} channels", s.channels)));
            words.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
        };
        let words = |s: &crate::wire::Stream| {
            let mut label = named(&tag(s), &[&s.title]);
            if s.hearing_impaired && !label.contains("SDH") {
                label.push_str(" SDH");
            }
            if s.forced && !label.to_lowercase().contains("forced") {
                label.push_str(" · Forced");
            }
            label
        };
        let audio_current = audio.iter().position(|s| s.selected);
        let base = Playing::new(item.title(&self.api, Size::Stage), player.state == "paused", item.view_offset as f64 / 1000.0);
        Playing {
            format: audio_current.map(|i| sound(audio[i])).unwrap_or_default(),
            audio_current,
            subtitle_current: subtitles.iter().position(|s| s.selected),
            audio: audio.iter().map(|s| Stream { id: s.id.get(), track: Track { label: named(&tag(s), &[&s.title]), detail: sound(s) } }).collect(),
            subtitles: subtitles.iter().map(|s| Stream { id: s.id.get(), track: Track { label: words(s), detail: String::new() } }).collect(),
            ..base
        }
    }
}

/// Plex names its apps by what they run on: "Plex for Android (TV)".
fn is_tv(product: &str, platform: &str) -> bool {
    const TVS: [&str; 15] = ["(tv)", "apple tv", "tvos", "roku", "samsung", "for lg", "webos", "tizen", "vizio", "htpc", "xbox", "playstation", "chromecast", "media player", "konvergo"];
    let (product, platform) = (product.to_lowercase(), platform.to_lowercase());
    TVS.iter().any(|w| product.contains(w) || platform.contains(w))
}

/// Everything that plays, whoever it is, and every player that offers to be told what to: those the server has found on
/// its own network.
fn players(sessions: Vec<Item>, clients: Vec<Client>, is_me: impl Fn(i64) -> bool, playing: impl Fn(&Item, &PlayerInfo) -> Playing) -> Vec<Player> {
    let obeys = |c: &Client| c.protocol_capabilities.split(',').any(|p| p.trim() == "playback");
    let mut all: Vec<Player> = clients.iter().filter(|c| obeys(c)).map(|c| Player { id: c.machine_identifier.clone(), name: c.name.clone(), address: c.address.clone(), is_tv: is_tv(&c.product, ""), starts: true, obeys: true, near: true, ..Default::default() }).collect();
    for item in &sessions {
        let Some(p) = &item.player else { continue };
        let near = p.local || item.session.as_ref().is_some_and(|s| s.location == "lan");
        let known = all.iter().position(|known| known.id == p.machine_identifier).unwrap_or_else(|| {
            let name = if p.title.is_empty() { p.product.clone() } else { p.title.clone() };
            // Of a house of its own, the address may be the same as one here.
            all.push(Player { id: p.machine_identifier.clone(), name, address: if near { p.address.clone() } else { String::new() }, near, ..Default::default() });
            all.len() - 1
        });
        let player = &mut all[known];
        player.playing = Some(playing(item, p));
        player.is_tv |= is_tv(&p.product, &p.platform);
        // Infuse plays from it as well.
        player.by_another = !p.product.is_empty() && !p.product.to_lowercase().contains("plex");
        player.mine = item.user.as_ref().is_some_and(|u| is_me(u.id.get()));
        player.viewers = item.user.iter().map(|u| u.title.clone()).filter(|n| !n.is_empty()).collect();
    }
    all
}

impl Server for Plex {
    /// It lists what plays, and of the rest only those it has found on its own network.
    const LISTS_IDLE: bool = false;

    fn spec(&self) -> &'static Spec {
        &SPEC
    }

    async fn connect(&self) -> Result<()> {
        self.api.sign_on().await
    }

    async fn home(&self) -> Result<Contents> {
        let sections = self.api.get("/library/sections", &[]).await?.directory;
        let mut tiles = JoinSet::new();
        for (i, s) in sections.into_iter().enumerate() {
            let Some(kind) = Kind::of(&s.kind) else { continue };
            let this = Self { api: self.api.clone() };
            tiles.spawn(async move { (i + 1, Some(this.library_tile(s.key, s.title, kind).await)) });
        }
        let this = Self { api: self.api.clone() };
        tiles.spawn(async move {
            let titles = this.started().await.map_err(|e| tracing::debug!("plex continue watching: {e}")).unwrap_or_default();
            let place = Place::List { id: CONTINUE.into(), name: "Continue watching".into() };
            (0, (!titles.is_empty()).then(|| tile("Continue watching", count(titles.len(), "title", "titles"), String::new(), &titles, Title::line_left, place)))
        });
        let mut found: Vec<(usize, Card)> = tiles.join_all().await.into_iter().filter_map(|(at, card)| Some((at, card?))).collect();
        found.sort_by_key(|(at, _)| *at);
        Ok(home(found.into_iter().map(|(_, card)| card).collect()))
    }

    async fn open(&self, place: Place) -> Result<(Place, Contents)> {
        let contents = match &place {
            Place::Home => self.home().await?,
            Place::List { name, .. } => whole(name, &self.started().await?),
            Place::Library { id, name, kind } => {
                let page = self.page(id, *kind, "titleSort", 0, PAGE_LIMIT).await?;
                let total = page.total_size.max(page.metadata.len());
                let cards = page.metadata.iter().map(|i| i.title(&self.api, Size::Wall).card()).collect();
                Contents { heading: name.to_uppercase(), count: kind.count(total), total, cards, ..Default::default() }
            }
            Place::Series { id, name } => {
                let all: Vec<Title> = self.titles(&self.children(id).await?).into_iter().filter(|t| t.what == What::Season).map(|s| Title { series: name.clone(), series_id: id.clone(), ..s }).collect();
                if let [only] = all.as_slice() {
                    let number = only.season.unwrap_or(1);
                    let place = Place::Season { series: id.clone(), id: only.id.clone(), name: name.clone(), number };
                    return Ok((place, self.season(&only.id, name, number).await?));
                }
                seasons(name, &all)
            }
            Place::Season { id, name, number, .. } => self.season(id, name, *number).await?,
        };
        Ok((place, contents))
    }

    async fn part(&self, place: &Place, offset: usize) -> Result<Vec<Card>> {
        let Place::Library { id, kind, .. } = place else {
            let (_, contents) = self.open(place.clone()).await?;
            return Ok(contents.cards.into_iter().skip(offset).take(PAGE).collect());
        };
        Ok(self.page(id, *kind, "titleSort", offset, PAGE_LIMIT).await?.metadata.iter().map(|i| i.title(&self.api, Size::Wall).card()).collect())
    }

    async fn letters(&self, place: &Place) -> Result<Vec<Run>> {
        let Place::Library { id, kind, .. } = place else { return Ok(Vec::new()) };
        let ask = |name: &'static str| async move { self.api.get(&format!("/library/sections/{}/{name}", escape(id)), &[("type", number(*kind))]).await };
        // Plex describes the first, and servers before that know the second.
        let found = match ask("firstCharacters").await {
            Err(Error::Refused { .. }) => ask("firstCharacter").await?,
            other => other?,
        };
        let mut runs = Vec::new();
        let mut position = 0;
        for letter in found.directory {
            runs.push(Run { letter: letter.title, position });
            position += letter.size;
        }
        Ok(runs)
    }

    async fn title(&self, id: &str) -> Result<Title> {
        Ok(self.item(id).await?.title(&self.api, Size::Stage))
    }

    async fn next(&self, episode: &Title) -> Result<Option<Title>> {
        let this = self.item(&episode.id).await?;
        let mut after: Vec<Item> = self.children(&this.parent_rating_key).await?.into_iter().skip_while(|e| e.rating_key != this.rating_key).skip(1).collect();
        if after.is_empty() {
            let mut seasons = self.children(&this.grandparent_rating_key).await?.into_iter().skip_while(|s| s.rating_key != this.parent_rating_key).skip(1);
            if let Some(next) = seasons.next().filter(|s| s.kind == "season") {
                after = self.children(&next.rating_key).await?;
            }
        }
        Ok(after.first().map(|e| e.title(&self.api, Size::Stage)))
    }

    async fn players(&self) -> Result<Vec<Player>> {
        let (sessions, clients) = tokio::join!(self.api.get_as_owner("/status/sessions"), self.api.get_as_owner("/clients"));
        Ok(players(sessions?.metadata, clients.map(|c| c.server).unwrap_or_default(), |id| self.api.is_me(id), |item, player| self.playing(item, player)))
    }

    /// Everybody who may use the server, friends included.
    async fn viewers(&self) -> Vec<String> {
        let mut all = self.api.get_as_owner("/accounts").await.map_err(|e| tracing::info!("plex accounts: {e}")).unwrap_or_default().account;
        // Number 0 is nobody.
        all.retain(|u| u.id.get() != 0 && !u.title.is_empty());
        all.sort_by_key(|u| (!self.api.is_me(u.id.get()), u.title.to_lowercase()));
        all.into_iter().map(|u| u.title).collect()
    }

    /// As Plex's own apps do: the title goes into a queue on the server, which the player is told to play.
    async fn start(&self, on: &Player, title: &Title, from: f64) -> Result<()> {
        let Way { address, machine, .. } = self.api.way();
        let key = format!("/library/metadata/{}", title.id);
        let uri = format!("server://{machine}/{PROVIDER}{key}");
        let queue: crate::wire::Answer = self.api.post("/playQueues", &[("type", "video"), ("uri", &uri), ("shuffle", "0"), ("repeat", "0"), ("continuous", "0")]).await?;
        // The player gets a token of its own, which ends by itself.
        let token = self.api.get("/security/token", &[("type", "delegation"), ("scope", "all")]).await?.token;
        let (protocol, rest) = address.split_once("://").unwrap_or(("http", &address));
        let (host, port) = rest.rsplit_once(':').unwrap_or((rest, if protocol == "https" { "443" } else { "80" }));
        let container = format!("/playQueues/{}?window=100&own=1", queue.container.play_queue_id);
        let query = [("providerIdentifier", PROVIDER), ("machineIdentifier", &machine), ("protocol", protocol), ("address", host), ("port", port), ("offset", &ms(from)), ("key", &key), ("type", "video"), ("containerKey", &container), ("token", &token)];
        self.api.tell(&on.id, "playMedia", &query).await
    }

    async fn tell(&self, player: &Player, command: Command) -> Result<()> {
        let playing = player.playing.as_ref();
        let (what, more) = match command {
            Command::Play => ("play", None),
            Command::Pause => ("pause", None),
            Command::Stop => ("stop", None),
            Command::Seek(to) => ("seekTo", Some(("offset", ms(to)))),
            Command::Audio(at) => match playing.and_then(|p| p.audio.get(at)) {
                Some(track) => ("setStreams", Some(("audioStreamID", track.id.to_string()))),
                None => return Ok(()),
            },
            // Off is a track of no number.
            Command::Subtitle(at) => ("setStreams", Some(("subtitleStreamID", at.and_then(|at| playing?.subtitles.get(at)).map_or(0, |t| t.id).to_string()))),
        };
        let mut query = vec![("type", "video")];
        query.extend(more.as_ref().map(|(k, v)| (*k, v.as_str())));
        self.api.tell(&player.id, what, &query).await
    }

    fn link(&self, title: Option<&Title>, on: Where) -> Link {
        match title {
            Some(title) => Link::new(link(&self.api.way(), &title.id, if title.watched { 0.0 } else { title.position }, on.is_apple), Opens::Title),
            None => Link::new("plex://", Opens::App),
        }
    }

    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        Some(self.api.renewed())
    }

    /// The servers and the profiles go by name, as people know them.
    async fn targets(&self, kind: TargetKind) -> Vec<Target> {
        let names: Result<Vec<String>> = match kind {
            TargetKind::Server => self.api.servers().await.map(|all| all.into_iter().map(|s| s.name).collect()),
            TargetKind::Profile => self.api.profiles().await.map(|all| all.iter().map(|u| u.name().to_string()).collect()),
            _ => return Vec::new(),
        };
        names.map_err(|e| tracing::warn!("plex {kind:?}: {e}")).unwrap_or_default().into_iter().map(|n| Target { id: n.clone(), name: n }).collect()
    }

    fn woke(&self) {
        self.api.woke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_plays_and_what_can_be_told_are_one_list() {
        let sessions: Vec<Item> = serde_json::from_value(json!([
            { "ratingKey": "1", "type": "movie", "title": "A", "User": { "id": "1", "title": "ann" }, "Player": { "machineIdentifier": "shield", "title": "SHIELD", "address": "192.168.1.28", "local": true, "product": "Plex for Android (TV)", "state": "playing" } },
            { "ratingKey": "2", "type": "movie", "title": "B", "User": { "id": "7", "title": "bob" }, "Player": { "machineIdentifier": "web", "title": "Chrome", "address": "192.168.1.20", "local": false, "product": "Plex Web", "state": "paused" }, "Session": { "location": "wan" } }
        ])).unwrap();
        let clients: Vec<Client> = serde_json::from_value(json!([
            { "name": "SHIELD", "machineIdentifier": "shield", "address": "192.168.1.28", "product": "Plex for Android (TV)", "protocolCapabilities": "timeline,playback,navigation" },
            { "name": "Speaker", "machineIdentifier": "x", "protocolCapabilities": "timeline" }
        ])).unwrap();
        let all = players(sessions.clone(), clients, |id| id == 1, |i, p| Playing::new(Title { id: i.rating_key.clone(), ..Default::default() }, p.state == "paused", 0.0));
        let of = |p: &Player| (p.name.clone(), p.is_tv, p.starts, p.playing.as_ref().map(|p| p.title.id.clone()));
        assert_eq!(all.iter().map(of).collect::<Vec<_>>(), [("SHIELD".into(), true, true, Some("1".into())), ("Chrome".into(), false, false, Some("2".into()))]);
        assert!(all.iter().all(|p| !p.by_another), "those are its own apps");
        let infuse: Vec<Item> = serde_json::from_value(json!([{ "ratingKey": "1", "type": "movie", "title": "A", "Player": { "machineIdentifier": "i", "title": "Apple TV", "product": "Infuse", "platform": "tvOS", "state": "playing" } }])).unwrap();
        let infuse = players(infuse, Vec::new(), |_| true, |_, _| Playing::new(Title::default(), false, 0.0));
        assert!(infuse[0].is_tv && infuse[0].by_another);
        let whose = |p: &Player| (p.viewers.join(","), p.mine, p.near, p.address.clone());
        assert_eq!(all.iter().map(whose).collect::<Vec<_>>(), [("ann".into(), true, true, "192.168.1.28".into()), ("bob".into(), false, false, String::new())], "the address in another house says nothing here");
        let alone = players(sessions, Vec::new(), |id| id == 1, |_, _| Playing::new(Title::default(), false, 0.0));
        assert!(alone.iter().all(|p| !p.starts && !p.obeys) && alone[0].is_tv, "one that does not offer it is not told over the network");
    }
}
