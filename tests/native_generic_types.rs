//! Structs and enums with type arguments, which can be any types: `Select<User>`.

use std::{fs, process::{Command, Output}};

fn build(files: &[(&str, &str)]) -> (tempfile::TempDir, Output) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n").unwrap();
    for (file, source) in files {
        fs::write(root.join("src").join(file), source).unwrap();
    }
    let built = Command::new(env!("CARGO_BIN_EXE_xenith")).arg("build").current_dir(&root).output().unwrap();
    (directory, built)
}

fn run(files: &[(&str, &str)]) -> String {
    let (directory, built) = build(files);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let output = Command::new(directory.path().join("app/target/host/debug/app")).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn error(source: &str) -> String {
    let (_directory, built) = build(&[("main.xen", source)]);
    assert!(!built.status.success(), "expected a build error");
    String::from_utf8_lossy(&built.stderr).into_owned()
}

#[test]
fn any_type_can_be_a_type_argument() {
    let output = run(&[("main.xen", r##"
struct User { id: i64 = 0i64, name: string, age: i32 }
struct Select<T> { table: string, limit: i32 = 10, wheres: list<string> = [], sample: Option<T> = None }
struct Column<T> { name: string }
struct Condition { sql: string }
struct Pair<A, B> { first: A, second: B }
enum Found<T, E> { Good(T), Bad(E) }

function find<T>(table: string) -> Select<T> { return Select<T> { table: table }; }
function filter_by<T>(query: Select<T>, condition: Condition) -> Select<T> {
    let mut next = query;
    next.wheres = append(query.wheres, condition.sql);

    return next;
}
function eq<T>(column: Column<T>, value: T) -> Condition { return Condition { sql: column.name + " = " + serialize(value) }; }
async function one<T>(query: Select<T>) -> Option<T> {
    echo("{query.table} {query.wheres[0]} {query.limit}");
    return Some(deserialize<T>("{{\"id\":1,\"name\":\"Ama\",\"age\":3}}"));
}
function swap<A, B>(pair: Pair<A, B>) -> Pair<B, A> { return Pair<B, A> { first: pair.second, second: pair.first }; }
function get<T, E>(found: Found<T, E>, otherwise: T) -> T { return match found { Found<T, E>::Good(value) => value Found<T, E>::Bad(error) => otherwise }; }

async function main() -> i32 {
    let name = Column<string> { name: "name" };
    let found: Option<User> = await find<User>("users").filter_by(name.eq("Ama")).one();
    match found { Some(user) => echo(user.name) None => echo("none") }
    let user = User { name: "Kofi", age: 4 };
    let pair = swap(Pair<User, list<User>> { first: user, second: [user, user] });
    echo("{len(pair.first)} {pair.second.name}");
    let nested: Pair<Pair<i32, string>, Option<Select<User>>> = Pair<Pair<i32, string>, Option<Select<User>>> { first: Pair<i32, string> { first: 1, second: "x" }, second: Some(find<User>("u")) };
    echo(serialize(nested));
    let good: Found<User, string> = Good(user);
    echo(get(good, user).name);
    return 0;
}
"##)]);
    let expected = "users name = \"Ama\" 10\nAma\n2 Kofi\n{\"first\":{\"first\":1,\"second\":\"x\"},\"second\":{\"table\":\"u\",\"limit\":10,\"wheres\":[]}}\nKofi\n";
    assert_eq!(output, expected);
}

/// Two modules can have a `User` each, and a generic type of both.
#[test]
fn generic_types_work_across_modules() {
    let store = r#"
export struct Box<T> { value: T, label: string = "box" }
struct User { id: i32 }
export function boxed<T>(value: T) -> Box<T> { return Box<T> { value: value }; }
export function open<T>(box: Box<T>) -> T { return box.value; }
export function own() -> i32 { return boxed(User { id: 7 }).open().id; }
"#;
    let main = r#"
grab { Box, boxed, own } from "store";
grab * as store from "store";

struct User { name: string }

function main() -> i32 {
    let box = boxed(User { name: "Ama" });
    let same: store.Box<User> = box;
    let boxes: list<Box<User>> = [box, same];
    echo("{box.open().name} {box.label} {own()} {len(boxes)} {boxes[1].value.name}");
    return 0;
}
"#;
    assert_eq!(run(&[("main.xen", main), ("store.xen", store)]), "Ama box 7 2 Ama\n");
}

#[test]
fn mistakes_show_the_type_as_it_is_written() {
    let types = "struct Pair<A, B> { first: A, second: B }\nstruct User { name: string }\n";
    let wrong = error(&format!(
        "{types}function name(pair: Pair<User, i32>) -> string {{ return pair.first.name; }}\nfunction main() -> i32 {{ echo(name(Pair<User, string> {{ first: User {{ name: \"a\" }}, second: \"b\" }})); return 0; }}\n"
    ));
    assert!(wrong.contains("`Pair<User, i32>`") && wrong.contains("`Pair<User, string>`"), "{wrong}");

    let count = error(&format!("{types}function main() -> i32 {{ let pair: Pair<User> = 1; return 0; }}\n"));
    assert!(count.contains("unknown type `Pair<User>`"), "{count}");

    let endless = error("struct Node<T> { value: T, next: Option<Node<T>> }\nfunction main() -> i32 { let node: Option<Node<i32>> = None; return 0; }\n");
    assert!(endless.contains("contains itself") || endless.contains("recursive"), "{endless}");
}

/// `map`, `filter` and `find` take every type, also those that the runtime has no loop for.
#[test]
fn lists_of_any_type_can_be_mapped_and_filtered() {
    let output = run(&[("main.xen", r#"
struct Big {
    a: float,
    b: Option<string>,
    c: list<i32>,
    d: bool,
    e: tuple<i32, string>,
    f: string
}

function main() -> i32 {
    let items = [
        Big { a: 1.5, b: Some("x"), c: [1], d: true, e: (1, "q"), f: "one" },
        Big { a: 2.5, b: None, c: [], d: false, e: (2, "r"), f: "two" }
    ];
    echo(serialize(items.map(fn(b: Big) -> float => b.a)));
    echo(serialize(items.map(fn(b: Big) -> bool => b.d)));
    echo(serialize(items.map(fn(b: Big) -> Option<string> => b.b)));
    echo(serialize(items.filter(fn(b: Big) -> bool => !b.d)));
    echo(serialize([1.5, 2.5].map(fn(n: float) -> list<float> => [n, n])));
    echo(serialize([1.5, 2.5].filter(fn(n: float) -> bool => n > 2.0)));

    let two = items.find(fn(b: Big) -> bool => b.f == "two");
    let none = items.find(fn(b: Big) -> bool => b.f == "six");
    echo("{two} {none}");
    return 0;
}
"#)]);
    let expected = r#"[1.5,2.5]
[true,false]
["x",null]
[{"a":2.5,"c":[],"d":false,"e":[2,"r"],"f":"two"}]
[[1.5,1.5],[2.5,2.5]]
[2.5]
1 -1
"#;
    assert_eq!(output, expected);
}

/// The type of a loop's variable says what a generic function in the loop is called with.
#[test]
fn loop_variables_have_a_type_in_generic_functions() {
    let output = run(&[("main.xen", r#"
function parts<T>(value: T) -> list<string> { return [serialize(value)]; }

function all<T>(items: list<T>, names: map<string, T>) -> list<string> {
    let mut found: list<string> = [];
    for (item in items) found = found + parts(item);
    for (name, item in names) found = found + parts(name) + parts(item);
    for (let mut i = 0i64; i < 2i64; i = i + 1i64) found = found + parts(i);

    return found;
}

function main() -> i32 {
    echo(serialize(all([1.5], {"a": 2.5})));
    return 0;
}
"#)]);
    assert_eq!(output, "[\"1.5\",\"\\\"a\\\"\",\"2.5\",\"0\",\"1\"]\n");
}

#[test]
fn type_arguments_that_follow_from_others_can_be_left_out() {
    let output = run(&[("main.xen", r#"
grab { name_of } from "std::types";

struct Tag { name: string }
struct Link { id: i32 }

function between<Goal, Middle, Start>(start: Start) -> string {
    return "{name_of<Start>()} {name_of<Middle>()} {name_of<Goal>()}";
}

function main() -> i32 {
    echo("a".between<Tag, Link>());
    echo(between<Tag, Link, i32>(1));
    return 0;
}
"#)]);
    assert_eq!(output, "string Link Tag\ni32 Link Tag\n");
}

/// What is wrong in another package's file is shown there, and once.
#[test]
fn errors_in_another_package_say_its_file() {
    let directory = tempfile::tempdir().unwrap();
    for (name, needs) in [("lib", ""), ("app", "\n[dependencies]\nlib = { path = \"../lib\" }\n")] {
        let root = directory.path().join(name);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("xenith.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2028\"\n{needs}"),
        )
        .unwrap();
    }
    fs::write(
        directory.path().join("lib/src/lib.xen"),
        "export function first<T>(items: list<T>) -> i32 {\n    return items[0];\n}\nexport function same<T>(a: T, b: T) -> list<T> {\n    return [a, b];\n}\nexport function size<T>(items: list<T>) -> i32 {\n    return len(items);\n}\n",
    )
    .unwrap();
    let app = directory.path().join("app");
    let check = |main: &str| {
        fs::write(app.join("src/main.xen"), main).unwrap();
        let [checked, run] = ["check", "run"].map(|command| {
            let output = Command::new(env!("CARGO_BIN_EXE_xenith")).arg(command).current_dir(&app).output().unwrap();
            String::from_utf8_lossy(&output.stderr).into_owned()
        });
        assert_eq!(checked, run);
        checked
    };
    let errors = check("grab { first } from \"lib\";\nfunction main() -> i32 { return first([\"a\"]); }\n");
    assert!(errors.contains("lib.xen:2:") && errors.contains("return items[0];"), "{errors}");

    let errors = check("function twice<T>(item: T) -> T { let x = 1 + true; return item; }\nfunction main() -> i32 { twice(\"a\"); twice(true); return twice(1); }\n");
    assert_eq!(errors.matches("same type").count(), 1, "{errors}");

    let errors = check("grab { same, size } from \"lib\";\nfunction main() -> i32 { return size(same(1, \"a\")); }\n");
    assert!(errors.contains("`b` has to be `i32`, but is `string`"), "{errors}");
    assert!(!errors.contains("cannot infer"), "{errors}");
}

/// A program that names a standard type only through a struct's field still gets the type.
#[test]
fn a_type_that_only_a_field_uses_is_there() {
    let output = run(&[
        ("models.xen", "grab { DateTime } from \"std::time\";\nexport struct Event {\n    at: Option<DateTime> = None\n}\n"),
        ("main.xen", "grab { Event } from \"models\";\nfunction main() -> i32 { echo(serialize([Event {}])); return 0; }\n"),
    ]);
    assert_eq!(output, "[{}]\n");
}

/// What the parts of a tuple and the built-in functions give is known to the generic
/// function that takes it.
#[test]
fn generic_functions_take_the_results_of_built_in_ones() {
    let output = run(&[(
        "main.xen",
        r#"struct Item { name: string }
function show<T>(value: T) -> string { return serialize(value); }
function pair() -> tuple<Item, list<i64>> { return (Item { name: "a" }, [4i64]); }
function name_of(item: Item) -> string { return item.name; }
function main() -> i32 {
    let items = [Item { name: "a" }, Item { name: "b" }];
    let made = pair();
    let first = made[0];
    let end = 3i64;
    echo("{first.show()} {show(made[1])} {show(pair()[1][0])}");
    echo("{show(items.map(name_of))} {show(items.map(fn(item: Item) -> tuple<string, i32> => (item.name, 1)))}");
    echo("{show(items.flat_map(fn(item: Item) -> list<Item> => [item, item]))}");
    let wanted = "b";
    let letters = bytes("ab");
    echo("{show(items.find(fn(item: Item) -> bool => item.name == wanted))} {show(len(items))} {show(contains(items[1].name, wanted))}");
    echo("{show(range(0, 2))} {show(range(0, end))} {show([1, 2].reduce(0, fn(a: i32, b: i32) -> i32 => a + b))}");
    echo("{show(letters.map(fn(byte: i32) -> i32 => byte + 1)[0])}");
    return 0;
}
"#,
    )]);
    let expected = r#"{"name":"a"} [4] 4
["a","b"] [["a",1],["b",1]]
[{"name":"a"},{"name":"a"},{"name":"b"},{"name":"b"}]
1 2 true
[0,1] [0,1,2] 3
98
"#;
    assert_eq!(output, expected);
}

#[test]
fn a_type_that_is_missing_is_shown_at_the_call() {
    let errors = error("function none<T>() -> i32 { return 0; }\nfunction main() -> i32 {\n    return none();\n}\n");
    assert!(errors.contains("main.xen:3:12: "), "{errors}");
}

/// `Fields<T, V>` has the names of the fields of `T`, which the compiler checks.
const LIMITS: &str = r#"grab { Fields } from "std::types";
export type Limits<T> = Fields<T, i64>;
export function limit<T>(value: T, limits: Limits<T>) -> string {
    let mut shown = "";
    for (name, most in limits.values) shown += "{name}={most} ";
    return shown + serialize(value);
}
"#;

#[test]
fn values_for_the_fields_of_a_struct_have_their_names() {
    let output = run(&[
        ("limits.xen", LIMITS),
        ("main.xen", r#"grab { limit, Limits } from "limits";
struct User { name: string, age: i32 = 3 }
struct Box<T> { item: T }
function User::limits() -> Limits<User> { return { age: 9 }; }
function name() -> i64 { return 7; }
function main() -> i32 {
    let user = User { name: "a" };
    let age = 5i64;
    echo(user.limit({ name: 1, age: age }));
    echo(user.limit({ name: name() }));
    echo(user.limit(User::limits()));
    echo(user.limit({}));
    echo(Box<i32> { item: 1 }.limit({ item: 2 }));
    return 0;
}
"#),
    ]);
    let user = r#"{"name":"a","age":3}"#;
    assert_eq!(output, format!("age=5 name=1 {user}\nname=7 {user}\nage=9 {user}\n{user}\nitem=2 {{\"item\":1}}\n"));
}

#[test]
fn mistakes_in_values_for_fields_are_found() {
    let error = |literal: &str| {
        let main = format!("grab {{ limit }} from \"limits\";\nstruct User {{ name: string }}\nfunction main() -> i32 {{\n    User {{ name: \"a\" }}.limit({literal});\n    return 0;\n}}\n");
        let (_directory, output) = build(&[("limits.xen", LIMITS), ("main.xen", &main)]);
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    let misspelled = error("{ nam: 1 }");
    assert!(misspelled.contains("unknown field `nam` of `User`: did you mean `name`?"), "{misspelled}");
    assert!(misspelled.contains("main.xen:4:"), "{misspelled}");
    assert!(error("{ name: 1, name: 2 }").contains("duplicate field `name`"));
    let other = error("{ name: \"x\" }");
    assert!(other.contains("the value for `name` has to be `i64`, but is `string`"), "{other}");
}
