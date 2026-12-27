//! Calls, checks and reference counts that the compiler leaves out must not be missed.

use std::{path::Path, process::Command};

/// Runs a program and gives what it prints.
fn run(source: &str) -> String {
    let program = xenith::native::syntax::parse(Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    // Freed memory is overwritten, so that using it afterwards shows.
    let output = Command::new(executable)
        .env("MallocScribble", "1")
        .env("MALLOC_PERTURB_", "85")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn errors_in_small_functions_keep_their_place() {
    let output = run(r#"
function half(n: i32) -> i32 {
    if (n < 0) panic("negative: {n}");
    return n / 2;
}
function quarter(n: i32) -> i32 { return half(half(n)); }
function safe(n: i32) -> i32 {
    try {
        return quarter(n);
    } catch (error) {
        echo("{error.function} {error.line} {error.message}");
    }
    return 0;
}
function divide(a: i32, b: i32) -> i32 { return a / b; }

function main() -> i32 {
    echo("{safe(12)} {safe(-1)}");
    try {
        for (i in range(0, 3)) echo("{divide(4, 2 - i)}");
    } catch (error) {
        echo("{error.function} {error.line} {error.code}");
    }
    return 0;
}
"#);
    assert_eq!(output, "half 3 negative: -1\n3 0\n2\n4\ndivide 15 XEN003\n");
}

#[test]
fn functions_that_call_themselves() {
    let output = run(r#"
function fib(n: i32) -> i32 {
    if (n < 2) return n;

    return fib(n - 1) + fib(n - 2);
}
function even(n: i32) -> bool { return n == 0 ? true : odd(n - 1); }
function odd(n: i32) -> bool { return n == 0 ? false : even(n - 1); }
function repeat(text: string, times: i32) -> string {
    if (times == 0) return "";

    return text + repeat(text, times - 1);
}
function deep(n: i32) -> i32 {
    if (n == 0) panic("bottom");

    return deep(n - 1) + 1;
}

function main() -> i32 {
    let ab = "a" + "b";
    echo("{fib(20)} {even(10)} {odd(10)} {repeat(ab, 4)}");
    try { deep(20); } catch (error) { echo(error.message); }
    return 0;
}
"#);
    assert_eq!(output, "6765 true false abababab\nbottom\n");
}

#[test]
fn elements_that_are_replaced_while_they_are_in_use() {
    let output = run(r#"
struct User {
    name: string,
    tags: list<string>
}
function name(user: User) -> string { return user.name; }
function replace(users: list<User>, user: User) -> string {
    let mut same = users;
    same[0] = User { name: "new {len(users)}", tags: [] };
    return user.name + "/" + user.tags[0];
}
function rename(text: string, users: list<User>) -> string {
    let mut same = users;
    same[0] = User { name: "other {len(users)}", tags: ["y{1}"] };
    return text;
}
function first(text: string) -> string {
    let kept = text;
    return kept;
}

function main() -> i32 {
    let mut users: list<User> = [
        User { name: "ann {1}", tags: ["x{1}"] },
        User { name: "bob {2}", tags: ["z{2}"] },
    ];
    echo(replace(users, users[0]));
    echo(rename(users[0].name, users));

    for (user in users) {
        users[0] = User { name: "loop {1}", tags: ["q{1}"] };
        echo(user.name + user.tags[0]);
    }
    for (user in users) {
        replace(users, user);
        echo(name(user));
    }

    let mut longest = "";
    let mut all: list<User> = [];
    for (user in users) {
        if (len(user.name) > len(longest)) longest = first(user.name);
        all = append(all, user);
    }
    users[0] = all[1];
    users[1] = all[1];
    echo("{longest} {all[0].name} {users[0].name}");
    return 0;
}
"#);
    assert_eq!(
        output,
        "ann 1/x1\nnew 2\nother 2y1\nbob 2z2\nloop 1\nbob 2\nnew 2 new 2 bob 2\n"
    );
}

#[test]
fn closures_capture_loop_variables_and_generic_values() {
    let output = run(r#"
function above<T>(items: list<i32>, limit: i32, extra: T) -> i32 {
    return len(items.filter(fn(n: i32) -> bool => n > limit));
}
function pick<T>(value: T) -> fn(i32) -> T { return fn(n: i32) -> T => value; }

function main() -> i32 {
    let numbers: list<i32> = [1, 20, 3, 40];
    for (i in range(0, 3)) {
        let limit = i * 10;
        let kept = numbers.filter(fn(n: i32) -> bool => n > limit);
        let more = numbers.map(fn(n: i32) -> i32 => n + i + len(kept));
        echo("{len(kept)} {more[0]}");
    }
    let text = pick("t{1}");
    let number = pick(7);
    echo("{above(numbers, 3, 1.5)} {above(numbers, 1, "x{1}")} {text(1)} {number(1)}");
    return 0;
}
"#
    .replace("{above(numbers, 1, \"x{1}\")}", "{above(numbers, 1, text)}")
    .as_str());
    assert_eq!(output, "4 5\n2 4\n1 4\n2 3 t1 7\n");
}

#[test]
fn an_index_is_checked_unless_it_was_already() {
    let output = run(r#"
function sum(items: list<i32>, count: i32) -> i32 {
    let mut total = 0;
    for (i in range(0, count)) total += items[i] + items[i];
    return total;
}
function backwards(items: list<i32>) -> i32 {
    let mut total = 0;
    let mut i = len(items) - 1;
    while (i < len(items)) {
        total += items[i];
        i = i - 1;
    }
    return total;
}
function from(items: list<i32>, start: i32) -> i32 {
    let mut total = 0;
    for (i in range(start, len(items))) total += items[i];
    return total;
}
function other(a: list<i32>, b: list<i32>) -> i32 {
    let mut total = 0;
    for (i in range(0, len(a))) total += a[i] + b[i];
    return total;
}
function growing(items: list<i32>) -> i32 {
    let mut own = items;
    let before = own[2];
    own = append(own, 5);
    return own[3] + before;
}
function next(items: list<i32>) -> i32 {
    let mut total = 0;
    for (i in range(0, len(items))) total += items[i + 1];
    return total;
}

function main() -> i32 {
    let items: list<i32> = [1, 2, 3];
    echo("{sum(items, 3)} {from(items, 1)} {other(items, items)} {growing(items)}");
    try { echo("{sum(items, 4)}"); } catch (error) { echo("sum {error.code}"); }
    try { echo("{backwards(items)}"); } catch (error) { echo("backwards {error.code}"); }
    try { echo("{from(items, -1)}"); } catch (error) { echo("from {error.code}"); }
    try { echo("{other(items, [1])}"); } catch (error) { echo("other {error.code}"); }
    try { echo("{next(items)}"); } catch (error) { echo("next {error.code}"); }
    return 0;
}
"#);
    assert_eq!(
        output,
        "12 5 12 8\nsum XEN004\nbackwards XEN004\nfrom XEN004\nother XEN004\nnext XEN004\n"
    );
}

#[test]
fn overflow_is_checked_unless_it_cannot_happen() {
    let output = run(r#"
function next(n: i32) -> i32 { return n < 2147483647 ? n + 1 : 0; }
function next_or_equal(n: i32) -> i32 { return n <= 2147483647 ? n + 1 : 0; }
function two(n: i32, limit: i32) -> i32 { return n < limit ? n + 2 : 0; }
function lower(n: i32) -> i32 { return n > -2147483647 ? n - 2 : 0; }
function lower_safe(n: i32) -> i32 { return n >= -2147483646 ? n - 2 : 0; }
function other_way(n: i32, limit: i32) -> i32 { return n < limit ? 0 : n + 1; }
function wide(n: i64, limit: i64) -> i64 { return n < limit ? n + 1 : 0; }

function main() -> i32 {
    let most = 2147483647;
    let least = -2147483647 - 1;
    echo("{next(most - 1)} {next(most)} {lower_safe(least + 2)}");
    echo("{wide(9223372036854775806i64, 9223372036854775807i64)}");
    try { echo("{next_or_equal(most)}"); } catch (error) { echo("a {error.code}"); }
    try { echo("{two(most - 1, most)}"); } catch (error) { echo("b {error.code}"); }
    try { echo("{lower(least + 2)}"); } catch (error) { echo("c {error.code}"); }
    try { echo("{lower(least + 3)}"); } catch (error) { echo("d {error.code}"); }
    try { echo("{other_way(most, 1)}"); } catch (error) { echo("e {error.code}"); }
    return 0;
}
"#);
    assert_eq!(
        output,
        "2147483647 0 -2147483648\n9223372036854775807\na XEN017\nb XEN017\n-2147483648\n\
         -2147483647\ne XEN017\n"
    );
}

#[test]
fn numbers_in_texts() {
    let output = run(r#"
function main() -> i32 {
    for (n in [0, 9, 10, 99, 100, 12345, -1, -100, 2147483647, -2147483647 - 1]) echo("{n}");
    echo("{9223372036854775807i64} {-9223372036854775807i64 - 1i64}");
    for (x in [0.0, 0.1, 1.0, 100000.0, 1200000.0, 0.30000000000000004, 1234567.125, 1000000000000000.0]) echo("{x}");
    for (x in [123456789012345680.0, 0.00001234, 1.0 / 3.0]) echo("{x} {-x}");
    let mut tiny = 1.0;
    for (i in range(0, 40)) {
        tiny = tiny * 0.00000001;
        if (i > 34) echo("{tiny}");
    }
    let mut large = 1.7;
    for (i in range(0, 4)) {
        large = large * large * 1000000000000.0;
        echo("{large}");
    }
    return 0;
}
"#);
    assert_eq!(
        output,
        "0\n9\n10\n99\n100\n12345\n-1\n-100\n2147483647\n-2147483648\n\
         9223372036854775807 -9223372036854775808\n0.0\n0.1\n1.0\n100000.0\n1200000.0\n\
         0.30000000000000004\n1234567.125\n1e+15\n\
         1.2345678901234568e+17 -1.2345678901234568e+17\n1.234e-05 -1.234e-05\n\
         0.3333333333333333 -0.3333333333333333\n1.0000000000000012e-288\n\
         1.0000000000000012e-296\n1.0000000000000012e-304\n1e-312\n1e-320\n\
         2889999999999.9995\n8.352099999999997e+36\n6.975757440999994e+85\n\
         4.866119187566678e+183\n"
    );
}

#[test]
fn a_closure_that_replaces_elements_during_a_loop() {
    let output = run(r#"
struct User {
    name: string,
    n: i32
}
function show(n: i32) -> i32 { return n; }
function replace(users: list<User>) -> i32 {
    let mut same = users;
    same[0] = User { name: "new {len(users)}", n: 1 };

    return 1;
}
function each(users: list<User>, show: fn(i32) -> i32) -> string {
    let mut names = "";
    for (user in users) {
        let result = show(1);
        let other = "xx {result}";
        names = names + user.name + other;
    }

    return names;
}

function main() -> i32 {
    let users: list<User> = [User { name: "ann {show(1)}", n: 1 }];
    echo(each(users, fn(n: i32) -> i32 => replace(users) + n));

    let others: list<User> = [User { name: "bob {show(1)}", n: 1 }];
    let show = fn(n: i32) -> i32 => replace(others) + n;
    for (user in others) {
        let result = show(1);
        let other = "xx {result}";
        echo("{user.name} {other}");
    }

    return 0;
}
"#);
    assert_eq!(output, "ann 1xx 2\nbob 1 xx 2\n");
}

#[test]
fn freed_blocks_are_used_again() {
    let output = run(r#"
struct Entry {
    name: string,
    counts: list<i32>
}
function repeat(text: string, times: i32) -> string {
    let mut result = "";
    for (i in range(0, times)) result = result + text;

    return result;
}

function main() -> i32 {
    let mut entries: list<Entry> = [];
    let mut names: map<string, string> = {};
    let mut wrong = 0;

    for (round in range(0, 20)) {
        for (size in range(0, 40)) {
            let digit = size - size / 10 * 10;
            let name = repeat("{digit}abcdefghijklmno", size);
            let mut counts: list<i32> = [];
            for (i in range(0, size * 5)) counts = append(counts, i + round);

            if (round == 0) {
                entries = append(entries, Entry { name: name, counts: counts });
            } else {
                if (entries[size].name != name) wrong += 1;
                if (len(entries[size].counts) != size * 5) wrong += 1;
                for (i in range(0, size * 5)) {
                    if (entries[size].counts[i] != i + round - 1) wrong += 1;
                }
                entries[size] = Entry { name: name, counts: counts };
            }
            names["{size}"] = name;
        }
    }

    for (size in range(0, 40)) {
        if (names["{size}"] != entries[size].name) wrong += 1;
    }
    echo("{wrong} {len(entries)} {len(names)} {len(entries[39].name)}");

    return 0;
}
"#);
    assert_eq!(output, "0 40 40 624\n");
}

#[test]
fn values_are_kept_during_calls() {
    let output = run(r#"
function mix(n: i32, a: float, b: float, c: float, d: i32, e: i32, f: i32) -> float {
    if (n == 0) return a + b * 10.0 + c * 100.0 + float(d + e * 10 + f * 100);

    let x = a + 1.0;
    let y = b + 2.0;
    let z = c + 3.0;
    let i = d + 1;
    let j = e + 2;
    let k = f + 3;
    let first = mix(n - 1, x, y, z, i, j, k);
    let second = mix(n - 1, z, x, y, k, i, j);

    return first - second + x + y * 2.0 + z * 3.0 + float(i + j * 2 + k * 3 + n);
}
function depth(n: i32, text: string) -> i32 {
    if (n == 0) return len(text);

    let longer = text + "x";
    let below = depth(n - 1, longer);
    let again = depth(n - 1, text);

    return below + again + len(longer) - n;
}

function main() -> i32 {
    let text = "a" + "b";
    echo("{mix(3, 1.0, 2.0, 3.0, 4, 5, 6)} {depth(8, text)}");
    return 0;
}
"#);
    assert_eq!(output, "-871.0 2568\n");
}

#[test]
fn a_large_program_compiles_the_same_functions_on_many_threads() {
    let mut source = String::new();
    for number in 0..400 {
        source += &format!(
            "function f{number}(n: i32) -> i32 {{\n    let mut total = {number};\n    \
             for (i in range(0, n)) total += i * {number};\n    let text = \"{{total}}\";\n    \
             return total + len(text) + {};\n}}\n",
            if number % 20 == 0 { "0".into() } else { format!("f{}(n)", number - 1) },
        );
    }
    source += "function main() -> i32 {\n    let mut total = 0;\n";
    for number in 0..400 {
        source += &format!("    total += f{number}(3);\n");
    }
    source += "    echo(\"{total}\");\n    return 0;\n}\n";

    let value = |number: i32| -> i32 {
        let total = number + 3 * number;
        total + total.to_string().len() as i32
    };
    let sum: i32 = (0..400)
        .map(|number| (number / 20 * 20..=number).map(value).sum::<i32>())
        .sum();
    assert_eq!(run(&source), format!("{sum}\n"));
}
