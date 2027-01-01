//! The AV receiver as its page has it: all of it from the one driver that tells of its sound, whatever global control uses.

use crate::{Binding, Host};
use r3cui_sdk::api::{Driver, Health, PowerIntent, Sound, SourceIntent, Sources, Volume, VolumeIntent};
use std::sync::Arc;
use tokio::sync::watch;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Amp {
    pub name: String,
    pub icon: &'static str,
    /// It answers.
    pub there: bool,
    pub on: bool,
    pub sound: Sound,
    pub volume: Option<Volume>,
    pub sources: Option<Sources>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AmpIntent {
    /// One of its commands: a sound mode or a preset.
    Run(String),
    Input(String),
    /// Only up and down: a finger on a bar would be a jump.
    Louder(bool),
    TurnOn,
}

/// Its volume, its inputs and its power are its own, and need no target.
const OWN: &str = "";

impl Host {
    /// The first driver that is one.
    fn amp_driver(&self) -> Option<(&String, &Arc<dyn Driver>, watch::Receiver<Sound>)> {
        self.drivers().find_map(|(id, driver)| Some((id, driver, driver.sound()?)))
    }

    pub fn amp(&self) -> Option<Amp> {
        let (id, driver, sound) = self.amp_driver()?;
        let sound = sound.borrow().clone();
        Some(Amp {
            name: self.name_of(id),
            icon: driver.spec().icon,
            there: driver.status().borrow().health == Health::Up,
            // Until it has said that it is off, there is nothing to turn on.
            on: driver.power(OWN).and_then(|port| port.get()).is_none_or(|power| power.on),
            sound,
            volume: driver.volume(OWN).and_then(|port| port.get()),
            sources: driver.source(OWN).and_then(|port| port.get()),
        })
    }

    pub fn tell_amp(&self, intent: AmpIntent) {
        let Some((id, driver, _)) = self.amp_driver() else { return };
        match intent {
            AmpIntent::Run(target) => drop(self.run(&Binding { driver: id.clone(), target })),
            AmpIntent::Input(name) => drop(driver.source(OWN).map(|port| port.send(SourceIntent::Select(name)))),
            AmpIntent::Louder(yes) => drop(driver.volume(OWN).map(|port| port.send(if yes { VolumeIntent::Up } else { VolumeIntent::Down }))),
            AmpIntent::TurnOn => drop(driver.power(OWN).map(|port| port.send(PowerIntent::Set(true)))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Fakes, FAKE_GLOBAL, FAKE_PLAYER};
    use crate::{Modules, Role};
    use r3cui_sdk::api::{Power, Status};

    #[tokio::test]
    async fn the_receivers_page_is_about_the_receiver_and_not_what_global_control_uses() {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_GLOBAL.id, Default::default());
        m.add_driver(FAKE_PLAYER.id, Default::default());
        m.bind(Role::Volume, Some(Binding { driver: FAKE_GLOBAL.id.into(), target: "tv".into() }));
        let host = Host::new(fakes.registry(), m);
        assert_eq!(host.amp(), None, "nobody tells of a sound");
        host.tell_amp(AmpIntent::TurnOn);
        let amp = fakes.get(FAKE_PLAYER.id);
        amp.set_sound(Sound { now: "Dolby Atmos".into(), ..Sound::default() });
        let shown = host.amp().unwrap();
        assert_eq!((shown.name.as_str(), shown.there, shown.on, shown.sound.now.as_str()), (FAKE_PLAYER.name, false, true, "Dolby Atmos"));
        amp.set_status(Status::new(Health::Up));
        amp.set_power(Power { on: false });
        amp.set_volume(Volume { level: 40, max: 98, muted: false, floor_db: None, blind: false });
        let shown = host.amp().unwrap();
        assert_eq!((shown.there, shown.on, shown.volume.map(|v| v.level)), (true, false, Some(40)));
        for intent in [AmpIntent::TurnOn, AmpIntent::Louder(true), AmpIntent::Louder(false), AmpIntent::Input("TV".into()), AmpIntent::Run("command.sound.movie".into())] {
            host.tell_amp(intent);
        }
        assert_eq!((amp.power_intents(), amp.volume_intents()), (vec![PowerIntent::Set(true)], vec![VolumeIntent::Up, VolumeIntent::Down]));
        assert_eq!((amp.source_intents(), amp.activated()), (vec![SourceIntent::Select("TV".into())], vec!["command.sound.movie".to_string()]));
        assert!(fakes.get(FAKE_GLOBAL.id).volume_intents().is_empty());
    }
}
