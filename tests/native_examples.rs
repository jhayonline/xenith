//! The programs in `examples/` compile, and the task tracker works.

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

#[test]
fn every_example_compiles() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut checked = 0;
    for entry in fs::read_dir(examples).unwrap() {
        let example = entry.unwrap().path();
        if !example.join("xenith.toml").is_file() {
            continue;
        }
        let output = Command::new(env!("CARGO_BIN_EXE_xenith"))
            .arg("check")
            .current_dir(&example)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{}: {errors}", example.display());
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn the_task_tracker_keeps_tasks() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("task_tracker");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/task_tracker");
    fs::create_dir_all(project.join("src")).unwrap();
    for file in ["xenith.toml", "src/main.xen"] {
        fs::copy(example.join(file), project.join(file)).unwrap();
    }
    let build = Command::new(env!("CARGO_BIN_EXE_xenith"))
        .arg("build")
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = |arguments: &[&str]| -> Output {
        Command::new(project.join("target/host/debug/task_tracker"))
            .args(arguments)
            .current_dir(&project)
            .output()
            .unwrap()
    };
    assert!(run(&["add", "first"]).status.success());
    assert!(run(&["add", "second"]).status.success());
    assert!(run(&["done", "1"]).status.success());
    assert_eq!(run(&["done", "one"]).status.code(), Some(2));

    let list = run(&["list"]);
    assert_eq!(
        String::from_utf8_lossy(&list.stdout),
        "[x] 1: first\n[ ] 2: second\n"
    );
}

#[test]
fn the_http_example_says_hello() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("http_hello");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/http_hello");
    fs::create_dir_all(project.join("src")).unwrap();
    for file in ["xenith.toml", "src/main.xen"] {
        fs::copy(example.join(file), project.join(file)).unwrap();
    }
    let build = Command::new(env!("CARGO_BIN_EXE_xenith"))
        .arg("build")
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let address = format!("127.0.0.1:{port}");
    let mut server = Server(
        Command::new(project.join("target/host/debug/http_hello"))
            .arg(&address)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    server.wait_until_it_listens(&address);

    let get = |path: &str| -> String {
        let mut stream = TcpStream::connect(&address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let request = format!("GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    let hello = get("/");
    let missing = get("/missing");
    drop(server);

    assert!(hello.starts_with("HTTP/1.1 200 OK\r\n"), "{hello:?}");
    assert!(hello.ends_with("\r\n\r\nHello, World!"), "{hello:?}");
    assert!(
        missing.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "{missing:?}"
    );
}

/// Stops the server when the test ends, also when it fails.
struct Server(Child);

impl Server {
    /// A new program can take many seconds to start on a busy computer.
    fn wait_until_it_listens(&mut self, address: &str) {
        let start = Instant::now();
        while TcpStream::connect(address).is_err() {
            let ended = self.0.try_wait().unwrap();
            assert!(ended.is_none(), "the server ended: {ended:?}");
            assert!(start.elapsed() < Duration::from_secs(120), "the server doesn't listen");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
