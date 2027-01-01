//! The AV receiver's pages: what it makes of the sound, its speakers, its input and its volume.

use crate::app::UiAction;
use crate::view::ui;
use crate::{AppWindow, Choice};
use host::{Amp, AmpIntent};
use slint::{ComponentHandle, Model as _, ModelRc, VecModel};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::mpsc;

/// What was shown last, for the touches to go on from.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Option<Amp>>>);

/// The one on the screen.
static SCREEN: LazyLock<Shown> = LazyLock::new(Shown::default);

pub(crate) fn show(weak: &slint::Weak<AppWindow>, amp: Option<Amp>) {
    if std::mem::replace(&mut *SCREEN.0.lock().unwrap(), amp.clone()) != amp {
        ui(weak, move |app| put(&app, amp));
    }
}

pub(crate) fn listen(app: &AppWindow, actions: &mpsc::UnboundedSender<UiAction>) {
    SCREEN.listen(app, actions);
}

fn place(at: Option<usize>) -> i32 {
    at.map_or(-1, |i| i as i32)
}

pub(super) fn put(app: &AppWindow, amp: Option<Amp>) {
    let g = app.global::<crate::Amp>();
    g.set_has(amp.is_some());
    super::tiles::fit(app);
    let Some(a) = amp else { return };
    g.set_name(a.name.into());
    g.set_icon(a.icon.into());
    g.set_there(a.there);
    g.set_on(a.on);
    g.set_sound(a.sound.now.into());
    // A row that stays as it is keeps the finger that is on it.
    let set = |now: ModelRc<Choice>, rows: Vec<Choice>, set: &dyn Fn(ModelRc<Choice>)| {
        if now.iter().ne(rows.iter().cloned()) {
            set(ModelRc::new(VecModel::from(rows)));
        }
    };
    let row = |label: &str, value: &str, checked: bool| Choice { label: label.into(), value: value.into(), checked, ..Choice::default() };
    let modes = a.sound.modes.iter().enumerate().map(|(i, m)| row(&m.target.name, about(m.about), a.sound.mode == Some(i))).collect();
    set(g.get_modes(), modes, &|rows| g.set_modes(rows));
    g.set_mode(place(a.sound.mode));
    let quick: Vec<i32> = (0..).zip(&a.sound.modes).filter(|(_, m)| m.quick).map(|(i, _)| i).collect();
    if g.get_quick().iter().ne(quick.iter().copied()) {
        g.set_quick(ModelRc::new(VecModel::from(quick)));
    }
    g.set_presets(a.sound.presets.len() as i32);
    g.set_preset(place(a.sound.preset));
    let sources = a.sources.unwrap_or_default();
    let on = sources.list.iter().position(|name| *name == sources.current);
    set(g.get_inputs(), sources.list.iter().enumerate().map(|(i, name)| row(name, "", on == Some(i))).collect(), &|rows| g.set_inputs(rows));
    g.set_input_at(place(on));
    g.set_input(sources.current.into());
    g.set_has_volume(a.volume.is_some());
    if let Some(v) = a.volume {
        g.set_volume(v.level);
        g.set_loud(v.level as f32 / v.max.max(1) as f32);
        g.set_muted(v.muted);
    }
}

/// The driver's remark on a mode, in the user's language.
fn about(english: &str) -> &str {
    match english {
        "As the film or song has it" => i18n::tr("As the film or song has it"),
        "Display off" => i18n::tr("Display off"),
        other => other,
    }
}

impl Shown {
    /// What a touch asks for, from what is shown.
    fn listen(&self, app: &AppWindow, actions: &mpsc::UnboundedSender<UiAction>) {
        let g = app.global::<crate::Amp>();
        let tell = |of: fn(&Amp, usize) -> Option<AmpIntent>| {
            let (shown, actions) = (self.0.clone(), actions.clone());
            move |at: i32| {
                let intent = usize::try_from(at).ok().and_then(|at| of(shown.lock().unwrap().as_ref()?, at));
                if let Some(intent) = intent {
                    let _ = actions.send(UiAction::Amp(intent));
                }
            }
        };
        g.on_set_mode(tell(|a, i| a.sound.modes.get(i).map(|m| AmpIntent::Run(m.target.id.clone()))));
        g.on_set_preset(tell(|a, i| a.sound.presets.get(i).map(|p| AmpIntent::Run(p.id.clone()))));
        g.on_set_input(tell(|a, i| a.sources.as_ref()?.list.get(i).cloned().map(AmpIntent::Input)));
        let louder = tell(|_, up| Some(AmpIntent::Louder(up == 1)));
        g.on_louder(move |up| louder(up.into()));
        let turn_on = tell(|_, _| Some(AmpIntent::TurnOn));
        g.on_turn_on(move || turn_on(0));
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::view::library::tests::a_window;
    use r3cui_sdk::api::{Sound, SoundMode, Sources, Target, Volume};

    pub(crate) fn an_amp() -> Amp {
        let target = |id: &str| Target { id: id.into(), name: id.to_uppercase() };
        let mode = |id: &str, about: &'static str, quick: bool| SoundMode { target: target(id), about, quick };
        Amp {
            name: "Receiver".into(),
            there: true,
            on: true,
            sound: Sound { now: "Dolby Atmos".into(), modes: vec![mode("auto", "Display off", false), mode("movie", "", true), mode("music", "", true), mode("game", "", true), mode("direct", "", true)], mode: Some(4), presets: vec![target("one"), target("two")], preset: Some(0) },
            volume: Some(Volume { level: 49, max: 98, muted: false, floor_db: None, blind: false }),
            sources: Some(Sources { current: "Film".into(), list: vec!["TV".into(), "Film".into()] }),
            ..Amp::default()
        }
    }

    #[test]
    fn a_touch_asks_for_what_it_shows() {
        let app = a_window();
        let (tx, mut asked) = mpsc::unbounded_channel();
        let shown = Shown::default();
        shown.listen(&app, &tx);
        let g = app.global::<crate::Amp>();
        g.invoke_turn_on();
        assert!(asked.try_recv().is_err(), "there is none");
        *shown.0.lock().unwrap() = Some(an_amp());
        put(&app, Some(an_amp()));
        assert_eq!((g.get_modes().row_count(), g.get_mode(), g.get_quick().iter().collect::<Vec<_>>(), g.get_presets(), g.get_preset()), (5, 4, vec![1, 2, 3, 4], 2, 0));
        assert_eq!((g.get_input_at(), g.get_input().as_str(), g.get_volume(), g.get_loud()), (1, "Film", 49, 0.5));
        let rows = g.get_modes();
        put(&app, Some(Amp { volume: None, ..an_amp() }));
        assert!(rows == g.get_modes() && !g.get_has_volume(), "the rows stay");
        g.invoke_set_mode(1);
        g.invoke_set_mode(9);
        g.invoke_set_mode(-1);
        g.invoke_set_preset(1);
        g.invoke_set_input(0);
        g.invoke_louder(true);
        g.invoke_louder(false);
        g.invoke_turn_on();
        let mut all = Vec::new();
        while let Ok(UiAction::Amp(intent)) = asked.try_recv() {
            all.push(intent);
        }
        assert_eq!(all, [AmpIntent::Run("movie".into()), AmpIntent::Run("two".into()), AmpIntent::Input("TV".into()), AmpIntent::Louder(true), AmpIntent::Louder(false), AmpIntent::TurnOn]);
    }
}
