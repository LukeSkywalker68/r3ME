//! An air conditioner in Home Assistant (a `climate` entity) as r3cui shows one. What is asked for is shown at once, and stands
//! until the device says the same or some time has passed: a press goes there and back over somebody's server.

use crate::protocol::{attribute, domain, service, state};
use crate::state::EntityState;
use crate::{EntityId, HaHandle};
use r3cui_sdk::api::{Climate, ClimateIntent, ClimatePort, port};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

/// How long what was asked for stands against what the device says.
const STANDS: Duration = Duration::from_secs(8);
/// Several presses for the temperature go out as one, this long after the last.
const SETTLES: Duration = Duration::from_millis(600);
/// What to come on with, while nothing is known of before: what one is there for.
const FIRST: &str = "cool";

fn words(s: &EntityState, key: &str) -> Vec<String> {
    s.attr(key).and_then(Value::as_array).map(|all| all.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
}

fn climate_of(s: &EntityState) -> Climate {
    let word = |key| s.attr_str(key).unwrap_or_default().to_string();
    let degrees = |key| s.attr_f64(key).map(|n| n as f32);
    let step = degrees(attribute::TARGET_TEMP_STEP).filter(|step| *step > 0.0).unwrap_or(1.0);
    Climate {
        name: word(attribute::FRIENDLY_NAME),
        there: s.is_available(),
        on: s.is_available() && s.state != state::OFF,
        mode: Some(s.state.clone()).filter(|m| m != state::OFF && s.is_available()).unwrap_or_default(),
        modes: words(s, attribute::HVAC_MODES).into_iter().filter(|m| m != state::OFF).collect(),
        target: degrees(attribute::TEMPERATURE),
        least: degrees(attribute::MIN_TEMP).unwrap_or(16.0),
        most: degrees(attribute::MAX_TEMP).unwrap_or(30.0),
        step,
        now: degrees(attribute::CURRENT_TEMPERATURE),
        humidity: degrees(attribute::CURRENT_HUMIDITY),
        fan: word(attribute::FAN_MODE),
        fans: words(s, attribute::FAN_MODES),
        swing: word(attribute::SWING_MODE),
        swings: words(s, attribute::SWING_MODES),
    }
}

/// What was asked for, each by itself, and since when.
#[derive(Default)]
struct Asked(BTreeMap<&'static str, (Value, Instant)>);

impl Asked {
    fn ask(&mut self, what: &'static str, value: Value) {
        self.0.insert(what, (value, Instant::now()));
    }

    /// `known` with what is asked for in place of what it says, as long as that stands.
    fn over(&mut self, mut known: Climate) -> Climate {
        self.0.retain(|what, (value, since)| {
            let is_so = match *what {
                attribute::HVAC_MODE => *value == json!(if known.on { known.mode.as_str() } else { state::OFF }),
                attribute::TEMPERATURE => known.target.is_some_and(|t| value.as_f64().is_some_and(|v| (v as f32 - t).abs() < 0.05)),
                attribute::FAN_MODE => *value == json!(known.fan),
                _ => *value == json!(known.swing),
            };
            !is_so && since.elapsed() < STANDS
        });
        for (what, (value, _)) in &self.0 {
            let word = || value.as_str().unwrap_or_default().to_string();
            match *what {
                attribute::HVAC_MODE => {
                    known.on = word() != state::OFF;
                    known.mode = if known.on { word() } else { String::new() };
                }
                attribute::TEMPERATURE => known.target = value.as_f64().map(|v| v as f32),
                attribute::FAN_MODE => known.fan = word(),
                _ => known.swing = word(),
            }
        }
        known
    }

    /// When the next of these is over. Those that are go here too: while Home Assistant is away, `over` is not asked.
    fn next_end(&mut self) -> Option<Instant> {
        self.0.retain(|_, (_, since)| since.elapsed() < STANDS);
        self.0.values().map(|(_, since)| *since + STANDS).min()
    }
}

/// The port of the entity `id`, which is among those watched.
pub(crate) fn start(ha: &HaHandle, id: EntityId) -> ClimatePort {
    let (view, intents, port) = port(None);
    tokio::spawn(run(ha.clone(), id, view, intents));
    port
}

async fn run(ha: HaHandle, id: EntityId, view: watch::Sender<Option<Climate>>, mut intents: mpsc::UnboundedReceiver<ClimateIntent>) {
    let mut states = ha.state();
    let (mut asked, mut last_mode, mut settling) = (Asked::default(), String::new(), None::<Instant>);
    loop {
        let known = states.borrow_and_update().entities.get(&id).map(climate_of);
        let shown = known.map(|known| asked.over(known));
        if let Some(on) = shown.as_ref().filter(|c| c.on) {
            last_mode.clone_from(&on.mode);
        }
        view.send_if_modified(|v| std::mem::replace(v, shown.clone()) != shown);
        let due = [settling, asked.next_end()].into_iter().flatten().min().unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
        tokio::select! {
            changed = states.changed() => if changed.is_err() { return },
            intent = intents.recv() => {
                let Some(intent) = intent else { return };
                let Some(c) = shown.filter(|c| c.there) else { continue };
                let (what, value) = match intent {
                    ClimateIntent::On(false) => (attribute::HVAC_MODE, json!(state::OFF)),
                    ClimateIntent::On(true) => {
                        let has = |mode: &str| c.modes.iter().any(|m| m == mode);
                        let mode = if has(&last_mode) { last_mode.clone() } else if has(FIRST) { FIRST.into() } else { c.modes.first().cloned().unwrap_or_default() };
                        (attribute::HVAC_MODE, json!(mode))
                    }
                    ClimateIntent::Mode(mode) => (attribute::HVAC_MODE, json!(mode)),
                    ClimateIntent::Target(to) => {
                        asked.ask(attribute::TEMPERATURE, json!((f64::from(to.clamp(c.least, c.most)) * 10.0).round() / 10.0));
                        settling = Some(Instant::now() + SETTLES);
                        continue;
                    }
                    ClimateIntent::Fan(fan) => (attribute::FAN_MODE, json!(fan)),
                    ClimateIntent::Swing(swing) => (attribute::SWING_MODE, json!(swing)),
                };
                asked.ask(what, value.clone());
                call(&ha, &id, what, value);
            }
            () = tokio::time::sleep_until(due.into()) => {
                if settling.take_if(|at| *at <= Instant::now()).is_some() {
                    if let Some((value, _)) = asked.0.get(attribute::TEMPERATURE) {
                        call(&ha, &id, attribute::TEMPERATURE, value.clone());
                    }
                }
            }
        }
    }
}

fn call(ha: &HaHandle, id: &EntityId, what: &'static str, value: Value) {
    let service = match what {
        attribute::HVAC_MODE => service::SET_HVAC_MODE,
        attribute::TEMPERATURE => service::SET_TEMPERATURE,
        attribute::FAN_MODE => service::SET_FAN_MODE,
        _ => service::SET_SWING_MODE,
    };
    let (ha, id) = (ha.clone(), id.clone());
    tokio::spawn(async move {
        if let Err(e) = ha.call_service(domain::CLIMATE, service, &id, json!({ what: value })).await {
            tracing::warn!("{id} {service}: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{field, HomeAssistant, SPEC};
    use crate::testing::FakeHa;
    use r3cui_sdk::api::{Driver, Target, TargetKind};
    use r3cui_sdk::testing::{entry, until};

    fn daikin(temperature: f64) -> Value {
        json!({ "friendly_name": "Living room", "hvac_modes": ["off", "cool", "dry", "fan_only", "auto"], "min_temp": 16, "max_temp": 32, "target_temp_step": 1.0, "temperature": temperature,
            "current_temperature": 27.5, "current_humidity": 68, "fan_mode": "auto", "fan_modes": ["auto", "low", "high"], "swing_mode": "off", "swing_modes": ["off", "vertical"] })
    }

    async fn calls(fake: &FakeHa, n: usize) -> Vec<(String, Value)> {
        for _ in 0..300 {
            if fake.calls().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        fake.calls().into_iter().map(|(d, s, data)| (format!("{d}.{s}"), data)).collect()
    }

    #[tokio::test]
    async fn an_aircon_is_shown_and_does_what_it_is_told() {
        let fake = FakeHa::start("token").await;
        fake.set_entity("climate.daikin", "cool", daikin(24.0));
        let url = fake.config().url;
        let ha = HomeAssistant::start(&entry(&SPEC, &[(field::URL, &url), (field::TOKEN, "token"), (field::AIRCON, "climate.daikin")]));
        let port = ha.climate().unwrap();
        let mut view = port.view.clone();
        let c = until(&mut view, Option::is_some).await.unwrap();
        assert_eq!((c.name.as_str(), c.on, c.mode.as_str(), c.target, c.now, c.humidity), ("Living room", true, "cool", Some(24.0), Some(27.5), Some(68.0)));
        assert_eq!((c.modes.len(), c.least, c.most, c.fans.len(), c.swing.as_str()), (4, 16.0, 32.0, 3, "off"));
        assert_eq!(ha.targets(TargetKind::Climate).await, [Target { id: "climate.daikin".into(), name: "Living room".into() }]);

        // Shown at once, and sent as one.
        port.send(ClimateIntent::Target(23.0));
        port.send(ClimateIntent::Target(22.0));
        until(&mut view, |c| c.as_ref().is_some_and(|c| c.target == Some(22.0))).await;
        assert!(fake.calls().is_empty(), "there may be more presses");
        assert_eq!(calls(&fake, 1).await, [("climate.set_temperature".to_string(), json!({ "temperature": 22.0 }))]);
        fake.set_entity("climate.daikin", "cool", daikin(22.0));

        port.send(ClimateIntent::Fan("high".into()));
        port.send(ClimateIntent::Swing("vertical".into()));
        port.send(ClimateIntent::Mode("dry".into()));
        port.send(ClimateIntent::On(false));
        let c = until(&mut view, |c| c.as_ref().is_some_and(|c| !c.on)).await.unwrap();
        assert_eq!((c.fan.as_str(), c.swing.as_str(), c.mode.as_str()), ("high", "vertical", ""));
        port.send(ClimateIntent::On(true));
        until(&mut view, |c| c.as_ref().is_some_and(|c| c.on && c.mode == "dry")).await;
        let mut told: Vec<_> = calls(&fake, 6).await[1..].iter().map(|(s, d)| format!("{s} {d}")).collect();
        told.sort();
        assert_eq!(told, [r#"climate.set_fan_mode {"fan_mode":"high"}"#, r#"climate.set_hvac_mode {"hvac_mode":"dry"}"#, r#"climate.set_hvac_mode {"hvac_mode":"dry"}"#, r#"climate.set_hvac_mode {"hvac_mode":"off"}"#, r#"climate.set_swing_mode {"swing_mode":"vertical"}"#]);
    }

    #[tokio::test]
    async fn one_that_is_gone_takes_nothing_and_none_is_there_unless_it_is_picked() {
        let fake = FakeHa::start("token").await;
        fake.set_entity("climate.daikin", "unavailable", json!({ "friendly_name": "Living room" }));
        let url = fake.config().url;
        let ha = HomeAssistant::start(&entry(&SPEC, &[(field::URL, &url), (field::TOKEN, "token"), (field::AIRCON, "climate.daikin")]));
        let port = ha.climate().unwrap();
        let c = until(&mut port.view.clone(), Option::is_some).await.unwrap();
        assert!(!c.there && !c.on);
        port.send(ClimateIntent::On(true));
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(fake.calls().is_empty());
        assert!(HomeAssistant::start(&entry(&SPEC, &[(field::URL, &url), (field::TOKEN, "token")])).climate().is_none());
    }

    #[test]
    fn what_was_asked_for_stands_until_it_is_so() {
        let known = || Climate { there: true, on: true, mode: "cool".into(), target: Some(24.0), ..Climate::default() };
        let mut asked = Asked::default();
        asked.ask(attribute::TEMPERATURE, json!(22.0));
        assert_eq!(asked.over(known()).target, Some(22.0));
        assert_eq!(asked.over(Climate { target: Some(22.0), ..known() }).target, Some(22.0));
        assert_eq!(asked.over(known()).target, Some(24.0), "it was so, and then changed there");

        asked.ask(attribute::TEMPERATURE, json!(22.0));
        assert!(asked.next_end().is_some());
        asked.0.values_mut().for_each(|(_, since)| *since -= STANDS);
        assert_eq!(asked.next_end(), None, "an end that has passed would be waited for again and again");
    }
}
