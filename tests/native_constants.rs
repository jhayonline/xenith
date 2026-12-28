//! Top-level constants, private declarations in library modules, and values
//! taken out of temporary collections, built with the real `xenith` binary.

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn project(root: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("xenith.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n",
    )
    .unwrap();
    for (file, source) in files {
        fs::write(root.join("src").join(file), source).unwrap();
    }
}

fn build(root: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xenith"))
        .arg("build")
        .current_dir(root)
        .output()
        .unwrap()
}

fn run(files: &[(&str, &str)]) -> String {
    // The executable is named after the project's folder.
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app");
    project(&root, files);
    let built = build(&root);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let output = Command::new(root.join("target/host/debug/app")).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn build_error(files: &[(&str, &str)]) -> String {
    let directory = tempfile::tempdir().unwrap();
    project(directory.path(), files);
    let built = build(directory.path());
    assert!(!built.status.success(), "expected a build error");
    String::from_utf8_lossy(&built.stderr).into_owned()
}

const SETTINGS: &str = r#"
const PREFIX: string = "open -a ";
export const TERMINAL: string = "Ghostty";
export const BROWSER: string = "Zen";
export const APPS: list<string> = [TERMINAL, BROWSER];

export function launch(app: string) -> string {
    return PREFIX + app;
}

export function echo_back(PREFIX: string) -> string {
    return PREFIX;
}
"#;

#[test]
fn constants_are_shared_across_modules() {
    let output = run(&[
        ("settings.xen", SETTINGS),
        (
            "main.xen",
            r#"
grab { TERMINAL, launch, echo_back } from "./settings";
grab * as settings from "./settings";

struct Gaps { inner: i32 = 8, outer: i32 = 8 }
enum Direction { Left, Right }

const GAPS: Gaps = { inner: 6 };
const BIG: i64 = 5000000000;
const KEYS: list<tuple<string, Direction>> = [("H", Left), ("L", Right)];
const LIMIT: i32 = 3;
const DOUBLE: i32 = LIMIT * 2;

function main() -> i32 {
    let mine: string = "mine";
    let add = fn(n: i32) -> i32 => n + LIMIT;
    echo("{launch(TERMINAL)}|{launch(settings.BROWSER)}|{len(settings.APPS)}|{echo_back(mine)}");
    echo("{GAPS.inner} {GAPS.outer} {BIG} {KEYS[1][0]} {DOUBLE} {add(1)}");
    let LIMIT: i32 = 100;
    echo("{LIMIT}");
    return 0;
}
"#,
        ),
    ]);
    assert_eq!(output, "open -a Ghostty|open -a Zen|2|mine\n6 8 5000000000 L 6 4\n100\n");
}

#[test]
fn a_constant_grabbed_by_name_keeps_the_constants_it_is_made_of() {
    let output = run(&[
        (
            "weapons.xen",
            "export const KNIFE: i32 = 3;\nexport const SNIPER: i32 = 1;\nexport const LOADOUT: list<i32> = [KNIFE, SNIPER];\n",
        ),
        (
            "main.xen",
            "grab { LOADOUT, SNIPER as RIFLE } from \"./weapons\";\nfunction main() -> i32 {\n    echo(\"{len(LOADOUT)} {LOADOUT[0]} {RIFLE}\");\n    return 0;\n}\n",
        ),
    ]);
    assert_eq!(output, "2 3 1\n");
}

#[test]
fn constants_must_be_constant_and_typed() {
    let message = build_error(&[(
        "main.xen",
        "function make() -> string {\n    return \"x\";\n}\nconst A: string = make();\nfunction main() -> i32 {\n    return 0;\n}\n",
    )]);
    assert!(message.contains("value of constant `A` must be a constant"), "{message}");
    let message = build_error(&[("main.xen", "const A: i32 = \"x\";\nfunction main() -> i32 {\n    return A;\n}\n")]);
    assert!(message.contains("constant `A` has type `string`, but is declared `i32`"), "{message}");
    let message = build_error(&[(
        "main.xen",
        "const A: i32 = 1;\nconst A: i32 = 2;\nfunction main() -> i32 {\n    return A;\n}\n",
    )]);
    assert!(message.contains("duplicate name `A`"), "{message}");
    let message = build_error(&[
        ("settings.xen", SETTINGS),
        ("main.xen", "grab { PREFIX } from \"./settings\";\nfunction main() -> i32 {\n    return 0;\n}\n"),
    ]);
    assert!(message.contains("does not export `PREFIX`"), "{message}");
}

#[test]
fn const_is_still_an_ordinary_name_inside_functions() {
    let output = run(&[("main.xen", "function main() -> i32 {\n    let const: i32 = 7;\n    echo(\"{const}\");\n    return 0;\n}\n")]);
    assert_eq!(output, "7\n");
}

#[test]
fn a_library_keeps_its_private_declarations() {
    // `bump`, `Counter` and `Step` are private to the library; the root has
    // its own `bump`, which must not collide with the library's.
    let output = run(&[
        (
            "util.xen",
            r#"
struct Counter { value: i32 = 40 }
enum Step { One, Two }
function bump(counter: Counter, step: Step) -> i32 {
    return match step {
        One => counter.value + 1
        Two => counter.value + 2
    };
}
export function answer() -> i32 {
    return bump(Counter {}, Step::Two);
}
"#,
        ),
        (
            "main.xen",
            "grab { answer } from \"./util\";\nfunction bump() -> i32 {\n    return 100;\n}\nfunction main() -> i32 {\n    echo(\"{answer() + bump()}\");\n    return 0;\n}\n",
        ),
    ]);
    assert_eq!(output, "142\n");
}

#[test]
fn a_value_taken_from_a_temporary_collection_outlives_it() {
    let output = run(&[(
        "main.xen",
        r#"
function names() -> list<tuple<string, i32>> {
    return [("H", 1), ("L", 2)];
}
function nested() -> list<tuple<string, list<string>>> {
    return [("a", ["x"]), ("b", ["y", "z"])];
}
function lookup() -> map<string, string> {
    return {"k": "value"};
}
function main() -> i32 {
    let a: string = [("H", 1), ("L", 2)][1][0];
    let b: string = names()[1][0];
    let c: string = ["x", "y"][1];
    let e: list<string> = nested()[1][1];
    let f: string = lookup()["k"];
    let mut total: i32 = 0;
    for (i in range(0, 500)) {
        let item: tuple<string, list<string>> = nested()[1];
        total = total + len(item[1]) + len(names()[0][0]);
    }
    echo("{a} {b} {c} {len(e)}{e[1]} {f} {total}");
    return 0;
}
"#,
    )]);
    assert_eq!(output, "L L y 2z value 1500\n");
}

#[test]
fn a_module_checked_on_its_own_keeps_constants_made_of_earlier_ones() {
    // The editor checks a module that is open from that module, as xenith-analyzer does.
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app");
    project(
        &root,
        &[(
            "weapons.xen",
            "export const KNIFE: i32 = 3;\nexport const SNIPER: i32 = 1;\nexport const LOADOUT: list<i32> = [KNIFE, SNIPER];\n",
        )],
    );
    let (program, _) = xenith::native::project::load_program(&root.join("src/weapons.xen")).unwrap();
    let errors = xenith::native::check::check(&program).err().unwrap_or_default();
    let messages: Vec<_> = errors
        .iter()
        .map(|error| error.message.clone())
        .filter(|message| message != xenith::native::check::MISSING_MAIN)
        .collect();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn a_constant_can_be_joined_with_a_list() {
    let output = run(&[(
        "main.xen",
        r#"
const FIRST: list<string> = ["a", "b"];
const SIDES: list<Option<i32>> = [Some(1), None];

function joined(more: list<string>) -> list<string> {
    return FIRST + more;
}

function main() -> i32 {
    let c = ["c"];
    let both = joined(c) + FIRST;
    for (text in both) echo(text);
    echo("{len(c + FIRST)} {len(FIRST + FIRST)} {len(SIDES + [Some(3)])} {len(FIRST)}");
    return 0;
}
"#,
    )]);
    assert_eq!(output, "a\nb\nc\na\nb\n3 4 3 2\n");
}
