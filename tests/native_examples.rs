//! The programs in `examples/` compile, and the task tracker works.

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[test]
fn every_example_compiles() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut checked = 0;
    for entry in fs::read_dir(examples).unwrap() {
        let example = entry.unwrap().path();
        if !example.join("xenith.toml").is_file() {
            continue;
        }
        let output = Command::new(env!("CARGO_BIN_EXE_xenith"))
            .arg("check")
            .current_dir(&example)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{}: {errors}", example.display());
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn the_task_tracker_keeps_tasks() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("task_tracker");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/task_tracker");
    fs::create_dir_all(project.join("src")).unwrap();
    for file in ["xenith.toml", "src/main.xen"] {
        fs::copy(example.join(file), project.join(file)).unwrap();
    }
    let build = Command::new(env!("CARGO_BIN_EXE_xenith"))
        .arg("build")
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = |arguments: &[&str]| -> Output {
        Command::new(project.join("target/host/debug/task_tracker"))
            .args(arguments)
            .current_dir(&project)
            .output()
            .unwrap()
    };
    assert!(run(&["add", "first"]).status.success());
    assert!(run(&["add", "second"]).status.success());
    assert!(run(&["done", "1"]).status.success());
    assert_eq!(run(&["done", "one"]).status.code(), Some(2));

    let list = run(&["list"]);
    assert_eq!(
        String::from_utf8_lossy(&list.stdout),
        "[x] 1: first\n[ ] 2: second\n"
    );
}
