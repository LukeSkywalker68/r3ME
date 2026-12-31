//! The lights in Home Assistant (`light` entities), all of them but those the user leaves out. What is asked for is shown at
//! once, and stands until the lamp says the same or some time has passed: many lamps are reached over somebody's server, and
//! say late what they do.

use crate::driver::Watched;
use crate::protocol::{attribute, color_mode, domain, service, state};
use crate::state::{EntityState, Link};
use crate::{EntityId, HaHandle};
use r3cui_sdk::api::{port, Light, LightIntent, LightsIntent, LightsPort, Rgb};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::future::Future;
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

/// How long what was asked for stands against what the lamp says.
const STANDS: Duration = Duration::from_secs(8);
/// And how long at least. As it is told, the lamp may still say what it did before something else that is on its way to it, and
/// that may just be the same.
const AT_LEAST: Duration = Duration::from_secs(1);
/// A finger that slides over the brightness, or the whites, is heard this long after it rests.
const SETTLES: Duration = Duration::from_millis(200);
/// Which lights there are is asked again no sooner than this, as the remote comes back to Home Assistant.
const AGAIN: Duration = Duration::from_secs(3600);
/// If they could not be told, sooner.
const SOON: Duration = Duration::from_secs(20);
/// The whites of a lamp that does not say which it has.
const WHITES: (u16, u16) = (2700, 6500);

fn words(s: &EntityState, key: &str) -> Vec<String> {
    s.attr(key).and_then(Value::as_array).map(|all| all.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
}

fn kelvin(s: &EntityState, key: &str) -> Option<u16> {
    s.attr_f64(key).filter(|k| (1000.0..=20000.0).contains(k)).map(|k| k.round() as u16)
}

fn rgb(s: &EntityState) -> Option<Rgb> {
    let all = s.attr(attribute::RGB_COLOR)?.as_array()?;
    let of = |i: usize| Some(all.get(i)?.as_f64()?.clamp(0.0, 255.0) as u8);
    Some((of(0)?, of(1)?, of(2)?))
}

/// Some name the lack of an effect like one.
fn is_effect(name: &str) -> bool {
    !name.is_empty() && !["off", "none"].iter().any(|none| name.eq_ignore_ascii_case(none))
}

fn light_of(id: &EntityId, s: &EntityState) -> Light {
    let (there, on) = (s.is_available(), s.state == state::ON);
    let modes = words(s, attribute::SUPPORTED_COLOR_MODES);
    let brightness = s.attr_f64(attribute::BRIGHTNESS).filter(|_| on);
    let dims = if modes.is_empty() { brightness.is_some() } else { modes.iter().any(|m| ![color_mode::ONOFF, color_mode::UNKNOWN].contains(&m.as_str())) };
    let whites = modes.iter().any(|m| m == color_mode::COLOR_TEMP).then(|| {
        let ends = (kelvin(s, attribute::MIN_COLOR_TEMP_KELVIN).unwrap_or(WHITES.0), kelvin(s, attribute::MAX_COLOR_TEMP_KELVIN).unwrap_or(WHITES.1));
        if ends.0 < ends.1 { ends } else { WHITES }
    });
    let effect = s.attr_str(attribute::EFFECT).filter(|e| on && is_effect(e)).unwrap_or_default().to_string();
    let white = kelvin(s, attribute::COLOR_TEMP_KELVIN).filter(|_| on && effect.is_empty() && s.attr_str(attribute::COLOR_MODE) == Some(color_mode::COLOR_TEMP));
    Light {
        id: id.as_str().into(),
        name: s.friendly_name().unwrap_or(id.as_str()).into(),
        there,
        on,
        level: match brightness {
            // As dark as it gets is still on.
            Some(b) => ((b / 2.55).round() as u8).clamp(1, 100),
            None if on => 100,
            None => 0,
        },
        dims,
        colour: white.map(Light::white_of).or_else(|| rgb(s)).filter(|_| on),
        colours: modes.iter().any(|m| color_mode::COLOURS.contains(&m.as_str())),
        whites,
        white,
        effects: words(s, attribute::EFFECT_LIST).into_iter().filter(|e| is_effect(e)).collect(),
        effect,
        group: false,
    }
}

/// What was asked of one lamp, and since when.
#[derive(Default)]
struct Asked {
    on: Option<(bool, Instant)>,
    level: Option<(u8, Instant)>,
    /// A colour, a white or an effect: each takes the place of the others.
    look: Option<(LightIntent, Instant)>,
    /// Its brightness, or its white, is to be sent then.
    level_due: Option<Instant>,
    white_due: Option<Instant>,
}

fn is_near(a: Rgb, b: Rgb) -> bool {
    [(a.0, b.0), (a.1, b.1), (a.2, b.2)].iter().all(|(a, b)| a.abs_diff(*b) <= 12)
}

impl Asked {
    fn ask(&mut self, what: &LightIntent) {
        let now = Instant::now();
        match what {
            LightIntent::On(false) | LightIntent::Level(0) => *self = Self { on: Some((false, now)), ..Self::default() },
            LightIntent::On(true) => self.on = Some((true, now)),
            LightIntent::Level(level) => (self.on, self.level, self.level_due) = (Some((true, now)), Some(((*level).min(100), now)), Some(now + SETTLES)),
            look => {
                (self.on, self.look) = (Some((true, now)), Some((look.clone(), now)));
                self.white_due = matches!(look, LightIntent::White(_)).then(|| now + SETTLES);
            }
        }
    }

    /// `known` with what is asked for in place of what it says, as long as that stands.
    fn over(&mut self, mut known: Light) -> Light {
        let is_over = |since: &Instant, is_so: bool| since.elapsed() >= if is_so { AT_LEAST } else { STANDS };
        self.on.take_if(|(on, since)| is_over(since, *on == known.on));
        self.level.take_if(|(level, since)| is_over(since, known.on && level.abs_diff(known.level) <= 1));
        self.look.take_if(|(look, since)| {
            let is_so = known.on && match look {
                LightIntent::Colour(c) => known.white.is_none() && known.effect.is_empty() && known.colour.is_some_and(|k| is_near(k, *c)),
                // A lamp counts its whites in steps.
                LightIntent::White(k) => known.white.is_some_and(|now| now.abs_diff(*k) <= *k / 25),
                LightIntent::Effect(e) => known.effect == *e,
                _ => true,
            };
            is_over(since, is_so)
        });
        if !known.there {
            return known;
        }
        match self.on {
            Some((false, _)) => return Light { on: false, level: 0, colour: None, white: None, effect: String::new(), ..known },
            Some((true, _)) => known.on = true,
            None => {}
        }
        if let Some((level, _)) = self.level {
            known.level = level;
        } else if known.on && known.level == 0 {
            known.level = 100;
        }
        match &self.look {
            Some((LightIntent::Colour(c), _)) => (known.colour, known.white, known.effect) = (Some(*c), None, String::new()),
            Some((LightIntent::White(k), _)) => (known.colour, known.white, known.effect) = (Some(Light::white_of(*k)), Some(*k), String::new()),
            Some((LightIntent::Effect(e), _)) => (known.white, known.effect) = (None, e.clone()),
            _ => {}
        }
        known
    }

    fn next(&self) -> Option<Instant> {
        let asked = [self.on.map(|a| a.1), self.level.map(|a| a.1), self.look.as_ref().map(|a| a.1)];
        let looks_again = |since: Instant| since + if since.elapsed() < AT_LEAST { AT_LEAST } else { STANDS };
        asked.into_iter().flatten().map(looks_again).chain(self.level_due).chain(self.white_due).min()
    }
}

/// The port of all the lights but those `left_out`, by their ids.
pub(crate) fn start(ha: &HaHandle, watched: Watched, left_out: Vec<String>) -> LightsPort {
    let (view, intents, port) = port(None);
    tokio::spawn(run(ha.clone(), watched, left_out, view, intents));
    port
}

/// The lights there are, by their names, and what they last said.
type All = Vec<(EntityId, EntityState)>;

async fn run(ha: HaHandle, watched: Watched, left_out: Vec<String>, view: watch::Sender<Option<Vec<Light>>>, mut intents: mpsc::UnboundedReceiver<LightsIntent>) {
    let mut states = ha.state();
    let (listed, mut lists) = mpsc::unbounded_channel::<Option<All>>();
    let (mut all, mut asked, mut look_at): (Option<All>, BTreeMap<EntityId, Asked>, Option<Instant>) = (None, BTreeMap::new(), Some(Instant::now()));
    let mut looking = false;
    loop {
        let up = {
            let now = states.borrow_and_update();
            let up = now.link == Link::Up;
            for (id, s) in all.iter_mut().flatten().filter(|_| up) {
                if let Some(new) = now.entities.get(id).filter(|new| *new != s) {
                    s.clone_from(new);
                }
            }
            up
        };
        if up && !looking && look_at.is_some_and(|at| at <= Instant::now()) {
            looking = true;
            let (ha, listed, left_out) = (ha.clone(), listed.clone(), left_out.clone());
            tokio::spawn(async move {
                let found = ha.states().await.map_err(|e| tracing::warn!("home assistant's lights: {e}")).ok();
                let _ = listed.send(found.map(|all| lights_of(all, &left_out)));
            });
        }
        let shown: Option<Vec<Light>> = all.as_ref().map(|all| {
            let known = |(id, s): &(EntityId, EntityState)| {
                let light = light_of(id, s);
                let light = Light { there: light.there && up, ..light };
                asked.get_mut(id).map(|a| a.over(light.clone())).unwrap_or(light)
            };
            with_groups(all, all.iter().map(known).collect())
        });
        view.send_if_modified(|v| *v != shown && { v.clone_from(&shown); true });
        let due = asked.values().filter_map(Asked::next).chain(look_at.filter(|_| up && !looking)).min().unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
        tokio::select! {
            changed = states.changed() => if changed.is_err() { return },
            Some(found) = lists.recv() => {
                looking = false;
                look_at = Some(Instant::now() + if found.is_some() { AGAIN } else { SOON });
                if let Some(found) = found {
                    watched.add(found.iter().map(|(id, _)| id.clone()));
                    all = Some(found);
                }
            }
            intent = intents.recv() => {
                let Some(LightsIntent { of, what }) = intent else { return };
                let there = |id: &&EntityId| shown.iter().flatten().any(|l| l.there && l.id == id.as_str() && of.contains(&l.id));
                let of: Vec<EntityId> = all.iter().flatten().map(|(id, _)| id).filter(there).cloned().collect();
                if of.is_empty() {
                    continue;
                }
                of.iter().for_each(|id| asked.entry(id.clone()).or_default().ask(&what));
                if !matches!(what, LightIntent::Level(1..) | LightIntent::White(_)) {
                    tell(&ha, of, what).await;
                }
            }
            () = tokio::time::sleep_until(due.into()) => {
                // Those that are to be alike are told together.
                let (mut levels, mut whites) = (BTreeMap::<u8, Vec<EntityId>>::new(), BTreeMap::<u16, Vec<EntityId>>::new());
                for (id, asked) in &mut asked {
                    let is_due = |due: &mut Option<Instant>| due.take_if(|at| *at <= Instant::now()).is_some();
                    if let (true, Some((level, _))) = (is_due(&mut asked.level_due), asked.level) {
                        levels.entry(level).or_default().push(id.clone());
                    }
                    if let (true, Some((LightIntent::White(kelvin), _))) = (is_due(&mut asked.white_due), &asked.look) {
                        whites.entry(*kelvin).or_default().push(id.clone());
                    }
                }
                for (kelvin, of) in whites {
                    tell(&ha, of, LightIntent::White(kelvin)).await;
                }
                for (level, of) in levels {
                    tell(&ha, of, LightIntent::Level(level)).await;
                }
            }
        }
        // A lamp that is not listed any more says nothing that would end it.
        asked.retain(|id, a| a.next().is_some() && all.iter().flatten().any(|(listed, _)| listed == id));
    }
}

/// The lights among `all`, by their names.
fn lights_of(all: Vec<(EntityId, EntityState)>, left_out: &[String]) -> All {
    let mut lights: All = all.into_iter().filter(|(id, _)| id.domain() == domain::LIGHT && !left_out.iter().any(|out| out == id.as_str())).collect();
    lights.sort_by_key(|(id, s)| s.friendly_name().unwrap_or(id.as_str()).to_lowercase());
    lights
}

/// Marks those that switch others which are listed too.
fn with_groups(all: &All, mut lights: Vec<Light>) -> Vec<Light> {
    for ((id, s), light) in all.iter().zip(&mut lights) {
        light.group = words(s, attribute::ENTITY_ID).iter().any(|member| member != id.as_str() && all.iter().any(|(other, _)| other.as_str() == member));
    }
    lights
}

/// Sends that off, before this returns: what is told next comes after it. How it went is heard later.
async fn tell(ha: &HaHandle, of: Vec<EntityId>, what: LightIntent) {
    let (service, data) = match what {
        LightIntent::On(false) | LightIntent::Level(0) => (service::TURN_OFF, Value::Null),
        LightIntent::On(true) => (service::TURN_ON, Value::Null),
        LightIntent::Level(level) => (service::TURN_ON, json!({ attribute::BRIGHTNESS_PCT: level })),
        LightIntent::Colour((r, g, b)) => (service::TURN_ON, json!({ attribute::RGB_COLOR: [r, g, b] })),
        LightIntent::White(k) => (service::TURN_ON, json!({ attribute::COLOR_TEMP_KELVIN: k })),
        LightIntent::Effect(name) => (service::TURN_ON, json!({ attribute::EFFECT: name })),
    };
    let ha = ha.clone();
    let mut call = Box::pin(async move {
        if let Err(e) = ha.call_service(domain::LIGHT, service, &of, data).await {
            tracing::warn!("{} lights, {service}: {e}", of.len());
        }
    });
    if std::future::poll_fn(|cx| Poll::Ready(call.as_mut().poll(cx))).await.is_pending() {
        tokio::spawn(call);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{field, HomeAssistant, SPEC};
    use crate::testing::FakeHa;
    use r3cui_sdk::api::{Driver, Target, TargetKind};
    use r3cui_sdk::testing::{entry, until};

    /// A lamp that does all: a strip at 60 %, in purple.
    fn strip() -> Value {
        json!({ "friendly_name": "TV backlight", "supported_color_modes": ["color_temp", "rgb"], "color_mode": "rgb", "brightness": 153, "rgb_color": [183, 139, 232],
            "min_color_temp_kelvin": 2000, "max_color_temp_kelvin": 9000, "effect_list": ["off", "Sunset", "Aurora"], "effect": "off" })
    }

    async fn set() -> (FakeHa, String) {
        let fake = FakeHa::start("token").await;
        fake.set_entity("light.strip", "on", strip());
        fake.set_entity("light.desk", "off", json!({ "friendly_name": "Desk lamp", "supported_color_modes": ["brightness"], "color_mode": null, "brightness": null }));
        fake.set_entity("light.keys", "off", json!({ "friendly_name": "Remote keys", "supported_color_modes": ["onoff"] }));
        fake.set_entity("sensor.power", "12", json!({ "friendly_name": "Power" }));
        let url = fake.config().url;
        (fake, url)
    }

    fn start(url: &str, left_out: &str) -> HomeAssistant {
        HomeAssistant::start(&entry(&SPEC, &[(field::URL, url), (field::TOKEN, "token"), (field::NOT_LISTED, left_out)]))
    }

    fn named<'a>(all: &'a Option<Vec<Light>>, name: &str) -> &'a Light {
        all.iter().flatten().find(|l| l.name == name).unwrap_or_else(|| panic!("no {name}"))
    }

    async fn calls(fake: &FakeHa, n: usize) -> Vec<String> {
        for _ in 0..300 {
            if fake.calls().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        fake.calls().into_iter().map(|(d, s, data)| format!("{d}.{s} {data}")).collect()
    }

    #[tokio::test]
    async fn the_lights_are_listed_with_what_each_can_do() {
        let (fake, url) = set().await;
        let ha = start(&url, "light.keys");
        let mut view = ha.lights().unwrap().view;
        let all = until(&mut view, Option::is_some).await;
        assert_eq!(all.iter().flatten().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Desk lamp", "TV backlight"], "by their names, and without the one left out");
        let (desk, strip) = (named(&all, "Desk lamp"), named(&all, "TV backlight"));
        assert_eq!((desk.there, desk.on, desk.level, desk.dims, desk.colours, desk.whites), (true, false, 0, true, false, None));
        assert_eq!((strip.on, strip.level, strip.colour, strip.colours, strip.whites), (true, 60, Some((183, 139, 232)), true, Some((2000, 9000))));
        assert_eq!((strip.effect.as_str(), strip.effects.clone()), ("", vec!["Sunset".to_string(), "Aurora".into()]), "off is no effect");
        // Somebody else switches them.
        fake.set_entity("light.desk", "on", json!({ "friendly_name": "Desk lamp", "supported_color_modes": ["brightness"], "color_mode": "brightness", "brightness": 1 }));
        let all = until(&mut view, |v| named(v, "Desk lamp").on).await;
        assert_eq!(named(&all, "Desk lamp").level, 1);
        fake.set_entity("light.strip", "unavailable", json!({ "friendly_name": "TV backlight" }));
        until(&mut view, |v| !named(v, "TV backlight").there).await;
        // To pick from, there are all of them.
        let all = ha.targets(TargetKind::Light).await;
        assert_eq!(all.len(), 3);
        assert!(all.contains(&Target { id: "light.keys".into(), name: "Remote keys".into() }));
    }

    #[tokio::test]
    async fn what_is_asked_for_is_shown_at_once_and_a_finger_is_heard_as_it_rests() {
        let (fake, url) = set().await;
        let ha = start(&url, "");
        let port = ha.lights().unwrap();
        let mut view = port.view.clone();
        until(&mut view, Option::is_some).await;
        let ask = |of: &[&str], what: LightIntent| port.send(LightsIntent { of: of.iter().map(|id| id.to_string()).collect(), what });
        for level in [55, 40, 25] {
            ask(&["light.strip"], LightIntent::Level(level));
        }
        until(&mut view, |v| named(v, "TV backlight").level == 25).await;
        assert!(fake.calls().is_empty(), "it is on its way still");
        assert_eq!(calls(&fake, 1).await, [r#"light.turn_on {"brightness_pct":25}"#]);
        ask(&["light.strip"], LightIntent::Colour((60, 200, 255)));
        until(&mut view, |v| named(v, "TV backlight").colour == Some((60, 200, 255))).await;
        for kelvin in [2700, 2900, 3200] {
            ask(&["light.strip"], LightIntent::White(kelvin));
        }
        let all = until(&mut view, |v| named(v, "TV backlight").white == Some(3200)).await;
        assert_eq!(named(&all, "TV backlight").colour, Some(Light::white_of(3200)));
        assert_eq!(calls(&fake, 3).await.len(), 3, "one white, however far the finger went");
        // A brightness that is still to be sent is not lost to what comes after it.
        ask(&["light.strip"], LightIntent::Level(30));
        ask(&["light.strip"], LightIntent::Effect("Aurora".into()));
        let all = until(&mut view, |v| named(v, "TV backlight").effect == "Aurora").await;
        assert_eq!((named(&all, "TV backlight").white, named(&all, "TV backlight").level), (None, 30));
        assert_eq!(calls(&fake, 5).await[1..], [r#"light.turn_on {"rgb_color":[60,200,255]}"#, r#"light.turn_on {"color_temp_kelvin":3200}"#, r#"light.turn_on {"effect":"Aurora"}"#, r#"light.turn_on {"brightness_pct":30}"#]);
        // Several at once are told at once.
        ask(&["light.strip", "light.desk", "light.gone"], LightIntent::Level(100));
        until(&mut view, |v| v.iter().flatten().filter(|l| l.level == 100).count() == 2).await;
        assert_eq!(calls(&fake, 6).await[5..], [r#"light.turn_on {"brightness_pct":100}"#]);
        // What it says it is already is asked for all the same.
        ask(&["light.strip"], LightIntent::Level(100));
        assert_eq!(calls(&fake, 7).await[6..], [r#"light.turn_on {"brightness_pct":100}"#]);
        ask(&["light.strip", "light.desk"], LightIntent::On(false));
        let all = until(&mut view, |v| v.iter().flatten().all(|l| !l.on)).await;
        assert_eq!(named(&all, "TV backlight").level, 0);
        assert_eq!(calls(&fake, 8).await[7..], ["light.turn_off {}"]);
    }

    #[tokio::test]
    async fn lamps_are_still_listed_while_home_assistant_is_away_but_take_nothing() {
        let (fake, url) = set().await;
        let ha = start(&url, "");
        let port = ha.lights().unwrap();
        let mut view = port.view.clone();
        until(&mut view, Option::is_some).await;
        drop(fake);
        let all = until(&mut view, |v| v.iter().flatten().all(|l| !l.there)).await;
        assert_eq!(all.unwrap().len(), 3);
        port.send(LightsIntent { of: vec!["light.strip".into()], what: LightIntent::On(false) });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(named(&view.borrow(), "TV backlight").on);
    }

    #[test]
    fn what_was_asked_for_stands_until_it_is_so() {
        let known = |level: u8| Light { there: true, on: level > 0, level, dims: true, ..Light::default() };
        // As if it had been asked that long ago.
        let later = |a: &mut Asked, by: Duration| {
            [a.on.as_mut().map(|a| &mut a.1), a.level.as_mut().map(|a| &mut a.1), a.look.as_mut().map(|a| &mut a.1)].into_iter().flatten().for_each(|at| *at -= by);
        };
        let mut asked = Asked::default();
        asked.ask(&LightIntent::Level(40));
        assert_eq!((asked.over(known(0)).on, asked.over(known(0)).level), (true, 40));
        later(&mut asked, AT_LEAST);
        assert_eq!(asked.over(known(41)).level, 41, "it counts in steps of its own");
        assert_eq!(asked.over(known(80)).level, 80, "it was so, and then changed there");
        asked.ask(&LightIntent::Level(40));
        later(&mut asked, STANDS);
        assert_eq!(asked.over(known(80)).level, 80, "it never came to that");

        // What it says may be from before something that is on its way to it: to say so is not to have done so.
        let mut asked = Asked::default();
        asked.ask(&LightIntent::Level(50));
        asked.ask(&LightIntent::Level(60));
        asked.over(known(60));
        assert!(asked.level_due.is_some() && asked.level.is_some_and(|(level, _)| level == 60), "it is sent all the same");
        assert_eq!(asked.over(known(50)).level, 60);
        asked.ask(&LightIntent::On(false));
        asked.ask(&LightIntent::On(true));
        asked.over(known(60));
        assert!(asked.over(known(0)).on);

        asked.ask(&LightIntent::White(3000));
        assert!(asked.white_due.is_some());
        asked.ask(&LightIntent::Colour((255, 0, 0)));
        assert!(asked.white_due.is_none(), "the colour is in its place");
        asked.ask(&LightIntent::On(false));
        assert_eq!(asked.over(known(80)), Light { on: false, level: 0, ..known(80) });
        assert!(!asked.over(Light { there: false, ..known(80) }).there);
        later(&mut asked, AT_LEAST);
        assert_eq!(asked.over(known(0)), known(0));
        assert!(asked.next().is_none(), "nothing is waited for any more");
        asked.ask(&LightIntent::On(true));
        assert_eq!(asked.over(known(0)).level, 100, "how bright is not known before it says so");
    }

    #[test]
    fn a_lamp_that_only_switches_is_not_dimmed_whatever_else_it_says() {
        let of = |attributes: Value| light_of(&"light.a".into(), &EntityState::new("on", attributes.as_object().unwrap().clone()));
        assert!(!of(json!({ "supported_color_modes": ["onoff"], "brightness": 255 })).dims);
        assert!(of(json!({ "brightness": 255 })).dims, "one from before lamps said what they can do");
        assert_eq!((of(json!({})).dims, of(json!({})).level), (false, 100));
    }

    #[test]
    fn a_group_is_known_by_those_in_it_that_are_listed() {
        let of = |id: &str, attributes: Value| (EntityId::from(id), EntityState::new("on", attributes.as_object().unwrap().clone()));
        let all = vec![of("light.room", json!({ "entity_id": ["light.a", "light.b"] })), of("light.a", json!({})), of("light.other", json!({ "entity_id": ["light.x"] }))];
        let lights = with_groups(&all, all.iter().map(|(id, s)| light_of(id, s)).collect());
        assert_eq!(lights.iter().map(|l| l.group).collect::<Vec<_>>(), [true, false, false]);
    }

    #[test]
    fn whites_go_from_amber_to_blue() {
        assert_eq!([2000, 2700, 4800, 6500, 9000].map(Light::white_of), [(255, 196, 128), (255, 196, 128), (255, 243, 226), (214, 230, 255), (214, 230, 255)]);
        assert_eq!(Light::white_of(3750), (255, 220, 177));
    }
}
