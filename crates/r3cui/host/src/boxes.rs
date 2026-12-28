//! The boxes that open links in their apps, such as a title to play: which of them the user is watching, and what they show
//! for a driver whose app says nothing of itself.

use crate::inputs::Input;
use r3cui_sdk::api::{App, Driver, Health, LinkBox, Links, RemoteKey, Showing};
use r3cui_sdk::infrared::Answer;
use r3cui_sdk::spot::is_called_after;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// How many look at each box, by its id.
type Lookers = BTreeMap<String, usize>;

#[derive(Default)]
pub(crate) struct Boxes {
    found: Mutex<Found>,
    lookers: Arc<watch::Sender<Lookers>>,
}

#[derive(Default)]
struct Found {
    boxes: Vec<(LinkBox, Arc<dyn Driver>)>,
    /// The input on now.
    input: Option<Input>,
}

/// One that looks at a box, until dropped.
struct Looker {
    id: String,
    lookers: Arc<watch::Sender<Lookers>>,
}

impl Drop for Looker {
    fn drop(&mut self) {
        self.lookers.send_modify(|all| {
            if let Some(n) = all.get_mut(&self.id) {
                *n -= 1;
            }
            all.retain(|_, n| *n > 0);
        });
    }
}

fn is_set_up(driver: &dyn Driver) -> bool {
    !matches!(driver.status().borrow().health, Health::NotSetUp | Health::NotPaired)
}

impl Boxes {
    /// Every box there is, with its driver.
    pub(crate) fn set(&self, boxes: Vec<(LinkBox, Arc<dyn Driver>)>) {
        self.found.lock().unwrap().boxes = boxes;
    }

    pub(crate) fn watching(&self, input: Option<&Input>) {
        let mut found = self.found.lock().unwrap();
        if found.input.as_ref() != input {
            found.input = input.cloned();
        }
    }

    pub(crate) fn looked_at(&self) -> watch::Receiver<Lookers> {
        self.lookers.subscribe()
    }

    fn driver(&self, id: &str) -> Option<Arc<dyn Driver>> {
        self.found.lock().unwrap().boxes.iter().find(|(b, _)| b.id == id).map(|(_, d)| d.clone())
    }
}

impl Links for Boxes {
    fn boxes(&self) -> Vec<LinkBox> {
        let found = self.found.lock().unwrap();
        let mut ready: Vec<LinkBox> = found.boxes.iter().filter(|(_, d)| is_set_up(d.as_ref())).map(|(b, _)| b.clone()).collect();
        let Some(input) = &found.input else { return ready };
        let only = |which: &dyn Fn(&LinkBox) -> bool| {
            let mut these = (0..ready.len()).filter(|at| which(&ready[*at]));
            these.next().filter(|_| these.next().is_none())
        };
        let has = |slot: &Option<String>, b: &LinkBox| slot.as_ref() == Some(&b.id);
        let called = |b: &LinkBox| is_called_after(&input.id, &b.name) || is_called_after(&input.name, &b.name);
        let watched = only(&|b| has(&input.remote, b)).or_else(|| only(&|b| has(&input.ui, b))).or_else(|| only(&called));
        if let Some(at) = watched {
            ready[at].watched = true;
        }
        ready
    }

    fn open(&self, id: &str, link: &str) -> Option<Answer<()>> {
        self.driver(id)?.open_link(link)
    }

    fn front(&self, id: &str) -> Option<App> {
        self.driver(id)?.ui()?.view.borrow().app.clone()
    }

    fn look(&self, id: &str) -> Option<Showing> {
        let stage = self.driver(id)?.ui()?.view;
        let looker = Looker { id: id.into(), lookers: self.lookers.clone() };
        self.lookers.send_modify(|all| *all.entry(id.to_string()).or_default() += 1);
        Some(Showing { stage, held: Box::new(looker) })
    }

    fn press(&self, id: &str, key: RemoteKey) -> bool {
        self.driver(id).and_then(|d| d.remote()).is_some_and(|keys| keys.send(key).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use crate::config::{Modules, Slot};
    use crate::testing::{Fakes, FAKE_GLOBAL, FAKE_PAIRABLE, FAKE_PLAYER};
    use crate::Host;
    use r3cui_sdk::api::{Health, Status};

    #[tokio::test]
    async fn the_boxes_that_can_be_told_are_there_and_the_one_watched_is_known() {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_GLOBAL.id, Default::default());
        let mut host = Host::new(fakes.registry(), m.clone());
        let links = fakes.get(FAKE_GLOBAL.id).handed_links().expect("handed over as it starts");
        assert!(links.boxes().is_empty() && links.open(FAKE_PLAYER.id, "app://x").is_none(), "no box");

        m.add_driver(FAKE_PLAYER.id, Default::default());
        host.apply(m.clone());
        let player = fakes.get(FAKE_PLAYER.id);
        let names = || links.boxes().into_iter().map(|b| (b.name, b.watched)).collect::<Vec<_>>();
        assert_eq!(names(), [("Fake".to_string(), false)]);
        assert_eq!(links.open(FAKE_PLAYER.id, "app://1").unwrap().await, Ok(()));
        player.set_status(Status::new(Health::NotPaired));
        assert!(links.boxes().is_empty(), "it cannot be spoken to yet");
        player.set_status(Status::new(Health::Up));

        m.add_driver(FAKE_PAIRABLE.id, Default::default());
        let den = m.add_input("Den", Some(FAKE_PAIRABLE.id.into()), None).unwrap();
        let named = m.add_input("PAIRABLE 4K", None, None).unwrap();
        let other = m.add_input("Tuner", None, None).unwrap();
        m.set_slot(&other, Slot::Ui, Some(FAKE_GLOBAL.id.into()));
        host.apply(m);
        let on = |host: &mut Host, input: &str| {
            let input = host.current(input);
            host.show(input.as_ref(), true);
            links.boxes().into_iter().filter(|b| b.watched).map(|b| b.name).collect::<Vec<_>>()
        };
        assert_eq!(on(&mut host, &den), ["Pairable"], "it has the input's buttons");
        assert_eq!(on(&mut host, &named), ["Pairable"], "the input is called after it");
        assert_eq!(links.open(FAKE_PAIRABLE.id, "app://2").unwrap().await, Ok(()));
        assert!(on(&mut host, &other).is_empty(), "which of the two is not known");
        assert_eq!((names().len(), player.links_opened(), fakes.get(FAKE_PAIRABLE.id).links_opened()), (2, vec!["app://1".to_string()], vec!["app://2".to_string()]));
    }
}
