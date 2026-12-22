//! Keyboard shortcuts. Bindings are stored in preferences as action id →
//! combo text ("save" → "Ctrl+S"), the same form 1.x used, so Phase 4's
//! rebinding only edits that map.
//!
//! Undo and redo are left alone while a text field has focus, so the field
//! keeps its own undo. The other shortcuts work everywhere.

use egui::{Key, KeyboardShortcut, Modifiers};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    Save,
    Undo,
    Redo,
    RedoAlt,
    Reload,
    FocusSearch,
    ToggleBatch,
    OpenFolder,
}

impl Command {
    pub const ALL: [Command; 8] = [
        Self::Save,
        Self::Undo,
        Self::Redo,
        Self::RedoAlt,
        Self::Reload,
        Self::FocusSearch,
        Self::ToggleBatch,
        Self::OpenFolder,
    ];

    /// The key in `Prefs::keybindings`.
    pub fn pref_key(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::RedoAlt => "redo_alt",
            Self::Reload => "reload",
            Self::FocusSearch => "focus_search",
            Self::ToggleBatch => "toggle_batch",
            Self::OpenFolder => "open_folder",
        }
    }

    /// The name shown in the Settings list.
    pub fn label(self) -> &'static str {
        match self {
            Self::Save => "Save",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::RedoAlt => "Redo (second shortcut)",
            Self::Reload => "Reload the save",
            Self::FocusSearch => "Search",
            Self::ToggleBatch => "Batch mode",
            Self::OpenFolder => "Open a game folder",
        }
    }

    fn default_combo(self) -> &'static str {
        match self {
            Self::Save => "Ctrl+S",
            Self::Undo => "Ctrl+Z",
            Self::Redo => "Ctrl+Shift+Z",
            Self::RedoAlt => "Ctrl+Y",
            Self::Reload => "Ctrl+R",
            Self::FocusSearch => "Ctrl+F",
            Self::ToggleBatch => "Ctrl+B",
            Self::OpenFolder => "Ctrl+O",
        }
    }

    /// Text fields handle these themselves while focused.
    fn yields_to_text_fields(self) -> bool {
        matches!(self, Self::Undo | Self::Redo | Self::RedoAlt)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Keymap {
    bindings: Vec<(Command, KeyboardShortcut)>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::from_prefs(&BTreeMap::new())
    }
}

impl Keymap {
    /// Bindings from preferences; a missing or unreadable combo falls back
    /// to the default.
    pub fn from_prefs(map: &BTreeMap<String, String>) -> Self {
        let bindings = Command::ALL
            .iter()
            .filter_map(|&cmd| {
                let combo = map
                    .get(cmd.pref_key())
                    .and_then(|c| parse_combo(c))
                    .or_else(|| parse_combo(cmd.default_combo()))?;
                Some((cmd, combo))
            })
            .collect();
        Self { bindings }
    }

    pub fn shortcut(&self, cmd: Command) -> Option<KeyboardShortcut> {
        self.bindings
            .iter()
            .find(|(c, _)| *c == cmd)
            .map(|(_, s)| *s)
    }

    /// "Ctrl+S", or "" if unbound.
    pub fn text(&self, cmd: Command) -> String {
        self.shortcut(cmd).map(format_combo).unwrap_or_default()
    }

    /// Consume this frame's shortcuts and return their commands.
    /// `text_focused`: a text field has keyboard focus.
    pub fn consume(&self, ctx: &egui::Context, text_focused: bool) -> Vec<Command> {
        // More modifiers first: egui matches Ctrl+Z on a Ctrl+Shift+Z press.
        let mut ordered: Vec<&(Command, KeyboardShortcut)> = self.bindings.iter().collect();
        ordered.sort_by_key(|(_, s)| std::cmp::Reverse(modifier_count(s.modifiers)));
        let mut hits = Vec::new();
        ctx.input_mut(|i| {
            for (cmd, shortcut) in ordered {
                if text_focused && cmd.yields_to_text_fields() {
                    continue;
                }
                if i.consume_shortcut(shortcut) {
                    hits.push(*cmd);
                }
            }
        });
        hits
    }
}

fn modifier_count(m: Modifiers) -> u8 {
    u8::from(m.alt) + u8::from(m.shift) + u8::from(m.ctrl || m.command || m.mac_cmd)
}

/// "Ctrl+Shift+Z" → shortcut. "Ctrl" means the command key on macOS.
pub fn parse_combo(text: &str) -> Option<KeyboardShortcut> {
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" | "command" => modifiers |= Modifiers::COMMAND,
            "shift" => modifiers |= Modifiers::SHIFT,
            "alt" => modifiers |= Modifiers::ALT,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(Key::from_name(part).or_else(|| Key::from_name(&part.to_uppercase()))?);
            }
        }
    }
    Some(KeyboardShortcut::new(modifiers, key?))
}

/// Shortcut → "Ctrl+Shift+Z", the form stored in preferences.
pub fn format_combo(shortcut: KeyboardShortcut) -> String {
    let m = shortcut.modifiers;
    let mut parts: Vec<&str> = Vec::new();
    if m.command || m.ctrl || m.mac_cmd {
        parts.push("Ctrl");
    }
    if m.alt {
        parts.push("Alt");
    }
    if m.shift {
        parts.push("Shift");
    }
    parts.push(shortcut.logical_key.name());
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_design_record() {
        let k = Keymap::default();
        assert_eq!(k.text(Command::Save), "Ctrl+S");
        assert_eq!(k.text(Command::Redo), "Ctrl+Shift+Z");
        assert_eq!(k.text(Command::RedoAlt), "Ctrl+Y");
        assert_eq!(k.text(Command::OpenFolder), "Ctrl+O");
    }

    #[test]
    fn prefs_override_and_bad_combos_fall_back() {
        let mut map = BTreeMap::new();
        map.insert("save".to_string(), "Ctrl+Alt+W".to_string());
        map.insert("reload".to_string(), "Ctrl+Nonsense".to_string());
        let k = Keymap::from_prefs(&map);
        assert_eq!(k.text(Command::Save), "Ctrl+Alt+W");
        assert_eq!(k.text(Command::Reload), "Ctrl+R");
    }

    #[test]
    fn default_prefs_parse() {
        for (action, combo) in crate::prefs::default_keybindings() {
            let parsed = parse_combo(&combo).unwrap_or_else(|| panic!("{action}: {combo}"));
            assert_eq!(format_combo(parsed), combo);
            assert!(
                Command::ALL.iter().any(|c| c.pref_key() == action),
                "{action}"
            );
        }
    }

    fn press(
        ctx: &egui::Context,
        k: &Keymap,
        key: Key,
        modifiers: Modifiers,
        text: bool,
    ) -> Vec<Command> {
        let mut out = Vec::new();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let mut full = ctx.run_ui(input, |ui| out = k.consume(ui.ctx(), text));
        full.textures_delta.clear();
        out
    }

    #[test]
    fn shift_variant_wins_and_text_fields_keep_undo() {
        let ctx = egui::Context::default();
        let k = Keymap::default();
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        assert_eq!(press(&ctx, &k, Key::Z, ctrl_shift, false), [Command::Redo]);
        assert_eq!(
            press(&ctx, &k, Key::Z, Modifiers::COMMAND, false),
            [Command::Undo]
        );
        assert!(press(&ctx, &k, Key::Z, Modifiers::COMMAND, true).is_empty());
        assert_eq!(
            press(&ctx, &k, Key::S, Modifiers::COMMAND, true),
            [Command::Save]
        );
    }
}
