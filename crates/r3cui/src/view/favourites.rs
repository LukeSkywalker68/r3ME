//! The channels the user keeps, on a page of their own beside the input's screen.

use crate::view::library::{item, Pictures, Spot};
use crate::view::ui;
use crate::{AppWindow, LibItem, Pages};
use crate::art::{Cut, LibraryPicture};
use r3cui_sdk::api::{Library, LibraryList};
use slint::{ComponentHandle, Model as _, ModelRc, VecModel};
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Favourites {
    shown: Option<Arc<LibraryList>>,
    notice: String,
    pictures: Pictures,
}

impl Favourites {
    pub(crate) fn show(&mut self, weak: &slint::Weak<AppWindow>, favourites: Option<Library>) {
        let (list, notice) = favourites.map_or((None, String::new()), |f| (Some(f.list), f.notice));
        if notice != self.notice {
            self.notice.clone_from(&notice);
            ui(weak, move |app| app.global::<Pages>().set_notice(notice.into()));
        }
        if list == self.shown {
            return;
        }
        self.shown.clone_from(&list);
        if let Some(list) = list {
            self.pictures.want_all(&list, Cut::Bare);
            let pictures = self.pictures.clone();
            ui(weak, move |app| put(&app, &list, &pictures));
            self.pictures.fetch(weak, arrived);
        }
    }
}

/// The tiles stay while there are as many: a finger may rest on one.
fn put(app: &AppWindow, list: &LibraryList, pictures: &Pictures) {
    let row = |e| -> LibItem {
        let e: &r3cui_sdk::api::LibraryItem = e;
        let (poster, awaited) = pictures.here(Cut::Bare, [&e.poster, &e.poster_else]);
        LibItem { awaited, ..item(e, poster.map(LibraryPicture::image).unwrap_or_default()) }
    };
    let g = app.global::<Pages>();
    let model = g.get_favourites();
    if model.row_count() != list.items.len() {
        g.set_favourites(ModelRc::new(VecModel::from(list.items.iter().map(row).collect::<Vec<_>>())));
        return;
    }
    for (i, now) in list.items.iter().map(row).enumerate() {
        if model.row_data(i).as_ref() != Some(&now) {
            model.set_row_data(i, now);
        }
    }
}

fn arrived(app: &AppWindow, spot: Spot, logo: Option<LibraryPicture>) {
    let (Spot::Entry(i), Some(logo)) = (spot, logo) else { return };
    let tiles = app.global::<Pages>().get_favourites();
    if let Some(mut tile) = tiles.row_data(i) {
        (tile.poster, tile.awaited) = (logo.image(), false);
        tiles.set_row_data(i, tile);
    }
}
