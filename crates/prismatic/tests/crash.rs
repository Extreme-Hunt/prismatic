//! The crash log, in a process of its own: the panic hook is global.

#[test]
fn a_panic_on_any_thread_leaves_a_trace() {
    let dir = std::env::temp_dir().join(format!("prismatic_hook_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    prismatic::crash::install_hook(dir.clone());
    let result = std::thread::Builder::new()
        .name("parse-save".into())
        .spawn(|| panic!("index {} is out of range", 7))
        .unwrap()
        .join();
    assert!(result.is_err());
    let log = std::fs::read_to_string(dir.join(prismatic::crash::FILE_NAME)).unwrap();
    assert!(log.contains("thread parse-save"), "{log}");
    assert!(log.contains("index 7 is out of range"), "{log}");
    assert!(log.contains("crash.rs:"), "{log}");
    std::fs::remove_dir_all(&dir).ok();
}
