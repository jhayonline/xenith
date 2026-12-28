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

/// Each line is a pattern, a text, and whether it matches.
#[test]
fn patterns_match_what_they_say() {
    let cases = [
        (r"^[A-Z]{3}-\d+$", "ABC-42", true), (r"^[A-Z]{3}-\d+$", "ABCD-42", false),
        (r"^.$", "é", true), (r"^[^a-c]+$", "xyé", true), (r"^[à-ü]$", "é", true), (r"^\x{e9}\x41$", "éA", true),
        (r"\bcat\b", "a cat.", true), (r"\bcat\b", "concat", false), (r"\Bcat", "concat", true),
        (r"(?i)^straße\s\w+$", "STRAßE Ab", true), (r"^(?i:a)b$", "Ab", true), (r"^(?i:a)b$", "AB", false),
        (r"^b", "a b", false), (r"^$", "", true), ("", "a", true), (r"^(a|bc)*$", "abca", true),
        (r"^a{2,3}$", "a", false), (r"^a{2,3}$", "aaa", true), (r"^a{2,}$", "aaaaa", true), (r"^a{0}$", "", true),
        (r"^[\d\-\]]+$", "1-]", true), (r"^[]a]$", "]", true), (r"^[^\W_]+$", "a1", true), (r"^\.\*\$$", ".*$", true),
        (r"^\D\S\W$", "ab-", true), (r"^(a*)*$", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab", false),
    ];
    let mut source = String::from("grab { Regex } from \"std::regex\";\nfunction main() -> i32 {\n");
    for (pattern, text, _) in cases {
        source += &format!("    echo(Regex::new(raw(\"{pattern}\")).matches(raw(\"{text}\")) ? \"true\" : \"false\");\n");
    }
    let output = run(&(source + "    return 0;\n}\n"));
    for ((pattern, text, expected), found) in cases.iter().zip(output.lines()) {
        assert_eq!(found, expected.to_string(), "`{pattern}` on `{text}`");
    }
    assert_eq!(output.lines().count(), cases.len());
}

#[test]
fn matches_have_places_and_groups() {
    let output = run(r##"grab { Regex, Match } from "std::regex";
grab { join } from "std::text";

function or_none(value: Option<string>) -> string {
    return match (value) {
        Some(text) => text
        None => "none"
    };
}

function marked(found: Match) -> string { return "<{found.text}>"; }

function main() -> i32 {
    let date = Regex::new(raw("(?<year>\d{4})-(?P<month>\d\d)(-\d\d)?"));
    let text = "é 2026-12 and 1999-01-05";
    for (found in date.find_all(text)) {
        let year = or_none(found.named("year"));
        let day = or_none(found.group(3));
        echo("{found.text} {found.start} {found.end} {year} {day}");
    }

    match (date.find(text)) {
        Some(found) => echo("first {found.text}")
        None => echo("nothing")
    }
    match (date.find("no date")) {
        Some(found) => echo("first {found.text}")
        None => echo("nothing")
    }

    echo(date.replace(text, raw("$month/${year}$3 $$5 $ ")));
    echo(date.replace_with(text, marked));
    echo(join(Regex::new(raw("\s*,\s*")).split("a , b,,c"), "|"));
    echo(Regex::new("x*").replace("abxc", "-"));
    echo(join(Regex::new("").split("hé"), "|"));
    echo(Regex::new("(?m)^").replace("a\nb", "> "));
    echo(Regex::new("a+?").replace("aaa", "b") + Regex::new("(?s)a.b").replace("a\nb", "c"));
    echo("{date}");

    return 0;
}
"##);
    assert_eq!(
        output,
        "2026-12 3 10 2026 none\n1999-01-05 15 25 1999 -05\nfirst 2026-12\nnothing\n\
         é 12/2026 $5 $  and 01/1999-05 $5 $ \né <2026-12> and <1999-01-05>\na|b||c\n-a-b-c-\n|h|é|\n> a\n> b\nbbbc\n\
         (?<year>\\d{4})-(?P<month>\\d\\d)(-\\d\\d)?\n"
    );
}

#[test]
fn wrong_patterns_say_what_is_wrong() {
    let output = run(r##"grab { Regex } from "std::regex";

function main() -> i32 {
    let patterns: list<string> = [raw("é(a"), raw("a)"), raw("[a"), raw("*a"), raw("a{3"), raw("(a)\1"), raw("(?=a)"), raw("\q"), raw("[z-a]"), raw("((a{1000}){1000}){1000}"), raw("((){1000}){1000}"), raw("a\"), raw("(?<a>b)(?<a>c)")];
    for (pattern in patterns) {
        match (Regex::from_text(pattern)) {
            Pass(regex) => echo("right")
            Fail(error) => echo(error.message)
        }
    }

    try {
        Regex::new("a").replace("b", "$1");
    } catch (error) {
        echo(error.message);
    }
    try {
        Regex::new("(");
    } catch (error) {
        echo(error.message);
    }

    return 0;
}
"##);
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        [
            "a `(` has no `)`, at character 2",
            "a `)` has no `(`, at character 2",
            "a `[` has no `]`, at character 1",
            "there is nothing to repeat here: write `\\` before the character to find it, at character 1",
            "a repetition is `{3}`, `{3,}` or `{3,5}`: write `\\{` to find the character, at character 2",
            "a pattern can't refer back to a group, at character 4",
            "a pattern can't look ahead or behind, at character 1",
            "there is no such escape, at character 1",
            "this range ends before it starts, at character 2",
            "the pattern is too large",
            "the pattern is too large",
            "the pattern ends with a `\\`, at character 2",
            "two groups have this name, at character 8",
            "the pattern has no group `$1`",
            "wrong pattern: a `(` has no `)`, at character 1",
        ]
    );
}

/// More patterns than are kept, in several tasks.
#[test]
fn patterns_can_be_used_again_and_everywhere() {
    let output = run(r##"grab { Regex } from "std::regex";
grab { spawn, wait_all, pause } from "std::task";

function count(name: string) -> null {
    let mut found = 0;
    for (i in range(0, 200)) {
        let regex = Regex::new("^{name}{i}$");
        if (is_only(i, regex, name)) found += 1;
        pause();
    }
    echo("{name} {found}");
}

function is_only(number: i32, regex: Regex, name: string) -> bool {
    return regex.matches("{name}{number}") && !regex.matches("{name}{number}0");
}

function main() -> i32 {
    spawn(fn() -> null => count("a"));
    spawn(fn() -> null => count("b"));
    wait_all();

    return 0;
}
"##);
    let mut lines = output.lines().collect::<Vec<_>>();
    lines.sort();
    assert_eq!(lines, ["a 200", "b 200"]);
}
