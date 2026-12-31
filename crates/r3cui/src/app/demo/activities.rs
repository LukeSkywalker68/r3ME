//! The demo's activities: their steps switch nothing, and take as long as such steps do. The first try at one of them
//! fails, so that this can be seen too.

use r3cui_sdk::activities::{Activities, Activity, Answer, Device, List, Play, Player, Plays, State, Step};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::AbortHandle;

/// Each with what its steps switch, in order; nothing is a pause.
const MADE_UP: [(&str, &[&str]); 4] = [
    ("Film night", &["Living room TV", "Denon AVR", "", "Nvidia Shield", "Ceiling light"]),
    ("Music", &["Denon AVR", "Eversolo"]),
    ("Play a game", &["Living room TV", "Denon AVR", "PlayStation 5"]),
    ("Watch TV", &["Living room TV", "Denon AVR", "Set-top box"]),
];
/// The one that fails at first, and at which step.
const FAILS: (&str, usize) = ("Play a game", 2);
const STEP: Duration = Duration::from_millis(900);

#[derive(Clone)]
pub(crate) struct Room(Arc<Own>);

struct Own {
    list: watch::Sender<List>,
    players: watch::Sender<Option<Vec<Player>>>,
    under_way: Mutex<Option<AbortHandle>>,
    failed: AtomicBool,
}

impl Default for Room {
    fn default() -> Self {
        let all = MADE_UP.iter().map(|(name, _)| Activity { id: name.to_string(), name: name.to_string(), state: State::Off }).collect();
        Self(Arc::new(Own { list: watch::channel(Some(Ok(all))).0, players: watch::channel(None).0, under_way: Mutex::default(), failed: AtomicBool::new(false) }))
    }
}

impl Room {
    fn put(&self, state: impl Fn(&Activity) -> State) {
        self.0.list.send_modify(|list| {
            if let Some(Ok(all)) = list {
                all.iter_mut().for_each(|a| a.state = state(a));
            }
        });
    }

    fn put_one(&self, id: &str, state: State) {
        self.put(|a| if a.id == id { state.clone() } else { a.state.clone() });
    }

    async fn run(self, id: String, on: bool) {
        let steps = MADE_UP.iter().find(|(name, _)| *name == id).map_or(&[][..], |(_, steps)| *steps);
        for (i, device) in steps.iter().enumerate() {
            let at = Step { index: i as u32 + 1, of: steps.len() as u32, device: device.to_string() };
            self.put_one(&id, State::Running(at.clone()));
            tokio::time::sleep(STEP).await;
            if on && (id.as_str(), i) == FAILS && !self.0.failed.swap(true, Ordering::Relaxed) {
                return self.put_one(&id, State::Failed { at, why: i18n::trf("{} does not answer", &[device]) });
            }
        }
        // They are one group: the one coming on turns off the one that was.
        self.put(|a| match (a.id == id, on) {
            (true, true) => State::On,
            (true, false) | (false, true) => State::Off,
            (false, false) => a.state.clone(),
        });
    }
}

/// What plays in one of them: a game on the console, which tells no more than its name.
fn in_it(id: &str) -> Vec<Player> {
    let console = |title: &str| Player {
        id: "console".into(),
        name: "PlayStation 5".into(),
        plays: Plays::Playing,
        title: title.into(),
        artist: "PS5".into(),
        album: String::new(),
        picture: std::env::var("R3CUI_DEMO_GAME").unwrap_or_default(),
        is_music: false,
        position: Duration::ZERO,
        measured_at: Instant::now(),
        length: Duration::ZERO,
        pauses: false,
        seeks: false,
    };
    if id == "Play a game" { vec![console("Sky Harbour")] } else { Vec::new() }
}

impl Activities for Room {
    fn players(&self) -> watch::Receiver<Option<Vec<Player>>> {
        self.0.players.subscribe()
    }

    fn follow(&self, id: Option<&str>) {
        self.0.players.send_if_modified(|all| {
            let now = id.map(in_it);
            let ids = |of: &Option<Vec<Player>>| of.as_ref().map(|all| all.iter().map(|p| p.id.clone()).collect::<Vec<_>>());
            let is_new = ids(all) != ids(&now);
            if is_new {
                *all = now;
            }
            is_new
        });
    }

    fn play(&self, player: &str, what: Play) -> Answer<()> {
        tracing::info!("demo: {what:?} on {player}");
        Box::pin(async { Ok(()) })
    }

    fn list(&self) -> watch::Receiver<List> {
        self.0.list.subscribe()
    }

    fn edits(&self) -> watch::Receiver<u64> {
        watch::channel(0).1
    }

    fn set(&self, id: &str, on: bool) -> Answer<()> {
        self.put_one(id, State::Asked);
        let run = tokio::spawn(self.clone().run(id.to_string(), on));
        if let Some(before) = self.0.under_way.lock().unwrap().replace(run.abort_handle()) {
            before.abort();
        }
        Box::pin(async { Ok(()) })
    }

    fn press(&self, id: &str, button: &str) -> Answer<bool> {
        tracing::info!("demo: {button} on {id}");
        Box::pin(async { Ok(true) })
    }

    /// Each device has the codes of a set-top box.
    fn devices(&self, id: &str) -> Answer<Vec<Device>> {
        let steps = MADE_UP.iter().find(|(name, _)| *name == id).map_or(&[][..], |(_, steps)| *steps);
        let codes = || (0..10).map(|n| format!("NUMPAD_{n}")).chain(["MENU".into()]).collect();
        let last = steps.last().map(|name| Device { id: name.to_string(), codes: codes(), buttons: vec!["CHANNEL_UP".into()] });
        Box::pin(async { Ok(last.into_iter().collect()) })
    }

    fn send(&self, device: &str, code: &str) -> Answer<()> {
        tracing::info!("demo: {code} to {device}");
        Box::pin(async { Ok(()) })
    }
}
