//! `reduce(list, start, callback)`: what it has so far may be of any type, and need not be
//! the type of the elements.

use std::{fs, path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

fn lines(source: &str) -> Vec<String> {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap_or_else(|error| panic!("{error}"));
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect()
}

/// What is wrong with a `main` of these statements.
fn errors(body: &str) -> Vec<String> {
    let source = format!("function main() -> i32 {{ {body} return 0; }}");
    let program = match parse(Path::new("main.xen"), &source) {
        Ok(program) => program,
        Err(errors) => return errors.into_iter().map(|error| error.message).collect(),
    };
    check(&program).err().unwrap_or_default().into_iter().map(|error| error.message).collect()
}

fn assert_error(body: &str, fragment: &str) {
    let found = errors(body);
    assert!(found.iter().any(|message| message.contains(fragment)), "{body}: {found:?}");
}

#[test]
fn reduce_takes_any_types() {
    let output = lines(
        r#"
struct Item {
    name: string,
    price: f64,
    count: u8,
}

struct Total {
    items: i32,
    cost: f64,
}

function add(total: Total, item: Item) -> Total {
    return Total {
        items: total.items + i32(item.count),
        cost: total.cost + item.price * f64(item.count),
    };
}

function main() -> i32 {
    let items = [
        Item {
            name: "pen",
            price: 1.5,
            count: 2,
        },
        Item {
            name: "book",
            price: 12.25,
            count: 1,
        },
    ];

    let cost = reduce(items, 0.0, fn(sum: f64, item: Item) -> f64 => sum + item.price * f64(item.count));
    let names = reduce(items, "", fn(text: string, item: Item) -> string => text + item.name + " ");
    let count = reduce(items, 0, fn(sum: u8, item: Item) -> u8 => sum + item.count);
    let total = reduce(items, Total { items: 0, cost: 0.0 }, add);
    echo("{cost} {names}| {count} {total.items} {total.cost}");

    let sum = reduce([1, 2, 3], 0, fn(a: i32, b: i32) -> i32 => a + b);
    let wide = [1u64, 2, 3].reduce(10, fn(a: u64, b: u64) -> u64 => a * b);
    let longest = reduce(["a", "abc", "ab"], 0, fn(most: i32, text: string) -> i32 => len(text) > most ? len(text) : most);
    let lengths = reduce(["a", "abc"], [0], fn(all: list<i32>, text: string) -> list<i32> => append(all, len(text)));
    let letters = reduce(['h', 'e', 'y'], 0u32, fn(sum: u32, letter: char) -> u32 => sum + u32(letter));
    let any = reduce([1.5, -2.0], false, fn(found: bool, value: f64) -> bool => found || value < 0.0);
    echo("{sum} {wide} {longest} {serialize(lengths)} {letters} {any}");

    return 0;
}
"#,
    );
    assert_eq!(output, ["15.25 pen book | 3 3 15.25", "6 60 3 [0,1,3] 326 true"]);
}

#[test]
fn a_reduce_callback_of_the_wrong_shape_is_explained() {
    assert_error(
        "let joined = reduce([1, 2], \"\", fn(a: string, b: string) -> string => a + b);",
        "reduce callback must take what it has so far and an element, and return the same as it took: `fn(string, i32) -> string`",
    );
    assert_error(
        "let total = reduce([1, 2], 0, fn(a: i32, b: i32) -> i64 => i64(a + b));",
        "`fn(i32, i32) -> i32`",
    );
}
