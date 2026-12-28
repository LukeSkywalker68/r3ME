//! Which of the titles a search found is the one a TV box says plays.

use crate::wire::Meta;
use shelf::said::{bare, year_in, Said};

/// The best of what a search found, films or series: the same name, and the same year where one is said.
pub fn best<'a>(said: &Said, found: &'a [Meta]) -> Option<&'a Meta> {
    let (wanted, year) = (bare(&said.words()), year_in(&said.under));
    let same = || found.iter().filter(|m| bare(&m.name) == wanted);
    let of_year = year.and_then(|y| same().find(|m| m.title().year == y));
    of_year.or_else(|| same().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_looked_up_by_its_name_and_told_by_its_year() {
        let said = |name: &str, under: &str| Said { name: name.into(), under: under.into() };
        assert_eq!((said("Severance - S1E2 - Half Loop", "").words().as_str(), said("Spider-Man - Home", "").words().as_str()), ("Severance", "Spider-Man - Home"));
        let m = |name: &str, year: &str| Meta { id: format!("{name}{year}"), kind: "movie".into(), name: name.into(), release_info: year.into(), ..Default::default() };
        let found = [m("The Thing Called Love", "1993"), m("The Thing", "2011"), m("The Thing", "1982")];
        assert_eq!(best(&said("The Thing", "1982"), &found).unwrap().release_info, "1982");
        assert_eq!(best(&said("The Thing", ""), &found).unwrap().release_info, "2011");
        assert!(best(&said("Another", ""), &found).is_none());
    }
}
