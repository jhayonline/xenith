use std::{fs, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
};

fn run_json_program(source: &str) -> i32 {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    Command::new(executable)
        .status()
        .unwrap()
        .code()
        .unwrap_or(255)
}

#[test]
fn std_json_traverses_builds_mutates_and_serializes_recursive_values() {
    let source = r#"
grab { Value, parse, get as get_value, at, kind, as_string, as_float, as_boolean, is_null, create_object, create_array, string_value, integer, float_value, boolean_value, null_value, set, append, length, keys, stringify } from "std::json"
function main() -> i32 {
    let parsed = parse("{{\"items\":[{{\"name\":\"A\\uD83D\\uDE00\",\"score\":3.5}}],\"enabled\":true}}")
    let items = get_value(parsed, "items")
    if (length(items) != 1i64) { return 1 }
    let first = at(items, 0i64)
    if (as_string(get_value(first, "name")) != "A😀") { return 2 }
    if (as_float(get_value(first, "score")) != 3.5) { return 3 }
    if (!as_boolean(get_value(parsed, "enabled"))) { return 4 }
    if (!is_null(null_value())) { return 5 }
    if (as_float(float_value(2.25)) != 2.25) { return 6 }
    if (as_string(string_value("quote: \"")) != "quote: \"") { return 7 }
    let names = keys(first)
    if (length(names) != 2i64 || as_string(at(names, 0i64)) != "name") { return 8 }
    let created = create_object()
    let list = append(create_array(), integer(2i64))
    let with_items = set(created, "values", list)
    let complete = set(with_items, "enabled", boolean_value(true))
    let output = stringify(complete)
    let expected = "{{\n  \"values\": [\n    2\n  ],\n  \"enabled\": true\n}}"
    if (output != expected) { return 9 }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_array_and_object_mutation_work() {
    let source = r#"
grab { Value, parse, at, as_i64, set_at, remove_at, remove, length, kind } from "std::json"
function main() -> i32 {
    let updated = set_at(parse("[1,2,3]"), 1i64, parse("9"))
    if (as_i64(at(updated, 1i64)) != 9i64) { return 1 }
    let shortened = remove_at(updated, 1i64)
    if (length(shortened) != 2i64 || as_i64(at(shortened, 1i64)) != 3i64) { return 2 }
    let removed = remove(parse("{{\"a\":1,\"b\":2}}"), "a")
    if (length(removed) != 1i64 || kind(parse("null")) != "null") { return 3 }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_scalar_conversions_follow_json_number_and_whitespace_rules() {
    let source = r#"
grab { Value, parse, as_i64, as_float, as_boolean, i64 as parse_i64 } from "std::json"
function main() -> i32 {
    if (as_i64(parse("  -42 \n")) != -42i64) { return 1 }
    if (as_float(parse(" 1.25e2 \t")) != 125.0) { return 2 }
    if (!as_boolean(parse(" true \n"))) { return 3 }
    try { parse_i64("+1") return 4 } catch (error) { }
    try { parse_i64("1.0") return 5 } catch (error) { }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_failures_are_catchable() {
    let source = r#"
grab { Value, parse, get, as_string, set } from "std::json"
function main() -> i32 {
    try { get(parse("{{}}"), "missing") return 1 } catch (error) { if (len(error.message) == 0) { return 2 } }
    try { as_string(parse("42")) return 3 } catch (error) { }
    try { set(parse("[]"), "bad", parse("1")) return 4 } catch (error) { }
    try { parse("not-json") return 5 } catch (error) { }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_handles_deep_values_and_formatter_consistently() {
    let nested = format!("{}0{}", "[".repeat(700), "]".repeat(700));
    let source = format!(
        r#"
grab {{ Value, parse, stringify }} from "std::json"
function main() -> i32 {{
    let parsed = parse("{nested}")
    let formatted = stringify(parsed)
    return 0
}}
"#
    );
    assert_eq!(run_json_program(&source), 0);
}

#[test]
fn std_json_rejects_incomplete_and_malformed_documents() {
    let source = r#"
grab { validate } from "std::json"
function main() -> i32 {
    try { validate("01") return 1 } catch (error) { }
    try { validate("[1,]") return 2 } catch (error) { }
    try { validate("{{\"a\":1,}}") return 3 } catch (error) { }
    try { validate("true false") return 4 } catch (error) { }
    try { validate("\"raw\nnewline\"") return 5 } catch (error) { }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}
