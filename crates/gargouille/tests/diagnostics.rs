//! The app's logging as `main` installs it: in a process of its own, as it is global.

/// What `init` installs logs to the file it names, in the logs folder given, at `info` (the
/// tests run without `RUST_LOG`).
#[test]
fn logs_go_to_a_file_in_the_logs_folder() {
    let dir = std::env::temp_dir().join(format!("gargouille-diagnostics-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = gargouille::app::diagnostics::init(Some(&dir)).expect("a log file");
    assert_eq!(file, dir.join(gargouille::app::diagnostics::LOG_FILE));
    tracing::info!(target: "gargouille_engine", "said at info");
    tracing::debug!(target: "gargouille_engine", "said at debug");
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.contains("said at info"), "{written}");
    assert!(!written.contains("said at debug"), "{written}");
    assert!(!written.contains('\u{1b}'), "no colours in the file");
    let _ = std::fs::remove_dir_all(&dir);
}
