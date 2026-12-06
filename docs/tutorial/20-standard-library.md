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
  `get` and `at` traverse object fields and array elements recursively. Use
  `kind` to inspect a value, `as_string`, `as_i64`, or `as_boolean` to read a
  scalar, and `stringify` to produce formatted JSON from a `Value`. Access and
  conversion helpers return `(value, error)` tuples. A nested array can be
  traversed by calling `get` for its field, then `at` for an element, then
  `get` again for a field on that element. Values are immutable views; this
  API does not yet construct or mutate JSON objects and arrays.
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
