//! What the home screen has beside the inputs: the apps pinned for the TV boxes, and what plays on another device.

use crate::app::model::Model;
use crate::app::UiAction;
use crate::view::pages::app_tile;
use crate::{AppWindow, PinnedApp, Tiles};
use buttons::Button;
use slint::{ComponentHandle, Model as _, ModelRc, VecModel};
use tokio::sync::mpsc;

pub(super) fn show(app: &AppWindow, m: &Model) {
    let g = app.global::<Tiles>();
    let apps: Vec<PinnedApp> = m.home.apps.iter().map(|a| app_tile(&a.target, &a.name, &a.place)).collect();
    if g.get_apps().iter().ne(apps.iter().cloned()) {
        g.set_apps(ModelRc::new(VecModel::from(apps)));
    }
    let other = m.home.other.clone().unwrap_or_default();
    g.set_other_place(other.place.into());
    g.set_other_paused(other.paused);
    g.set_other_leads(other.leads);
    g.set_other(other.title.into());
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
    g.on_open_app(move |at| drop(to.send(UiAction::OpenHomeApp(at.max(0) as usize))));
    let to = actions.clone();
    g.on_at_home(move |yes| drop(to.send(UiAction::AtHome(yes))));
}
