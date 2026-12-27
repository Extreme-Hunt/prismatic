//! Keyboard shortcuts. Bindings are stored in preferences as action id →
//! combo text ("save" → "Ctrl+S"), the same form 1.x used. An empty text
//! means the action has no shortcut (the user gave its combo to another
//! action); a missing or unreadable one falls back to the default.
//!
//! Undo and redo are left alone while a text field has focus, so the field
//! keeps its own undo. The other shortcuts work everywhere.
//!
//! Rebinding (Settings › Shortcuts) goes through [`propose`]: a combo is
//! refused if it is [`Blocked`] (it would break typing, navigation, zoom or
//! closing the window), reported as a [`Proposal::Conflict`] if another
//! action has it, and otherwise assigned. [`swap`] and [`replace`] resolve
//! a conflict.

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
    OpenSettings,
    ShowShortcuts,
    ShowShortcutsAlt,
}

impl Command {
    /// In the order the Settings list and the shortcuts overlay show them.
    pub const ALL: [Command; 11] = [
        Self::Save,
        Self::Undo,
        Self::Redo,
        Self::RedoAlt,
        Self::Reload,
        Self::FocusSearch,
        Self::ToggleBatch,
        Self::OpenFolder,
        Self::OpenSettings,
        Self::ShowShortcuts,
        Self::ShowShortcutsAlt,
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
            Self::OpenSettings => "settings",
            Self::ShowShortcuts => "shortcuts",
            Self::ShowShortcutsAlt => "shortcuts_alt",
        }
    }

    pub fn from_pref_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.pref_key() == key)
    }

    /// The name shown in the Settings list and the overlay.
    pub fn label(self) -> &'static str {
        match self {
            Self::Save => "Save",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::RedoAlt => "Redo (second shortcut)",
            Self::Reload => "Reload the save",
            Self::FocusSearch => "Search",
            Self::ToggleBatch => "Select all or none",
            Self::OpenFolder => "Open a game folder",
            Self::OpenSettings => "Settings",
            Self::ShowShortcuts => "Keyboard shortcuts",
            Self::ShowShortcutsAlt => "Keyboard shortcuts (second shortcut)",
        }
    }

    /// The stored form of the default combo.
    pub fn default_combo(self) -> &'static str {
        match self {
            Self::Save => "Ctrl+S",
            Self::Undo => "Ctrl+Z",
            Self::Redo => "Ctrl+Shift+Z",
            Self::RedoAlt => "Ctrl+Y",
            Self::Reload => "Ctrl+R",
            Self::FocusSearch => "Ctrl+F",
            Self::ToggleBatch => "Ctrl+B",
            Self::OpenFolder => "Ctrl+O",
            Self::OpenSettings => "Ctrl+Comma",
            Self::ShowShortcuts => "F1",
            Self::ShowShortcutsAlt => "Ctrl+Slash",
        }
    }

    pub fn default_shortcut(self) -> KeyboardShortcut {
        parse_combo(self.default_combo()).expect("default combos parse")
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

/// The shortcut stored for `cmd`: `Some(None)` if explicitly unbound,
/// `None` if missing or unreadable (so the default applies).
fn stored(map: &BTreeMap<String, String>, cmd: Command) -> Option<Option<KeyboardShortcut>> {
    let text = map.get(cmd.pref_key())?;
    if text.trim().is_empty() {
        return Some(None);
    }
    parse_combo(text).map(Some)
}

impl Keymap {
    /// Bindings from preferences; a missing or unreadable combo falls back
    /// to the default, an empty one leaves the action without a shortcut.
    pub fn from_prefs(map: &BTreeMap<String, String>) -> Self {
        let bindings = Command::ALL
            .iter()
            .filter_map(|&cmd| {
                let shortcut = stored(map, cmd).unwrap_or_else(|| Some(cmd.default_shortcut()))?;
                Some((cmd, shortcut))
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

    /// The command bound to exactly this shortcut.
    pub fn command_for(&self, shortcut: KeyboardShortcut) -> Option<Command> {
        let shortcut = normalize(shortcut);
        self.bindings
            .iter()
            .find(|(_, s)| *s == shortcut)
            .map(|(c, _)| *c)
    }

    /// "Ctrl+S" for display (symbols for punctuation: "Ctrl+,"), or "" if
    /// unbound.
    pub fn text(&self, cmd: Command) -> String {
        self.shortcut(cmd).map(display_combo).unwrap_or_default()
    }

    /// `what (Ctrl+S)`, or just `what` when the command has no shortcut.
    pub fn tip(&self, what: &str, cmd: Command) -> String {
        match self.text(cmd) {
            keys if keys.is_empty() => what.to_string(),
            keys => format!("{what} ({keys})"),
        }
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

/// The same shortcut with Ctrl, Cmd and Command folded into `command`, so
/// a captured key press compares equal to a parsed combo.
pub fn normalize(shortcut: KeyboardShortcut) -> KeyboardShortcut {
    let m = shortcut.modifiers;
    let mut modifiers = Modifiers::NONE;
    if m.ctrl || m.command || m.mac_cmd {
        modifiers |= Modifiers::COMMAND;
    }
    if m.alt {
        modifiers |= Modifiers::ALT;
    }
    if m.shift {
        modifiers |= Modifiers::SHIFT;
    }
    KeyboardShortcut::new(modifiers, shortcut.logical_key)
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

/// The command and option keys as people read them on this system.
pub const CTRL: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};
pub const ALT: &str = if cfg!(target_os = "macos") {
    "Option"
} else {
    "Alt"
};

fn modifier_parts(m: Modifiers, ctrl: &'static str, alt: &'static str) -> Vec<&'static str> {
    let mut parts = Vec::new();
    if m.command || m.ctrl || m.mac_cmd {
        parts.push(ctrl);
    }
    if m.alt {
        parts.push(alt);
    }
    if m.shift {
        parts.push("Shift");
    }
    parts
}

/// Shortcut → "Ctrl+Shift+Z", the form stored in preferences (key names,
/// so "Ctrl+Comma" rather than "Ctrl+,", which can't be split on `+`).
pub fn format_combo(shortcut: KeyboardShortcut) -> String {
    let mut parts = modifier_parts(shortcut.modifiers, "Ctrl", "Alt");
    parts.push(shortcut.logical_key.name());
    parts.join("+")
}

/// Shortcut → the text people read: "Ctrl+,", "Ctrl+/", "F1" ("Cmd+," on
/// macOS).
pub fn display_combo(shortcut: KeyboardShortcut) -> String {
    let mut parts = modifier_parts(shortcut.modifiers, CTRL, ALT);
    let key = match shortcut.logical_key {
        // egui's symbol for Minus is the typographic minus sign.
        Key::Minus => "-",
        Key::Plus => "Plus",
        k => k.symbol_or_name(),
    };
    parts.push(key);
    parts.join("+")
}

/// Why a combo can't be used as a shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// A plain key (or Shift+key) would fire while typing.
    NeedsModifier,
    /// Tab, arrows, Enter, Esc and similar move around the app and edit text.
    Navigation,
    /// Ctrl+A/C/V/X: select all, copy, paste and cut in text fields.
    TextEditing,
    /// Ctrl+Shift+C copies the path of a raw tree row.
    CopyPath,
    /// Ctrl+= / Ctrl+- / Ctrl+0 change the interface zoom.
    Zoom,
    /// Alt+F4, or Cmd+Q, W, M and H on macOS.
    CloseWindow,
}

impl Blocked {
    /// The end of "Ctrl+C can't be a shortcut: …".
    pub fn reason(self) -> &'static str {
        match self {
            Self::NeedsModifier => {
                "it would fire while you type. Add Ctrl or Alt, or use a function key (F1–F12)."
            }
            Self::Navigation => "this key moves around the app and edits text.",
            Self::TextEditing => "text fields use it to select, copy, cut or paste.",
            Self::CopyPath => "the raw tree uses it to copy a value's path.",
            Self::Zoom => "it changes the interface zoom.",
            Self::CloseWindow if cfg!(target_os = "macos") => "it closes or hides the window.",
            Self::CloseWindow => "it closes the window.",
        }
    }
}

fn is_function_key(key: Key) -> bool {
    use Key::*;
    matches!(
        key,
        F1 | F2
            | F3
            | F4
            | F5
            | F6
            | F7
            | F8
            | F9
            | F10
            | F11
            | F12
            | F13
            | F14
            | F15
            | F16
            | F17
            | F18
            | F19
            | F20
            | F21
            | F22
            | F23
            | F24
    )
}

/// Whether `shortcut` may be used, and why not.
pub fn check_blocked(shortcut: KeyboardShortcut) -> Option<Blocked> {
    use Key::*;
    let s = normalize(shortcut);
    let m = s.modifiers;
    let key = s.logical_key;
    if matches!(
        key,
        Tab | Escape
            | Enter
            | Space
            | Backspace
            | Delete
            | Insert
            | Home
            | End
            | PageUp
            | PageDown
            | ArrowUp
            | ArrowDown
            | ArrowLeft
            | ArrowRight
    ) {
        return Some(Blocked::Navigation);
    }
    if m.alt && !m.command && !m.shift && key == F4 {
        return Some(Blocked::CloseWindow);
    }
    if !m.command && !m.alt && !is_function_key(key) {
        return Some(Blocked::NeedsModifier);
    }
    // app.rs closes or minimizes the window with these; Cmd+H is the
    // system's.
    if cfg!(target_os = "macos") && m.command && !m.alt && matches!(key, Q | W | M | H) {
        return Some(Blocked::CloseWindow);
    }
    if m.command && !m.alt {
        if !m.shift && matches!(key, A | C | V | X) {
            return Some(Blocked::TextEditing);
        }
        if m.shift && key == C {
            return Some(Blocked::CopyPath);
        }
        if matches!(key, Equals | Plus | Minus | Num0) {
            return Some(Blocked::Zoom);
        }
    }
    None
}

/// What happens if `shortcut` is given to `cmd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proposal {
    /// Free: [`assign`] it.
    Free,
    /// `cmd` already has it; nothing to do.
    Unchanged,
    /// Another action has it; [`swap`] or [`replace`].
    Conflict(Command),
    Blocked(Blocked),
}

pub fn propose(
    map: &BTreeMap<String, String>,
    cmd: Command,
    shortcut: KeyboardShortcut,
) -> Proposal {
    let shortcut = normalize(shortcut);
    if let Some(reason) = check_blocked(shortcut) {
        return Proposal::Blocked(reason);
    }
    match Keymap::from_prefs(map).command_for(shortcut) {
        Some(c) if c == cmd => Proposal::Unchanged,
        Some(other) => Proposal::Conflict(other),
        None => Proposal::Free,
    }
}

fn store(map: &mut BTreeMap<String, String>, cmd: Command, shortcut: Option<KeyboardShortcut>) {
    let text = shortcut.map(format_combo).unwrap_or_default();
    map.insert(cmd.pref_key().to_string(), text);
}

/// Give `shortcut` to `cmd`.
pub fn assign(map: &mut BTreeMap<String, String>, cmd: Command, shortcut: KeyboardShortcut) {
    store(map, cmd, Some(normalize(shortcut)));
}

/// Give `shortcut` to `cmd` and `cmd`'s current combo to `other`, which
/// had `shortcut`.
pub fn swap(
    map: &mut BTreeMap<String, String>,
    cmd: Command,
    shortcut: KeyboardShortcut,
    other: Command,
) {
    let previous = Keymap::from_prefs(map).shortcut(cmd);
    store(map, other, previous);
    assign(map, cmd, shortcut);
}

/// Give `shortcut` to `cmd` and leave `other` without a shortcut.
pub fn replace(
    map: &mut BTreeMap<String, String>,
    cmd: Command,
    shortcut: KeyboardShortcut,
    other: Command,
) {
    store(map, other, None);
    assign(map, cmd, shortcut);
}

/// Put `cmd` back to its default combo. If another action has that combo,
/// it is left without a shortcut and returned.
pub fn reset(map: &mut BTreeMap<String, String>, cmd: Command) -> Option<Command> {
    let default = cmd.default_shortcut();
    let other = Keymap::from_prefs(map)
        .command_for(default)
        .filter(|&c| c != cmd);
    if let Some(other) = other {
        store(map, other, None);
    }
    map.insert(cmd.pref_key().to_string(), cmd.default_combo().to_string());
    other
}

/// Whether `cmd` has its default combo.
pub fn is_default(map: &BTreeMap<String, String>, cmd: Command) -> bool {
    Keymap::from_prefs(map).shortcut(cmd) == Some(cmd.default_shortcut())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sc(text: &str) -> KeyboardShortcut {
        parse_combo(text).unwrap()
    }

    /// A shortcut as this system shows it.
    fn shown(text: &str) -> String {
        text.replace("Ctrl", CTRL).replace("Alt", ALT)
    }

    #[test]
    fn defaults_match_the_design_record() {
        let k = Keymap::default();
        assert_eq!(k.text(Command::Save), shown("Ctrl+S"));
        assert_eq!(k.text(Command::Redo), shown("Ctrl+Shift+Z"));
        assert_eq!(k.text(Command::RedoAlt), shown("Ctrl+Y"));
        assert_eq!(k.text(Command::OpenFolder), shown("Ctrl+O"));
        assert_eq!(k.text(Command::OpenSettings), shown("Ctrl+,"));
        assert_eq!(k.text(Command::ShowShortcuts), "F1");
        assert_eq!(k.text(Command::ShowShortcutsAlt), shown("Ctrl+/"));
    }

    #[test]
    fn prefs_override_and_bad_combos_fall_back() {
        let mut map = BTreeMap::new();
        map.insert("save".to_string(), "Ctrl+Alt+W".to_string());
        map.insert("reload".to_string(), "Ctrl+Nonsense".to_string());
        map.insert("toggle_batch".to_string(), String::new());
        let k = Keymap::from_prefs(&map);
        assert_eq!(k.text(Command::Save), shown("Ctrl+Alt+W"));
        assert_eq!(k.text(Command::Reload), shown("Ctrl+R"));
        assert_eq!(k.text(Command::ToggleBatch), "", "empty means unbound");
        assert_eq!(k.tip("Select all", Command::ToggleBatch), "Select all");
        assert_eq!(k.tip("Save", Command::Save), shown("Save (Ctrl+Alt+W)"));
    }

    #[test]
    fn default_prefs_parse() {
        for (action, combo) in crate::prefs::default_keybindings() {
            let parsed = parse_combo(&combo).unwrap_or_else(|| panic!("{action}: {combo}"));
            assert_eq!(format_combo(parsed), combo);
            assert!(Command::from_pref_key(&action).is_some(), "{action}");
        }
        for cmd in Command::ALL {
            assert_eq!(check_blocked(cmd.default_shortcut()), None, "{cmd:?}");
        }
    }

    #[test]
    fn stored_and_displayed_forms() {
        let s = sc("Ctrl+Comma");
        assert_eq!(format_combo(s), "Ctrl+Comma");
        assert_eq!(display_combo(s), shown("Ctrl+,"));
        assert_eq!(sc(","), KeyboardShortcut::new(Modifiers::NONE, Key::Comma));
        assert_eq!(display_combo(sc("Alt+Minus")), shown("Alt+-"));
    }

    #[test]
    fn captured_ctrl_equals_parsed_ctrl() {
        let captured = KeyboardShortcut::new(Modifiers::CTRL, Key::S);
        let k = Keymap::default();
        assert_eq!(k.command_for(captured), Some(Command::Save));
    }

    #[test]
    fn blocked_combos_say_why() {
        let blocked = [
            ("S", Blocked::NeedsModifier),
            ("Shift+S", Blocked::NeedsModifier),
            ("Tab", Blocked::Navigation),
            ("Ctrl+Tab", Blocked::Navigation),
            ("Ctrl+Enter", Blocked::Navigation),
            ("Alt+ArrowLeft", Blocked::Navigation),
            ("Escape", Blocked::Navigation),
            ("Ctrl+C", Blocked::TextEditing),
            ("Ctrl+V", Blocked::TextEditing),
            ("Ctrl+A", Blocked::TextEditing),
            ("Ctrl+X", Blocked::TextEditing),
            ("Ctrl+Shift+C", Blocked::CopyPath),
            ("Ctrl+Equals", Blocked::Zoom),
            ("Ctrl+Minus", Blocked::Zoom),
            ("Ctrl+0", Blocked::Zoom),
            ("Alt+F4", Blocked::CloseWindow),
        ];
        for (combo, why) in blocked {
            assert_eq!(check_blocked(sc(combo)), Some(why), "{combo}");
        }
        // Browser-reserved in 1.x, but free in a native window.
        for ok in [
            "Ctrl+T",
            "Ctrl+N",
            "F5",
            "F12",
            "Shift+F3",
            "Alt+S",
            "Ctrl+Alt+C",
        ] {
            assert_eq!(check_blocked(sc(ok)), None, "{ok}");
        }
        // Cmd+W closes the window on macOS.
        let close = cfg!(target_os = "macos").then_some(Blocked::CloseWindow);
        assert_eq!(check_blocked(sc("Ctrl+W")), close);
    }

    #[test]
    fn propose_reports_free_unchanged_conflict_and_blocked() {
        let map = crate::prefs::default_keybindings();
        assert_eq!(
            propose(&map, Command::Save, sc("Ctrl+Alt+S")),
            Proposal::Free
        );
        assert_eq!(
            propose(&map, Command::Save, sc("Ctrl+S")),
            Proposal::Unchanged
        );
        assert_eq!(
            propose(&map, Command::Save, sc("Ctrl+B")),
            Proposal::Conflict(Command::ToggleBatch)
        );
        assert_eq!(
            propose(&map, Command::Save, sc("Ctrl+C")),
            Proposal::Blocked(Blocked::TextEditing)
        );
    }

    #[test]
    fn swap_replace_and_reset() {
        let mut map = crate::prefs::default_keybindings();
        swap(&mut map, Command::Save, sc("Ctrl+B"), Command::ToggleBatch);
        let k = Keymap::from_prefs(&map);
        assert_eq!(k.text(Command::Save), shown("Ctrl+B"));
        assert_eq!(k.text(Command::ToggleBatch), shown("Ctrl+S"));

        let mut map = crate::prefs::default_keybindings();
        replace(&mut map, Command::Save, sc("Ctrl+B"), Command::ToggleBatch);
        let k = Keymap::from_prefs(&map);
        assert_eq!(k.text(Command::Save), shown("Ctrl+B"));
        assert_eq!(k.text(Command::ToggleBatch), "");
        assert!(!is_default(&map, Command::Save));

        // Resetting Save takes Ctrl+S back; nobody else has it now.
        assert_eq!(reset(&mut map, Command::Save), None);
        assert!(is_default(&map, Command::Save));
        // Select all's default is free again too.
        assert_eq!(reset(&mut map, Command::ToggleBatch), None);

        // If another action holds the default, it loses it.
        let mut map = crate::prefs::default_keybindings();
        assign(&mut map, Command::Reload, sc("Ctrl+S"));
        map.insert("save".into(), "Ctrl+Alt+S".into());
        assert_eq!(reset(&mut map, Command::Save), Some(Command::Reload));
        let k = Keymap::from_prefs(&map);
        assert_eq!(k.text(Command::Save), shown("Ctrl+S"));
        assert_eq!(k.text(Command::Reload), "");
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
