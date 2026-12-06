# Standard modules

Import only the names a program uses:

```xenith
grab { validate, object } from "std::json"
grab { connect, read, write, close } from "std::net"
```

Modules are checked and compiled as part of the project. Their exports are
listed in `src/native/project.rs`; the operating-system and database primitives
are implemented in the generated native runtime.

## Data and storage

- **`std::json`** validates JSON, escapes strings, decodes objects, and converts
  string, integer, and boolean scalar values.
- **`std::db`** works with SQLite connections, transactions, migrations, typed
  row helpers, and bounded connection pools.
- **`std::config`** reads application configuration.

## Operating system and network

- **`std::fs`** reads, writes, and manages files and directories.
- **`std::env`** reads process arguments and environment variables.
- **`std::net`** provides raw TCP listeners and connections, byte reads and
  writes, timeouts, and local and peer addresses. It does not implement
  application protocols.

## Built-ins

The compiler also provides a small set of global built-ins, including `echo`
and `len`. Their accepted argument types are checked by the compiler.
