//! Starting titles on a TV, and telling it to pause and the like: through the server where its app listens to that, and
//! else by the TV's own box, which opens links and takes keys.

use crate::choice::Choice;
use crate::follow::{Follower, Heard};
use crate::server::{alike, Command, Link, Opens, Player, Server, Where};
use crate::title::Title;
use r3cui_sdk::api::{LinkBox, Links, Media, RemoteKey, Showing};
use r3cui_sdk::spot::{share_a_word, Spot};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

/// The remote may just have woken: how long the players get to be known.
const PLAYERS_WITHIN: Duration = Duration::from_secs(8);
/// The same when the box can be told to open the app: that does no harm if it is open.
const PLAYERS_SOON: Duration = Duration::from_millis(3500);
/// How long a player gets to show the title it was told to play.
const START_WITHIN: Duration = Duration::from_secs(25);
/// How long the app gets to open on the TV and be ready, before the user is asked to look there: it may want to know who
/// is watching.
const OPEN_WITHIN: Duration = Duration::from_secs(15);
/// How long it is waited for from there on.
const ASKED_FOR: Duration = Duration::from_secs(120);

/// The id of the box that is an Apple TV.
const APPLE: &str = "appletv";

/// How starting a title went, when it went well.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Started {
    /// It plays on this device.
    On(Box<Player>),
    /// The TV was told, and there is no way to see what became of it.
    Told(String),
    /// Nothing came of what the user was asked for.
    Left,
}

/// What there is to say while a title is started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum News {
    Say(String),
    /// The app wants something of the user on the TV: the keys go to this box until it plays.
    Asks { on: String, what: String },
}

pub(crate) struct Play<S> {
    pub(crate) server: Arc<S>,
    pub(crate) follower: Follower,
    /// The boxes set up, once the app has handed them over.
    pub(crate) links: Arc<Mutex<Option<Arc<dyn Links>>>>,
    /// The app that was in front on each box, of those the server has: there may be one for TVs and one for all.
    pub(crate) seen: Arc<Mutex<BTreeMap<String, String>>>,
    /// The box the app was last used on.
    pub(crate) last: Arc<watch::Sender<Option<Spot>>>,
    /// The player that came on a box, by its id, as the app was opened there from here: one for each box.
    pub(crate) found: Arc<Mutex<Vec<(Spot, String)>>>,
}

impl<S> Clone for Play<S> {
    fn clone(&self) -> Self {
        Self { server: self.server.clone(), follower: self.follower.clone(), links: self.links.clone(), seen: self.seen.clone(), last: self.last.clone(), found: self.found.clone() }
    }
}

/// The only one of these that `which` takes.
fn only(boxes: &[LinkBox], which: impl Fn(&LinkBox) -> bool) -> Option<&LinkBox> {
    let mut these = boxes.iter().filter(|b| which(b));
    these.next().filter(|_| these.next().is_none())
}

impl<S: Server> Play<S> {
    fn app(&self) -> &'static str {
        self.server.spec().name
    }

    fn links(&self) -> Option<Arc<dyn Links>> {
        self.links.lock().unwrap().clone()
    }

    /// The boxes that can have the app, each once: one box may be set up as an Android TV and as a Shield.
    pub(crate) fn boxes(&self) -> Vec<LinkBox> {
        let mut all: Vec<LinkBox> = Vec::new();
        for b in self.links().map(|l| l.boxes()).unwrap_or_default().into_iter().filter(|b| !self.link(None, b).address.is_empty()) {
            match all.iter_mut().find(|known| !b.address.is_empty() && known.address == b.address) {
                Some(known) if b.watched => *known = b,
                Some(_) => {}
                None => all.push(b),
            }
        }
        all
    }

    /// Whether the app is in front on a box.
    pub(crate) fn is_on(&self, id: &str) -> bool {
        let Some(app) = self.links().and_then(|l| l.front(id)).filter(|app| self.server.spec().speaks_for(&app.id)) else { return false };
        self.seen.lock().unwrap().insert(id.into(), app.id);
        true
    }

    fn link(&self, title: Option<&Title>, on: &LinkBox) -> Link {
        let app = self.seen.lock().unwrap().get(&on.id).cloned();
        self.server.link(title, Where { is_apple: on.id == APPLE, app: app.as_deref() })
    }

    /// Keeps up with what a box shows, for as long as that is held.
    pub(crate) fn look(&self, id: &str) -> Option<Showing> {
        self.links()?.look(id)
    }

    /// What a box says it plays. An app that does not say goes by its own name, which tells nothing.
    pub(crate) fn said(&self, id: &str, showing: &Showing) -> Option<Media> {
        let app = self.links()?.front(id)?;
        let stage = showing.stage.borrow();
        stage.media.clone().filter(|m| !m.title.is_empty() && !alike(&m.title, &app.name))
    }

    /// The box a player is on: the one looked at if it is there, or else the one at its address, or where it was found. One
    /// of ours, or at home, may also go by a box's name.
    pub(crate) fn box_of(&self, player: &Player, choice: &Choice, players: &[Player]) -> Option<LinkBox> {
        let boxes = self.boxes();
        let looked_at = || boxes.iter().find(|b| choice.place.as_ref() == Some(&b.spot())).filter(|_| choice.is_there(player, players));
        let at = || boxes.iter().find(|b| player.is_at(&b.spot()));
        let found = || boxes.iter().find(|b| choice.is_found(player, &b.spot()));
        let like = || boxes.iter().find(|b| choice.is_like(player, &b.spot())).filter(|_| choice.is_known(player));
        looked_at().or_else(at).or_else(found).or_else(like).cloned()
    }

    /// The box whose keys move a player that cannot be told over the network. Where nothing says which it is on, it is the
    /// only one with the app in front, unless that says it plays something else.
    pub(crate) fn keys_of(&self, player: &Player, choice: &Choice, players: &[Player]) -> Option<LinkBox> {
        let boxes = self.boxes();
        let may_be = |b: &LinkBox| player.is_tv && choice.said.is_none() && choice.is_known(player) && !player.is_elsewhere(&b.spot(), players);
        self.box_of(player, choice, players).or_else(|| only(&boxes, |b| self.is_on(&b.id)).filter(|b| may_be(b)).cloned())
    }

    /// This player came as the app was opened on this box.
    fn is_found_at(&self, spot: &Spot, player: &Player) {
        let mut found = self.found.lock().unwrap();
        found.retain(|(at, id)| at != spot && *id != player.id);
        found.push((spot.clone(), player.id.clone()));
    }

    /// Remembers where the app is used, for when it is open nowhere.
    pub(crate) fn used_on(&self, spot: &Spot) {
        self.last.send_if_modified(|last| {
            let news = !spot.address.is_empty() && last.as_ref() != Some(spot);
            if news {
                *last = Some(spot.clone());
            }
            news
        });
    }

    /// The box to open the app on: the one the setup names, or the TV on it, or else the one the input on now is about, or
    /// else the only one that has it open, or the one it was last used on, or the only one there is. A title is not to
    /// start in another room, so with no telling there is none.
    fn place(&self, choice: &Choice) -> Option<(Arc<dyn Links>, LinkBox)> {
        let (links, boxes) = (self.links()?, self.boxes());
        let at = |spot: &Spot| only(&boxes, |b| b.spot() == *spot).or_else(|| only(&boxes, |b| b.spot().is(spot)));
        let set = choice.to.as_ref().and_then(at).or_else(|| choice.named.as_deref().and_then(|name| only(&boxes, |b| share_a_word(&b.name, name))));
        let last = || self.last.borrow().as_ref().and_then(at);
        let found = set.or_else(|| only(&boxes, |b| b.watched)).or_else(|| only(&boxes, |b| self.is_on(&b.id))).or_else(last).or_else(|| only(&boxes, |_| true));
        found.cloned().map(|on| (links, on))
    }

    /// What to do while the app is open nowhere and no box can be told to open it.
    fn nowhere(&self, choice: &Choice) -> String {
        let (app, on) = (self.app(), choice.named.as_deref().unwrap_or("your TV"));
        if self.boxes().is_empty() {
            return format!("Open {app} on {on} first. To have it opened from here, add the TV's box under Integrations.");
        }
        // With several boxes, nothing tells yet which one it is about.
        format!("Which TV? Pick it under Integrations, {app}, Play on.")
    }

    /// Whether the server says what plays at all.
    fn follows(&self) -> bool {
        !matches!(*self.follower.heard().borrow(), Heard::Unable)
    }

    /// Starts a title on the chosen player, or on the box the user watches; or gives the reason why not, for the user.
    /// `tell` hears what takes a while.
    pub(crate) async fn start(&self, title: &Title, choice: &Choice, tell: impl Fn(News)) -> Result<Started, String> {
        let _following = self.follower.busy();
        let place = self.place(choice);
        // Without any box the user has to open the app: they may be about to.
        let (ready, is_new) = if self.boxes().is_empty() { (self.follower.until(PLAYERS_WITHIN, |p| choice.target(p).is_some()).await, true) } else { self.follower.ask(PLAYERS_SOON).await };
        if let Some(target) = ready.as_ref().and_then(|p| choice.target(p)) {
            return self.start_on(target, title).await;
        }
        let Some((links, on)) = place else { return Err(self.nowhere(choice)) };
        let link = self.link(Some(title), &on);
        // What it is called on this box is not known until it was seen there.
        if link.address.is_empty() {
            return Err(format!("Open {} on {} first", self.app(), on.name));
        }
        // Open there for somebody the server knows and this remote does not: one of that name may be in any house.
        if link.opens == Opens::App && self.is_on(&on.id) && ready.as_ref().is_some_and(|p| choice.stranger(p).is_some()) {
            return Err(format!("Who is on {}? Pick them under Integrations, {}, Now Playing shows.", on.name, self.app()));
        }
        tell(News::Say(format!("Opening {} on {}…", self.app(), on.name)));
        tracing::info!("{}: {} by its link on {}", self.server.spec().id, title.id, on.name);
        // The one that comes once the app is in front there is it, whatever the server calls it. Who was there before is only
        // known by an answer of just now: as the remote wakes, what it knows is old.
        let before = match ready.filter(|_| is_new && link.opens == Opens::App) {
            Some(players) => self.there_before(&players).await,
            None => None,
        };
        links.open(&on.id, &link.address).ok_or_else(|| self.nowhere(choice))?.await?;
        self.follower.look();
        let choice = &Choice { place: Some(on.spot()), open: S::LISTS_IDLE, before, ..choice.clone() };
        if link.opens == Opens::Title && !self.follows() {
            return Ok(Started::Told(format!("{} was told to play it", on.name)));
        }
        let plays = |p: &[Player]| p.iter().find(|p| p.plays(title) && choice.may_be(p, &on.spot())).cloned();
        let ready = |p: &[Player]| if link.opens == Opens::App { choice.target(p).is_some() } else { plays(p).is_some() };
        let mut found = None;
        if link.opens != Opens::Page {
            found = self.follower.until(OPEN_WITHIN, ready).await;
        }
        if found.is_none() {
            let what = match link.opens {
                Opens::Page => "Choose on the TV".to_string(),
                _ => format!("{} may ask who is watching", self.app()),
            };
            tell(News::Asks { on: on.id.clone(), what });
            found = self.follower.until(ASKED_FOR, ready).await;
        }
        let Some(players) = found else { return Ok(Started::Left) };
        if let Some(target) = choice.target(&players).filter(|_| link.opens == Opens::App) {
            let started = self.start_on(target, title).await?;
            if choice.came(&players).is_some_and(|came| came.id == target.id) {
                self.is_found_at(&on.spot(), target);
            }
            return Ok(started);
        }
        Ok(plays(&players).map_or(Started::Left, |p| Started::On(Box::new(p))))
    }

    /// The ids of these players and of any other that may be there; `None` when the server does not say.
    async fn there_before(&self, players: &[Player]) -> Option<Vec<String>> {
        let idle = tokio::time::timeout(PLAYERS_SOON, self.server.heard_of()).await.ok()?.ok()?;
        Some(players.iter().map(|p| p.id.clone()).chain(idle).collect())
    }

    async fn start_on(&self, target: &Player, title: &Title) -> Result<Started, String> {
        let from = if title.watched { 0.0 } else { title.position };
        tracing::info!("{}: {} on {}", self.server.spec().id, title.id, target.name);
        self.server.start(target, title, from).await.map_err(|e| e.to_string())?;
        self.follower.look();
        let started = |p: &&Player| p.plays(title) && (p.id == target.id || alike(&p.name, &target.name));
        let players = self.follower.until(START_WITHIN, |p| p.iter().any(|p| started(&p))).await;
        let there = players.as_ref().and_then(|p| p.iter().find(started));
        there.map(|p| Started::On(Box::new(p.clone()))).ok_or_else(|| format!("{} did not start it", target.name))
    }

    /// The user has gone to this input: opens the app on the TV too, unless it is open there. Without a box to do that,
    /// it is nothing to speak of: they may open it themselves.
    pub(crate) async fn open_app(&self, choice: &Choice, say: impl Fn(String)) -> Result<(), String> {
        let _following = self.follower.busy();
        let Some((links, on)) = self.place(choice) else { return Ok(()) };
        if self.is_on(&on.id) || self.follower.ask(PLAYERS_SOON).await.0.is_some_and(|p| choice.is_open(&p)) {
            return Ok(());
        }
        let link = self.link(None, &on);
        let Some(opening) = Some(link.address).filter(|a| !a.is_empty()).and_then(|a| links.open(&on.id, &a)) else { return Ok(()) };
        say(format!("Opening {} on {}…", self.app(), on.name));
        opening.await
    }

    /// `on` is the box it is on, if it is on one.
    pub(crate) async fn tell(&self, player: &Player, on: Option<LinkBox>, command: Command) -> Result<(), String> {
        if player.obeys {
            return self.server.tell(player, command).await.map_err(|e| e.to_string());
        }
        let key = match command {
            Command::Play | Command::Pause => RemoteKey::PlayPause,
            Command::Stop => RemoteKey::Stop,
            Command::Seek(_) | Command::Audio(_) | Command::Subtitle(_) => return Ok(()),
        };
        let pressed = on.is_some_and(|b| self.press(&b.id, key));
        pressed.then_some(()).ok_or_else(|| format!("{} cannot be told from here", player.name))
    }

    pub(crate) fn press(&self, on: &str, key: RemoteKey) -> bool {
        self.links().is_some_and(|l| l.press(on, key))
    }
}
