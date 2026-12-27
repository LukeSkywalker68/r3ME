//! The box the user watches: the one a link goes to, such as a title to play in an app there.

use crate::inputs::Input;
use r3cui_sdk::api::{Driver, Health, Links};
use r3cui_sdk::infrared::Answer;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Boxes(Mutex<Found>);

#[derive(Default)]
struct Found {
    boxes: Vec<LinkBox>,
    /// The input on now.
    input: Option<Input>,
}

#[derive(Clone)]
struct LinkBox {
    id: String,
    name: String,
    driver: Arc<dyn Driver>,
}

impl LinkBox {
    fn is_set_up(&self) -> bool {
        !matches!(self.driver.status().borrow().health, Health::NotSetUp | Health::NotPaired)
    }

    /// Whether an input is called after it: "SHIELD" for the Nvidia Shield. That a box is a TV tells nothing.
    fn is_in(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.name.to_lowercase().split(' ').any(|word| word.len() > 2 && name.contains(word))
    }
}

impl Boxes {
    /// Every box there is, by its driver's id and name.
    pub(crate) fn set(&self, boxes: Vec<(String, String, Arc<dyn Driver>)>) {
        self.0.lock().unwrap().boxes = boxes.into_iter().map(|(id, name, driver)| LinkBox { id, name, driver }).collect();
    }

    pub(crate) fn watching(&self, input: Option<&Input>) {
        let mut found = self.0.lock().unwrap();
        if found.input.as_ref() != input {
            found.input = input.cloned();
        }
    }

    /// The one that has the buttons of the input on now, or else the one it is called after, or else the only one. A
    /// title is not to start in another room, so with no telling there is none.
    fn chosen(&self) -> Option<LinkBox> {
        let found = self.0.lock().unwrap();
        let ready: Vec<&LinkBox> = found.boxes.iter().filter(|b| b.is_set_up()).collect();
        let only = |these: Vec<&LinkBox>| if let [one] = these[..] { Some(one.clone()) } else { None };
        let input = found.input.as_ref();
        let has_buttons = |b: &&LinkBox| input.is_some_and(|i| i.remote.as_ref() == Some(&b.id));
        let called = |b: &&LinkBox| input.is_some_and(|i| b.is_in(&i.id) || b.is_in(&i.name));
        let pick = |which: &dyn Fn(&&LinkBox) -> bool| only(ready.iter().copied().filter(|b| which(b)).collect());
        pick(&has_buttons).or_else(|| pick(&called)).or_else(|| only(ready.clone()))
    }
}

impl Links for Boxes {
    fn on(&self) -> Option<String> {
        self.chosen().map(|b| b.name)
    }

    fn open(&self, link: &str) -> Option<Answer<()>> {
        self.chosen()?.driver.open_link(link)
    }
}

#[cfg(test)]
mod tests {
    use crate::config::{Modules, Slot};
    use crate::testing::{Fakes, FAKE_PAIRABLE, FAKE_PLAYER, FAKE_GLOBAL};
    use crate::Host;
    use r3cui_sdk::api::{Health, Status};

    #[tokio::test]
    async fn a_link_goes_to_the_box_the_user_watches_and_to_no_other() {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_GLOBAL.id, Default::default());
        let mut host = Host::new(fakes.registry(), m.clone());
        let links = fakes.get(FAKE_GLOBAL.id).handed_links().expect("handed over as it starts");
        assert!(links.on().is_none() && links.open("app://x").is_none(), "no box");

        m.add_driver(FAKE_PLAYER.id, Default::default());
        host.apply(m.clone());
        let player = fakes.get(FAKE_PLAYER.id);
        assert_eq!(links.on().as_deref(), Some("Fake"), "the only one");
        assert_eq!(links.open("app://1").unwrap().await, Ok(()));
        player.set_status(Status::new(Health::NotPaired));
        assert!(links.on().is_none(), "it cannot be spoken to yet");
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
            links.on()
        };
        assert_eq!(on(&mut host, &den).as_deref(), Some("Pairable"), "it has the input's buttons");
        assert_eq!(on(&mut host, &named).as_deref(), Some("Pairable"), "the input is called after it");
        assert_eq!(links.open("app://2").unwrap().await, Ok(()));
        assert_eq!(on(&mut host, &other), None, "which of the two is not known");
        assert_eq!((player.links_opened(), fakes.get(FAKE_PAIRABLE.id).links_opened()), (vec!["app://1".to_string()], vec!["app://2".to_string()]));
    }
}
