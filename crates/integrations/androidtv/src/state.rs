#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    Connecting,
    Up,
    /// The TV turned our certificate away: run `pair` again.
    NotPaired,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub level: u32,
    pub max: u32,
    pub muted: bool,
}

/// The text field that has the focus on the TV.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Field {
    /// The TV's own number for it, new whenever one gets the focus.
    pub editor: i32,
    /// Android's `InputType`.
    pub input_type: i32,
    /// What its enter key does (`EditorInfo.IME_ACTION_*`); `None` where that is a plain one.
    pub action: Option<i32>,
    pub hint: String,
    pub text: String,
    /// Which version of the text that is.
    pub version: i32,
}

/// `EditorInfo.IME_ACTION_SEARCH`.
const SEARCH: i32 = 3;

impl Field {
    /// A password, as text or as a number, whether it is shown there or not.
    pub fn is_password(&self) -> bool {
        match (self.input_type & 0xf, self.input_type & 0xff0) {
            (1, variation) => matches!(variation, 0x80 | 0x90 | 0xe0),
            (2, variation) => variation == 0x10,
            _ => false,
        }
    }

    pub fn is_search(&self) -> bool {
        self.action == Some(SEARCH)
    }
}

/// The text may be a password.
impl std::fmt::Debug for Field {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Field").field("editor", &self.editor).field("input_type", &self.input_type).field("action", &self.action).finish_non_exhaustive()
    }
}

/// What the TV last told us. Everything but `link` is reset when the connection drops, so a stale "on" never lingers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TvState {
    pub link: Link,
    pub on: bool,
    pub current_app: Option<String>,
    pub volume: Option<Volume>,
    pub model: Option<String>,
    pub field: Option<Field>,
}

impl TvState {
    pub(crate) fn down(link: Link) -> Self {
        Self { link, ..Self::default() }
    }
}
