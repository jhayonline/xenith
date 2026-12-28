//! What belongs to a type: `User::new()`, `User::find()` and `User::email`, and other names for
//! types: `type PrimaryKey<T> = T;`.

use std::{fs, process::{Command, Output}};

/// A small part of what an ORM does.
const ORM: &str = r##"export type Table = const string;
export type PrimaryKey<T> = T;
export type Unique<T> = T;
export type BelongsTo<T> = T::PrimaryKey;

export struct Select<T> { limit: i32 = 10, wheres: list<string> = [], sample: Option<T> = None }
export struct Condition<T> { sql: string, sample: Option<T> = None }
export struct Create { sql: string }

export function Create::table(name: string) -> Create { return Create { sql: "create table " + name }; }
export function find<T>() -> Select<T> { return Select<T> {}; }
export function find_by_id<T, K>(id: K) -> Select<T> { return Select<T> { wheres: ["id = {id}"] }; }
export function eq<T, V>(field: Field<T, V>, value: V) -> Condition<T> { return Condition<T> { sql: field.name + " = " + serialize(value) }; }
export function filter<T>(query: Select<T>, condition: Condition<T>) -> Select<T> { return Select<T> { wheres: query.wheres + [condition.sql] }; }
export async function one<T>(query: Select<T>) -> Option<T> { return query.sample; }
export function sql<T>(query: Select<T>) -> string { return query.wheres[0]; }
export function save<T>(row: T) -> string { return serialize(row); }
"##;

const MODELS: &str = r#"
grab { Table, PrimaryKey, Unique, BelongsTo } from "orm";

struct User {
    table: Table = "users",
    id: PrimaryKey<i64>,
    email: Unique<string>,
    age: i32
}
struct Post {
    table: Table = "posts",
    id: PrimaryKey<i64>,
    user_id: BelongsTo<User>
}
"#;

fn build(main: &str) -> (tempfile::TempDir, Output) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n").unwrap();
    fs::write(root.join("src/orm.xen"), ORM).unwrap();
    fs::write(root.join("src/main.xen"), main).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_xenith")).arg("build").current_dir(&root).output().unwrap();
    (directory, built)
}

fn run(main: &str) -> String {
    let (directory, built) = build(main);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let output = Command::new(directory.path().join("app/target/host/debug/app")).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// The errors for a `main` with these statements.
fn errors(statements: &str) -> String {
    let (_directory, built) =
        build(&format!("{MODELS}\nfunction main() -> i32 {{ {statements} return 0; }}\n"));
    assert!(!built.status.success(), "expected a build error for {statements}");
    String::from_utf8_lossy(&built.stderr).into_owned()
}

#[test]
fn types_have_functions_and_fields() {
    let output = run(r#"grab { Table, PrimaryKey, Unique, BelongsTo, Create } from "orm";

struct User {
    table: Table = "users",
    id: PrimaryKey<i64>,
    email: Unique<string>,
    age: i32
}
struct Post {
    table: Table = "posts",
    id: PrimaryKey<i64>,
    user_id: BelongsTo<User>
}
struct Point { x: i32, y: i32 }
function Point::origin() -> Point { return Point { x: 0, y: 0 }; }
function Point::at<T>(x: T, y: i32) -> string { return "{x} {y}"; }

async function main() -> i32 {
    let user = User { id: 1i64, email: "ama", age: 3 };
    let id: i64 = user.id + 1i64;
    echo(User::find().filter(User::email.eq("ama@shop.com")).sql());
    echo(User::find_by_id(5).sql());
    echo(User::find().filter(User::age.eq(3)).sql());
    let none = await User::find().one();
    echo(match none { Some(found) => found.email None => "none" });
    let post = Post { id: 1i64, user_id: user.id };
    echo("{Post::user_id.name} {post.user_id + id} {Point::origin().x} {Point::at(7, 2)}");
    echo(Create::table("users").sql);
    echo(user.save());
    return 0;
}
"#);
    let expected = "email = \"ama@shop.com\"\nid = 5\nage = 3\nnone\nuser_id 3 0 7 2\ncreate table users\n{\"id\":1,\"email\":\"ama\",\"age\":3}\n";
    assert_eq!(output, expected);
}

/// The type can be a type parameter, and a name can be used for a type of one's own.
#[test]
fn type_functions_work_in_generic_ones() {
    let output = run(r#"
grab { find, Select, sql } from "orm";

struct Field {
    name: string
}
struct Pair<A, B> {
    first: A,
    second: B
}
type Named<T> = Pair<string, T>;
enum Color { Red, Blue }

function Color::parse(text: string) -> Color { return text == "red" ? Color::Red : Color::Blue; }
function Pair::same<T>(value: T) -> Pair<T, T> { return Pair<T, T> { first: value, second: value }; }
function limit<T>() -> i32 { return T::find().limit; }

function main() -> i32 {
    let named = Named<i32> { first: "a", second: 2 };
    let own = Field { name: "mine" };
    let color = match Color::parse("red") { Color::Red => "red" Color::Blue => "blue" };

    echo("{named.second} {own.name} {color} {Pair::same(4).second} {limit<Field>()} {Field::name.name}");
    return 0;
}
"#);
    assert_eq!(output, "2 mine red 4 10 name\n");
}

#[test]
fn a_whole_number_fits_an_i64_field() {
    let output = run(&format!("{MODELS}\nfunction main() -> i32 {{ echo(Post::user_id.eq(7).sql); return 0; }}\n"));
    assert_eq!(output, "user_id = 7\n");
}

/// A constant field comes from the struct, so JSON neither has it nor changes it.
#[test]
fn a_constant_field_is_not_a_part_of_json() {
    let output = run(&format!(r#"{MODELS}
function main() -> i32 {{
    let user: User = deserialize("{{{{\"table\":\"other\",\"id\":2,\"email\":\"a\",\"age\":3}}}}");

    echo("{{user.table}} {{User::table.name}}");
    echo(serialize(user));
    return 0;
}}
"#));
    assert_eq!(output, "users table\n{\"id\":2,\"email\":\"a\",\"age\":3}\n");
}

#[test]
fn wrong_members_are_refused() {
    let cases = [
        ("User::age.eq(\"old\");", "`value` has to be `i32`, but is `string`"),
        ("User::find().filter(Post::id.eq(1));", "`condition` has to be `Condition<User>`, but is `Condition<Post>`"),
        ("User::nothing();", "`User` has no function `nothing`"),
        ("echo(User::emial.name);", "`User` has no field `emial`"),
        ("let user = User { table: \"x\", id: 1i64, email: \"\", age: 1 };", "field `table` of `User` is constant"),
        ("let user: User = { table: \"x\", id: 1i64, email: \"\", age: 1 };", "field `table` of `User` is constant"),
        ("let mut user = User { id: 1i64, email: \"\", age: 1 }; user.table = \"x\";", "field `table` of `User` is constant"),
        ("let post = Post { id: 1i64, user_id: \"x\" };", "field `user_id` of `Post` expects `i64`, found `string`"),
    ];
    std::thread::scope(|scope| {
        for (statements, expected) in cases {
            scope.spawn(move || {
                let errors = errors(statements);
                assert!(errors.contains(expected), "{statements}: {errors}");
            });
        }
    });
}

#[test]
fn wrong_aliases_and_type_functions_are_refused() {
    let cases = [
        ("type A = B;\ntype B = A;\n", "is made of itself"),
        ("type A = const i32;\nstruct S { a: A }\n", "field `a` of `S` is constant, so it needs a value here"),
        ("type A = i32;\nstruct A { x: i32 }\n", "duplicate type `A`"),
        ("type A<T> = T;\nstruct S { a: A }\n", "`A` has 1 type parameters, but is given 0"),
        ("type Key<T> = T;\ntype Of<T> = T::Key;\nstruct S { x: i32 }\nstruct R { s: Of<S> }\n", "`S` has no field that is a `Key`"),
        ("function Other::x() -> null { }\n", "has to be in the file that declares the type `Other`"),
    ];
    for (declarations, expected) in cases {
        let (_directory, built) = build(&format!("{declarations}function main() -> i32 {{ return 0; }}\n"));
        let errors = String::from_utf8_lossy(&built.stderr);
        assert!(!built.status.success() && errors.contains(expected), "{declarations}: {errors}");
    }
}

/// `T::PrimaryKey` in a generic function is the type of that field once `T` is known.
#[test]
fn a_generic_function_can_name_the_type_of_a_field() {
    let main = |statement: &str| {
        format!(
            r#"{MODELS}
type KeyOf<T> = T::PrimaryKey;
struct Plain {{
    a: i32
}}
struct Reply {{
    table: Table = "replies",
    id: PrimaryKey<string>,
    to: Option<BelongsTo<Post>> = None
}}
function find_by_id<T>(id: KeyOf<T>) -> string {{
    let key: KeyOf<T> = id;

    return serialize(key);
}}
function main() -> i32 {{ {statement} return 0; }}
"#
        )
    };
    let shown = "for (field in fields_of<Reply>()) echo(\"{field.name} {field.aliases[0].name}\");";
    let source = main(&format!("echo(User::find_by_id(5)); echo(Reply::find_by_id(\"a\")); {shown}"));
    let output = run(&format!("grab {{ fields_of }} from \"std::types\";\n{source}"));
    assert_eq!(output, "5\n\"a\"\ntable Table\nid PrimaryKey\nto BelongsTo\n");

    for (statement, message) in [
        ("echo(User::find_by_id(\"x\"));", "argument 1 to `find_by_id` has type `string`, but the parameter expects `i64`"),
        ("echo(Plain::find_by_id(1));", "`Plain` has no field that is a `PrimaryKey`"),
    ] {
        let (_directory, built) = build(&main(statement));
        let errors = String::from_utf8_lossy(&built.stderr);
        assert!(errors.contains(message), "{errors}");
    }
}
