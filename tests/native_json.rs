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
fn std_json_parse_returns_outcome_for_valid_and_invalid_input() {
    let source = r#"
grab { Outcome } from "std::outcome";
grab { Value, JsonError, parse } from "std::json";
function has_error_help(source: string) -> bool {
    return match parse(source) {
        Outcome<Value, JsonError>::Pass(value) => false
        Outcome<Value, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}

function main() -> i32 {
    if (has_error_help("not-json") && !has_error_help("true")) { return 0; }
    return 1;
}

"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_get_and_at_return_outcome_for_missing_values() {
    let source = r#"
grab { Outcome } from "std::outcome";
grab { Value, JsonError, parse_or_panic, get, at, kind_or_panic } from "std::json";
function get_works(value: Value) -> bool {
    return match get(value, "name") {
        Outcome<Value, JsonError>::Pass(found) => kind_or_panic(found) == "string"
        Outcome<Value, JsonError>::Fail(error) => false
    };
}
function get_failure_has_help(value: Value) -> bool {
    return match get(value, "missing") {
        Outcome<Value, JsonError>::Pass(found) => false
        Outcome<Value, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function at_failure_has_help(value: Value) -> bool {
    return match at(value, 5i64) {
        Outcome<Value, JsonError>::Pass(found) => false
        Outcome<Value, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function main() -> i32 {
    let object = parse_or_panic("{{\"name\":\"Ada\"}}");
    let array = parse_or_panic("[1]");
    if (get_works(object) && get_failure_has_help(object) && at_failure_has_help(array)) { return 0; }
    return 1;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_scalar_decoders_return_outcome() {
    let source = r#"
grab { Outcome } from "std::outcome";
grab { Value, JsonError, parse_or_panic, as_string, as_i64 } from "std::json";
function number_is_decoded(value: Value) -> bool {
    return match as_i64(value) {
        Outcome<i64, JsonError>::Pass(number) => number == 42i64
        Outcome<i64, JsonError>::Fail(error) => false
    };
}
function string_is_decoded(value: Value) -> bool {
    return match as_string(value) {
        Outcome<string, JsonError>::Pass(text) => text == "Ada"
        Outcome<string, JsonError>::Fail(error) => false
    };
}
function wrong_type_has_help(value: Value) -> bool {
    return match as_i64(value) {
        Outcome<i64, JsonError>::Pass(number) => false
        Outcome<i64, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function main() -> i32 {
    if (number_is_decoded(parse_or_panic("42")) && string_is_decoded(parse_or_panic("\"Ada\"")) && wrong_type_has_help(parse_or_panic("true"))) { return 0; }
    return 1;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_builders_and_traversal_return_outcome() {
    let source = r#"
grab { Outcome } from "std::outcome";
grab { Value, JsonError, parse_or_panic, set, append, length, kind } from "std::json";
function set_rejects_array(value: Value) -> bool {
    return match set(value, "name", parse_or_panic("\"Ada\"")) {
        Outcome<Value, JsonError>::Pass(updated) => false
        Outcome<Value, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function append_rejects_object(value: Value) -> bool {
    return match append(value, parse_or_panic("1")) {
        Outcome<Value, JsonError>::Pass(updated) => false
        Outcome<Value, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function length_rejects_number(value: Value) -> bool {
    return match length(value) {
        Outcome<i64, JsonError>::Pass(count) => false
        Outcome<i64, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function main() -> i32 {
    if (set_rejects_array(parse_or_panic("[]")) && append_rejects_object(parse_or_panic("{{}}")) && length_rejects_number(parse_or_panic("true"))) { return 0; }
    return 1;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_format_and_object_conversion_return_outcome() {
    let source = r#"
grab { Outcome } from "std::outcome";
grab { Value, JsonError, format, object, stringify } from "std::json";
function invalid_format_has_help() -> bool {
    return match format("not-json") {
        Outcome<string, JsonError>::Pass(text) => false
        Outcome<string, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function invalid_object_has_help() -> bool {
    return match object("[]") {
        Outcome<map<string, string>, JsonError>::Pass(value) => false
        Outcome<map<string, string>, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function invalid_value_has_help() -> bool {
    let value: Value = Value { raw: "not-json" };
    return match stringify(value) {
        Outcome<string, JsonError>::Pass(text) => false
        Outcome<string, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function main() -> i32 {
    if (invalid_format_has_help() && invalid_object_has_help() && invalid_value_has_help()) { return 0; }
    return 1;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_traverses_builds_mutates_and_serializes_recursive_values() {
    let source = r#"
grab { Value, parse_or_panic, get_or_panic as get_value, at_or_panic, kind_or_panic, as_string_or_panic, as_float_or_panic, as_boolean_or_panic, is_null_or_panic, create_object, create_array, string_value, integer, float_value_or_panic, boolean_value, null_value, set_or_panic, append_or_panic, length_or_panic, keys_or_panic, stringify_or_panic } from "std::json";
function main() -> i32 {
    let parsed = parse_or_panic("{{\"items\":[{{\"name\":\"A\\uD83D\\uDE00\",\"score\":3.5}}],\"enabled\":true}}");
    let items = get_value(parsed, "items");
    if (length_or_panic(items) != 1i64) { return 1; }
    let first = at_or_panic(items, 0i64);
    if (as_string_or_panic(get_value(first, "name")) != "A😀") { return 2; }
    if (as_float_or_panic(get_value(first, "score")) != 3.5) { return 3; }
    if (!as_boolean_or_panic(get_value(parsed, "enabled"))) { return 4; }
    if (!is_null_or_panic(null_value())) { return 5; }
    if (as_float_or_panic(float_value_or_panic(2.25)) != 2.25) { return 6; }
    if (as_string_or_panic(string_value("quote: \"")) != "quote: \"") { return 7; }
    let names = keys_or_panic(first);
    if (length_or_panic(names) != 2i64 || as_string_or_panic(at_or_panic(names, 0i64)) != "name") { return 8; }
    let created = create_object();
    let list = append_or_panic(create_array(), integer(2i64));
    let with_items = set_or_panic(created, "values", list);
    let complete = set_or_panic(with_items, "enabled", boolean_value(true));
    let output = stringify_or_panic(complete);
    let expected = "{{\n  \"values\": [\n    2\n  ],\n  \"enabled\": true\n}}";
    if (output != expected) { return 9; }
    return 0;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_array_and_object_mutation_work() {
    let source = r#"
grab { Value, parse_or_panic, at_or_panic, as_i64_or_panic, set_at_or_panic, remove_at_or_panic, remove_or_panic, length_or_panic, kind_or_panic } from "std::json";
function main() -> i32 {
    let updated = set_at_or_panic(parse_or_panic("[1,2,3]"), 1i64, parse_or_panic("9"));
    if (as_i64_or_panic(at_or_panic(updated, 1i64)) != 9i64) { return 1; }
    let shortened = remove_at_or_panic(updated, 1i64);
    if (length_or_panic(shortened) != 2i64 || as_i64_or_panic(at_or_panic(shortened, 1i64)) != 3i64) { return 2; }
    let removed = remove_or_panic(parse_or_panic("{{\"a\":1,\"b\":2}}"), "a");
    if (length_or_panic(removed) != 1i64 || kind_or_panic(parse_or_panic("null")) != "null") { return 3; }
    return 0;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_scalar_conversions_follow_json_number_and_whitespace_rules() {
    let source = r#"
grab { Outcome } from "std::outcome";
grab { Value, JsonError, parse_or_panic, as_i64_or_panic, as_float_or_panic, as_boolean_or_panic, i64 as parse_i64 } from "std::json";
function invalid_integer(input: string) -> bool {
    return match parse_i64(input) {
        Outcome<i64, JsonError>::Pass(value) => false
        Outcome<i64, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function main() -> i32 {
    if (as_i64_or_panic(parse_or_panic("  -42 \n")) != -42i64) { return 1; }
    if (as_float_or_panic(parse_or_panic(" 1.25e2 \t")) != 125.0) { return 2; }
    if (!as_boolean_or_panic(parse_or_panic(" true \n"))) { return 3; }
    if (!invalid_integer("+1") || !invalid_integer("1.0")) { return 4; }
    return 0;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_handles_deep_values_and_formatter_consistently() {
    let nested = format!("{}0{}", "[".repeat(700), "]".repeat(700));
    let source = format!(
        r#"
grab {{ Value, parse_or_panic, stringify_or_panic }} from "std::json";
function main() -> i32 {{
    let parsed = parse_or_panic("{nested}");
    let formatted = stringify_or_panic(parsed);
    return 0;
}}
"#
    );
    assert_eq!(run_json_program(&source), 0);
}

#[test]
fn std_json_rejects_incomplete_and_malformed_documents() {
    let source = r#"
grab { Outcome } from "std::outcome";
grab { JsonError, validate } from "std::json";
function invalid(input: string) -> bool {
    return match validate(input) {
        Outcome<null, JsonError>::Pass(value) => false
        Outcome<null, JsonError>::Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0
    };
}
function main() -> i32 {
    if (!invalid("01") || !invalid("[1,]") || !invalid("{{\"a\":1,}}") || !invalid("true false") || !invalid("\"raw\nnewline\"")) { return 1; }
    return 0;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn a_standard_function_brings_the_types_in_its_signature() {
    let source = r#"
grab { i64 as parse_i64 } from "std::json";

function number(text: string) -> i64 {
    return match (parse_i64(text)) {
        Pass(value) => value
        Fail(error) => -1i64
    };
}

function main() -> i32 {
    if (number("42") == 42i64 && number("x") == -1i64) {
        return 0;
    }

    return 1;
}
"#;
    assert_eq!(run_json_program(source), 0);
}
