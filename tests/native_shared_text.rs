//! Text taken out of a list or map stays valid after the collection is gone.

use std::{path::Path, process::Command};

#[test]
fn text_outlives_its_collection() {
    let source = r#"
struct Tag { text: string, related: list<string> }
function replaced() -> string {
    let mut items = ["x" + "y", "z"];
    let first = items[0];
    items = ["only " + first];
    return first;
}
function local() -> string {
    let items = ["a" + "b", "z"];
    let first = items[0];
    return first;
}
function in_struct() -> Tag {
    let tags = [Tag { text: "t" + "ag", related: ["r" + "1"] }];
    let tag = tags[0];
    return tag;
}
function mapped() -> string {
    let names = map(["m", "n"], fn(name: string) -> string => name + "!");
    let name = names[1];
    return name;
}
function value() -> string {
    let scores = {"k" + "ey": "va" + "lue"};
    let mut found = "";
    for (key, value in scores) { found = key;
        if (value == "") { return value; } }
    return found;
}
function overwritten() -> string {
    let mut items = ["ol" + "d"];
    let old = items[0];
    items[0] = "new";
    return old;
}
function main() -> i32 {
    let a = replaced();
    let b = local();
    let c = in_struct();
    let d = mapped();
    let e = value();
    let f = overwritten();
    let mut filler = [""];
    for (i in range(0, 200)) { filler = append(filler, "{i}{i}"); }
    echo("{a} {b} {c.text} {c.related[0]} {d} {e} {f} {len(filler)}");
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
    assert_eq!(String::from_utf8_lossy(&output.stdout), "xy ab tag r1 n! key old 201\n");
}
