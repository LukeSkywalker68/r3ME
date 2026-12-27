//! What `settings.json` held before inputs were set up in `modules.json`, and the first `modules.json` made from it.

use host::Modules;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Legacy {
    pub hidden_inputs: Vec<String>,
}

impl Legacy {
    /// The hidden inputs; `None` when the old settings held none.
    pub(crate) fn modules(&self) -> Option<Modules> {
        if self.hidden_inputs.is_empty() {
            return None;
        }
        let mut m = Modules::default();
        for h in &self.hidden_inputs {
            m.set_hidden(h, true);
        }
        Some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_fill_a_first_modules_json() {
        let m = Legacy { hidden_inputs: vec!["NET".into()] }.modules().unwrap();
        assert!(m.input("NET").unwrap().hidden && m.drivers.is_empty());
        assert_eq!(Legacy::default().modules(), None);
    }
}
