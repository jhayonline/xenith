//! `let user: User = deserialize(text);`: what a call makes comes from the place that wants it.

use std::{path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

const BASE: &str = r#"
struct User { name: string, age: i32 = 0 }
struct Team { lead: User, others: list<User> = [] }
struct Request { body: string }

function read<T>(request: Request) -> T { return deserialize(request.body); }
function read_all<T>(request: Request) -> list<T> { return deserialize(request.body); }
function ama() -> Request { return Request { body: "{{\"name\": \"Ama\", \"age\": 30}}" }; }
"#;

fn run(source: &str) -> String {
    let program = parse(Path::new("main.xen"), &format!("{BASE}{source}")).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn errors(source: &str) -> Vec<String> {
    let program = parse(Path::new("main.xen"), &format!("{BASE}{source}")).unwrap();
    let errors = check(&program).err().unwrap_or_default();
    errors.into_iter().map(|error| error.message).collect()
}

#[test]
fn a_variable_says_what_a_call_makes() {
    let output = run(r#"
    function main() -> i32 {
        let text = "{{\"name\": \"Kofi\"}}";
        let user: User = deserialize(text);
        let same: User = text.deserialize();
        let numbers: list<i32> = deserialize("[1, 2]");
        let nobody: Option<User> = deserialize("null");
        let mut form: User = ama().read();
        echo("{user.name} {same.name} {len(numbers)} {form.name} {form.age} {serialize(nobody)}");

        form = read(Request { body: text });
        echo(form.name);

        let fields = { "name": ["Efua"], "age": ["7"] };
        let sent: User = fields_decode(fields);
        echo("{sent.name} {sent.age}");
        return 0;
    }"#);
    assert_eq!(output, "Kofi Kofi 2 Ama 30 null\nKofi\nEfua 7\n");
}

#[test]
fn so_do_results_parameters_and_parts() {
    let output = run(r#"
    function load() -> User { return ama().read(); }
    function name_of(user: User) -> string { return user.name; }
    function maybe(yes: bool) -> Option<User> {
        if (!yes) return None;

        return Some(ama().read());
    }

    function main() -> i32 {
        let request = ama();
        let team = Team {
            lead: request.read(),
            others: [request.read(), deserialize(request.body)]
        };
        let mut other: Team = { lead: request.read() };
        other.lead = request.read();

        let mut users: map<string, User> = { "a": request.read() };
        users["b"] = request.read();

        let picked: User = len(users) == 2 ? request.read() : load();
        let matched: User = match maybe(true) {
            Some(user) => user
            None => request.read()
        };
        let make = fn(from: Request) -> User => from.read();
        let make_later = fn(from: Request) -> User {
            return from.read();
        };
        echo(load().name + name_of(request.read()) + team.lead.name + team.others[1].name + other.lead.name);
        echo(users["b"].name + picked.name + matched.name + make(request).name + make_later(request).name);
        return 0;
    }"#);
    assert_eq!(output, "AmaAmaAmaAmaAma\nAmaAmaAmaAmaAma\n");
}

#[test]
fn a_list_or_a_task_of_what_is_made_works_too() {
    let output = run(r#"
    async function load<T>(request: Request) -> T { return request.read(); }

    async function main() -> i32 {
        let users: list<User> = read_all(Request { body: "[{{\"name\": \"Ama\"}}]" });
        let user: User = await load(ama());
        echo("{users[0].name} {user.age}");
        return 0;
    }"#);
    assert_eq!(output, "Ama 30\n");
}

#[test]
fn only_arguments_that_show_the_type_have_to() {
    let output = run(r#"
    function part<T>(items: list<T>, start: i32, end: i32) -> list<T> {
        let mut found: list<T> = [];
        for (i in range(start, end)) found = append(found, items[i]);

        return found;
    }

    function main() -> i32 {
        let names = ["a", "b", "c"];
        let half = len(names) / 2;
        echo("{len(part(names, half, len(names) - 0))} {len(part(names, 0, len(names) - 1))}");
        return 0;
    }"#);
    assert_eq!(output, "2 2\n");
}

#[test]
fn nothing_is_guessed() {
    let main = |body: &str| errors(&format!("function main() -> i32 {{ {body} return 0; }}"));
    let has = |body: &str, message: &str| {
        let found = main(body);
        assert!(found.iter().any(|error| error.contains(message)), "{body}: {found:?}");
    };
    has("let user = deserialize(\"1\");", "deserialize needs the type to make, as in `let user: User = deserialize(...);`");
    has("let user = ama().read();", "cannot infer all type arguments for `read`: say what it makes");
    has("let users: User = read_all(ama());", "cannot infer all type arguments for `read_all`");
    has("let user: User = deserialize(1);", "deserialize takes one string");
    has("let user: User = deserialize<Team>(\"1\");", "Team");
    has("let data: bytes = deserialize(\"1\");", "cannot make `bytes` from JSON");
}
