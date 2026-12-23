# Standard modules

Import only the names a program uses:

```xenith
grab { Outcome } from "std::outcome";
grab { Value, JsonError, parse, get, at, kind, as_string, as_i64, stringify } from "std::json";
grab { connect, read, write, close } from "std::net";
grab { unix_millis, monotonic_millis, sleep_millis } from "std::time";
grab { integer, byte_array } from "std::random";
grab { open, execute, prepare, bind_i64, bind_string, step, column_i64, column_string, finalize, close } from "std::db";
grab { parse as parse_args, has_flag, option } from "std::cli";
grab { read_stdin, write_stdout_line, write_stderr_line } from "std::io";
grab { run as run_process } from "std::process";
grab { join } from "std::text";
```

Modules are checked and compiled as part of the project. Their exports are
listed in `src/native/project.rs`; the operating-system and database primitives
are implemented in the generated native runtime.

## Error handling conventions

`std::json.parse`, `get`, `at`, `set`, `remove`, `append`, `set_at`,
`remove_at`, `length`, `keys`, `kind`, `is_null`, `stringify`, `format`,
`object`, `float_value`, scalar decoders, and `validate` return an `Outcome`.
Match `Pass(value)` for success and `Fail(error)` for invalid JSON, missing
keys, invalid array access, or invalid conversions; `JsonError` provides a
stable code, message, and help text. Other standard-library calls are still
being migrated to `Outcome`; their current error behavior is documented with
each module.
Tuples remain appropriate for ordinary multi-part data such as `(value, found)`
or `(status, stdout, stderr)`.

```xenith
let parsed = parse(input);
match (parsed) {
    Pass(value) => echo("JSON is valid")
    Fail(error) => echo("{error.code}: {error.message} — {error.help}")
}
```

## Data and storage

- **`std::json`** `encode(value)` turns any value into a JSON string: a struct
  becomes an object keyed by field name, leaving out `None` fields; lists and
  tuples become arrays; `map<string, V>` becomes an object; `Some(x)` encodes
  `x` and `None` is `null`. An enum variant without a value is its name as a
  string, and one with a value is `{"Name": value}`. Bytes, functions, maps
  with non-string keys and variants with several values have no JSON form.
  `json_encode(value)` is the same without the import. Beyond encoding,
  `std::json` validates JSON, pretty-prints arbitrary JSON with `format`,
  returns a quoted JSON string from `escape`, decodes objects, and converts
  string, integer, floating-point, and boolean scalar values. `parse`, `get`,
  `at`, `set`, `remove`, `append`, `set_at`, `remove_at`, `length`, `keys`,
  `kind`, `is_null`, `stringify`, `format`, `object`, `float_value`, scalar decoders, and `validate` return
  `Outcome` values; on success, `Value` is an immutable view. `get` and `at`
  traverse object fields and array elements recursively. Create objects and
  arrays with `create_object` and `create_array`; update them with `set`, object
  `remove`, `append`, `set_at`, and array `remove_at`. `length` counts object
  fields or array elements, and `keys` returns an array `Value` that can be traversed
  with `at`. Create scalar values with `string_value`, `integer`,
  `float_value`, `boolean_value`, and `null_value`. Use `kind`, `is_null`,
  `as_string`, `as_i64`, `as_float`, and `as_boolean` to inspect and read
  values. `stringify` and `format` produce formatted JSON, and `object` decodes
  a JSON object into a string map. Successful mutations return new immutable
  values, leaving the original intact. `_or_panic` names are temporary
  compatibility wrappers for existing programs.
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
  Create schemas with SQL. Database failures, including SQL execution and
  transaction failures, raise catchable errors. Bind user-provided values
  instead of interpolating them into SQL.
- **`std::config`** reads application configuration.

## Operating system and network

- **`std::fs`** reads, writes, and manages files and directories. Fallible
  operations return `Outcome<T, FsError>`; `exists`, `is_file`, and `is_dir`
  remain boolean checks. `FsError` carries a diagnostic code, message, and help
  text. Match `Outcome::Pass(value)` or `Outcome::Fail(error)` to handle a
  result explicitly.
- **`std::env`** reads process arguments and environment variables. `get`
  returns `(value, found)` because an unset variable is a normal lookup result;
  `cwd` returns `Outcome<string, EnvError>` when the working directory cannot
  be read.
- **`std::cli`** parses `std::env.args()` into positional arguments, valued
  options, and flags. It accepts `--key=value`, `--key value`, short options,
  grouped short flags, and `--` to end option parsing. `parse` returns the
  tuple `(positionals, options, flags)` and raises on malformed arguments.
  Repeated options use the last value; short option names are one-character
  keys such as `"n"`. Use `--key=value` when a value begins with `-`.
- **`std::io`** reads all standard input and writes to standard output or
  standard error. Fallible operations return `Outcome<T, IoError>`.
- **`std::process`** runs a program directly with an argument list (without a
  shell), captures stdout and stderr, and reports its exit status. `run` returns
  `Outcome<ProcessOutput, ProcessError>`; a nonzero child exit status is a
  normal result in `ProcessOutput.status`.
- **`std::net`** provides raw TCP listeners and connections, byte reads and
  writes, timeouts, and local and peer addresses. Fallible operations raise
  catchable errors; successful writes and timeout changes return `null`. It
  does not implement application protocols. To serve many connections at once,
  `poller()` makes a set of sockets to wait on, `watch` and `unwatch` put one
  in and take it out, and `ready(poller, maximum, timeout_ms)` waits and gives
  back those that can be read: a listener with a client to `accept`, or a
  connection with bytes to `read`, where a read of no bytes means the client
  has closed. A negative timeout waits without end, and a closed socket leaves
  the poller by itself.
- **`std::time`** provides Unix seconds and milliseconds, monotonic elapsed
  milliseconds, and millisecond sleep. Use monotonic time for measuring
  durations; Unix time can change when the system clock is adjusted.
- **`std::random`** provides uniformly distributed inclusive integer ranges
  and random bytes from the operating system's random source. Integer bounds
  must be ordered, and byte requests are limited to 64 MiB. Failures are
  catchable runtime errors.

## Built-ins

The compiler also provides a small set of global built-ins, including `echo`,
`len`, `append`, `contains`, `range`, `map`, `filter` and `flat_map`. Their
accepted argument types are checked by the compiler.
`range(start, end)` takes two `i32` or two `i64` values and returns the list of
integers from `start` up to, not including, `end`.
`flat_map(items, callback)` calls `callback` on each item and joins the lists
it returns, in order. Any built-in can be called as a method on a value, so
`range(1, 4).flat_map(f)` is `flat_map(range(1, 4), f)`.

## Text

**`std::text`** has `join(parts, separator)`, which puts `separator` between the
strings in `parts`: `join(["SUPER", "SHIFT", "Q"], "+")` is `"SUPER+SHIFT+Q"`.
