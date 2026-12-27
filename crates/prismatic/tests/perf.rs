//! Frame times of the Raw tab on a large synthetic save (about 50,000
//! nodes): scrolling the fully expanded tree and searching it. Headless,
//! so this measures layout and the app's own work, not GPU time. Not part
//! of CI; run with:
//!
//! ```text
//! cargo test -p prismatic --release --test perf -- --ignored --nocapture
//! ```

mod common;

use egui::{Key, Role};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use prismatic::prefs::Prefs;
use prismatic::App;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

type H = Harness<'static, App>;

fn step_until(h: &mut H, what: &str, done: impl Fn(&H) -> bool) {
    for _ in 0..3000 {
        h.step();
        if done(h) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

/// The usual save plus `extra`: 1,000 records of 12 fields, two of them
/// nested, about 50,000 nodes in all.
fn big_raw() -> Value {
    let mut raw = common::save_raw(1500);
    let records: Vec<Value> = (0..1000)
        .map(|i| {
            json!({
                "id": i, "name": format!("record {i}"), "kind": i % 7,
                "x": i * 3, "y": i * 5, "flag": i % 2 == 0, "note": null,
                "score": i as f64 / 3.0, "tag": format!("tag_{}", i % 50),
                "pos": {"map": i % 20, "x": i % 64, "y": i % 48, "dir": 2},
                "items": [i % 9, i % 11, i % 13, i % 17, i % 19, i % 23,
                          i % 29, i % 31, i % 37, i % 41, i % 43, i % 47,
                          i % 53, i % 59, i % 61, i % 67, i % 71, i % 73,
                          i % 79, i % 83, i % 89, i % 97, i % 101, i % 103,
                          i % 107, i % 109, i % 113, i % 127, i % 131, i % 137,
                          i % 139, i % 149],
                "seen": "yes"
            })
        })
        .collect();
    raw["extra"] = json!({"records": records});
    raw
}

struct Stats(Vec<Duration>);

impl Stats {
    fn report(mut self, what: &str) {
        self.0.sort();
        let n = self.0.len();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let mean = self.0.iter().map(|d| ms(*d)).sum::<f64>() / n as f64;
        println!(
            "{what}: {n} frames, mean {mean:.2} ms, median {:.2} ms, p95 {:.2} ms, max {:.2} ms",
            ms(self.0[n / 2]),
            ms(self.0[(n * 95 / 100).min(n - 1)]),
            ms(self.0[n - 1]),
        );
    }
}

fn timed(h: &mut H, frames: usize, mut before: impl FnMut(&mut H, usize)) -> Stats {
    let mut out = Vec::new();
    for i in 0..frames {
        before(h, i);
        let t = Instant::now();
        h.step();
        out.push(t.elapsed());
    }
    Stats(out)
}

#[test]
#[ignore = "measurement; run by hand with --release"]
fn raw_tree_on_a_large_save() {
    let root = common::temp_dir("perf_raw");
    let game = common::mv_game(&root);
    let save = game.join("www").join("save").join("file1.rpgsave");
    let raw = big_raw();
    common::write_save(&save, raw.clone());
    println!(
        "nodes: {}",
        prismatic::editor::rawtree::count_nodes(&raw, &Default::default())
    );

    let mut prefs = Prefs {
        search_debounce: 0,
        ..Prefs::default()
    };
    prefs.add_recent("rpg-maker-mv", &game.to_string_lossy(), 1);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_ui_state(|ui, app: &mut App| app.frame(ui), App::with_prefs(prefs));
    h.run_steps(3);
    h.get_by_label_contains(&format!("{}, RPG Maker MV", common::GAME_NAME))
        .click();
    step_until(&mut h, "the save list", |h| {
        h.query_by_label_contains("file1,").is_some()
    });
    h.get_by_label_contains("file1,").click();
    step_until(&mut h, "the save", |h| {
        h.state().editor().is_some_and(|e| e.document().is_some())
    });
    h.get_by_role_and_label(Role::Button, "Raw").click();
    h.run_steps(3);

    timed(&mut h, 60, |_, _| {}).report("collapsed, idle");

    let t = Instant::now();
    h.get_by_role_and_label(Role::Button, "Expand all").click();
    h.step();
    println!(
        "expand all: first frame after the click {:.1} ms, rows {}",
        t.elapsed().as_secs_f64() * 1000.0,
        h.state().editor().unwrap().raw_state().rows().len()
    );
    h.run_steps(2);
    // Scroll through the tree a page at a time (the cursor follows).
    h.get_by_label("Raw tree").focus();
    h.run_steps(2);
    timed(&mut h, 200, |h, _| h.key_press(Key::PageDown)).report("expanded, Page Down each frame");
    timed(&mut h, 60, |_, _| {}).report("expanded, idle");

    // Search, a narrow query then a broad one; frames keep coming while
    // the search runs on its own thread.
    for query in ["tag_7", "record"] {
        let field = h.get_by_role_and_label(Role::TextInput, "Search keys and values");
        field.focus();
        h.step();
        h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
        let start = Instant::now();
        h.get_by_role_and_label(Role::TextInput, "Search keys and values")
            .type_text(query);
        let mut frames = Vec::new();
        loop {
            let t = Instant::now();
            h.step();
            frames.push(t.elapsed());
            let e = h.state().editor().unwrap();
            if e.raw_state().matches() > 0 && !e.raw_state().is_searching() {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "search timed out"
            );
        }
        let e = h.state().editor().unwrap();
        println!(
            "search {query:?}: {} matches, {} rows, after {:.0} ms",
            e.raw_state().matches(),
            e.raw_state().rows().len(),
            start.elapsed().as_secs_f64() * 1000.0
        );
        Stats(frames).report("  frames while searching");
    }
    timed(&mut h, 100, |h, _| h.key_press(Key::F3)).report("searching, next match each frame");
    std::fs::remove_dir_all(&root).ok();
}

/// What an edit, an undo and a save cost the UI thread on a save of about
/// 4 MB, without drawing anything.
#[test]
#[ignore = "measurement; run by hand with --release"]
fn editing_a_large_save() {
    use prismatic::editor::model::{Document, Sync};
    use prismatic_core::engines::{unity::UnityPlugin, EnginePlugin};
    use std::sync::Arc;

    let root = common::temp_dir("perf_model");
    let path = root.join("slot1.json");
    let records: Vec<Value> = (0..60_000)
        .map(|i| json!({"id": i, "x": i, "name": format!("record {i}"), "p": [i, i + 1, i + 2]}))
        .collect();
    std::fs::write(&path, json!({"gold": 1, "records": records}).to_string()).unwrap();
    let data = UnityPlugin.parse_save(&path, &root).unwrap();
    std::fs::remove_dir_all(&root).ok();

    let ms = |what: &str, t: Instant| {
        println!("{what}: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    };
    let sync = Sync {
        plugin: Arc::new(UnityPlugin),
        names: Arc::default(),
        scope: UnityPlugin.write_scope(),
    };
    let t = Instant::now();
    let mut doc = Document::new(data, Some(sync), 100);
    ms("getting it ready (background)", t);
    let edit = |doc: &Document, gold| doc.command("/raw/gold", json!(gold), "Gold").unwrap();
    let c = edit(&doc, 2);
    let t = Instant::now();
    doc.apply(c).unwrap();
    ms("one edit", t);
    let t = Instant::now();
    doc.undo();
    ms("undo", t);
    doc.redo();
    let t = Instant::now();
    let snapshot = doc.snapshot();
    ms("starting a save", t);
    let t = Instant::now();
    let snapshot = snapshot.detach();
    ms("copying what was written (background)", t);
    let t = Instant::now();
    let before = doc.mark_saved(snapshot);
    ms("finishing a save", t);
    drop(before);
    let c = edit(&doc, 3);
    let t = Instant::now();
    doc.apply(c).unwrap();
    ms("the next edit", t);
}
