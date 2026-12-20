use std::path::Path;
use std::process::Command;

fn xenith(directory: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xenith"));
    command.current_dir(directory);
    command
}

#[test]
fn new_creates_a_native_project_with_main_entry() {
    let dir = tempfile::tempdir().unwrap();
    let status = xenith(dir.path()).args(["new", "hello"]).status().unwrap();
    assert!(status.success());
    assert!(dir.path().join("hello/xenith.toml").is_file());
    assert!(dir.path().join("hello/src/main.xen").is_file());
}

#[test]
fn new_rejects_an_invalid_package_name() {
    let dir = tempfile::tempdir().unwrap();
    let output = xenith(dir.path())
        .args(["new", "not-valid!"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("package name"));
}

#[test]
fn native_generic_function_is_specialized_from_argument_types() {
    let dir = fixture_project(
        "function identity<T>(value: T) -> T { return value; }\nfunction main() -> i32 { return identity(42); }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_generic_collection_function_is_specialized() {
    let dir = fixture_project(
        "function first<T>(items: list<T>) -> T { return items[0]; }\nfunction main() -> i32 { let values: list<i32> = [7, 8]; return first(values); }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(7),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_nested_generic_calls_propagate_inferred_types() {
    let dir = fixture_project(
        "function identity<T>(value: T) -> T { return value; }\nfunction twice<T>(value: T) -> T { return identity(identity(value)); }\nfunction main() -> i32 { return twice(42); }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_generic_function_can_return_a_capturing_closure() {
    let dir = fixture_project(
        "function make<T>(value: T) -> fn() -> T { return fn() -> T => value; }\nfunction main() -> i32 { let get: fn() -> i32 = make(42); return get(); }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_generic_function_can_be_passed_as_a_typed_value() {
    let dir = fixture_project(
        "function apply(op: fn(i32) -> i32, value: i32) -> i32 { return op(value); }\nfunction identity<T>(value: T) -> T { return value; }\nfunction main() -> i32 { return apply(identity, 42); }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_generic_function_can_be_assigned_to_a_concrete_function_type() {
    let dir = fixture_project(
        "function identity<T>(value: T) -> T { return value; }\nfunction main() -> i32 { let apply: fn(i32) -> i32 = identity; return apply(42); }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn generic_specializations_use_distinct_keys_for_nested_and_named_types() {
    let dir = fixture_project(
        "struct Foo { value: i32 }\nstruct list_Foo { value: i32 }\nfunction identity<T>(value: T) -> T { return value; }\nfunction main() -> i32 { let named: list_Foo = identity(list_Foo { value: 40 }); let values: list<Foo> = identity([Foo { value: 2 }]); if (named.value == 40 && values[0].value == 2) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_generic_structs_specialize_field_layouts() {
    let dir = fixture_project(
        "struct Box<T> { value: T }\nfunction main() -> i32 { let box: Box<i32> = Box<i32> { value: 42 }; return box.value; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_generic_enums_specialize_variant_payloads() {
    let dir = fixture_project(
        "enum Maybe<T> { Some(T), None }\nfunction make() -> Maybe<i32> { return Maybe<i32>::Some(42); }\nfunction main() -> i32 { let value: Maybe<i32> = make(); return 0; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_generic_structs_support_multiple_and_nested_type_arguments() {
    let dir = fixture_project(
        "struct Pair<K, V> { key: K, value: V }\nstruct Box<T> { value: T }\nfunction main() -> i32 { let pair: Pair<i32, string> = Pair<i32, string> { key: 42, value: \"ok\" }; let boxed: Box<list<i32>> = Box<list<i32>> { value: [7] }; return pair.key + boxed.value[0] - 7; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_map_specializes_a_typed_integer_callback() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<i32> = [1, 2, 3]; let doubled: list<i32> = map(values, fn(value: i32) -> i32 => value * 2); return doubled[1]; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(4),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_filter_specializes_a_typed_integer_predicate() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<i32> = [1, 2, 3]; let evens: list<i32> = filter(values, fn(value: i32) -> bool => value > 1); return evens[0]; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_contains_finds_a_typed_integer_in_a_list() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<i32> = [1, 2, 3]; if (contains(values, 2)) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_contains_finds_a_string_in_a_list() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<string> = [\"ada\", \"grace\"]; if (contains(values, \"grace\")) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_find_matches_a_string_predicate() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<string> = [\"ada\", \"grace\"]; let index: i32 = find(values, fn(value: string) -> bool => value == \"grace\"); if (index == 1) { return 42; } return index; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_filter_keeps_strings_matching_a_predicate() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<string> = [\"ada\", \"grace\"]; let filtered: list<string> = filter(values, fn(value: string) -> bool => value == \"grace\"); if (filtered[0] == \"grace\") { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_filter_keeps_string_slices_alive_after_a_temporary_input_is_released() {
    let dir = fixture_project(
        "function main() -> i32 { let filtered: list<string> = filter([\"ada\", \"grace\"], fn(value: string) -> bool => value == \"grace\"); if (filtered[0] == \"grace\") { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_find_returns_matching_index_or_minus_one() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<i32> = [4, 7, 9]; let index: i32 = find(values, fn(value: i32) -> bool => value > 6); if (index == 1) { return 42; } return index; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_reduce_uses_an_explicit_integer_accumulator() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<i32> = [1, 2, 3]; let total: i32 = reduce(values, 10, fn(acc: i32, value: i32) -> i32 => acc + value); return total; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(16),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_map_supports_i64_callbacks() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<i64> = [3i64, 4i64]; let doubled: list<i64> = map(values, fn(value: i64) -> i64 => value * 2i64); if (doubled[1] == 8i64) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_map_supports_string_callbacks() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<string> = [\"ada\", \"grace\"]; let mapped: list<string> = map(values, fn(value: string) -> string => value); if (mapped[1] == \"grace\") { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_bytes_collection_algorithms_use_byte_callbacks() {
    let dir = fixture_project(
        "function main() -> i32 { let raw: bytes = bytes(\"abc\"); let mapped: bytes = map(raw, fn(value: i32) -> i32 => value + 1); let filtered: bytes = filter(mapped, fn(value: i32) -> bool => value == 100); let index: i32 = find(mapped, fn(value: i32) -> bool => value == 100); if (contains(filtered, 100) && index == 2) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_struct_collection_algorithms_use_scalar_lane_abi() {
    let dir = fixture_project(
        "struct Pair { id: i32, score: i64 } function main() -> i32 { let values: list<Pair> = [Pair { id: 1, score: 10i64 }, Pair { id: 2, score: 20i64 }]; let filtered: list<Pair> = filter(values, fn(value: Pair) -> bool => value.id == 2); let index: i32 = find(values, fn(value: Pair) -> bool => value.score == 20i64); if (index != 1) { return 2; } if (len(filtered) != 1) { return 3; } if (!contains(filtered, Pair { id: 2, score: 20i64 })) { return 4; } return 42; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_enum_collection_algorithms_use_scalar_lane_abi() {
    let dir = fixture_project(
        "enum Flag { Off, On(i32) } function main() -> i32 { let values: list<Flag> = [Flag::Off, Flag::On(2)]; let filtered: list<Flag> = filter(values, fn(value: Flag) -> bool => true); let index: i32 = find(values, fn(value: Flag) -> bool => true); if (index != 0) { return 2; } if (len(filtered) != 2) { return 3; } if (!contains(filtered, Flag::On(2))) { return 4; } return 42; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_struct_and_enum_maps_use_scalar_lane_abi() {
    let dir = fixture_project(
        "struct Pair { id: i32, score: i64 } enum Flag { Off, On(i32) } function main() -> i32 { let pairs: list<Pair> = [Pair { id: 1, score: 10i64 }, Pair { id: 2, score: 20i64 }]; let scores: list<i64> = map(pairs, fn(value: Pair) -> i64 => value.score); let flags: list<Flag> = [Flag::Off, Flag::On(2)]; let codes: list<i32> = map(flags, fn(value: Flag) -> i32 => 7); if (scores[1] == 20i64 && codes[0] == 7 && codes[1] == 7) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_managed_struct_map_retains_input_and_output_strings() {
    let dir = fixture_project(
        "struct User { name: string, age: i32 } function main() -> i32 { let users: list<User> = [User { name: \"Ada\", age: 30 }, User { name: \"Lin\", age: 20 }]; let scores: list<i32> = map(users, fn(value: User) -> i32 => len(value.name) + value.age); let names: list<string> = map(users, fn(value: User) -> string => value.name); if (scores[0] == 33 && scores[1] == 23 && names[1] == \"Lin\") { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_map_callbacks_can_return_scalar_structs_and_enums() {
    let dir = fixture_project(
        "struct Pair { id: i32, score: i64 } enum Flag { Off, On(i32) } function main() -> i32 { let pairs: list<Pair> = [Pair { id: 1, score: 10i64 }, Pair { id: 2, score: 20i64 }]; let copied: list<Pair> = map(pairs, fn(value: Pair) -> Pair => value); let flags: list<Flag> = [Flag::Off, Flag::On(2)]; let copied_flags: list<Flag> = map(flags, fn(value: Flag) -> Flag => value); if (copied[1].score == 20i64 && copied_flags[1] == Flag::On(2)) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_map_managed_struct_results_have_owned_fields() {
    let dir = fixture_project(
        "struct User { name: string, age: i32 } function main() -> i32 { let users: list<User> = [User { name: \"Ada\", age: 30 }, User { name: \"Lin\", age: 20 }, User { name: \"\", age: 0 }]; let copied: list<User> = map(users, fn(value: User) -> User => value); if (copied[0].name == \"Ada\" && copied[1].name == \"Lin\" && copied[2].name == \"\" && copied[1].age == 20) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_managed_struct_filter_find_contains_use_content_ownership() {
    let dir = fixture_project(
        "struct User { name: string, age: i32 } function main() -> i32 { let users: list<User> = [User { name: \"Ada\", age: 30 }, User { name: \"Lin\", age: 20 }]; let filtered: list<User> = filter(users, fn(value: User) -> bool => value.name == \"Lin\"); let found: i32 = find(users, fn(value: User) -> bool => value.name == \"Ada\"); if (len(filtered) == 1 && found == 0 && contains(filtered, User { name: \"Lin\", age: 20 })) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_nested_managed_list_elements_are_released_safely() {
    let dir = fixture_project(
        "struct Bucket { values: list<i32> } function main() -> i32 { let buckets: list<Bucket> = [Bucket { values: [1, 2, 3] }]; if (len(buckets[0].values) == 3) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_collection_algorithms_handle_empty_lists() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<i32> = []; let doubled: list<i32> = map(values, fn(value: i32) -> i32 => value * 2); let filtered: list<i32> = filter(doubled, fn(value: i32) -> bool => value > 0); if (len(filtered) == 0 && find(filtered, fn(value: i32) -> bool => value > 0) == -1) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_i64_collection_algorithms_share_the_wide_integer_abi() {
    let dir = fixture_project(
        "function main() -> i32 { let values: list<i64> = [3i64, 4i64, 5i64]; let filtered: list<i64> = filter(values, fn(value: i64) -> bool => value > 3i64); let found: i32 = find(filtered, fn(value: i64) -> bool => value == 5i64); let total: i64 = reduce(filtered, 1i64, fn(acc: i64, value: i64) -> i64 => acc + value); if (contains(filtered, 5i64) && found == 1 && total == 10i64) { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app")).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture_project(source: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    xenith(dir.path()).args(["new", "app"]).status().unwrap();
    std::fs::write(dir.path().join("app/src/main.xen"), source).unwrap();
    dir
}

#[test]
fn native_project_builds_and_runs_an_imported_function() {
    let dir =
        fixture_project("grab { answer } from \"helper\";\nfn main() -> i32 { return answer(); }");
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/helper.xen"),
        "export fn answer() -> i32 { return 42; }",
    )
    .unwrap();
    assert_eq!(
        xenith(&project).arg("run").status().unwrap().code(),
        Some(42)
    );
}

#[test]
fn native_project_builds_and_runs_a_standard_library_import() {
    let dir = fixture_project(
        "grab { cwd, EnvError } from \"std::env\";\ngrab { Outcome } from \"std::outcome\";\nfn main() -> i32 { return match cwd() { Outcome<string, EnvError>::Pass(path) => 42 Outcome<string, EnvError>::Fail(error) => 1 }; }",
    );
    let project = dir.path().join("app");
    let output = xenith(&project).arg("run").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_project_imports_and_matches_std_outcome() {
    let dir = fixture_project(
        r#"grab { Outcome } from "std::outcome";
function value(outcome: Outcome<i64, i64>) -> i64 {
    return match outcome {
        Outcome<i64, i64>::Pass(number) => number
        Outcome<i64, i64>::Fail(error) => error
    };
}
function main() -> i32 {
    return i32(value(Outcome<i64, i64>::Pass(42i64)));
}"#,
    );
    assert_eq!(
        xenith(&dir.path().join("app"))
            .arg("run")
            .status()
            .unwrap()
            .code(),
        Some(42)
    );
}

#[test]
fn native_project_rejects_an_imported_private_function() {
    let dir = fixture_project("grab { hidden } from \"helper\";\nfn main() -> i32 { return 0; }");
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/helper.xen"),
        "fn hidden() -> i32 { return 42; }",
    )
    .unwrap();
    let output = xenith(&project).arg("check").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not export `hidden`"));
}

#[test]
fn native_project_explains_errors_in_imported_modules() {
    let dir =
        fixture_project("grab { answer } from \"helper\";\nfn main() -> i32 { return answer(); }");
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/helper.xen"),
        "export fn answer() -> i32 { return true; }",
    )
    .unwrap();
    let output = xenith(&project).arg("check").output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("helper.xen"), "{stderr}");
}

#[test]
fn native_project_builds_an_imported_struct() {
    let dir = fixture_project(
        "grab { Pair } from \"types\";\nfn main() -> i32 { let pair = Pair { value: 9 }; return pair.value; }",
    );
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/types.xen"),
        "export struct Pair { value: i32 }",
    )
    .unwrap();
    assert_eq!(
        xenith(&project).arg("run").status().unwrap().code(),
        Some(9)
    );
}

#[test]
fn native_project_builds_namespace_imported_struct_and_enum() {
    let dir = fixture_project(
        "grab * as types from \"types\";\nfn main() -> i32 { let pair = types.Pair { value: 9 }; return match types::Color::Red { types::Color::Red => pair.value types::Color::Blue => 0 }; }",
    );
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/types.xen"),
        "export struct Pair { value: i32 } export enum Color { Red, Blue }",
    )
    .unwrap();
    assert_eq!(
        xenith(&project).arg("run").status().unwrap().code(),
        Some(9)
    );
}

#[test]
fn native_build_rebuilds_after_an_imported_module_changes() {
    let dir =
        fixture_project("grab { answer } from \"helper\";\nfn main() -> i32 { return answer(); }");
    let project = dir.path().join("app");
    let helper = project.join("src/helper.xen");
    std::fs::write(&helper, "export fn answer() -> i32 { return 1; }").unwrap();
    assert!(
        String::from_utf8_lossy(&xenith(&project).arg("build").output().unwrap().stdout)
            .contains("Built")
    );
    assert!(
        String::from_utf8_lossy(&xenith(&project).arg("build").output().unwrap().stdout)
            .contains("Fresh")
    );
    std::fs::write(&helper, "export fn answer() -> i32 { return 2; }").unwrap();
    assert!(
        String::from_utf8_lossy(&xenith(&project).arg("build").output().unwrap().stdout)
            .contains("Built")
    );
}

#[test]
fn native_project_reports_a_module_cycle() {
    let dir = fixture_project("grab { first } from \"first\";\nfn main() -> i32 { return first(); }");
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/first.xen"),
        "grab { second } from \"second\";\nexport fn first() -> i32 { return second(); }",
    )
    .unwrap();
    std::fs::write(
        project.join("src/second.xen"),
        "grab { first } from \"first\";\nexport fn second() -> i32 { return first(); }",
    )
    .unwrap();
    let output = xenith(&project).arg("check").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("circular native module import"));
}

#[test]
fn native_project_imports_a_function_under_an_alias() {
    let dir = fixture_project(
        "grab { answer as result } from \"helper\";\nfn main() -> i32 { return result(); }",
    );
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/helper.xen"),
        "export fn answer() -> i32 { return 42; }",
    )
    .unwrap();
    assert_eq!(
        xenith(&project).arg("run").status().unwrap().code(),
        Some(42)
    );
}

#[test]
fn native_project_rejects_duplicate_imported_names() {
    let dir = fixture_project(
        "grab { value } from \"first\";\ngrab { value } from \"second\";\nfn main() -> i32 { return 0; }",
    );
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/first.xen"),
        "export fn value() -> i32 { return 1; }",
    )
    .unwrap();
    std::fs::write(
        project.join("src/second.xen"),
        "export fn value() -> i32 { return 2; }",
    )
    .unwrap();
    let output = xenith(&project).arg("check").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("ambiguous imported name `value`"));
}

#[test]
fn native_project_reports_missing_imported_modules_clearly() {
    let dir = fixture_project("grab { missing } from \"missing\";\nfn main() -> i32 { return 0; }");
    let project = dir.path().join("app");
    let output = xenith(&project).arg("check").output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("cannot find imported module `missing`"),
        "{stderr}"
    );
}

#[test]
fn native_project_rejects_duplicate_import_namespaces() {
    let dir = fixture_project(
        "grab * as helper from \"first\";\ngrab * as helper from \"second\";\nfn main() -> i32 { return 0; }",
    );
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/first.xen"),
        "export fn answer() -> i32 { return 1; }",
    )
    .unwrap();
    std::fs::write(
        project.join("src/second.xen"),
        "export fn answer() -> i32 { return 2; }",
    )
    .unwrap();
    let output = xenith(&project).arg("check").output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("duplicate import namespace `helper`"),
        "{stderr}"
    );
}

#[test]
fn native_project_resolves_transitive_imports_once() {
    let dir =
        fixture_project("grab { answer } from \"middle\";\nfn main() -> i32 { return answer(); }");
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/middle.xen"),
        "grab { base } from \"base\";\nexport fn answer() -> i32 { return base(); }",
    )
    .unwrap();
    std::fs::write(
        project.join("src/base.xen"),
        "export fn base() -> i32 { return 42; }",
    )
    .unwrap();
    assert_eq!(
        xenith(&project).arg("run").status().unwrap().code(),
        Some(42)
    );
}

#[test]
fn native_project_calls_a_namespaced_import() {
    let dir = fixture_project(
        "grab * as helper from \"helper\";\nfn main() -> i32 { return helper.answer(); }",
    );
    let project = dir.path().join("app");
    std::fs::write(
        project.join("src/helper.xen"),
        "export fn answer() -> i32 { return 42; }",
    )
    .unwrap();
    assert_eq!(
        xenith(&project).arg("run").status().unwrap().code(),
        Some(42)
    );
}

#[test]
fn build_and_run_create_a_native_artifact_and_preserve_exit_code() {
    let dir = fixture_project("fn main() -> i32 { return 7; }");
    let project = dir.path().join("app");
    assert!(xenith(&project).arg("build").status().unwrap().success());
    assert!(project.join("target/host/debug/app").is_file());
    assert_eq!(
        xenith(&project).arg("run").status().unwrap().code(),
        Some(7)
    );
}

#[test]
fn run_forwards_arguments_to_the_compiled_program() {
    let dir = fixture_project(
        "grab { args } from \"std::env\";\nfunction main() -> i32 { let values = args(); if (len(values) == 3 && values[1] == \"first\" && values[2] == \"second\") { return 42; } return 1; }",
    );
    let output = xenith(&dir.path().join("app"))
        .args(["run", "--", "first", "second"])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn unchanged_build_is_fresh_and_missing_main_is_a_diagnostic() {
    let dir = fixture_project("fn main() -> i32 { return 0; }");
    let project = dir.path().join("app");
    assert!(
        String::from_utf8_lossy(&xenith(&project).arg("build").output().unwrap().stdout)
            .contains("Built")
    );
    assert!(
        String::from_utf8_lossy(&xenith(&project).arg("build").output().unwrap().stdout)
            .contains("Fresh")
    );
    std::fs::remove_file(project.join("src/main.xen")).unwrap();
    assert!(
        String::from_utf8_lossy(&xenith(&project).arg("build").output().unwrap().stderr)
            .contains("src/main.xen")
    );
}

#[test]
fn check_renders_a_located_parser_diagnostic() {
    let dir = fixture_project("fn main() -> i32 { return ) }");
    let project = dir.path().join("app");

    let output = xenith(&project).arg("check").output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:1:27: error: expected expression"));
    assert!(stderr.contains("fn main() -> i32 { return ) }"));
    assert!(stderr.contains("                          ^"));
}

#[test]
fn check_renders_a_located_unknown_name_diagnostic() {
    let dir = fixture_project("fn main() -> i32 { return missing; }");
    let project = dir.path().join("app");
    let output = xenith(&project).arg("check").output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:1:27: error: unknown name `missing`"));
    assert!(stderr.contains("1 | fn main() -> i32 { return missing; }"));
    assert!(stderr.contains("                          ^"));
    assert!(stderr.contains("^^^^^^^"));
}

#[test]
fn check_locates_repeated_semantic_diagnostics_in_source_order() {
    let dir = fixture_project("fn main() -> i32 {\n    return missing;\n    return missing;\n}");
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:2:12: error: unknown name `missing`"));
    assert!(stderr.contains("src/main.xen:3:12: error: unknown name `missing`"));
}

#[test]
fn check_locates_repeated_arithmetic_diagnostics_in_source_order() {
    let dir = fixture_project(
        "fn main() -> i32 {\n    let first = true + false;\n    let second = true + false;\n    return 0;\n}",
    );
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:2:22: error: arithmetic operands require integers"));
    assert!(stderr.contains("src/main.xen:3:23: error: arithmetic operands require integers"));
}

#[test]
fn check_locates_repeated_condition_diagnostics_in_source_order() {
    let dir = fixture_project(
        "fn main() -> i32 {\n    if (1) { return 1; } else { return 0; }\n    if (1) { return 1; } else { return 0; }\n}",
    );
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:2:8: error: if condition must be bool"));
    assert!(stderr.contains("src/main.xen:3:8: error: if condition must be bool"));
}

#[test]
fn check_locates_each_duplicate_binding_after_the_original() {
    let dir = fixture_project(
        "fn main() -> i32 {\n    let value = 1;\n    let value = 2;\n    let value = 3;\n    return value;\n}",
    );
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:3:9: error: duplicate binding `value`"));
    assert!(stderr.contains("src/main.xen:4:9: error: duplicate binding `value`"));
}

#[test]
fn check_locates_each_duplicate_parameter_after_the_original() {
    let dir = fixture_project(
        "fn helper(\n    value: i32,\n    value: i32,\n    value: i32\n) -> i32 { return 0; }\nfn main() -> i32 { return helper(1, 2, 3); }",
    );
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:3:5: error: duplicate parameter `value`"));
    assert!(stderr.contains("src/main.xen:4:5: error: duplicate parameter `value`"));
}

#[test]
fn check_locates_unknown_struct_literal() {
    let dir = fixture_project("fn main() -> i32 { return Missing { value: 1 }.value; }");
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:1:27: error: unknown struct `Missing`"));
    assert!(stderr.contains("^^^^^^^"));
}

#[test]
fn check_locates_each_duplicate_function_declaration() {
    let dir = fixture_project(
        "fn helper() -> i32 { return 0; }\nfn helper() -> i32 { return 0; }\nfn helper() -> i32 { return 0; }\nfn main() -> i32 { return helper(); }",
    );
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:2:4: error: duplicate function `helper`"));
    assert!(stderr.contains("src/main.xen:3:4: error: duplicate function `helper`"));
}

#[test]
fn check_locates_each_duplicate_struct_declaration() {
    let dir = fixture_project(
        "struct Pair { value: i32 }\nstruct Pair { value: i32 }\nstruct Pair { value: i32 }\nfn main() -> i32 { let pair: Pair = Pair { value: 0 }; return pair.value; }",
    );
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("src/main.xen:2:8: error: duplicate struct `Pair`"));
    assert!(stderr.contains("src/main.xen:3:8: error: duplicate struct `Pair`"));
}

#[test]
fn check_renders_located_binding_and_condition_diagnostics() {
    let duplicate =
        fixture_project("fn main() -> i32 { let value = 1; let value = 2; return value; }");
    let duplicate_output = xenith(&duplicate.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&duplicate_output.stderr)
            .contains("error: duplicate binding `value`")
    );
    assert!(
        String::from_utf8_lossy(&duplicate_output.stderr)
            .contains("note: previous binding `value` here")
    );
    assert!(String::from_utf8_lossy(&duplicate_output.stderr).contains("^"));

    let condition = fixture_project("fn main() -> i32 { if (1) { return 1; } else { return 0; } }");
    let condition_output = xenith(&condition.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&condition_output.stderr)
            .contains("error: if condition must be bool")
    );
    assert!(String::from_utf8_lossy(&condition_output.stderr).contains("^"));
}

#[test]
fn check_renders_a_located_type_mismatch() {
    let dir = fixture_project("fn main() -> i32 { let mut value = 1; value = false; return value; }");
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("error: type mismatch for `value`"));
    assert!(stderr.contains("^"));
}

#[test]
fn check_renders_a_located_return_type_diagnostic() {
    let dir = fixture_project("fn main() -> i32 { return false; }");
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("error: return type mismatch in `main`"));
    assert!(stderr.contains("^"));
}

#[test]
fn check_renders_a_located_arithmetic_diagnostic() {
    let dir = fixture_project("fn main() -> i32 { return true + false; }");
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("error: arithmetic operands require integers"));
    assert!(stderr.contains("^"));
}

#[test]
fn check_renders_every_collected_diagnostic() {
    let dir = fixture_project(
        "fn main() -> i32 { let value = 1; let value = 2; missing = 3; return value; }",
    );
    let output = xenith(&dir.path().join("app"))
        .arg("check")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(stderr.contains("duplicate binding `value`"));
    assert!(stderr.contains("unknown name `missing`"));
}

#[test]
fn documented_native_workflow_is_present() {
    let readme = std::fs::read_to_string("README.md").unwrap();
    for command in [
        "xenith new hello",
        "xenith check",
        "xenith build",
        "xenith run",
    ] {
        assert!(readme.contains(command), "README is missing `{command}`");
    }
}
