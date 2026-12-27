//! The TV that plays, followed over the home network: Silo's way for a remote control to reach its TV apps directly.
//! Through the server a TV is heard from every ten seconds and can only be told to play, pause, seek and stop. Here it
//! says what it does as it does it, and also switches its audio and subtitles and skips an intro.
//!
//! It is an extra: what plays, and where, still comes from the server, and without a TV to be found at home everything
//! goes that way.

pub mod discover;
pub mod link;
#[cfg(feature = "testing")]
pub mod testing;
pub mod tls;

use discover::Found;
use link::{Playing, Tv, Who};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

/// How long a TV that let us in gets to say that it plays what the server says it does.
const SAYS_SO: Duration = Duration::from_secs(3);
/// After a search without luck, the next: a TV on another network is never found, and that is no reason to keep asking.
const AGAIN: [Duration; 4] = [Duration::from_secs(10), Duration::from_secs(30), Duration::from_secs(120), Duration::from_secs(600)];

/// Looks for the TVs at home, until the given one is among them.
pub type Find = Arc<dyn Fn(Wanted) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<Found>>> + Send>> + Send + Sync>;

/// The home network, asked over multicast DNS: for a server at `address`. One on this very machine is somebody trying
/// things out, and has no TVs at home.
pub fn at_home(address: &str) -> Find {
    let host = address.split("://").last().unwrap_or_default();
    if ["127.0.0.1", "localhost", "[::1]"].iter().any(|own| host.starts_with(own)) {
        return Arc::new(|_| Box::pin(async { Ok(Vec::new()) }));
    }
    Arc::new(|want: Wanted| Box::pin(async move { discover::find(|all| all.iter().any(|f| f.name == want.name)).await }))
}

/// The TV to follow: its name, which the server and the TV give alike, and what the server says it plays.
#[derive(Debug, Clone, PartialEq)]
pub struct Wanted {
    pub name: String,
    pub session: String,
}

#[derive(Clone)]
pub struct Linked {
    pub tv: Tv,
    pub playing: Playing,
}

#[derive(Clone)]
pub struct Lan {
    who: Arc<watch::Sender<Option<Who>>>,
    wanted: Arc<watch::Sender<Option<Wanted>>>,
    linked: watch::Receiver<Option<Linked>>,
}

impl Lan {
    pub fn start(find: Find) -> Self {
        let (who, wanted) = (watch::channel(None).0, watch::channel(None).0);
        let (linked_tx, linked) = watch::channel(None);
        tokio::spawn(run(find, who.subscribe(), wanted.subscribe(), linked_tx));
        Self { who: Arc::new(who), wanted: Arc::new(wanted), linked }
    }

    /// Who this is to a TV, known once the server is.
    pub fn introduce(&self, who: Who) {
        self.who.send_replace(Some(who));
    }

    /// Follow this TV, or none.
    pub fn want(&self, tv: Option<Wanted>) {
        self.wanted.send_if_modified(|w| {
            let news = *w != tv;
            *w = tv;
            news
        });
    }

    pub fn linked(&self) -> watch::Receiver<Option<Linked>> {
        self.linked.clone()
    }
}

/// Whether two ids of a server are one: neither may be missing.
fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a == b
}

/// The TVs worth a try, the likeliest first: those of our server with the name, then any other of it that plays.
fn candidates(mut found: Vec<Found>, want: &Wanted, who: &Who) -> Vec<Found> {
    found.retain(|f| same(&f.identity, &who.identity) || same(&f.server, &who.server));
    found.retain(|f| f.name == want.name || f.playing);
    found.sort_by_key(|f| f.name != want.name);
    found
}

async fn run(find: Find, mut who: watch::Receiver<Option<Who>>, mut wanted: watch::Receiver<Option<Wanted>>, linked: watch::Sender<Option<Linked>>) {
    let mut unlucky = 0;
    loop {
        let Ok(want) = wanted.wait_for(Option::is_some).await.map(|w| w.clone().expect("waited for")) else { return };
        let Ok(me) = who.wait_for(Option::is_some).await.map(|w| w.clone().expect("waited for")) else { return };
        let search = async {
            let found = find(want.clone()).await.map_err(|e| tracing::debug!("silo: looking for the TV: {e}")).unwrap_or_default();
            for tv in candidates(found, &want, &me) {
                match link::connect(&tv, &me).await {
                    Ok(link) if plays(&link, &want.session).await => return Some(link),
                    Ok(_) => tracing::debug!("silo tv {}: plays something else", tv.name),
                    Err(e) => tracing::debug!("silo tv {} at {}: {e}", tv.name, tv.at),
                }
            }
            None
        };
        let other = |w: &Option<Wanted>| w.as_ref().is_none_or(|w| w.name != want.name);
        let tv = tokio::select! {
            tv = search => tv,
            _ = wanted.wait_for(other) => continue,
        };
        if let Some(tv) = tv {
            tracing::info!("silo: {} is followed at home", want.name);
            unlucky = 0;
            tokio::select! {
                () = follow(tv, &linked) => tracing::info!("silo: {} is no longer there", want.name),
                _ = wanted.wait_for(other) => {}
            }
            linked.send_replace(None);
        }
        let pause = AGAIN[unlucky.min(AGAIN.len() - 1)];
        unlucky += 1;
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            changed = wanted.wait_for(|w| *w != Some(want.clone())) => if changed.is_err() { return },
        }
        if linked.is_closed() {
            return;
        }
    }
}

/// Whether the TV plays this session, or says so shortly.
async fn plays(tv: &Tv, session: &str) -> bool {
    let mut state = tv.state();
    let so = async {
        let it = |p: &Option<Playing>| p.as_ref().is_some_and(|p| p.state.session_id.as_deref() == Some(session));
        state.wait_for(it).await.is_ok()
    };
    tokio::time::timeout(SAYS_SO, so).await.unwrap_or(false)
}

/// Passes on what the TV says, until it is gone.
async fn follow(tv: Tv, linked: &watch::Sender<Option<Linked>>) {
    let mut state = tv.state();
    loop {
        let playing = state.borrow_and_update().clone();
        linked.send_replace(playing.map(|playing| Linked { tv: tv.clone(), playing }));
        if state.changed().await.is_err() {
            return;
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::link::Command;
    use super::testing::FakeTv;
    use super::*;
    use r3cui_sdk::testing::until;
    use serde_json::json;

    fn who(identity: &str) -> Who {
        Who { device_id: "r3me".into(), device_name: "Remote".into(), server: "aHR0cA".into(), identity: identity.into() }
    }

    fn want(name: &str, session: &str) -> Option<Wanted> {
        Some(Wanted { name: name.into(), session: session.into() })
    }

    async fn followed(tvs: &[FakeTv], wanted: Option<Wanted>) -> (Lan, Linked) {
        let lan = Lan::start(FakeTv::found(tvs));
        lan.want(wanted);
        lan.introduce(who("home"));
        let linked = until(&mut lan.linked(), Option::is_some).await.unwrap();
        (lan, linked)
    }

    #[tokio::test]
    async fn the_tv_that_plays_is_followed_and_takes_commands() {
        let tv = FakeTv::start("Living room", "home").await;
        tv.play("s1", "m1", 100.0);
        let (lan, linked) = followed(std::slice::from_ref(&tv), want("Living room", "s1")).await;
        let hello = &tv.hellos()[0];
        assert_eq!((&hello["passive"], &hello["clientKind"], &hello["role"]), (&json!(true), &json!("integration"), &json!("phone")), "the TV shows nothing of it");
        assert!((linked.playing.position() - 100.0).abs() < 1.0);
        for command in [Command::Pause, Command::Seek(42.5), Command::Audio(12), Command::Subtitle(Some(22)), Command::Subtitle(None), Command::Moment("a1".into()), Command::NextEpisode] {
            linked.tv.tell(command).await.unwrap();
        }
        let told = tv.commands(7).await;
        assert_eq!(told, [json!({"name": "pause"}), json!({"name": "seek", "seconds": 42.5}), json!({"name": "select_audio_track", "trackId": 12}), json!({"name": "select_subtitle_track", "trackId": 22}), json!({"name": "select_subtitle_track"}), json!({"name": "context_action", "value": "a1"}), json!({"name": "play_next"})]);
        let now = until(&mut lan.linked(), |l| l.as_ref().is_some_and(|l| l.playing.state.selected_audio_track_id == Some(12))).await.unwrap();
        assert_eq!((now.playing.state.is_playing, now.playing.position()), (false, 42.5));
        tv.refuse(Some("nothing_playing"));
        assert_eq!(linked.tv.tell(Command::Play).await, Err("The TV did not take it: nothing_playing".into()));
    }

    #[tokio::test]
    async fn of_two_tvs_alike_the_one_that_plays_it_is_picked_and_a_strangers_is_left_alone() {
        let (other, right, stranger) = (FakeTv::start("TV", "home").await, FakeTv::start("TV", "home").await, FakeTv::start("TV", "next door").await);
        other.play("s1", "m1", 5.0);
        right.play("s2", "m2", 9.0);
        stranger.play("s2", "m2", 9.0);
        let (_lan, linked) = followed(&[stranger.clone(), other, right], want("TV", "s2")).await;
        assert_eq!(linked.playing.state.content_id.as_deref(), Some("m2"));
        assert_eq!(stranger.hellos().len(), 0, "one of another server is not even spoken to");
    }

    #[tokio::test]
    async fn a_tv_that_goes_is_let_go_and_one_no_longer_wanted_too() {
        let tv = FakeTv::start("TV", "home").await;
        tv.play("s1", "m1", 5.0);
        let (lan, linked) = followed(std::slice::from_ref(&tv), want("TV", "s1")).await;
        tv.kick();
        until(&mut lan.linked(), Option::is_none).await;
        assert_eq!(linked.tv.tell(Command::Play).await, Err("The TV is gone".into()));

        let (lan, _) = followed(std::slice::from_ref(&tv), want("TV", "s1")).await;
        lan.want(want("TV", "s2"));
        tv.play("s2", "m2", 1.0);
        until(&mut lan.linked(), |l| l.as_ref().is_some_and(|l| l.playing.state.session_id.as_deref() == Some("s2"))).await;
        lan.want(None);
        until(&mut lan.linked(), Option::is_none).await;
        assert_eq!(tv.hellos().len(), 2, "the next title is followed on the same line");
    }

    #[tokio::test]
    async fn the_position_is_news_only_when_it_is_not_where_it_should_be() {
        let tv = FakeTv::start("TV", "home").await;
        tv.play("s1", "m1", 50.0);
        let (lan, _) = followed(std::slice::from_ref(&tv), want("TV", "s1")).await;
        let at = |l: &watch::Receiver<Option<Linked>>| l.borrow().as_ref().map(|l| l.playing.at).unwrap();
        let mut linked = lan.linked();
        let first = at(&linked);
        tv.set("currentTime", json!(50.3));
        tv.set("hasNextEpisode", json!(true));
        until(&mut linked, |l| l.as_ref().is_some_and(|l| l.playing.state.has_next_episode)).await;
        assert_eq!(at(&linked), first, "a third of a second is no jump");
        tv.set("currentTime", json!(80.0));
        until(&mut linked, |l| l.as_ref().is_some_and(|l| l.playing.position() >= 80.0)).await;
    }
}
