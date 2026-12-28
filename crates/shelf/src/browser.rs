//! Where the user is in the library: the lists opened from one another, the highlight in each, and which titles still
//! have to be asked for. No IO: the driver asks, and puts the answers in here. `P` is a place, a list of titles or of
//! lists, by whatever the server needs to give it; the default one is the first list.

use crate::words::count;
use r3cui_sdk::api::{Library, LibraryItem, LibraryList, Look, RemoteKey};
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Titles asked for at a time.
pub const PAGE: usize = 60;
/// Titles either side of the highlight that should be there.
const AROUND: usize = 30;
/// Rows a channel key moves by in a list with no letters.
const LEAP: usize = 4;

/// Away from the numbers other drivers give their lists, which the frontend compares too.
static LISTS: AtomicU64 = AtomicU64::new(0x5110_0000_0000);

/// What a library holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Films,
    Series,
    Mixed,
}

impl Kind {
    /// `None` for a library with nothing a TV could be sent.
    pub fn of(library: &str) -> Option<Self> {
        match library.trim().to_ascii_lowercase().as_str() {
            "movie" | "movies" => Some(Self::Films),
            "series" | "tv" | "show" | "tvshows" => Some(Self::Series),
            "mixed" => Some(Self::Mixed),
            _ => None,
        }
    }

    pub fn count(self, n: usize) -> String {
        match self {
            Self::Films => count(n, "movie", "movies"),
            Self::Series => count(n, "show", "shows"),
            Self::Mixed => count(n, "title", "titles"),
        }
    }
}

/// Consecutive titles under one letter, from `position` on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Run {
    pub letter: String,
    pub position: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Open<P> {
    /// Not there yet.
    #[default]
    Nothing,
    Place(P),
    /// A film or an episode, by what the server knows it by.
    Play(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Card<P> {
    pub item: LibraryItem,
    pub open: Open<P>,
}

/// A list as first loaded: its size, and its first titles.
#[derive(Debug, Clone, Default)]
pub struct Contents<P> {
    pub heading: String,
    pub count: String,
    pub look: Look,
    /// All its titles, `cards` being the first of them.
    pub total: usize,
    pub cards: Vec<Card<P>>,
    /// Where each letter starts, for a list in title order.
    pub runs: Vec<Run>,
    /// What a request for another part of the list has to carry.
    pub cursor: String,
    pub focus: usize,
}

#[derive(Debug)]
struct Shelf<P> {
    place: P,
    list: Arc<LibraryList>,
    opens: Vec<Open<P>>,
    focus: usize,
    runs: Vec<Run>,
    cursor: String,
    /// The pages asked for or here.
    asked: HashSet<usize>,
}

/// A part of the list on show to ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want<P> {
    pub list: u64,
    pub place: P,
    pub offset: usize,
    pub cursor: String,
}

#[derive(Debug, Default)]
pub struct Browser<P> {
    stack: Vec<Shelf<P>>,
}

impl<P: Clone + PartialEq + Default> Browser<P> {
    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    pub fn at_home(&self) -> bool {
        self.stack.len() <= 1
    }

    pub fn place(&self) -> Option<&P> {
        self.stack.last().map(|s| &s.place)
    }

    /// What the wall shows. `over`: it lies over something else, which going back from the first list returns to.
    pub fn library(&self, notice: &str, over: bool) -> Option<Library> {
        self.stack.last().map(|s| Library { list: s.list.clone(), focus: s.focus, notice: notice.into(), back: over || !self.at_home() })
    }

    /// Goes into a list. Home starts over.
    pub fn enter(&mut self, place: P, contents: Contents<P>) {
        if place == P::default() {
            self.stack.clear();
        }
        self.stack.push(Shelf::new(place, contents));
    }

    /// The first list, read again: it changes underneath without moving the user, who may be further in.
    pub fn renew_home(&mut self, contents: Contents<P>) {
        let Some(home) = self.stack.first_mut() else { return self.enter(P::default(), contents) };
        let mut new = Shelf::new(P::default(), contents);
        if new.list.items == home.list.items {
            return;
        }
        if new.opens == home.opens {
            // The same lists with something new in them, or only with new links to their pictures: it stays the list on
            // show, which does not come in afresh.
            let LibraryList { heading, count, items, .. } = &*new.list;
            home.list = Arc::new(LibraryList { revision: home.list.revision + 1, heading: heading.clone(), count: count.clone(), items: items.clone(), ..*home.list });
            return;
        }
        let focus = home.opens.get(home.focus);
        new.focus = focus.and_then(|f| new.opens.iter().position(|o| o == f)).unwrap_or(0);
        *home = new;
    }

    /// `false` on the first list: there is nothing to go back to.
    pub fn back(&mut self) -> bool {
        if self.at_home() {
            return false;
        }
        self.stack.pop();
        true
    }

    pub fn home(&mut self) {
        self.stack.truncate(1);
    }

    pub fn focused(&self) -> Open<P> {
        self.stack.last().and_then(|s| s.opens.get(s.focus)).cloned().unwrap_or_default()
    }

    pub fn focused_title(&self) -> String {
        self.stack.last().and_then(|s| s.list.items.get(s.focus)).map(|i| i.title.clone()).unwrap_or_default()
    }

    pub fn focus(&mut self, at: usize) {
        if let Some(s) = self.stack.last_mut() {
            s.focus = at.min(s.opens.len().saturating_sub(1));
        }
    }

    /// Moves the highlight for a direction or channel key.
    pub fn step(&mut self, key: RemoteKey) {
        let Some(s) = self.stack.last() else { return };
        let (at, last, columns) = (s.focus, s.opens.len().saturating_sub(1), s.list.look.columns());
        let to = match key {
            RemoteKey::Right => at + 1,
            RemoteKey::Left => at.saturating_sub(1),
            // Down from the row before a short last one lands on its end.
            RemoteKey::Down if at / columns == last / columns => at,
            RemoteKey::Down => at + columns,
            RemoteKey::Up => at.checked_sub(columns).unwrap_or(at),
            RemoteKey::ChannelDown => s.next_letter().unwrap_or(at + LEAP * columns),
            RemoteKey::ChannelUp => s.previous_letter().unwrap_or(at.saturating_sub(LEAP * columns)),
            _ => at,
        };
        self.focus(to);
    }

    /// The parts of the list around the highlight that nobody asked for yet; they count as asked for from here on.
    pub fn wants(&mut self) -> Vec<Want<P>> {
        let Some(s) = self.stack.last_mut() else { return Vec::new() };
        if s.opens.is_empty() {
            return Vec::new();
        }
        let first = s.focus.saturating_sub(AROUND) / PAGE;
        let last = (s.focus + AROUND).min(s.opens.len() - 1) / PAGE;
        (first..=last).filter(|p| s.asked.insert(*p)).map(|p| Want { list: s.list.id, place: s.place.clone(), offset: p * PAGE, cursor: s.cursor.clone() }).collect()
    }

    /// The answer to a `Want`; `None` when it failed, so that it is asked again.
    pub fn arrived(&mut self, list: u64, offset: usize, cards: Option<Vec<Card<P>>>) {
        let Some(s) = self.stack.iter_mut().find(|s| s.list.id == list) else { return };
        let Some(cards) = cards else {
            s.asked.remove(&(offset / PAGE));
            // What it carried may be what the server refused: a window into a list lasts only so long.
            s.cursor.clear();
            return;
        };
        let mut items = s.list.items.clone();
        for (i, card) in cards.into_iter().enumerate() {
            if let Some(slot) = items.get_mut(offset + i) {
                (*slot, s.opens[offset + i]) = (card.item, card.open);
            }
        }
        s.list = Arc::new(LibraryList { revision: s.list.revision + 1, items, heading: s.list.heading.clone(), count: s.list.count.clone(), ..*s.list });
    }

    /// Where the letters of a list start, told later than the list itself.
    pub fn lettered(&mut self, list: u64, runs: Vec<Run>) {
        if let Some(s) = self.stack.iter_mut().find(|s| s.list.id == list) {
            s.runs = runs;
        }
    }

    /// The titles around the highlight are to be read again: something was watched since, or their pictures' links
    /// have run out.
    pub fn stale(&mut self) {
        if let Some(s) = self.stack.last_mut() {
            s.asked.clear();
        }
    }
}

impl<P: Clone> Shelf<P> {
    fn new(place: P, c: Contents<P>) -> Self {
        let total = c.total.max(c.cards.len());
        let asked = (0..c.cards.len().div_ceil(PAGE)).collect();
        let (mut items, mut opens): (Vec<_>, Vec<_>) = c.cards.into_iter().map(|c| (c.item, c.open)).unzip();
        items.resize(total, LibraryItem::default());
        opens.resize(total, Open::Nothing);
        let list = LibraryList { id: LISTS.fetch_add(1, Ordering::Relaxed), revision: 0, heading: c.heading, count: c.count, look: c.look, items };
        Self { place, list: Arc::new(list), opens, focus: c.focus.min(total.saturating_sub(1)), runs: c.runs, cursor: c.cursor, asked }
    }

    fn letter(&self) -> Option<usize> {
        self.runs.iter().rposition(|r| r.position <= self.focus)
    }

    fn next_letter(&self) -> Option<usize> {
        let next = self.runs.get(self.letter()? + 1);
        Some(next.map_or(self.opens.len().saturating_sub(1), |r| r.position))
    }

    /// The start of this letter, or of the one before when there already.
    fn previous_letter(&self) -> Option<usize> {
        let at = self.letter()?;
        let start = self.runs[at].position;
        Some(if start < self.focus { start } else { self.runs[at.saturating_sub(1)].position })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RemoteKey::*;

    #[derive(Debug, Clone, Default, PartialEq)]
    enum Place {
        #[default]
        Home,
        Films,
        Watchlist,
    }
    type Card = super::Card<Place>;
    type Browser = super::Browser<Place>;

    fn cards(range: std::ops::Range<usize>) -> Vec<Card> {
        range.map(|i| Card { item: LibraryItem { title: format!("t{i}"), ..Default::default() }, open: Open::Play(i.to_string()) }).collect()
    }

    fn films() -> Place {
        Place::Films
    }

    fn in_films(total: usize) -> Browser {
        let mut b = Browser::default();
        b.enter(Place::Home, Contents { cards: cards(0..2), ..Default::default() });
        let runs = [("A", 0), ("B", 5), ("D", 100)].map(|(l, position)| Run { letter: l.into(), position }).to_vec();
        b.enter(films(), Contents { total, cards: cards(0..total.min(PAGE)), runs, cursor: "w".into(), ..Default::default() });
        b
    }

    fn at(b: &Browser) -> usize {
        b.library("", false).unwrap().focus
    }

    #[test]
    fn the_highlight_walks_the_grid_and_stops_at_its_edges() {
        let mut b = in_films(8);
        for (key, to) in [(Left, 0), (Up, 0), (Right, 1), (Down, 4), (Down, 7), (Down, 7), (Right, 7), (Up, 4)] {
            b.step(key);
            assert_eq!(at(&b), to, "{key:?}");
        }
        b.focus(5);
        b.step(Down);
        assert_eq!(at(&b), 7, "onto the short last row");
    }

    #[test]
    fn of_cards_there_are_two_in_a_row() {
        let mut b = Browser::default();
        b.enter(Place::Home, Contents { cards: cards(0..5), look: Look::Cards, ..Default::default() });
        for (key, to) in [(Down, 2), (Right, 3), (Down, 4), (Down, 4), (Up, 2), (Up, 0), (Up, 0), (ChannelDown, 4), (ChannelUp, 0)] {
            b.step(key);
            assert_eq!(at(&b), to, "{key:?}");
        }
    }

    #[test]
    fn channel_keys_go_from_letter_to_letter() {
        let mut b = in_films(240);
        for (key, to) in [(ChannelDown, 5), (ChannelDown, 100), (ChannelDown, 239), (ChannelUp, 100), (ChannelUp, 5), (ChannelUp, 0), (ChannelUp, 0)] {
            b.step(key);
            assert_eq!(at(&b), to, "{key:?}");
        }
        b.home();
        b.step(ChannelDown);
        assert_eq!(at(&b), 1, "no letters: a leap, held to the end");
    }

    #[test]
    fn the_letters_may_come_after_the_list() {
        let mut b = Browser::default();
        b.enter(films(), Contents { cards: cards(0..40), ..Default::default() });
        let list = b.library("", false).unwrap().list.id;
        b.lettered(list + 1, vec![Run { letter: "B".into(), position: 3 }]);
        b.step(ChannelDown);
        assert_eq!(at(&b), 12, "another list's: still a leap");
        b.lettered(list, [("A", 0), ("Q", 20)].map(|(l, position)| Run { letter: l.into(), position }).to_vec());
        b.step(ChannelDown);
        assert_eq!(at(&b), 20);
        assert_eq!(b.library("", false).unwrap().list.id, list, "the list on show stays");
    }

    #[test]
    fn titles_are_asked_for_once_as_the_highlight_nears_them() {
        let mut b = in_films(240);
        assert_eq!(b.wants(), [], "the first page came with the list");
        b.focus(100);
        let wants = b.wants();
        assert_eq!(wants.iter().map(|w| (w.offset, w.cursor.as_str())).collect::<Vec<_>>(), [(60, "w"), (120, "w")]);
        assert_eq!(b.wants(), [], "asked for already");
        assert_eq!(b.focused(), Open::Nothing);
        let before = b.library("", false).unwrap().list;
        b.arrived(wants[0].list, 60, Some(cards(60..120)));
        let after = b.library("", false).unwrap().list;
        assert_eq!((after.id, after.revision, after.items[100].title.as_str()), (before.id, before.revision + 1, "t100"));
        assert_eq!(b.focused(), Open::Play("100".into()));
        b.arrived(wants[1].list, 120, None);
        let again = b.wants();
        assert_eq!((again.len(), again[0].cursor.as_str()), (1, ""), "a failed part is asked for again, afresh");
        b.stale();
        assert_eq!(b.wants().len(), 2);
    }

    #[test]
    fn back_leads_out_to_where_the_highlight_was() {
        let mut b = in_films(8);
        b.focus(3);
        b.enter(Place::Watchlist, Contents::default());
        assert!(b.library("", false).unwrap().back);
        assert_eq!(b.focused(), Open::Nothing, "an empty list");
        b.step(Down);
        assert!(b.back());
        assert_eq!((b.place(), at(&b)), (Some(&films()), 3));
        assert!(b.back() && !b.back());
        assert!(!b.library("", false).unwrap().back && b.library("", true).unwrap().back);
    }

    #[test]
    fn home_is_read_again_without_moving_the_user() {
        let mut b = Browser::default();
        b.renew_home(Contents { cards: cards(0..3), ..Default::default() });
        b.focus(1);
        let id = b.library("", false).unwrap().list.id;
        b.renew_home(Contents { cards: cards(0..3), ..Default::default() });
        assert_eq!((b.library("", false).unwrap().list.id, at(&b)), (id, 1), "the same again changes nothing");
        let mut more = cards(0..3);
        more[2].item.meta = "one more".into();
        b.renew_home(Contents { cards: more, ..Default::default() });
        let list = b.library("", false).unwrap().list;
        assert_eq!((list.id, list.revision, list.items[2].meta.as_str(), at(&b)), (id, 1, "one more", 1), "the same lists with more in them stay the list on show");
        b.renew_home(Contents { cards: [cards(7..8), cards(0..3)].concat(), ..Default::default() });
        assert_eq!(at(&b), 2, "the highlight stays on its title");
        b.enter(films(), Contents { cards: cards(0..2), ..Default::default() });
        b.renew_home(Contents { cards: cards(5..6), ..Default::default() });
        assert_eq!(b.place(), Some(&films()));
    }
}
