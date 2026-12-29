//! Jellyfin and Emby as the driver of any media server wants them.

use crate::api::{Api, Flavour};
use crate::wire::{Item, MediaStream, Page, Session, Size, TICKS};
use r3cui_sdk::api::{Paired, Spec, Target, TargetKind, Track};
use serde::de::DeserializeOwned;
use serde_json::json;
use shelf::browser::{Kind, Run, PAGE};
use shelf::http::{escape, Result};
use shelf::server::{Command, Link, Opens, Player, Playing, Server, Stream, Where};
use shelf::title::{home, season, seasons, tile, whole, Card, Contents, Place, Title};
use shelf::words::{count, named};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use tokio::task::JoinSet;

/// What a list needs of each title beside what always comes.
const FIELDS: &str = "Overview,Genres";
const SEASON_FIELDS: &str = "Overview,ChildCount";
const PAGE_LIMIT: &str = "60";
const _: () = assert!(PAGE == 60);
const NEWEST: &str = "5";
/// The lists the server keeps for its user.
const RESUME: &str = "resume";
const NEXT_UP: &str = "nextup";
const FAVOURITES: &str = "favourites";
/// A device that has said nothing for so long is not there any more.
const ACTIVE_WITHIN: &str = "960";
/// How long ago one may have been used that is only to be known of.
const HEARD_WITHIN: &str = "43200";
/// Letters whose places are asked for at a time.
const LETTERS_AT_ONCE: usize = 5;

pub struct Library {
    spec: &'static Spec,
    api: Api,
}

/// What a library's titles are called in a request.
fn kinds(kind: Kind) -> &'static str {
    match kind {
        Kind::Films => "Movie",
        Kind::Series => "Series",
        Kind::Mixed => "Movie,Series,Video",
    }
}

/// `None` for a library with nothing a TV could be sent.
fn kind_of(view: &Item) -> Option<Kind> {
    match view.collection_type.as_str() {
        "movies" => Some(Kind::Films),
        "tvshows" => Some(Kind::Series),
        // One of both kinds, or of home videos.
        "" | "unknown" | "mixed" | "homevideos" => Some(Kind::Mixed),
        _ => None,
    }
}

impl Library {
    pub fn new(spec: &'static Spec, api: Api) -> Self {
        Self { spec, api }
    }

    fn title(&self, item: &Item, size: Size) -> Title {
        item.title(self.api.base(), size)
    }

    fn titles(&self, items: &[Item]) -> Vec<Title> {
        items.iter().filter(|i| i.is_title()).map(|i| self.title(i, Size::Wall)).collect()
    }

    /// Something that is the user's, in either server's way: Jellyfin wants to be told whose in the query, and Emby has it
    /// in the address.
    async fn mine<T: DeserializeOwned>(&self, jellyfin: &str, emby: &str, query: &[(&str, &str)]) -> Result<T> {
        let user = self.api.user();
        match self.api.flavour() {
            Flavour::Jellyfin => self.api.get(jellyfin, &[&[("userId", user.as_str())], query].concat()).await,
            Flavour::Emby => self.api.get(&format!("/Users/{user}{emby}"), query).await,
        }
    }

    async fn items(&self, query: &[(&str, &str)]) -> Result<Page> {
        self.mine("/Items", "/Items", &[&[("recursive", "true"), ("fields", FIELDS)], query].concat()).await
    }

    async fn list(&self, id: &str) -> Result<Vec<Title>> {
        let user = self.api.user();
        let page: Page = match id {
            RESUME => self.mine("/UserItems/Resume", "/Items/Resume", &[("mediaTypes", "Video"), ("limit", PAGE_LIMIT), ("fields", FIELDS)]).await?,
            NEXT_UP => {
                let mut query = vec![("userId", user.as_str()), ("limit", PAGE_LIMIT), ("fields", FIELDS)];
                // What was started is in the other list. Emby leaves it out by itself.
                query.extend((self.api.flavour() == Flavour::Jellyfin).then_some(("enableResumable", "false")));
                self.api.get("/Shows/NextUp", &query).await?
            }
            _ => self.items(&[("isFavorite", "true"), ("includeItemTypes", "Movie,Series"), ("sortBy", "SortName"), ("limit", "200")]).await?,
        };
        Ok(self.titles(&page.items))
    }

    async fn library_tile(&self, view: Item, kind: Kind) -> Card {
        // A series counts as new by its newest episode.
        let newest = if kind == Kind::Series { "DateLastContentAdded" } else { "DateCreated" };
        let page = self.items(&[("parentId", &view.id), ("includeItemTypes", kinds(kind)), ("sortBy", newest), ("sortOrder", "Descending"), ("limit", NEWEST)]).await;
        let page = page.map_err(|e| tracing::debug!("{} {}: {e}", self.spec.id, view.name)).unwrap_or_default();
        let meta = if page.total_record_count > 0 { kind.count(page.total_record_count) } else { String::new() };
        let place = Place::Library { id: view.id.clone(), name: view.name.clone(), kind };
        let mut card = tile(&view.name, meta, view.cover(self.api.base()), &self.titles(&page.items), |t| format!("New: {}", t.line()), place);
        // Jellyfin writes the name into the picture it makes of a library. Emby may not, so there it is written on the card.
        card.item.named |= self.api.flavour() == Flavour::Emby;
        card
    }

    async fn list_tile(&self, id: &str, name: &str, line: fn(&Title) -> String) -> Option<Card> {
        let titles = self.list(id).await.map_err(|e| tracing::debug!("{} {name}: {e}", self.spec.id)).ok()?;
        (!titles.is_empty()).then(|| tile(name, count(titles.len(), "title", "titles"), String::new(), &titles, line, Place::List { id: id.into(), name: name.into() }))
    }

    async fn page(&self, id: &str, kind: Kind, offset: usize) -> Result<Page> {
        self.items(&[("parentId", id), ("includeItemTypes", kinds(kind)), ("sortBy", "SortName"), ("sortOrder", "Ascending"), ("startIndex", &offset.to_string()), ("limit", PAGE_LIMIT)]).await
    }

    async fn episodes(&self, series: &str, query: &[(&str, &str)]) -> Result<Vec<Title>> {
        let user = self.api.user();
        let mut all = vec![("userId", user.as_str()), ("fields", FIELDS)];
        all.extend_from_slice(query);
        let page: Page = self.api.get(&format!("/Shows/{}/Episodes", escape(series)), &all).await?;
        Ok(self.titles(&page.items))
    }

    /// The app of a session, as it is `now` by the server's clock.
    fn player(&self, s: Session, now: f64) -> Player {
        let playing = s.now_playing_item.as_ref().map(|item| {
            let streams = |kind: &str| item.media_streams.iter().filter(|m| m.kind == kind).map(stream).collect::<Vec<_>>();
            let (audio, subtitles) = (streams("Audio"), streams("Subtitle"));
            let at = |streams: &[Stream], index: Option<i64>| streams.iter().position(|s| Some(s.id) == index);
            let audio_current = at(&audio, s.play_state.audio_stream_index);
            let base = Playing::new(self.title(item, Size::Stage), s.play_state.is_paused, s.play_state.position_ticks as f64 / TICKS);
            Playing { format: audio_current.map(|i| audio[i].track.detail.clone()).unwrap_or_default(), audio_current, subtitle_current: at(&subtitles, s.play_state.subtitle_stream_index), audio, subtitles, ..base }
        });
        let takes_video = s.playable_media_types.is_empty() || s.playable_media_types.iter().any(|m| m == "Video");
        // Whoever is signed in there, and who watches along.
        let users = || std::iter::once((&s.user_id, &s.user_name)).chain(s.additional_users.iter().map(|u| (&u.user_id, &u.user_name)));
        let me = self.api.user();
        Player {
            mine: users().any(|(id, _)| is_same(id, &me)),
            viewers: users().map(|(_, name)| name.clone()).filter(|n| !n.is_empty()).collect(),
            near: false,
            by_another: !is_its_own(self.api.flavour(), &s.client),
            used: seconds(&s.last_activity_date).and_then(|at| Instant::now().checked_sub(Duration::try_from_secs_f64((now - at).max(0.0)).ok()?)),
            is_tv: is_tv(&s.client, &s.device_name),
            starts: s.supports_remote_control && takes_video,
            obeys: s.supports_remote_control,
            address: without_port(&s.remote_end_point).into(),
            name: if s.device_name.is_empty() { s.client } else { s.device_name },
            id: s.id,
            playing,
        }
    }
}

/// Whether two ids are one: they come with dashes and without.
fn is_same(a: &str, b: &str) -> bool {
    let bare = |id: &str| id.replace('-', "").to_lowercase();
    !a.is_empty() && bare(a) == bare(b)
}

/// "192.168.1.28:51123" and "[::1]:80", which some versions give with their port.
fn without_port(end_point: &str) -> &str {
    match end_point.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() && (host.ends_with(']') || !host.contains(':')) => host.trim_start_matches('[').trim_end_matches(']'),
        _ => end_point,
    }
}

/// The server does not say what kind of device it is, but its apps' names do.
fn is_tv(client: &str, device: &str) -> bool {
    const TVS: [&str; 11] = ["tv", "roku", "webos", "tizen", "samsung", "kodi", "xbox", "shield", "theater", "infuse", "chromecast"];
    let named = |text: &str| TVS.iter().any(|w| text.to_lowercase().contains(w));
    named(client) || named(device)
}

/// Whether it is the server's own app. Others sign in to the server as well, by names of their own: Infuse, VidHub.
fn is_its_own(flavour: Flavour, client: &str) -> bool {
    let named = |name: &str| client.to_lowercase().contains(name);
    match flavour {
        Flavour::Jellyfin => named("jellyfin") || named("swiftfin"),
        Flavour::Emby => named("emby"),
    }
}

/// The seconds since 1970 at a time as the server writes it, always of Greenwich: "2026-12-28T23:57:06.1234567Z".
fn seconds(time: &str) -> Option<f64> {
    let (date, time) = time.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|n| n.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.trim_end_matches('Z').trim_end_matches("+00:00").splitn(3, ':').map(|n| n.parse::<f64>().ok());
    let (hours, minutes, seconds) = (time.next()??, time.next()??, time.next()??);
    // The year begins in March here, so that a leap day is its last.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + (153 * month + 2) / 5 + day - 719_469;
    Some(days as f64 * 86_400.0 + hours * 3600.0 + minutes * 60.0 + seconds).filter(|s| *s > 0.0)
}

fn stream(m: &MediaStream) -> Stream {
    if m.kind == "Audio" {
        let title = if m.title.is_empty() { &m.display_title } else { &m.title };
        let mut words = vec![m.codec.clone(), m.profile.clone()];
        if title.to_lowercase().contains("atmos") && !m.profile.to_lowercase().contains("atmos") {
            words.push("Atmos".into());
        }
        if m.channels > 0 {
            words.push(format!("{} channels", m.channels));
        }
        let detail = words.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
        return Stream { id: m.index, track: Track { label: named(&m.language, &[&m.title]), detail } };
    }
    let mut label = named(&m.language, &[&m.title]);
    if m.is_hearing_impaired && !label.contains("SDH") {
        label.push_str(" SDH");
    }
    if m.is_forced && !label.to_lowercase().contains("forced") {
        label.push_str(" · Forced");
    }
    Stream { id: m.index, track: Track { label, detail: String::new() } }
}

/// The letters that have a title, from how many titles come before each of them.
fn runs(before: &[(char, usize)], total: usize) -> Vec<Run> {
    let first = before.first().map_or(0, |(_, n)| *n);
    let digits = (first > 0).then(|| Run { letter: "#".into(), position: 0 });
    let ends = before.iter().skip(1).map(|(_, n)| *n).chain([total]);
    let letters = before.iter().zip(ends).filter(|((_, start), end)| end > start).map(|((letter, start), _)| Run { letter: letter.to_string(), position: *start });
    digits.into_iter().chain(letters).collect()
}

impl Server for Library {
    fn spec(&self) -> &'static Spec {
        self.spec
    }

    async fn connect(&self) -> Result<()> {
        self.api.sign_on().await
    }

    async fn home(&self) -> Result<Contents> {
        let views: Page = self.mine("/UserViews", "/Views", &[("includeExternalContent", "false")]).await?;
        let libraries = views.items.into_iter().filter_map(|v| kind_of(&v).map(|k| (v, k)));
        let mut tiles = JoinSet::new();
        let this = || Self { spec: self.spec, api: self.api.clone() };
        for (at, id, name, line) in [(0, RESUME, "Continue watching", Title::line_left as fn(&Title) -> String), (1, NEXT_UP, "Next up", Title::line), (usize::MAX, FAVOURITES, "Favorites", Title::line)] {
            let this = this();
            tiles.spawn(async move { (at, this.list_tile(id, name, line).await) });
        }
        for (i, (view, kind)) in libraries.enumerate() {
            let this = this();
            tiles.spawn(async move { (i + 2, Some(this.library_tile(view, kind).await)) });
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
                let page = self.page(id, *kind, 0).await?;
                let cards = page.items.iter().map(|i| self.title(i, Size::Wall).card()).collect();
                Contents { heading: name.to_uppercase(), count: kind.count(page.total_record_count), total: page.total_record_count, cards, ..Default::default() }
            }
            Place::Series { id, name } => {
                let user = self.api.user();
                let page: Page = self.api.get(&format!("/Shows/{}/Seasons", escape(id)), &[("userId", &user), ("fields", SEASON_FIELDS)]).await?;
                let all = self.titles(&page.items);
                if let [only] = all.as_slice() {
                    let number = only.season.unwrap_or(1);
                    let place = Place::Season { series: id.clone(), id: only.id.clone(), name: name.clone(), number };
                    return Ok((place, season(name, number, &self.episodes(id, &[("seasonId", &only.id)]).await?)));
                }
                seasons(name, &all.into_iter().map(|s| Title { series_id: id.clone(), series: name.clone(), ..s }).collect::<Vec<_>>())
            }
            Place::Season { series, id, name, number } => season(name, *number, &self.episodes(series, &[("seasonId", id)]).await?),
        };
        Ok((place, contents))
    }

    async fn part(&self, place: &Place, offset: usize) -> Result<Vec<Card>> {
        let Place::Library { id, kind, .. } = place else {
            let (_, contents) = self.open(place.clone()).await?;
            return Ok(contents.cards.into_iter().skip(offset).take(PAGE).collect());
        };
        Ok(self.page(id, *kind, offset).await?.items.iter().map(|i| self.title(i, Size::Wall).card()).collect())
    }

    /// The server has no word for this, but it counts the titles before a letter.
    async fn letters(&self, place: &Place) -> Result<Vec<Run>> {
        let Place::Library { id, kind, .. } = place else { return Ok(Vec::new()) };
        let all: Vec<char> = ('A'..='Z').collect();
        let before = |letter: Option<char>| {
            let (this, id, kind) = (Self { spec: self.spec, api: self.api.clone() }, id.clone(), *kind);
            async move {
                let letter = letter.map(String::from);
                let mut query = vec![("parentId", id.as_str()), ("includeItemTypes", kinds(kind)), ("limit", "0")];
                query.extend(letter.as_deref().map(|l| ("nameLessThan", l)));
                this.items(&query).await.map(|p| p.total_record_count)
            }
        };
        let total = before(None).await?;
        let mut found = Vec::new();
        for some in all.chunks(LETTERS_AT_ONCE) {
            let mut asked = JoinSet::new();
            for letter in some.iter().copied() {
                let before = before(Some(letter));
                asked.spawn(async move { (letter, before.await) });
            }
            for (letter, n) in asked.join_all().await {
                found.push((letter, n?));
            }
        }
        found.sort_unstable();
        Ok(runs(&found, total))
    }

    async fn title(&self, id: &str) -> Result<Title> {
        let path = format!("/Items/{}", escape(id));
        let item: Item = self.mine(&path, &path, &[]).await?;
        Ok(self.title(&item, Size::Stage))
    }

    async fn next(&self, episode: &Title) -> Result<Option<Title>> {
        if episode.series_id.is_empty() {
            return Ok(None);
        }
        let from_here = self.episodes(&episode.series_id, &[("startItemId", &episode.id), ("limit", "2")]).await?;
        Ok(from_here.into_iter().find(|e| e.id != episode.id))
    }

    async fn players(&self) -> Result<Vec<Player>> {
        // Emby has no such question, and may list what was left long ago.
        let within: &[(&str, &str)] = if self.api.flavour() == Flavour::Jellyfin { &[("activeWithinSeconds", ACTIVE_WITHIN)] } else { &[] };
        let sessions: Vec<Session> = self.api.get("/Sessions", within).await?;
        let (own, others): (Vec<_>, Vec<_>) = sessions.into_iter().partition(|s| s.device_id == self.api.device());
        // The remote itself has just asked, so the server's clock is where that was, however ours goes.
        let ours = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        let now = own.iter().filter_map(|s| seconds(&s.last_activity_date)).reduce(f64::max).unwrap_or_else(ours);
        Ok(others.into_iter().map(|s| self.player(s, now)).collect())
    }

    async fn heard_of(&self) -> Result<Vec<String>> {
        if self.api.flavour() != Flavour::Jellyfin {
            return Ok(Vec::new());
        }
        let sessions: Vec<Session> = self.api.get("/Sessions", &[("activeWithinSeconds", HEARD_WITHIN)]).await?;
        Ok(sessions.into_iter().map(|s| s.id).collect())
    }

    async fn viewers(&self) -> Vec<String> {
        self.api.users().await
    }

    async fn targets(&self, kind: TargetKind) -> Vec<Target> {
        let names = if kind == TargetKind::Profile { self.api.users().await } else { Vec::new() };
        names.into_iter().map(|n| Target { id: n.clone(), name: n }).collect()
    }

    async fn start(&self, on: &Player, title: &Title, from: f64) -> Result<()> {
        let ticks = ((from * TICKS) as i64).to_string();
        self.api.post(&format!("/Sessions/{}/Playing", escape(&on.id)), &[("playCommand", "PlayNow"), ("itemIds", &title.id), ("startPositionTicks", &ticks)], self.body(json!({}))).await
    }

    async fn tell(&self, player: &Player, command: Command) -> Result<()> {
        let id = escape(&player.id);
        let playing = player.playing.as_ref();
        let general = |name: &str, index: i64| (format!("/Sessions/{id}/Command"), Some(json!({ "Name": name, "Arguments": { "Index": index.to_string() } })));
        let state = |name: &str| (format!("/Sessions/{id}/Playing/{name}"), self.body(json!({ "Command": name })));
        let (path, body) = match command {
            Command::Play => state("Unpause"),
            Command::Pause => state("Pause"),
            Command::Stop => state("Stop"),
            Command::Seek(to) => {
                let ticks = (to * TICKS) as i64;
                let (path, text) = (format!("/Sessions/{id}/Playing/Seek"), ticks.to_string());
                // Emby reads it in the body, and Jellyfin in the query.
                let query: &[(&str, &str)] = if self.api.flavour() == Flavour::Jellyfin { &[("seekPositionTicks", &text)] } else { &[] };
                return self.api.post(&path, query, self.body(json!({ "Command": "Seek", "SeekPositionTicks": ticks }))).await;
            }
            Command::Audio(at) => match playing.and_then(|p| p.audio.get(at)) {
                Some(track) => general("SetAudioStreamIndex", track.id),
                None => return Ok(()),
            },
            // Off is a track of no number.
            Command::Subtitle(at) => general("SetSubtitleStreamIndex", at.and_then(|at| playing?.subtitles.get(at)).map_or(-1, |t| t.id)),
        };
        self.api.post(&path, &[], body).await
    }

    fn link(&self, _: Option<&Title>, on: Where) -> Link {
        match self.api.flavour() {
            Flavour::Jellyfin => on.launch("org.jellyfin.androidtv", "org.jellyfin.swiftfin"),
            // Emby's app for TVs has a link of its own that only opens it.
            Flavour::Emby if !on.is_apple && on.app.is_none_or(|app| app == "tv.emby.embyatv") => Link::new("embyatv://tv.emby.embyatv/startapp", Opens::App),
            Flavour::Emby => on.launch("com.mb.android", "emby.media.emby-tvos"),
        }
    }

    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        Some(self.api.renewed())
    }

    fn woke(&self) {
        self.api.woke();
    }
}

impl Library {
    /// What Emby wants said once more in the body, where Jellyfin wants none.
    fn body(&self, body: serde_json::Value) -> Option<serde_json::Value> {
        (self.api.flavour() == Flavour::Emby).then_some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_is_there_when_titles_come_between_it_and_the_next() {
        let r = runs(&[('A', 3), ('B', 10), ('C', 10), ('D', 25)], 25);
        assert_eq!(r.iter().map(|r| (r.letter.as_str(), r.position)).collect::<Vec<_>>(), [("#", 0), ("A", 3), ("C", 10)]);
        assert_eq!(runs(&[('A', 0), ('B', 0)], 0), []);
    }

    #[test]
    fn a_device_is_known_by_its_address_without_the_port_and_a_tv_by_its_app() {
        for (given, address) in [("192.168.1.28", "192.168.1.28"), ("192.168.1.28:51123", "192.168.1.28"), ("[fe80::1]:80", "fe80::1"), ("fe80::1", "fe80::1"), ("", "")] {
            assert_eq!(without_port(given), address);
        }
        assert!(is_tv("Jellyfin Android TV", "SHIELD") && is_tv("Emby for Android", "SHIELD Android TV") && is_tv("Swiftfin tvOS", "Living room"));
        assert!(!is_tv("Jellyfin Web", "Chrome") && !is_tv("Jellyfin Mobile", "Pixel 9"));
    }

    #[test]
    fn the_servers_own_app_is_told_from_others_that_play_from_it() {
        for own in ["Emby for Apple TV", "Emby for Android TV", "Emby Theater", "Emby Web"] {
            assert!(is_its_own(Flavour::Emby, own) && !is_its_own(Flavour::Jellyfin, own), "{own}");
        }
        for own in ["Swiftfin tvOS", "Jellyfin tvOS", "Jellyfin Android TV"] {
            assert!(is_its_own(Flavour::Jellyfin, own) && !is_its_own(Flavour::Emby, own), "{own}");
        }
        for other in ["Infuse-Direct", "Infuse", "VidHub", "SenPlayer", ""] {
            assert!(!is_its_own(Flavour::Emby, other) && !is_its_own(Flavour::Jellyfin, other), "{other}");
        }
    }

    #[test]
    fn a_time_of_the_server_is_read() {
        for (time, is) in [("1970-01-01T00:00:01Z", 1.0), ("2000-02-29T12:00:00.0000000Z", 951_825_600.0), ("2026-12-28T23:57:06.5000000Z", 1_798_502_226.5), ("2027-03-01T00:00:00+00:00", 1_803_859_200.0)] {
            assert_eq!(seconds(time), Some(is), "{time}");
        }
        for none in ["", "0001-01-01T00:00:00.0000000Z", "yesterday", "2026-12-28", "2026-12-28T23"] {
            assert_eq!(seconds(none), None, "{none}");
        }
    }

    #[test]
    fn a_user_is_known_by_id_with_dashes_or_without() {
        assert!(is_same("4ED1B8B4-2A7C-4EA6-82F0-FE5D08D4E278", "4ed1b8b42a7c4ea682f0fe5d08d4e278") && !is_same("", "") && !is_same("a", "b"));
    }

    #[test]
    fn a_track_says_its_language_and_its_format() {
        let m: MediaStream = serde_json::from_value(json!({ "Index": 1, "Type": "Audio", "Codec": "truehd", "Language": "eng", "DisplayTitle": "English - Dolby TrueHD + Atmos - 7.1", "Channels": 8 })).unwrap();
        assert_eq!(stream(&m), Stream { id: 1, track: Track { label: "English".into(), detail: "truehd Atmos 8 channels".into() } });
        let m: MediaStream = serde_json::from_value(json!({ "Index": 4, "Type": "Subtitle", "Language": "nld", "IsForced": true })).unwrap();
        assert_eq!(stream(&m).track.label, "Dutch · Forced");
    }
}
