//! `std::shared`: numbers and messages that the processes of `workers` have in common.

use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
};

fn build(source: &str, directory: &Path) -> std::path::PathBuf {
    let main = directory.join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap_or_else(|error| panic!("{error}"));
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.join("main.o");
    let executable = directory.join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    executable
}

fn lines(source: &str) -> Vec<String> {
    let directory = tempfile::tempdir().unwrap();
    let executable = build(source, directory.path());
    let output = Command::new(executable).current_dir(directory.path()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect()
}

#[test]
fn numbers_are_replaced_and_forgotten() {
    let source = r#"grab { get, replace, serial } from "std::shared";
grab { sleep_millis } from "std::time";
function main() -> i32 {
    let a = "a";
    let b = "";
    echo("{get(a)} {replace(a, 1i64, 5i64, 1000i64)} {replace(a, 0i64, 5i64, 1000i64)} {get(a)} {get(b)}");
    echo("{replace(b, 0i64, -7i64, 30i64)} {get(b)}");
    sleep_millis(40i64);
    echo("{get(b)} {replace(b, 0i64, 1i64, 1000i64)} {replace(b, 1i64, 9i64, 0i64)} {get(b)}");
    echo("{serial()} {serial()}");
    return 0;
}"#;
    assert_eq!(lines(source), ["0 false true 5 0", "true -7", "0 true true 0", "1 2"]);
}

/// Adds to a number that all workers share, and waits until it is high enough.
const COUNTING: &str = r#"
grab { get, replace, publish, position, next, serial } from "std::shared";
grab { workers, spawn, wait } from "std::task";
grab { sleep_millis } from "std::time";
grab { is_file } from "std::fs";

function add(name: string) -> null {
    while (true) {
        let before = get(name);
        if (replace(name, before, before + 1, 600000i64)) return;
    }
}

function until(name: string, enough: i64) -> null {
    while (get(name) < enough) sleep_millis(1i64);
}
"#;

#[test]
fn workers_count_together() {
    let source = format!(
        r#"{COUNTING}
function main() -> i32 {{
    let number = workers(4);
    for (i in range(0, 20000)) add("many");
    add("done");
    until("done", 4i64);
    let all = get("many");
    if (number == 1) echo("{{all}}");
    add("read");
    until("read", 4i64);
    return 0;
}}"#
    );
    assert_eq!(lines(&source), ["80000"]);
}

#[test]
fn workers_see_all_messages_in_one_order() {
    let source = format!(
        r#"{COUNTING}
function hear(count: i32) -> null {{
    let mut at = position();
    let mut mixed = 7i64;
    add("ready");
    for (i in range(0, count)) {{
        let message = next("news", at);
        at = message[1];
        let data = message[0];
        for (j in range(0, len(data))) {{
            mixed = mixed * 31 + i64(data[j]);
            mixed -= mixed / 1000003 * 1000003;
        }}
    }}
    echo("{{count}} {{mixed}}");
}}

function main() -> i32 {{
    let number = workers(3);
    # Two tasks that wait for the same thing.
    let first = spawn(fn() -> null => hear(3000));
    let second = spawn(fn() -> null => hear(3000));
    sleep_millis(1i64);
    until("ready", 6i64);
    for (i in range(0, 1000)) {{
        publish("other", bytes("not for them"));
        publish("news", bytes("{{number}} {{i}},"));
        if (i - i / 100 * 100 == 0) sleep_millis(1i64);
    }}
    wait(first);
    wait(second);
    return 0;
}}"#
    );
    let found = lines(&source);
    assert_eq!(found.len(), 6);
    assert!(found.iter().all(|line| *line == found[0] && line.starts_with("3000 ")), "{found:?}");
}

#[test]
fn the_log_goes_round_and_says_what_is_lost() {
    let source = format!(
        r#"{COUNTING}
grab {{ byte_array }} from "std::random";
grab {{ same }} from "std::crypto";

function problem(at: i64) -> string {{
    try {{
        next("a", at);
    }} catch (error) {{
        return error.message;
    }}
    return "none";
}}

function main() -> i32 {{
    let start = position();
    let mut at = start;
    let mut right = 0;
    for (i in range(0, 60)) {{
        let data = byte_array(i64(i * 34567 + 1));
        publish("a", data);
        let message = next("a", at);
        at = message[1];
        if (same(message[0], data)) right += 1;
    }}
    publish("a", bytes(""));
    echo("{{right}} {{len(next("a", at)[0])}}"#
    );
    let source = source.replace(
        r#"    echo("{right} {len(next("a", at)[0])}"#,
        r#"    let empty = next("a", at);
    echo("{right} {len(empty[0])}");
    echo(problem(start));
    echo(problem(at + 1));
    echo(problem(-1i64));
    echo(problem(position() + 8));
    try {
        publish("a", byte_array(4194304i64));
    } catch (error) {
        echo(error.message);
    }
    return 0;
}"#,
    );
    let wrong = "this is not a position in the messages";
    assert_eq!(
        lines(&source),
        [
            "60 0",
            "messages were lost, because there were too many to keep",
            wrong,
            wrong,
            wrong,
            "a message to other workers can have up to 4 MB",
        ]
    );
}

#[test]
fn a_worker_that_is_killed_leaves_the_rest_whole() {
    let source = format!(
        r#"{COUNTING}
grab {{ byte_array }} from "std::random";
grab {{ write }} from "std::fs";

function main() -> i32 {{
    let number = workers(3);
    write("running", "");
    # Writing this takes a while, so that some are killed in the middle of it.
    let large = byte_array(2000000i64);
    # Until the test has killed enough of them.
    while (!is_file("enough")) {{
        for (i in range(0, 20)) {{
            add("many");
            publish("news", large);
        }}
    }}
    let at = position();
    publish("news", bytes("last"));
    next("news", at);
    add("done");
    until("done", 3i64);
    return 0;
}}"#
    );
    let directory = tempfile::tempdir().unwrap();
    let mut program = Command::new(build(&source, directory.path()))
        .current_dir(directory.path())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let parent = program.id().to_string();
    // The first start of a new program can take long.
    let start = Instant::now();
    while !directory.path().join("running").exists() {
        assert!(start.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(10));
    }
    for _ in 0..25 {
        thread::sleep(Duration::from_millis(120));
        let children = Command::new("pgrep").args(["-P", &parent]).output().unwrap();
        for child in String::from_utf8_lossy(&children.stdout).lines() {
            Command::new("kill").args(["-KILL", child]).status().unwrap();
        }
    }
    fs::write(directory.path().join("enough"), "").unwrap();

    let start = Instant::now();
    let status = loop {
        if let Some(status) = program.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(15) {
            program.kill().unwrap();
            panic!("the workers wait for something that never comes");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
}
