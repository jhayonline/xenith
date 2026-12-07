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
grab { Value, parse, get as get_value, at, as_string, as_float, as_boolean, is_null, create_object, create_array, string_value, integer, float_value, boolean_value, null_value, set, append, length, keys, stringify } from "std::json"
function main() -> i32 {
    let parsed = parse("{{\"items\":[{{\"name\":\"A\\uD83D\\uDE00\",\"score\":3.5}}],\"enabled\":true}}")
    if (len(parsed[1]) != 0) { return 1 }
    let items = get_value(parsed[0], "items")
    if (len(items[1]) != 0) { return 2 }
    let size = length(items[0])
    if (len(size[1]) != 0 || size[0] != 1i64) { return 3 }
    let first = at(items[0], 0i64)
    let name_value = get_value(first[0], "name")
    let name = as_string(name_value[0])
    if (name[0] != "A😀") { return 4 }
    let score_value = get_value(first[0], "score")
    let score = as_float(score_value[0])
    if (score[0] != 3.5) { return 5 }
    let enabled_value = get_value(parsed[0], "enabled")
    if (!as_boolean(enabled_value[0])[0]) { return 6 }
    if (!is_null(null_value())) { return 7 }
    let built_float = float_value(2.25)
    if (len(built_float[1]) != 0 || as_float(built_float[0])[0] != 2.25) { return 8 }
    let built_string = as_string(string_value("quote: \""))
    if (len(built_string[1]) != 0 || built_string[0] != "quote: \"") { return 9 }
    let names = keys(first[0])
    let key_count = length(names[0])
    if (key_count[0] != 2i64) { return 10 }
    let first_key = as_string(at(names[0], 0i64)[0])
    if (first_key[0] != "name") { return 11 }
    let created = create_object()
    let list = create_array()
    let item = integer(2i64)
    let appended = append(list, item)
    let with_items = set(created, "values", appended[0])
    let flag = boolean_value(true)
    let complete = set(with_items[0], "enabled", flag)
    let output = stringify(complete[0])
    if (len(output[1]) != 0) { return 12 }
    let expected = "{{\n  \"values\": [\n    2\n  ],\n  \"enabled\": true\n}}"
    if (output[0] != expected) { return 13 }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_array_replacement_object_removal_and_json_scalar_kinds_work() {
    let source = r#"
grab { Value, parse, at, as_i64, set_at, remove_at, remove, kind, length } from "std::json"
function main() -> i32 {
    let array = parse("[1,2,3]")
    let replacement = parse("9")
    let updated = set_at(array[0], 1i64, replacement[0])
    if (len(updated[1]) != 0) { return 1 }
    let middle = at(updated[0], 1i64)
    if (as_i64(middle[0])[0] != 9i64) { return 2 }
    let shortened = remove_at(updated[0], 1i64)
    if (len(shortened[1]) != 0 || length(shortened[0])[0] != 2i64 || as_i64(at(shortened[0], 1i64)[0])[0] != 3i64) { return 3 }
    if (len(remove_at(shortened[0], 2i64)[1]) == 0) { return 4 }
    let removed = remove(parse("{{\"a\":1,\"b\":2}}")[0], "a")
    if (len(removed[1]) != 0 || length(removed[0])[0] != 1i64) { return 5 }
    if (kind(parse("null")[0])[0] != "null") { return 6 }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_reports_invalid_access_and_decodes_unicode_escapes() {
    let source = r#"
grab { Value, parse, get, as_string } from "std::json"
function main() -> i32 {
    let object = parse("{{\"name\":\"line\\nquote: \\\"\",\"unicode\":\"\\u00e9\"}}")
    let line = get(object[0], "missing")
    if (len(line[1]) == 0) { return 1 }
    let unicode = get(object[0], "unicode")
    let decoded = as_string(unicode[0])
    if (decoded[0] != "é" || len(decoded[1]) != 0) { return 2 }
    let unmatched = as_string(parse("\"\\uD800\"")[0])
    if (len(unmatched[1]) == 0) { return 3 }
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
    let integer_value = parse("  -42 \n")
    let integer_result = as_i64(integer_value[0])
    if (len(integer_value[1]) != 0 || len(integer_result[1]) != 0 || integer_result[0] != -42i64) { return 1 }
    let float_value = parse(" 1.25e2 \t")
    let float_result = as_float(float_value[0])
    if (len(float_value[1]) != 0 || len(float_result[1]) != 0 || float_result[0] != 125.0) { return 2 }
    let bool_value = parse(" true \n")
    let bool_result = as_boolean(bool_value[0])
    if (len(bool_value[1]) != 0 || len(bool_result[1]) != 0 || !bool_result[0]) { return 3 }
    if (len(parse_i64("+1")[1]) == 0 || len(parse_i64("1.0")[1]) == 0) { return 4 }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_only_accepts_replacements_that_are_valid_json() {
    let source = r#"
grab { Value, parse, set } from "std::json"
function main() -> i32 {
    let object = parse("{{}}")
    let invalid: Value = Value { raw: "not-json" }
    let result = set(object[0], "bad", invalid)
    if (len(result[1]) == 0) { return 1 }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_handles_deep_values_and_formatter_depth_consistently() {
    let nested = format!("{}0{}", "[".repeat(120), "]".repeat(120));
    let source = format!(
        r#"
grab {{ Value, parse, stringify }} from "std::json"
function main() -> i32 {{
    let parsed = parse("{nested}")
    if (len(parsed[1]) != 0) {{ return 1 }}
    let formatted = stringify(parsed[0])
    if (len(formatted[1]) != 0) {{ return 2 }}
    return 0
}}
"#
    );
    assert_eq!(run_json_program(&source), 0);

    let deeper = format!("{}0{}", "[".repeat(700), "]".repeat(700));
    let source = format!(
        r#"
grab {{ validate, format }} from "std::json"
function main() -> i32 {{
    if (len(validate("{deeper}")) != 0) {{ return 1 }}
    let formatted = format("{deeper}")
    if (len(formatted[1]) != 0) {{ return 2 }}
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
    if (len(validate("{{}}")) != 0) { return 1 }
    if (len(validate("[1, true, null, \"x\"]")) != 0) { return 2 }
    if (len(validate("01")) == 0) { return 3 }
    if (len(validate("[1,]")) == 0) { return 4 }
    if (len(validate("{{\"a\":1,}}")) == 0) { return 5 }
    if (len(validate("true false")) == 0) { return 6 }
    if (len(validate("\"raw\nnewline\"")) == 0) { return 7 }
    return 0
}
"#;
    assert_eq!(run_json_program(source), 0);
}
