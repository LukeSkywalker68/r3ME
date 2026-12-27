//! The TVs at home that have Silo open, spoken to directly: Silo's way for a remote control to reach its TV apps. Each
//! says what it plays as it does it, takes commands and starts titles, whatever profile it is on.
//!
//! The server's own list of devices, the other way to them, names only those that are on this remote's profile, and only
//! apps new enough to report to it: Android TV has that since 1.2.0-beta.35. It reaches those that are elsewhere, though,
//! and what is found in either of the two can be played on.

pub mod discover;
pub mod link;
pub mod start;
#[cfg(feature = "testing")]
pub mod testing;
pub mod tls;

use crate::need::{Count, Need};
use discover::Found;
use link::{Playing, Tv, Who};
use start::Loans;
use std::collections::HashSet;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

/// The pauses from one search to the next, in seconds. Somebody who looks may be about to open Silo on the TV; later it
/// is likelier that no TV is to come.
const AGAIN: [u64; 11] = [1, 1, 2, 2, 3, 3, 5, 5, 10, 20, 30];
/// How long a TV that turned this remote away is left alone.
const REFUSED: Duration = Duration::from_secs(5);

/// Looks for the TVs at home that have Silo open, for a few seconds, and says each as it finds it.
pub type Find = Arc<dyn Fn(mpsc::UnboundedSender<Found>) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>> + Send + Sync>;

/// The home network, asked over multicast DNS: for a server at `address`. One on this very machine is somebody trying
/// things out, and has no TVs at home.
pub fn at_home(address: &str) -> Find {
    let host = address.split("://").last().unwrap_or_default();
    if ["127.0.0.1", "localhost", "[::1]"].iter().any(|own| host.starts_with(own)) {
        return Arc::new(|_| Box::pin(async { Ok(()) }));
    }
    Arc::new(|found| Box::pin(discover::find(found)))
}

/// A TV with Silo open that lets this remote in.
#[derive(Clone)]
pub struct AtHome {
    pub tv: Tv,
    /// `None` while it plays nothing.
    pub playing: Option<Playing>,
}

/// How far finding the TVs has got since somebody began to look.
#[derive(Debug, Clone, Copy, Default)]
struct Search {
    /// Once through.
    done: bool,
    /// So many that were found have not let this remote in yet, or turned it away.
    trying: usize,
}

#[derive(Clone)]
pub struct Lan {
    who: Arc<watch::Sender<Option<Who>>>,
    look: Arc<watch::Sender<()>>,
    search: Arc<watch::Sender<Search>>,
    tvs: Arc<watch::Sender<Vec<AtHome>>>,
    loans: Loans,
}

impl Lan {
    /// Keeps to the TVs for as long as there is need of them.
    pub fn start(find: Find, need: &Need) -> Self {
        let this = Self { who: Arc::new(watch::channel(None).0), look: Arc::new(watch::channel(()).0), search: Arc::default(), tvs: Arc::new(watch::channel(Vec::new()).0), loans: Loans::default() };
        tokio::spawn(run(this.clone(), find, need.watch()));
        this
    }

    /// Who this is to a TV, known once the server is.
    pub fn introduce(&self, who: Who) {
        self.who.send_if_modified(|w| w.replace(who.clone()).as_ref() != Some(&who));
    }

    pub fn who(&self) -> Option<Who> {
        self.who.borrow().clone()
    }

    pub fn loans(&self) -> &Loans {
        &self.loans
    }

    pub fn tvs(&self) -> watch::Receiver<Vec<AtHome>> {
        self.tvs.subscribe()
    }

    /// Searches again now, rather than after the pause under way: something was opened on a TV, or is about to be.
    pub fn look(&self) {
        self.look.send_replace(());
    }

    /// Returns once every TV that was there as somebody began to look has been found.
    pub async fn searched(&self) {
        let _ = self.search.subscribe().wait_for(|s| s.done && s.trying == 0).await;
    }
}

/// Whether two ids of a server are one: neither may be missing.
fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a == b
}

fn is_ours(found: &Found, who: &Who) -> bool {
    same(&found.identity, &who.identity) || same(&found.server, &who.server)
}

/// Ends with the last `Need`.
async fn run(lan: Lan, find: Find, mut need: watch::Receiver<Count>) {
    let mut links = JoinSet::new();
    loop {
        if need.wait_for(|n| n.any()).await.is_err() {
            return;
        }
        let over = tokio::select! {
            () = keep_looking(&lan, &find, &mut links) => true,
            over = need.wait_for(|n| !n.any()) => over.is_err(),
        };
        // Every TV is let go, which ends the conversation with it.
        links.shutdown().await;
        lan.search.send_replace(Search::default());
        lan.tvs.send_if_modified(|all| !std::mem::take(all).is_empty());
        if over {
            return;
        }
    }
}

/// Searches again and again, and keeps to each TV that is found.
async fn keep_looking(lan: &Lan, find: &Find, links: &mut JoinSet<()>) {
    let (mut who, mut look) = (lan.who.subscribe(), lan.look.subscribe());
    let kept: Arc<Mutex<HashSet<SocketAddr>>> = Arc::default();
    let mut pauses = 0;
    loop {
        let Ok(me) = who.wait_for(Option::is_some).await.map(|w| w.clone().expect("waited for")) else { return };
        let (tell, mut found) = mpsc::unbounded_channel();
        let search = find(tell);
        let hear = async {
            while let Some(tv) = found.recv().await {
                if is_ours(&tv, &me) && kept.lock().unwrap().insert(tv.at) {
                    lan.search.send_modify(|s| s.trying += 1);
                    links.spawn(keep(lan.clone(), tv, me.clone(), kept.clone()));
                }
            }
        };
        if let (Err(e), ()) = tokio::join!(search, hear) {
            tracing::debug!("silo: looking for TVs: {e}");
        }
        lan.search.send_modify(|s| s.done = true);
        while links.try_join_next().is_some() {}
        let pause = Duration::from_secs(AGAIN[pauses.min(AGAIN.len() - 1)]);
        pauses += 1;
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            asked = look.changed() => match asked {
                Ok(()) => pauses = 0,
                Err(_) => return,
            },
        }
    }
}

/// Speaks to one TV and keeps the list up with what it plays, until it is gone.
async fn keep(lan: Lan, found: Found, me: Who, kept: Arc<Mutex<HashSet<SocketAddr>>>) {
    let at = found.at;
    let answer = link::connect(&found, &me).await;
    let there = |tv: &Tv| AtHome { tv: tv.clone(), playing: tv.state().borrow().clone().filter(|p| p.state.content_id.is_some()) };
    if let Ok(tv) = &answer {
        lan.tvs.send_modify(|all| all.push(there(tv)));
    }
    lan.search.send_modify(|s| s.trying -= 1);
    match answer {
        Ok(tv) => {
            tracing::info!("silo: {} has Silo open at home", tv.name);
            let mut state = tv.state();
            while state.changed().await.is_ok() {
                lan.tvs.send_modify(|all| all.iter_mut().filter(|t| t.tv.at == at).for_each(|t| *t = there(&tv)));
            }
            tracing::info!("silo: {} is no longer there", tv.name);
            lan.tvs.send_modify(|all| all.retain(|t| t.tv.at != at));
        }
        Err(e) => {
            tracing::info!("silo tv {} at {at}: {e}", found.name);
            // It is there, and may let this remote in the next time.
            tokio::time::sleep(REFUSED).await;
        }
    }
    kept.lock().unwrap().remove(&at);
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::link::Command;
    use super::start::{Challenge, Failed};
    use super::testing::FakeTv;
    use super::*;
    use r3cui_sdk::testing::until;
    use serde_json::json;

    fn who(identity: &str) -> Who {
        Who { device_id: "r3me".into(), device_name: "Remote".into(), server: "aHR0cDovL3NpbG8".into(), identity: identity.into(), address: "http://silo".into(), user: "7".into(), profile: "p1".into(), profile_name: "Luke".into() }
    }

    /// The TVs as this remote finds them, for as long as the `Need` is kept busy.
    async fn found(tvs: &[FakeTv], n: usize) -> (Lan, Need, Vec<AtHome>) {
        let need = Need::default();
        need.shown(true);
        let lan = Lan::start(FakeTv::found(tvs), &need);
        lan.introduce(who("home"));
        let all = until(&mut lan.tvs(), |all| all.len() == n).await;
        (lan, need, all)
    }

    fn content(tv: &AtHome) -> Option<&str> {
        tv.playing.as_ref()?.state.content_id.as_deref()
    }

    async fn start(lan: &Lan, tv: &AtHome, content: &str) -> Result<(), Failed> {
        start::start(&tv.tv, &lan.who().unwrap(), lan.loans(), content, "A film", |_| async { panic!("nothing to approve") }).await
    }

    #[tokio::test]
    async fn a_tv_with_silo_open_is_found_and_takes_commands() {
        let tv = FakeTv::start("Living room", "home").await;
        let (lan, _need, all) = found(std::slice::from_ref(&tv), 1).await;
        assert!(all[0].playing.is_none() && all[0].tv.name == "Living room", "it plays nothing yet");
        tv.play("s1", "m1", 100.0);
        let all = until(&mut lan.tvs(), |all| all[0].playing.is_some()).await;
        let hello = &tv.hellos()[0];
        assert_eq!((&hello["passive"], &hello["clientKind"], &hello["role"]), (&json!(true), &json!("integration"), &json!("phone")), "the TV shows nothing of it");
        assert!((all[0].playing.as_ref().unwrap().position() - 100.0).abs() < 1.0);
        for command in [Command::Pause, Command::Seek(42.5), Command::Audio(12), Command::Subtitle(Some(22)), Command::Subtitle(None), Command::Moment("a1".into()), Command::NextEpisode] {
            all[0].tv.tell(command).await.unwrap();
        }
        let told = tv.commands(7).await;
        assert_eq!(told, [json!({"name": "pause"}), json!({"name": "seek", "seconds": 42.5}), json!({"name": "select_audio_track", "trackId": 12}), json!({"name": "select_subtitle_track", "trackId": 22}), json!({"name": "select_subtitle_track"}), json!({"name": "context_action", "value": "a1"}), json!({"name": "play_next"})]);
        let now = until(&mut lan.tvs(), |all| all[0].playing.as_ref().is_some_and(|p| p.state.selected_audio_track_id == Some(12))).await;
        let playing = now[0].playing.as_ref().unwrap();
        assert_eq!((playing.state.is_playing, playing.position()), (false, 42.5));
        tv.refuse(Some("nothing_playing"));
        assert_eq!(all[0].tv.tell(Command::Play).await, Err("The TV did not take it: nothing_playing".into()));
    }

    #[tokio::test]
    async fn every_tv_of_the_server_is_there_and_a_strangers_is_left_alone() {
        let (one, two, stranger) = (FakeTv::start("TV", "home").await, FakeTv::start("TV", "home").await, FakeTv::start("TV", "next door").await);
        two.play("s2", "m2", 9.0);
        let (lan, _need, _) = found(&[stranger.clone(), one, two], 2).await;
        let all = until(&mut lan.tvs(), |all| all.iter().any(|t| t.playing.is_some())).await;
        assert_eq!(all.iter().filter_map(content).collect::<Vec<_>>(), ["m2"]);
        assert_eq!(stranger.hellos().len(), 0, "one of another server is not even spoken to");
    }

    #[tokio::test]
    async fn a_tv_that_goes_is_let_go_and_found_again_and_all_are_once_nobody_looks() {
        let tv = FakeTv::start("TV", "home").await;
        tv.play("s1", "m1", 5.0);
        let (lan, need, all) = found(std::slice::from_ref(&tv), 1).await;
        tv.kick();
        until(&mut lan.tvs(), |all| all.is_empty()).await;
        assert_eq!(all[0].tv.tell(Command::Play).await, Err("The TV is gone".into()));
        until(&mut lan.tvs(), |all| all.len() == 1).await;
        assert_eq!(tv.hellos().len(), 2);

        let work = need.busy();
        need.shown(false);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(lan.tvs().borrow().len(), 1, "work under way needs it still");
        drop(work);
        until(&mut lan.tvs(), |all| all.is_empty()).await;
        tv.hung_up_on().await;
        need.shown(true);
        until(&mut lan.tvs(), |all| all.len() == 1).await;
        drop(need);
        until(&mut lan.tvs(), |all| all.is_empty()).await;
    }

    #[tokio::test]
    async fn a_tv_that_opens_silo_later_is_found_as_it_does() {
        let tv = FakeTv::start("TV", "home").await;
        tv.close();
        let (lan, _need, _) = found(std::slice::from_ref(&tv), 0).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        tv.open();
        lan.look();
        until(&mut lan.tvs(), |all| all.len() == 1).await;
    }

    #[tokio::test]
    async fn the_position_is_news_only_when_it_is_not_where_it_should_be() {
        let tv = FakeTv::start("TV", "home").await;
        tv.play("s1", "m1", 50.0);
        let (lan, _need, _) = found(std::slice::from_ref(&tv), 1).await;
        let mut tvs = lan.tvs();
        let first = until(&mut tvs, |all| all[0].playing.is_some()).await[0].playing.as_ref().unwrap().at;
        tv.set("currentTime", json!(50.3));
        tv.set("hasNextEpisode", json!(true));
        let now = until(&mut tvs, |all| all[0].playing.as_ref().is_some_and(|p| p.state.has_next_episode)).await;
        assert_eq!(now[0].playing.as_ref().unwrap().at, first, "a third of a second is no jump");
        tv.set("currentTime", json!(80.0));
        until(&mut tvs, |all| all[0].playing.as_ref().is_some_and(|p| p.position() >= 80.0)).await;
    }

    #[tokio::test]
    async fn a_tv_on_the_same_profile_starts_a_title_at_once() {
        let tv = FakeTv::start("TV", "home").await;
        tv.on_profile("p1");
        let (lan, _need, all) = found(std::slice::from_ref(&tv), 1).await;
        assert_eq!(start(&lan, &all[0], "m1").await, Ok(()));
        assert_eq!(content(&lan.tvs().borrow()[0]), Some("m1"), "and it plays by the time that is said");
        let (offer, launch) = (tv.offers()[0].clone(), tv.launches()[0].clone());
        assert_eq!((&offer["serverURL"], &offer["profileId"], &offer["userId"], &offer["title"]), (&json!("http://silo"), &json!("p1"), &json!("7"), &json!("A film")));
        assert_eq!(launch, json!({ "serverId": "aHR0cDovL3NpbG8", "playback": { "contentId": "m1", "startFromBeginning": false } }));
        assert_eq!(start(&lan, &all[0], "m2").await, Ok(()), "in the place of the first");
    }

    #[tokio::test]
    async fn a_tv_on_another_profile_borrows_the_remotes_and_asks_once() {
        let tv = FakeTv::start("TV", "home").await;
        tv.on_profile("kids");
        let (lan, _need, all) = found(std::slice::from_ref(&tv), 1).await;
        let approved = Mutex::new(Vec::<Challenge>::new());
        let play = async |content: &str, answer: Result<(), String>| {
            let approve = |c: Challenge| {
                approved.lock().unwrap().push(c);
                std::future::ready(answer.clone())
            };
            start::start(&all[0].tv, &lan.who().unwrap(), lan.loans(), content, "", approve).await
        };
        assert_eq!(play("m0", Err("The server would not".into())).await, Err(Failed::Said("The server would not".into())));
        tv.told_that_nothing_comes_of_it().await;
        assert_eq!(tv.launches().len(), 0);
        assert_eq!(play("m1", Ok(())).await, Ok(()));
        assert_eq!(approved.lock().unwrap()[1], Challenge { user_code: "4821-7730".into(), match_code: "warm pony".into() });
        assert_eq!(play("m2", Ok(())).await, Ok(()));
        assert_eq!(approved.lock().unwrap().len(), 2, "what it has on loan is not asked for again");
    }

    #[tokio::test]
    async fn what_a_tv_has_against_a_title_is_said_in_its_words() {
        let tv = FakeTv::start("TV", "home").await;
        tv.on_profile("p1");
        let (lan, _need, all) = found(std::slice::from_ref(&tv), 1).await;
        tv.launch_fails("watch_party_active", "Leave the Watch Party on the TV first.", 1);
        assert_eq!(start(&lan, &all[0], "m1").await, Err(Failed::Said("Leave the Watch Party on the TV first".into())));
        tv.launch_fails("launch_pending", "The TV is still starting the last title. Try again in a moment.", 2);
        assert_eq!(start(&lan, &all[0], "m1").await, Ok(()), "that passes by itself");
        tv.cannot_play("m9", "This file is damaged");
        assert_eq!(start(&lan, &all[0], "m9").await, Err(Failed::Said("This file is damaged".into())));
        tv.mute_handoffs();
        let starting = start(&lan, &all[0], "m1");
        let (answer, ()) = tokio::join!(starting, async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            tv.kick();
        });
        assert_eq!(answer, Err(Failed::Silent));
    }
}
