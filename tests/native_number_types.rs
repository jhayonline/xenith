//! The sized numbers `i8` to `i128`, `u8` to `u128`, `f32` and `f64`, and `char`. A value
//! that its type can't hold is an error, and two types never mix.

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
fn every_size_holds_its_smallest_and_largest_value() {
    let source = r#"
function main() -> i32 {
    let a: i8 = -128;
    let b: i8 = 127;
    let c: i16 = -32768;
    let d: i16 = 32767;
    let e: i64 = -9223372036854775808;
    let f: i128 = -170141183460469231731687303715884105728;
    let g: i128 = 170141183460469231731687303715884105727;
    echo("{a} {b} {c} {d} {e}");
    echo("{f} {g}");

    let h: u8 = 255;
    let i: u16 = 65535;
    let j: u32 = 4294967295;
    let k: u64 = 18446744073709551615;
    let l: u128 = 340282366920938463463374607431768211455;
    echo("{h} {i} {j} {k}");
    echo("{l}");
    echo("{255u8} {-1i8} {0xffu8} {0b101i16} {7u64} {1i128} {2u128} {0xffffffffffffffffu64}");

    return 0;
}
"#;
    assert_eq!(
        lines(source),
        [
            "-128 127 -32768 32767 -9223372036854775808",
            "-170141183460469231731687303715884105728 170141183460469231731687303715884105727",
            "255 65535 4294967295 18446744073709551615",
            "340282366920938463463374607431768211455",
            "255 -1 255 5 7 1 2 18446744073709551615",
        ]
    );
}

#[test]
fn arithmetic_and_comparison_work_in_every_size() {
    let source = r#"
function sum(values: list<u8>) -> u32 {
    let mut total: u32 = 0;
    for (value in values) total = total + u32(value);

    return total;
}

function main() -> i32 {
    let a: u8 = 200;
    let b: u8 = 55;
    let c: i8 = -100;
    let d: i16 = 300;
    let e: u32 = 4000000000;
    let f: u64 = 18000000000000000000;
    echo("{a + b} {a - b} {b * 4} {a / b} {c - 28} {d * 100} {e / 3} {f / 7 + 1}");
    echo("{a > b} {c < 0} {e > 2147483648} {f >= 18000000000000000000} {a == 200} {b != 55}");

    let wide: i128 = 170141183460469231731687303715884105727;
    let most: u128 = 340282366920938463463374607431768211455;
    echo("{wide / 3 - 1} {-wide} {wide * -1 - 1}");
    echo("{most / 2 + 1} {most - most} {most > 1} {wide < 0} {-wide < 0} {wide == wide}");
    echo("{sum([1, 2, 250])}");

    return 0;
}
"#;
    assert_eq!(
        lines(source),
        [
            "255 145 220 3 -128 30000 1333333333 2571428571428571429",
            "true true true true true false",
            "56713727820156410577229101238628035241 -170141183460469231731687303715884105727 -170141183460469231731687303715884105728",
            "170141183460469231731687303715884105728 0 true false true true",
            "253",
        ]
    );
}

#[test]
fn a_result_that_does_not_fit_stops_the_program() {
    let source = r#"
function attempt(kind: i32) -> string {
    let top: u8 = 255;
    let low: i8 = -128;
    let zero: u32 = 0;
    let big: u64 = 18446744073709551615;
    let most: u128 = 340282366920938463463374607431768211455;
    let wide: i128 = 170141183460469231731687303715884105727;
    let negative = -1;
    let nothing = 0.0;

    if (kind == 0) return "{top + 1}";
    if (kind == 1) return "{low - 1}";
    if (kind == 2) return "{-low}";
    if (kind == 3) return "{zero - 1}";
    if (kind == 4) return "{big + 1}";
    if (kind == 5) return "{big * 2}";
    if (kind == 6) return "{most + 1}";
    if (kind == 7) return "{most * 2}";
    if (kind == 8) return "{wide + 1}";
    if (kind == 9) return "{(-wide - 1) / -1}";
    if (kind == 10) return "{top / u8(zero)}";
    if (kind == 11) return "{most / u128(zero)}";
    if (kind == 12) return "{u8(negative)}";
    if (kind == 13) return "{u8(i32(top) + 1)}";
    if (kind == 14) return "{i32(big)}";
    if (kind == 15) return "{i64(big)}";
    if (kind == 16) return "{i128(most)}";
    if (kind == 17) return "{u128(negative)}";
    if (kind == 18) return "{u16(most)}";
    if (kind == 19) return "{u64(-1.0)}";
    if (kind == 20) return "{i64(10000000000000000000.0)}";
    if (kind == 21) return "{i32(nothing / nothing)}";
    if (kind == 22) return "{u128(-1.0)}";
    if (kind == 23) return "{char(55296)}";
    if (kind == 24) return "{char(1114112)}";

    return "fine";
}

function main() -> i32 {
    let mut kind = 0;
    while (kind < 26) {
        try {
            echo(attempt(kind));
        } catch (problem) {
            echo("{kind} {problem.code}");
        }
        kind = kind + 1;
    }

    return 0;
}
"#;
    let mut expected: Vec<String> = (0..25)
        .map(|kind| match kind {
            10 | 11 => format!("{kind} XEN003"),
            23 | 24 => format!("{kind} XEN019"),
            _ => format!("{kind} XEN017"),
        })
        .collect();
    expected.push("fine".into());
    assert_eq!(lines(source), expected);
}

#[test]
fn numbers_convert_between_every_size() {
    let source = r#"
function main() -> i32 {
    let small: i8 = -5;
    let byte: u8 = 250;
    let big: u64 = 18446744073709551615;
    let most: u128 = 340282366920938463463374607431768211455;
    echo("{i64(small)} {i128(small)} {u16(byte)} {i16(byte)} {u128(big)} {u64(most / 18446744073709551616)}");
    echo("{f64(big)} {f64(most)} {f32(byte)} {f64(small)} {f64(i128(small))}");
    echo("{u8(255.9)} {i8(-128.9)} {u64(1.5)} {i128(-2.5)} {u128(150000000000000000000.0)}");
    echo("{f64(0.5f32)} {f32(0.25)} {i32(2.5f32)} {u8(7)} {i64(9000000000)}");

    return 0;
}
"#;
    assert_eq!(
        lines(source),
        [
            "-5 -5 250 250 18446744073709551615 18446744073709551615",
            "1.8446744073709552e+19 3.402823669209385e+38 250.0 -5.0 -5.0",
            "255 -128 1 -2 150000000000000000000",
            "0.5 0.25 2 7 9000000000",
        ]
    );
}

#[test]
fn an_f32_is_a_single_precision_number() {
    let source = r#"
struct Color {
    red: f32,
    green: f32,
}

function half(value: f32) -> f32 {
    return value / 2.0;
}

function main() -> i32 {
    let third = 1.0f32 / 3.0;
    let double = 1.0 / 3.0;
    let color = Color {
        red: 0.1,
        green: 1.0,
    };
    echo("{third} {double} {half(0.5)} {color.red} {color.green} {-third < 0.0} {third == third}");

    let shades: list<f32> = [0.5, 1.5];
    let mut total: f32 = 0.0;
    for (shade in shades) total = total + shade * 2.0;
    echo("{total} {16777217.0f32} {f64(0.1f32) == 0.1}");

    return 0;
}
"#;
    assert_eq!(
        lines(source),
        ["0.33333334 0.3333333333333333 0.25 0.1 1.0 true true", "4.0 16777216.0 false"]
    );
}

#[test]
fn a_char_is_one_unicode_character() {
    let source = r#"grab { chars, from_chars } from "std::text";

struct Key {
    letter: char,
    count: u8,
}

function next(letter: char) -> char {
    return char(u32(letter) + 1);
}

function main() -> i32 {
    let fire = '🔥';
    let key = Key {
        letter: 'é',
        count: 2,
    };
    let quote = '\'';
    let double = '"';
    let slash = '\\';
    let escaped = '\u{1F525}';
    echo("{'a'} {fire} {key.letter} {quote} {double} {slash} {escaped} {u32('\n')} {u32('\t')} {u32('\0')}");
    echo("{u32('a')} {u32(fire)} {char(233)} {next('a')} {i64('z')} {u8('A')}");
    echo("{'a' < 'b'} {fire == '🔥'} {'a' != 'a'} {'z' >= 'a'}");

    let word = chars("héllo 🔥");
    let mut codes: list<u32> = [];
    for (letter in word) codes = append(codes, u32(letter));
    echo("{len(word)} {word[1]} {word[6]} {codes[0]} {codes[6]} {from_chars(word)}");

    let mut shouted: list<char> = [];
    for (letter in chars("abc")) shouted = append(shouted, char(u32(letter) - 32));
    let nothing = chars("");
    echo("{from_chars(shouted)} {len(nothing)} {from_chars(nothing)}|");

    return 0;
}
"#;
    assert_eq!(
        lines(source),
        [
            "a 🔥 é ' \" \\ 🔥 10 9 0",
            "97 128293 é b 122 65",
            "true true false true",
            "7 é 🔥 104 128293 héllo 🔥",
            "ABC 0 |",
        ]
    );
}

#[test]
fn the_new_types_go_through_json() {
    let source = r#"
struct Reading {
    id: u16,
    level: i8,
    weight: f32,
    seen: u64,
    sign: char,
    total: u128,
    debt: i128,
    tags: list<u8>,
}

function read(text: string) -> string {
    try {
        return serialize(deserialize<Reading>(text));
    } catch (problem) {
        return problem.message;
    }
}

function main() -> i32 {
    let reading = Reading {
        id: 65535,
        level: -3,
        weight: 2.5,
        seen: 18446744073709551615,
        sign: '"',
        total: 340282366920938463463374607431768211455,
        debt: -170141183460469231731687303715884105728,
        tags: [0, 255],
    };
    let text = serialize(reading);
    echo(text);
    echo(read(text));
    echo(read("{{\"id\":65536,\"level\":0,\"weight\":1,\"seen\":0,\"sign\":\"a\",\"total\":0,\"debt\":0,\"tags\":[]}}"));
    echo(read("{{\"id\":1,\"level\":-129,\"weight\":1,\"seen\":0,\"sign\":\"a\",\"total\":0,\"debt\":0,\"tags\":[]}}"));
    echo(read("{{\"id\":1,\"level\":0,\"weight\":1,\"seen\":-1,\"sign\":\"a\",\"total\":0,\"debt\":0,\"tags\":[]}}"));
    echo(read("{{\"id\":1,\"level\":0,\"weight\":1,\"seen\":0,\"sign\":\"ab\",\"total\":0,\"debt\":0,\"tags\":[]}}"));
    echo(read("{{\"id\":1,\"level\":0,\"weight\":1,\"seen\":0,\"sign\":\"a\",\"total\":340282366920938463463374607431768211456,\"debt\":0,\"tags\":[]}}"));
    echo(read("{{\"id\":1,\"level\":0,\"weight\":1,\"seen\":0,\"sign\":\"a\",\"total\":0,\"debt\":0,\"tags\":[256]}}"));

    return 0;
}
"#;
    let whole = r#"{"id":65535,"level":-3,"weight":2.5,"seen":18446744073709551615,"sign":"\"","total":340282366920938463463374607431768211455,"debt":-170141183460469231731687303715884105728,"tags":[0,255]}"#;
    let found = lines(source);
    assert_eq!(found[0], whole);
    assert_eq!(found[1], whole);
    assert_eq!(
        found[2..],
        [
            "id: the number doesn't fit in a u16",
            "level: the number doesn't fit in an i8",
            "seen: the number doesn't fit in a u64",
            "sign: expected a single character",
            "total: the number doesn't fit in a u128",
            "tags[0]: the number doesn't fit in a u8",
        ]
    );
}

#[test]
fn two_number_types_never_mix() {
    assert_error("let a: u8 = 1; let b: i32 = 2; let c = a + b;", "one is `u8` and the other `i32`");
    assert_error("let a: u8 = 1; let b: u16 = 2; let c = a < b;", "one is `u8` and the other `u16`");
    assert_error("let a: f32 = 1.5; let b = a + 2.0f64;", "one is `f32` and the other `f64`");
    assert_error("let a: i64 = 1; let b: i128 = a;", "expected `i128`");
    assert_error("let a = 'a'; let b: u32 = a;", "expected `u32`");
    assert_error("let a = 'a' + 'b';", "arithmetic operands require integers");
    assert_error("let a: i32 = 1.5;", "expected `i32`");
    assert_error("let a: f32 = 1;", "expected `f32`");
    assert!(errors("let a: u8 = 1; let b: i32 = 2; let c = i32(a) + b; let d = a + u8(b);").is_empty());
}

#[test]
fn a_literal_takes_the_type_of_its_place_and_has_to_fit() {
    assert!(errors("let a: u8 = 255; let b: i8 = -128; let c: u64 = 1 + 2; let d: f32 = 1.5; let e = [1u8, 2, 3];").is_empty());
    assert_error("let a: u8 = 256;", "`256` does not fit in `u8`, which holds 0 to 255");
    assert_error("let a: u8 = -1;", "`-1` does not fit in `u8`");
    assert_error("let a: i8 = 128;", "`128` does not fit in `i8`, which holds -128 to 127");
    assert_error("let a: u8 = 1; let b = a + 1000;", "`1000` does not fit in `u8`");
    assert_error("let a: i8 = 100 + 100;", "integer overflow");
    assert_error("let a: u64 = 18446744073709551616;", "does not fit in `u64`");
    assert_error("let a = 340282366920938463463374607431768211456;", "integer literal out of range");
    assert_error("let a = 256u8;", "u8 integer literal out of range");
    assert_error("let a = u8(300);", "`300` does not fit in `u8`");
    assert_error("let a: u8 = 1; let b = -a;", "unary `-` on a `u8`");
    assert_error("let a: u8 = 4; let b = a / 0;", "division by zero");
}

#[test]
fn plain_literals_are_an_i32_and_an_f64() {
    let source = r#"
function describe(value: i32) -> string { return "i32"; }
function describe_wide(value: i64) -> string { return "i64"; }
function describe_real(value: f64) -> string { return "f64"; }

function main() -> i32 {
    let whole = 7;
    let real = 7.5;
    let large = 5000000000;
    let larger = 10000000000000000000000;
    let largest = 200000000000000000000000000000000000000;
    echo("{describe(whole)} {describe_real(real)} {describe_wide(large)} {larger + 1i128} {largest + 1u128}");

    return 0;
}
"#;
    assert_eq!(
        lines(source),
        ["i32 f64 i64 10000000000000000000001 200000000000000000000000000000000000001"]
    );
}

#[test]
fn float_is_no_longer_a_type() {
    assert_error("let a: float = 1.0;", "there is no type `float`: write `f64`");
    assert!(errors("let float = 1.0; let a: f64 = float;").is_empty());
}

#[test]
fn a_char_is_written_with_one_character() {
    assert_error("let a = 'ab';", "a char holds one character");
    assert_error("let a = '';", "this one is empty");
    assert_error("let a = 'a;", "a char is not closed");
    assert_error("let a = '\\q';", "unsupported char escape");
    assert_error("let a = '\\u{D800}';", "Unicode escape");
    assert_error("let a: string = 'a';", "expected `string`");
    assert_error("let a: char = \"a\";", "expected `char`");
    assert_error("let a = char(1.5);", "char conversion expects a whole number");
    assert_error("let a = f64('a');", "f64 conversion expects a number");
}
