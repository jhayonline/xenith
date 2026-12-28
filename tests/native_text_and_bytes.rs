//! `std::text`, `std::bytes`, and moving between text and bytes.

use std::{fs, path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

fn output(source: &str) -> (String, String) {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn text_becomes_bytes_and_text_again() {
    let source = r#"
grab { from_bytes } from "std::text";
grab { from_list, slice, index_of } from "std::bytes";

function show(data: bytes) -> string {
    return match from_bytes(data) {
        Pass(text) => "text {text}"
        Fail(error) => "{error.code} {error.message}"
    };
}

function main() -> i32 {
    let name = "wörld";
    let data = bytes("hello " + name);
    let nothing = "";
    echo("{len(data)} {data[0]} {len(bytes(nothing))}");
    echo(show(data));
    echo(show(data + bytes("!") + bytes("{name}")));
    echo(show(slice(data, 0, 8)));
    echo(show(from_list([72, 105, 240])));
    let empty: list<i32> = [];
    echo(show(from_list(empty)));

    let mut all = bytes("");
    for (part in ["a", "b", "c"]) all += bytes(part);
    echo(show(all));

    match index_of(data, bytes("w")) {
        Some(at) => echo("at {at}")
        None => echo("nowhere")
    }
    return 0;
}
"#;
    assert_eq!(
        output(source).0,
        "12 104 0\ntext hello wörld\ntext hello wörld!wörld\nXEN-TEXT the bytes are not UTF-8 text\nXEN-TEXT the bytes are not UTF-8 text\ntext \ntext abc\nat 6\n"
    );
}

#[test]
fn bytes_of_a_text_in_quotes_are_those_of_the_text() {
    let source = r#"
grab { from_bytes } from "std::text";

function show(data: bytes) -> null {
    echo(match from_bytes(data) {
        Pass(text) => "{len(data)} {text}"
        Fail(error) => error.message
    });
}

function main() -> i32 {
    let i = 5;

    show(bytes("m{i}"));
    show(bytes("{i}{i + 1}"));
    show(bytes("{{\"a\":{i}}}"));
    show(bytes("{{i}}"));
    show(bytes(raw("{i}\n")));
    show(bytes("a\tb"));
    show("m{i}".bytes());

    return 0;
}
"#;
    assert_eq!(output(source).0, "2 m5\n2 56\n7 {\"a\":5}\n3 {i}\n5 {i}\\n\n3 a\tb\n2 m5\n");
}

#[test]
fn only_utf_8_is_text() {
    let source = r#"
grab { from_bytes } from "std::text";
grab { from_list } from "std::bytes";

function valid(values: list<i32>) -> string {
    return match from_bytes(from_list(values)) {
        Pass(text) => "yes"
        Fail(error) => "no"
    };
}

function main() -> i32 {
    # é, €, 😀, U+10FFFF, and eight letters before a character
    echo(join_all([
        valid([195, 169]), valid([226, 130, 172]), valid([240, 159, 152, 128]),
        valid([244, 143, 191, 191]), valid([97, 97, 97, 97, 97, 97, 97, 97, 195, 169])
    ]));
    # cut off, a stray continuation, overlong, a surrogate, too large, no such byte
    echo(join_all([
        valid([195]), valid([128]), valid([192, 128]), valid([224, 130, 172]), valid([237, 160, 128]),
        valid([244, 144, 128, 128]), valid([240, 143, 128, 128]), valid([255]), valid([97, 97, 97, 97, 97, 97, 97, 195])
    ]));
    return 0;
}

function join_all(parts: list<string>) -> string {
    let mut out = "";
    for (part in parts) out = out + part + " ";
    return out;
}
"#;
    assert_eq!(output(source).0, "yes yes yes yes yes \nno no no no no no no no no \n");
}

#[test]
fn text_is_split_searched_and_cut() {
    let source = r#"
grab { join, split, index_of, index_of_from, slice, trim, starts_with, ends_with, lower, upper, replace } from "std::text";

function place(found: Option<i32>) -> string {
    return match found {
        Some(index) => "{index}"
        None => "none"
    };
}

function yes(value: bool) -> string { return "{value}"; }

function show(parts: list<string>) -> null { echo(join(parts, "|")); }

function main() -> i32 {
    let line = "GET /users/42?full=yes HTTP/1.1";

    show(split(line, " "));
    show(split("a,,b,", ","));
    show(split("", ","));
    let none: list<string> = [];
    show(none);
    show([place(index_of(line, "users")), place(index_of(line, "nope")), place(index_of_from(line, "/", 5)), place(index_of(line, ""))]);
    show([slice(line, 4, 13), slice(line, 0, 0), slice("né", 1, 3)]);
    show([trim("  \t two words \r\n"), trim("   ")]);
    show([yes(starts_with(line, "GET ")), yes(starts_with("a", "ab")), yes(ends_with(line, "1.1")), yes(ends_with("b", "ab"))]);
    show([lower("Content-LENGTH: É@[`"), upper("az-é")]);
    show([replace("a.b.c", ".", ""), replace("aaa", "aa", "b"), replace("x", "y", "z"), replace("..", ".", "<>")]);
    show([yes(contains(line, "users")), yes(line.contains("none")), yes(line.starts_with("GET"))]);
    show(line.split("/"));
    return 0;
}
"#;
    assert_eq!(
        output(source).0,
        "GET|/users/42?full=yes|HTTP/1.1\na||b|\n\n\n5|none|10|0\n/users/42||é\ntwo words|\ntrue|false|true|false\ncontent-length: É@[`|AZ-é\nabc|ba|x|<><>\ntrue|false|true\nGET |users|42?full=yes HTTP|1.1\n"
    );
}

#[test]
fn numbers_are_read_from_text() {
    let source = r#"
grab { parse_i64, parse_float } from "std::text";

function main() -> i32 {
    for (text in ["42", "-7", "+3", "9223372036854775807", "-9223372036854775808", "9223372036854775808", "", "-", "4x", " 4", "0x10"]) {
        echo(match parse_i64(text) {
            Some(number) => "{number}"
            None => "no"
        });
    }
    for (text in ["1.5", "-2e3", "7", ".5", "", ".", "nan", "inf", "0x1p3", "1e999", "1.5 "]) {
        echo(match parse_float(text) {
            Some(number) => "{number}"
            None => "no"
        });
    }
    return 0;
}
"#;
    assert_eq!(
        output(source).0.replace('\n', " "),
        "42 -7 3 9223372036854775807 -9223372036854775808 no no no no no no 1.5 -2000.0 7.0 0.5 no no no no no no no "
    );
}

#[test]
fn ranges_outside_a_value_are_errors_that_can_be_caught() {
    let source = r#"
grab { slice, split, replace } from "std::text";
grab { slice as cut, from_list } from "std::bytes";

function main() -> i32 {
    let text = "aé";
    for (range in [(0, 9), (-1, 1), (2, 1), (0, 2), (2, 3)]) {
        try {
            echo(slice(text, range[0], range[1]));
        } catch (error) {
            echo("{error.code} {error.message}");
        }
        try {
            echo("{len(cut(bytes(text), range[0], range[1]))}");
        } catch (error) {
            echo(error.code);
        }
    }
    try { let parts = split(text, ""); echo("{len(parts)}"); } catch (error) { echo(error.message); }
    try { echo(replace(text, "", "b")); } catch (error) { echo(error.message); }
    try { echo("{len(from_list([1, 256]))}"); } catch (error) { echo(error.message); }
    return 0;
}
"#;
    assert_eq!(
        output(source).0,
        "XEN004 the range is outside the value\nXEN004\nXEN004 the range is outside the value\nXEN004\nXEN004 the range is outside the value\nXEN004\nXEN004 the range cuts a character in two\n2\nXEN004 the range cuts a character in two\n1\nthe separator to split at is empty\nthe text to replace is empty\na byte must be from 0 to 255\n"
    );
}

/// Every text and list made in a long loop is freed again.
#[test]
fn the_tools_do_not_leak() {
    let source = r#"
grab { join, split, slice, trim, lower, replace, from_bytes } from "std::text";
grab { slice as cut } from "std::bytes";

function main() -> i32 {
    let mut total = 0;
    let filler = "0123456789 0123456789 0123456789 0123456789 0123456789 0123456789";
    for (i in range(0, 200000)) {
        let parts = split("{filler} {i}", " ");
        let text = lower(trim(join(parts, " , ")));
        let data = bytes(replace(text, ",", ";")) + bytes(slice(text, 0, 5));
        let back = from_bytes(cut(data, 0, len(data) - 1));
        total += match back {
            Pass(whole) => len(whole)
            Fail(error) => 0
        };
    }
    echo("{total > 0}");
    return 0;
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&check(&program).unwrap(), &object).unwrap();
    link_host(&object, &executable).unwrap();
    // 200,000 rounds make about 200 MB of text.
    // Linux can limit what a program gets, and macOS can say what it used.
    let limited = if cfg!(target_os = "macos") {
        format!("/usr/bin/time -l {} 2>&1", executable.display())
    } else {
        format!("ulimit -v 100000; {}", executable.display())
    };
    let output = Command::new("sh").args(["-c", &limited]).output().unwrap();
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(output.starts_with("true"), "{output}");
    if let Some(line) = output.lines().find(|line| line.contains("maximum resident set size")) {
        let used: u64 = line.split_whitespace().next().unwrap().parse().unwrap();
        assert!(used < 60_000_000, "{line}");
    }
}

#[test]
fn the_types_are_checked() {
    let errors = |body: &str| {
        let source = format!("function main() -> i32 {{ {body} return 0; }}");
        let program = parse(Path::new("main.xen"), &source).unwrap();
        format!("{:?}", check(&program).unwrap_err())
    };
    assert!(errors("let data = bytes(5);").contains("argument 1 to `bytes` has type `i32`"));
    assert!(errors("let data = bytes(\"a\") + \"b\";").contains("numeric operands must have same type"));
    assert!(errors("let found = contains(\"a\", 5);").contains("contains key must be string"));
}
