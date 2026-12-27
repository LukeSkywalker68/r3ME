//! The one long poll that keeps the roster of devices current while somebody looks. The server takes one wait per
//! login, so everything else that needs to know what the devices do watches the roster this keeps.

use crate::api::{Api, Error, DEVICE_NAME, TIMEOUT};
use crate::roster::Roster;
use crate::wire::Snapshot;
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

/// Who needs the roster now: the screen while it shows, and work under way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Need {
    shown: bool,
    busy: u32,
}

/// How the last poll went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Link {
    #[default]
    Unknown,
    Up,
    /// The server has no part in what devices play: the library works, playing does not.
    Unable(String),
    Failed(Error),
}

#[derive(Clone)]
pub(crate) struct Follower {
    api: Api,
    roster: Arc<watch::Sender<Option<Roster>>>,
    need: Arc<watch::Sender<Need>>,
    link: Arc<watch::Sender<Link>>,
}

/// Keeps the roster current until dropped.
pub(crate) struct Busy(Arc<watch::Sender<Need>>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.send_modify(|n| n.busy -= 1);
    }
}

impl Follower {
    pub(crate) fn start(api: Api) -> Self {
        let this = Self { api, roster: Arc::new(watch::channel(None).0), need: Arc::default(), link: Arc::default() };
        tokio::spawn(this.clone().run());
        this
    }

    pub(crate) fn roster(&self) -> watch::Receiver<Option<Roster>> {
        self.roster.subscribe()
    }

    pub(crate) fn link(&self) -> watch::Receiver<Link> {
        self.link.subscribe()
    }

    pub(crate) fn shown(&self, yes: bool) {
        self.need.send_if_modified(|n| std::mem::replace(&mut n.shown, yes) != yes);
    }

    pub(crate) fn busy(&self) -> Busy {
        self.need.send_modify(|n| n.busy += 1);
        Busy(self.need.clone())
    }

    /// Takes in an answer, unless a newer one is here already.
    pub(crate) fn take(&self, snapshot: Snapshot) {
        let at = Instant::now();
        self.roster.send_if_modified(|r| {
            let newer = r.as_ref().is_none_or(|r| r.snapshot.self_id != snapshot.self_id || r.snapshot.revision <= snapshot.revision);
            if newer {
                *r = Some(Roster { snapshot, at });
            }
            newer
        });
    }

    pub(crate) async fn sync(&self, revision: i64, wait: Duration) -> crate::Result<Snapshot> {
        // The roster has no platform for a remote: to the others this is a phone that is always busy.
        let me = json!({ "name": DEVICE_NAME, "platform": "android", "revision": revision, "wait_ms": wait.as_millis() as u64 });
        self.api.post("/playback/remote/sync", &me, TIMEOUT + wait).await
    }

    async fn run(self) {
        let mut need = self.need.subscribe();
        let (mut failures, mut refused) = (0, HashSet::new());
        let mut fresh = true;
        loop {
            if *need.borrow_and_update() == Need::default() {
                fresh = true;
                if need.changed().await.is_err() {
                    return;
                }
                self.api.reconnect();
                continue;
            }
            if !self.api.abilities().devices {
                // Not one failed poll after another: the server said that it has no part in this.
                self.link.send_replace(Link::Unable("This Silo server cannot control other devices".into()));
                self.roster.send_if_modified(|r| r.take().is_some());
                tokio::select! {
                    _ = tokio::time::sleep(UNABLE) => {}
                    changed = need.changed() => if changed.is_err() { return },
                }
                continue;
            }
            let revision = self.roster.borrow().as_ref().map_or(0, |r| r.snapshot.revision);
            let started = Instant::now();
            let wait = if fresh { Duration::ZERO } else { WAIT };
            let answer = tokio::select! {
                answer = self.sync(revision, wait) => answer,
                // Nobody looks any more: the poll is left to end by itself.
                Ok(_) = need.wait_for(|n| *n == Need::default()) => continue,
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
                    self.take(snapshot);
                    PACE.saturating_sub(started.elapsed())
                }
                Err(e) => {
                    fresh = true;
                    let unable = e.is_unable();
                    tracing::info!("silo: following the devices: {e}");
                    self.link.send_replace(if unable { Link::Unable(e.to_string()) } else { Link::Failed(e) });
                    failures += 1;
                    // One lost answer is no reason for Now Playing to go blank.
                    if unable || failures >= FORGET_AFTER {
                        self.roster.send_if_modified(|r| r.take().is_some());
                    }
                    if unable { UNABLE } else { Duration::from_secs(RETRY[(failures - 1).min(RETRY.len() - 1)]) }
                }
            };
            tokio::select! {
                _ = tokio::time::sleep(pause) => {}
                // Coming back to the screen tries again at once.
                Ok(()) = need.changed(), if failures > 0 => {}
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
