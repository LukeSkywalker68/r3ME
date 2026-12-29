//! Keeps what the players do current while somebody looks, by asking the server again and again.

use crate::http::Error;
use crate::need::{Busy, Count, Need};
use crate::server::{Player, Server};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{watch, Notify};

/// Failed answers in a row after which what the players do is no longer known.
const FORGET_AFTER: usize = 3;
const RETRY: [u64; 5] = [1, 2, 5, 10, 30];
/// A server that does not let this user know is asked again this seldom.
const UNABLE: Duration = Duration::from_secs(300);
/// How often the server is asked while only whether its app is open somewhere is of interest.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// A position told is some seconds old, so one this close to where the title should be by now is no jump.
const DRIFT: f64 = 2.5;
const SAME_USE: Duration = Duration::from_secs(1);

/// How the last answer went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Heard {
    #[default]
    Nothing,
    Well,
    /// This user may not know what plays.
    Unable,
    Failed(Error),
}

/// What the players do; `None` while that is not known.
pub type Players = Option<Arc<Vec<Player>>>;

#[derive(Clone)]
pub struct Follower {
    players: watch::Receiver<Players>,
    heard: watch::Receiver<Heard>,
    /// How many answers there were.
    answers: watch::Receiver<u64>,
    /// Everything here ends with the last of these.
    need: Need,
    again: Arc<Notify>,
}

impl Follower {
    pub fn start<S: Server>(server: Arc<S>) -> Self {
        let (need, again) = (Need::default(), Arc::<Notify>::default());
        let ((players_tx, players), (heard_tx, heard), (answers_tx, answers)) = (watch::channel(None), watch::channel(Heard::default()), watch::channel(0));
        tokio::spawn(run(server, need.watch(), again.clone(), Tell { players: players_tx, heard: heard_tx, answers: answers_tx }));
        Self { players, heard, answers, need, again }
    }

    pub fn players(&self) -> watch::Receiver<Players> {
        self.players.clone()
    }

    pub fn now(&self) -> Players {
        self.players.borrow().clone()
    }

    pub fn heard(&self) -> watch::Receiver<Heard> {
        self.heard.clone()
    }

    pub fn shown(&self, yes: bool) {
        self.need.shown(yes);
    }

    pub fn looks(&self, yes: bool) {
        self.need.looks(yes);
    }

    pub fn busy(&self) -> Busy {
        self.need.busy()
    }

    /// Something was just told to a player: what it does is asked at once.
    pub fn look(&self) {
        self.again.notify_one();
    }

    /// What the players do as of now: asks once more, and waits for the answer. Without one it is what was known before,
    /// and `false`.
    pub async fn ask(&self, within: Duration) -> (Players, bool) {
        let mut answers = self.answers.clone();
        answers.borrow_and_update();
        self.look();
        let has_answered = tokio::time::timeout(within, answers.changed()).await.is_ok_and(|a| a.is_ok());
        let is_well = matches!(*self.heard.borrow(), Heard::Well);
        (self.now(), has_answered && is_well)
    }

    /// The first players from now on that `ok` takes.
    pub async fn until(&self, within: Duration, ok: impl Fn(&[Player]) -> bool) -> Players {
        let mut players = self.players();
        let found = tokio::time::timeout(within, players.wait_for(|p| p.as_ref().is_some_and(|p| ok(p)))).await.ok()?.ok()?.clone();
        found
    }
}

/// Keeps the clock of a title that simply runs on: a server may say the same position for many seconds, and each one it
/// says is a little old. So is when an app was last used, which is the same time by another count.
fn settled(old: Option<&[Player]>, new: Vec<Player>) -> Vec<Player> {
    let keep = |mut p: Player| {
        let before = old.and_then(|old| old.iter().find(|o| o.id == p.id));
        if let Some((o, n)) = before.and_then(|o| o.used).zip(p.used).filter(|(o, n)| *n.max(o) - *n.min(o) < SAME_USE) {
            p.used = Some(o.min(n));
        }
        if let (Some(o), Some(n)) = (before.and_then(|o| o.playing.clone()), &mut p.playing) {
            let same = o.title.id == n.title.id && o.paused == n.paused;
            if same && !n.paused && (o.told == n.told || (o.position_at(n.at) - n.position).abs() < DRIFT) {
                (n.position, n.at) = (o.position, o.at);
            }
        }
        p
    };
    new.into_iter().map(keep).collect()
}

/// What played before, for as long as it is not known yet whether it still does.
fn standing(old: Option<&[Player]>, mut new: Vec<Player>) -> Vec<Player> {
    for before in old.into_iter().flatten().filter(|p| p.playing.is_some()) {
        match new.iter_mut().find(|p| p.id == before.id) {
            Some(p) if p.playing.is_none() => p.playing = before.playing.clone(),
            Some(_) => {}
            None => new.push(before.clone()),
        }
    }
    new
}

struct Tell {
    players: watch::Sender<Players>,
    heard: watch::Sender<Heard>,
    answers: watch::Sender<u64>,
}

async fn run<S: Server>(server: Arc<S>, mut need: watch::Receiver<Count>, again: Arc<Notify>, tell: Tell) {
    let Tell { players, heard, answers } = tell;
    let mut failures = 0;
    let mut woke = Instant::now();
    loop {
        if !need.borrow_and_update().any() {
            server.rest();
            if need.changed().await.is_err() {
                return;
            }
            server.woke();
            woke = Instant::now();
            continue;
        }
        let only_looked = need.borrow().only_looks();
        let answer = tokio::select! {
            answer = server.players() => answer,
            // Nobody looks any more.
            over = need.wait_for(|n| !n.any()) => match over {
                Ok(_) => continue,
                Err(_) => return,
            },
        };
        let pause = match answer {
            Ok(list) => {
                failures = 0;
                heard.send_if_modified(|h| std::mem::replace(h, Heard::Well) != Heard::Well);
                let before = players.borrow().clone();
                let before = before.as_ref().map(|p| p.as_slice());
                let list = if woke.elapsed() < S::WAKES_WITHIN { standing(before, list) } else { list };
                let list = settled(before, list);
                players.send_if_modified(|p| {
                    let news = p.as_ref().is_none_or(|p| **p != list);
                    *p = Some(Arc::new(list));
                    news
                });
                if need.borrow().only_looks() { LOOK_EVERY } else { S::PACE }
            }
            Err(e) => {
                let unable = matches!(e.status(), Some(403 | 404));
                tracing::info!("{}: what plays: {e}", server.spec().id);
                heard.send_replace(if unable { Heard::Unable } else { Heard::Failed(e) });
                failures += 1;
                // One lost answer is no reason for Now Playing to go blank.
                if unable || failures >= FORGET_AFTER {
                    players.send_if_modified(|p| p.take().is_some());
                }
                if unable { UNABLE } else { Duration::from_secs(RETRY[(failures - 1).min(RETRY.len() - 1)]) }
            }
        };
        answers.send_modify(|n| *n += 1);
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            () = again.notified() => {}
            // Coming back to the screen tries again at once, and wants to know more.
            changed = need.changed(), if failures > 0 || only_looked => if changed.is_err() { return },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Playing;
    use crate::title::Title;

    fn told(position: f64, at: Instant, paused: bool) -> Vec<Player> {
        let playing = Playing { at, ..Playing::new(Title { id: "t".into(), length: 6000.0, ..Default::default() }, paused, position) };
        vec![Player { id: "tv".into(), playing: Some(playing), ..Default::default() }]
    }

    #[test]
    fn a_title_that_runs_on_keeps_its_clock() {
        let t = Instant::now();
        let first = told(100.0, t, false);
        let at = |list: &[Player], after: u64| list[0].playing.as_ref().unwrap().position_at(t + Duration::from_secs(after));
        let same = settled(Some(&first), told(100.0, t + Duration::from_secs(8), false));
        assert_eq!(at(&same, 8), 108.0, "the server has not heard from it since");
        let near = settled(Some(&same), told(109.0, t + Duration::from_secs(10), false));
        assert_eq!(at(&near, 10), 110.0, "a second late is no jump");
        let far = settled(Some(&near), told(300.0, t + Duration::from_secs(12), false));
        assert_eq!(at(&far, 12), 300.0);
        let paused = settled(Some(&far), told(303.0, t + Duration::from_secs(15), true));
        assert_eq!(at(&paused, 60), 303.0);
        assert_eq!(settled(None, told(5.0, t, false)), told(5.0, t, false));
        let used = |ms: u64| vec![Player { id: "tv".into(), used: Some(t + Duration::from_millis(ms)), ..Default::default() }];
        for (then, now, is) in [(5000, 5300, 5000), (5000, 4800, 4800), (5000, 6000, 6000)] {
            assert_eq!(settled(Some(&used(then)), used(now)), used(is), "{now} after {then}");
        }
    }

    #[test]
    fn what_played_before_the_remote_slept_stands_until_it_is_known_again() {
        let t = Instant::now();
        let before = told(100.0, t, false);
        assert_eq!(standing(Some(&before), Vec::new()), before);
        assert_eq!(standing(Some(&before), vec![Player { id: "tv".into(), name: "TV".into(), ..Default::default() }])[0].playing, before[0].playing);
        let other = told(7.0, t, true);
        assert_eq!(standing(Some(&before), other.clone()), other, "a word on it counts at once");
        assert!(standing(None, Vec::new()).is_empty());
    }
}
