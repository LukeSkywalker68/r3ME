//! The boxes that open links in their apps, such as a title to play, and which of them the user is watching.

use crate::inputs::Input;
use r3cui_sdk::api::{Driver, Health, LinkBox, Links};
use r3cui_sdk::infrared::Answer;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Boxes(Mutex<Found>);

#[derive(Default)]
struct Found {
    boxes: Vec<(LinkBox, Arc<dyn Driver>)>,
    /// The input on now.
    input: Option<Input>,
}

fn is_set_up(driver: &dyn Driver) -> bool {
    !matches!(driver.status().borrow().health, Health::NotSetUp | Health::NotPaired)
}

/// Whether an input is called after a box: "SHIELD" for the Nvidia Shield. That a box is a TV tells nothing.
fn is_in(of: &LinkBox, name: &str) -> bool {
    let name = name.to_lowercase();
    of.name.to_lowercase().split(' ').any(|word| word.len() > 2 && name.contains(word))
}

impl Boxes {
    /// Every box there is, with its driver.
    pub(crate) fn set(&self, boxes: Vec<(LinkBox, Arc<dyn Driver>)>) {
        self.0.lock().unwrap().boxes = boxes;
    }

    pub(crate) fn watching(&self, input: Option<&Input>) {
        let mut found = self.0.lock().unwrap();
        if found.input.as_ref() != input {
            found.input = input.cloned();
        }
    }
}

impl Links for Boxes {
    fn boxes(&self) -> Vec<LinkBox> {
        let found = self.0.lock().unwrap();
        let mut ready: Vec<LinkBox> = found.boxes.iter().filter(|(_, d)| is_set_up(d.as_ref())).map(|(b, _)| b.clone()).collect();
        let Some(input) = &found.input else { return ready };
        let only = |which: &dyn Fn(&LinkBox) -> bool| {
            let mut these = (0..ready.len()).filter(|at| which(&ready[*at]));
            these.next().filter(|_| these.next().is_none())
        };
        let watched = only(&|b| input.remote.as_ref() == Some(&b.id)).or_else(|| only(&|b| is_in(b, &input.id) || is_in(b, &input.name)));
        if let Some(at) = watched {
            ready[at].watched = true;
        }
        ready
    }

    fn open(&self, id: &str, link: &str) -> Option<Answer<()>> {
        let driver = self.0.lock().unwrap().boxes.iter().find(|(b, _)| b.id == id).map(|(_, d)| d.clone())?;
        driver.open_link(link)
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
