//! The pages of buttons the user makes, beside the screens of inputs: what is on them, and where each button stands.

use crate::config::{Binding, Modules};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// More than anybody turns through with a finger, and more buttons than one looks for.
pub const PAGES_AT_MOST: usize = 12;
pub const TILES_AT_MOST: usize = 48;
const NAME_AT_MOST: usize = 40;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OwnPage {
    pub id: String,
    pub name: String,
    /// The inputs it is beside, by their ids. Unset, it is beside all of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<String>>,
    #[serde(deserialize_with = "those_known")]
    pub tiles: Vec<OwnTile>,
}

/// A button, or something else that takes a button's place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnTile {
    #[serde(flatten)]
    pub does: Does,
    #[serde(default)]
    pub size: TileSize,
    /// What it is called: as what it does is, or as the user has it.
    #[serde(default)]
    pub name: String,
    /// The id of one of the marks, as an input's `icon` is. Unset, it has the logo of its app, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    #[serde(default)]
    pub shows: TileShows,
    /// The id of the colour the user gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "does", rename_all = "kebab-case")]
pub enum Does {
    /// Opens an app, or runs a command, script, scene or button: whatever a held key can.
    Run { driver: String, target: String },
    /// Goes to an input, or starts an activity.
    Input { input: String },
    /// Switches and dims a lamp.
    Lamp { lamp: String },
    /// The volume, with a button for each way.
    Volume,
    /// Nothing: room between others.
    Gap,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TileSize {
    /// Three of them share a row.
    Small,
    /// Two of them do.
    Half,
    #[default]
    Wide,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TileShows {
    /// The logo that is its name, or else its icon and its name.
    #[default]
    Logo,
    Icon,
    Name,
}

/// A row is this many parts wide.
pub const ROW: u8 = 6;

impl TileSize {
    pub fn parts(self) -> u8 {
        match self {
            Self::Small => 2,
            Self::Half => 3,
            Self::Wide => ROW,
        }
    }

}

impl OwnTile {
    /// Its size as it can be: the volume has a button for each way, which are too narrow for a finger in a small one.
    fn fitted(&mut self) {
        if self.does == Does::Volume && self.size == TileSize::Small {
            self.size = TileSize::Half;
        }
    }

    /// Makes it the next larger, and from the largest the smallest.
    pub fn resize(&mut self) {
        self.size = match self.size {
            TileSize::Small => TileSize::Half,
            TileSize::Half => TileSize::Wide,
            TileSize::Wide => TileSize::Small,
        };
        self.fitted();
    }
}

/// Where tiles of these sizes stand: each beside the one before while there is room in its row, or else in the next. The row,
/// and the part of it a tile begins at.
pub fn places(sizes: impl IntoIterator<Item = TileSize>) -> Vec<(usize, u8)> {
    let (mut row, mut at) = (0, 0);
    let place = |size: TileSize| {
        if at + size.parts() > ROW {
            (row, at) = (row + 1, 0);
        }
        let place = (row, at);
        at += size.parts();
        place
    };
    sizes.into_iter().map(place).collect()
}

/// A tile a later version made may be of a kind that is not known here. The others are not lost with it.
fn those_known<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<OwnTile>, D::Error> {
    let all = Vec::<Value>::deserialize(from)?;
    Ok(all.into_iter().filter_map(|tile| serde_json::from_value(tile).ok()).collect())
}

fn trimmed(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_AT_MOST).collect()
}

impl OwnPage {
    /// Whether it is beside this input.
    pub fn is_beside(&self, input: &str) -> bool {
        self.inputs.as_ref().is_none_or(|all| all.iter().any(|id| id == input))
    }
}

impl Modules {
    pub fn page(&self, id: &str) -> Option<&OwnPage> {
        self.pages.iter().find(|p| p.id == id)
    }

    /// The pages beside this input, in their order.
    pub fn pages_beside<'a>(&'a self, input: &'a str) -> impl Iterator<Item = &'a OwnPage> + 'a {
        self.pages.iter().filter(move |p| p.is_beside(input) && p.tiles.iter().any(|t| t.does != Does::Gap))
    }

    /// Makes an empty page and returns its id. None for a blank name, or when there are too many.
    pub fn add_page(&mut self, name: &str) -> Option<String> {
        let name = trimmed(name);
        if name.is_empty() || self.pages.len() >= PAGES_AT_MOST {
            return None;
        }
        let id = (1..).map(|n| format!("page-{n}")).find(|id| self.page(id).is_none()).expect("ids run out last");
        self.pages.push(OwnPage { id: id.clone(), name, ..Default::default() });
        Some(id)
    }

    /// Puts what the user made of a page in place of what it was. A blank name leaves the one it has. Whether it is there.
    pub fn change_page(&mut self, to: OwnPage) -> bool {
        let Some(page) = self.pages.iter_mut().find(|p| p.id == to.id) else { return false };
        let name = Some(trimmed(&to.name)).filter(|name| !name.is_empty()).unwrap_or_else(|| page.name.clone());
        let mut tiles = to.tiles;
        for tile in &mut tiles {
            tile.name = trimmed(&tile.name);
            tile.fitted();
        }
        *page = OwnPage { name, tiles, ..to };
        true
    }

    pub fn remove_page(&mut self, id: &str) -> bool {
        let before = self.pages.len();
        self.pages.retain(|p| p.id != id);
        self.pages.len() < before
    }

    /// Puts a page at this place among the others.
    pub fn move_page(&mut self, id: &str, to: usize) -> bool {
        let Some(from) = self.pages.iter().position(|p| p.id == id) else { return false };
        let page = self.pages.remove(from);
        self.pages.insert(to.min(self.pages.len()), page);
        true
    }

    /// Changes the tile at this place of a page: it goes by so many places, gets another size, or is taken off.
    pub fn move_tile(&mut self, page: &str, at: usize, by: isize) -> Option<usize> {
        let tiles = &mut self.pages.iter_mut().find(|p| p.id == page)?.tiles;
        let tile = (at < tiles.len()).then(|| tiles.remove(at))?;
        let to = at.saturating_add_signed(by).min(tiles.len());
        tiles.insert(to, tile);
        Some(to)
    }

    pub fn tile_mut(&mut self, page: &str, at: usize) -> Option<&mut OwnTile> {
        self.pages.iter_mut().find(|p| p.id == page)?.tiles.get_mut(at)
    }

    pub fn remove_tile(&mut self, page: &str, at: usize) -> bool {
        let Some(page) = self.pages.iter_mut().find(|p| p.id == page) else { return false };
        (at < page.tiles.len()).then(|| page.tiles.remove(at)).is_some()
    }

    /// Takes off what a driver would have done that is gone.
    pub(crate) fn forget_on_pages(&mut self, driver: &str) {
        for page in &mut self.pages {
            page.tiles.retain(|tile| !matches!(&tile.does, Does::Run { driver: of, .. } if of == driver));
        }
    }

    /// Takes off what leads to an input that is gone, and its place beside it.
    pub(crate) fn forget_input_on_pages(&mut self, input: &str) {
        for page in &mut self.pages {
            page.tiles.retain(|tile| !matches!(&tile.does, Does::Input { input: to } if to == input));
            if let Some(inputs) = &mut page.inputs {
                inputs.retain(|id| id != input);
            }
        }
    }

    pub(crate) fn forget_mark_on_pages(&mut self, mark: &str) {
        let tiles = self.pages.iter_mut().flat_map(|p| &mut p.tiles);
        tiles.filter(|tile| tile.mark.as_deref() == Some(mark)).for_each(|tile| tile.mark = None);
    }
}

impl Does {
    /// What it runs, if it runs something of a driver.
    pub fn binding(&self) -> Option<Binding> {
        match self {
            Self::Run { driver, target } => Some(Binding { driver: driver.clone(), target: target.clone() }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TileSize::{Half, Small, Wide};

    fn tile(does: Does, size: TileSize) -> OwnTile {
        OwnTile { does, size, name: "x".into(), mark: None, shows: TileShows::Logo, colour: None }
    }

    fn run(driver: &str, target: &str) -> OwnTile {
        tile(Does::Run { driver: driver.into(), target: target.into() }, Wide)
    }

    #[test]
    fn tiles_stand_side_by_side_while_there_is_room() {
        assert_eq!(places([Wide, Small, Small, Small, Half, Half, Half, Wide]), [(0, 0), (1, 0), (1, 2), (1, 4), (2, 0), (2, 3), (3, 0), (4, 0)]);
        assert_eq!(places([Small, Half, Small, Small]), [(0, 0), (0, 2), (1, 0), (1, 2)], "a small one and half a row leave too little for a third");
        assert_eq!(places([]), []);
    }

    #[test]
    fn a_page_is_kept_as_it_was_made() {
        let mut m = Modules::default();
        assert_eq!((m.add_page("  "), m.to_json().contains("pages")), (None, false), "a file without pages says nothing of them");
        let id = m.add_page(" Movie   night ").unwrap();
        assert_eq!((id.as_str(), m.page(&id).unwrap().name.as_str()), ("page-1", "Movie night"));
        let tiles = vec![
            OwnTile { mark: Some("tv".into()), colour: Some("red".into()), shows: TileShows::Icon, ..run("shield", "app.com.netflix.ninja") },
            tile(Does::Lamp { lamp: "light.sofa".into() }, Half),
            tile(Does::Input { input: "custom-1".into() }, Small),
            tile(Does::Volume, Wide),
            tile(Does::Gap, Small),
        ];
        assert!(m.change_page(OwnPage { id: id.clone(), name: String::new(), inputs: Some(vec!["custom-1".into()]), tiles }));
        assert_eq!(m.page(&id).unwrap().name, "Movie night", "a blank name leaves the one it has");
        assert_eq!(Modules::parse(&m.to_json()).unwrap(), m);
        assert!(!m.change_page(OwnPage { id: "page-9".into(), ..Default::default() }));
    }

    #[test]
    fn what_a_later_version_made_does_not_take_the_rest_with_it() {
        let text = r#"{"pages":[{"id":"page-1","name":"A","tiles":[{"does":"teleport","to":"moon"},{"does":"volume"},{"does":"run","driver":"d","target":"app.x","size":"huge"}]}]}"#;
        let m = Modules::parse(text).unwrap();
        assert_eq!(m.pages[0].tiles, [OwnTile { name: String::new(), ..tile(Does::Volume, Wide) }]);
    }

    #[test]
    fn pages_go_beside_all_inputs_or_some_and_keep_their_order() {
        let mut m = Modules::default();
        let ids: Vec<_> = ["A", "B", "C"].iter().map(|name| m.add_page(name).unwrap()).collect();
        m.pages.iter_mut().for_each(|p| p.tiles.push(tile(Does::Volume, Wide)));
        m.pages[1].inputs = Some(vec!["custom-1".into()]);
        let beside = |m: &Modules, input: &str| m.pages_beside(input).map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!((beside(&m, "custom-1"), beside(&m, "custom-2")), (vec!["A".into(), "B".into(), "C".into()], vec!["A".into(), "C".into()]));
        assert!(m.move_page(&ids[2], 0) && !m.move_page("page-9", 0));
        assert_eq!(beside(&m, "custom-1"), ["C", "A", "B"]);
        m.pages[0].tiles = vec![tile(Does::Gap, Small)];
        assert_eq!(beside(&m, "custom-2"), ["A"], "one with nothing on it is not turned to");
        assert!(m.remove_page(&ids[0]) && !m.remove_page(&ids[0]));
        assert_eq!(m.add_page("D").as_deref(), Some("page-1"), "an id that is free again");
        for n in 0..PAGES_AT_MOST {
            m.add_page(&format!("{n}"));
        }
        assert_eq!(m.pages.len(), PAGES_AT_MOST);
    }

    #[test]
    fn what_is_gone_is_gone_from_the_pages_too() {
        let mut m = Modules::default();
        m.add_driver("shield", Default::default());
        let input = m.add_input("Films", None, None).unwrap();
        let id = m.add_page("A").unwrap();
        let marked = OwnTile { mark: Some("own:1".into()), ..tile(Does::Volume, Wide) };
        let tiles = vec![run("shield", "app.x"), run("denon", "command.dolby"), tile(Does::Input { input: input.clone() }, Wide), marked];
        m.change_page(OwnPage { id: id.clone(), name: String::new(), inputs: Some(vec![input.clone()]), tiles });
        m.add_logo("own:1", "Mine");
        m.remove_driver("shield");
        m.remove_input(&input);
        m.remove_logo("own:1");
        let page = m.page(&id).unwrap();
        assert_eq!(page.tiles, [run("denon", "command.dolby"), tile(Does::Volume, Wide)]);
        assert_eq!((page.inputs.as_deref(), page.is_beside("custom-2")), (Some(&[][..]), false), "it was for that input alone, and does not turn up beside the others");
    }

    #[test]
    fn a_tile_is_moved_and_taken_off() {
        let mut m = Modules::default();
        let id = m.add_page("A").unwrap();
        m.pages[0].tiles = ["a", "b", "c"].map(|t| run("d", t)).into();
        let order = |m: &Modules| m.pages[0].tiles.iter().map(|t| t.does.binding().unwrap().target).collect::<String>();
        assert_eq!((m.move_tile(&id, 0, 1), order(&m)), (Some(1), "bac".into()));
        assert_eq!((m.move_tile(&id, 2, 5), m.move_tile(&id, 0, -1), order(&m)), (Some(2), Some(0), "bac".into()), "no further than the ends");
        assert_eq!((m.move_tile(&id, 3, 1), m.move_tile("page-9", 0, 1)), (None, None));
        let sizes = |tile: &mut OwnTile| [(); 3].map(|()| { tile.resize(); tile.size });
        assert_eq!(sizes(m.tile_mut(&id, 1).unwrap()), [Small, Half, Wide]);
        assert_eq!(sizes(&mut tile(Does::Volume, Wide)), [Half, Wide, Half], "its two buttons need room");
        assert!(m.remove_tile(&id, 1) && !m.remove_tile(&id, 2));
        assert_eq!(order(&m), "bc");
    }
}
