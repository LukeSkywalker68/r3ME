//! The air conditioner's page, and what its words are called here.

use crate::app::UiAction;
use crate::view::ui;
use crate::{Air, AirChoice, AppWindow};
use r3cui_sdk::api::{Climate, ClimateIntent};
use slint::{Color, ComponentHandle, ModelRc, VecModel};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::mpsc;

const SNOW: &str = "M12 3v18M4.2 7.5l15.6 9M19.8 7.5l-15.6 9M9.5 4.5L12 7l2.5-2.5M9.5 19.5L12 17l2.5 2.5M4 11l3.3-1-.8-3.4M20 13l-3.3 1 .8 3.4M20 11l-3.3-1 .8-3.4M4 13l3.3 1-.8 3.4";
const DROP: &str = "M12 3.5c3.5 4.2 5.5 7.2 5.500 10a5.500 5.500 0 0 1-11 0c0-2.800 2-5.800 5.500-10z";
const FAN: &str = "M12 10.500c-2-2.500-2-7 1-7s3.500 4 .3 7.300M13.500 12c2.500-2 7-2 7 1s-4 3.500-7.300.3M12 13.500c2 2.500 2 7-1 7s-3.500-4-.3-7.300M10.500 12c-2.500 2-7 2-7-1s4-3.500 7.300-.3";
const FLAME: &str = "M12 3c1 4 5.500 6 5.500 11a5.500 5.500 0 0 1-11 0c0-2 1-3.500 2-4.500.500 1.500 1.500 2 2 2 .5-3-.5-5.500 1.500-8.500z";
const AUTO: &str = "M5 11V9a2 2 0 0 1 2-2h11M16 4.500L18.500 7 16 9.500M19 13v2a2 2 0 0 1-2 2H6M8 14.500L5.500 17 8 19.500";

/// A device's own word, for people: `fan_only` is "Fan only".
fn plain(word: &str) -> String {
    let text = word.replace('_', " ");
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn choice(name: String, glyph: &str, rgb: (u8, u8, u8)) -> AirChoice {
    AirChoice { name: name.into(), glyph: glyph.into(), tint: Color::from_rgb_u8(rgb.0, rgb.1, rgb.2) }
}

fn mode(word: &str) -> AirChoice {
    match word {
        "cool" => choice(i18n::tr("Cool").into(), SNOW, (0x8F, 0xE3, 0xFF)),
        "dry" => choice(i18n::tr("Dry").into(), DROP, (0x6F, 0xE0, 0xCF)),
        "fan_only" => choice(i18n::tr("Fan").into(), FAN, (0xC9, 0xCD, 0xD2)),
        "heat" => choice(i18n::tr("Heat").into(), FLAME, (0xFF, 0x9C, 0x6B)),
        "auto" | "heat_cool" => choice(i18n::tr("Auto").into(), AUTO, (0xD9, 0xB8, 0xFF)),
        other => choice(plain(other), AUTO, (0xC9, 0xCD, 0xD2)),
    }
}

/// Whole degrees as such, and halves with one place.
fn degrees(t: f32) -> String {
    let t = (t * 10.0).round() / 10.0;
    if t.fract() == 0.0 { format!("{t:.0}°") } else { format!("{t:.1}°") }
}

/// "27.5° now, 68 %".
fn now(c: &Climate) -> String {
    let warm = c.now.map(|t| i18n::tr("{0} now").replace("{0}", &degrees(t)));
    let damp = c.humidity.map(|h| format!("{h:.0} %"));
    warm.into_iter().chain(damp).collect::<Vec<_>>().join(", ")
}

/// How far round the ring its temperature is.
fn part(c: &Climate) -> f32 {
    c.target.filter(|_| c.most > c.least).map_or(0.0, |t| ((t - c.least) / (c.most - c.least)).clamp(0.02, 1.0))
}

/// What was shown last, for the touches to go on from.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Option<Climate>>>);

/// The one on the screen.
static SCREEN: LazyLock<Shown> = LazyLock::new(Shown::default);

pub(crate) fn show(weak: &slint::Weak<AppWindow>, climate: Option<Climate>) {
    SCREEN.show(weak, climate);
}

pub(crate) fn listen(app: &AppWindow, actions: &mpsc::UnboundedSender<UiAction>) {
    SCREEN.listen(app, actions);
}

impl Shown {
    fn show(&self, weak: &slint::Weak<AppWindow>, climate: Option<Climate>) {
        if std::mem::replace(&mut *self.0.lock().unwrap(), climate.clone()) == climate {
            return;
        }
        ui(weak, move |app| {
            let g = app.global::<Air>();
            g.set_has(climate.is_some());
            super::tiles::fit(&app);
            let Some(c) = climate else { return };
            g.set_name(c.name.as_str().into());
            g.set_there(c.there);
            g.set_on(c.on);
            g.set_target(c.target.map(degrees).unwrap_or_else(|| "–".into()).into());
            g.set_part(part(&c));
            g.set_now(now(&c).into());
            g.set_modes(ModelRc::new(VecModel::from(c.modes.iter().map(|m| mode(m)).collect::<Vec<_>>())));
            g.set_mode(c.modes.iter().position(|m| *m == c.mode).map_or(-1, |i| i as i32));
            g.set_fans(ModelRc::new(VecModel::from(c.fans.iter().map(|f| choice(plain(f), "", (0, 0, 0))).collect::<Vec<_>>())));
            g.set_fan(c.fans.iter().position(|f| *f == c.fan).map_or(-1, |i| i as i32));
            g.set_swing(plain(&c.swing).into());
            g.set_has_swing(c.swings.len() > 1);
        });
    }

    fn now(&self) -> Option<Climate> {
        self.0.lock().unwrap().clone()
    }

    /// What a touch asks for, from what is shown.
    fn listen(&self, app: &AppWindow, actions: &mpsc::UnboundedSender<UiAction>) {
        let g = app.global::<Air>();
        let tell = |of: fn(&Climate, i32) -> Option<ClimateIntent>| {
            let (shown, actions) = (self.clone(), actions.clone());
            move |by: i32| {
                if let Some(intent) = shown.now().and_then(|c| of(&c, by)) {
                    let _ = actions.send(UiAction::Climate(intent));
                }
            }
        };
        let switch = tell(|c, _| Some(ClimateIntent::On(!c.on)));
        g.on_switch(move || switch(0));
        g.on_step(tell(|c, by| Some(ClimateIntent::Target(c.target? + by as f32 * c.step))));
        g.on_set_mode(tell(|c, i| c.modes.get(usize::try_from(i).ok()?).cloned().map(ClimateIntent::Mode)));
        g.on_set_fan(tell(|c, i| c.fans.get(usize::try_from(i).ok()?).cloned().map(ClimateIntent::Fan)));
        let swing = tell(|c, _| {
            let next = c.swings.iter().position(|s| *s == c.swing).map_or(0, |i| (i + 1) % c.swings.len());
            c.swings.get(next).cloned().map(ClimateIntent::Swing)
        });
        g.on_next_swing(move || swing(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::library::tests::a_window;

    #[test]
    fn it_is_said_in_plain_words() {
        let c = Climate { now: Some(27.5), humidity: Some(68.2), target: Some(24.0), least: 16.0, most: 32.0, ..Climate::default() };
        assert_eq!((now(&c).as_str(), part(&c)), ("27.5° now, 68 %", 0.5));
        assert_eq!((now(&Climate::default()), part(&Climate::default())), (String::new(), 0.0));
        assert_eq!((degrees(24.0), degrees(23.46), plain("fan_only"), plain("")), ("24°".into(), "23.5°".into(), "Fan only".into(), String::new()));
        assert_eq!([mode("cool").name, mode("heat_cool").name, mode("very_quiet").name], ["Cool", "Auto", "Very quiet"]);
    }

    #[test]
    fn a_touch_asks_for_what_it_shows() {
        let app = a_window();
        let (tx, mut asked) = mpsc::unbounded_channel();
        let shown = Shown::default();
        shown.listen(&app, &tx);
        let g = app.global::<Air>();
        g.invoke_step(1);
        assert!(asked.try_recv().is_err(), "there is none");
        let words = |all: &[&str]| all.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        *shown.0.lock().unwrap() = Some(Climate { there: true, on: true, mode: "cool".into(), modes: words(&["cool", "dry"]), target: Some(24.0), step: 0.5, fan: "auto".into(), fans: words(&["auto", "low"]), swing: "vertical".into(), swings: words(&["off", "vertical"]), ..Climate::default() });
        g.invoke_step(-1);
        g.invoke_set_mode(1);
        g.invoke_set_fan(1);
        g.invoke_set_fan(9);
        g.invoke_next_swing();
        g.invoke_switch();
        let mut all = Vec::new();
        while let Ok(UiAction::Climate(intent)) = asked.try_recv() {
            all.push(intent);
        }
        assert_eq!(all, [ClimateIntent::Target(23.5), ClimateIntent::Mode("dry".into()), ClimateIntent::Fan("low".into()), ClimateIntent::Swing("off".into()), ClimateIntent::On(false)]);
    }
}
