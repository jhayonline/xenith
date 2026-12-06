# Standard modules

Import only the names a program uses:

```xenith
grab { Value, parse, get, at, kind, as_string, as_i64, stringify } from "std::json"
grab { connect, read, write, close } from "std::net"
grab { unix_millis, monotonic_millis, sleep_millis } from "std::time"
grab { integer, byte_array } from "std::random"
```

Modules are checked and compiled as part of the project. Their exports are
listed in `src/native/project.rs`; the operating-system and database primitives
are implemented in the generated native runtime.

## Data and storage

- **`std::json`** validates JSON, pretty-prints arbitrary JSON with `format`,
  returns a quoted JSON string from `escape`, decodes objects, and converts
  string, integer, and boolean scalar values. `format` returns a
  `tuple<string, string>` containing formatted JSON and an error string; valid
  input is formatted with two-space indentation, while invalid input returns
  an error. `parse` returns an immutable `Value` view over a JSON value;
  `get` and `at` traverse object fields and array elements recursively. Create
  objects and arrays with `create_object` and `create_array`; update them with
  `set`, `remove`, `append`, and `set_at`. `length` counts object fields or
  array elements, and `keys` returns an array `Value` that can be traversed
  with `at`. Create scalar values with `string_value`, `integer`,
  `float_value`, `boolean_value`, and `null_value`. Use `kind`, `is_null`,
  `as_string`, `as_i64`, `as_float`, and `as_boolean` to inspect and read
  values. `stringify` produces formatted JSON.
  Access, mutation, and conversion helpers return `(value, error)` tuples.
  These operations return new immutable values, leaving the original intact.
  The current parser and formatter accept up to 512 nested containers to keep
  recursive parsing bounded. `Value` remains an immutable source-text view, so
  repeated traversal reparses portions of that text; a stored tree is a future
  optimization rather than part of the current representation.
- **`std::db`** works with SQLite connections, SQL execution, transactions,
  table queries, and typed row helpers. Create schemas and migrations with SQL.
- **`std::config`** reads application configuration.

## Operating system and network

- **`std::fs`** reads, writes, and manages files and directories.
- **`std::env`** reads process arguments and environment variables.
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
