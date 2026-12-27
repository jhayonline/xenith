//! What a name means is up to the file that uses it. Other modules can have the same
//! name, and the order of imports makes no difference.

use std::{fs, path::Path, process::Command};
use xenith::native::{
    check::check_incremental_with_files,
    codegen::{emit_object, link_host},
    project::load_program,
};

/// What a program of these files writes and its error output, or the messages of the compiler.
fn run(files: &[(&str, &str)]) -> Result<(String, String), String> {
    let directory = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(directory.path().join(name).with_extension("xen"), text).unwrap();
    }
    build_and_run(directory.path(), &directory.path().join("main.xen"))
}

fn build_and_run(directory: &Path, main: &Path) -> Result<(String, String), String> {
    let (program, _) = load_program(main).map_err(|error| error.to_string())?;
    let typed = check_incremental_with_files(&program, None).map_err(|errors| {
        errors.into_iter().map(|error| error.diagnostic.message + "\n").collect::<String>()
    })?;
    let object = directory.join("main.o");
    let executable = directory.join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Ok((text(&output.stdout), text(&output.stderr)))
}

/// Runs the program with the imports of `main` in both orders.
#[track_caller]
fn prints(wanted: &str, imports: [&str; 2], main: &str, modules: &[(&str, &str)]) {
    for imports in [imports, [imports[1], imports[0]]] {
        let source = format!("{}\n{}\n{main}", imports[0], imports[1]);
        let mut files = vec![("main", source.as_str())];
        files.extend(modules);
        match run(&files) {
            Ok((output, _)) => assert_eq!(output, wanted, "with {imports:?}"),
            Err(errors) => panic!("with {imports:?}: {errors}"),
        }
    }
}

const ONE: &str = r#"
export const LIMIT: i32 = 1;
export struct Item {
    a: i32
}
export enum Kind { Small, Odd(i32) }
export function size(n: i32) -> i32 { return n + LIMIT; }
export function make() -> Item { return Item { a: size(0) }; }
export function show(item: Item) -> string { return "one {item.a}"; }
export function kind() -> Kind { return Kind::Odd(5); }
export function kind_of(kind: Kind) -> string {
    return match kind {
        Kind::Small => "small"
        Kind::Odd(n) => "odd {n}"
    };
}
"#;
const TWO: &str = r#"
export const LIMIT: i32 = 2;
export struct Item {
    b: string
}
export enum Kind { Red(string), Small }
export function size(n: i32) -> i32 { return n + LIMIT; }
export function make() -> Item { return Item { b: "x{size(0)}" }; }
export function show(item: Item) -> string { return "two {item.b}"; }
export function kind() -> Kind { return Kind::Red("r"); }
export function kind_of(kind: Kind) -> string {
    return match kind {
        Kind::Red(name) => name
        Kind::Small => "tiny"
    };
}
"#;

#[test]
fn each_module_calls_what_it_imported() {
    prints(
        "1 2\none 1 two x2\nodd 5 r\n1 2\n",
        ["grab { sizes as a, shown as c, kinds as e, limit as g } from \"three\";", "grab { sizes as b, shown as d, kinds as f, limit as h } from \"four\";"],
        "function main() -> i32 { echo(\"{a()} {b()}\"); echo(c() + \" \" + d()); echo(e() + \" \" + f()); echo(\"{g()} {h()}\"); return 0; }",
        &[
            ("one", ONE),
            ("two", TWO),
            ("three", "grab { size, make, show, kind, kind_of, LIMIT } from \"one\";\nexport function sizes() -> i32 { return size(0); }\nexport function shown() -> string { return show(make()); }\nexport function kinds() -> string { return kind_of(kind()); }\nexport function limit() -> i32 { return LIMIT; }\n"),
            ("four", "grab { size, make, show, kind, kind_of, LIMIT } from \"two\";\nexport function sizes() -> i32 { return size(0); }\nexport function shown() -> string { return show(make()); }\nexport function kinds() -> string { return kind_of(kind()); }\nexport function limit() -> i32 { return LIMIT; }\n"),
        ],
    );
}

#[test]
fn a_program_can_have_names_that_modules_have() {
    prints(
        "1 100 2\nmine 7 one 1\n",
        ["grab { make, show as show_one, size as size_one } from \"one\";", "grab { size as size_two } from \"two\";"],
        "struct Item {\n    a: string\n}\nfunction size(n: i32) -> i32 { return 100; }\nfunction show(item: Item) -> string { return \"mine \" + item.a; }\nfunction main() -> i32 { echo(\"{size_one(0)} {size(0)} {size_two(0)}\"); echo(show(Item { a: \"7\" }) + \" \" + show_one(make())); return 0; }",
        &[("one", ONE), ("two", TWO)],
    );
}

#[test]
fn types_of_the_same_name_are_different_types() {
    prints(
        "1 x2\n",
        ["grab { make as first } from \"one\";", "grab { make as second } from \"two\";"],
        "function main() -> i32 { echo(\"{first().a} {second().b}\"); return 0; }",
        &[("one", ONE), ("two", TWO)],
    );
    let errors = run(&[
        ("main", "grab { make } from \"one\";\ngrab { show } from \"two\";\nfunction main() -> i32 { echo(show(make())); return 0; }"),
        ("one", ONE),
        ("two", TWO),
    ])
    .unwrap_err();
    assert!(errors.contains("Item (one)") && errors.contains("Item (two)"), "{errors}");
    assert!(!errors.contains('$'), "{errors}");
    // The main file has no module name to show, so only the other one does.
    let errors = run(&[
        ("main", "grab { make } from \"one\";\nstruct Item {\n    a: i32\n}\nfunction show(item: Item) -> i32 { return item.a; }\nfunction main() -> i32 { return show(make()); }"),
        ("one", ONE),
    ])
    .unwrap_err();
    assert!(errors.contains("`Item (one)`") && errors.contains("`Item`"), "{errors}");
}

#[test]
fn a_type_is_the_same_however_it_was_imported() {
    prints(
        "one 1 9 1\n",
        ["grab * as one from \"one\";", "grab { value, Thing } from \"two\";"],
        "function twice(item: Thing) -> i32 { return one.Item { a: item.a }.a; }\nfunction main() -> i32 { let made = Thing { a: 9 }; echo(one.show(one.make()) + \" {value(made)} {twice(one.make())}\"); return 0; }",
        &[
            ("one", ONE),
            ("two", "grab { Item as Thing } from \"one\";\nexport function value(item: Thing) -> i32 { return item.a; }\n"),
        ],
    );
}

#[test]
fn types_of_a_module_go_by_its_name() {
    prints(
        "one 4 one 1 one 7 true\n",
        ["grab * as one from \"one\";", "grab { LIMIT } from \"two\";"],
        "struct Held {\n    items: list<one.Item> = []\n}\nfunction first(held: Held) -> one.Item { return held.items[0]; }\nfunction less(a: bool, b: bool) -> bool { return a && b; }\nfunction main() -> i32 {\n    let held = Held { items: [one.Item { a: 4 }] };\n    let maybe: Option<one.Item> = Some(one.make());\n    let kept = match maybe { Some(item) => item.show() None => \"none\" };\n    let read = json_decode<one.Item>(\"{{\\\"a\\\": 7}}\");\n    let a = 1;\n    echo(first(held).show() + \" \" + kept + \" \" + read.show() + \" {less(a < read.a, read.a > (LIMIT))}\");\n    return 0;\n}",
        &[("one", ONE), ("two", TWO)],
    );
}

#[test]
fn built_in_names_can_be_used_for_other_things() {
    prints(
        "77 77 3 2\nann\n",
        ["grab { count } from \"one\";", "grab { LIMIT } from \"two\";"],
        "struct User {\n    name: string\n}\nfunction len(user: User) -> i32 { return 77; }\nfunction text(user: User) -> string { return user.name; }\nfunction main() -> i32 {\n    let user = User { name: \"ann\" };\n    echo(\"{len(user)} {user.len()} {user.name.len()} {count([1, 2])}\");\n    let text = text(user);\n    echo(text);\n    return 0;\n}",
        &[
            ("one", "export function count(items: list<i32>) -> i32 { let text = \"x\"; return len(items); }"),
            ("two", TWO),
        ],
    );
}

#[test]
fn a_method_belongs_to_the_type_before_the_dot() {
    prints(
        "one 1 two x2\none 1two x2\n",
        ["grab { make as first } from \"one\";", "grab { make as second } from \"two\";"],
        "function main() -> i32 {\n    let a = first();\n    let b = second();\n    echo(a.show() + \" \" + b.show());\n    echo(first().show() + second().show());\n    return 0;\n}",
        &[("one", ONE), ("two", TWO)],
    );
    // A list has the functions for lists that the module of its elements exports.
    prints(
        "2 items\n",
        ["grab { Item } from \"one\";", "grab { Kind } from \"two\";"],
        "function main() -> i32 { echo([Item { a: 1 }, Item { a: 2 }].total()); return 0; }",
        &[
            ("one", "export struct Item {\n    a: i32\n}\nexport function total(items: list<Item>) -> string { return \"{len(items)} items\"; }"),
            ("two", TWO),
        ],
    );
    // A function that changes the value before the dot.
    prints(
        "3 5\n",
        ["grab { Counter } from \"one\";", "grab { Meter } from \"two\";"],
        "function main() -> i32 { let mut a = Counter { n: 1 }; let mut b = Meter { n: 1 }; a.add(2); b.add(2); echo(\"{a.n} {b.n}\"); return 0; }",
        &[
            ("one", "export struct Counter {\n    n: i32\n}\nexport function add(mut counter: Counter, n: i32) -> null { counter.n += n; }"),
            ("two", "export struct Meter {\n    n: i32\n}\nexport function add(mut meter: Meter, n: i32) -> null { meter.n += n * 2; }"),
        ],
    );
    // One that this file has comes before that of the type's module.
    prints(
        "mine\n",
        ["grab { make } from \"one\";", "grab { Item } from \"one\";"],
        "function show(item: Item) -> string { return \"mine\"; }\nfunction main() -> i32 { echo(make().show()); return 0; }",
        &[("one", ONE)],
    );
}

#[test]
fn a_variable_hides_a_function_only_if_it_can_be_called() {
    prints(
        "11 3\n9\n",
        ["grab { size } from \"one\";", "grab { apply } from \"two\";"],
        "function main() -> i32 {\n    let first = size(10);\n    let size = 2;\n    echo(\"{first} {size(size)}\");\n    let twice = fn(n: i32) -> i32 { return n * 3; };\n    echo(\"{apply(twice)}\");\n    return 0;\n}\nfunction twice(n: i32) -> i32 { return n * 2; }",
        &[
            ("one", ONE),
            ("two", "function size<T>(value: T) -> T { return value; }\nexport function apply(size: fn(i32) -> i32) -> i32 { return size(3); }"),
        ],
    );
}

#[test]
fn generic_functions_keep_the_names_of_their_module() {
    prints(
        "one 1/1 two x2/2\n",
        ["grab { wrap as first } from \"three\";", "grab { wrap as second } from \"four\";"],
        "function main() -> i32 { echo(first<i32>(0) + \" \" + second<i32>(0)); return 0; }",
        &[
            ("one", ONE),
            ("two", TWO),
            ("three", "grab { size, make, show } from \"one\";\nfunction pair<T>(value: T) -> list<T> { return [value]; }\nexport function wrap<T>(value: T) -> string { let all = pair(value); return show(make()) + \"/{len(all) * size(0)}\"; }\n"),
            ("four", "grab { size, make, show } from \"two\";\nfunction pair<T>(value: T) -> list<T> { return [value]; }\nexport function wrap<T>(value: T) -> string { let all = pair(value); return show(make()) + \"/{len(all) * size(0)}\"; }\n"),
        ],
    );
}

#[test]
fn a_name_that_was_not_imported_is_an_error() {
    let modules = [("one", ONE)];
    let refuse = |main: &str, message: &str| {
        let mut files = vec![("main", main)];
        files.extend(modules);
        let errors = run(&files).map(|_| String::new()).unwrap_or_else(|errors| errors);
        assert!(errors.contains(message), "{main}: {errors:?}");
        assert!(!errors.contains('$'), "{errors}");
    };
    refuse("grab { make } from \"one\";\nfunction main() -> i32 { return size(1); }", "unknown function `size`");
    refuse("grab { make } from \"one\";\nfunction main() -> i32 { let n = 1; return n.size(); }", "no function `size` for `i32`");
    refuse("grab { make } from \"one\";\nfunction main() -> i32 { let item: Item = make(); return 0; }", "unknown type `Item`");
    refuse("grab { make } from \"one\";\nfunction main() -> i32 { return LIMIT; }", "unknown name `LIMIT`");
    refuse("grab { size, size } from \"one\";\nfunction main() -> i32 { return 0; }", "ambiguous imported name `size`");
    refuse("grab * as one from \"one\";\nfunction main() -> i32 { return one.nothing(); }", "`one` has no function `nothing`");
}

#[test]
fn errors_name_functions_as_they_are_written() {
    let (_, error) = run(&[
        ("main", "grab { outer } from \"one\";\nfunction main() -> i32 { return outer(); }"),
        ("one", "function inner(items: list<i32>) -> i32 { return items[9]; }\nexport function outer() -> i32 { let mut rows = [1]; rows[0] = 2; return inner(rows); }"),
    ])
    .unwrap_or_else(|errors| panic!("{errors}"));
    assert!(error.contains(" in inner at "), "{error}");
}
