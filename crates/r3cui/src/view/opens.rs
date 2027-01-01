//! What the remote opens on: the home screen takes the place of Now Playing while the screen is dark, so that it is there as
//! it lights up.

use crate::view::screen::Screen;
use crate::{AppWindow, Control, Nav, PageId, Sys};
use slint::{ComponentHandle, Model as _};
use std::cell::Cell;
use std::time::{Duration, Instant, SystemTime};

/// The screen has faded by then, and nobody sees one page become another.
const FADED: Duration = Duration::from_millis(700);
/// In the dark for longer than this, the user has left what they were at: a library, a lamp.
const LONG: Duration = Duration::from_secs(60);
/// As it starts, the remote goes to its home screen once there is something on that, but not after so long: by then the user
/// is used to what they see.
const STARTS_WITHIN: Duration = Duration::from_secs(90);

thread_local! {
    /// When the screen went dark. The clock on the wall goes on while the remote sleeps.
    static DARK: Cell<Option<SystemTime>> = const { Cell::new(None) };
    /// Since when the first page is still to be opened.
    static STARTING: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) fn listen(app: &AppWindow) {
    STARTING.set(Some(Instant::now()));
    let weak = app.as_weak();
    app.on_lit_changed(move |lit| {
        if let Some(app) = weak.upgrade() {
            lights(&app, lit);
        }
    });
}

/// The screen goes dark, or lights up.
fn lights(app: &AppWindow, lit: bool) {
    if !lit {
        DARK.set(Some(SystemTime::now()));
        let weak = app.as_weak();
        slint::Timer::single_shot(FADED, move || {
            if let Some(app) = weak.upgrade().filter(|app| !app.global::<Sys>().get_lit()) {
                app.global::<Nav>().invoke_lights_up(false);
            }
        });
        return;
    }
    // One set back meanwhile tells nothing: then it was dark for as long as may be.
    let dark = DARK.take().map(|since| since.elapsed().unwrap_or(LONG));
    if let Some(dark) = dark.filter(|dark| *dark >= FADED) {
        app.global::<Nav>().invoke_lights_up(dark >= LONG);
    }
}

/// The dark screen is about to light up for something new that plays: on that, and not on the home screen. Whether it can.
pub(super) fn glance(app: &AppWindow) -> bool {
    let is_long = DARK.get().is_some_and(|since| since.elapsed().unwrap_or(LONG) >= LONG);
    let goes = app.global::<Nav>().invoke_glance(is_long);
    if goes {
        DARK.set(None);
    }
    goes
}

/// With what is shown for the first time after the start, the remote goes to its home screen, unless the user has gone
/// somewhere by then. The first-run tour is waited for.
pub(super) fn first(app: &AppWindow) {
    let Some(since) = STARTING.get() else { return };
    if app.global::<Nav>().get_held() {
        return STARTING.set(Some(Instant::now()));
    }
    if !app.on_page(PageId::Home) || since.elapsed() > STARTS_WITHIN {
        return STARTING.set(None);
    }
    if app.global::<Control>().get_inputs().row_count() > 0 {
        STARTING.set(None);
        app.global::<Nav>().invoke_lights_up(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::model::{HomeApp, HomeScreen, InputEntry, Model, Other};
    use crate::view::apply;
    use crate::view::library::tests::{a_window, finger};
    use crate::{Air, HomeLook, KeyChars, Lamp, Lamps, OpensOn, Pages, Prefs, Tiles};
    use slint::platform::{Key, WindowEvent};
    use slint::{ModelRc, SharedString, VecModel};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn on(inputs: usize, apps: usize) -> Model {
        let input = |i: usize| InputEntry { id: format!("in-{i}"), name: format!("Input {i}"), on: i == 1, ..Default::default() };
        let app = |i: usize| HomeApp { target: format!("app.{i}"), name: format!("App {i}"), ..Default::default() };
        let home = HomeScreen { apps: (0..apps).map(app).collect(), ..Default::default() };
        Model { input: "in-1".into(), inputs: (0..inputs).map(input).collect(), home, power_on: true, awake: true, ..Model::default() }
    }

    fn wait(ms: u64) {
        // Step by step: what is noticed on the way starts its own timers then.
        for step in (0..ms).step_by(25) {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis((ms - step).min(25)));
        }
    }

    fn press(app: &AppWindow, key: impl Into<SharedString>, ms: u64) {
        let text = key.into();
        app.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        wait(ms);
        app.window().dispatch_event(WindowEvent::KeyReleased { text });
        wait(20);
    }

    /// Where the user is, and which row has the ring.
    fn place(app: &AppWindow) -> (PageId, i32) {
        (app.global::<Nav>().get_page(), app.global::<Nav>().get_focus())
    }

    const REST: (PageId, i32) = (PageId::Inputs, -1);
    const PLAYING: (PageId, i32) = (PageId::Home, 0);

    type Done = Rc<RefCell<Vec<String>>>;

    fn noted(app: &AppWindow) -> Done {
        let done = Done::default();
        let note = |what: &'static str| {
            let done = done.clone();
            move |more: String| done.borrow_mut().push(format!("{what} {more}"))
        };
        let (key, input, open, power, scene, switch) = (note("key"), note("input"), note("app"), note("power"), note("scene"), note("switch"));
        app.global::<Control>().on_key(move |text| key(format!("{:?}", text.as_str())));
        app.global::<Control>().on_select_input(move |id| input(id.into()));
        app.global::<Control>().on_power_held(move || power(String::new()));
        app.global::<Tiles>().on_open_app(move |i| open(i.to_string()));
        app.global::<Lamps>().on_set_scene(move |i| scene(i.to_string()));
        app.global::<Lamps>().on_switch(move |i| switch(i.to_string()));
        app.global::<KeyChars>().set_home("h".into());
        app.global::<KeyChars>().set_menu("m".into());
        app.global::<KeyChars>().set_power("p".into());
        app.global::<KeyChars>().set_input("i".into());
        done
    }

    fn did(done: &Done) -> Vec<String> {
        std::mem::take(&mut *done.borrow_mut())
    }

    #[test]
    fn it_lights_up_on_the_home_screen_and_leaves_the_keys_to_the_tv() {
        let app = a_window();
        apply(&app, &on(4, 0));
        let (nav, done) = (app.global::<Nav>(), noted(&app));
        assert_eq!(place(&app), PLAYING);
        nav.invoke_lights_up(false);
        assert_eq!(place(&app), REST);
        let arrow = |key: Key| {
            press(&app, key, 30);
            (place(&app), did(&done).len())
        };
        assert_eq!([Key::DownArrow, Key::LeftArrow, Key::Return, Key::Escape].map(arrow), [(REST, 1); 4], "they are the TV's");
        press(&app, "h", 60);
        assert_eq!((place(&app), did(&done)), (REST, vec![r#"key "h""#.to_string()]), "so is Home, tapped");
        // Held, it puts the ring on what is on.
        press(&app, "h", 900);
        assert_eq!((place(&app), did(&done).len()), ((PageId::Inputs, 1), 0));
        assert_eq!([Key::RightArrow, Key::DownArrow].map(arrow), [((PageId::Inputs, 2), 0), ((PageId::Inputs, 3), 0)]);
        assert_eq!(arrow(Key::Escape), (REST, 0), "back to rest");
        press(&app, "h", 900);
        press(&app, Key::Return, 30);
        assert_eq!((place(&app), did(&done)), (PLAYING, vec!["input in-1".to_string()]));
        // From Now Playing, it leads back there.
        press(&app, "h", 900);
        assert_eq!((place(&app).0, arrow(Key::Escape)), (PageId::Inputs, (PLAYING, 0)));
    }

    #[test]
    fn with_nothing_on_the_arrows_pick_a_tile() {
        let app = a_window();
        apply(&app, &Model { power_on: false, ..on(4, 0) });
        let done = noted(&app);
        app.global::<Nav>().invoke_lights_up(false);
        press(&app, Key::DownArrow, 30);
        assert_eq!((place(&app), did(&done)), ((PageId::Inputs, 1), vec![]));
    }

    #[test]
    fn what_was_opened_from_the_home_screen_leads_back_there() {
        let app = a_window();
        apply(&app, &on(2, 0));
        app.global::<Lamps>().set_all(ModelRc::new(VecModel::from(vec![Lamp { there: true, colours: true, ..Default::default() }; 2])));
        app.global::<Air>().set_has(true);
        crate::view::tiles::fit(&app);
        let (nav, tiles, done) = (app.global::<Nav>(), app.global::<Tiles>(), noted(&app));
        assert_eq!([tiles.get_of_apps(), tiles.get_of_lights(), tiles.get_of_air(), tiles.get_count()], [2, 2, 3, 4]);
        nav.invoke_lights_up(false);
        press(&app, "m", 900);
        assert_eq!(place(&app), (PageId::Menu, 0));
        press(&app, Key::Escape, 30);
        assert_eq!(place(&app), REST);
        for (tile, page) in [(2, PageId::Lights), (3, PageId::Aircon)] {
            nav.invoke_activate(tile);
            assert_eq!(place(&app).0, page);
            press(&app, Key::Escape, 30);
            assert_eq!(place(&app), REST, "{page:?}");
        }
        nav.invoke_activate(2);
        nav.invoke_open_lamp(1);
        assert_eq!((place(&app).0, app.global::<Lamps>().get_at()), (PageId::Lamp, 1));
        press(&app, Key::Escape, 30);
        assert_eq!(place(&app), (PageId::Lights, 5), "the lamp in the list");
        press(&app, Key::Return, 30);
        press(&app, Key::UpArrow, 30);
        press(&app, Key::UpArrow, 30);
        press(&app, Key::RightArrow, 30);
        press(&app, Key::Return, 30);
        assert_eq!((place(&app), did(&done)), ((PageId::Lights, 1), vec!["switch 1".to_string(), "scene 1".into()]));
        press(&app, "h", 60);
        assert_eq!((place(&app), did(&done)), (REST, vec![]), "a tap on Home goes back");
        // From the ring, it goes back to its tile.
        nav.invoke_go(PageId::Home, 0);
        press(&app, "h", 900);
        nav.invoke_activate(2);
        press(&app, Key::Escape, 30);
        assert_eq!(place(&app), (PageId::Inputs, 2));
        assert!(did(&done).is_empty());
    }

    #[test]
    fn the_receivers_page_goes_by_the_keys() {
        use crate::view::amp::{put, tests::an_amp};
        let app = a_window();
        apply(&app, &on(2, 0));
        put(&app, Some(an_amp()));
        let (nav, tiles, amp) = (app.global::<Nav>(), app.global::<Tiles>(), app.global::<crate::Amp>());
        assert_eq!([tiles.get_of_air(), tiles.get_of_amp(), tiles.get_count()], [2, 2, 3]);
        let asked: Rc<RefCell<Vec<String>>> = Rc::default();
        let note = |what: &'static str| { let asked = asked.clone(); move |i: i32| asked.borrow_mut().push(format!("{what} {i}")) };
        amp.on_set_mode(note("mode"));
        amp.on_set_preset(note("preset"));
        amp.on_set_input(note("input"));
        let on = note("on");
        amp.on_turn_on(move || on(0));
        nav.invoke_lights_up(false);
        nav.invoke_activate(2);
        let keys = |keys: &[Key]| keys.iter().for_each(|key| press(&app, *key, 30));
        let did = || std::mem::take(&mut *asked.borrow_mut());
        assert_eq!(place(&app), (PageId::Amp, 0));
        keys(&[Key::DownArrow, Key::RightArrow, Key::Return, Key::UpArrow, Key::DownArrow, Key::DownArrow]);
        assert_eq!((place(&app), did()), ((PageId::Amp, 5), vec!["mode 2".to_string()]), "over the modes, to the speakers");
        keys(&[Key::RightArrow, Key::Return, Key::DownArrow, Key::DownArrow, Key::Return]);
        assert_eq!((place(&app), did()), ((PageId::AmpInput, 1), vec!["preset 1".to_string(), "preset 1".into()]), "the input that is on");
        keys(&[Key::UpArrow, Key::Return]);
        assert_eq!((place(&app), did()), ((PageId::Amp, 6), vec!["input 0".to_string()]));
        keys(&[Key::UpArrow, Key::UpArrow, Key::UpArrow, Key::UpArrow, Key::Return, Key::UpArrow, Key::Return]);
        assert_eq!((place(&app), did()), ((PageId::AmpSound, 3), vec!["mode 3".to_string()]), "it stays, to try another");
        keys(&[Key::Escape]);
        assert_eq!(place(&app), (PageId::Amp, 0));
        // One without presets has nothing there, and one that is off only its switch.
        put(&app, Some(host::Amp { sound: r3cui_sdk::api::Sound { presets: Vec::new(), preset: None, ..an_amp().sound }, ..an_amp() }));
        keys(&[Key::DownArrow, Key::DownArrow]);
        assert_eq!(place(&app).1, 6);
        keys(&[Key::UpArrow]);
        assert_eq!(place(&app).1, 1);
        put(&app, Some(host::Amp { sources: None, ..an_amp() }));
        keys(&[Key::DownArrow, Key::DownArrow]);
        assert_eq!(place(&app).1, 5, "no inputs are known yet");
        keys(&[Key::LeftArrow]);
        assert_eq!((place(&app), did()), ((PageId::Amp, 5), vec!["preset 0".to_string()]), "the first again, and not back");
        let right = SharedString::from(Key::RightArrow);
        app.window().dispatch_event(WindowEvent::KeyPressed { text: right.clone() });
        (0..5).for_each(|_| app.window().dispatch_event(WindowEvent::KeyPressRepeated { text: right.clone() }));
        app.window().dispatch_event(WindowEvent::KeyReleased { text: right });
        assert_eq!(did(), ["preset 1"], "once, however long it is held");
        put(&app, Some(host::Amp { on: false, ..an_amp() }));
        keys(&[Key::Return]);
        put(&app, Some(host::Amp { there: false, ..an_amp() }));
        keys(&[Key::Return, Key::Escape]);
        assert_eq!((place(&app), did()), (REST, vec!["on 0".to_string()]));
    }

    #[test]
    fn on_the_charger_the_dark_screen_lights_up_for_what_comes_on() {
        use crate::view::idle::glance;
        let app = a_window();
        listen(&app);
        apply(&app, &Model { charging: true, ..on(2, 0) });
        let (sys, nav, woken) = (app.global::<Sys>(), app.global::<Nav>(), Rc::new(Cell::new(0)));
        sys.on_wake({ let woken = woken.clone(); move || woken.set(woken.get() + 1) });
        let rest = || { sys.set_resting(true); wait(900) };
        nav.invoke_lights_up(false);
        glance(&app);
        assert_eq!((place(&app), woken.get()), (REST, 0), "it is lit, and somebody may be at it");
        rest();
        glance(&app);
        wait(900);
        assert_eq!((place(&app), sys.get_lit(), woken.get()), (PLAYING, true, 1));
        rest();
        assert_eq!(place(&app), REST, "and for who picks it up next it is as ever");
        // It stays dark over settings, and off the charger.
        nav.invoke_go(PageId::Display, 0);
        rest();
        glance(&app);
        assert_eq!((place(&app).0, sys.get_lit()), (PageId::Display, false));
        nav.invoke_go(PageId::Home, 0);
        apply(&app, &on(2, 0));
        rest();
        glance(&app);
        assert_eq!((sys.get_lit(), woken.get()), (false, 1));
    }

    #[test]
    fn the_user_is_not_taken_from_what_they_are_at() {
        let app = a_window();
        apply(&app, &on(2, 0));
        let nav = app.global::<Nav>();
        // Settings stay, however long it was; a lamp and a library only for a while.
        for (page, short, long) in [(PageId::Integrations, PageId::Integrations, PageId::Integrations), (PageId::Lights, PageId::Lights, PageId::Inputs), (PageId::AmpSound, PageId::AmpSound, PageId::Inputs), (PageId::Inputs, PageId::Inputs, PageId::Inputs)] {
            nav.invoke_go(page, 0);
            nav.invoke_lights_up(false);
            assert_eq!(place(&app).0, short, "{page:?}");
            nav.invoke_lights_up(true);
            assert_eq!(place(&app).0, long, "{page:?}");
        }
        assert_eq!(place(&app), REST, "the ring goes");
        nav.invoke_go(PageId::Home, 0);
        let pages = app.global::<Pages>();
        pages.set_has_apps(true);
        pages.set_page(1);
        nav.invoke_lights_up(false);
        assert_eq!((place(&app), pages.get_page()), (PLAYING, 1), "the apps beside it");
        nav.invoke_lights_up(true);
        assert_eq!((place(&app), pages.get_page()), (REST, 0));
        // Who wants Now Playing has it; and without an input there is no home screen.
        nav.invoke_go(PageId::Home, 0);
        app.global::<Prefs>().set_opens(OpensOn::NowPlaying);
        nav.invoke_lights_up(true);
        assert_eq!(place(&app), PLAYING);
        app.global::<Prefs>().set_opens(OpensOn::HomeScreen);
        apply(&app, &on(0, 0));
        nav.invoke_lights_up(true);
        assert_eq!(place(&app), PLAYING);
    }

    #[test]
    fn the_home_screen_comes_up_in_the_dark() {
        let app = a_window();
        listen(&app);
        STARTING.set(None);
        apply(&app, &on(2, 0));
        let lit = |yes: bool, ms: u64| {
            apply(&app, &Model { awake: yes, ..on(2, 0) });
            wait(ms);
            place(&app)
        };
        let at_home = Rc::new(RefCell::new(Vec::new()));
        app.global::<Tiles>().on_at_home({ let at_home = at_home.clone(); move |yes| at_home.borrow_mut().push(yes) });
        lit(true, 50);
        assert_eq!(lit(false, 300), PLAYING, "it is still fading");
        assert_eq!(lit(true, 900), PLAYING, "only for a moment");
        assert_eq!((lit(false, 900), at_home.take()), (REST, vec![true]), "nobody sees it change");
        assert_eq!(lit(true, 50), REST);
        // From a lamp only after a longer time, by the clock on the wall.
        app.global::<Nav>().invoke_go(PageId::Lamp, 0);
        lit(false, 900);
        assert_eq!((lit(true, 50), at_home.take()), ((PageId::Lamp, 0), vec![false]));
        lit(false, 900);
        DARK.set(Some(SystemTime::now() - LONG));
        assert_eq!(lit(true, 50), REST);
    }

    #[test]
    fn as_it_starts_it_waits_for_something_to_show() {
        let app = a_window();
        STARTING.set(Some(Instant::now()));
        apply(&app, &on(0, 0));
        assert_eq!(place(&app), PLAYING);
        app.global::<Nav>().set_held(true);
        apply(&app, &on(3, 0));
        assert_eq!(place(&app), PLAYING, "the tour has the screen");
        app.global::<Nav>().set_held(false);
        apply(&app, &on(3, 0));
        assert_eq!(place(&app), REST);
        app.global::<Nav>().invoke_go(PageId::Home, 0);
        apply(&app, &on(3, 0));
        assert_eq!(place(&app), PLAYING, "that was once");
        // Whoever went somewhere is left there.
        STARTING.set(Some(Instant::now()));
        app.global::<Nav>().invoke_go(PageId::Menu, 0);
        apply(&app, &on(3, 0));
        app.global::<Nav>().invoke_go(PageId::Home, 0);
        apply(&app, &on(3, 0));
        assert_eq!(place(&app), PLAYING);
    }

    #[test]
    fn a_finger_picks_the_tiles_and_the_buttons() {
        let app = a_window();
        apply(&app, &on(2, 2));
        let (nav, done) = (app.global::<Nav>(), noted(&app));
        nav.invoke_lights_up(false);
        let tap = |x: f32, y: f32| {
            finger(&app, (x, y), 60, (x, y));
            (place(&app).0, did(&done))
        };
        // Three to a row, the first of them 490 down, and 148 from one row to the next.
        assert_eq!(tap(88.0, 530.0), (PageId::Home, vec!["input in-0".to_string()]));
        nav.invoke_lights_up(false);
        assert_eq!(tap(392.0, 530.0), (PageId::Home, vec!["app 0".to_string()]));
        nav.invoke_lights_up(false);
        assert_eq!(tap(88.0, 680.0), (PageId::Home, vec!["app 1".to_string()]));
        nav.invoke_lights_up(false);
        assert_eq!(tap(240.0, 680.0), (PageId::Inputs, vec![]), "there is none");
        // The power button has to be held, like the key; a tap says so.
        assert_eq!(tap(426.0, 402.0), (PageId::Inputs, vec![]));
        finger(&app, (426.0, 402.0), 1300, (426.0, 402.0));
        assert_eq!((place(&app), did(&done)), (REST, vec!["power ".to_string()]));
        assert_eq!(tap(200.0, 300.0), (PageId::Home, vec![]), "what is on");
        // What plays elsewhere stands over the tiles.
        let other = Some(Other { title: "A film".into(), place: "Bedroom".into(), paused: false, leads: true });
        apply(&app, &Model { home: HomeScreen { other, ..on(2, 2).home }, ..on(2, 2) });
        nav.invoke_lights_up(false);
        let (went, paused) = (Rc::new(RefCell::new(0)), Rc::new(RefCell::new(0)));
        app.global::<Tiles>().on_open_other({ let went = went.clone(); move || *went.borrow_mut() += 1 });
        app.global::<Tiles>().on_play_pause_other({ let paused = paused.clone(); move || *paused.borrow_mut() += 1 });
        tap(200.0, 438.0);
        assert_eq!((went.replace(0), paused.replace(0)), (1, 0));
        tap(428.0, 438.0);
        assert_eq!((went.replace(0), paused.replace(0)), (0, 1));
    }

    #[test]
    fn a_finger_arranges_the_tiles() {
        use crate::app::UiAction;
        use slint::platform::PointerEventButton;
        let app = a_window();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        crate::view::tiles::listen(&app, &tx);
        let m = on(3, 3);
        apply(&app, &m);
        let (nav, tiles, done) = (app.global::<Nav>(), app.global::<Tiles>(), noted(&app));
        nav.invoke_lights_up(false);
        let order = || tiles.get_order().iter().collect::<Vec<_>>();
        let mut told = || std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|a| match a { UiAction::ArrangeHome(home) => Some(home), _ => None }).collect::<Vec<_>>();
        let send = |event: WindowEvent| { app.window().dispatch_event(event); wait(50) };
        let (at, button) = (|(x, y)| slint::LogicalPosition::new(x, y), PointerEventButton::Left);
        let drag = |from: (f32, f32), rests: u64, way: &[(f32, f32)]| {
            send(WindowEvent::PointerPressed { position: at(from), button });
            wait(rests);
            way.iter().for_each(|to| send(WindowEvent::PointerMoved { position: at(*to) }));
            send(WindowEvent::PointerReleased { position: at(*way.last().unwrap_or(&from)), button });
            wait(400);
        };
        // The middle of each place while they are arranged, and the corner to take it off by.
        let middle = |place: usize| (88.0 + 152.0 * (place % 3) as f32, 260.0 + 162.0 * (place / 3) as f32);
        let corner = |place: usize| (middle(place).0 + 49.0, middle(place).1 - 37.0);

        // A finger is never quite still: its moves come all the while.
        send(WindowEvent::PointerPressed { position: at((88.0, 530.0)), button });
        for i in 0..40 {
            app.window().dispatch_event(WindowEvent::PointerMoved { position: at((88.0 + (i % 3) as f32, 530.0)) });
            wait(16);
        }
        send(WindowEvent::PointerReleased { position: at((88.0, 530.0)), button });
        wait(400);
        assert_eq!((tiles.get_arranging(), order(), told().len(), did(&done), place(&app)), (true, vec![0, 1, 2, 3, 4, 5], 0, vec![], REST), "nothing is opened by it, or moved");
        drag(middle(0), 250, &[middle(1), middle(5)]);
        assert_eq!(order(), [1, 2, 3, 4, 5, 0]);
        let saved = told().pop().unwrap();
        assert_eq!((saved.order[0].as_str(), saved.order[5].as_str()), ("input.in-1", "input.in-0"));
        apply(&app, &m);
        assert_eq!(order(), [1, 2, 3, 4, 5, 0], "what comes from before it was saved changes nothing");
        drag(middle(0), 20, &[middle(3)]);
        finger(&app, middle(2), 60, middle(2));
        assert_eq!((order(), told().len(), did(&done)), (vec![1, 2, 3, 4, 5, 0], 0, vec![]), "a finger that does not wait has none, and a tap opens none");

        finger(&app, corner(0), 60, corner(0));
        assert_eq!((order(), tiles.get_gone().iter().collect::<Vec<_>>(), told().pop().unwrap().off), (vec![2, 3, 4, 5, 0], vec![1], vec!["input.in-1".to_string()]));
        finger(&app, middle(5), 60, middle(5));
        assert_eq!(place(&app), (PageId::AddTile, 0));
        press(&app, Key::Return, 30);
        assert_eq!((place(&app), tiles.get_arranging(), order(), told().pop().unwrap().off.len()), (REST, true, vec![2, 3, 4, 5, 0, 1], 0), "after the others");

        let back = SharedString::from(Key::Escape);
        app.window().dispatch_event(WindowEvent::KeyPressed { text: back.clone() });
        for _ in 0..5 {
            wait(50);
            app.window().dispatch_event(WindowEvent::KeyPressRepeated { text: back.clone() });
        }
        app.window().dispatch_event(WindowEvent::KeyReleased { text: back });
        assert_eq!((tiles.get_arranging(), place(&app), did(&done)), (false, REST, vec![]), "Back is for Done, and not for the TV, however long it is held");
        wait(500);
        finger(&app, (88.0, 530.0), 60, (88.0, 530.0));
        assert_eq!((place(&app), did(&done)), (PLAYING, vec!["input in-2".to_string()]), "the one that is there now");
        nav.invoke_lights_up(false);
        press(&app, "h", 900);
        assert_eq!(place(&app), (PageId::Inputs, 5), "the ring is on what is on, where that is now");

        // Nothing is left of the ring as they are arranged, nor where its tile goes.
        tiles.set_arranging(true);
        wait(50);
        assert_eq!(place(&app), REST);
        tiles.set_arranging(false);
        press(&app, "h", 900);
        apply(&app, &on(2, 1));
        wait(50);
        assert_eq!(place(&app), (PageId::Inputs, 2));
        apply(&app, &m);

        // With none left there is the way back alone.
        nav.invoke_lights_up(false);
        (0..6).for_each(|tile| tiles.invoke_take_off(tile));
        finger(&app, (88.0, 530.0), 60, (88.0, 530.0));
        assert_eq!((place(&app), did(&done)), ((PageId::AddTile, 0), vec![]));
        nav.invoke_activate(3);
        assert_eq!((place(&app), order()), ((PageId::AddTile, 3), vec![3]));
        nav.invoke_activate(5);
        assert_eq!(order(), [3], "there is no such one");
        nav.invoke_back();
        press(&app, "m", 900);
        assert_eq!((place(&app).0, tiles.get_arranging()), (PageId::Menu, false));
    }

    #[test]
    fn two_apps_of_one_name_are_two_tiles_and_a_finger_keeps_none_that_goes() {
        use slint::platform::PointerEventButton;
        let app = a_window();
        let mut m = on(1, 3);
        m.home.apps[2].name = m.home.apps[0].name.clone();
        apply(&app, &m);
        crate::view::tiles::listen(&app, &tokio::sync::mpsc::unbounded_channel().0);
        let tiles = app.global::<Tiles>();
        tiles.set_arranging(true);
        tiles.invoke_take_off(3);
        assert_eq!((tiles.get_order().iter().collect::<Vec<_>>(), tiles.get_gone().row_count()), (vec![0, 1, 2], 1));
        tiles.set_arranging(false);
        app.global::<Nav>().invoke_lights_up(false);
        // The tile under the finger goes, and the next ones are not dragged in its place.
        let (at, button) = (|x, y| slint::LogicalPosition::new(x, y), PointerEventButton::Left);
        app.window().dispatch_event(WindowEvent::PointerPressed { position: at(392.0, 530.0), button });
        wait(600);
        assert!(tiles.get_arranging());
        apply(&app, &on(1, 1));
        wait(50);
        app.window().dispatch_event(WindowEvent::PointerMoved { position: at(88.0, 260.0) });
        app.window().dispatch_event(WindowEvent::PointerReleased { position: at(88.0, 260.0), button });
        wait(50);
        assert_eq!(tiles.get_order().iter().collect::<Vec<_>>(), [0, 1]);
        // And the next finger has the one it is on.
        finger(&app, (88.0, 260.0), 300, (240.0, 260.0));
        assert_eq!(tiles.get_order().iter().collect::<Vec<_>>(), [1, 0]);
        // Nor does it keep the place of one for which another has come, as those of another box do.
        app.window().dispatch_event(WindowEvent::PointerPressed { position: at(88.0, 260.0), button });
        wait(300);
        app.window().dispatch_event(WindowEvent::PointerMoved { position: at(110.0, 280.0) });
        let mut other = on(1, 1);
        other.home.apps[0].name = "Another".into();
        apply(&app, &other);
        wait(50);
        app.window().dispatch_event(WindowEvent::PointerMoved { position: at(92.0, 262.0) });
        app.window().dispatch_event(WindowEvent::PointerReleased { position: at(92.0, 262.0), button });
        wait(50);
        assert_eq!(tiles.get_order().iter().collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn the_app_that_was_touched_is_the_one_that_opens() {
        let app = a_window();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        crate::view::tiles::listen(&app, &tx);
        apply(&app, &on(2, 3));
        app.global::<Tiles>().invoke_open_app(1);
        assert!(matches!(rx.try_recv(), Ok(crate::app::UiAction::OpenHomeApp(a)) if a.target == "app.1"));
        app.global::<Tiles>().invoke_open_app(3);
        assert!(rx.try_recv().is_err(), "there is no such one");
    }

    #[test]
    fn a_tile_is_dragged_past_what_is_on_the_screen() {
        use slint::platform::PointerEventButton;
        let app = a_window();
        apply(&app, &on(3, 20));
        crate::view::tiles::listen(&app, &tokio::sync::mpsc::unbounded_channel().0);
        let tiles = app.global::<Tiles>();
        app.global::<Nav>().invoke_lights_up(false);
        let (at, button) = (|x, y| slint::LogicalPosition::new(x, y), PointerEventButton::Left);
        finger(&app, (88.0, 530.0), 600, (88.0, 530.0));
        app.window().dispatch_event(WindowEvent::PointerPressed { position: at(88.0, 260.0), button });
        wait(300);
        app.window().dispatch_event(WindowEvent::PointerMoved { position: at(392.0, 790.0) });
        wait(100);
        let there = tiles.get_places().row_data(0).unwrap();
        assert!((9..14).contains(&there), "{there} is at the lower edge");
        wait(4000);
        assert_eq!(tiles.get_places().row_data(0), Some(22), "the list went on under it, to its end");
        app.window().dispatch_event(WindowEvent::PointerMoved { position: at(88.0, 200.0) });
        wait(4000);
        assert_eq!(tiles.get_places().row_data(0), Some(0), "and back");
        app.window().dispatch_event(WindowEvent::PointerReleased { position: at(88.0, 200.0), button });
        wait(100);
    }

    #[test]
    fn a_library_beside_the_screen_is_not_left_with_the_keys() {
        let app = a_window();
        apply(&app, &on(2, 0));
        let (nav, pages) = (app.global::<Nav>(), app.global::<Pages>());
        pages.set_has_library(true);
        let came = Rc::new(RefCell::new(Vec::new()));
        pages.on_came_to({ let came = came.clone(); move |side| came.borrow_mut().push(side) });
        pages.set_page(1);
        wait(100);
        nav.invoke_open_home();
        wait(100);
        assert_eq!((place(&app), came.take()), (REST, vec![crate::Side::Library, crate::Side::Screen]));
    }

    #[test]
    fn the_cards_are_a_list_still() {
        let app = a_window();
        apply(&app, &on(3, 2));
        let (nav, prefs, menu) = (app.global::<Nav>(), app.global::<Prefs>(), app.global::<crate::Menu>());
        let opens_on = || menu.get_rows().row_data(menu.invoke_row(crate::MenuItem::OpensOn) as usize).unwrap().value.to_string();
        nav.invoke_lights_up(false);
        assert_eq!((place(&app), opens_on()), (REST, "Home screen".into()));
        prefs.set_home(HomeLook::Cards);
        assert_eq!((app.global::<Tiles>().get_count(), opens_on()), (3, "Now Playing".into()), "the inputs alone");
        // Nothing on them leads to Now Playing, so the remote opens on that, and all that was opened leads back there.
        nav.invoke_leave();
        assert_eq!(place(&app), PLAYING);
        nav.invoke_lights_up(true);
        assert_eq!(place(&app), PLAYING);
        nav.invoke_open_home();
        assert_eq!(place(&app), (PageId::Inputs, 1));
        press(&app, Key::Escape, 30);
        assert_eq!(place(&app), PLAYING);
        // To open on the home screen is to have one.
        prefs.invoke_next_opens();
        assert_eq!((prefs.get_home(), opens_on()), (HomeLook::Tiles, "Home screen".into()));
        prefs.invoke_next_opens();
        assert_eq!((prefs.get_home(), opens_on()), (HomeLook::Tiles, "Now Playing".into()));
    }
}
