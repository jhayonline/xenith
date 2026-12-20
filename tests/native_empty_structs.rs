//! Structs without fields work as labels.

use std::{path::Path, process::Command};

#[test]
fn structs_can_be_empty() {
    let source = r#"
struct Coin {}
struct Item { coin: Coin, name: string }
function same(coin: Coin) -> Coin { return coin; }
function change(mut coin: Coin) -> null { coin = Coin {}; }
function main() -> i32 {
    let mut coin = same(Coin {});
    change(coin);
    let coins = [coin, Coin {}];
    let items = [Item { coin: coins[1], name: "a" + "b" }];
    for (item in items) { echo("{item.name} {len(coins)}"); }
    if (coin == same(coin)) { echo("same"); }
    if (coin != coins[0]) { echo("different"); }
    let kept = coins[1];
    let count = fn() -> i32 => len([kept]);
    echo("{count()}");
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
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ab 2\nsame\n1\n");
}
