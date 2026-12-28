//! `std::crypto`, `std::compress`, base64 in `std::bytes`, and parts and times of files.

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

#[test]
fn sha1_matches_the_published_values() {
    let source = format!(
        r#"grab {{ sha1 }} from "std::crypto";
{HELPERS}
function main() -> i32 {{
    echo(hex(sha1(bytes(""))));
    echo(hex(sha1(bytes("abc"))));
    echo(hex(sha1(bytes("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"))));
    echo(hex(sha1(many("a", 1000000))));
    for (length in [55, 56, 63, 64, 65, 119, 120]) echo(hex(sha1(many("a", length))));
    return 0;
}}"#
    );
    assert_eq!(
        lines(&source),
        [
            "da39a3ee5e6b4b0d3255bfef95601890afd80709",
            "a9993e364706816aba3e25717850c26c9cd0d89d",
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1",
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f",
            "c1c8bbdc22796e28c0e15163d20899b65621d65a",
            "c2db330f6083854c99d4b5bfb6e8f29f201be699",
            "03f09f5b158a7a8cdad920bddc29b81c18a551f5",
            "0098ba824b5c16427bd7a1122a5a442a25ec644d",
            "11655326c708d70319be2610e8a57d9a5b959d3b",
            "ee971065aaa017e0632a8ca6c77bb3bf8b1dfc56",
            "f34c1488385346a55709ba056ddd08280dd4c6d6",
        ]
    );
}

#[test]
fn bytes_are_joined_and_mixed_with_a_key() {
    let source = format!(
        r#"grab {{ join as join_bytes, xor, from_list }} from "std::bytes";
{HELPERS}
function main() -> i32 {{
    let none: list<bytes> = [];
    echo("[{{hex(join_bytes(none))}}] {{hex(join_bytes([bytes("ab"), bytes(""), bytes("c")]))}}");
    let key = from_list([1, 2, 255]);
    let mixed = xor(bytes("abcd"), key);
    echo("{{hex(mixed)}} {{hex(xor(mixed, key))}}");
    let mut parts = [key] + [mixed, key];
    parts = parts + none;
    echo("{{len(parts)}} {{hex(join_bytes(parts))}}");
    try {{
        xor(mixed, bytes(""));
    }} catch (error) {{
        echo(error.message);
    }}
    return 0;
}}"#
    )
    .replace(r#"{hex(join_bytes([bytes("ab"), bytes(""), bytes("c")]))}"#, "{hex(three)}")
    .replace("    let none:", "    let three = join_bytes([bytes(\"ab\"), bytes(\"\"), bytes(\"c\")]);\n    let none:");
    assert_eq!(lines(&source), ["[] 616263", "60609c65 61626364", "3 0102ff60609c650102ff", "the key has no bytes"]);
}

#[test]
fn data_is_compressed_and_back() {
    let source = format!(
        r#"grab {{ gzip, gunzip }} from "std::compress";
grab {{ from_bytes }} from "std::text";
grab {{ slice as cut, from_list }} from "std::bytes";
grab {{ spawn, wait_all }} from "std::task";
{HELPERS}
function packed(data: bytes) -> bytes {{
    return match gzip(data) {{
        Pass(done) => done
        Fail(error) => bytes("")
    }};
}}
function shown(data: bytes, limit: i64) -> string {{
    return match gunzip(data, limit) {{
        Pass(done) => "{{len(done)}} bytes"
        Fail(error) => "{{error.code}} {{error.message}}"
    }};
}}
function main() -> i32 {{
    let large = many("abcdefgh", 100000);
    let small = packed(large);
    echo("{{len(small) < 5000}} {{shown(small, 800000i64)}}");
    echo(shown(small, 799999i64));
    echo(shown(packed(bytes("")), 0i64));
    echo(shown(cut(small, 0, len(small) - 9), 800000i64));
    echo(shown(bytes("not gzip at all"), 100i64));
    echo(shown(small + bytes("x"), 800000i64));
    spawn(fn() -> null {{ echo(shown(packed(large), 800000i64)); }});
    spawn(fn() -> null {{ echo("others go on"); }});
    wait_all();
    return 0;
}}"#
    );
    assert_eq!(
        lines(&source),
        [
            "true 800000 bytes",
            "XEN-COMPRESS the data is larger than the limit",
            "0 bytes",
            "XEN-COMPRESS the data ends too early",
            "XEN-COMPRESS the data isn't gzip, or is damaged",
            "XEN-COMPRESS there is something after the end of the data",
            "others go on",
            "800000 bytes",
        ]
    );
}

#[test]
fn a_part_of_a_file_is_read() {
    let source = r#"grab { read_part, write } from "std::fs";
grab { from_bytes } from "std::text";
function shown(path: string, start: i64, length: i64) -> string {
    return match read_part(path, start, length) {
        Pass(data) => match from_bytes(data) {
            Pass(text) => "[{text}]"
            Fail(error) => "no text"
        }
        Fail(error) => error.message
    };
}
function main() -> i32 {
    write("file.txt", "0123456789");
    echo(shown("file.txt", 0i64, 3i64) + shown("file.txt", 8i64, 100i64) + shown("file.txt", 10i64, 5i64) + shown("file.txt", 99i64, 5i64) + shown("file.txt", 2i64, 0i64));
    echo(shown("file.txt", -1i64, 3i64));
    echo(shown("missing.txt", 0i64, 3i64));
    return 0;
}"#;
    assert_eq!(lines(source), ["[012][89][][][]", "the part of the file is invalid", "unable to open file"]);
}

#[test]
fn numbers_become_bytes_and_back() {
    let source = format!(
        r#"grab {{ to_be_bytes, to_le_bytes, from_be_bytes, from_le_bytes, float_to_be_bytes, float_to_le_bytes, float_from_be_bytes, float_from_le_bytes, from_list }} from "std::bytes";
{HELPERS}
function fails(work: fn() -> null) -> null {{
    try {{
        work();
        echo("it worked");
    }} catch (error) {{
        echo(error.message);
    }}
}}
function main() -> i32 {{
    echo("{{hex(to_be_bytes(258i64, 4))}} {{hex(to_le_bytes(258i64, 4))}} {{hex(to_le_bytes(255i64, 1))}} {{hex(to_be_bytes(-1i64, 3))}}");
    let data = from_list([9, 1, 2, 3, 255]);
    echo("{{from_be_bytes(data, 1, 3)}} {{from_le_bytes(data, 1, 3)}} {{from_be_bytes(data, 4, 1)}}");
    for (number in [0i64, -1i64, 9223372036854775807i64]) echo("{{from_be_bytes(to_be_bytes(number, 8), 0, 8)}} {{from_le_bytes(to_le_bytes(number, 8), 0, 8)}}");
    echo("{{hex(float_to_be_bytes(1.5))}} {{float_from_be_bytes(float_to_be_bytes(-0.1), 0, 8)}} {{float_from_le_bytes(float_to_le_bytes(2.25), 0, 8)}}");
    echo("{{float_from_le_bytes(from_list([0, 0, 192, 63]), 0, 4)}}");
    fails(fn() -> null {{ to_be_bytes(256i64, 1); }});
    fails(fn() -> null {{ to_be_bytes(-129i64, 1); }});
    fails(fn() -> null {{ to_be_bytes(1i64, 9); }});
    fails(fn() -> null {{ from_be_bytes(data, 2, 4); }});
    fails(fn() -> null {{ from_be_bytes(data, -1, 4); }});
    fails(fn() -> null {{ float_from_be_bytes(data, 0, 3); }});
    return 0;
}}"#
    );
    assert_eq!(
        lines(&source),
        [
            "00000102 02010000 ff ffffff",
            "66051 197121 255",
            "0 0",
            "-1 -1",
            "9223372036854775807 9223372036854775807",
            "3ff8000000000000 -0.1 2.25",
            "1.5",
            "the number needs more bytes",
            "the number needs more bytes",
            "a number takes 1 to 8 bytes",
            "there is no number at this place",
            "there is no number at this place",
            "a float takes 4 or 8 bytes",
        ]
    );
}

#[test]
fn md5_matches_the_published_values() {
    let source = format!(
        r#"grab {{ md5 }} from "std::crypto";
{HELPERS}
function main() -> i32 {{
    echo(hex(md5(bytes(""))));
    echo(hex(md5(bytes("abc"))));
    for (length in [55, 56, 63, 64, 65, 119, 120, 1000]) echo(hex(md5(many("a", length))));
    return 0;
}}"#
    );
    assert_eq!(
        lines(&source),
        [
            "d41d8cd98f00b204e9800998ecf8427e",
            "900150983cd24fb0d6963f7d28e17f72",
            "ef1772b6dff9a122358552954ad0df65",
            "3b0c8ac703f828b04c6c197006d17218",
            "b06521f39153d618550606be297466d5",
            "014842d480b571495a4a0363793f7367",
            "c743a45e0d2e6a95cb859adae0248435",
            "8a7bd0732ed6a28ce75f6dabc90e1613",
            "5f61c0ccad4cac44c75ff505e1f1e537",
            "cabe45dcc9ae5b66ba86600cca6b8ba8",
        ]
    );
}
