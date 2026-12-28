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
