//! The lights' pages: all the lamps with their brightness, and one with its colours, whites and effects.

use crate::app::UiAction;
use crate::view::pages::colour;
use crate::view::ui;
use crate::{AppWindow, Lamp, Lamps};
use r3cui_sdk::api::{Light, LightIntent, LightsIntent, Rgb};
use slint::{ComponentHandle, Model as _, ModelRc, SharedString, VecModel};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::mpsc;

/// The colours to pick from.
const COLOURS: [Rgb; 12] = [
    (0xFF, 0x5A, 0x4E), (0xFF, 0x8A, 0x3C), (0xFF, 0xC2, 0x3C), (0xF4, 0xF0, 0x6A), (0x8F, 0xE0, 0x5A), (0x3C, 0xD6, 0xA0),
    (0x3C, 0xC8, 0xFF), (0x4C, 0x8D, 0xFF), (0x7A, 0x6B, 0xFF), (0xB7, 0x8B, 0xE8), (0xFF, 0x6B, 0xD0), (0xFF, 0x9F, 0xB2),
];
/// A lamp may say a colour a little differently than it was told.
const NEAR: u8 = 14;
/// What lamps that do not say their colour are shown in.
const WARM: Rgb = (0xFF, 0xD9, 0xA0);

/// How bright the settings for all lamps are, in the order of the page: for a film, for dinner, bright, and off.
const SCENES: [u8; 4] = [20, 45, 100, 0];

fn nearest(c: Rgb) -> Option<usize> {
    let is_near = |a: &Rgb| [(a.0, c.0), (a.1, c.1), (a.2, c.2)].iter().all(|(a, b)| a.abs_diff(*b) <= NEAR);
    COLOURS.iter().position(is_near)
}

/// A colour as light gives it: one that is said to be dark is only little of it.
fn shining((r, g, b): Rgb) -> Rgb {
    let most = r.max(g).max(b);
    if most == 0 || most > 160 {
        return if most == 0 { WARM } else { (r, g, b) };
    }
    let of = |c: u8| (u32::from(c) * 255 / u32::from(most)) as u8;
    (of(r), of(g), of(b))
}

fn lamp(l: &Light) -> Lamp {
    let place = |at: Option<usize>| at.map_or(-1, |i| i as i32);
    let plain = l.on && l.white.is_none() && l.effect.is_empty();
    Lamp {
        name: (&l.name).into(),
        there: l.there,
        on: l.on,
        level: l.level.into(),
        word: match (l.there, l.on, l.dims) {
            (false, ..) => i18n::tr("Unreachable").into(),
            (_, true, true) => format!("{} %", l.level).into(),
            (_, true, false) => i18n::tr("On").into(),
            _ => i18n::tr("Off").into(),
        },
        tint: colour(l.colour.map_or(WARM, shining)),
        dims: l.there && l.dims,
        colours: l.colours,
        whites: l.whites.is_some(),
        white: l.white.map_or(0, i32::from),
        warmest: l.whites.map_or(0, |w| w.0.into()),
        coldest: l.whites.map_or(0, |w| w.1.into()),
        effects: ModelRc::new(VecModel::from(l.effects.iter().map(SharedString::from).collect::<Vec<_>>())),
        effect: place(l.effects.iter().position(|e| *e == l.effect)),
        colour: place(l.colour.filter(|_| plain).and_then(nearest)),
    }
}

/// Those that count: a group is its lamps.
fn single(all: &[Light]) -> impl Iterator<Item = &Light> {
    all.iter().filter(|l| l.there && !l.group)
}

/// "3 on", or that all are off.
fn summary(all: &[Light]) -> String {
    match single(all).filter(|l| l.on).count() {
        0 if !all.iter().any(|l| l.there) => i18n::tr("Unreachable").into(),
        0 => i18n::tr("Off").into(),
        n => i18n::trf("{} on", &[&n]),
    }
}

/// Which of the settings for all lamps they have now.
fn scene(all: &[Light]) -> Option<usize> {
    let lit: Vec<&Light> = single(all).filter(|l| l.on).collect();
    if lit.is_empty() {
        return SCENES.iter().position(|level| *level == 0).filter(|_| single(all).next().is_some());
    }
    let levels: Vec<u8> = lit.iter().filter(|l| l.dims).map(|l| l.level).collect();
    SCENES.iter().position(|scene| *scene > 0 && !levels.is_empty() && levels.iter().all(|level| level.abs_diff(*scene) <= 1))
}

/// What brings such a setting on: it dims the lamps that are on. With none on, it turns all of them on.
fn to_scene(all: &[Light], at: usize) -> Vec<LightsIntent> {
    let Some(level) = SCENES.get(at).copied() else { return Vec::new() };
    let ids = |of: &dyn Fn(&&Light) -> bool| single(all).filter(|l| of(l)).map(|l| l.id.clone()).collect::<Vec<_>>();
    let some_lit = single(all).any(|l| l.on);
    let intents = match level {
        0 => vec![(ids(&|l| l.on), LightIntent::On(false))],
        // One that only switches is no light to dine by.
        _ => vec![(ids(&|l| l.dims && (l.on || !some_lit)), LightIntent::Level(level)), (ids(&|l| !l.dims && !some_lit && level == 100), LightIntent::On(true))],
    };
    intents.into_iter().filter(|(of, _)| !of.is_empty()).map(|(of, what)| LightsIntent { of, what }).collect()
}

/// What was shown last, for the touches to go on from.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Option<Vec<Light>>>>);

/// The ones on the screen.
static SCREEN: LazyLock<Shown> = LazyLock::new(Shown::default);

pub(crate) fn show(weak: &slint::Weak<AppWindow>, lights: Option<Vec<Light>>) {
    let before = std::mem::replace(&mut *SCREEN.0.lock().unwrap(), lights.clone());
    if before != lights {
        ui(weak, move |app| put(&app, &before.unwrap_or_default(), &lights.unwrap_or_default()));
    }
}

fn put(app: &AppWindow, before: &[Light], all: &[Light]) {
    let g = app.global::<Lamps>();
    // The one whose page is open may have moved in the list.
    let open = usize::try_from(g.get_at()).ok().and_then(|at| before.get(at)).and_then(|l| all.iter().position(|now| now.id == l.id));
    // The rows of the same lamps stay, and only what is new in them changes: with a row goes the finger that is on it.
    let shown = g.get_all();
    let stays = shown.row_count() == all.len() && before.len() == all.len() && before.iter().zip(all).all(|(was, now)| was.id == now.id);
    if stays {
        for (i, (was, now)) in before.iter().zip(all).enumerate().filter(|(_, (was, now))| was != now) {
            let effects = shown.row_data(i).filter(|_| was.effects == now.effects).map(|row| row.effects);
            let row = lamp(now);
            shown.set_row_data(i, Lamp { effects: effects.unwrap_or(row.effects), ..row });
        }
    } else {
        g.set_all(ModelRc::new(VecModel::from(all.iter().map(lamp).collect::<Vec<_>>())));
        super::tiles::fit(app);
    }
    if let Some(at) = open {
        g.set_at(at as i32);
    }
    g.set_summary(summary(all).into());
    g.set_lit(single(all).any(|l| l.on));
    g.set_scene(scene(all).map_or(-1, |i| i as i32));
}

pub(crate) fn listen(app: &AppWindow, actions: &mpsc::UnboundedSender<UiAction>) {
    SCREEN.listen(app, actions);
}

impl Shown {
    /// What a touch asks for, from what is shown.
    fn listen(&self, app: &AppWindow, actions: &mpsc::UnboundedSender<UiAction>) {
        let g = app.global::<Lamps>();
        g.set_colours(ModelRc::new(VecModel::from(COLOURS.map(colour).to_vec())));
        let tell = |of: fn(&Light, i32) -> Option<LightIntent>| {
            let (shown, actions) = (self.clone(), actions.clone());
            move |at: i32, to: i32| {
                let lamp = shown.0.lock().unwrap().as_ref().and_then(|all| all.get(usize::try_from(at).ok()?).cloned());
                if let Some((lamp, what)) = lamp.and_then(|l| of(&l, to).map(|what| (l, what))) {
                    let _ = actions.send(UiAction::Lights(LightsIntent { of: vec![lamp.id], what }));
                }
            }
        };
        let switch = tell(|l, _| Some(LightIntent::On(!l.on)));
        g.on_switch(move |at| switch(at, 0));
        g.on_set_level(tell(|_, to| Some(LightIntent::Level(to.clamp(0, 100) as u8))));
        g.on_set_colour(tell(|_, i| COLOURS.get(usize::try_from(i).ok()?).copied().map(LightIntent::Colour)));
        g.on_set_white(tell(|_, k| Some(LightIntent::White(u16::try_from(k).ok()?))));
        g.on_set_effect(tell(|l, i| l.effects.get(usize::try_from(i).ok()?).cloned().map(LightIntent::Effect)));
        let (shown, actions) = (self.clone(), actions.clone());
        g.on_set_scene(move |at| {
            let all = shown.0.lock().unwrap().clone().unwrap_or_default();
            for intent in to_scene(&all, at.max(0) as usize) {
                let _ = actions.send(UiAction::Lights(intent));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::library::tests::{a_window, finger};
    use crate::{Nav, PageId};

    fn light(id: &str, level: u8) -> Light {
        Light { id: id.into(), name: id.into(), there: true, on: level > 0, level, dims: true, ..Light::default() }
    }

    /// One that only switches.
    fn plain(id: &str, on: bool) -> Light {
        Light { dims: false, level: if on { 100 } else { 0 }, on, ..light(id, 0) }
    }

    #[test]
    fn a_lamp_says_how_it_is() {
        let word = |l: Light| lamp(&l).word.to_string();
        assert_eq!([word(light("a", 60)), word(light("a", 0)), word(plain("a", true)), word(Light { there: false, ..light("a", 60) })], ["60 %", "Off", "On", "Unreachable"]);
        let strip = |l: Light| {
            let l = lamp(&Light { effects: vec!["Sunset".into(), "Aurora".into()], ..l });
            (l.colour, l.effect, l.white)
        };
        assert_eq!(strip(Light { colour: Some((0xB0, 0x90, 0xE8)), ..light("a", 60) }), (9, -1, 0), "near enough to the one that was picked");
        assert_eq!(strip(Light { colour: Some((0xB7, 0x8B, 0xE8)), effect: "Aurora".into(), ..light("a", 60) }), (-1, 1, 0));
        assert_eq!(strip(Light { colour: Some((255, 196, 128)), white: Some(2700), ..light("a", 60) }), (-1, -1, 2700));
        assert_eq!((shining((40, 20, 0)), shining((0, 0, 0)), shining((200, 10, 0))), ((255, 127, 0), WARM, (200, 10, 0)));
    }

    #[test]
    fn a_finger_keeps_the_bar_while_the_lamp_follows_it() {
        use slint::platform::{PointerEventButton, WindowEvent};
        use std::cell::RefCell;
        use std::rc::Rc;
        let app = a_window();
        let strip = |level: u8| Light { effects: vec!["Sunset".into(), "Aurora".into()], colours: true, ..light("strip", level) };
        let now = Rc::new(RefCell::new(vec![light("desk", 40), strip(50)]));
        put(&app, &[], &now.borrow());
        let (g, nav) = (app.global::<Lamps>(), app.global::<Nav>());
        // As the driver does: what is asked for is there at once.
        let levels = Rc::new(RefCell::new(Vec::new()));
        g.on_set_level({
            let (weak, now, levels) = (app.as_weak(), now.clone(), levels.clone());
            move |i, to| {
                levels.borrow_mut().push(to);
                let before = now.borrow().clone();
                now.borrow_mut()[i as usize].level = to as u8;
                put(&weak.unwrap(), &before, &now.borrow());
            }
        });
        let slide = |y: f32, from: f32, to: f32| {
            let (button, at) = (PointerEventButton::Left, |x: f32| slint::LogicalPosition::new(x, y));
            app.window().dispatch_event(WindowEvent::PointerPressed { position: at(from), button });
            for step in 1..=20 {
                i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
                app.window().dispatch_event(WindowEvent::PointerMoved { position: at(from + (to - from) * step as f32 / 20.0) });
            }
            app.window().dispatch_event(WindowEvent::PointerReleased { position: at(to), button });
            levels.take()
        };
        nav.invoke_go(PageId::Lights, 4);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
        let all = slide(272.0 + 98.0 + 60.0, 120.0, 420.0);
        assert!(all.len() > 15 && all.last() == Some(&95), "it goes with the finger to the end: {all:?}");
        // The same on its page, and an effect takes a tap though the lamp changes under it.
        nav.invoke_open_lamp(1);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
        let all = slide(220.0, 400.0, 100.0);
        assert!(all.len() > 15 && all.last() == Some(&18), "{all:?}");
        let picked = Rc::new(RefCell::new(Vec::new()));
        g.on_set_effect({ let picked = picked.clone(); move |i, to| picked.borrow_mut().push((i, to)) });
        g.set_tab(2);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
        let (button, position) = (PointerEventButton::Left, slint::LogicalPosition::new(340.0, 400.0));
        app.window().dispatch_event(WindowEvent::PointerPressed { position, button });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(40));
        g.invoke_set_level(1, 33);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(40));
        app.window().dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(picked.take(), [(1, 1)]);
        assert_eq!((g.get_lamp().level, g.get_lamp().effects.row_count()), (33, 2));
    }

    #[test]
    fn a_long_list_goes_along_with_the_ring() {
        use slint::platform::{Key, WindowEvent};
        let app = a_window();
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let all: Vec<Light> = names.iter().map(|n| light(n, 50)).collect();
        put(&app, &[], &all);
        let switched = std::rc::Rc::new(std::cell::Cell::new(-1));
        app.global::<Lamps>().on_switch({ let switched = switched.clone(); move |i| switched.set(i) });
        let nav = app.global::<Nav>();
        nav.invoke_go(PageId::Lights, 4);
        let wait = || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
        wait();
        // The bulb of the row that is so far down the page.
        let at = |y: f32| {
            switched.set(-1);
            finger(&app, (54.0, y), 40, (54.0, y));
            switched.get()
        };
        let row = |i: f32| 272.0 + i * 98.0 + 44.0;
        assert_eq!((at(row(0.0)), at(row(4.0))), (0, 4), "from its beginning");
        let press = |key: Key, times: usize| {
            for _ in 0..times {
                app.window().dispatch_event(WindowEvent::KeyPressed { text: key.into() });
                app.window().dispatch_event(WindowEvent::KeyReleased { text: key.into() });
            }
            wait();
        };
        nav.set_focus(4);
        press(Key::DownArrow, 7);
        // The last row ends a little above the foot of the page.
        assert_eq!((nav.get_focus(), at(740.0)), (11, 7), "it is seen whole");
        nav.set_focus(11);
        press(Key::UpArrow, 7);
        assert_eq!((nav.get_focus(), at(row(0.0))), (4, 0));
    }

    #[test]
    fn a_setting_for_all_dims_those_that_are_on() {
        let ids = |all: &[Light], at: usize| to_scene(all, at).into_iter().map(|i| (i.of.join(" "), i.what)).collect::<Vec<_>>();
        let mut all = vec![light("a", 60), light("b", 0), plain("c", true), Light { group: true, ..light("room", 60) }, Light { there: false, ..light("gone", 0) }];
        assert_eq!((summary(&all), scene(&all)), ("2 on".into(), None));
        assert_eq!(ids(&all, 0), [("a".to_string(), LightIntent::Level(20))], "the others stay as they are");
        assert_eq!(ids(&all, 3), [("a c".to_string(), LightIntent::On(false))]);
        all[0].level = 21;
        assert_eq!(scene(&all), Some(0), "a lamp counts in steps of its own");
        for l in &mut all {
            (l.on, l.level) = (false, 0);
        }
        assert_eq!((summary(&all), scene(&all), ids(&all, 3)), ("Off".into(), Some(3), vec![]));
        assert_eq!(ids(&all, 1), [("a b".to_string(), LightIntent::Level(45))], "with none on it is for all");
        assert_eq!(ids(&all, 2), [("a b".to_string(), LightIntent::Level(100)), ("c".into(), LightIntent::On(true))]);
        assert_eq!((scene(&[]), ids(&all, 9)), (None, vec![]));
        assert_eq!(summary(&[Light { there: false, ..light("a", 60) }]), "Unreachable");
    }

    #[test]
    fn touches_and_keys_ask_for_what_they_show() {
        let app = a_window();
        let (tx, mut asked) = mpsc::unbounded_channel();
        let shown = Shown::default();
        shown.listen(&app, &tx);
        let strip = Light { colours: true, whites: Some((2700, 6500)), effects: vec!["Sunset".into(), "Aurora".into()], ..light("strip", 50) };
        let all = vec![light("desk", 40), strip];
        *shown.0.lock().unwrap() = Some(all.clone());
        put(&app, &[], &all);
        let mut told = || {
            let mut out = Vec::new();
            while let Ok(UiAction::Lights(LightsIntent { of, what })) = asked.try_recv() {
                out.push((of.join(" "), what));
            }
            out
        };
        let strip = |what: LightIntent| ("strip".to_string(), what);
        let (g, nav) = (app.global::<Lamps>(), app.global::<Nav>());
        nav.invoke_go(PageId::Lights, 0);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
        // The second row: its bulb, its bar, and its name.
        let y = 268.0 + 4.0 + 98.0;
        finger(&app, (54.0, y + 44.0), 40, (54.0, y + 44.0));
        assert_eq!(told(), [strip(LightIntent::On(false))]);
        finger(&app, (110.0 + 163.0, y + 60.0), 40, (110.0 + 163.0, y + 60.0));
        assert_eq!(told(), [strip(LightIntent::Level(50))], "half along it");
        finger(&app, (200.0, y + 60.0), 40, (436.0, y + 62.0));
        assert_eq!(told(), [strip(LightIntent::Level(100))], "the finger may go past its end");
        finger(&app, (200.0, y + 60.0), 40, (205.0, y - 90.0));
        assert_eq!(told(), [], "on its way up through the list it sets nothing");
        finger(&app, (180.0, y + 20.0), 40, (180.0, y + 20.0));
        assert_eq!((nav.get_page(), g.get_at(), g.get_tab(), g.get_tabs()), (PageId::Lamp, 1, 0, 3));
        // The first of its colours, then the tabs beside that.
        finger(&app, (70.0, 420.0), 40, (70.0, 420.0));
        g.invoke_next_tab(1);
        finger(&app, (440.0, 406.0), 40, (440.0, 406.0));
        g.invoke_next_tab(1);
        g.invoke_next_tab(1);
        assert_eq!(g.get_tab(), 2, "there is no more");
        finger(&app, (340.0, 400.0), 40, (340.0, 400.0));
        assert_eq!(told(), [strip(LightIntent::Colour(COLOURS[0])), strip(LightIntent::White(6500)), strip(LightIntent::Effect("Aurora".into()))]);
        // Brighter and darker by the keys, and never off by them.
        g.invoke_step(1, 1);
        g.invoke_step(1, -1);
        *shown.0.lock().unwrap() = Some(vec![light("desk", 5), light("strip", 5)]);
        put(&app, &all, &[light("desk", 5), light("strip", 5)]);
        g.invoke_step(0, -1);
        assert_eq!(told(), [strip(LightIntent::Level(60)), strip(LightIntent::Level(40)), ("desk".into(), LightIntent::Level(1))]);
        // The page stays with its lamp when another comes before it.
        put(&app, &[light("desk", 5), light("strip", 5)], &[light("attic", 0), light("desk", 5), light("strip", 5)]);
        assert_eq!((g.get_at(), g.get_all().row_count(), g.get_summary().as_str(), g.get_lit()), (2, 3, "2 on", true));
    }
}
