//! What is on, and what was asked for here: told what the core lists and what the user wants, it says what to order and
//! what to show. Pure, so that every turn a sequence can take is tested without one.

use r3cui_sdk::activities::{Activity, State, Step};
use r3cui_sdk::api::{Progress, Sources};

/// An activity to start, or to turn off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub id: String,
    pub on: bool,
}

/// An order until it is carried out. One that failed stays until the next, for the user to be told.
#[derive(Debug, Clone)]
struct Run {
    number: u32,
    order: Order,
    failed: Option<(Step, String)>,
}

#[derive(Debug, Default)]
pub struct Board {
    list: Vec<Activity>,
    /// The activity r3cui is on: the last to come on, and once all are off, the one power starts again.
    current: Option<String>,
    /// Those that are on or on the way, the last to come on last.
    up: Vec<String>,
    runs: Vec<Run>,
    orders: u32,
}

/// On, or its steps are being run.
fn is_up(state: &State) -> bool {
    matches!(state, State::On | State::Asked | State::Running(_))
}

/// Some of what it switches may be on: its steps did not get to the end.
fn is_halfway(state: &State) -> bool {
    matches!(state, State::Stopped | State::Failed { .. })
}

fn state_of<'a>(list: &'a [Activity], id: &str) -> Option<&'a State> {
    list.iter().find(|a| a.id == id).map(|a| &a.state)
}

impl Board {
    /// `last` is the activity used last, as kept from another time.
    pub fn new(last: Option<String>) -> Self {
        Self { current: last, ..Self::default() }
    }

    fn state(&self, id: &str) -> Option<&State> {
        state_of(&self.list, id)
    }

    fn current_is(&self, what: fn(&State) -> bool) -> bool {
        self.current.as_deref().and_then(|id| self.state(id)).is_some_and(what)
    }

    /// Takes in the list as it now stands.
    pub fn listed(&mut self, list: Vec<Activity>) {
        let before = std::mem::replace(&mut self.list, list);
        for at in 0..self.list.len() {
            let Activity { id, state, .. } = self.list[at].clone();
            if !is_up(&state) {
                self.up.retain(|u| *u != id);
            } else if !self.up.contains(&id) {
                // One found on as r3cui starts does not take the place of the one used last, if that is on too.
                if state_of(&before, &id).is_some() || !self.current_is(is_up) {
                    self.current = Some(id.clone());
                }
                self.up.push(id);
            }
        }
        self.up.retain(|id| state_of(&self.list, id).is_some());
        if !self.current_is(|s| is_up(s) || is_halfway(s)) {
            if let Some(still_on) = self.up.last() {
                self.current = Some(still_on.clone());
            }
        }
        for run in &mut self.runs {
            match state_of(&self.list, &run.order.id) {
                Some(State::Running(_)) => run.failed = None,
                Some(State::Failed { at, why }) => run.failed = Some((at.clone(), why.clone())),
                _ => {}
            }
        }
        self.runs.retain(|run| match state_of(&self.list, &run.order.id) {
            None => false,
            Some(State::On) => !run.order.on,
            Some(State::Off) => run.order.on,
            Some(_) => true,
        });
    }

    /// The core would not take an order, unless how it went is known by now.
    pub fn refused(&mut self, order: &Order, why: String) {
        if let Some(run) = self.runs.iter_mut().find(|r| r.order == *order && r.failed.is_none()) {
            run.failed = Some((Step::default(), why));
        }
    }

    fn order(&mut self, id: &str, on: bool) -> Option<Order> {
        let state = self.state(id)?;
        let going_off = self.runs.iter().any(|r| r.order.id == id && !r.order.on && r.failed.is_none());
        let useful = if on { !is_up(state) } else { is_halfway(state) || is_up(state) && !going_off };
        if !useful {
            return None;
        }
        let order = Order { id: id.to_string(), on };
        self.runs.retain(|r| r.failed.is_none() && r.order.id != id);
        self.orders += 1;
        self.runs.push(Run { number: self.orders, order: order.clone(), failed: None });
        Some(order)
    }

    /// Starts an activity. One that is on already is only the one r3cui is on from now: its steps are not run again,
    /// as what they switch may only know a toggle.
    pub fn start(&mut self, id: &str) -> Option<Order> {
        if is_up(self.state(id)?) {
            self.current = Some(id.to_string());
            self.up.retain(|u| u != id);
            self.up.push(id.to_string());
            return None;
        }
        self.order(id, true)
    }

    pub fn stop(&mut self, id: &str) -> Option<Order> {
        self.order(id, false)
    }

    /// Starts the activity called `name` in `sources`.
    pub fn pick(&mut self, name: &str) -> Option<Order> {
        let at = self.names().iter().position(|n| n == name)?;
        self.start(&self.list[at].id.clone())
    }

    /// Off turns off all that is on, and an activity that did not get to its end; on starts the one used last.
    pub fn power(&mut self, on: bool) -> Vec<Order> {
        if !on {
            let halfway = self.current.clone().filter(|_| self.current_is(is_halfway));
            let all: Vec<String> = self.up.iter().cloned().chain(halfway).collect();
            return all.iter().filter_map(|id| self.stop(id)).collect();
        }
        if self.is_on() {
            return Vec::new();
        }
        let last = self.current.clone().filter(|id| self.state(id).is_some());
        let only = || self.list.first().filter(|_| self.list.len() == 1).map(|a| a.id.clone());
        last.or_else(only).and_then(|id| self.start(&id)).into_iter().collect()
    }

    pub fn is_on(&self) -> bool {
        !self.up.is_empty() || self.current_is(is_halfway)
    }

    /// The activity r3cui is on, by id, whether or not it is listed.
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// What each is called, in the list's order. Inputs go by their names, so two alike are told apart by a number.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::with_capacity(self.list.len());
        for a in &self.list {
            let numbered = (2..).map(|n| format!("{} ({n})", a.name));
            let name = std::iter::once(a.name.clone()).chain(numbered).find(|n| !names.contains(n));
            names.extend(name);
        }
        names
    }

    /// Every activity's id and what it is called.
    pub fn all(&self) -> Vec<(String, String)> {
        self.list.iter().map(|a| a.id.clone()).zip(self.names()).collect()
    }

    fn name(&self, id: &str) -> Option<String> {
        self.all().into_iter().find(|(i, _)| i == id).map(|(_, name)| name)
    }

    pub fn sources(&self) -> Sources {
        Sources { current: self.current.as_deref().and_then(|id| self.name(id)).unwrap_or_default(), list: self.names() }
    }

    /// Those that are on or on the way, by name.
    pub fn on(&self) -> Vec<String> {
        self.all().into_iter().filter(|(id, _)| self.up.contains(id)).map(|(_, name)| name).collect()
    }

    /// An order is still being carried out, or waits for the core to begin with it.
    pub fn is_under_way(&self) -> bool {
        self.runs.iter().any(|r| r.failed.is_none())
    }

    /// How far the last order still under way has got, or else the last that failed. Nothing is said of one the core
    /// has not begun with: most of those are done at once.
    pub fn progress(&self) -> Option<Progress> {
        let going = self.runs.iter().rev().find_map(|r| match self.state(&r.order.id) {
            Some(State::Running(step)) => Some((r, step.clone(), None)),
            _ => None,
        });
        let failed = || self.runs.iter().rev().find_map(|r| r.failed.clone().map(|(at, why)| (r, at, Some(why))));
        let (run, step, failed) = going.or_else(failed)?;
        Some(Progress { run: run.number, name: self.name(&run.order.id)?, off: !run.order.on, step: step.index, of: step.of, device: step.device, failed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 3] = ["Film", "Music", "TV"];

    /// A list of Film, Music and TV, with the ids `film`, `music` and `tv`.
    fn list(states: [State; 3]) -> Vec<Activity> {
        NAMES.iter().zip(states).map(|(name, state)| Activity { id: name.to_lowercase(), name: name.to_string(), state }).collect()
    }

    fn at(index: u32) -> State {
        State::Running(Step { index, of: 4, device: "Receiver".into() })
    }

    fn failed(why: &str) -> State {
        State::Failed { at: Step { index: 2, of: 4, device: "Receiver".into() }, why: why.into() }
    }

    fn order(id: &str, on: bool) -> Order {
        Order { id: id.into(), on }
    }

    use State::{Asked, Off, On, Stopped, Unknown};

    #[test]
    fn picking_one_starts_it_and_the_screen_goes_along() {
        let mut b = Board::new(None);
        b.listed(list([Off, Off, Off]));
        assert_eq!((b.sources(), b.is_on()), (Sources { current: String::new(), list: NAMES.map(String::from).to_vec() }, false));
        assert_eq!(b.pick("TV"), Some(order("tv", true)));
        assert_eq!(b.pick("Radio"), None, "not one of them");
        b.listed(list([Off, Off, Asked]));
        assert_eq!((b.sources().current.as_str(), b.is_on(), b.progress()), ("TV", true, None), "on it at once; nothing to tell yet");
        b.listed(list([Off, Off, at(2)]));
        let going = Progress { run: 1, name: "TV".into(), off: false, step: 2, of: 4, device: "Receiver".into(), failed: None };
        assert_eq!(b.progress(), Some(going));
        assert_eq!(b.pick("TV"), None, "it is on its way");
        b.listed(list([Off, Off, On]));
        assert_eq!((b.sources().current.as_str(), b.is_on(), b.progress()), ("TV", true, None));
        assert_eq!(b.pick("TV"), None, "its steps are not run again");
    }

    #[test]
    fn a_group_goes_from_one_to_the_other() {
        let mut b = Board::new(None);
        b.listed(list([On, Off, Off]));
        assert_eq!((b.on(), b.pick("TV")), (vec!["Film".to_string()], Some(order("tv", true))));
        b.listed(list([On, Off, Asked]));
        assert_eq!(b.on(), ["Film", "TV"], "both, until the other is off");
        b.listed(list([failed("no answer"), Off, at(1)]));
        assert_eq!((b.sources().current.as_str(), b.progress().unwrap().failed), ("TV", None), "how the one left went is not what was asked");
        b.listed(list([Off, Off, On]));
        assert_eq!((b.sources().current.as_str(), b.power(false)), ("TV", vec![order("tv", false)]));
    }

    #[test]
    fn a_failure_is_told_until_the_next_order_and_can_be_tried_again() {
        let mut b = Board::new(None);
        b.listed(list([Off, Off, Off]));
        b.pick("TV");
        b.listed(list([Off, Off, at(2)]));
        b.listed(list([Off, Off, failed("The TV does not answer")]));
        let p = b.progress().unwrap();
        assert_eq!((p.run, p.step, p.of, p.failed.as_deref()), (1, 2, 4, Some("The TV does not answer")));
        assert_eq!((b.sources().current.as_str(), b.is_on()), ("TV", true), "some of it may be on: power turns it off");
        assert_eq!(b.pick("TV"), Some(order("tv", true)));
        b.listed(list([Off, Off, Asked]));
        assert_eq!(b.progress(), None, "the old failure is not told of the new try");
        b.listed(list([Off, Off, failed("Again")]));
        assert_eq!(b.progress().map(|p| (p.run, p.failed)), Some((2, Some("Again".into()))));
        assert_eq!(b.power(false), [order("tv", false)]);
        b.listed(list([Off, Off, Asked]));
        b.listed(list([Off, Off, Off]));
        assert_eq!((b.is_on(), b.progress(), b.sources().current.as_str()), (false, None, "TV"));
    }

    #[test]
    fn one_the_core_refuses_leaves_what_was_on() {
        let mut b = Board::new(None);
        b.listed(list([On, Off, Off]));
        let refused = b.pick("TV").unwrap();
        b.listed(list([On, Off, Asked]));
        assert_eq!(b.sources().current, "TV");
        b.listed(list([On, Off, Off]));
        b.refused(&refused, "It is no longer there".into());
        assert_eq!(b.sources().current, "Film");
        let p = b.progress().unwrap();
        assert_eq!((p.name.as_str(), p.step, p.of, p.failed.as_deref()), ("TV", 0, 0, Some("It is no longer there")));
        b.listed(list([On, Off, On]));
        assert_eq!(b.progress(), None, "it came on after all");
        b.refused(&refused, "Late".into());
        assert_eq!(b.progress(), None, "how it went is known");
    }

    #[test]
    fn power_turns_all_off_and_starts_the_last_one_again() {
        let mut b = Board::new(None);
        b.listed(list([Off, On, Off]));
        b.listed(list([On, On, Off]));
        assert_eq!((b.sources().current.as_str(), b.power(true)), ("Film", vec![]), "it is on");
        assert_eq!(b.power(false), [order("music", false), order("film", false)]);
        assert_eq!(b.power(false), [], "both are on their way");
        b.listed(list([at(1), Asked, Off]));
        assert_eq!(b.progress().map(|p| (p.name, p.off)), Some(("Film".into(), true)));
        b.listed(list([Off, at(3), Off]));
        assert_eq!((b.is_on(), b.sources().current.as_str()), (true, "Music"), "it is still on");
        b.listed(list([Off, Off, Off]));
        assert_eq!((b.is_on(), b.power(true)), (false, vec![order("music", true)]));
    }

    #[test]
    fn power_stops_one_that_is_still_starting() {
        let mut b = Board::new(None);
        b.listed(list([Off, Off, Off]));
        b.pick("TV");
        b.listed(list([Off, Off, at(1)]));
        assert_eq!(b.power(false), [order("tv", false)]);
        b.listed(list([Off, Off, Stopped]));
        assert_eq!((b.is_on(), b.progress()), (true, None), "stopped on the way to off, which is no failure");
        b.listed(list([Off, Off, at(1)]));
        assert_eq!(b.progress().map(|p| (p.run, p.off)), Some((2, true)));
        b.listed(list([Off, Off, Off]));
        assert!(!b.is_on());
    }

    #[test]
    fn what_is_on_as_r3cui_starts_is_found_and_the_last_one_remembered() {
        let mut b = Board::new(Some("tv".into()));
        assert_eq!((b.current(), b.sources().current.as_str()), (Some("tv"), ""));
        b.listed(list([On, Off, On]));
        assert_eq!(b.sources().current, "TV", "both are on: the one used last");
        let mut b = Board::new(Some("tv".into()));
        b.listed(list([Off, On, Off]));
        assert_eq!(b.sources().current, "Music", "the one that is on");
        let mut b = Board::new(Some("tv".into()));
        b.listed(list([Off, Unknown, Off]));
        assert_eq!((b.sources().current.as_str(), b.is_on(), b.power(true)), ("TV", false, vec![order("tv", true)]));
        assert_eq!(b.power(false), [], "nothing is on");
    }

    #[test]
    fn with_none_used_before_power_only_starts_the_only_one() {
        let mut b = Board::new(Some("gone".into()));
        b.listed(list([Off, Off, Off]));
        assert_eq!(b.power(true), [], "which one is not known");
        b.listed(list([Off, Off, Off]).split_off(2));
        assert_eq!(b.power(true), [order("tv", true)]);
    }

    #[test]
    fn one_started_or_turned_off_elsewhere_is_followed_without_a_word() {
        let mut b = Board::new(None);
        b.listed(list([Off, Off, Off]));
        b.listed(list([Off, at(1), Off]));
        assert_eq!((b.sources().current.as_str(), b.progress()), ("Music", None));
        b.listed(list([Off, failed("no answer"), Off]));
        assert_eq!((b.sources().current.as_str(), b.is_on(), b.progress()), ("Music", true, None));
        b.listed(list([Off, On, On]));
        assert_eq!(b.sources().current, "TV", "the last to come on");
        b.listed(list([Off, On, Off]));
        assert_eq!(b.sources().current, "Music", "the one still on");
    }

    #[test]
    fn one_that_is_on_can_be_gone_back_to_and_turned_off_by_itself() {
        let mut b = Board::new(None);
        b.listed(list([Off, On, Off]));
        b.listed(list([On, On, Off]));
        assert_eq!((b.pick("Music"), b.sources().current.as_str()), (None, "Music"));
        assert_eq!((b.stop("film"), b.stop("tv")), (Some(order("film", false)), None));
        b.listed(list([Off, On, Off]));
        assert_eq!(b.sources().current, "Music");
    }

    #[test]
    fn two_of_one_name_and_one_that_is_deleted() {
        let mut b = Board::new(None);
        let same = |ids: &[&str]| ids.iter().map(|id| Activity { id: id.to_string(), name: "TV".into(), state: Off }).collect::<Vec<_>>();
        b.listed(same(&["a", "b", "c"]));
        assert_eq!(b.sources().list, ["TV", "TV (2)", "TV (3)"]);
        assert_eq!(b.pick("TV (2)"), Some(order("b", true)));
        b.listed(same(&["a", "c"]));
        assert_eq!((b.sources().current.as_str(), b.is_on(), b.progress()), ("", false, None));
    }
}
