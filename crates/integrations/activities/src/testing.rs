//! Stand-in for the remote's core, for tests: it has the activities it is given, takes orders, and goes through their
//! steps only as the test says.

use r3cui_sdk::activities::{Activities, Activity, Answer, Device, List, Play, Player, State};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

#[derive(Clone)]
pub struct FakeActivities(Arc<Own>);

struct Own {
    list: watch::Sender<List>,
    orders: watch::Sender<Vec<(String, bool)>>,
    presses: watch::Sender<Vec<(String, String)>>,
    /// What each activity has on which button.
    buttons: Mutex<BTreeMap<String, Vec<&'static str>>>,
    /// What is in each activity, and the codes these were sent.
    devices: Mutex<BTreeMap<String, Vec<Device>>>,
    sent: watch::Sender<Vec<(String, String)>>,
    edits: watch::Sender<u64>,
    /// How long it takes until a press of this button is answered.
    slow: Mutex<Option<(&'static str, Duration)>>,
    /// Why the next order is refused.
    refusal: Mutex<Option<String>>,
    /// The players in each activity, those of the one that is followed, and what they were told.
    in_it: Mutex<BTreeMap<String, Vec<Player>>>,
    followed: watch::Sender<Option<String>>,
    players: watch::Sender<Option<Vec<Player>>>,
    told: watch::Sender<Vec<(String, Play)>>,
}

impl Default for FakeActivities {
    /// Nothing is listed yet.
    fn default() -> Self {
        Self(Arc::new(Own { list: watch::channel(None).0, orders: watch::channel(Vec::new()).0, presses: watch::channel(Vec::new()).0, buttons: Mutex::default(), devices: Mutex::default(), sent: watch::channel(Vec::new()).0, edits: watch::channel(0).0, slow: Mutex::default(), refusal: Mutex::default(), in_it: Mutex::default(), followed: watch::channel(None).0, players: watch::channel(None).0, told: watch::channel(Vec::new()).0 }))
    }
}

async fn at_least<T: Clone>(sent: &watch::Sender<Vec<T>>, n: usize) -> Vec<T> {
    let mut sent = sent.subscribe();
    let all = tokio::time::timeout(Duration::from_secs(5), sent.wait_for(|s| s.len() >= n)).await.expect("in time").expect("open").clone();
    all
}

impl FakeActivities {
    /// Lists these, all off; the id of each is its name in small letters.
    pub fn with(names: &[&str]) -> Self {
        let this = Self::default();
        this.lists(names);
        this
    }

    /// From now on it lists these.
    pub fn lists(&self, names: &[&str]) {
        self.lists_these(&names.iter().map(|n| (n.to_lowercase(), *n)).collect::<Vec<_>>());
    }

    /// The same, each with an id of its own.
    pub fn lists_these(&self, all: &[(String, &str)]) {
        let all = all.iter().map(|(id, name)| Activity { id: id.clone(), name: name.to_string(), state: State::Off }).collect();
        self.0.list.send_replace(Some(Ok(all)));
    }

    /// The core has not said yet what it has.
    pub fn lists_nothing_yet(&self) {
        self.0.list.send_replace(None);
    }

    pub fn list_fails(&self, why: &str) {
        self.0.list.send_replace(Some(Err(why.into())));
    }

    pub fn set_state(&self, id: &str, state: State) {
        self.0.list.send_modify(|list| {
            if let Some(Ok(all)) = list {
                all.iter_mut().filter(|a| a.id == id).for_each(|a| a.state = state.clone());
            }
        });
    }

    fn state(&self, id: &str) -> Option<State> {
        self.0.list.borrow().as_ref()?.as_ref().ok()?.iter().find(|a| a.id == id).map(|a| a.state.clone())
    }

    pub fn put_on(&self, id: &str, buttons: &[&'static str]) {
        self.0.buttons.lock().unwrap().insert(id.into(), buttons.to_vec());
    }

    /// What is in it from now on. One that is told of is `edited`.
    pub fn has(&self, id: &str, devices: Vec<Device>) {
        self.0.devices.lock().unwrap().insert(id.into(), devices);
    }

    pub fn edited(&self) {
        self.0.edits.send_modify(|n| *n += 1);
    }

    pub fn is_slow(&self, button: &'static str, takes: Duration) {
        *self.0.slow.lock().unwrap() = Some((button, takes));
    }

    pub fn refuse_next(&self, why: &str) {
        *self.0.refusal.lock().unwrap() = Some(why.into());
    }

    /// These are the players in it from now on.
    pub fn plays(&self, id: &str, players: Vec<Player>) {
        self.0.in_it.lock().unwrap().insert(id.into(), players.clone());
        if self.0.followed.borrow().as_deref() == Some(id) {
            self.0.players.send_replace(Some(players));
        }
    }

    /// Whose players are followed.
    pub fn followed(&self) -> watch::Receiver<Option<String>> {
        self.0.followed.subscribe()
    }

    /// Waits until players were told `n` things, and returns them.
    pub async fn told(&self, n: usize) -> Vec<(String, Play)> {
        at_least(&self.0.told, n).await
    }

    /// Waits until `n` orders were taken, and returns them: which, and whether to start it.
    pub async fn orders(&self, n: usize) -> Vec<(String, bool)> {
        at_least(&self.0.orders, n).await
    }

    /// Waits until `n` buttons were pressed, and returns them with the activity they were for.
    pub async fn presses(&self, n: usize) -> Vec<(String, String)> {
        at_least(&self.0.presses, n).await
    }

    /// Waits until `n` codes were sent, and returns them with the device each was for.
    pub async fn sent(&self, n: usize) -> Vec<(String, String)> {
        at_least(&self.0.sent, n).await
    }
}

impl Activities for FakeActivities {
    fn players(&self) -> watch::Receiver<Option<Vec<Player>>> {
        self.0.players.subscribe()
    }

    fn follow(&self, id: Option<&str>) {
        if self.0.followed.borrow().as_deref() != id {
            self.0.followed.send_replace(id.map(str::to_string));
            self.0.players.send_replace(id.map(|id| self.0.in_it.lock().unwrap().get(id).cloned().unwrap_or_default()));
        }
    }

    fn play(&self, player: &str, what: Play) -> Answer<()> {
        self.0.told.send_modify(|t| t.push((player.into(), what)));
        Box::pin(async { Ok(()) })
    }

    fn list(&self) -> watch::Receiver<List> {
        self.0.list.subscribe()
    }

    fn edits(&self) -> watch::Receiver<u64> {
        self.0.edits.subscribe()
    }

    fn set(&self, id: &str, on: bool) -> Answer<()> {
        let (this, id, before) = (self.clone(), id.to_string(), self.state(id));
        self.0.orders.send_modify(|o| o.push((id.clone(), on)));
        self.set_state(&id, State::Asked);
        Box::pin(async move {
            let refusal = this.0.refusal.lock().unwrap().take();
            match refusal {
                Some(why) => {
                    this.set_state(&id, before.unwrap_or_default());
                    Err(why)
                }
                None => Ok(()),
            }
        })
    }

    fn press(&self, id: &str, button: &str) -> Answer<bool> {
        self.0.presses.send_modify(|p| p.push((id.into(), button.into())));
        let any = self.0.buttons.lock().unwrap().get(id).is_some_and(|b| b.contains(&button));
        let takes = self.0.slow.lock().unwrap().filter(|(slow, _)| *slow == button).map(|(_, takes)| takes);
        Box::pin(async move {
            if let Some(takes) = takes {
                tokio::time::sleep(takes).await;
            }
            Ok(any)
        })
    }

    fn devices(&self, id: &str) -> Answer<Vec<Device>> {
        let all = self.0.devices.lock().unwrap().get(id).cloned().unwrap_or_default();
        Box::pin(async move { Ok(all) })
    }

    fn send(&self, device: &str, code: &str) -> Answer<()> {
        // One that is in no activity was removed.
        let there = self.0.devices.lock().unwrap().values().flatten().any(|d| d.id == device);
        if there {
            self.0.sent.send_modify(|s| s.push((device.into(), code.into())));
        }
        Box::pin(async move { there.then_some(()).ok_or_else(|| "It is no longer there".to_string()) })
    }
}
