# Standard modules

Import only the names a program uses:

```xenith
grab { Value, parse, get, at, kind, as_string, as_i64, stringify } from "std::json"
grab { connect, read, write, close } from "std::net"
grab { unix_millis, monotonic_millis, sleep_millis } from "std::time"
grab { integer, byte_array } from "std::random"
grab { open, execute, prepare, bind_i64, bind_string, step, column_i64, column_string, finalize, close } from "std::db"
grab { parse as parse_args, has_flag, option } from "std::cli"
grab { read_stdin, write_stdout_line, write_stderr_line } from "std::io"
grab { run as run_process } from "std::process"
```

Modules are checked and compiled as part of the project. Their exports are
listed in `src/native/project.rs`; the operating-system and database primitives
are implemented in the generated native runtime.

## Error handling conventions

Standard-library operations use the return shape that matches their successful
result:

- If success produces a value, fallible operations return `(value, error)`.
  The error is an empty string on success. Check it before using the value.
- If success has no useful value to return, fallible side-effect operations
  return an error string. An empty string means success.
- If the call violates its contract or the runtime cannot safely continue, it
  raises a catchable Xenith `Error`. Use `try/catch` for these failures.
- Lookup APIs use a boolean `found` field when absence is normal. For example,
  `std::env.get` returns `(value, found)`; the boolean is not an error flag.

This means a file read returns `(contents, error)`, while a file write returns
an error string. Both are checked with `len(result[1]) == 0` or
`len(error) == 0`. Database connection and prepared-statement failures raise
catchable errors; APIs that return error strings or `(value, error)` keep those
shapes as documented.

## Data and storage

- **`std::json`** validates JSON, pretty-prints arbitrary JSON with `format`,
  returns a quoted JSON string from `escape`, decodes objects, and converts
  string, integer, and boolean scalar values. `format` returns a
  `tuple<string, string>` containing formatted JSON and an error string; valid
  input is formatted with two-space indentation, while invalid input returns
  an error. `parse` returns an immutable `Value` view over a JSON value;
  `get` and `at` traverse object fields and array elements recursively. Create
  objects and arrays with `create_object` and `create_array`; update them with
  `set`, object `remove`, `append`, `set_at`, and array `remove_at`. `length` counts object fields or
  array elements, and `keys` returns an array `Value` that can be traversed
  with `at`. Create scalar values with `string_value`, `integer`,
  `float_value`, `boolean_value`, and `null_value`. Use `kind`, `is_null`,
  `as_string`, `as_i64`, `as_float`, and `as_boolean` to inspect and read
  values. `stringify` produces formatted JSON.
  Access, mutation, and conversion helpers return `(value, error)` tuples.
  These operations return new immutable values, leaving the original intact.
  Parsing and traversal validate nested containers iteratively, without a fixed
  nesting-depth limit. `Value` remains an immutable source-text view, so each
  traversal scans the source text; this keeps the representation simple and
  avoids allocating a second tree for small CLI and data programs.
- **`std::db`** works with SQLite connections, SQL execution, transactions,
  table queries, and typed row helpers. `prepare` creates a reusable SQLite
  statement; bind values by 1-based parameter index with `bind_i64`,
  `bind_float`, `bind_string`, `bind_bool`, or `bind_null`. `step` returns true
  for a row and false when the statement is done. Read result columns by
  0-based index with `column_i64`, `column_float`, `column_string`, and
  `column_is_null`; use `reset` to reuse a statement and `finalize` when done.
  Create schemas with SQL. Prepared statement failures raise catchable runtime
  errors. Bind user-provided values instead of interpolating them into SQL.
- **`std::config`** reads application configuration.

## Operating system and network

- **`std::fs`** reads, writes, and manages files and directories.
- **`std::env`** reads process arguments and environment variables.
- **`std::cli`** parses `std::env.args()` into positional arguments, valued
  options, and flags. It accepts `--key=value`, `--key value`, short options,
  grouped short flags, and `--` to end option parsing. `parse` returns a tuple
  of positional arguments, an option map, flags, and an error string. Repeated
  options use the last value; short option names are one-character keys such as
  `"n"`. Use `--key=value` when a value begins with `-`.
- **`std::io`** reads all standard input and writes to standard output or
  standard error. Writes return an empty string on success or an error message.
- **`std::process`** runs a program directly with an argument list (without a
  shell), captures stdout and stderr, and reports its exit status. `run` returns
  `(status, stdout, stderr, error)`; a launch or capture error uses status `-1`.
- **`std::net`** provides raw TCP listeners and connections, byte reads and
  writes, timeouts, and local and peer addresses. It does not implement
  application protocols.
- **`std::time`** provides Unix seconds and milliseconds, monotonic elapsed
  milliseconds, and millisecond sleep. Use monotonic time for measuring
  durations; Unix time can change when the system clock is adjusted.
- **`std::random`** provides uniformly distributed inclusive integer ranges
  and random bytes from the operating system's random source. Integer bounds
  must be ordered, and byte requests are limited to 64 MiB. Failures are
  catchable runtime errors.

## Built-ins

The compiler also provides a small set of global built-ins, including `echo`
and `len`. Their accepted argument types are checked by the compiler.
