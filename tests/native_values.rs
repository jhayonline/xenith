//! `Decimal`, `Uuid` and `DateTime`, the rules that they are made with, and `std::types`.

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

#[test]
fn decimals_dates_and_uuids_work_like_other_values() {
    let output = run(&[("main.xen", r##"grab { Decimal } from "std::decimal";
grab { Uuid } from "std::uuid";
grab { DateTime } from "std::time";

struct Product { id: Uuid, price: Decimal, sold: Option<Decimal> = None, made: DateTime }
struct Celsius { degrees: i32 }
function Celsius::add(left: Celsius, right: Celsius) -> Celsius { return Celsius { degrees: left.degrees + right.degrees }; }
function Celsius::to_text(value: Celsius) -> string { return "{value.degrees}C"; }

function total<T>(items: list<T>, start: T) -> T { let mut sum = start; for (item in items) sum = sum + item; return sum; }
function show(price: Decimal) -> null { echo("{price} {price.fixed(2)}"); }

function main() -> i32 {
    let price = Decimal::of("12.50");
    show(price);
    show(price * Decimal::of("3") - Decimal::of("0.005"));
    show(Decimal::of("1") / Decimal::of("3"));
    show(Decimal::of("-2") / Decimal::of("3"));
    show(Decimal::of("0.1") + Decimal::of("0.2"));
    let a = Decimal::of("0.3"); let b = Decimal::of("0.30"); let c = Decimal::of("-9.99");
    echo("{a == b} {a < price} {a >= price} {a != c} {c < a} {-0.005 < 1.0}");
    echo("{c.fixed(1)} ");
    let sum = total([a, b, price], Decimal::whole(1)); echo("{sum} {sum.to_float()}");
    let heat = total([Celsius { degrees: 2 }, Celsius { degrees: 3 }], Celsius { degrees: 1 }); echo("{heat}");
    let id = Uuid::new(); echo("{len(id.to_text())} {id == id} {id != Uuid::new()}");
    let text = "{{\"id\":\"936DA01F-9ABD-4D9D-80C7-02AF85C822A8\",\"price\":12.50,\"sold\":\"3\",\"made\":\"2026-12-28T14:30:00.250+01:00\"}}";
    let product: Product = deserialize(text); echo(serialize(product));
    let made = product.made; let parts = made.parts(); echo("{parts.year} {parts.month} {parts.day} {parts.hour} {parts.weekday} {made.unix()}");
    let next = made.add_days(65); echo("{next} {next > made} {next.seconds_since(made)} {DateTime::now() > made}");
    match DateTime::from_text("2023-02-29") { Some(date) => echo("{date}") None => echo("no such day") }
    match DateTime::from_text("1969-12-31 23:59:59") { Some(date) => echo("{date} {date.unix()}") None => echo("bad") }
    try { let bad: Product = deserialize("{{\"id\":\"x\"}}"); } catch (error) { echo(error.message); }
    try { let bad = price / Decimal::whole(0); } catch (error) { echo(error.message); }
    try { let bad = Decimal::whole(9223372036854775807) + price; } catch (error) { echo(error.message); }
    try { let bad = Decimal::of("1.2.3"); } catch (error) { echo(error.message); }
    return 0;
}
"##)]);
    let expected = r#"12.5 12.50
37.495 37.50
0.333333333333333333 0.33
-0.666666666666666667 -0.67
0.3 0.30
true true false true true true
-10.0 
14.1 14.1
6C
36 true true
{"id":"936da01f-9abd-4d9d-80c7-02af85c822a8","price":"12.5","sold":"3","made":"2026-12-28T13:30:00.25Z"}
2026 12 28 13 1 1798464600
2027-03-03T13:30:00.25Z true 5616000 true
no such day
1969-12-31T23:59:59Z -1
id: expected a Uuid
a decimal can't be divided by zero
the result doesn't fit in a decimal
`1.2.3` is not a decimal number
"#;
    assert_eq!(output, expected);
}

/// The numbers at the edges, and texts that aren't numbers or dates.
#[test]
fn odd_texts_are_refused() {
    let output = run(&[("main.xen", r#"
grab { Decimal } from "std::decimal";
grab { DateTime } from "std::time";

function decimal(text: string) -> string { return match Decimal::from_text(text) { Some(number) => "{number}" None => "no" }; }
function date(text: string) -> string { return match DateTime::from_text(text) { Some(date) => "{date}" None => "no" }; }

function main() -> i32 {
    for (text in ["", "-", ".5", "5.", "1e3", "0", "-0.0", "+7", "007.10", "9223372036854775807", "-9223372036854775808", "9223372036854775808", "0.000000000000000001", "0.0000000000000000001", "1.10000000000000000000000"]) echo(decimal(text));
    for (text in ["2024-02-29", "2026-13-01", "2026-04-31", "2026-1-1", "2026-01-01T24:00", "2026-01-01T10:20", "2026-01-01 10:20:30-0530", "0001-01-01", "2026-01-01T10:20:30.123456789Z", "2026-01-01x"]) echo(date(text));
    return 0;
}
"#)]);
    let expected = "no no no no no 0 0 7 7.1 9223372036854775807 -9223372036854775808 no 0.000000000000000001 no 1.1 \
        2024-02-29T00:00:00Z no 2026-05-01T00:00:00Z no no 2026-01-01T10:20:00Z 2026-01-01T15:50:30Z 0001-01-01T00:00:00Z 2026-01-01T10:20:30.123456Z no";
    let expected = expected.replace("2026-05-01T00:00:00Z", "no");
    assert_eq!(output.split_whitespace().collect::<Vec<_>>().join(" "), expected);
}

#[test]
fn a_function_of_a_type_is_a_method_and_an_operator() {
    let output = run(&[
        ("point.xen", "export struct Point { x: i32, y: i32 }\nexport function Point::add(left: Point, right: Point) -> Point { return Point { x: left.x + right.x, y: left.y + right.y }; }\nexport function Point::compare(left: Point, right: Point) -> i32 { return left.x - right.x; }\nexport function Point::doubled(point: Point) -> Point { return point + point; }\n"),
        ("main.xen", "grab { Point } from \"point\";\nfunction main() -> i32 { let a = Point { x: 1, y: 2 }; let b = a.doubled() + a; echo(\"{b.x} {b.y} {a < b} {b <= a} {a == Point { x: 1, y: 9 }}\"); return 0; }\n"),
    ]);
    assert_eq!(output, "3 6 true false true\n");

    let (_directory, built) = build(&[("main.xen", "struct Point { x: i32 }\nfunction main() -> i32 { let a = Point { x: 1 }; let b = a + a; echo(\"{a}\"); return 0; }\n")]);
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(errors.contains("arithmetic operands require") && errors.contains("`to_text` function"), "{errors}");
}

#[test]
fn a_program_can_read_the_fields_of_a_type() {
    let output = run(&[("orm.xen", r#"grab { fields_of, name_of, id_of, FieldInfo } from "std::types";
export type Table = const string;
export type PrimaryKey<T> = T;
export type BelongsTo<T> = T::PrimaryKey;
export function table_of<T>() -> string {
    for (field in fields_of<T>()) {
        if (len(field.aliases) == 1 && field.aliases[0].name == "Table") return match field.default { Some(text) => deserialize<string>(text) None => "" };
    }
    panic("`{name_of<T>()}` has no field that is a `Table`");
}
export function key_to<T, U>() -> string {
    for (field in fields_of<T>()) {
        for (alias in field.aliases) if (alias.name == "BelongsTo" && alias.arguments[0] == id_of<U>()) return field.name;
    }
    return "none";
}
export function show<T>() -> string { return serialize(fields_of<T>()); }
"#), ("main.xen", r#"grab { Table, PrimaryKey, BelongsTo, key_to } from "orm";
grab { fields_of, AliasInfo } from "std::types";
grab { join } from "std::text";
struct User { table: Table = "users", id: PrimaryKey<i64>, name: Option<string>, age: i32 = 3 }
struct Post { table: Table = "posts", id: PrimaryKey<i64>, user_id: BelongsTo<User> }
struct PostTag { post: PrimaryKey<BelongsTo<Post>>, by: Option<PrimaryKey<BelongsTo<User>>>, count: i32 }
struct Box<T> { value: T }
function main() -> i32 {
    echo("{User::table_of()} {Post::table_of()} {key_to<Post, User>()} {key_to<User, Post>()}");
    echo(User::show());
    for (field in fields_of<PostTag>()) {
        let names = join(field.aliases.map(fn(alias: AliasInfo) -> string => alias.name), " ");
        echo("{field.holds} {names}");
    }
    return 0;
}
"#)]);
    let expected = r#"users posts user_id none
[{"name":"table","holds":"string","aliases":[{"name":"Table","arguments":[]}],"constant":true,"default":"\"users\""},{"name":"id","holds":"i64","aliases":[{"name":"PrimaryKey","arguments":["i64"]}],"constant":false},{"name":"name","holds":"Option<string>","aliases":[],"constant":false},{"name":"age","holds":"i32","aliases":[],"constant":false,"default":"3"}]
i64 PrimaryKey BelongsTo
Option<i64> PrimaryKey BelongsTo
i32 
"#;
    assert_eq!(output, expected);

    let (_directory, built) = build(&[("main.xen", "grab { fields_of } from \"std::types\";\nfunction main() -> i32 { echo(\"{len(fields_of<i32>())}\"); return 0; }\n")]);
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(errors.contains("`fields_of` needs a struct, but is given `i32`"), "{errors}");
}
