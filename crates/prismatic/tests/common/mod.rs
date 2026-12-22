//! Synthetic test data shared by the UI tests and the screenshots: an RPG
//! Maker MV game folder with names in www/data and two saves. Everything
//! is made up; no real game or save is involved.
#![allow(dead_code)]

use prismatic_core::engines::rpg_maker_mv::RpgMakerMvPlugin;
use prismatic_core::engines::types::SaveData;
use prismatic_core::engines::EnginePlugin;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const GAME_NAME: &str = "Sample Tactics";

/// A fresh, empty temp folder for one test.
pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("prismatic_ui_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn named(names: &[&str]) -> Value {
    let mut list = vec![Value::Null];
    for (i, n) in names.iter().enumerate() {
        list.push(json!({"id": i + 1, "name": n}));
    }
    Value::Array(list)
}

fn actor(
    id: u32,
    name: &str,
    class: u32,
    level: u32,
    exp: u64,
    equips: &[(&str, u32)],
    skills: &[u32],
) -> Value {
    json!({
        "_actorId": id,
        "_name": name,
        "_classId": class,
        "_level": level,
        "_exp": {class.to_string(): exp},
        "_hp": 120 + level * 40,
        "_mp": 30 + level * 6,
        "_tp": 0,
        "_paramPlus": [0, 0, level / 2, level / 3, 0, 0, 1, 0],
        "_equips": {"@a": equips.iter().map(|(class, id)| json!({"_dataClass": class, "_itemId": id})).collect::<Vec<_>>()},
        "_skills": {"@a": skills},
    })
}

/// The raw tree of a save.
pub fn save_raw(gold: i64) -> Value {
    let mut variables = vec![Value::Null; 41];
    variables[1] = json!(3);
    variables[2] = json!(12);
    variables[3] = json!("north gate");
    variables[5] = json!(250);
    variables[8] = json!(1);
    variables[13] = json!(4.5);
    variables[21] = json!(7);
    variables[34] = json!(999);
    let mut switches = vec![Value::Null; 31];
    for i in [1, 2, 4, 7, 9, 15, 22] {
        switches[i] = json!(true);
    }
    json!({
        "system": {"_saveCount": 14, "_versionId": 1},
        "party": {
            "_gold": gold,
            "_actors": [1, 2, 3],
            "_items": {"1": 12, "2": 4, "3": 2, "5": 1, "7": 30, "8": 3},
            "_weapons": {"1": 1, "3": 1},
            "_armors": {"2": 2, "4": 1}
        },
        "actors": {"_data": {"@c": 2, "@a": [
            null,
            actor(1, "Arden", 1, 14, 5320, &[("weapon", 1), ("armor", 2), ("armor", 1), ("armor", 0), ("armor", 4)], &[1, 2, 5]),
            actor(2, "Mira", 2, 12, 4110, &[("weapon", 2), ("armor", 0), ("armor", 1), ("armor", 3), ("armor", 0)], &[3, 4, 6, 7]),
            actor(3, "Tobin", 3, 11, 3650, &[("weapon", 3), ("armor", 2), ("armor", 0), ("armor", 3), ("armor", 4)], &[1, 8])
        ]}},
        "variables": {"_data": {"@a": variables}},
        "switches": {"_data": {"@a": switches}}
    })
}

/// Write `raw` as an MV save at `path`.
pub fn write_save(path: &Path, raw: Value) {
    let data = SaveData {
        raw,
        party: None,
        inventory: None,
        currency: None,
        variables: None,
        switches: None,
        custom_sections: Vec::new(),
    };
    std::fs::write(path, "").unwrap();
    RpgMakerMvPlugin.write_save(path, &data).unwrap();
}

/// An RPG Maker MV game named [`GAME_NAME`] under `root`, with two saves.
/// Returns the game folder.
pub fn mv_game(root: &Path) -> PathBuf {
    let game = root.join(GAME_NAME);
    let www = game.join("www");
    for dir in ["js", "data", "save"] {
        std::fs::create_dir_all(www.join(dir)).unwrap();
    }
    std::fs::write(www.join("js").join("rpg_managers.js"), "// synthetic\n").unwrap();
    // An empty plugin list, so the debug patch has somewhere to go.
    std::fs::create_dir_all(www.join("js").join("plugins")).unwrap();
    std::fs::write(www.join("js").join("plugins.js"), "var $plugins =\n[\n];\n").unwrap();
    let data = www.join("data");
    let mut var_names = vec![""; 41];
    for (i, n) in [
        (1, "Chapter"),
        (2, "Gate keys"),
        (3, "Last town"),
        (5, "Arena points"),
        (8, "Ferry ticket"),
        (13, "Shop discount"),
        (21, "Fish caught"),
    ] {
        var_names[i] = n;
    }
    let mut sw_names = vec![""; 31];
    for (i, n) in [
        (1, "Intro seen"),
        (2, "Bridge lowered"),
        (3, "Met the smith"),
        (4, "Ferry running"),
        (7, "Lighthouse lit"),
        (9, "Arena open"),
        (12, "Well cleared"),
    ] {
        sw_names[i] = n;
    }
    let system = json!({"variables": var_names, "switches": sw_names});
    let files: [(&str, Value); 7] = [
        ("System.json", system),
        ("Actors.json", named(&["Arden", "Mira", "Tobin"])),
        ("Classes.json", named(&["Swordsman", "Mage", "Scout"])),
        (
            "Items.json",
            named(&[
                "Potion",
                "Hi-Potion",
                "Ether",
                "Antidote",
                "Elixir",
                "Smoke Bomb",
                "Herb",
                "Tent",
            ]),
        ),
        (
            "Weapons.json",
            named(&["Short Sword", "Oak Staff", "Hunting Bow", "Long Sword"]),
        ),
        (
            "Armors.json",
            named(&["Leather Cap", "Round Shield", "Cloth Robe", "Iron Ring"]),
        ),
        (
            "Skills.json",
            named(&[
                "Slash",
                "Guard",
                "Fire",
                "Heal",
                "Double Cut",
                "Ice",
                "Barrier",
                "Steal",
            ]),
        ),
    ];
    for (file, value) in files {
        std::fs::write(data.join(file), value.to_string()).unwrap();
    }
    write_save(&www.join("save").join("file1.rpgsave"), save_raw(1500));
    write_save(&www.join("save").join("file2.rpgsave"), save_raw(80));
    game
}

/// The backups written next to a save.
pub fn backups(save: &Path) -> Vec<PathBuf> {
    let dir = save.parent().unwrap().join("save_backups");
    std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

pub const DB_FOLDER: &str = "Sample Database";

/// A folder with one SQLite save, `progress.db`: `items` (name, qty) with
/// `item_rows` rows and `hero` (name, level, note) with one. Returns the
/// database file.
pub fn sqlite_save(root: &Path, item_rows: usize) -> PathBuf {
    let dir = root.join(DB_FOLDER);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("progress.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE items (name TEXT, qty INTEGER DEFAULT 0);
         CREATE TABLE hero (name TEXT, level INTEGER, note TEXT);
         INSERT INTO hero VALUES ('Arden', 14, NULL);",
    )
    .unwrap();
    let names = ["Potion", "Ether", "Elixir", "Tent", "Herb", "Antidote"];
    for i in 0..item_rows {
        let name = if i < names.len() {
            names[i].to_string()
        } else {
            format!("Crate {}", i + 1)
        };
        conn.execute(
            "INSERT INTO items (name, qty) VALUES (?1, ?2)",
            rusqlite::params![name, (i as i64 * 7 + 12) % 100],
        )
        .unwrap();
    }
    db
}

/// One cell of a test database.
pub fn db_value(db: &Path, sql: &str) -> rusqlite::types::Value {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}
