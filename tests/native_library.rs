//! Programs without `main` are libraries that other programs can load.

use std::{
    ffi::{CStr, c_char, c_void},
    sync::Mutex,
};
use xenith::native::{self, project::Project};

type Export = unsafe extern "C" fn(i64, *const *mut c_void, *const i64, *mut c_void) -> i64;
type Host = unsafe extern "C" fn(i64, *mut *mut c_void, *mut c_void);

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Body {
    x: f64,
    y: f64,
    hits: i32,
    _pad: i32,
}

const SOURCE: &str = r#"
grab { Body, spawn, lucky, grow } from "engine";

struct Pair { body: Body, name: string }

export function move(mut body: Body, step: float) -> null {
    body.x += step;
    body.y += lucky(2);
    if (body.x > 100.0) { panic("too far"); }
}
export function start() -> i32 {
    let first = spawn(Pair { body: Body { x: 1.0, y: 2.0, hits: 7 }, name: "a" + "b" });
    let second = spawn(Body { x: 3.0, y: 0.0, hits: 0 });
    let mut body = Body { x: 0.5, y: 0.0, hits: 1 };
    let doubled = body.grow(4);
    return first * 100 + second * 10 + doubled + body.hits;
}
function hidden() -> null { }
export function generic<T>(value: T) -> T { return value; }
"#;

const ENGINE: &str = r#"
export struct Body { x: float, y: float, hits: i32, pad: i32 = 0 }
export external function spawn<T>(value: T) -> i32;
export external function lucky(n: i32) -> float;
export external function grow(mut body: Body, by: i32) -> i32;
"#;

static SPAWNED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The numbers come from the order in the description.
unsafe extern "C" fn host(function: i64, arguments: *mut *mut c_void, result: *mut c_void) {
    let externals = EXTERNALS.lock().unwrap();
    unsafe {
        let first = *arguments;
        match externals[function as usize].as_str() {
            "spawn Pair" => {
                let body = *first.cast::<Body>();
                let text = *first.byte_add(24).cast::<*const u8>();
                let length = *first.byte_add(32).cast::<i64>();
                let text = std::slice::from_raw_parts(text, length as usize);
                let text = String::from_utf8_lossy(text);
                SPAWNED.lock().unwrap().push(format!("{} {} {} {text}", body.x, body.y, body.hits));
                *result.cast::<i32>() = 1;
            }
            "spawn Body" => {
                SPAWNED.lock().unwrap().push(format!("{}", *first.cast::<f64>()));
                *result.cast::<i32>() = 2;
            }
            "lucky i32" => *result.cast::<f64>() = f64::from(*first.cast::<i32>()) / 4.0,
            "grow Body i32" => {
                let by = *(*arguments.add(1)).cast::<i32>();
                (*first.cast::<Body>()).hits *= by;
                *result.cast::<i32>() = by * 2;
            }
            other => panic!("unexpected {other}"),
        }
    }
}

static EXTERNALS: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[test]
fn a_program_can_load_a_library() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("game");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("xenith.toml"), "[package]\nname = \"game\"\nversion = \"0.1.0\"\n").unwrap();
    std::fs::write(root.join("src/main.xen"), SOURCE).unwrap();
    std::fs::write(root.join("src/engine.xen"), ENGINE).unwrap();
    let project = Project::discover(&root).unwrap();
    let artifact = native::build(&project).unwrap();
    assert!(artifact.library);
    assert!(native::run(&project).is_err());

    let library = unsafe { libloading::Library::new(&artifact.executable) }.unwrap();
    let description = unsafe {
        let text = library.get::<*const c_char>(b"xenith_interface").unwrap();
        CStr::from_ptr(text.into_raw().into_raw().cast()).to_str().unwrap().to_owned()
    };
    let description: serde_json::Value = serde_json::from_str(&description).unwrap();
    let names = |kind: &str| -> Vec<String> {
        let functions = description[kind].as_array().unwrap();
        functions.iter().map(|f| f["name"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(names("functions"), ["move", "start"]);
    let moving = &description["functions"][0];
    assert_eq!(
        moving["parameters"],
        serde_json::json!([
            { "name": "body", "type": "Body", "mutable": true },
            { "name": "step", "type": "float", "mutable": false },
        ])
    );
    assert_eq!(moving["result"], "null");
    let pair = description["structs"].as_array().unwrap().iter().find(|s| s["name"] == "Pair").unwrap();
    assert_eq!(pair["size"], 40);
    // A string is two values of eight bytes, and a struct's are those of its fields.
    assert_eq!(
        pair["fields"][1],
        serde_json::json!({ "name": "name", "type": "string", "offset": 24, "lanes": [8, 8] })
    );
    let lanes: Vec<usize> = pair["fields"][0]["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lane| lane.as_u64().unwrap() as usize)
        .collect();
    assert!(lanes.iter().sum::<usize>() <= 24 && !lanes.is_empty(), "{lanes:?}");

    *EXTERNALS.lock().unwrap() = description["externals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|external| {
            let types = external["parameters"].as_array().unwrap().iter();
            types.fold(external["name"].as_str().unwrap().to_owned(), |text, parameter| {
                text + " " + parameter["type"].as_str().unwrap()
            })
        })
        .collect();

    unsafe {
        let start = *library.get::<Export>(b"xenith_export_start").unwrap();
        let moving = *library.get::<Export>(b"xenith_export_move").unwrap();
        let pending = library.get::<*const i8>(b"xenith_error").unwrap().into_raw().into_raw() as *const i8;
        let clear = *library.get::<unsafe extern "C" fn()>(b"xenith_error_clear").unwrap();
        let message = *library.get::<unsafe extern "C" fn() -> *const u8>(b"xenith_error_message").unwrap();
        let length = *library.get::<unsafe extern "C" fn() -> i64>(b"xenith_error_message_len").unwrap();
        let error = || {
            let text = std::slice::from_raw_parts(message(), length() as usize);
            String::from_utf8_lossy(text).into_owned()
        };
        let mut result = 0i32;
        let out = (&raw mut result).cast();

        // Nothing provides the external functions yet.
        assert_eq!(start(1, std::ptr::null(), std::ptr::null(), out), 0);
        assert!(error().contains("external functions only work in a library"), "{}", error());
        clear();

        let place: *mut Option<Host> = library.get::<Option<Host>>(b"xenith_host").unwrap().into_raw().into_raw().cast();
        *place = Some(host);
        assert_eq!(start(1, std::ptr::null(), std::ptr::null(), out), 1);
        assert_eq!(result, 100 + 20 + 8 + 4);
        assert_eq!(*SPAWNED.lock().unwrap(), ["1 2 7 ab", "3"]);

        let body = |x: f64| Body { x, y: 0.0, hits: 3, _pad: 0 };
        let mut bodies = [body(0.0), body(10.0), body(99.5), body(1.0)];
        let mut step = 1.0f64;
        let arguments = [bodies.as_mut_ptr().cast(), (&raw mut step).cast()];
        let strides = [size_of::<Body>() as i64, 0];
        // The third one panics, so it stays as it was and the fourth doesn't run.
        assert_eq!(moving(4, arguments.as_ptr(), strides.as_ptr(), std::ptr::null_mut()), 2);
        assert_eq!(bodies[0], Body { x: 1.0, y: 0.5, hits: 3, _pad: 0 });
        assert_eq!(bodies[1].x, 11.0);
        assert_eq!(bodies[2], body(99.5));
        assert_eq!(bodies[3], body(1.0));
        assert_eq!(*pending, 1);
        assert_eq!(error(), "too far");
        clear();
        assert_eq!(moving(0, arguments.as_ptr(), strides.as_ptr(), std::ptr::null_mut()), 0);
    }
}

const TEXTS: &str = r#"
export struct Label { id: i32, text: string, note: Option<string> }
external function ask(question: string) -> string;
external function fill(mut label: Label) -> null;

export function keep(text: string) -> i32 { return len(text + "!"); }
export function change(mut label: Label, mut kept: string, add: bool) -> string {
    let old = label.text;

    if (add) {
        label.text = label.text + "+";
        label.note = Some("note {label.id}");
    }
    if (label.id == 7) panic("not {label.text}");
    return old;
}
export function talk(name: string) -> string {
    let mut label = Label { id: 1, text: "for {name}", note: None };
    label.fill();
    let note = match label.note {
        Some(note) => note
        None => "none"
    };
    return ask("who {name}") + "/" + label.text + "/" + note;
}
"#;

/// The host's own texts, which can be anywhere in memory.
static ANSWER: &[u8] = b"answer";
static FILLED: &[u8] = b"filled";

type Text = (*const u8, i64);

#[repr(C)]
#[derive(Clone, Copy)]
struct Label {
    id: i32,
    text: Text,
    has_note: i32,
    note: Text,
}

static RELEASE: Mutex<Option<unsafe extern "C" fn(*mut c_void)>> = Mutex::new(None);

unsafe extern "C" fn text_host(function: i64, arguments: *mut *mut c_void, result: *mut c_void) {
    let release = RELEASE.lock().unwrap().unwrap();
    unsafe {
        if function == 0 {
            let question = *(*arguments).cast::<Text>();
            assert_eq!(read(question), "who ann");
            release(question.0.cast_mut().cast());
            *result.cast::<Text>() = (ANSWER.as_ptr(), ANSWER.len() as i64);
        } else {
            let label = &mut *(*arguments).cast::<Label>();
            assert_eq!(read(label.text), "for ann");
            release(label.text.0.cast_mut().cast());
            label.text = (FILLED.as_ptr(), FILLED.len() as i64);
        }
    }
}

unsafe fn read((data, length): Text) -> String {
    let bytes = unsafe { std::slice::from_raw_parts(data, length as usize) };
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn texts_go_in_and_out_of_a_library() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("texts");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("xenith.toml"),
        "[package]\nname = \"texts\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/main.xen"), TEXTS).unwrap();
    let artifact = native::build(&Project::discover(&root).unwrap()).unwrap();
    let library = unsafe { libloading::Library::new(&artifact.executable) }.unwrap();

    unsafe {
        let function = |name: &str| -> Export { *library.get::<Export>(name.as_bytes()).unwrap() };
        let live = library.get::<unsafe extern "C" fn() -> i64>(b"xenith_rc_live").unwrap();
        let release = *library.get::<unsafe extern "C" fn(*mut c_void)>(b"xenith_release").unwrap();
        *RELEASE.lock().unwrap() = Some(release);
        let place = library.get::<Option<Host>>(b"xenith_host").unwrap().into_raw().into_raw();
        *place.cast::<Option<Host>>() = Some(text_host);
        let call = |export: Export, arguments: &[*mut c_void], result: *mut c_void| -> i64 {
            let strides = vec![0; arguments.len()];
            export(1, arguments.as_ptr(), strides.as_ptr(), result)
        };

        let mut name: Text = (b"ann".as_ptr(), 3);
        let mut length = 0i32;
        let name_place = (&raw mut name).cast();
        assert_eq!(call(function("xenith_export_keep"), &[name_place], (&raw mut length).cast()), 1);
        assert_eq!((length, live()), (4, 0));

        let mut answer: Text = (std::ptr::null(), 0);
        let out = (&raw mut answer).cast();
        assert_eq!(call(function("xenith_export_talk"), &[name_place], out), 1);
        assert_eq!(read(answer), "answer/filled/none");
        release(answer.0.cast_mut().cast());
        assert_eq!(live(), 0);

        let change = function("xenith_export_change");
        let own = Label { id: 1, text: name, has_note: 1, note: (std::ptr::null(), 0) };
        let mut label = own;
        let mut add = false;
        let arguments = [(&raw mut label).cast(), name_place, (&raw mut add).cast()];
        // What the function leaves alone stays the host's.
        assert_eq!(call(change, &arguments, out), 1);
        assert_eq!((label.text.0, name.0), (own.text.0, own.text.0));
        assert_eq!(read(answer), "ann");
        release(answer.0.cast_mut().cast());
        assert_eq!(live(), 0);

        add = true;
        let arguments = [(&raw mut label).cast(), name_place, (&raw mut add).cast()];
        assert_eq!(call(change, &arguments, out), 1);
        assert_eq!((read(label.text), read(label.note)), ("ann+".into(), "note 1".into()));
        assert_eq!(live(), 3);
        for text in [answer, label.text, label.note] {
            release(text.0.cast_mut().cast());
        }
        assert_eq!(live(), 0);

        // After an error the host's values are as they were.
        label = Label { id: 7, ..own };
        let arguments = [(&raw mut label).cast(), name_place, (&raw mut add).cast()];
        assert_eq!(call(change, &arguments, out), 0);
        assert_eq!(label.text.0, own.text.0);
        library.get::<unsafe extern "C" fn()>(b"xenith_error_clear").unwrap()();
        assert_eq!(live(), 0);
    }
}

#[test]
fn external_functions_have_no_body() {
    let parse = |source| native::syntax::parse(std::path::Path::new("main.xen"), source);
    let errors = parse("external function f() -> null { }").unwrap_err();
    assert_eq!(errors[0].message, "an external function has no body");
    // It isn't a keyword anywhere else.
    assert!(parse("function main() -> i32 { let external = 1; return external; }").is_ok());
}
