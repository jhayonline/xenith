//! Values that take their shape from where they are used: struct literals
//! without the struct's name, tuples and lists of bare variants, and `+` on
//! lists. Together they let a configuration read as data.

use std::{path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

fn run(source: &str) -> std::process::Output {
    let program = parse(Path::new("main.xen"), source).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    Command::new(executable).output().unwrap()
}

fn errors(source: &str) -> Vec<String> {
    let program = parse(Path::new("main.xen"), source).unwrap();
    check(&program)
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|error| error.message)
        .collect()
}

#[test]
fn a_configuration_reads_as_data() {
    // The OsXLand configuration shape, with the library's types inline.
    let output = run(r##"
    enum Direction { Left, Down, Up, Right }
    enum Action { Workspace(i32), MoveToWorkspace(i32), MoveFocus(Direction), SwapWindow(Direction) }
    struct General { gaps_in: i32 = 8, gaps_out: i32 = 8, focus_follows_mouse: bool = true }
    struct Decoration { rounding: i32 = 10, border: string = "#ffffff" }
    struct Notch { screenshots: bool = false }
    struct Bind { mods: string, key: string, action: Action }
    struct Rule { app: string, title: Option<string> = None, float: bool = false }
    struct Config {
        general: General = {},
        decoration: Decoration = {},
        notch: Notch = {},
        binds: list<Bind> = [],
        rules: list<Rule> = [],
        exec_once: list<string> = []
    }

    fn main() -> i32 {
        echo(serialize(Config {
            general:    { gaps_in: 6, gaps_out: 10 },
            decoration: { rounding: 12, border: "#00d5ff" },
            notch:      { screenshots: true },
            binds:      movement() + workspaces(),
            rules:      [{ app: "com.apple.finder", float: true }],
            exec_once:  ["open -a Ghostty"],
        }));
        return 0;
    }

    fn movement() -> list<Bind> {
        let mut binds: list<Bind> = [];
        let keys: list<tuple<string, Direction>> = [("H", Left), ("L", Right)];
        for (pair in keys) {
            binds = append(binds, { mods: "SUPER", key: pair[0], action: MoveFocus(pair[1]) });
        }
        return binds;
    }

    fn workspaces() -> list<Bind> {
        let mut binds: list<Bind> = [];
        for (i in range(1, 3)) {
            binds = append(binds, { mods: "SUPER", key: "{i}", action: Workspace(i) });
        }
        return binds;
    }
    "##);
    assert!(output.status.success());
    let value: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim_end()).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "general": {"gaps_in": 6, "gaps_out": 10, "focus_follows_mouse": true},
            "decoration": {"rounding": 12, "border": "#00d5ff"},
            "notch": {"screenshots": true},
            "binds": [
                {"mods": "SUPER", "key": "H", "action": {"MoveFocus": "Left"}},
                {"mods": "SUPER", "key": "L", "action": {"MoveFocus": "Right"}},
                {"mods": "SUPER", "key": "1", "action": {"Workspace": 1}},
                {"mods": "SUPER", "key": "2", "action": {"Workspace": 2}}
            ],
            "rules": [{"app": "com.apple.finder", "float": true}],
            "exec_once": ["open -a Ghostty"]
        })
    );
}

#[test]
fn an_unnamed_struct_literal_is_checked_like_a_named_one() {
    let base = "struct Gaps { inner: i32 = 4, outer: i32 } fn show(gaps: Gaps) -> i32 { return gaps.inner; }";
    let found = errors(&format!("{base} fn main() -> i32 {{ return show({{ outer: 1, wide: 2 }}); }}"));
    assert!(found.iter().any(|m| m == "unknown field `wide` of `Gaps`"), "{found:?}");
    let found = errors(&format!("{base} fn main() -> i32 {{ return show({{ inner: 1 }}); }}"));
    assert!(found.iter().any(|m| m == "missing field `outer`: it has no default"), "{found:?}");
    let found = errors(&format!("{base} fn main() -> i32 {{ return show({{ outer: \"wide\" }}); }}"));
    assert!(found.iter().any(|m| m.contains("field `outer` of `Gaps` expects `i32`, found `string`")), "{found:?}");
    let output = run(&format!("{base} fn main() -> i32 {{ return show({{ outer: 1 }}); }}"));
    assert_eq!(output.status.code(), Some(4));
}

#[test]
fn braces_are_still_a_map_where_a_map_is_expected() {
    let output = run(r#"
    fn main() -> i32 {
        let key: string = "a";
        let scores: map<string, i32> = { (key): 40, "b": 2 };
        return scores["a"] + scores["b"];
    }"#);
    assert_eq!(output.status.code(), Some(42));
}

#[test]
fn adding_lists_leaves_both_unchanged() {
    let output = run(r#"
    fn main() -> i32 {
        let first: list<i32> = [1, 2];
        let second: list<i32> = [3];
        let both: list<i32> = first + second + [4];
        echo("{len(first)} {len(second)} {len(both)} {both[3]}");
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2 1 4 4\n");
}

#[test]
fn unnamed_structs_nest_inside_unnamed_structs() {
    // Every rewrite runs children first; a parent rewritten first would move
    // its children before their own rewrites ran.
    let output = run(r#"
    enum Side { Left, Right }
    struct Edge { side: Side = Left, width: i64 = 1 }
    struct Frame { top: Edge = {}, label: string = "x" }
    fn main() -> i32 {
        let frame: Frame = { top: { side: Right, width: 5 } };
        let plain: Frame = {};
        echo(serialize(frame));
        echo(serialize(plain));
        return 0;
    }"#);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"top\":{\"side\":\"Right\",\"width\":5},\"label\":\"x\"}\n{\"top\":{\"side\":\"Left\",\"width\":1},\"label\":\"x\"}\n"
    );
}

#[test]
fn a_struct_built_from_a_temporary_keeps_the_list_it_shares() {
    // `set` returns a struct that shares its argument's list. The argument
    // is a temporary, released after the call, so the new struct must hold
    // its own reference to the list, or the release frees it.
    let output = run(r#"
    struct Gaps { inner: i32 = 8, outer: i32 = 8 }
    struct Config { gaps: Gaps = {}, names: list<string> = [] }
    fn set(config: Config, inner: i32) -> Config {
        return Config { gaps: { inner: inner }, names: config.names };
    }
    fn main() -> i32 {
        let out: Config = Config { names: ["x", "y"] }.set(6);
        let pair: tuple<list<string>, i32> = (out.names, 1);
        echo("{len(out.names)} {out.names[1]} {out.gaps.inner} {len(pair[0])}");
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2 y 6 2\n");
}

#[test]
fn a_misspelled_variant_names_its_enum_and_the_closest_variant() {
    let base = "enum Key { H, J, Return } enum Direction { Left, Right } \
                fn first(keys: list<tuple<Key, Direction>>) -> i32 { return len(keys); }";
    let found = errors(&format!("{base} fn main() -> i32 {{ return first([(Hh, Left)]); }}"));
    assert!(found.iter().any(|m| m == "unknown variant `Hh` of `Key`: did you mean `H`?"), "{found:?}");
    let found = errors(&format!("{base} fn main() -> i32 {{ return first([(j, Left)]); }}"));
    assert!(found.iter().any(|m| m == "unknown variant `j` of `Key`: did you mean `J`?"), "{found:?}");
    let found = errors(&format!("{base} fn main() -> i32 {{ return first([(H, Up)]); }}"));
    assert!(found.iter().any(|m| m == "unknown variant `Up` of `Direction`"), "{found:?}");
    // A lowercase name that is not close to a variant is still an unknown name.
    let found = errors(&format!("{base} fn main() -> i32 {{ return first([(missing, Left)]); }}"));
    assert!(found.iter().any(|m| m == "unknown name `missing`"), "{found:?}");
}

#[test]
fn a_misspelled_field_suggests_the_closest_field() {
    let base = "struct General { gaps_in: i32 = 8, gaps_out: i32 = 8 }";
    let expected = "unknown field `gaps_ot` of `General`: did you mean `gaps_out`?";
    for body in [
        "let general: General = { gaps_ot: 3 };",
        "let general: General = General { gaps_ot: 3 };",
        "let general: General = {}; let gaps: i32 = general.gaps_ot;",
    ] {
        let found = errors(&format!("{base} fn main() -> i32 {{ {body} return 0; }}"));
        assert!(found.iter().any(|m| m == expected), "{body}: {found:?}");
    }
    let found = errors(&format!("{base} fn main() -> i32 {{ let general: General = {{ banana: 3 }}; return 0; }}"));
    assert!(found.iter().any(|m| m == "unknown field `banana` of `General`"), "{found:?}");
}

#[test]
fn flat_map_builds_a_list_from_each_item() {
    let output = run(r#"
    enum Direction { Left, Right }
    struct Bind { key: string, action: Direction }
    fn main() -> i32 {
        let keys: list<tuple<string, Direction>> = [("H", Left), ("L", Right)];
        let binds: list<Bind> = keys.flat_map(fn(pair: tuple<string, Direction>) -> list<Bind> => [
            { key: pair[0], action: pair[1] },
            { key: "S-{pair[0]}", action: pair[1] },
        ]);
        let numbers: list<i32> = range(1, 4).flat_map(fn(i: i32) -> list<i32> => [i, i * 10]);
        echo("{len(binds)} {binds[1].key} {binds[3].key} {len(numbers)} {numbers[5]}");
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "4 S-H S-L 6 30\n");
}

#[test]
fn built_in_operations_can_be_called_as_methods() {
    let output = run(r#"
    fn main() -> i32 {
        let items: list<i32> = [1, 2, 3];
        let more: list<i32> = items.map(fn(n: i32) -> i32 => n + 1);
        let big: list<i32> = items.filter(fn(n: i32) -> bool => n > 1);
        let longer: list<i32> = items.append(4);
        echo("{more[0]} {len(big)} {len(longer)} {items.len()}");
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2 2 4 3\n");
}

#[test]
fn nested_loops_carry_assignments_outward() {
    // Nested `for … in` loops shared hidden iterator names, which crashed the
    // compiler, and assignments in an inner loop or `try` were not carried
    // through the outer loop.
    let output = run(r#"
    fn main() -> i32 {
        let mut out: list<i32> = [];
        let mut count: i32 = 0;
        for (item in [1, 2]) {
            for (part in [item, item * 10]) {
                out = append(out, part);
                for (deep in [part]) {
                    count = count + deep;
                }
            }
            try {
                count = count + 1000;
            } catch (error) {
            }
        }
        echo("{len(out)} {out[3]} {count}");
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "4 20 2033\n");
}

#[test]
fn a_named_function_can_be_passed_where_a_callback_is_expected() {
    // Lowering a function named as a value dropped its parameter types, so
    // `map(items, describe)` crashed the compiler instead of compiling.
    let output = run(r#"
    enum Mod { Super, Shift }
    fn mod_name(modifier: Mod) -> string {
        return match modifier {
            Mod::Super => "SUPER"
            Mod::Shift => "SHIFT"
        };
    }
    fn double(n: i32) -> i32 { return n * 2; }
    fn is_big(n: i32) -> bool { return n > 2; }
    fn twice(n: i32) -> list<i32> { return [n, n]; }
    fn main() -> i32 {
        let mods: list<Mod> = [Super, Shift];
        let names: list<string> = mods.map(mod_name);
        let numbers: list<i32> = [1, 2, 3];
        let doubled: list<i32> = map(numbers, double);
        let big: list<i32> = numbers.filter(is_big);
        let pairs: list<i32> = numbers.flat_map(twice);
        echo("{names[0]} {names[1]} {doubled[2]} {len(big)} {len(pairs)}");
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "SUPER SHIFT 6 1 6\n");
}

#[test]
fn a_bare_key_is_always_a_field() {
    for source in [
        "fn main() -> i32 { let name = \"a\"; let ages = { name: 1 }; return 0; }",
        "fn main() -> i32 { let name = \"a\"; let ages: map<string, i32> = { name: 1 }; return 0; }",
        "fn main() -> i32 { let ages: map<string, i32> = { \"b\": 2, name: 1 }; return 0; }",
        "const name: string = \"a\"; fn main() -> i32 { echo(serialize({ name: 1 })); return 0; }",
    ] {
        let found = errors(source);
        assert_eq!(found.len(), 1, "{source}: {found:?}");
        assert!(found[0].starts_with("`name` is written like a field, but this is a map"), "{found:?}");
    }

    let found = errors("struct P { x: i32 } fn main() -> i32 { let x = \"x\"; let p: P = { (x): 1 }; return 0; }");
    assert!(!found.is_empty());

    let output = run("struct P { x: i32 } fn main() -> i32 { let x = \"a\"; let p: P = { x: 1 }; echo(serialize({ (x): p.x, x + \"b\": 2 })); return 0; }");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "{\"a\":1,\"ab\":2}\n");
}
