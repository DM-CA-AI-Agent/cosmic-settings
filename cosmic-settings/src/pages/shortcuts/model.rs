//! The shortcuts themselves: the system's defaults with the user's own on top.

use cosmic_settings_config::Binding;
use cosmic_settings_config::shortcuts::{Action, Shortcuts};

/// The two layers of shortcuts. Only `custom` is ever written.
#[derive(Default)]
pub struct Layers {
    pub defaults: Shortcuts,
    pub custom: Shortcuts,
}

impl Layers {
    /// The shortcuts in force.
    pub fn merged(&self) -> Shortcuts {
        let mut merged = self.defaults.clone();
        for (binding, action) in &self.custom.0 {
            merged.0.remove(binding);
            merged.0.insert(binding.clone(), action.clone());
        }
        merged
    }

    /// The keys that run `action`, in a steady order.
    pub fn bindings(&self, action: &Action) -> Vec<Binding> {
        let mut bindings: Vec<_> = self
            .merged()
            .0
            .into_iter()
            .filter(|(_, a)| a == action)
            .map(|(binding, _)| binding)
            .collect();
        bindings.sort_by_key(|binding| binding.to_string());
        bindings
    }

    /// What `binding` already does, if anything.
    pub fn taken_by(&self, binding: &Binding) -> Option<Action> {
        self.merged()
            .0
            .get(binding)
            .filter(|action| **action != Action::Disable)
            .cloned()
    }

    /// Makes `binding` run `action`, taking it from whatever had it.
    pub fn add(&mut self, action: Action, binding: Binding) {
        self.custom.0.remove(&binding);
        self.custom.0.insert(binding, action);
    }

    /// Stops `binding` from doing anything. A default one has to be switched off
    /// rather than forgotten, or it would come back.
    pub fn remove(&mut self, binding: &Binding) {
        self.custom.0.remove(binding);
        if self.defaults.0.contains_key(binding) {
            self.custom.0.insert(binding.clone(), Action::Disable);
        }
    }

    /// Puts `action` back to its default keys.
    pub fn reset(&mut self, action: &Action) {
        let defaults: Vec<_> = self
            .defaults
            .0
            .iter()
            .filter(|(_, a)| *a == action)
            .map(|(binding, _)| binding.clone())
            .collect();
        self.custom
            .0
            .retain(|binding, a| a != action && !defaults.contains(binding));
    }

    /// How many of `action`'s keys differ from the defaults.
    pub fn changes(&self, action: &Action) -> usize {
        let now = self.bindings(action);
        let default: Vec<_> = self
            .defaults
            .0
            .iter()
            .filter(|(_, a)| *a == action)
            .map(|(binding, _)| binding)
            .collect();
        let added = now.iter().filter(|b| !default.contains(b)).count();
        let removed = default.iter().filter(|b| !now.contains(b)).count();
        added + removed
    }

    /// The user's own commands, ordered by name.
    pub fn commands(&self) -> Vec<(Binding, String)> {
        let mut commands: Vec<_> = self
            .custom
            .0
            .iter()
            .filter_map(|(binding, action)| match action {
                Action::Spawn(command) => Some((binding.clone(), command.clone())),
                _ => None,
            })
            .collect();
        commands.sort_by_key(|(binding, command)| {
            (
                binding
                    .description
                    .clone()
                    .unwrap_or_else(|| command.clone()),
                binding.to_string(),
            )
        });
        commands
    }
}

/// The text for a recorded key press, in the form [`Binding`] reads.
pub fn keys_text(logo: bool, ctrl: bool, alt: bool, shift: bool, key: &str) -> String {
    let mut text = String::new();
    for (held, name) in [
        (logo, "Super+"),
        (ctrl, "Ctrl+"),
        (alt, "Alt+"),
        (shift, "Shift+"),
    ] {
        if held {
            text.push_str(name);
        }
    }
    // GPUI's names, where xkb spells the key differently.
    text.push_str(match key {
        "enter" => "Return",
        "pageup" => "Prior",
        "pagedown" => "Next",
        "back" => "XF86Back",
        "forward" => "XF86Forward",
        other => other,
    });
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(text: &str) -> Binding {
        text.parse().unwrap()
    }

    fn layers() -> Layers {
        let mut layers = Layers::default();
        layers.defaults.0.insert(binding("Super+q"), Action::Close);
        layers
    }

    #[test]
    fn removing_a_default_switches_it_off_and_reset_brings_it_back() {
        let mut layers = layers();
        layers.remove(&binding("Super+q"));
        assert_eq!(layers.bindings(&Action::Close), Vec::new());
        assert_eq!(layers.taken_by(&binding("Super+q")), None);
        assert_eq!(layers.changes(&Action::Close), 1);
        layers.reset(&Action::Close);
        assert_eq!(layers.bindings(&Action::Close), [binding("Super+q")]);
        assert_eq!(layers.changes(&Action::Close), 0);
    }

    #[test]
    fn a_new_binding_takes_the_keys_from_the_old_action() {
        let mut layers = layers();
        assert_eq!(layers.taken_by(&binding("Super+q")), Some(Action::Close));
        layers.add(Action::Maximize, binding("Super+q"));
        assert_eq!(layers.bindings(&Action::Close), Vec::new());
        assert_eq!(layers.bindings(&Action::Maximize), [binding("Super+q")]);
        layers.reset(&Action::Close);
        assert_eq!(layers.bindings(&Action::Close), [binding("Super+q")]);
    }

    #[test]
    fn recorded_keys_are_readable_bindings() {
        for key in [
            "a", "enter", "pageup", "left", "f5", "space", "tab", "delete",
        ] {
            let text = keys_text(true, false, false, true, key);
            assert!(text.parse::<Binding>().is_ok(), "{text}");
        }
    }
}
