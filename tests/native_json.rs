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
fn std_json_format_lays_out_valid_text_and_reports_the_rest() {
    let nested = format!("{}0{}", "[".repeat(700), "]".repeat(700));
    let source = format!(
        r#"
grab {{ Outcome }} from "std::outcome";
grab {{ JsonError, format }} from "std::json";

function laid_out(text: string) -> string {{
    return match (format(text)) {{
        Pass(lines) => lines
        Fail(error) => error.code == "XEN-JSON" && len(error.help) > 0 ? "help" : "none"
    }};
}}

function main() -> i32 {{
    if (laid_out("not-json") != "help") return 1;
    if (laid_out("[1,2]") != "[\n  1,\n  2\n]") return 2;
    if (len(laid_out("{nested}")) < 1400) return 3;

    return 0;
}}
"#
    );
    assert_eq!(run_json_program(&source), 0);
}

#[test]
fn std_json_escape_quotes_a_text() {
    let source = r#"
grab { escape } from "std::json";

function main() -> i32 {
    if (escape("plain") != "\"plain\"") return 1;
    if (escape("a\"b\n") != "\"a\\\"b\\n\"") return 2;

    return 0;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn a_standard_function_brings_the_types_in_its_signature() {
    let source = r#"
grab { validate } from "std::json";

function valid(text: string) -> bool {
    return match (validate(text)) {
        Pass(value) => true
        Fail(error) => false
    };
}

function main() -> i32 {
    if (valid("42") && !valid("x")) return 0;

    return 1;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn std_json_members_and_items_split_json_into_its_pieces() {
    let source = r#"
grab { members, items } from "std::json";

struct Point {
    x: i32,
    tags: list<string>,
    note: Option<string>,
}

function failure(text: string, array: bool) -> string {
    try {
        if (array) return "{len(items(text))}";

        return "{len(members(text))}";
    } catch (error) {
        return error.message;
    }

    return "";
}

function main() -> i32 {
    let point = Point {
        x: 3,
        tags: ["a", "b c"],
        note: None,
    };
    let fields = members(serialize(point));
    if (len(fields) != 2 || fields["x"] != "3" || fields["tags"] != "[\"a\",\"b c\"]") return 1;

    let tags = items(fields["tags"]);
    if (len(tags) != 2 || deserialize<string>(tags[1]) != "b c") return 2;
    if (len(items(" [ ] ")) != 0 || len(members("{{}}")) != 0) return 3;

    let nested = items("[{{\"a\": [1, 2]}}, null, 1.5, \"x,y\"]");
    if (len(nested) != 4 || nested[0] != "{{\"a\": [1, 2]}}" || nested[3] != "\"x,y\"") return 4;
    if (members(nested[0])["a"] != "[1, 2]") return 5;

    if (failure("[1]", false) != "the JSON is not an object") return 6;
    if (failure("3", true) != "the JSON is not an array") return 7;
    if (failure("[1,", true) != "invalid JSON: expected a complete JSON value") return 8;

    return 0;
}
"#;
    assert_eq!(run_json_program(source), 0);
}

#[test]
fn the_old_way_with_values_is_gone() {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    for name in ["Value", "parse", "get", "as_i64", "as_i64_or_panic", "stringify", "encode"] {
        let source = format!("grab {{ {name} }} from \"std::json\";\nfunction main() -> i32 {{ return 0; }}\n");
        fs::write(&main, source).unwrap();
        let error = match xenith::native::project::load_program(&main) {
            Ok((program, _)) => format!("{:?}", check(&program).err()),
            Err(error) => format!("{error:?}"),
        };
        assert!(error.contains(&format!("does not export `{name}`")), "{name}: {error}");
    }
}
