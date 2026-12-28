//! `std::task` and `std::tls`: tasks that wait let others run.

use std::{
    ffi::c_void,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use xenith::native::{
    self,
    check::check,
    codegen::{emit_object, link_host},
    project::Project,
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

/// Stops the program when the test ends, also when it fails.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

/// Waits for the server, which can take long to start on a busy computer.
fn wait_for(server: &mut Running, address: &str) {
    let start = Instant::now();
    while TcpStream::connect(address).is_err() {
        if let Some(status) = server.0.try_wait().unwrap() {
            panic!("the server ended with {status}");
        }
        assert!(start.elapsed() < Duration::from_secs(90), "no server");
        thread::sleep(Duration::from_millis(50));
    }
}

fn connect(address: &str) -> TcpStream {
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream
}

fn ask(address: &str, request: &str) -> String {
    let mut stream = connect(address);
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    answer
}

#[test]
fn tasks_take_turns_and_wait_for_each_other() {
    prints(
        r#"
grab { spawn, wait, wait_all, pause } from "std::task";
grab { sleep_millis } from "std::time";

function later(name: string, delay: i64) -> i64 {
    return spawn(fn() -> null {
        sleep_millis(delay);
        echo("{name}");
    });
}

function main() -> i32 {
    for (n in [1, 2]) {
        spawn(fn() -> null {
            for (turn in range(0, 2)) {
                echo("task {n} turn {turn}");
                pause();
            }
        });
    }
    wait_all();

    let slow = later("slow", 400i64);
    later("quick", 10i64);
    wait(slow);
    wait(slow);
    wait(12345i64);
    echo("done");

    later("never", 60000i64);
    return 0;
}
"#,
        "task 1 turn 0\ntask 2 turn 0\ntask 1 turn 1\ntask 2 turn 1\nquick\nslow\ndone\n",
    );
}

#[test]
fn errors_belong_to_the_task_that_raised_them() {
    let (status, output, errors) = run(r#"
grab { spawn, wait_all, pause } from "std::task";

function fails(number: i32) -> null {
    try {
        let items = [1];
        pause();
        echo("{items[number + 1]}");
    } catch (error) {
        pause();
        echo("{number} {error.message}");
    }
}

function main() -> i32 {
    for (number in range(0, 3)) spawn(fn() -> null => fails(number));
    wait_all();

    spawn(fn() -> null {
        let items = [1];
        pause();
        echo("{items[len(items)]}");
    });
    wait_all();

    echo("not reached");
    return 0;
}
"#);
    assert_eq!(output, "0 index out of bounds\n1 index out of bounds\n2 index out of bounds\n");
    assert_eq!(status, Some(1));
    assert!(errors.contains("index out of bounds"), "{errors}");
}

#[test]
fn a_program_that_can_never_go_on_says_so() {
    let (status, _, errors) = run(r#"
grab { spawn, wait } from "std::task";

function main() -> i32 {
    spawn(fn() -> null => wait(2i64));
    spawn(fn() -> null => wait(1i64));
    wait(1i64);
    return 0;
}
"#);
    assert_eq!(status, Some(1));
    assert!(
        errors.contains("every task waits for another one to end"),
        "{errors}"
    );
}

/// Also shows that a library can use tasks, whatever program loads it.
#[test]
fn many_tasks_free_what_they_use() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("tasks");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("xenith.toml"),
        "[package]\nname = \"tasks\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.xen"),
        r#"
grab { spawn, wait_all, pause } from "std::task";

function work(name: string) -> null {
    let mut parts = [name + "!"];
    pause();
    parts = append(parts, name + "?");
    pause();
}

export function round(count: i32) -> null {
    for (n in range(0, count)) {
        let name = "task {n}";
        spawn(fn() -> null => work(name));
    }
    wait_all();
}
"#,
    )
    .unwrap();
    let artifact = native::build(&Project::discover(&root).unwrap()).unwrap();
    unsafe {
        let library = libloading::Library::new(&artifact.executable).unwrap();
        let live = library
            .get::<unsafe extern "C" fn() -> i64>(b"xenith_rc_live")
            .unwrap();
        let round = library.get::<Export>(b"xenith_export_round").unwrap();
        for _ in 0..5 {
            let mut count = 2000i32;
            let argument = (&raw mut count).cast();
            assert_eq!(round(1, &argument, &0, std::ptr::null_mut()), 1);
            assert_eq!(live(), 0);
        }
    }
}

#[test]
fn a_slow_request_does_not_hold_up_others() {
    let directory = tempfile::tempdir().unwrap();
    let address = free_address();
    let program = build(
        directory.path(),
        r#"
grab { args } from "std::env";
grab { spawn } from "std::task";
grab { sleep_millis } from "std::time";
grab { bind, accept, read, write, close } from "std::net";

function main() -> i32 {
    let listener = bind(args()[1], 64i64);
    while (true) {
        let connection = accept(listener);
        spawn(fn() -> null {
            let request = read(connection, 100i64);
            if (len(request) > 0 && request[0] == 115) sleep_millis(3000i64);
            write(connection, request);
            close(connection);
        });
    }
    return 0;
}
"#,
    );
    let mut server = Running(Command::new(program).arg(&address).spawn().unwrap());
    wait_for(&mut server, &address); // It says nothing, which must not matter.
    let slow = thread::spawn({
        let address = address.clone();
        move || ask(&address, "slow")
    });
    thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    for _ in 0..20 {
        assert_eq!(ask(&address, "quick"), "quick");
    }
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(!slow.is_finished());
    assert_eq!(slow.join().unwrap(), "slow");
}

#[test]
fn sockets_time_out_and_can_be_closed_by_another_task() {
    prints(
        r#"
grab { spawn, wait_all } from "std::task";
grab { sleep_millis } from "std::time";
grab { bind, accept, connect, read, close, timeout, local_address } from "std::net";

function try_read(connection: i64) -> null {
    try {
        read(connection, 10i64);
    } catch (error) {
        echo("{error.message}");
    }
}

function main() -> i32 {
    let listener = bind("127.0.0.1:0", 8i64);
    let client = connect(local_address(listener));
    let served = accept(listener);

    timeout(served, 50i64, 50i64);
    try_read(served);
    spawn(fn() -> null => sleep_millis(1i64));
    try_read(served);

    spawn(fn() -> null => try_read(client));
    sleep_millis(20i64);
    close(client);
    wait_all();
    return 0;
}
"#,
        "the TCP connection took too long\nthe TCP connection took too long\nthe TCP connection was closed by another task\n",
    );
}

/// After a question that was sent, a read waits for the answer right away.
#[test]
fn reads_after_writes_wait_for_the_answer() {
    prints(
        r#"
grab { spawn, wait_all } from "std::task";
grab { sleep_millis } from "std::time";
grab { bind, accept, connect, read, write, close, timeout, local_address } from "std::net";

function answer(served: i64) -> null {
    while (true) {
        let question = read(served, 100i64);
        if (len(question) == 0) return;
        if (question[0] == 115) sleep_millis(200i64);
        write(served, question);
    }
}

function ask(client: i64, question: string) -> string {
    try {
        write(client, bytes(question));
        return "{len(read(client, 100i64))}";
    } catch (error) {
        return error.message;
    }
}

function talk(address: string, right: list<i32>) -> null {
    let mut count = right;
    let client = connect(address);
    for (i in range(0, 20)) if (ask(client, "hello") == "5") count[0] += 1;
    close(client);
}

function main() -> i32 {
    let listener = bind("127.0.0.1:0", 1024i64);
    let address = local_address(listener);
    spawn(fn() -> null {
        for (i in range(0, 92)) {
            let served = accept(listener);
            spawn(fn() -> null {
                answer(served);
                close(served);
            });
        }
    });

    let client = connect(address);
    echo(ask(client, "one") + " " + ask(client, "four"));
    timeout(client, 50i64, 50i64);
    echo(ask(client, "slow"));
    sleep_millis(250i64);
    echo("{len(read(client, 100i64))}");
    timeout(client, 0i64, 0i64);
    echo(ask(client, "slow"));
    close(client);

    # The next one may get the same number, and has no limit.
    let next = connect(address);
    echo(ask(next, "a") + " " + ask(next, "slow"));
    close(next);

    let right = [0];
    for (i in range(0, 90)) spawn(fn() -> null => talk(address, right));
    wait_all();
    echo("{right[0]}");
    close(listener);

    return 0;
}
"#,
        "3 4\nthe TCP connection took too long\n4\n4\n1 4\n1800\n",
    );
}

#[test]
fn databases_and_programs_let_tasks_run() {
    prints(
        r#"
grab { spawn, wait_all } from "std::task";
grab { sleep_millis } from "std::time";
grab { open, execute, prepare, step, column_string, finalize, close } from "std::db";
grab { run } from "std::process";

function count(database: i64, limit: i32) -> null {
    let query = prepare(database, "with recursive n(i) as (select 1 union all select i + 1 from n where i < {limit}) select count(*) from n");
    step(query);
    echo("counted {column_string(query, 0)}");
    finalize(query);
}

function main() -> i32 {
    let database = open(":memory:");
    spawn(fn() -> null => count(database, 5000000));
    spawn(fn() -> null => count(database, 3));
    spawn(fn() -> null {
        try {
            execute(database, "select nothing");
        } catch (error) {
            echo("{error.message}");
        }
    });
    spawn(fn() -> null {
        for (i in range(0, 5)) sleep_millis(1i64);
        echo("others ran");
    });
    wait_all();
    close(database);

    spawn(fn() -> null {
        match run("sh", ["-c", "sleep 1; echo out"]) {
            Pass(output) => echo("{output.status} {output.stdout}")
            Fail(error) => echo("{error.message}")
        }
    });
    spawn(fn() -> null => sleep_millis(10i64));
    spawn(fn() -> null {
        echo("others ran");
    });
    wait_all();
    return 0;
}
"#,
        "others ran\ncounted 5000000\ncounted 3\nnear \"nothing\": syntax error\nothers ran\n0 out\n\n",
    );
}

#[test]
fn workers_share_a_listener_and_are_started_again() {
    let directory = tempfile::tempdir().unwrap();
    let address = free_address();
    let program = build(
        directory.path(),
        r#"
grab { args, exit } from "std::env";
grab { spawn, wait_all, workers } from "std::task";
grab { bind, accept, read, write, close } from "std::net";

function main() -> i32 {
    let listener = bind(args()[1], 64i64);
    spawn(fn() -> null => null);
    wait_all();
    let number = workers(2);
    while (true) {
        let connection = accept(listener);
        spawn(fn() -> null {
            let request = read(connection, 100i64);
            if (len(request) > 0 && request[0] == 120) exit(3);
            write(connection, bytes("worker {number}"));
            close(connection);
        });
    }
    return 0;
}
"#,
    );
    let mut server = Running(
        Command::new(program)
            .arg(&address)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_for(&mut server, &address);
    for _ in 0..3 {
        assert!(ask(&address, "hello").starts_with("worker "));
        assert_eq!(ask(&address, "x"), "");
    }
    assert!(ask(&address, "hello").starts_with("worker "));

    // Without the first process, the others end too.
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    let start = Instant::now();
    while TcpStream::connect(&address).is_ok() {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(20));
    }
}

/// Starts a program that writes "ready", sends it signals with time between them, and gives how
/// it ended and what it wrote.
fn stopped(source: &str, ready: usize, waits: &[u64]) -> (std::process::ExitStatus, String) {
    let directory = tempfile::tempdir().unwrap();
    let written = directory.path().join("written");
    let mut program = Running(
        Command::new(build(directory.path(), source))
            .stdout(fs::File::create(&written).unwrap())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while fs::read_to_string(&written).unwrap().matches("ready").count() < ready {
        assert!(start.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(10));
    }
    for wait in waits {
        thread::sleep(Duration::from_millis(*wait));
        let sent = Command::new("kill").arg("-TERM").arg(program.0.id().to_string()).status().unwrap();
        assert!(sent.success());
    }
    (program.0.wait().unwrap(), fs::read_to_string(&written).unwrap())
}

const FINISHES: &str = r#"
grab { wait_for_stop, workers, spawn } from "std::task";
grab { sleep_millis } from "std::time";
grab { write_stdout_line } from "std::io";

function main() -> i32 {
    WORKERS
    spawn(fn() -> null {
        while (true) sleep_millis(20i64);
    });
    spawn(fn() -> null {
        sleep_millis(50i64);
        write_stdout_line("ready");
    });
    wait_for_stop();
    sleep_millis(LEFTi64);
    write_stdout_line("done");
    return 0;
}
"#;

#[test]
fn a_program_finishes_after_a_signal() {
    use std::os::unix::process::ExitStatusExt;

    let quick = FINISHES.replace("WORKERS", "").replace("LEFT", "200");
    let (status, written) = stopped(&quick, 1, &[0, 50]);
    assert_eq!((status.code(), written.as_str()), (Some(0), "ready\ndone\n"));

    // Another signal later ends it at once.
    let slow = FINISHES.replace("WORKERS", "").replace("LEFT", "60000");
    let (status, written) = stopped(&slow, 1, &[0, 700]);
    assert_eq!((status.signal(), written.as_str()), (Some(15), "ready\n"));
}

#[test]
fn workers_finish_after_a_signal() {
    let source = FINISHES.replace("WORKERS", "workers(3);").replace("LEFT", "700");
    let (_, written) = stopped(&source, 3, &[0]);
    assert_eq!(written.matches("done").count(), 3, "{written}");
}

/// A certificate for `localhost` that signs itself. `None` without the `openssl` program.
fn certificate(directory: &Path) -> Option<()> {
    let config = directory.join("openssl.cnf");
    fs::write(
        &config,
        "[req]\ndistinguished_name=name\nx509_extensions=more\nprompt=no\n[name]\nCN=localhost\n\
         [more]\nsubjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=critical,CA:true\n",
    )
    .unwrap();
    let made = Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2"])
        .args(["-keyout", "key.pem", "-out", "cert.pem", "-config"])
        .arg(&config)
        .current_dir(directory)
        .output()
        .ok()?;
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    Some(())
}

#[test]
fn tls_encrypts_and_checks_who_is_there() {
    let directory = tempfile::tempdir().unwrap();
    if certificate(directory.path()).is_none() {
        eprintln!("skipped: there is no `openssl` to make a certificate with");
        return;
    }
    let program = build(
        directory.path(),
        r#"
grab { spawn, wait_all } from "std::task";
grab { bind, accept, connect as connect_plainly, read, write, close, local_address } from "std::net";
grab { server, secure, connect, connect_trusting, upgrade, upgrade_trusting, upgrade_unchecked, TlsError } from "std::tls";
grab { Outcome } from "std::outcome";

function say(text: string) -> null {
    echo("{text}");
}

function answer(context: i64, connection: i64) -> null {
    match secure(context, connection) {
        Pass(done) => send_back(connection)
        Fail(error) => say("refused")
    }
    close(connection);
}

function send_back(connection: i64) -> null {
    let request = read(connection, 100i64);
    let mut all = request;
    for (i in range(0, 18)) all += all;
    write(connection, all);
}

function talk(connection: i64) -> null {
    write(connection, bytes("hello"));
    let mut length = 0;
    while (true) {
        let part = read(connection, 65536i64);
        if (len(part) == 0) stop;
        length += len(part);
    }
    say("read {length}");
    close(connection);
}

function visit(address: string, host: string) -> null {
    match connect_trusting(address, host, "cert.pem") {
        Pass(connection) => talk(connection)
        Fail(error) => say("not {host}")
    }
}

function go_on(connection: i64, upgraded: Outcome<null, TlsError>, name: string) -> null {
    match upgraded {
        Pass(done) => talk(connection)
        Fail(error) => say("not upgraded {name}")
    }
}

function main() -> i32 {
    match server("cert.pem", "missing.pem") {
        Pass(context) => say("?")
        Fail(error) => say(error.code)
    }

    let context = match server("cert.pem", "key.pem") {
        Pass(context) => context
        Fail(error) => 0i64
    };
    let listener = bind("127.0.0.1:0", 64i64);
    let address = local_address(listener);
    let expected = 10;
    spawn(fn() -> null {
        for (i in range(0, expected)) {
            let connection = accept(listener);
            spawn(fn() -> null => answer(context, connection));
        }
    });

    for (i in range(0, 2)) spawn(fn() -> null => visit(address, "localhost"));
    let last = spawn(fn() -> null => visit(address, "127.0.0.1"));
    visit(address, "example.com");
    match connect(address, "localhost") {
        Pass(connection) => say("trusted")
        Fail(error) => say("not trusted")
    }
    let first = connect_plainly(address);
    go_on(first, upgrade_trusting(first, "localhost", "cert.pem"), "trusting");
    let second = connect_plainly(address);
    go_on(second, upgrade_unchecked(second, "example.com"), "unchecked");
    let third = connect_plainly(address);
    go_on(third, upgrade(third, "localhost"), "system");
    let fourth = connect_plainly(address);
    go_on(fourth, upgrade_trusting(fourth, "example.com", "cert.pem"), "other");
    let plain = connect_plainly(address);
    write(plain, bytes("GET / HTTP/1.1\r\n\r\n"));
    wait_all();
    return 0;
}
"#,
    );
    let output = Command::new(program)
        .current_dir(directory.path())
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    if errors.contains("no TLS library was found") {
        eprintln!("skipped: there is no TLS library");
        return;
    }
    let text = String::from_utf8(output.stdout).unwrap();
    let mut lines: Vec<_> = text.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "XEN-TLS",
            "not example.com",
            "not trusted",
            "not upgraded other",
            "not upgraded system",
            "read 1310720",
            "read 1310720",
            "read 1310720",
            "read 1310720",
            "read 1310720",
            "refused",
            "refused",
            "refused",
            "refused",
            "refused",
        ],
        "{errors}"
    );
    assert!(output.status.success(), "{errors}");
}
