//! `std::crypto`, base64 in `std::bytes`, and `modified` in `std::fs`.

use std::{fs, path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
};

fn build(source: &str, directory: &Path) -> std::path::PathBuf {
    let main = directory.join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap_or_else(|error| panic!("{error}"));
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.join("main.o");
    let executable = directory.join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    executable
}

fn lines(source: &str) -> Vec<String> {
    let directory = tempfile::tempdir().unwrap();
    let executable = build(source, directory.path());
    let output = Command::new(executable).current_dir(directory.path()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect()
}

/// Writes bytes as hex, and makes a text of one letter many times.
const HELPERS: &str = r#"
grab { join, slice } from "std::text";

function hex(data: bytes) -> string {
    let digits = "0123456789abcdef";
    let mut parts: list<string> = [];
    let mut at = 0;
    while (at < len(data)) {
        let value = data[at];
        parts = append(append(parts, slice(digits, value / 16, value / 16 + 1)), slice(digits, value - value / 16 * 16, value - value / 16 * 16 + 1));
        at = at + 1;
    }
    return join(parts, "");
}

function many(letter: string, count: i32) -> bytes {
    let mut parts: list<string> = [];
    for (index in range(0, count)) parts = append(parts, letter);
    return bytes(join(parts, ""));
}
"#;

#[test]
fn hashes_match_the_published_values() {
    let source = format!(
        r#"grab {{ sha256, hmac_sha256 }} from "std::crypto";
grab {{ from_list }} from "std::bytes";
{HELPERS}
function main() -> i32 {{
    echo(hex(sha256(bytes(""))));
    echo(hex(sha256(bytes("abc"))));
    echo(hex(sha256(bytes("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"))));
    echo(hex(sha256(many("a", 1000000))));
    echo(hex(hmac_sha256(from_list([11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11]), bytes("Hi There"))));
    echo(hex(hmac_sha256(bytes("Jefe"), bytes("what do ya want for nothing?"))));
    let mut long: list<i32> = [];
    for (index in range(0, 131)) long = append(long, 170);
    echo(hex(hmac_sha256(from_list(long), bytes("Test Using Larger Than Block-Size Key - Hash Key First"))));
    return 0;
}}"#
    );
    assert_eq!(
        lines(&source),
        [
            // FIPS 180.
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
            // RFC 4231, cases 1, 2 and 6.
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
        ]
    );
}

#[test]
fn passwords_are_hashed_and_checked() {
    let source = r#"grab { hash_password, check_password } from "std::crypto";
grab { starts_with } from "std::text";
function main() -> i32 {
    let stored = hash_password("correct horse");
    let again = hash_password("correct horse");
    let start = "$scrypt$ln=15,r=8,p=3$";
    let right = "correct horse";
    let wrong = "correct hors";
    let nothing = "";
    echo("{starts_with(stored, start)} {len(stored)} {stored == again}");
    echo("{check_password(right, stored)} {check_password(right, again)}");
    echo("{check_password(wrong, stored)} {check_password(nothing, stored)}");
    # RFC 7914: the third set of test values, with N = 16384, r = 8 and p = 1.
    let published = "$scrypt$ln=14,r=8,p=1$U29kaXVtQ2hsb3JpZGU$cCO9yzr9c0hGHAbNgf046/2o+7qQT44+qbVD9lRdofLVQylVYT8Pz2LUlwUkKpr55h6F3A1lHkDfzwF7RVdYhw";
    let theirs = "pleaseletmein";
    echo("{check_password(theirs, published)} {check_password(right, published)}");
    let ends = hash_password("");
    echo("{check_password(nothing, ends)}");
    return 0;
}"#;
    assert_eq!(lines(source), ["true 88 false", "true true", "false false", "true false", "true"]);
}

#[test]
fn what_is_no_hash_fits_no_password() {
    let source = r#"grab { check_password } from "std::crypto";
function main() -> i32 {
    let broken = [
        "",
        "secret",
        "$scrypt$ln=15,r=8,p=3$",
        "$scrypt$ln=15,r=8,p=3$U29kaXVtQ2hsb3JpZGU$",
        "$scrypt$ln=0,r=8,p=1$U29kaXVtQ2hsb3JpZGU$cCO9yzr9c0hGHAbNgf046/2o+7qQT44+qbVD9lRdofLVQylVYT8Pz2LUlwUkKpr55h6F3A1lHkDfzwF7RVdYhw",
        "$scrypt$ln=20,r=32,p=16$U29kaXVtQ2hsb3JpZGU$cCO9yzr9c0hGHAbNgf046/2o+7qQT44+qbVD9lRdofLVQylVYT8Pz2LUlwUkKpr55h6F3A1lHkDfzwF7RVdYhw",
        "$scrypt$ln=99999999999,r=8,p=1$U29kaXVtQ2hsb3JpZGU$cCO9yzr9c0hGHAbNgf046/2o+7qQT44+qbVD9lRdofLVQylVYT8Pz2LUlwUkKpr55h6F3A1lHkDfzwF7RVdYhw",
        "$scrypt$ln=14,r=8,p=1$U29kaXVtQ2hsb3JpZGU$cCO9yzr9c0hGHAbNgf046/2o+7qQT44+qbVD9lRdofLVQylVYT8Pz2LUlwUkKpr55h6F3A1lHkDfzwF7RVdYh!"
    ];
    let password = "pleaseletmein";
    for (stored in broken) echo("{check_password(password, stored)}");
    return 0;
}"#;
    assert_eq!(lines(source), ["false"; 8]);
}

#[test]
fn equal_bytes_are_the_same() {
    let source = r#"grab { same } from "std::crypto";
function main() -> i32 {
    let data = bytes("abc");
    let other = bytes("abd");
    let short = bytes("ab");
    let none = bytes("");
    let copy = short + bytes("c");
    echo("{same(data, copy)} {same(data, other)} {same(data, short)} {same(none, none)}");
    return 0;
}"#;
    assert_eq!(lines(source), ["true false false true"]);
}

/// Other tasks go on while a password is hashed.
#[test]
fn hashing_a_password_does_not_stop_other_tasks() {
    let source = r#"grab { hash_password, check_password } from "std::crypto";
grab { sleep_millis, monotonic_millis } from "std::time";
async function sign_in(name: string) -> bool {
    let stored = hash_password(name);
    return check_password(name, stored);
}
async function main() -> i32 {
    let one = sign_in("one");
    let two = sign_in("two");
    let mut longest = 0i64;
    let mut before = monotonic_millis();
    for (index in range(0, 40)) {
        sleep_millis(1i64);
        let now = monotonic_millis();
        if (now - before > longest) longest = now - before;
        before = now;
    }
    echo("{longest < 60i64} {await one} {await two}");
    return 0;
}"#;
    assert_eq!(lines(source), ["true true true"]);
}

#[test]
fn bytes_become_base64_and_back() {
    let source = format!(
        r#"grab {{ to_base64, from_base64, to_base64url, from_base64url, from_list }} from "std::bytes";
{HELPERS}
function plain(text: string) -> string {{
    return match from_base64(text) {{
        Some(data) => "[" + hex(data) + "]"
        None => "none"
    }};
}}
function url(text: string) -> string {{
    return match from_base64url(text) {{
        Some(data) => "[" + hex(data) + "]"
        None => "none"
    }};
}}
function main() -> i32 {{
    for (text in ["", "f", "fo", "foo", "foob", "fooba", "foobar"]) echo("{{to_base64(bytes(text))}} {{to_base64url(bytes(text))}} {{plain(to_base64(bytes(text)))}} {{url(to_base64url(bytes(text)))}}");
    let odd = from_list([251, 255, 254]);
    echo("{{to_base64(odd)}} {{to_base64url(odd)}}");
    for (text in ["Zg", "Zg=", "Zh==", "Z===", "====", "Zm9v\n", "-_-_", "Zm9vZ"]) echo(plain(text));
    for (text in ["Zg==", "Zh", "+/+/", "Z", "-_-_"]) echo(url(text));
    return 0;
}}"#
    );
    assert_eq!(
        lines(&source),
        [
            "  [] []",
            "Zg== Zg [66] [66]",
            "Zm8= Zm8 [666f] [666f]",
            "Zm9v Zm9v [666f6f] [666f6f]",
            "Zm9vYg== Zm9vYg [666f6f62] [666f6f62]",
            "Zm9vYmE= Zm9vYmE [666f6f6261] [666f6f6261]",
            "Zm9vYmFy Zm9vYmFy [666f6f626172] [666f6f626172]",
            "+//+ -__-",
            "none", "none", "none", "none", "none", "none", "none", "none",
            "none", "none", "none", "none", "[fbffbf]",
        ]
    );
}

#[test]
fn a_file_has_a_time_of_change() {
    let source = r#"grab { modified, write } from "std::fs";
grab { unix_millis } from "std::time";
function shown(path: string) -> string {
    return match modified(path) {
        Pass(time) => "{unix_millis() - time < 60000i64 && time <= unix_millis() + 1000i64}"
        Fail(error) => "{error.code} {error.message}"
    };
}
function main() -> i32 {
    write("new.txt", "text");
    echo(shown("new.txt"));
    echo(shown("missing.txt"));
    return 0;
}"#;
    assert_eq!(lines(source), ["true", "XEN-FS unable to stat path"]);
}
