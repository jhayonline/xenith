//! Standard modules reached the way programs reach them, through `grab`.
//! Builtins have tests of their own, but nothing else compiles the wrapper
//! modules, so a broken wrapper would go unnoticed.

use std::{fs, process::Command};

fn run(source: &str, directory: &tempfile::TempDir, arguments: &[&str]) -> Option<i32> {
    run_output(source, directory, arguments).status.code()
}

fn run_output(source: &str, directory: &tempfile::TempDir, arguments: &[&str]) -> std::process::Output {
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = xenith::native::check::check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    xenith::native::codegen::emit_object(&typed, &object).unwrap();
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    Command::new(executable).args(arguments).output().unwrap()
}

#[test]
fn std_fs_round_trips_text_bytes_and_directories() {
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path().join("data");
    let source = format!(
        r#"
grab {{ Outcome }} from "std::outcome";
grab {{ FsError, read, write, append, read_bytes, write_bytes, append_bytes, remove, exists, is_file, is_dir, size, list_dir, create_dir, remove_dir, rename }} from "std::fs";
function take_text(result: Outcome<string, FsError>) -> string {{ return match result {{ Outcome<string, FsError>::Pass(value) => value Outcome<string, FsError>::Fail(error) => "" }}; }}
function take_bytes(result: Outcome<bytes, FsError>) -> bytes {{ return match result {{ Outcome<bytes, FsError>::Pass(value) => value Outcome<bytes, FsError>::Fail(error) => bytes("") }}; }}
function take_count(result: Outcome<i64, FsError>) -> i64 {{ return match result {{ Outcome<i64, FsError>::Pass(value) => value Outcome<i64, FsError>::Fail(error) => 0i64 }}; }}
function take_names(result: Outcome<list<string>, FsError>) -> list<string> {{ return match result {{ Outcome<list<string>, FsError>::Pass(value) => value Outcome<list<string>, FsError>::Fail(error) => [""] }}; }}
function take_done(result: Outcome<null, FsError>) -> null {{ return match result {{ Outcome<null, FsError>::Pass(value) => value Outcome<null, FsError>::Fail(error) => null }}; }}
function main() -> i32 {{
    take_done(create_dir("{folder}"));
    if (!is_dir("{folder}")) {{ return 11; }}

    take_done(write("{folder}/note.txt", "hello"));
    take_done(append("{folder}/note.txt", " world"));
    let text: string = take_text(read("{folder}/note.txt"));
    if (text == "hello world") {{ }} else {{ return 23; }}
    if (!exists("{folder}/note.txt")) {{ return 24; }}
    if (!is_file("{folder}/note.txt")) {{ return 25; }}
    if (is_dir("{folder}/note.txt")) {{ return 26; }}
    let measured: i64 = take_count(size("{folder}/note.txt"));
    if (measured != 11i64) {{ return 27; }}

    take_done(write_bytes("{folder}/blob.bin", bytes("ab")));
    take_done(append_bytes("{folder}/blob.bin", bytes("cd")));
    let bytes_result = read_bytes("{folder}/blob.bin");
    let blob: bytes = take_bytes(bytes_result);
    if (len(blob) != 4) {{ return 32; }}
    if (blob[0] != 97) {{ return 33; }}
    if (blob[3] != 100) {{ return 34; }}

    let listed_result = list_dir("{folder}");
    let listed: list<string> = take_names(listed_result);
    if (len(listed) != 2) {{ return 41; }}

    take_done(rename("{folder}/note.txt", "{folder}/new.txt"));
    if (exists("{folder}/note.txt")) {{ return 42; }}
    take_done(rename("{folder}/new.txt", "{folder}/note.txt"));
    take_done(create_dir("{folder}/empty"));
    let refused: bool = match rename("{folder}/empty", "{folder}") {{ Pass(value) => false Fail(error) => error.message == "unable to rename path" }};
    if (!refused) {{ return 43; }}
    take_done(remove_dir("{folder}/empty"));

    take_done(remove("{folder}/note.txt"));
    take_done(remove("{folder}/blob.bin"));
    if (exists("{folder}/note.txt")) {{ return 51; }}
    take_done(remove_dir("{folder}"));
    if (exists("{folder}")) {{ return 53; }}

    let missing: bool = match read("{folder}/absent.txt") {{ Outcome<string, FsError>::Pass(value) => false Outcome<string, FsError>::Fail(error) => error.code == "XEN-FS" && len(error.help) > 0 }};
    if (!missing) {{ return 60; }}
    return 0;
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
grab { Outcome } from "std::outcome";
grab { EnvError, get, set, unset, all, args, cwd } from "std::env";
function main() -> i32 {
    set("XENITH_STD_ENV_TEST", "present");
    let found: tuple<string, bool> = get("XENITH_STD_ENV_TEST");
    if (!found[1]) { return 10; }
    if (found[0] == "present") { } else { return 11; }
    let everything: map<string, string> = all();
    if (!contains(everything, "XENITH_STD_ENV_TEST")) { return 12; }

    unset("XENITH_STD_ENV_TEST");
    if (found[0] == "present") { } else { return 20; }
    let gone: tuple<string, bool> = get("XENITH_STD_ENV_TEST");
    if (gone[1]) { return 21; }

    let cwd_result = cwd();
    let directory: string = match cwd_result {
        Outcome<string, EnvError>::Pass(value) => value
        Outcome<string, EnvError>::Fail(error) => ""
    };
    if (len(directory) == 0) { return 31; }

    let arguments: list<string> = args();
    if (len(arguments) != 3) { return 40; }
    if (arguments[1] == "first") { } else { return 41; }
    if (arguments[2] == "second") { } else { return 42; }
    return 0;
}
"#;
    assert_eq!(run(source, &directory, &["first", "second"]), Some(0));
}

#[test]
fn std_env_exit_ends_the_process_with_its_code() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { exit } from "std::env";
function main() -> i32 {
    exit(7);
    return 0;
}
"#;
    assert_eq!(run(source, &directory, &[]), Some(7));
}

#[test]
fn std_text_join_puts_a_separator_between_parts() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { join } from "std::text";
function main() -> i32 {
    let parts: list<string> = ["SUPER", "SHIFT", "Q"];
    echo(join(parts, "+"));
    let one: list<string> = ["only"];
    echo(join(one, ", "));
    let none: list<string> = [];
    let empty: string = join(none, ", ");
    return len(empty);
}
"#;
    let output = run_output(source, &directory, &[]);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "SUPER+SHIFT+Q\nonly\n");
    assert_eq!(output.status.code(), Some(0));
}
