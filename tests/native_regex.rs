//! `raw("...")`, and `std::regex`.

use std::{fs, process::{Command, Output}};

fn build(source: &str) -> (tempfile::TempDir, Output) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n").unwrap();
    fs::write(root.join("src/main.xen"), source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_xenith")).arg("build").current_dir(&root).output().unwrap();
    (directory, built)
}

fn start(source: &str) -> Output {
    let (directory, built) = build(source);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    Command::new(directory.path().join("app/target/host/debug/app")).output().unwrap()
}

fn run(source: &str) -> String {
    let output = start(source);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn error(source: &str) -> String {
    let (_directory, built) = build(source);
    assert!(!built.status.success());
    String::from_utf8(built.stderr).unwrap()
}

#[test]
fn characters_of_a_raw_text_stand_for_themselves() {
    let output = run(r##"const PATH: string = raw("C:\new\{user}\");

struct Html { text: string }
function Html::raw(text: string) -> Html { return Html { text: text }; }
struct Rule { pattern: string = raw("\d{2}") }

function main() -> i32 {
    let rule = Rule {};
    echo(PATH);
    echo("{rule.pattern} # end");
    echo(Html::raw("a\tb").text + raw("\") + "\\");
    let raw = "a variable";
    echo(raw);

    return 0;
}
"##);
    assert_eq!(output, "C:\\new\\{user}\\\n\\d{2} # end\na\tb\\\\\na variable\n");
}

#[test]
fn raw_takes_only_a_text_in_quotes() {
    let message = "`raw` takes one text in quotes, and nothing else";
    assert!(error("function main() -> i32 { let a = \"b\"; echo(raw(a)); return 0; }").contains(message));
    assert!(error("function main() -> i32 { echo(raw(\"a\" + \"b\")); return 0; }").contains(message));
    assert!(error("function raw(a: string) -> string { return a; }\nfunction main() -> i32 { return 0; }").contains("can't be named `raw`"));
}
