//! Keeps the roster of devices current while somebody looks: with one long poll of the server's list, and from the TVs
//! at home. The server takes one wait per login, so everything else that needs to know what the devices do watches the
//! roster this keeps.

use crate::api::{Api, Error, DEVICE_NAME, TIMEOUT};
use crate::lan::{AtHome, Find, Lan};
use shelf::need::{Busy, Count, Need};
use crate::roster::{Known, Listed, Roster};
use crate::wire::{Snapshot, Whose};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// How long the server holds a poll while nothing changes; it takes 15 s at most.
const WAIT: Duration = Duration::from_secs(12);
/// The least time from one poll to the next, should the server answer at once every time.
const PACE: Duration = Duration::from_millis(250);
/// Failed polls in a row after which what the devices play is no longer known.
const FORGET_AFTER: usize = 3;
const RETRY: [u64; 5] = [1, 2, 5, 10, 30];
/// A server that cannot follow devices (it has no Redis) is asked again this seldom.
const UNABLE: Duration = Duration::from_secs(300);

/// How long after one that was missing, or after a failure, the household's playback is read again.
const MISSED: Duration = Duration::from_secs(3);
const LATER: Duration = Duration::from_secs(20);

/// How the last poll went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Link {
    #[default]
    Unknown,
    Up,
    /// The server has no part in what devices play: only the TVs at home are there to play on.
    Unable,
    Failed(Error),
}

#[derive(Clone)]
pub(crate) struct Follower {
    api: Api,
    pub(crate) lan: Lan,
    /// The server's word, and all there is.
    listed: Arc<watch::Sender<Option<Listed>>>,
    roster: watch::Receiver<Option<Roster>>,
    link: Arc<watch::Sender<Link>>,
    /// Everything here ends with the last of these.
    need: Need,
}

impl Follower {
    pub(crate) fn start(api: Api, find: Find) -> Self {
        let need = Need::default();
        let lan = Lan::start(find, &need);
        let (listed, link) = (Arc::new(watch::channel(None).0), Arc::<watch::Sender<Link>>::default());
        let (roster_tx, roster) = watch::channel(None);
        let (known_tx, known) = watch::channel(Known::new());
        tokio::spawn(join(api.clone(), listed.subscribe(), lan.tvs(), known, roster_tx));
        tokio::spawn(tell_apart(api.clone(), lan.tvs(), known_tx));
        tokio::spawn(Poll { api: api.clone(), listed: listed.clone(), link: link.clone() }.run(need.watch()));
        Self { api, lan, listed, roster, link, need }
    }

    pub(crate) fn roster(&self) -> watch::Receiver<Option<Roster>> {
        self.roster.clone()
    }

    pub(crate) fn link(&self) -> watch::Receiver<Link> {
        self.link.subscribe()
    }

    pub(crate) fn shown(&self, yes: bool) {
        self.need.shown(yes);
    }

    pub(crate) fn busy(&self) -> Busy {
        self.need.busy()
    }

    /// Takes in an answer that came beside the poll.
    pub(crate) fn take(&self, snapshot: Snapshot) {
        take(&self.listed, snapshot);
    }

    pub(crate) async fn sync(&self, revision: i64, wait: Duration) -> crate::Result<Snapshot> {
        sync(&self.api, revision, wait).await
    }
}

/// Takes in an answer, unless a newer one is here already.
fn take(listed: &watch::Sender<Option<Listed>>, snapshot: Snapshot) {
    let at = Instant::now();
    listed.send_if_modified(|l| {
        let newer = l.as_ref().is_none_or(|l| l.snapshot.self_id != snapshot.self_id || l.snapshot.revision <= snapshot.revision);
        if newer {
            *l = Some(Listed { snapshot, at });
        }
        newer
    });
}

async fn sync(api: &Api, revision: i64, wait: Duration) -> crate::Result<Snapshot> {
    // The roster has no platform for a remote: to the others this is a phone that is always busy.
    let me = json!({ "name": DEVICE_NAME, "platform": "android", "revision": revision, "wait_ms": wait.as_millis() as u64 });
    api.post("/playback/remote/sync", &me, TIMEOUT + wait).await
}

/// Makes one roster of what the server lists and of the TVs at home, whenever either changes.
async fn join(api: Api, mut listed: watch::Receiver<Option<Listed>>, mut tvs: watch::Receiver<Vec<AtHome>>, mut known: watch::Receiver<Known>, roster: watch::Sender<Option<Roster>>) {
    loop {
        let now = Roster::of(listed.borrow_and_update().clone(), tvs.borrow_and_update().clone(), api.acting().whose(), &known.borrow_and_update());
        roster.send_if_modified(|r| {
            let news = now.is_some() || r.is_some();
            *r = now;
            news
        });
        let more = tokio::select! {
            r = listed.changed() => r.is_ok(),
            r = tvs.changed() => r.is_ok(),
            r = known.changed() => r.is_ok(),
            () = roster.closed() => false,
        };
        if !more {
            return;
        }
    }
}

/// Finds out whose playback a TV at home shows, once for each thing it plays: it does not say so itself, and the server
/// tells the household's first profile.
async fn tell_apart(api: Api, mut tvs: watch::Receiver<Vec<AtHome>>, known: watch::Sender<Known>) {
    let (mut missed, mut quiet) = (HashSet::new(), Instant::now());
    loop {
        let playing: HashSet<String> = tvs.borrow_and_update().iter().filter_map(|tv| tv.playing.as_ref()?.state.session_id.clone()).filter(|id| !id.is_empty()).collect();
        missed.retain(|id| playing.contains(id));
        let unknown: Vec<&String> = playing.iter().filter(|id| !known.borrow().contains_key(*id)).collect();
        if !unknown.is_empty() && Instant::now() >= quiet {
            match api.household().await {
                Ok(all) => {
                    let mut now: Known = known.borrow().iter().filter(|(id, _)| playing.contains(*id)).map(|(id, whose)| (id.clone(), whose.clone())).collect();
                    now.extend(all.into_iter().filter_map(|s| Some((s.id, Whose::Of(s.profile_id?, s.profile_name)))));
                    for id in unknown.iter().filter(|id| !now.contains_key(**id)).copied().collect::<Vec<_>>() {
                        // One that has only just begun may not be listed yet.
                        if missed.insert(id.clone()) {
                            quiet = Instant::now() + MISSED;
                        } else {
                            now.insert(id.clone(), Whose::Stranger);
                        }
                    }
                    known.send_if_modified(|k| {
                        let news = *k != now;
                        *k = now;
                        news
                    });
                }
                Err(e) => {
                    tracing::info!("silo: whose playback it is: {e}");
                    quiet = Instant::now() + if e.is_unable() { UNABLE } else { LATER };
                }
            }
        }
        let waits = playing.iter().any(|id| !known.borrow().contains_key(id));
        tokio::select! {
            r = tvs.changed() => if r.is_err() { return },
            () = tokio::time::sleep_until(quiet.into()), if waits => {}
            () = known.closed() => return,
        }
    }
}

/// The long poll.
struct Poll {
    api: Api,
    listed: Arc<watch::Sender<Option<Listed>>>,
    link: Arc<watch::Sender<Link>>,
}

impl Poll {
    /// Ends with the last `Need`.
    async fn run(self, mut need: watch::Receiver<Count>) {
        let (mut failures, mut refused) = (0, HashSet::new());
        let mut fresh = true;
        loop {
            if !need.borrow_and_update().any() {
                fresh = true;
                if need.changed().await.is_err() {
                    return;
                }
                self.api.reconnect();
                continue;
            }
            if !self.api.abilities().devices {
                // Not one failed poll after another: the server said that it has no part in this.
                self.link.send_replace(Link::Unable);
                self.listed.send_if_modified(|l| l.take().is_some());
                tokio::select! {
                    _ = tokio::time::sleep(UNABLE) => {}
                    changed = need.changed() => if changed.is_err() { return },
                }
                continue;
            }
            let revision = self.listed.borrow().as_ref().map_or(0, |l| l.snapshot.revision);
            let started = Instant::now();
            let wait = if fresh { Duration::ZERO } else { WAIT };
            let answer = tokio::select! {
                answer = sync(&self.api, revision, wait) => answer,
                // Nobody looks any more: the poll is left to end by itself.
                over = need.wait_for(|n| !n.any()) => match over {
                    Ok(_) => continue,
                    Err(_) => return,
                },
            };
            let pause = match answer {
                Ok(snapshot) => {
                    (failures, fresh) = (0, false);
                    self.link.send_if_modified(|l| std::mem::replace(l, Link::Up) != Link::Up);
                    for c in &snapshot.commands {
                        if refused.insert(c.id.clone()) {
                            self.refuse(&c.id);
                        }
                    }
                    take(&self.listed, snapshot);
                    PACE.saturating_sub(started.elapsed())
                }
                Err(e) => {
                    fresh = true;
                    let unable = e.is_unable();
                    tracing::info!("silo: following the devices: {e}");
                    self.link.send_replace(if unable { Link::Unable } else { Link::Failed(e) });
                    failures += 1;
                    // One lost answer is no reason for Now Playing to go blank.
                    if unable || failures >= FORGET_AFTER {
                        self.listed.send_if_modified(|l| l.take().is_some());
                    }
                    if unable { UNABLE } else { Duration::from_secs(RETRY[(failures - 1).min(RETRY.len() - 1)]) }
                }
            };
            tokio::select! {
                _ = tokio::time::sleep(pause) => {}
                // Coming back to the screen tries again at once.
                changed = need.changed(), if failures > 0 => if changed.is_err() { return },
            }
        }
    }

    /// Somebody picked this remote to play something: it cannot.
    fn refuse(&self, command: &str) {
        let (api, answer) = (self.api.clone(), json!({ "command_id": command, "result": "failed" }));
        tokio::spawn(async move {
            if let Err(e) = api.post::<Value>("/playback/remote/responses", &answer, TIMEOUT).await {
                tracing::debug!("silo: refusing a title: {e}");
            }
        });
    }
}
