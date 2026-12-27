//! `async function`, `async fn` and `await`.

use std::{
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use xenith::native::{
    self,
    check::check,
    codegen::{emit_object, link_host},
    project::Project,
    syntax,
};

type Export = unsafe extern "C" fn(i64, *const *mut c_void, *const i64, *mut c_void) -> i64;

fn build(directory: &Path, source: &str) -> PathBuf {
    let main = directory.join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.join("main.o");
    let executable = directory.join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    executable
}

/// The status, what was written, and the errors.
fn run(source: &str) -> (Option<i32>, String, String) {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(build(directory.path(), source))
        .current_dir(directory.path())
        .output()
        .unwrap();
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[track_caller]
fn prints(source: &str, expected: &str) {
    let (status, output, errors) = run(source);
    assert_eq!(output, expected, "{errors}");
    assert_eq!(status, Some(0), "{errors}");
}


/// The first message of what is wrong with a program.
fn refused(source: &str) -> String {
    match syntax::parse(Path::new("main.xen"), source) {
        Err(errors) => errors[0].message.clone(),
        Ok(program) => check(&program).expect_err("a program with a mistake")[0].message.clone(),
    }
}

/// `main` with what every test here can use before it.
fn with_users(main: &str) -> String {
    format!(
        r#"
grab {{ sleep_millis, monotonic_millis }} from "std::time";
grab {{ pause }} from "std::task";

struct User {{
    id: i64,
    name: string,
    tags: list<string>
}}

async function load(id: i64) -> User {{
    sleep_millis(100i64);
    if (id < 0) panic("no user {{id}}");

    return User {{
        id: id,
        name: "user {{id}}",
        tags: ["a", "b"]
    }};
}}

async function main() -> i32 {{
{main}
    return 0;
}}
"#
    )
}

#[test]
fn calls_without_await_run_at_the_same_time() {
    let source = with_users(
        r#"
    let start = monotonic_millis();
    let first = load(1);
    let second = load(2);
    echo((await first).name + " and " + (await second).name + ", " + (await first).tags[1]);
    let together = monotonic_millis() - start;

    let ids: list<i64> = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20];
    let all = await ids.map(load);
    echo("{len(all)} {all[0].name} {all[19].name}");
    let many = monotonic_millis() - start - together;

    await load(3);
    await load(4);
    let after = monotonic_millis() - start - together - many;
    echo("{together < 190} {many < 900} {after >= 200}");
"#,
    );
    prints(&source, "user 1 and user 2, b\n20 user 1 user 20\ntrue true true\n");
}

#[test]
fn errors_come_out_of_await() {
    let source = with_users(
        r#"
    let bad = load(-1);
    for (attempt in [1, 2]) {
        try {
            await bad;
        } catch (error) {
            echo("{attempt} {error.message} {error.name} {error.code} {error.function} {error.line}");
        }
    }

    try {
        await load(-2);
    } catch (error) {
        echo("{error.message} {error.function} {error.line}");
    }

    let ids: list<i64> = [1, -3];
    try {
        await ids.map(load);
    } catch (error) {
        echo(error.message);
    }
"#,
    );
    let (status, output, errors) = run(&source);
    assert_eq!(
        output,
        "1 no user -1 Panic XEN300 load 13\n2 no user -1 Panic XEN300 load 13\nno user -2 load 13\nno user -3\n"
    );
    assert_eq!((status, errors.as_str()), (Some(0), ""));
}

#[test]
fn an_error_that_nobody_waits_for_is_reported() {
    let source = with_users(
        r#"
    load(-1);
    sleep_millis(150i64);
    echo("still here");
"#,
    );
    let (status, output, errors) = run(&source);
    assert_eq!((status, output.as_str()), (Some(0), "still here\n"));
    assert!(errors.contains("no user -1") && errors.contains("main.xen:13:"), "{errors}");

    // An error that is waited for but not caught ends the program.
    let (status, output, errors) = run(&with_users("await load(-1);\necho(\"never\");"));
    assert_eq!((status, output.as_str()), (Some(1), ""));
    assert!(errors.contains("no user -1"), "{errors}");
}

#[test]
fn results_can_be_of_any_type() {
    prints(
        r#"
async function nothing() -> null { }
async function number() -> i32 { return 7; }
async function fraction() -> float { return 1.5; }
async function truth() -> bool { return true; }
async function data() -> bytes { return bytes("abc"); }
async function pair() -> tuple<i32, string> { return (1, "x"); }
async function adder() -> fn(i32) -> i32 { let k = 5; return fn(n: i32) -> i32 => n + k; }
async function lists() -> map<string, list<i32>> { return { "a": [1, 2] }; }
async function maybe(n: i32) -> Option<string> { if (n > 0) return Some("some {n}"); return None; }
async function deep() -> string { return "deep"; }
async function deeper() -> Task<string> { return deep(); }
async function twice<T>(value: T) -> list<T> { return [value, value]; }

struct Holder {
    task: Task<string>
}

async function main() -> i32 {
    let tasks = (number(), fraction(), truth());
    let bytes_task = data();
    let pair_task = pair();
    let adder_task = adder();
    let lists_task = lists();
    let some = maybe(2);
    let none = maybe(0);
    let strings = twice("s");
    let done = nothing();
    await done;

    echo("{await tasks[0]} {await tasks[1]} {await tasks[2]} {len(await bytes_task)}");
    let add = await adder_task;
    let key = "a";
    echo("{(await pair_task)[1]} {add(1)} {(await lists_task)[key][1]}");
    echo(match await some { Some(text) => text None => "none" });
    echo(match await none { Some(text) => text None => "none" });
    echo((await strings)[1] + "{len(await twice(4))}" + await await deeper());
    echo("{len(await [nothing(), nothing()])} {(await [fraction(), fraction()])[1]}");

    let holder = Holder { task: deep() };
    echo(await holder.task);
    return 0;
}
"#,
        "7 1.5 true 3\nx 6 2\nsome 2\nnone\ns2deep\n2 1.5\ndeep\n",
    );
}

#[test]
fn async_functions_fit_where_ordinary_ones_do() {
    let source = with_users(
        r#"
    echo(call(load, 1));
    echo(call(async fn(id: i64) -> User { return await load(id + 1); }, 1));

    let routes: list<Route> = [Route { run: load }, { run: async fn(id: i64) -> User => await load(id * 10) }];
    for (route in routes) {
        let run = route.run;
        echo(run(3).name);
    }

    let double = async fn(n: i32) -> i32 => n * 2;
    let running = double(21);
    echo("{await running} {await double(4)}");
    echo((await apply(fn() -> Task<User> => load(5))).name);
}

struct Route {
    run: fn(i64) -> User
}

function call(handler: fn(i64) -> User, id: i64) -> string { return handler(id).name; }

function apply<T>(work: fn() -> T) -> T { return work(); }

function unused() -> i32 {
"#,
    )
    .replacen("load(5))).name);\n}", "load(5))).name);\n    return 0;\n}", 1);
    prints(&source, "user 1\nuser 2\nuser 3\nuser 30\n42 8\nuser 5\n");
}

#[test]
fn mistakes_are_explained() {
    let user = "struct User {\n    name: string\n}\nasync function load() -> User { return User { name: \"a\" }; }\nfunction plain() -> i32 { return 1; }\nfunction show(user: User) -> null { echo(user.name); }\n";
    let main = |body: &str| refused(&format!("{user}async function main() -> i32 {{ {body} return 0; }}"));
    assert_eq!(main("show(load());"), "argument 1 to `show` has type `Task<User>`, but the parameter expects `User`");
    assert_eq!(main("let user: User = load();"), "type mismatch for `user`: expected `User`, found `Task<User>`");
    assert_eq!(main("let user = load(); let name = user.name;"), "a `Task<User>` has no field `name`: `await` its result first");
    assert_eq!(main("await plain();"), "nothing to `await`: `plain` isn't an `async` function, and gives a `i32`");
    assert_eq!(main("let one = 1; await one;"), "nothing to `await`: this is a `i32`, not a task");
    assert_eq!(main("let same = load() == load();"), "a `Task<User>` can't be compared: `await` its result first");
    assert!(main("json_encode(load());").contains("a task has no JSON form"));
    assert!(main("let task = async load();").starts_with("`async` belongs before `function` or `fn`"));

    let outside = "`await` can only be used in an `async function` or an `async fn`";
    assert_eq!(refused(&format!("{user}function main() -> i32 {{ await load(); return 0; }}")), outside);
    assert_eq!(refused(&format!("{user}function main() -> i32 {{ echo(\"{{(await load()).name}}\"); return 0; }}")), outside);
    let changes = "async function change(mut n: i32) -> null { n = 1; }\nfunction main() -> i32 { return 0; }";
    assert!(refused(changes).starts_with("an `async` function can't have `mut` parameters"));
}

#[test]
fn a_program_can_have_its_own_task() {
    prints(
        "struct Task {\n    title: string\n}\nasync function find() -> Task { return Task { title: \"mine\" }; }\nasync function main() -> i32 { let task: Task<Task> = find(); echo((await task).title); return 0; }",
        "mine\n",
    );
    prints(
        "struct Task<T> {\n    value: T\n}\nfunction main() -> i32 { let task: Task<i32> = Task<i32> { value: 3 }; echo(\"{task.value}\"); return 0; }",
        "3\n",
    );
}

#[test]
fn a_task_that_waits_for_itself_is_an_error() {
    prints(
        r#"
grab { pause } from "std::task";

async function wait_in(tasks: map<string, Task<i32>>) -> i32 {
    pause();
    return await tasks["me"];
}

async function main() -> i32 {
    let mut tasks: map<string, Task<i32>> = {};
    tasks["me"] = wait_in(tasks);
    try {
        await tasks["me"];
    } catch (error) {
        echo(error.message);
    }
    return 0;
}
"#,
        "a task can't wait until it is over itself\n",
    );
}

#[test]
fn modules_export_async_functions() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("shop.xen"),
        "export struct Item {\n    n: i32\n}\nexport async function find(n: i32) -> Item { return await hidden(n); }\nexport async function price(item: Item) -> i32 { return item.n * 2; }\nasync function hidden(n: i32) -> Item { return Item { n: n }; }\n",
    )
    .unwrap();
    let source = "grab { find, Item } from \"shop\";\ngrab * as shop from \"shop\";\nasync function main() -> i32 {\n    let item = await find(4);\n    let price = item.price();\n    let other: Task<shop.Item> = shop.find(1);\n    let direct: fn(i32) -> Item = shop.find;\n    echo(\"{await price} {await item.price()} {(await other).n} {direct(9).n}\");\n    return 0;\n}";
    let output = Command::new(build(directory.path(), source)).output().unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "8 8 1 9\n");
}

/// Results that are waited for, that nobody wants, that come before the wait and after, and
/// errors all free what they had. The library's `async` function is waited for by the host.
#[test]
fn tasks_free_their_results() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("tasks");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("xenith.toml"), "[package]\nname = \"tasks\"\nversion = \"0.1.0\"\n").unwrap();
    fs::write(
        root.join("src/main.xen"),
        r#"
grab { wait_all, pause } from "std::task";

struct Work {
    name: string,
    parts: list<string>
}

async function work(name: string, fails: bool) -> Work {
    let parts = [name + "!"];
    pause();
    if (fails) panic("failed " + name);

    return Work {
        name: name + "?",
        parts: append(parts, name)
    };
}

async function pass_on(task: Task<Work>) -> Work {
    return await task;
}

export async function round(count: i32) -> null {
    let mut kept: list<Task<Work>> = [];
    for (n in range(0, count)) {
        let name = "task {n}";
        let early = work(name, false);
        work(name, false);
        let failing = work(name, true);
        kept = append(kept, pass_on(early));

        if (n - n / 3 * 3 == 0) await early;
        try {
            await failing;
        } catch (error) {
        }
    }

    let done = await kept;
    if (len(done) != count) panic("some are missing");
    wait_all();
}
"#,
    )
    .unwrap();
    let artifact = native::build(&Project::discover(&root).unwrap()).unwrap();
    unsafe {
        let library = libloading::Library::new(&artifact.executable).unwrap();
        let live = library.get::<unsafe extern "C" fn() -> i64>(b"xenith_rc_live").unwrap();
        let round = library.get::<Export>(b"xenith_export_round").unwrap();
        for _ in 0..5 {
            let mut count = 500i32;
            let argument = (&raw mut count).cast();
            assert_eq!(round(1, &argument, &0, std::ptr::null_mut()), 1);
            assert_eq!(live(), 0);
        }
    }
}
