//! User preferences, stored as JSON in the platform config folder
//! (`directories::ProjectDirs::from("com", "extremehunt", "prismatic")`).
//!
//! Every field is validated on its own, with the same ranges as 1.x, so one
//! bad value falls back to its default without resetting the rest. A file
//! that isn't JSON at all is kept aside and replaced by defaults; it never
//! stops the app from starting.

use prismatic_core::{file, CoreError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "preferences.json";
/// Where an unreadable preferences file is moved before defaults replace it.
pub const CORRUPT_FILE_NAME: &str = "preferences.corrupt.json";

pub const VALID_PAGE_SIZES: [u32; 4] = [25, 50, 100, 200];
pub const VALID_DEBOUNCES: [u32; 4] = [200, 400, 600, 800];
pub const VALID_NOTIFICATION_DURATIONS: [u32; 4] = [2, 4, 6, 8];
pub const VALID_STATUS_FLASH_DURATIONS: [u32; 4] = [3, 5, 8, 10];
pub const UNDO_DEPTH_RANGE: std::ops::RangeInclusive<u32> = 10..=1000;
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.5..=3.0;
pub const MAX_RECENT_GAMES: usize = 10;

pub const DEFAULT_ACCENT: &str = "#6c5ce7";
/// Interface fonts: the bundled IBM Plex Sans, or the system's UI font.
pub const APP_FONTS: [&str; 2] = ["plex", "system"];
/// Monospace fonts: the bundled IBM Plex Mono, or the system's.
pub const MONO_FONTS: [&str; 2] = ["plex-mono", "system"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateMode {
    Auto,
    Notify,
    Off,
}

/// A game folder opened before, for the start screen's Recent games.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentGame {
    pub engine_id: String,
    pub game_dir: String,
    /// Seconds since the Unix epoch.
    pub last_opened: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prefs {
    // General
    pub deep_scan_default: bool,
    pub update_mode: UpdateMode,
    /// Seconds a toast without an action stays up.
    pub notification_duration: u32,
    /// Seconds a confirmation stays in the bottom bar.
    pub status_flash_duration: u32,
    pub table_page_size: u32,
    // Appearance
    pub theme: ThemeMode,
    pub accent_color: String,
    pub app_font: String,
    pub mono_font: String,
    pub zoom: f32,
    // Editor
    pub undo_history_depth: u32,
    pub search_debounce: u32,
    pub show_unchanged_default: bool,
    /// Action id → shortcut text, e.g. `"save": "Ctrl+S"`.
    pub keybindings: BTreeMap<String, String>,
    // Start screen and folders
    /// Engine ids in the order the user arranged them; empty means default.
    pub engine_order: Vec<String>,
    /// Most recent first, at most [`MAX_RECENT_GAMES`].
    pub recent_games: Vec<RecentGame>,
    /// The folder last chosen for each engine id.
    pub last_dir_per_engine: BTreeMap<String, String>,
}

pub fn default_keybindings() -> BTreeMap<String, String> {
    crate::keymap::Command::ALL
        .iter()
        .map(|c| (c.pref_key().to_string(), c.default_combo().to_string()))
        .collect()
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            deep_scan_default: false,
            update_mode: UpdateMode::Auto,
            notification_duration: 4,
            status_flash_duration: 5,
            table_page_size: 50,
            theme: ThemeMode::Dark,
            accent_color: DEFAULT_ACCENT.to_string(),
            app_font: APP_FONTS[0].to_string(),
            mono_font: MONO_FONTS[0].to_string(),
            zoom: 1.0,
            undo_history_depth: 100,
            search_debounce: 400,
            show_unchanged_default: false,
            keybindings: default_keybindings(),
            engine_order: Vec::new(),
            recent_games: Vec::new(),
            last_dir_per_engine: BTreeMap::new(),
        }
    }
}

/// `#rgb` or `#rrggbb`.
pub fn is_valid_hex(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 6) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

impl Prefs {
    /// Parse a preferences file. Invalid JSON is an error; valid JSON with
    /// bad or missing fields gives defaults for those fields.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        match value {
            Value::Object(map) => Ok(Self::from_map(&map)),
            _ => Err("the file doesn't contain a JSON object".into()),
        }
    }

    /// Build preferences from a JSON object, validating each field.
    pub fn from_map(map: &Map<String, Value>) -> Self {
        let d = Self::default();
        let get = |key: &str| map.get(key);
        let boolean =
            |key: &str, default: bool| get(key).and_then(Value::as_bool).unwrap_or(default);
        let one_of = |key: &str, valid: &[u32], default: u32| {
            get(key)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| valid.contains(n))
                .unwrap_or(default)
        };
        let choice = |key: &str, valid: &[&str], default: &str| {
            get(key)
                .and_then(Value::as_str)
                .filter(|s| valid.contains(s))
                .unwrap_or(default)
                .to_string()
        };
        fn parse<T: serde::de::DeserializeOwned>(value: Option<&Value>) -> Option<T> {
            value.cloned().and_then(|v| serde_json::from_value(v).ok())
        }

        let undo_history_depth = get("undo_history_depth")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .map(f64::round)
            .filter(|n| {
                let (lo, hi) = (*UNDO_DEPTH_RANGE.start(), *UNDO_DEPTH_RANGE.end());
                (f64::from(lo)..=f64::from(hi)).contains(n)
            })
            .map(|n| n as u32)
            .unwrap_or(d.undo_history_depth);

        let zoom = get("zoom")
            .and_then(Value::as_f64)
            .map(|z| z as f32)
            .filter(|z| ZOOM_RANGE.contains(z))
            .unwrap_or(d.zoom);

        let accent_color = get("accent_color")
            .and_then(Value::as_str)
            .filter(|s| is_valid_hex(s))
            .map(str::to_string)
            .unwrap_or(d.accent_color.clone());

        // Known actions only; a combo must parse or be empty (no shortcut).
        let mut keybindings = default_keybindings();
        if let Some(Value::Object(bindings)) = get("keybindings") {
            for (action, shortcut) in bindings {
                let known = crate::keymap::Command::from_pref_key(action).is_some();
                let valid = shortcut
                    .as_str()
                    .filter(|s| s.is_empty() || crate::keymap::parse_combo(s).is_some());
                if let (true, Some(s)) = (known, valid) {
                    keybindings.insert(action.clone(), s.to_string());
                }
            }
        }

        let engine_order = match get("engine_order") {
            Some(Value::Array(items)) => {
                let mut seen = std::collections::HashSet::new();
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|id| seen.insert(id.to_string()))
                    .map(str::to_string)
                    .collect()
            }
            _ => Vec::new(),
        };

        let mut recent_games: Vec<RecentGame> = match get("recent_games") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| serde_json::from_value::<RecentGame>(v.clone()).ok())
                .filter(|r| !r.engine_id.is_empty() && !r.game_dir.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        recent_games.sort_by_key(|r| std::cmp::Reverse(r.last_opened));
        dedup_recent(&mut recent_games);
        recent_games.truncate(MAX_RECENT_GAMES);

        let last_dir_per_engine = match get("last_dir_per_engine") {
            Some(Value::Object(dirs)) => dirs
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .filter(|(_, v)| !v.is_empty())
                .collect(),
            _ => BTreeMap::new(),
        };

        Self {
            deep_scan_default: boolean("deep_scan_default", d.deep_scan_default),
            update_mode: parse(get("update_mode")).unwrap_or(d.update_mode),
            notification_duration: one_of(
                "notification_duration",
                &VALID_NOTIFICATION_DURATIONS,
                d.notification_duration,
            ),
            status_flash_duration: one_of(
                "status_flash_duration",
                &VALID_STATUS_FLASH_DURATIONS,
                d.status_flash_duration,
            ),
            table_page_size: one_of("table_page_size", &VALID_PAGE_SIZES, d.table_page_size),
            theme: parse(get("theme")).unwrap_or(d.theme),
            accent_color,
            app_font: choice("app_font", &APP_FONTS, &d.app_font),
            mono_font: choice("mono_font", &MONO_FONTS, &d.mono_font),
            zoom,
            undo_history_depth,
            search_debounce: one_of("search_debounce", &VALID_DEBOUNCES, d.search_debounce),
            show_unchanged_default: boolean("show_unchanged_default", d.show_unchanged_default),
            keybindings,
            engine_order,
            recent_games,
            last_dir_per_engine,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("preferences always serialize")
    }

    /// Put a game at the top of Recent games (moving it if already listed).
    pub fn add_recent(&mut self, engine_id: &str, game_dir: &str, now: u64) {
        self.recent_games.insert(
            0,
            RecentGame {
                engine_id: engine_id.to_string(),
                game_dir: game_dir.to_string(),
                last_opened: now,
            },
        );
        dedup_recent(&mut self.recent_games);
        self.recent_games.truncate(MAX_RECENT_GAMES);
    }

    pub fn remove_recent(&mut self, engine_id: &str, game_dir: &str) {
        self.recent_games
            .retain(|r| !(r.engine_id == engine_id && r.game_dir == game_dir));
    }

    /// Clamp and store a zoom factor.
    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end());
    }
}

/// Keep the first entry for each engine and folder.
fn dedup_recent(list: &mut Vec<RecentGame>) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|r| seen.insert((r.engine_id.clone(), r.game_dir.clone())));
}

/// Order `ids` by the saved order. Ids missing from it keep their default
/// order after the saved ones; saved ids that no longer exist are ignored.
pub fn apply_engine_order(ids: &[String], saved: &[String]) -> Vec<String> {
    let mut ordered: Vec<String> = saved
        .iter()
        .filter(|id| ids.contains(id))
        .cloned()
        .collect();
    ordered.extend(ids.iter().filter(|id| !saved.contains(id)).cloned());
    ordered
}

/// Move the item at `from` to index `to`, shifting the others.
/// Out-of-range indices leave the list unchanged.
pub fn move_item<T>(list: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from >= list.len() || to >= list.len() || from == to {
        return false;
    }
    let item = list.remove(from);
    list.insert(to, item);
    true
}

/// Where preferences are read and written. `None` keeps them in memory only
/// (tests, or a system without a config folder).
#[derive(Debug, Clone)]
pub struct PrefsStore {
    dir: Option<PathBuf>,
    /// The file is there but couldn't be read (or moved aside), so it isn't
    /// replaced: the settings in it may be fine.
    keep_file: Cell<bool>,
}

/// The result of loading: the preferences, and a message for the user if
/// the file couldn't be used.
pub struct Loaded {
    pub prefs: Prefs,
    pub problem: Option<String>,
}

impl PrefsStore {
    /// The platform config folder for Prismatic.
    pub fn platform() -> Self {
        let dir = directories::ProjectDirs::from("com", "extremehunt", "prismatic")
            .map(|d| d.config_dir().to_path_buf());
        Self {
            dir,
            keep_file: Cell::new(false),
        }
    }

    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
            keep_file: Cell::new(false),
        }
    }

    pub fn in_memory() -> Self {
        Self {
            dir: None,
            keep_file: Cell::new(false),
        }
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(FILE_NAME))
    }

    pub fn load(&self) -> Loaded {
        let Some(path) = self.path() else {
            return Loaded {
                prefs: Prefs::default(),
                problem: None,
            };
        };
        self.keep_file.set(false);
        let text = match std::fs::read(&path) {
            // Damaged text isn't valid JSON either.
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Loaded {
                    prefs: Prefs::default(),
                    problem: None,
                }
            }
            Err(e) => {
                self.keep_file.set(true);
                return Loaded {
                    prefs: Prefs::default(),
                    problem: Some(format!(
                        "Couldn't read your preferences ({e}), so default settings are in use. Changes to them aren't kept until Prismatic is restarted."
                    )),
                };
            }
        };
        match Prefs::from_json(&text) {
            Ok(prefs) => Loaded {
                prefs,
                problem: None,
            },
            // The parser's detail isn't something people can act on, so the
            // message only says what happened and where the old file is.
            Err(_) => {
                let kept = set_aside(&path);
                let problem = match kept {
                    Some(name) => format!(
                        "Your preferences file was damaged, so default settings are in use. The old file was kept as {name}."
                    ),
                    None => {
                        self.keep_file.set(true);
                        "Your preferences file is damaged and couldn't be moved aside, so default settings are in use. Changes to them aren't kept.".to_string()
                    }
                };
                Loaded {
                    prefs: Prefs::default(),
                    problem: Some(problem),
                }
            }
        }
    }

    /// Write the preferences, replacing the file in one step.
    pub fn save(&self, prefs: &Prefs) -> prismatic_core::Result<()> {
        let (Some(dir), Some(path)) = (self.dir.as_ref(), self.path()) else {
            return Ok(());
        };
        if self.keep_file.get() {
            return Ok(());
        }
        std::fs::create_dir_all(dir)
            .map_err(|e| CoreError::io("Failed to create", dir.as_path(), e))?;
        file::replace(&path, prefs.to_json().as_bytes())
    }
}

/// Move an unreadable file aside so saving defaults doesn't destroy it.
fn set_aside(path: &Path) -> Option<&'static str> {
    let target = path.with_file_name(CORRUPT_FILE_NAME);
    std::fs::rename(path, target)
        .ok()
        .map(|_| CORRUPT_FILE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prismatic_prefs_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn from(value: Value) -> Prefs {
        Prefs::from_map(value.as_object().unwrap())
    }

    #[test]
    fn empty_object_gives_defaults() {
        assert_eq!(from(json!({})), Prefs::default());
    }

    #[test]
    fn valid_values_are_kept() {
        let p = from(json!({
            "deep_scan_default": true,
            "update_mode": "notify",
            "notification_duration": 8,
            "status_flash_duration": 10,
            "table_page_size": 200,
            "theme": "light",
            "accent_color": "#abc",
            "undo_history_depth": 500,
            "search_debounce": 800,
            "show_unchanged_default": true,
            "zoom": 1.5,
            "app_font": "system",
        }));
        assert!(p.deep_scan_default);
        assert_eq!(p.update_mode, UpdateMode::Notify);
        assert_eq!(p.notification_duration, 8);
        assert_eq!(p.status_flash_duration, 10);
        assert_eq!(p.table_page_size, 200);
        assert_eq!(p.theme, ThemeMode::Light);
        assert_eq!(p.accent_color, "#abc");
        assert_eq!(p.undo_history_depth, 500);
        assert_eq!(p.search_debounce, 800);
        assert!(p.show_unchanged_default);
        assert_eq!(p.zoom, 1.5);
        assert_eq!(p.app_font, "system");
    }

    #[test]
    fn out_of_range_values_fall_back_one_by_one() {
        let p = from(json!({
            "notification_duration": 3,
            "status_flash_duration": "5",
            "table_page_size": 51,
            "theme": "blue",
            "update_mode": "sometimes",
            "accent_color": "purple",
            "undo_history_depth": 5,
            "search_debounce": -1,
            "zoom": 9.0,
            "app_font": "Comic Sans",
            "deep_scan_default": "yes",
            "search_debounce_extra": 1,
        }));
        let d = Prefs::default();
        assert_eq!(p.notification_duration, d.notification_duration);
        assert_eq!(p.status_flash_duration, d.status_flash_duration);
        assert_eq!(p.table_page_size, d.table_page_size);
        assert_eq!(p.theme, d.theme);
        assert_eq!(p.update_mode, d.update_mode);
        assert_eq!(p.accent_color, d.accent_color);
        assert_eq!(p.undo_history_depth, d.undo_history_depth);
        assert_eq!(p.search_debounce, d.search_debounce);
        assert_eq!(p.zoom, d.zoom);
        assert_eq!(p.app_font, d.app_font);
        assert_eq!(p.deep_scan_default, d.deep_scan_default);
    }

    #[test]
    fn undo_depth_is_rounded_and_bounded() {
        assert_eq!(
            from(json!({"undo_history_depth": 10})).undo_history_depth,
            10
        );
        assert_eq!(
            from(json!({"undo_history_depth": 1000})).undo_history_depth,
            1000
        );
        assert_eq!(
            from(json!({"undo_history_depth": 99.6})).undo_history_depth,
            100
        );
        assert_eq!(
            from(json!({"undo_history_depth": 1001})).undo_history_depth,
            100
        );
        assert_eq!(
            from(json!({"undo_history_depth": -20})).undo_history_depth,
            100
        );
    }

    #[test]
    fn hex_validation() {
        for ok in ["#fff", "#6c5ce7", "#ABCDEF"] {
            assert!(is_valid_hex(ok), "{ok}");
        }
        for bad in ["fff", "#ffff", "#ggg", "", "#12345"] {
            assert!(!is_valid_hex(bad), "{bad}");
        }
    }

    #[test]
    fn keybindings_merge_over_defaults() {
        let p = from(json!({"keybindings": {
            "save": "Ctrl+Shift+S",
            "bad": 3,
            "unknown_action": "Ctrl+K",
            "reload": "Ctrl+Nonsense",
            "toggle_batch": "",
            "settings": 7,
        }}));
        assert_eq!(p.keybindings["save"], "Ctrl+Shift+S");
        assert_eq!(p.keybindings["undo"], "Ctrl+Z");
        assert!(!p.keybindings.contains_key("bad"));
        assert!(!p.keybindings.contains_key("unknown_action"));
        assert_eq!(p.keybindings["reload"], "Ctrl+R", "unreadable combo");
        assert_eq!(p.keybindings["toggle_batch"], "", "explicitly unbound");
        assert_eq!(p.keybindings["settings"], "Ctrl+Comma");
        assert_eq!(p.keybindings["shortcuts"], "F1");
    }

    #[test]
    fn recent_games_are_sorted_deduplicated_and_capped() {
        let mut entries: Vec<Value> = (0..15)
            .map(|i| json!({"engine_id": "unity", "game_dir": format!("/g/{i}"), "last_opened": i}))
            .collect();
        entries.push(json!({"engine_id": "unity", "game_dir": "/g/14", "last_opened": 1}));
        entries.push(json!({"engine_id": "", "game_dir": "/x", "last_opened": 99}));
        entries.push(json!("not an object"));
        let p = from(json!({ "recent_games": entries }));
        assert_eq!(p.recent_games.len(), MAX_RECENT_GAMES);
        assert_eq!(p.recent_games[0].game_dir, "/g/14");
        assert_eq!(p.recent_games[0].last_opened, 14);
        assert_eq!(p.recent_games[9].game_dir, "/g/5");
    }

    #[test]
    fn add_recent_moves_existing_entry_to_the_top() {
        let mut p = Prefs::default();
        for i in 0..12 {
            p.add_recent("unity", &format!("/g/{i}"), i);
        }
        assert_eq!(p.recent_games.len(), MAX_RECENT_GAMES);
        assert_eq!(p.recent_games[0].game_dir, "/g/11");
        p.add_recent("unity", "/g/5", 100);
        assert_eq!(p.recent_games[0].game_dir, "/g/5");
        assert_eq!(
            p.recent_games
                .iter()
                .filter(|r| r.game_dir == "/g/5")
                .count(),
            1
        );
        p.remove_recent("unity", "/g/5");
        assert!(p.recent_games.iter().all(|r| r.game_dir != "/g/5"));
    }

    #[test]
    fn engine_order_and_last_dirs() {
        let p = from(json!({
            "engine_order": ["unity", "flash", "unity", 4],
            "last_dir_per_engine": {"unity": "/saves", "flash": 3, "sqlite": ""},
        }));
        assert_eq!(p.engine_order, ["unity", "flash"]);
        assert_eq!(p.last_dir_per_engine.len(), 1);
        assert_eq!(p.last_dir_per_engine["unity"], "/saves");
    }

    #[test]
    fn apply_engine_order_puts_new_engines_last() {
        let ids: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let saved: Vec<String> = ["c", "gone", "a"].map(String::from).to_vec();
        assert_eq!(apply_engine_order(&ids, &saved), ["c", "a", "b", "d"]);
        assert_eq!(apply_engine_order(&ids, &[]), ids);
    }

    #[test]
    fn move_item_shifts_and_rejects_bad_indices() {
        let mut v = vec![1, 2, 3, 4];
        assert!(move_item(&mut v, 3, 0));
        assert_eq!(v, [4, 1, 2, 3]);
        assert!(move_item(&mut v, 0, 2));
        assert_eq!(v, [1, 2, 4, 3]);
        assert!(!move_item(&mut v, 0, 4));
        assert!(!move_item(&mut v, 1, 1));
        assert_eq!(v, [1, 2, 4, 3]);
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = temp_dir("roundtrip");
        let store = PrefsStore::in_dir(&dir);
        let mut prefs = Prefs {
            theme: ThemeMode::Light,
            ..Prefs::default()
        };
        prefs.set_zoom(1.25);
        prefs.engine_order = vec!["sqlite".into()];
        prefs.add_recent("unity", "/games/a", 42);
        prefs
            .last_dir_per_engine
            .insert("unity".into(), "/games".into());
        store.save(&prefs).unwrap();
        let loaded = store.load();
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.prefs, prefs);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_gives_defaults_without_a_message() {
        let dir = temp_dir("missing");
        let loaded = PrefsStore::in_dir(&dir).load();
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.prefs, Prefs::default());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_file_gives_defaults_a_message_and_is_kept() {
        let dir = temp_dir("corrupt");
        std::fs::write(dir.join(FILE_NAME), "{ not json").unwrap();
        let store = PrefsStore::in_dir(&dir);
        let loaded = store.load();
        assert_eq!(loaded.prefs, Prefs::default());
        let message = loaded.problem.expect("a message for the user");
        assert!(message.contains(CORRUPT_FILE_NAME), "{message}");
        assert!(dir.join(CORRUPT_FILE_NAME).is_file());
        // Saving defaults afterwards doesn't touch the kept copy.
        store.save(&loaded.prefs).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(CORRUPT_FILE_NAME)).unwrap(),
            "{ not json"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_replaced() {
        let dir = temp_dir("unreadable");
        // A folder in its place fails to read on every system.
        std::fs::create_dir(dir.join(FILE_NAME)).unwrap();
        let store = PrefsStore::in_dir(&dir);
        let loaded = store.load();
        assert!(loaded.problem.is_some());
        store.save(&loaded.prefs).expect("no second message");
        assert!(dir.join(FILE_NAME).is_dir());
        // Readable again: saving works again.
        std::fs::remove_dir(dir.join(FILE_NAME)).unwrap();
        store.load();
        store.save(&loaded.prefs).unwrap();
        assert!(dir.join(FILE_NAME).is_file());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn non_object_json_is_rejected() {
        assert!(Prefs::from_json("[1, 2]").is_err());
        assert!(Prefs::from_json("null").is_err());
    }

    #[test]
    fn in_memory_store_never_writes() {
        let store = PrefsStore::in_memory();
        assert!(store.path().is_none());
        store.save(&Prefs::default()).unwrap();
        assert!(store.load().problem.is_none());
    }
}
