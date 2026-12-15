# Xenith Guide

Xenith is a strictly typed compiled language aimed at small CLI tools and
programs that transform or inspect structured data. `xenith check` reports
errors before code generation; `xenith build` creates a native executable.

## A small program

```xenith
function main() -> i32 {
    let count: i32 = 20 + 22
    echo("answer: {count}")
    return 0
}
```

Save this as `src/main.xen` in a project created with `xenith new`, then run
`xenith check` and `xenith run`.

## Core syntax

Variables can infer their type, and `let mut` declares a reassignable binding:

```xenith
let label: string = "items"
let mut count = 0
count = count + 1
```

Types are explicit where inference is not enough. `i32`, `i64`, `float`,
`bool`, `string`, and `bytes` are distinct. Conversions must be written
explicitly. Use `i64(value)` to widen an integer or `i32(value)` to narrow it;
narrowing checks the range and raises a catchable integer overflow if the value
does not fit. Integer casts accept only `i32` and `i64`. Conditions require
`bool`:

```xenith
if count > 0 {
    echo("{label}: {count}")
} else {
    echo("empty")
}
```

Strings support `\"`, `\\`, `\n`, `\r`, and `\t` escapes. Interpolate a
string or `i64` variable with `{name}`. Write `{{` and `}}` for literal braces
inside a string. `+` joins two strings:

```xenith
let combo: string = mods + "+" + key
```

`range(start, end)` is the list of integers from `start` up to, not including,
`end`, which makes counting loops short:

```xenith
for (i in range(1, 10)) {
    total = total + i
}
```

Functions, records, and enums use declarations:

```xenith
struct Point { x: i32, y: i32 }

enum State { Ready, Failed(i32) }

function magnitude_squared(point: Point) -> i32 {
    return point.x * point.x + point.y * point.y
}
```

Generic functions and structs are specialized from concrete uses. Generic
collection helpers can therefore work across element types:

```xenith
function first<T>(items: list<T>) -> T {
    return items[0]
}
```

Closures can be passed to collection operations and can capture immutable
locals. Capturing a mutable binding is currently rejected; update mutable state
outside the closure instead. Xenith manages captured collections and other
managed values with reference counting. It detects closure reference cycles and
raises a catchable error; it does not collect cycles. External resources such
as database handles and prepared statements still need explicit `close` and
`finalize` calls.

The [`data_summary` example](../../examples/data_summary/README.md) combines a
generic function, captured threshold, `filter`/`map`, and explicit SQLite
resource cleanup in one compiled data program.

The [`json_db_tool` example](../../examples/json_db_tool/README.md) combines
JSON traversal and construction with SQLite prepared statements, transactional
imports, CLI commands, and rollback and resource cleanup after a failed batch.

## Error handling

Use `try` and `catch` to recover from runtime errors. The catch binding is an
`Error` value with `message`, `code`, `name`, `hint`, `function`, `file`,
`offset`, `line`, and `column` fields. `panic(message)` raises a catchable
`XEN300` error. An error that reaches `main` uncaught is printed with its
location and hint, then exits with a failure status.

```xenith
function main() -> i32 {
    let divisor: i32 = 0
    try {
        return 12 / divisor
    } catch (err) {
        echo("{err.code}: {err.message}")
        return 1
    }
}
```

## Projects and modules

`xenith new name` creates a project with `src/main.xen`. `grab` imports
functions and types from another Xenith module or a standard module. Exported
declarations are available to importing modules. A module path names a file
next to the importing file, or a library package declared under
`[dependencies]` in `xenith.toml`; see [the `xenith` command](../cli.md).

The standard modules currently offer `std::fs`, `std::env`, `std::config`,
`std::json`, `std::db`, `std::net`, `std::time`, `std::random`, and
`std::text`. See
[standard modules](20-standard-library.md).

## Current limits

The native compiler is the only supported execution path. See
[editor setup](18-editor-setup.md) for compiler-backed diagnostics.
