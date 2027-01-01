//! What the home screen has beside the inputs: the apps pinned for the TV boxes, and what plays on another device.

use crate::app::model::{HomeApp, Model};
use crate::app::UiAction;
use crate::view::pages::app_tile;
use crate::{Air, Amp, AppWindow, Lamps, PinnedApp, Tiles};
use buttons::Button;
use host::home::{Home, AIRCON, AMP, LIGHTS};
use slint::{ComponentHandle, Model as _, ModelRc, VecModel};
use std::cell::RefCell;
use tokio::sync::mpsc;

/// The tiles there are and how the user has them. While they are arranged, this is ahead of what is saved.
#[derive(Default)]
struct State {
    /// The inputs and then the apps, by their ids; and those apps.
    shown: Vec<String>,
    apps: Vec<HomeApp>,
    all: Vec<String>,
    home: Home,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

pub(super) fn show(app: &AppWindow, m: &Model) {
    let g = app.global::<Tiles>();
    let apps: Vec<PinnedApp> = m.home.apps.iter().map(|a| app_tile(&a.target, &a.name, &a.place)).collect();
    if g.get_apps().iter().ne(apps.iter().cloned()) {
        g.set_apps(ModelRc::new(VecModel::from(apps)));
    }
    STATE.with_borrow_mut(|s| {
        s.apps.clone_from(&m.home.apps);
        s.shown = m.inputs.iter().map(|i| Home::input(&i.id)).collect();
        for a in &m.home.apps {
            let id = Home::app(&a.name);
            // A box may have two of one name.
            let is_second = s.shown.contains(&id);
            s.shown.push(if is_second { Home::app(&format!("{} {}", a.name, a.target)) } else { id });
        }
        if !g.get_arranging() {
            s.home.clone_from(&m.home.arranged);
        }
    });
    fit(app);
    let other = m.home.other.clone().unwrap_or_default();
    g.set_other_place(other.place.into());
    g.set_other_paused(other.paused);
    g.set_other_leads(other.leads);
    g.set_other(other.title.into());
}

/// Gives each tile its place. The lights, the air conditioner and the receiver come and go by themselves.
pub(super) fn fit(app: &AppWindow) {
    let g = app.global::<Tiles>();
    let (lights, air, amp) = (app.global::<Lamps>().get_all().row_count() > 0, app.global::<Air>().get_has(), app.global::<Amp>().get_has());
    let (order, places, gone, others) = STATE.with_borrow_mut(|s| {
        let before = std::mem::replace(&mut s.all, s.shown.clone());
        s.all.extend([(lights, LIGHTS), (air, AIRCON), (amp, AMP)].into_iter().filter(|(there, _)| *there).map(|(_, id)| id.to_string()));
        let order = s.home.arranged(&s.all);
        let places: Vec<i32> = (0..s.all.len()).map(|tile| order.iter().position(|o| *o == tile).map_or(-1, |at| at as i32)).collect();
        (order, places, s.home.gone(&s.all), s.all != before)
    });
    if others {
        g.set_counted(g.get_counted().wrapping_add(1));
    }
    let set = |now: ModelRc<i32>, all: Vec<i32>, set: &dyn Fn(ModelRc<i32>)| {
        if now.iter().ne(all.iter().copied()) {
            set(ModelRc::new(VecModel::from(all)));
        }
    };
    let whole = |all: Vec<usize>| all.into_iter().map(|i| i as i32).collect();
    set(g.get_places(), places, &|all| g.set_places(all));
    set(g.get_order(), whole(order), &|all| g.set_order(all));
    set(g.get_gone(), whole(gone), &|all| g.set_gone(all));
}

/// Changes how the user has them.
fn change(app: &AppWindow, how: impl FnOnce(&mut Home, &[String])) {
    STATE.with_borrow_mut(|s| how(&mut s.home, &s.all));
    fit(app);
}

pub(crate) fn listen(app: &AppWindow, actions: &mpsc::UnboundedSender<UiAction>) {
    let g = app.global::<Tiles>();
    let tell = |action: fn() -> UiAction| {
        let actions = actions.clone();
        move || drop(actions.send(action()))
    };
    g.on_open_other(tell(|| UiAction::GoElsewhere));
    g.on_play_pause_other(tell(|| UiAction::PlayPauseElsewhere));
    let to = actions.clone();
    g.on_skip(move |on| drop(to.send(UiAction::Button(if on { Button::Next } else { Button::Prev }))));
    let to = actions.clone();
    g.on_open_app(move |at| {
        // The one that is seen there, whatever has come on since.
        if let Some(app) = STATE.with_borrow(|s| s.apps.get(at.max(0) as usize).cloned()) {
            let _ = to.send(UiAction::OpenHomeApp(app));
        }
    });
    let weak = app.as_weak();
    g.on_put(move |tile, place| {
        let Some(app) = weak.upgrade() else { return };
        change(&app, |home, all| if let Some(id) = all.get(tile.max(0) as usize) { home.put(all, id, place.max(0) as usize) });
    });
    let settled = { let to = actions.clone(); move || drop(to.send(UiAction::ArrangeHome(STATE.with_borrow(|s| s.home.clone())))) };
    g.on_settled(settled.clone());
    let (weak, done) = (app.as_weak(), settled.clone());
    g.on_take_off(move |tile| {
        let Some(app) = weak.upgrade() else { return };
        change(&app, |home, all| if let Some(id) = all.get(tile.max(0) as usize) { home.take_off(id) });
        done();
    });
    let weak = app.as_weak();
    g.on_bring_back(move |tile| {
        let Some(app) = weak.upgrade() else { return };
        change(&app, |home, all| if let Some(id) = all.get(tile.max(0) as usize) { home.bring_back(all, id) });
        settled();
    });
    let to = actions.clone();
    g.on_at_home(move |yes| drop(to.send(UiAction::AtHome(yes))));
}
