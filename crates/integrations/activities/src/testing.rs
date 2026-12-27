//! Stand-in for the remote's core, for tests: it has the activities it is given, takes orders, and goes through their
//! steps only as the test says.

use r3cui_sdk::activities::{Activities, Activity, Answer, List, State};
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
    /// Why the next order is refused.
    refusal: Mutex<Option<String>>,
}

impl Default for FakeActivities {
    /// Nothing is listed yet.
    fn default() -> Self {
        Self(Arc::new(Own { list: watch::channel(None).0, orders: watch::channel(Vec::new()).0, presses: watch::channel(Vec::new()).0, buttons: Mutex::default(), refusal: Mutex::default() }))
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
        let all = names.iter().map(|n| Activity { id: n.to_lowercase(), name: n.to_string(), state: State::Off }).collect();
        this.0.list.send_replace(Some(Ok(all)));
        this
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

    pub fn refuse_next(&self, why: &str) {
        *self.0.refusal.lock().unwrap() = Some(why.into());
    }

    /// Waits until `n` orders were taken, and returns them: which, and whether to start it.
    pub async fn orders(&self, n: usize) -> Vec<(String, bool)> {
        at_least(&self.0.orders, n).await
    }

    /// Waits until `n` buttons were pressed, and returns them with the activity they were for.
    pub async fn presses(&self, n: usize) -> Vec<(String, String)> {
        at_least(&self.0.presses, n).await
    }
}

impl Activities for FakeActivities {
    fn list(&self) -> watch::Receiver<List> {
        self.0.list.subscribe()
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
        Box::pin(async move { Ok(any) })
    }
}
