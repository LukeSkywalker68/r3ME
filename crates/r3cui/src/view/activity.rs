//! An activity started or turned off from here, over everything while its steps are run, or once they went wrong.

use crate::{Activity, AppWindow};
use r3cui_sdk::api::Progress;
use slint::ComponentHandle;

pub(crate) fn show(app: &AppWindow, progress: Option<&Progress>) {
    let g = app.global::<Activity>();
    // The words stay through the fade-out.
    if let Some(p) = progress {
        g.set_name(p.name.as_str().into());
        g.set_status(status(p).into());
        g.set_detail(p.failed.as_deref().unwrap_or(&p.device).into());
        g.set_progress(if p.of == 0 { 0.0 } else { p.step as f32 / p.of as f32 });
        g.set_failed(p.failed.is_some());
    }
    g.set_shown(progress.is_some());
}

fn status(p: &Progress) -> String {
    let counted = p.step > 0 && p.of > 0;
    match (p.failed.is_some(), p.off) {
        (true, _) if counted => i18n::trf("Stopped at step {} of {}", &[&p.step, &p.of]),
        (true, false) => i18n::tr("Did not start").into(),
        (true, true) => i18n::tr("Did not turn off").into(),
        (false, false) if counted => i18n::trf("Starting, step {} of {}", &[&p.step, &p.of]),
        (false, true) if counted => i18n::trf("Turning off, step {} of {}", &[&p.step, &p.of]),
        (false, false) => i18n::tr("Starting").into(),
        (false, true) => i18n::tr("Turning off").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_shows_after_a_moment_and_any_key_puts_it_away() {
        use slint::platform::{Key, WindowEvent};
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::time::Duration;
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.show().unwrap();
        app.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
        app.global::<crate::Sys>().set_awake(true);
        let done: Rc<RefCell<Vec<String>>> = Rc::default();
        app.global::<Activity>().on_dismiss({
            let (done, weak) = (done.clone(), app.as_weak());
            move || {
                show(&weak.unwrap(), None);
                done.borrow_mut().push("away".into());
            }
        });
        app.global::<crate::Control>().on_key({
            let done = done.clone();
            move |key| done.borrow_mut().push(if key.starts_with(char::from(Key::Return)) { "ok".into() } else { "up".into() })
        });
        let press = |key: Key| {
            let text = slint::SharedString::from(char::from(key).to_string());
            app.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            app.window().dispatch_event(WindowEvent::KeyReleased { text });
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
            std::mem::take(&mut *done.borrow_mut())
        };
        let going = Progress { run: 1, name: "Watch TV".into(), step: 1, of: 4, device: "TV".into(), ..Default::default() };
        show(&app, Some(&going));
        assert_eq!(press(Key::Return), ["ok"], "most are over before there is anything to put away");
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
        assert_eq!(press(Key::Return), ["away"], "OK does no more than that");
        assert_eq!(press(Key::Return), ["ok"]);
        show(&app, Some(&Progress { failed: Some("The TV does not answer".into()), ..going }));
        assert_eq!(app.global::<Activity>().get_detail(), "The TV does not answer");
        assert_eq!(press(Key::UpArrow), ["away", "up"], "a failure is there at once, and the other keys do their own as well");
    }

    #[test]
    fn where_it_is_is_said_with_what_the_core_tells() {
        let says = |off, step, of, failed: bool| status(&Progress { off, step, of, failed: failed.then(|| "why".into()), ..Default::default() });
        assert_eq!([says(false, 2, 5, false), says(false, 0, 0, false)], ["Starting, step 2 of 5", "Starting"]);
        assert_eq!([says(true, 1, 3, false), says(true, 1, 0, false)], ["Turning off, step 1 of 3", "Turning off"]);
        assert_eq!([says(false, 2, 5, true), says(false, 0, 0, true), says(true, 0, 0, true)], ["Stopped at step 2 of 5", "Did not start", "Did not turn off"]);
    }
}
