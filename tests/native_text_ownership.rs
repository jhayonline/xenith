//! Programs free the texts they make, and everything that holds them, and never early.

use std::{path::Path, process::Command};

/// Counts what the program has not freed when it ends.
const LEAK_CHECK: &str = r#"
#include <stdint.h>
#include <stdio.h>
int64_t xenith_rc_live(void);
__attribute__((destructor)) static void report(void) {
    fflush(stdout);
    fprintf(stderr, "live %lld", (long long)xenith_rc_live());
}
"#;

/// Runs a program and gives what it prints, after checking that it freed everything.
fn run(source: &str) -> String {
    let program = xenith::native::syntax::parse(Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let runtime = xenith::native::runtime::write_source(directory.path()).unwrap();
    let check = directory.path().join("check.c");
    std::fs::write(&check, LEAK_CHECK).unwrap();
    let executable = directory.path().join("main");
    let status = Command::new("cc")
        // Without pools, malloc sees each text that is freed.
        .arg("-DXENITH_NO_POOLS")
        .args([&object, &runtime, &check])
        .arg("-o")
        .arg(&executable)
        .args(xenith::native::runtime::host_link_args())
        .status()
        .unwrap();
    assert!(status.success());
    // Freed memory is overwritten, so that using it afterwards shows.
    let output = Command::new(executable)
        .env("MallocScribble", "1")
        .env("MALLOC_PERTURB_", "85")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "live 0");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn variables_and_temporaries() {
    let output = run(r#"
const GREETING: string = "hello";

function pick(first: bool, a: string, b: string) -> string {
    if (first) return a;

    return b;
}
function same(text: string) -> string { return text; }

function main() -> i32 {
    let mut text = "a{1}";
    let copy = text;
    text = text + "b";
    text = same(text);
    text += "c{2}";
    echo("{text} {copy} {len(text + copy)}");

    for (i in range(0, 3)) {
        let part = "part {i}";
        if (i == 1) skip;
        text = pick(i == 0, part, text);
    }
    echo(text);

    let chosen = len(text) > 3 ? "long {text}" : text;
    echo(chosen);
    same("dropped {chosen}");
    echo(same(GREETING) + "!");
    if ("x{1}" == "x1" && "y{2}" != "x{1}") echo("equal");
    return 0;
}
"#);
    assert_eq!(
        output,
        "a1bc2 a1 7\npart 0\nlong part 0\nhello!\nequal\n"
    );
}

#[test]
fn lists_and_maps() {
    let output = run(r#"
function names(count: i32) -> list<string> {
    let mut out: list<string> = [];
    for (i in range(0, count)) out = append(out, "name {i}");
    return out;
}

function main() -> i32 {
    let mut list = names(4);
    let shared = list;
    list[1] = "changed {1}";
    list[2] = list[0];
    let first = list[0];
    let taken = names(3)[2];
    list = list + ["last {9}", first];
    list = append(list, taken);
    echo("{first} {taken} {list[1]} {list[2]} {list[4]} {list[6]} {len(shared)}");

    let nested: list<list<string>> = [names(2), names(1), shared];
    echo("{nested[0][1]} {len(nested[2])}");

    let mut map: map<string, string> = {"b{1}": "one {1}", "a": first};
    map["c{3}"] = "three {3}";
    map["a"] = map["c3"];
    map["a"] = map["a"] + "!";
    let gone = remove(map, "b{1}");
    let again = remove(map, "b{1}");
    for (key, value in map) echo("{key}={value}");
    echo("{gone} {again} {len(map)}");

    let mut groups: map<string, list<string>> = {"x": names(2)};
    groups["y{1}"] = [first, "new {1}"];
    groups["x"][0] = "inside {0}";
    for (key, group in groups) echo("{key} {group[0]}");
    return 0;
}
"#);
    assert_eq!(
        output,
        "name 0 name 2 changed 1 name 0 last 9 name 2 4\nname 1 4\na=three 3!\nc3=three 3\n\
         1 0 2\nx inside 0\ny1 name 0\n"
    );
}

#[test]
fn structs_tuples_and_enums() {
    let output = run(r#"
struct Name {
    first: string,
    last: string
}
struct Person {
    name: Name,
    age: i32,
    tags: list<string>,
    email: Option<string>,
    city: string,
    country: string = "GH"
}
enum Tree {
    Leaf(string),
    Branch(list<Tree>)
}
enum Event {
    Quit,
    Key(string),
    Joined(Person)
}

function person(id: i32) -> Person {
    return Person {
        name: Name { first: "first {id}", last: "last {id}" },
        age: id,
        tags: ["tag {id}", "both"],
        email: id > 1 ? Some("mail {id}") : None,
        city: "city {id}"
    };
}
function describe(event: Event) -> string {
    return match (event) {
        Key(key) => key
        Joined(person) => person.name.first + "/" + person.tags[0]
        Quit => "quit {0}"
    };
}
function mail(person: Person) -> string {
    return match person.email {
        Some(address) => address
        None => "no mail"
    };
}

function leaves(tree: Tree) -> string {
    return match (tree) {
        Leaf(text) => text
        Branch(trees) => all_leaves(trees)
    };
}
function all_leaves(trees: list<Tree>) -> string {
    let mut all = "";
    for (tree in trees) all += leaves(tree);
    return all;
}

function main() -> i32 {
    let mut someone = person(1);
    let before = someone;
    someone.name.last = "changed {1}";
    someone.name = Name { first: someone.name.last, last: "new {1}" };
    someone.tags[1] = "tag of {someone.city}";
    someone.email = Some("set {1}");
    someone.email = before.email;
    echo("{someone.name.first} {someone.name.last} {someone.tags[1]} {before.name.last}");
    echo("{person(3).name.last} {person(4).tags[0]} {mail(person(5))} {mail(someone)}");

    let mut people = [person(6), someone, person(7)];
    people[0] = person(8);
    people[1].city = "moved {1}";
    echo("{people[0].name.first} {people[1].city} {mail(people[2])}");

    let events: list<Event> = [Quit, Key("key {1}"), Joined(person(9)), Joined(someone)];
    for (event in events) echo(describe(event));
    echo(describe(Key("temporary {1}")));

    let mut by_name: map<string, Person> = {};
    for (one in people) by_name[one.name.first] = one;
    by_name["first 7"] = person(2);
    for (key, one in by_name) echo("{key}: {mail(one)}");

    let pair: tuple<string, list<string>> = ("left {1}", ["right {1}"]);
    let tree: Tree = Branch([Leaf("a{1}"), Branch([Leaf("b{2}"), Leaf("c")])]);
    echo(leaves(tree));

    let left = pair[0];
    echo("{left} {pair[1][0]}");
    return 0;
}
"#);
    assert_eq!(
        output,
        "changed 1 new 1 tag of city 1 last 1\nlast 3 tag 4 mail 5 no mail\n\
         first 8 moved 1 mail 7\nquit 0\nkey 1\nfirst 9/tag 9\nchanged 1/tag 1\n\
         temporary 1\nfirst 8: mail 8\nchanged 1: no mail\nfirst 7: mail 2\na1b2c\nleft 1 right 1\n"
    );
}

#[test]
fn closures_and_callbacks() {
    let output = run(r#"
struct Row {
    name: string,
    size: i32
}

function greeter(greeting: string) -> fn(string) -> string {
    let mark = "!{1}";
    return fn(name: string) -> string => greeting + " " + name + mark;
}
function shout(text: string) -> string { return text + "!"; }
function long(text: string) -> bool { return len(text) > 3; }

function main() -> i32 {
    let greet = greeter("hi {1}");
    let again = greet;
    echo(greet("ann") + again("bob {2}"));

    let words = ["one", "three {3}", "four"];
    let prefix = "<{1}>";
    let marked = words.map(fn(word: string) -> string => prefix + word);
    let loud = map(words, shout);
    let kept = words.filter(long);
    let twice = words.flat_map(fn(word: string) -> list<string> => [word, word + "{2}"]);
    let total = reduce(words.map(fn(word: string) -> i32 => len(word + prefix)), 0, fn(sum: i32, size: i32) -> i32 => sum + size);
    let rows = words.map(fn(word: string) -> Row => Row { name: word + "{0}", size: len(word) });
    let large = rows.filter(fn(row: Row) -> bool => row.size > 3);
    let sizes = rows.map(fn(row: Row) -> i32 => row.size);
    echo("{marked[0]} {loud[1]} {kept[1]} {len(kept)} {twice[1]} {total}");
    echo("{rows[0].name} {large[0].name} {sizes[2]}");

    let greeters = [greeter("a{1}"), greeter("b"), greet];
    for (one in greeters) echo(one("x"));
    echo("{find(words, long)} {find(words, fn(word: string) -> bool => word == prefix)}");
    return 0;
}
"#);
    assert_eq!(
        output,
        "hi 1 ann!1hi 1 bob 2!1\n<1>one three 3! four 2 one2 23\n\
         one0 three 30 4\na1 x!1\nb x!1\nhi 1 x!1\n1 -1\n"
    );
}

#[test]
fn errors_release_what_was_in_use() {
    let output = run(r#"
struct Pair {
    left: string,
    right: string
}
enum Result {
    Good(string),
    Bad(string)
}

function fail(text: string) -> string {
    panic("failed: {text}");
    return text;
}
function take(result: Result) -> string {
    return match (result) {
        Good(value) => value
        Bad(message) => fail(message)
    };
}
function both(a: string, b: string) -> string { return a + b; }

function attempt(step: i32) -> string {
    let kept = "kept {step}";
    try {
        let inner = "inner {step}";
        if (step == 0) return both("a{1}", fail(inner));
        if (step == 1) return ["b{1}", fail(inner)][0];
        if (step == 2) return Pair { left: "c{1}", right: fail(inner) }.left;
        if (step == 3) return take(Bad("d{1}"));
        if (step == 4) return "{kept} {fail(inner)}";
        if (step == 5) return ["e{1}"][step];
        if (step == 6) return ["f{1}", inner].map(fail)[0];
        if (step == 7) {
            for (word in ["g{1}", "h{1}"]) {
                if (word == "h1") fail(word + inner);
            }
        }
        if (step == 8) {
            let map: map<string, string> = {"k{1}": "v{1}"};
            return map["missing {step}"];
        }
        if (step == 9) {
            try {
                fail(inner);
            } catch (first) {
                panic("again {first.message}");
            }
        }
        return take(Good(inner));
    } catch (error) {
        let message = error.message;
        return "{message} ({kept})";
    }
}

function main() -> i32 {
    for (step in range(0, 11)) echo(attempt(step));
    return 0;
}
"#);
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines.len(), 11, "{output}");
    assert_eq!(lines[0], "failed: inner 0 (kept 0)");
    assert_eq!(lines[3], "failed: d1 (kept 3)");
    assert_eq!(lines[7], "failed: h1inner 7 (kept 7)");
    assert_eq!(lines[9], "again failed: inner 9 (kept 9)");
    assert_eq!(lines[10], "inner 10");
}

#[test]
fn mutable_parameters() {
    let output = run(r#"
struct Log {
    title: string,
    lines: list<string>
}

function add(mut log: Log, line: string) -> null {
    log.lines = append(log.lines, line);
    log.title = log.title + "+";
}
function rename(mut text: string) -> string {
    let old = text;
    text = "new {old}";
    return old;
}

function main() -> i32 {
    let mut log = Log { title: "log {1}", lines: [] };
    for (i in range(0, 3)) add(log, "line {i}");
    let old = rename(log.title);
    echo("{log.title} {old} {log.lines[2]}");
    return 0;
}
"#);
    assert_eq!(output, "new log 1+++ log 1+++ line 2\n");
}

#[test]
fn standard_functions() {
    let directory = tempfile::tempdir().unwrap();
    let output = run(&r#"
function files(folder: string) -> null {
    let path = folder + "/a.txt";
    fs_write(path, "first {1}");
    fs_append(path, ", second");
    echo(fs_read(path)[0]);
    echo(fs_read(folder + "/missing")[1]);
    echo("{len(fs_list(folder)[0])} {len(fs_read_bytes(path)[0])}");
}
function json() -> null {
    let source = "{{\"name\": \"ann\", \"tags\": [\"x\", 2, 1.5, true]}}";
    let fields = json_object(source)[0];
    for (key, value in fields) echo("{key} {json_kind(value)[0]}");
    let tags = json_get(source, "tags")[0];
    echo(json_string(json_at(tags, 0i64)[0])[0]);
    let changed = json_object_set(source, "name", "null")[0];
    echo(json_get(changed, "name")[0]);
    echo(json_array_append(tags, "5")[0]);
    echo(json_array_remove(json_array_set(tags, 0i64, "0")[0], 1i64)[0]);
    echo("{len(json_format(source)[0]) > len(source)} {len(json_keys(source)[0])}");
    echo(json_get("[broken", "name")[1]);
    echo(json_object("[1]")[1]);
    echo(json_float_text(json_float("2.5")[0])[0]);
}
function database(path: string) -> null {
    let db = db_open(path);
    db_exec(db, "CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT, note TEXT)");
    let insert = db_prepare(db, "INSERT INTO people (name, note) VALUES (?1, ?2)");
    for (i in range(0, 3)) {
        db_bind_string(insert, 1, "name {i}");
        db_bind_string(insert, 2, "note {i}");
        db_step(insert);
        db_reset(insert);
    }
    db_finalize(insert);

    let query = db_prepare(db, "SELECT name FROM people ORDER BY id");
    let mut names: list<string> = [];
    while (db_step(query)) names = append(names, db_column_string(query, 0));
    db_finalize(query);
    echo("{names[0]} {names[2]}");

    echo(db_exec(db, "SELECT 1 FROM nowhere"));
    db_close(db);
}
function system() -> null {
    env_set("XENITH_TEST", "set {1}");
    echo(env_get("XENITH_TEST")[0]);
    let missing = env_get("NOT_THERE")[1];
    let listed = contains(env_vars(), "XENITH_TEST");
    echo("{missing} {listed} {len(env_args())} {len(env_cwd()[0]) > 0}");
    let ran = process_run("echo", ["ran {1}"]);
    echo("{ran[0]} {ran[1]}");
    let parsed = cli_parse(["program", "one", "--name=x{1}", "--flag"]);
    echo(parsed[0][0]);
}

function main() -> i32 {
    files("FOLDER");
    json();
    database("FOLDER/people.db");
    system();
    return 0;
}
"#
    .replace("FOLDER", directory.path().to_str().unwrap()));
    assert_eq!(
        output,
        "first 1, second\nunable to open file\n1 15\nname string\ntags array\nx\nnull\n\
         [\"x\",2,1.5,true,5]\n[0,1.5,true]\ntrue 15\n\
         invalid JSON: expected a complete JSON value\ninvalid JSON object: expected `{`\n\
         2.5\nname 0 name 2\nno such table: nowhere\nset 1\nfalse true 1 true\n\
         0 ran 1\n\none\n"
    );
}

#[test]
fn variables_that_keep_their_value() {
    let output = run(r#"
struct User {
    name: string,
    tags: list<string>
}
function longer(a: User, b: User) -> User { return len(a.name) > len(b.name) ? a : b; }
function longest(a: User, b: User, c: User) -> User { return longer(a, longer(b, c)); }
function other(a: User, b: User) -> User {
    if (len(a.tags) > 1) return b;

    let made = User { name: a.name + b.name, tags: a.tags };
    return len(made.name) > 8 ? made : a;
}
function named(a: User, b: User) -> User {
    if (a.name == b.name) panic("both are {a.name}");

    return len(a.name) > len(b.name) ? a : b;
}
function make(name: string) -> User { return User { name: name + "!", tags: [name + "?"] }; }

function main() -> i32 {
    let mut users: list<User> = [];
    for (i in range(0, 5)) {
        let zeros = i == 3 ? "000" : "0";
        users = append(users, make("u{i}{zeros}"));
    }

    let mut best = users[0];
    for (round in range(0, 3)) {
        for (user in users) best = longer(user, best);
        for (user in users) best = len(user.name) > len(best.name) ? user : best;
    }
    echo("{best.name} {best.tags[0]}");

    best = best;
    best = longest(users[1], best, users[2]);
    best = true ? best : users[0];
    best = false ? best : longer(users[4], users[0]);
    echo("{best.name} {best.tags[0]}");

    for (user in users) best = other(user, best);
    echo("{best.name} {best.tags[0]}");

    try {
        for (user in users) best = named(user, best);
        best = named(best, best);
    } catch (error) {
        echo(error.message);
    }
    let none: list<User> = [];
    users = none;
    echo("{best.name} {best.tags[0]}");

    let mut word = "a{len(users)}";
    for (i in range(0, 4)) word = i == 2 ? word + "b" : word;
    word = len(word) > 2 ? word : "none";
    echo(word);

    return 0;
}
"#);
    assert_eq!(output, "u3000! u3000?\nu00! u00?\nu40!u3000!u20! u40?\nboth are u40!u3000!u20!\nu40!u3000!u20! u40?\na0b\n");
}

/// Appending in place, loops that borrow their list, and empty lists that are constants.
#[test]
fn lists_that_grow_and_are_shared() {
    let output = run(r#"
struct Node {
    name: string,
    children: list<Node>
}
struct Bag {
    items: list<string>,
    label: string
}

function make(depth: i32, name: string) -> Node {
    if (depth == 0) return Node { name: "leaf {name}", children: [] };

    return Node {
        name: name,
        children: [make(depth - 1, "{name}l"), make(depth - 1, "{name}r")]
    };
}
function count(node: Node) -> i32 {
    let mut total = 1;
    for (child in node.children) total += count(child);

    return total;
}
function find(node: Node, name: string) -> string {
    if (node.name == name) return node.name;

    for (child in node.children) {
        let found = find(child, name);
        if (found != "") return found;
    }

    return "";
}

# These two call each other, and one replaces elements.
function even(items: list<string>, n: i32) -> i32 {
    if (n == 0) return 0;

    return odd(items, n - 1);
}
function odd(items: list<string>, n: i32) -> i32 {
    let mut own = items;
    own[0] = "replaced {n}";
    if (n == 0) return 1;

    return even(own, n - 1);
}

function risky(n: i32) -> string {
    if (n == 3) panic("no {n}");

    return "text {n}";
}
function collect(limit: i32) -> list<string> {
    let mut items: list<string> = [];
    for (i in range(0, limit)) items = append(items, risky(i));

    return items;
}
function first_long(bag: Bag) -> string {
    for (item in bag.items) {
        if (len(item) > 6) return item;
    }

    return "none";
}

function main() -> i32 {
    let tree = make(4, "t");
    let leaf = find(tree, "leaf tlrlr");
    let missing = find(tree, "x");
    echo("{count(tree)} {leaf} [{missing}]");

    # Both start as the same empty list.
    let mut a: list<string> = [];
    let mut b: list<string> = [];
    for (i in range(0, 20)) {
        a = append(a, "a{i}");
        if (i == 9) b = a;
    }
    b = append(b, "end");
    let kept = b;
    b = append(b, "after");
    echo("{len(a)} {len(b)} {len(kept)} {a[10]} {b[10]} {b[11]} {kept[10]}");

    # Appending a variable, a part of one, and an element of the same list.
    let name = "name {len(a)}";
    let bag = Bag { items: [name, "longer {name}"], label: name };
    for (i in range(0, 12)) {
        a = append(a, name);
        a = append(a, bag.label);
        a = append(a, bag.items[1]);
        a = append(a, a[i]);
    }
    echo("{len(a)} {a[20]} {a[21]} {a[22]} {a[23]} {a[67]} {first_long(bag)}");

    # The loop goes over the list as it was.
    let mut grown = ["x", "y {name}"];
    for (item in grown) grown = append(grown, "{item}!");
    echo("{len(grown)} {grown[2]} {grown[3]}");

    let mut words = ["p{len(a)}", "q{len(a)}"];
    let mut seen = "";
    for (word in words) {
        words[1] = "changed {word}";
        seen = "{seen}{word} ";
    }
    echo("{seen}{words[1]}");

    let mut changing = ["m{len(a)}", "n{len(a)}"];
    let mut result = 0;
    for (item in changing) result = result + even(changing, 3) + len(item);
    echo("{result} {changing[0]}");

    let mut box = Bag { items: ["i {name}", "j {name}"], label: "" };
    for (item in box.items) box = Bag { items: [item], label: "{box.label}{item}" };
    echo("{box.label} {len(box.items)}");

    let mut partial: list<string> = ["start {name}"];
    try {
        for (i in range(0, 5)) partial = append(partial, risky(i));
    } catch (error) {
        echo("caught {error.message} with {len(partial)}");
    }
    try {
        for (item in partial) {
            let pair = [item, risky(3)];
            echo(pair[0]);
        }
    } catch (error) {
        echo("caught {error.message}");
    }
    try {
        echo("{len(collect(3))} {len(collect(5))}");
    } catch (error) {
        echo("caught {error.message}");
    }

    let mut nested: list<list<string>> = [];
    for (i in range(0, 10)) {
        let mut inner: list<string> = [];
        for (j in range(0, i)) inner = append(inner, "{i}-{j}");
        nested = append(nested, inner);
    }
    let mut total = 0;
    for (row in nested) {
        for (cell in row) total += len(cell);
    }
    echo("{total} {nested[9][8]} {len(nested[0])}");
    return 0;
}
"#);
    let expected = [
        "31 leaf tlrlr []",
        "20 12 11 a10 end after end",
        "68 name 20 name 20 longer name 20 a0 a11 name 20",
        "4 x! y name 20!",
        "p68 changed p68 changed changed p68",
        "8 replaced 0",
        "i name 20j name 20 1",
        "caught no 3 with 4",
        "caught no 3",
        "caught no 3",
        "135 9-8 0",
    ];
    assert_eq!(output.lines().collect::<Vec<_>>(), expected);
}

/// `text = text + more` changes the text in place, which nothing else may notice.
#[test]
fn a_text_that_grows_changes_no_other() {
    let printed = run(r#"
struct Note {
    text: string
}

function fails(yes: bool) -> string {
    if (yes) panic("no");

    return "never{1}";
}

function longer(mut text: string) -> null {
    text = text + "+mut{1}";
}

function grown(text: string) -> string {
    let mut own = text;
    for (i in range(0, 40)) own = own + "." + "{i}";

    return own;
}

function main() -> i32 {
    # Another variable, a list, a struct and a closure keep what they had.
    let mut text = "start{1}";
    let before = text;
    let kept = [text];
    let note = Note { text: text };
    let frozen = text;
    let read = fn() -> string => frozen;
    text = text + "-a";
    text = text + "-b" + "{2}";
    let middle = text;
    text += "-c";
    echo("{before} {kept[0]} {note.text} {read()} {middle} {text}");

    # A text that is added to itself, also when it has to move.
    let mut twice = "ab{1}";
    for (i in range(0, 6)) twice = twice + twice + "|" + twice;
    let has_all = contains(twice, "ab1ab1|ab1");
    echo("{len(twice)} {has_all}");

    # One from the source, an empty one, and nothing to add.
    let mut fixed = "fixed";
    fixed = fixed + "";
    fixed = fixed + "!";
    let mut empty = "";
    empty = empty + "" + "";
    echo("{fixed} [{empty}] fixed");

    # An error leaves the text as it was.
    let mut safe = "safe{1}";
    safe = safe + "-one";
    try {
        safe = safe + "-two";
        safe = safe + "-three" + fails(true);
    } catch (error) {
        echo("{error.message}: {safe}");
    }

    longer(safe);
    let same = "same{1}";
    let other = grown(same);
    echo("{safe} {same} {len(other)}");

    # A loop over the list that the text comes from, and one that leaves early.
    let parts = ["x{1}", "y{2}", "z{3}"];
    let mut all = parts[0];
    for (part in parts) {
        if (part == "z3") stop;
        all = part == "x1" ? all : all + part;
        all = all + part;
    }
    echo("{all} {parts[0]} {parts[1]}");

    let mut long = "";
    for (i in range(0, 20000)) long = long + "line " + "{i}" + "\n";
    echo("{len(long)}");

    return 0;
}
"#);

    assert_eq!(
        printed,
        "start1 start1 start1 start1 start1-a-b2 start1-a-b2-c\n\
         2551 true\n\
         fixed! [] fixed\n\
         no: safe1-one-two\n\
         safe1-one-two+mut1 same1 115\n\
         x1x1y2y2 x1 y2\n\
         208890\n"
    );
}
