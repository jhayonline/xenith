//! `bytes` values inside lists and maps, as opposed to the single bytes in them.

use std::{path::Path, process::Command};

#[test]
fn lists_and_maps_hold_bytes() {
    let source = r#"
function main() -> i32 {
    let mut blobs: list<bytes> = [bytes("one"), bytes("three")];
    echo("{len(blobs[1])} {blobs[1][0]}");
    blobs[0] = bytes("seven");
    echo("{len(blobs[0])} {blobs[0][4]}");
    let named: map<string, bytes> = { "a": bytes("xy") };
    let found = named["a"];
    echo("{len(found)} {found[1]}");
    return 0;
}
"#;
    let program = xenith::native::syntax::parse(Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "5 116\n5 110\n2 121\n"
    );
}
