//! How the user has the tiles of the home screen: in which order, and which of them they took off it.

use serde::{Deserialize, Serialize};

/// Tiles go by their ids: `input`, `app`, `LIGHTS`, `AIRCON` and `AMP`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Home {
    /// What is not in it comes after the others. One in it may not be there just now, as the lights while their server is off.
    pub order: Vec<String>,
    pub off: Vec<String>,
}

pub const LIGHTS: &str = "lights";
pub const AIRCON: &str = "aircon";
pub const AMP: &str = "amp";

impl Home {
    pub fn input(id: &str) -> String {
        format!("input.{id}")
    }

    /// One that several boxes have has one tile, by its name.
    pub fn app(name: &str) -> String {
        format!("app.{}", name.to_lowercase())
    }

    pub(crate) fn is_untouched(&self) -> bool {
        *self == Self::default()
    }

    /// Which of `all` is in each place of the screen.
    pub fn arranged(&self, all: &[String]) -> Vec<usize> {
        let mut there: Vec<usize> = (0..all.len()).filter(|i| !self.off.contains(&all[*i])).collect();
        there.sort_by_key(|i| self.order.iter().position(|o| *o == all[*i]).unwrap_or(usize::MAX));
        there
    }

    /// Which of `all` were taken off.
    pub fn gone(&self, all: &[String]) -> Vec<usize> {
        (0..all.len()).filter(|i| self.off.contains(&all[*i])).collect()
    }

    /// Puts one of `all` in this place among those on the screen; the others make room.
    pub fn put(&mut self, all: &[String], id: &str, place: usize) {
        for tile in all {
            if !self.order.contains(tile) {
                self.order.push(tile.clone());
            }
        }
        self.order.retain(|o| o != id);
        let others: Vec<&String> = self.arranged(all).into_iter().map(|i| &all[i]).filter(|tile| *tile != id).collect();
        let at = |tile: &String| self.order.iter().position(|o| o == tile);
        // In the last place it is right behind the one before it, and what is not there just now stays behind both.
        let here = others.get(place).and_then(|next| at(next)).or_else(|| Some(at(others.last()?)? + 1)).unwrap_or(0);
        self.order.insert(here, id.into());
    }

    /// There is no such tile any more.
    pub(crate) fn forget(&mut self, id: &str) {
        self.order.retain(|o| o != id);
        self.off.retain(|o| o != id);
    }

    /// The same tile goes by another id from here on.
    pub(crate) fn rename(&mut self, id: &str, to: &str) {
        for all in [&mut self.order, &mut self.off] {
            if all.iter().any(|o| o == to) {
                all.retain(|o| o != id);
            }
            all.iter_mut().filter(|o| *o == id).for_each(|o| *o = to.into());
        }
    }

    pub fn take_off(&mut self, id: &str) {
        if !self.off.iter().any(|o| o == id) {
            self.off.push(id.into());
        }
    }

    /// It comes after the others.
    pub fn bring_back(&mut self, all: &[String], id: &str) {
        self.off.retain(|o| o != id);
        self.put(all, id, usize::MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_go_where_they_are_put_and_come_back_after_the_others() {
        let all = |ids: &str| ids.split(' ').map(String::from).collect::<Vec<_>>();
        let seen = |home: &Home, ids: &str| { let all = all(ids); home.arranged(&all).into_iter().map(|i| all[i].clone()).collect::<Vec<_>>().join(" ") };
        let mut home = Home::default();
        assert_eq!(seen(&home, "a b c d"), "a b c d");
        home.put(&all("a b c d"), "d", 0);
        assert_eq!(seen(&home, "a b c d"), "d a b c");
        home.put(&all("a b c d"), "d", 2);
        assert_eq!(seen(&home, "a b c d"), "a b d c");
        home.put(&all("a b c d"), "a", 3);
        assert_eq!(seen(&home, "a b c d"), "b d c a");
        // Something new is last, and what is not there for a while keeps its place.
        assert_eq!(seen(&home, "x a b c d"), "b d c a x");
        home.put(&all("a b d"), "a", 0);
        assert_eq!(seen(&home, "a b c d"), "a b d c");
        home.take_off("b");
        home.take_off("b");
        assert_eq!((seen(&home, "a b c d"), home.gone(&all("a b c d")), home.off.len()), ("a d c".into(), vec![1], 1));
        home.put(&all("a b c d"), "c", 1);
        assert_eq!(seen(&home, "a b c d"), "a c d");
        home.bring_back(&all("a b c d"), "b");
        assert_eq!((seen(&home, "a b c d"), home.off.len()), ("a c d b".into(), 0));
        home.put(&all("a b c"), "a", 2);
        assert_eq!(seen(&home, "a b c d"), "c d b a");
        home.put(&all("c d b"), "c", 2);
        assert_eq!(seen(&home, "a b c d"), "d b c a", "what was last and is away comes back as the last");
        home.take_off("b");
        home.rename("b", "x");
        home.rename("a", "d");
        assert_eq!((seen(&home, "a d x c"), home.gone(&all("a d x c"))), ("d c a".into(), vec![2]), "its name is another one");
        home.forget("x");
        assert_eq!(seen(&home, "a d x c"), "d c a x");
    }
}
