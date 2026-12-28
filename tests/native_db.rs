use std::{fs, path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

#[test]
fn native_database_abi_opens_executes_and_closes_sqlite() {
    let source = r#"
function main() -> i32 {
    let handle: i64 = db_open(":memory:");
    let error: string = db_exec(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)");
    db_close(handle);
    return len(error);
}
"#;
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_errors_are_classified_without_exposing_sqlite_details() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { error_detail } from "std::db";
function main() -> i32 {
    let detail: tuple<string, string> = error_detail("UNIQUE constraint failed: users.email");
    if (detail[0] != "conflict") { return 10; }
    if (detail[1] != "database constraint violated") { return 20; }
    return 0;
}
"#;
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_module_exposes_native_database_functions() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY)");
    close(handle);
    return 0;
}

"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_sql_failures_are_catchable() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    try {
        execute(handle, "THIS IS NOT SQL");
        close(handle);
        return 1;
    } catch (error) {
        close(handle);
        if (len(error.message) == 0) { return 2; }
        return 0;
    }
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_no_longer_exports_framework_helpers() {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    for name in [
        "pool_new",
        "pool_acquire",
        "pool_release",
        "pool_close",
        "schema",
        "field",
        "nullable",
        "default_value",
        "unique",
        "index",
        "migrate",
        "schema_close",
        "find_model",
        "related",
        "validate",
        "insert_validated",
        "insert_model",
        "update_validated",
        "update_model",
    ] {
        fs::write(
            &main,
            format!("grab {{ {name} }} from \"std::db\";\nfunction main() -> i32 {{ return 0; }}"),
        )
        .unwrap();
        assert!(
            xenith::native::project::load_program(&main).is_err(),
            "std::db still exports `{name}`"
        );
    }
}

#[test]
fn std_db_prepared_statements_bind_and_read_real_task_data() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, prepare, bind_i64, bind_string, bind_bool, bind_null, bind_float, step, column_i64, column_float, column_string, column_is_null, column_count, column_name, reset, finalize, close } from "std::db";
function main() -> i32 {
    let database: i64 = open(":memory:");
    execute(database, "CREATE TABLE tasks (id INTEGER PRIMARY KEY, title TEXT NOT NULL, done INTEGER NOT NULL, note TEXT, estimate REAL)");
    let insert: i64 = prepare(database, "INSERT INTO tasks (id, title, done, note, estimate) VALUES (?1, ?2, ?3, ?4, ?5)");
    bind_i64(insert, 1, 1i64);
    bind_string(insert, 2, "Write O'Reilly notes; DROP TABLE tasks;--");
    bind_bool(insert, 3, true);
    bind_null(insert, 4);
    bind_float(insert, 5, 2.5);
    if (step(insert)) { return 2; }
    reset(insert);
    bind_i64(insert, 1, 2i64);
    bind_string(insert, 2, "Review query plans");
    bind_bool(insert, 3, false);
    bind_string(insert, 4, "small CLI release");
    bind_float(insert, 5, 1.25);
    if (step(insert)) { return 3; }
    finalize(insert);

    let query: i64 = prepare(database, "SELECT id, title, done, note, estimate FROM tasks WHERE done = ?1 ORDER BY id");
    bind_bool(query, 1, true);
    if (column_count(query) != 5) { return 4; }
    if (column_name(query, 1) != "title") { return 40; }
    if (!step(query)) { return 5; }
    if (column_i64(query, 0) != 1i64) { return 6; }
    if (column_string(query, 1) != "Write O'Reilly notes; DROP TABLE tasks;--") { return 7; }
    if (column_i64(query, 2) != 1i64 || !column_is_null(query, 3) || column_float(query, 4) != 2.5) { return 8; }
    if (step(query)) { return 9; }
    finalize(query);
    close(database);
    return 0;
}
"#;
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_invalid_prepared_statement_is_a_catchable_runtime_error() {
    let source = r#"
grab { prepare } from "std::db";
function main() -> i32 {
    try {
        let statement: i64 = prepare(0i64, "not valid SQL");
        return 1;
    } catch (error) {
        if (error.code == "XEN300") { return 0; }
        return 2;
    }
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn native_database_store_finds_a_row_as_json() {
    let source = r#"
function main() -> i32 {
    let handle: i64 = db_open(":memory:");
    let setup: string = db_exec(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO users (id, name) VALUES (1, 'Ada')");
    let store: i64 = db_store(handle, "users");
    let found: tuple<string, string> = db_find(store, 1i64);
    db_close(handle);
    return len(found[0]);
}
"#;
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(23));
}

#[test]
fn native_database_store_decodes_columns_as_a_typed_map() {
    let source = r#"
function main() -> i32 {
    let handle: i64 = db_open(":memory:");
    let setup: string = db_exec(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO users (id, name) VALUES (1, 'Ada')");
    let store: i64 = db_store(handle, "users");
    let row: map<string, string> = db_find_map(store, 1i64);
    db_close(handle);
    return len(row["name"]);
}
"#;
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(3));
}

#[test]
fn std_db_helpers_convert_row_fields_for_struct_mapping() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, find_map, as_i64, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO users (id, name) VALUES (7, 'Ada')");
    let users: i64 = store(handle, "users");
    let row: map<string, string> = find_map(users, 7i64);
    let id: i64 = as_i64(row, "id");
    close(handle);
    if (id == 7i64) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_helpers_decode_i32_model_fields() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, find_map, as_i32, close } from "std::db";
struct User { age: i32 }
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, age INTEGER); INSERT INTO users (age) VALUES (36)");
    let users: i64 = store(handle, "users");
    let row: map<string, string> = find_map(users, 1i64);
    let age: i32 = as_i32(row, "age");
    close(handle);
    return age;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(36));
}

#[test]
fn std_db_typed_setters_build_insert_rows_without_string_conversion() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, insert, update, find_map, as_i32, as_string, set_i32, set_string, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, age INTEGER, name TEXT)");
    let users: i64 = store(handle, "users");
    let row: map<string, string> = {"age": "", "name": ""};
    set_i32(row, "age", 36);
    set_string(row, "name", "Ada");
    let id: i64 = insert(users, row);
    set_i32(row, "age", 37);
    update(users, id, row);
    let saved: map<string, string> = find_map(users, id);
    close(handle);
    if (as_i32(saved, "age") == 37 && len(as_string(saved, "name")) == 3) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn native_rows_map_into_an_ordinary_xenith_struct() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, find_map, as_i64, as_bool, as_string, close } from "std::db";
struct User { id: i64, name: string, active: bool }
function user_from_row(row: map<string, string>) -> User {
    return User { id: as_i64(row, "id"), name: as_string(row, "name"), active: as_bool(row, "active") };
}
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, active INTEGER); INSERT INTO users (id, name, active) VALUES (7, 'Ada', 1)");
    let users: i64 = store(handle, "users");
    let row: map<string, string> = find_map(users, 7i64);
    let user: User = user_from_row(row);
    close(handle);
    if (user.active && user.id == 7i64) { return len(user.name); }
    return 0;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(3));
}

#[test]
fn std_db_insert_returns_generated_id() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, insert, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT)");
    let users: i64 = store(handle, "users");
    let row: map<string, string> = {"name": "Ada"};
    let id: i64 = insert(users, row);
    close(handle);
    if (id == 1i64) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_delete_removes_a_row() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, delete, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO users (id, name) VALUES (1, 'Ada')");
    let users: i64 = store(handle, "users");
    delete(users, 1i64);
    close(handle);
    return 0;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_update_changes_a_row() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, update, find_map, as_i64, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, age INTEGER); INSERT INTO users (id, name, age) VALUES (1, 'Ada', 36)");
    let users: i64 = store(handle, "users");
    let row: map<string, string> = {"name": "Grace", "age": "37"};
    update(users, 1i64, row);
    let updated: map<string, string> = find_map(users, 1i64);
    let age: i64 = as_i64(updated, "age");
    close(handle);
    if (age == 37i64 && len(updated["name"]) == 5) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_all_returns_rows_as_maps() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, all, as_i64, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO users (id, name) VALUES (1, 'Ada'); INSERT INTO users (id, name) VALUES (2, 'Grace')");
    let users: i64 = store(handle, "users");
    let rows: list<map<string, string>> = all(users);
    let first: map<string, string> = rows[0];
    let second: map<string, string> = rows[1];
    let first_id: i64 = as_i64(first, "id");
    let second_id: i64 = as_i64(second, "id");
    close(handle);
    if (len(rows) == 2 && first_id == 1i64 && second_id == 2i64) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_filter_returns_matching_rows() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, filter, as_i64, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, role TEXT); INSERT INTO users (id, role) VALUES (1, 'admin'); INSERT INTO users (id, role) VALUES (2, 'user')");
    let users: i64 = store(handle, "users");
    let rows: list<map<string, string>> = filter(users, "role", "admin");
    let row: map<string, string> = rows[0];
    let id: i64 = as_i64(row, "id");
    close(handle);
    if (len(rows) == 1 && id == 1i64) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_order_sorts_rows() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, order, as_i64, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, score INTEGER); INSERT INTO users (id, score) VALUES (1, 20); INSERT INTO users (id, score) VALUES (2, 10)");
    let users: i64 = store(handle, "users");
    let rows: list<map<string, string>> = order(users, "score", false);
    let first: map<string, string> = rows[0];
    let score: i64 = as_i64(first, "score");
    close(handle);
    if (score == 10i64) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_page_limits_and_offsets_rows() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, page, as_i64, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY); INSERT INTO users (id) VALUES (1); INSERT INTO users (id) VALUES (2); INSERT INTO users (id) VALUES (3)");
    let users: i64 = store(handle, "users");
    let rows: list<map<string, string>> = page(users, 1i64, 1i64);
    let row: map<string, string> = rows[0];
    let id: i64 = as_i64(row, "id");
    close(handle);
    if (len(rows) == 1 && id == 2i64) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_query_combines_filter_order_and_page() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, query, as_i64, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, role TEXT, score INTEGER); INSERT INTO users (id, role, score) VALUES (1, 'admin', 20); INSERT INTO users (id, role, score) VALUES (2, 'admin', 10); INSERT INTO users (id, role, score) VALUES (3, 'user', 30)");
    let users: i64 = store(handle, "users");
    let rows: list<map<string, string>> = query(users, "role", "admin", "score", false, 1i64, 1i64);
    let row: map<string, string> = rows[0];
    let id: i64 = as_i64(row, "id");
    close(handle);
    if (len(rows) == 1 && id == 1i64) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn std_db_transactions_commit_and_rollback() {
    let directory = tempfile::tempdir().unwrap();
    let source = r#"
grab { open, execute, store, insert, all, begin, commit, rollback, close } from "std::db";
function main() -> i32 {
    let handle: i64 = open(":memory:");
    execute(handle, "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)");
    let users: i64 = store(handle, "users");
    begin(handle);
    let first: map<string, string> = {"name": "Ada"};
    let inserted: i64 = insert(users, first);
    rollback(handle);
    let after_rollback: list<map<string, string>> = all(users);
    begin(handle);
    let second: map<string, string> = {"name": "Grace"};
    let inserted_again: i64 = insert(users, second);
    commit(handle);
    let after_commit: list<map<string, string>> = all(users);
    close(handle);
    if (len(after_rollback) == 0 && len(after_commit) == 1) { return 0; }
    return 1;
}
"#;
    let main = directory.path().join("main.xen");
    std::fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

/// The message of SQLite itself, and `finalize` after a failed step raises nothing more.
#[test]
fn statement_errors_say_what_is_wrong() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n").unwrap();
    std::fs::write(
        root.join("src/main.xen"),
        r#"grab { open, execute, prepare, bind_string, step, finalize, close } from "std::db";

function main() -> i32 {
    let db = open(":memory:");
    execute(db, "CREATE TABLE users (email TEXT UNIQUE); INSERT INTO users VALUES ('a')");
    try { prepare(db, "SELECT * FROM missing"); } catch (error) { echo(error.message); }
    try { prepare(db, ""); } catch (error) { echo(error.message); }

    let insert = prepare(db, "INSERT INTO users VALUES (?)");
    bind_string(insert, 1, "a");
    try { step(insert); } catch (error) { echo(error.message); }
    try { bind_string(insert, 9, "a"); } catch (error) { echo(error.message.len() > 0 ? "refused" : "empty"); }
    finalize(insert);
    close(db);
    return 0;
}
"#,
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_xenith")).arg("run").current_dir(&root).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "no such table: missing\nthere is no SQL to prepare\nUNIQUE constraint failed: users.email\nrefused\n"
    );
}

/// Builds and runs a program with a database in a folder of its own.
fn told_by(source: &str) -> String {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("shop.db");
    fs::create_dir_all(directory.path().join("src")).unwrap();
    fs::write(directory.path().join("xenith.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n").unwrap();
    fs::write(directory.path().join("src/main.xen"), source.replace("DATABASE", path.to_str().unwrap())).unwrap();
    let ran = Command::new(env!("CARGO_BIN_EXE_xenith")).arg("run").current_dir(directory.path()).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    String::from_utf8(ran.stdout).unwrap()
}

#[test]
fn a_row_has_every_column_as_a_text() {
    let source = r#"
grab { open, close, prepare, step, row, finalize } from "std::db";
grab { join } from "std::text";

function shown(cell: Option<string>) -> string {
    return match cell {
        Some(text) => "[" + text + "]"
        None => "nothing"
    };
}

function main() -> i32 {
    let handle = open(":memory:");
    let found = prepare(handle, "SELECT 1, -9223372036854775807 - 1, 120.5, -3.0, 0.1 + 0.2, 1e300, 0.0, 'text', '', NULL, x'6162' UNION ALL SELECT NULL, 7, 0.01, 99.99, 1e15, 123456789012.25, -0.5, 'b', 'c', 'd', 'e'");
    let mut rows: list<list<Option<string>>> = [];
    while (step(found)) rows = rows.append(row(found));
    finalize(found);
    close(handle);

    for (cells in rows) echo(join(cells.map(shown), " "));

    try {
        row(0i64);
    } catch (error) {
        echo("no statement");
    }

    return 0;
}
"#;
    assert_eq!(
        told_by(source),
        "[1] [-9223372036854775808] [120.5] [-3.0] [0.3] [1.0e+300] [0.0] [text] [] nothing [ab]\n\
         nothing [7] [0.01] [99.99] [1.0e+15] [123456789012.25] [-0.5] [b] [c] [d] [e]\n\
         no statement\n"
    );
}

#[test]
fn statements_are_used_again() {
    let source = r#"
grab { open, close, execute, prepare, bind_i64, step, column_i64, column_is_null, column_count, column_string, finalize } from "std::db";

function first(handle: i64, id: i64) -> string {
    let found = prepare(handle, "SELECT name FROM items WHERE id = ?");
    if (id > 0i64) bind_i64(found, 1, id);
    let text = step(found) ? column_string(found, 0) : "nothing";
    finalize(found);

    return text;
}

function columns(handle: i64) -> i32 {
    let all = prepare(handle, "SELECT * FROM items");
    let count = column_count(all);
    finalize(all);

    return count;
}

function main() -> i32 {
    let handle = open("DATABASE");
    execute(handle, "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'kente'), (2, 'basket')");

    # The value of the time before is gone.
    echo("{first(handle, 1)} {first(handle, 2)} {first(handle, 0)} {first(handle, 1)}");

    # The same text twice at the same moment.
    let sql = "SELECT id FROM items ORDER BY id";
    let one = prepare(handle, sql);
    let two = prepare(handle, sql);
    step(one);
    step(one);
    step(two);
    echo("{column_i64(one, 0)} {column_i64(two, 0)}");
    finalize(one);
    finalize(two);

    # More of them than are kept.
    let mut sum = 0i64;
    for (round in range(0, 2)) {
        for (i in range(0, 100)) {
            let next = prepare(handle, "SELECT id + {i} FROM items WHERE id = 1");
            step(next);
            sum += column_i64(next, 0);
            finalize(next);
        }
    }
    echo("{sum}");

    # A table that changes.
    let before = columns(handle);
    execute(handle, "ALTER TABLE items ADD COLUMN price INTEGER");
    echo("{before} {columns(handle)} {first(handle, 2)}");
    execute(handle, "DROP TABLE items");
    try {
        first(handle, 1);
    } catch (error) {
        echo(error.message);
    }
    close(handle);

    let again = open("DATABASE");
    execute(again, "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'new')");
    echo(first(again, 1));
    close(again);

    return 0;
}
"#;
    assert_eq!(
        told_by(source),
        "kente basket nothing kente\n2 1\n10100\n2 3 basket\nno such table: items\nnew\n"
    );
}

/// A query that was quick runs in place of the task. When it is slow this time, or has to wait
/// for another connection, the other tasks still go on.
#[test]
fn a_query_that_was_quick_holds_nobody_up() {
    let source = r#"
grab { open, close, execute, prepare, bind_i64, step, column_i64, finalize } from "std::db";
grab { spawn, wait } from "std::task";
grab { sleep_millis, monotonic_millis } from "std::time";

function run(handle: i64, sql: string, value: i64) -> i64 {
    let statement = prepare(handle, sql);
    bind_i64(statement, 1, value);
    step(statement);
    let found = column_i64(statement, 0);
    finalize(statement);

    return found;
}

# The longest time in which nothing else could run.
function longest_gap(work: fn() -> null) -> i64 {
    let over = [false];
    let longest = [0i64];
    let task = spawn(fn() -> null => watch(over, longest));
    sleep_millis(5);
    work();
    let mut ended = over;
    ended[0] = true;
    wait(task);

    return longest[0];
}

function watch(over: list<bool>, longest: list<i64>) -> null {
    let mut most = longest;
    let mut last = monotonic_millis();
    while (!over[0]) {
        sleep_millis(1);
        let now = monotonic_millis();
        if (now - last > most[0]) most[0] = now - last;
        last = now;
    }
}

function main() -> i32 {
    let handle = open("DATABASE");
    let other = open("DATABASE");
    execute(handle, "CREATE TABLE items (id INTEGER PRIMARY KEY); INSERT INTO items VALUES (7)");
    let count = "SELECT (WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < ?) SELECT max(x) FROM c)";
    let read = "SELECT id FROM items WHERE id = ?";

    let slow = longest_gap(fn() -> null {
        for (i in range(0, 5)) run(handle, count, 10);
        echo("{run(handle, count, 3000000)}");
        echo("{run(handle, count, 20)}");
    });
    echo("others went on: {slow < 100i64}");

    let locked = longest_gap(fn() -> null {
        for (i in range(0, 5)) run(handle, read, 7);
        execute(other, "BEGIN EXCLUSIVE; INSERT INTO items VALUES (8)");
        let unlock = spawn(fn() -> null {
            sleep_millis(300);
            execute(other, "COMMIT");
        });
        echo("{run(handle, read, 8)}");
        wait(unlock);
    });
    echo("others went on: {locked < 100i64}");

    close(other);
    close(handle);
    return 0;
}
"#;
    assert_eq!(told_by(source), "3000000\n20\nothers went on: true\n8\nothers went on: true\n");
}
