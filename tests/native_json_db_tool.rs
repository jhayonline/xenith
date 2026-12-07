use std::{fs, path::Path, process::Command};

fn xenith(directory: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xenith"));
    command.current_dir(directory);
    command
}

#[test]
fn json_db_tool_builds_imports_lists_exports_and_rolls_back_failed_batches() {
    let directory = tempfile::tempdir().unwrap();
    assert!(
        xenith(directory.path())
            .args(["new", "json_db_tool"])
            .status()
            .unwrap()
            .success()
    );

    let project = directory.path().join("json_db_tool");
    fs::write(
        project.join("src/main.xen"),
        include_str!("../examples/json_db_tool/src/main.xen"),
    )
    .unwrap();

    let build = xenith(&project).arg("build").output().unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    fs::write(
        project.join("records.json"),
        r#"[{"name":"Ada","score":42},{"name":"Grace","score":95}]"#,
    )
    .unwrap();
    let imported = xenith(&project)
        .args(["run", "--", "import", "records.json", "records.db"])
        .output()
        .unwrap();
    assert_eq!(
        imported.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&imported.stdout),
        String::from_utf8_lossy(&imported.stderr)
    );
    assert!(String::from_utf8_lossy(&imported.stdout).contains("imported 2 records"));

    let listed = xenith(&project)
        .args(["run", "--", "list", "records.db"])
        .output()
        .unwrap();
    assert_eq!(listed.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout),
        "Ada\t42\nGrace\t95\n"
    );

    let exported = xenith(&project)
        .args(["run", "--", "export", "records.db", "exported.json"])
        .output()
        .unwrap();
    assert_eq!(exported.status.code(), Some(0));
    let output_json = fs::read_to_string(project.join("exported.json")).unwrap();
    assert!(output_json.contains("\"name\": \"Ada\""));
    assert!(output_json.contains("\"score\": 95"));

    fs::write(
        project.join("duplicate.json"),
        r#"[{"name":"New","score":1},{"name":"Ada","score":2}]"#,
    )
    .unwrap();
    let failed_import = xenith(&project)
        .args(["run", "--", "import", "duplicate.json", "records.db"])
        .output()
        .unwrap();
    assert_eq!(failed_import.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&failed_import.stdout).contains("import failed"));

    let listed_after_failure = xenith(&project)
        .args(["run", "--", "list", "records.db"])
        .output()
        .unwrap();
    assert_eq!(listed_after_failure.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&listed_after_failure.stdout),
        "Ada\t42\nGrace\t95\n"
    );

    fs::write(project.join("malformed.json"), "[{\"name\":]").unwrap();
    let malformed = xenith(&project)
        .args(["run", "--", "import", "malformed.json", "records.db"])
        .output()
        .unwrap();
    assert_eq!(malformed.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&malformed.stdout).trim().is_empty());
}
