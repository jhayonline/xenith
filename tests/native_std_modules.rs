//! `std::fs` and `std::env` reached the way programs reach them, through
//! `grab`. Their builtins have tests of their own, but nothing compiled the
//! wrapper modules, so a broken wrapper would have gone unnoticed.

use std::{fs, process::Command};

fn run(source: &str, directory: &tempfile::TempDir, arguments: &[&str]) -> Option<i32> {
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = xenith::native::check::check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    xenith::native::codegen::emit_object(&typed, &object).unwrap();
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    Command::new(executable)
        .args(arguments)
        .status()
        .unwrap()
        .code()
}

#[test]
fn std_fs_round_trips_text_bytes_and_directories() {
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path().join("data");
    let source = format!(
        r#"
grab {{ read, write, append, read_bytes, write_bytes, append_bytes, remove, exists, is_file, is_dir, size, list_dir, create_dir, remove_dir }} from "std::fs"
function main() -> i32 {{
    create_dir("{folder}")
    if (!is_dir("{folder}")) {{ return 11 }}

    write("{folder}/note.txt", "hello")
    append("{folder}/note.txt", " world")
    let text: string = read("{folder}/note.txt")
    if (text == "hello world") {{ }} else {{ return 23 }}
    if (!exists("{folder}/note.txt")) {{ return 24 }}
    if (!is_file("{folder}/note.txt")) {{ return 25 }}
    if (is_dir("{folder}/note.txt")) {{ return 26 }}
    let measured: i64 = size("{folder}/note.txt")
    if (measured != 11i64) {{ return 27 }}

    write_bytes("{folder}/blob.bin", bytes("ab"))
    append_bytes("{folder}/blob.bin", bytes("cd"))
    let blob: bytes = read_bytes("{folder}/blob.bin")
    if (len(blob) != 4) {{ return 32 }}
    if (blob[0] != 97) {{ return 33 }}
    if (blob[3] != 100) {{ return 34 }}

    let listed: list<string> = list_dir("{folder}")
    if (len(listed) != 2) {{ return 41 }}

    remove("{folder}/note.txt")
    remove("{folder}/blob.bin")
    if (exists("{folder}/note.txt")) {{ return 51 }}
    remove_dir("{folder}")
    if (exists("{folder}")) {{ return 53 }}

    try {{ read("{folder}/absent.txt") return 60 }} catch (error) {{ }}
    return 0
}}
"#,
        folder = folder.display()
    );
    assert_eq!(run(&source, &directory, &[]), Some(0));
}

#[test]
fn std_env_reads_and_changes_the_process_environment() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { get, set, unset, all, args, cwd } from "std::env"
function main() -> i32 {
    set("XENITH_STD_ENV_TEST", "present")
    let found: tuple<string, bool> = get("XENITH_STD_ENV_TEST")
    if (!found[1]) { return 10 }
    if (found[0] == "present") { } else { return 11 }
    let everything: map<string, string> = all()
    if (!contains(everything, "XENITH_STD_ENV_TEST")) { return 12 }

    unset("XENITH_STD_ENV_TEST")
    if (found[0] == "present") { } else { return 20 }
    let gone: tuple<string, bool> = get("XENITH_STD_ENV_TEST")
    if (gone[1]) { return 21 }

    let directory: string = cwd()
    if (len(directory) == 0) { return 31 }

    let arguments: list<string> = args()
    if (len(arguments) != 3) { return 40 }
    if (arguments[1] == "first") { } else { return 41 }
    if (arguments[2] == "second") { } else { return 42 }
    return 0
}
"#;
    assert_eq!(run(source, &directory, &["first", "second"]), Some(0));
}

#[test]
fn std_env_exit_ends_the_process_with_its_code() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { exit } from "std::env"
function main() -> i32 {
    exit(7)
    return 0
}
"#;
    assert_eq!(run(source, &directory, &[]), Some(7));
}
