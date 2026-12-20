# Xenith

Xenith is a strictly typed, compiled language for small command line tools and
data-oriented programs. Programs are checked, compiled to native code through
Cranelift, and linked against a small generated C runtime.

## Quick start

```sh
cargo install --path .
xenith new hello
cd hello
xenith check
xenith build
xenith run
```

Projects use `xenith.toml` and `src/main.xen`. A program returns its process
status from `main`:

```xenith
function main() -> i32 {
    echo("Hello, Xenith");
    return 0;
}
```

## Language and libraries

The compiler supports typed functions, structs, enums, pattern matching,
closures, generic functions and structs, lists, maps, and tuples. Conditions
must be `bool`; numeric types do not mix implicitly. The standard modules
include filesystem, environment, configuration, JSON, SQLite, and raw TCP
support.

See the [tutorial](docs/tutorial/README.md) for the current language subset and
the [compiler notes](docs/internals/README.md) for implementation details.

## Command line

`xenith doctor` checks that the machine can build programs, and `xenith
--version` prints the compiler version and edition. `check` and `build` accept
`--message-format json` for tools, and exit codes separate program errors from
toolchain failures. Projects can depend on library packages through
`[dependencies]` in `xenith.toml`. See [the `xenith` command](docs/cli.md).

## Tools

`xenith-analyzer` provides compiler diagnostics with Xenith error codes and
suggestions, completion, hover, signature help, semantic tokens, navigation,
code actions, document symbols, and workspace symbol search over LSP. The
initial editor setup targets Neovim; the server uses the standard protocol and
can be connected to other LSP clients later. See the
[Editor setup](docs/tutorial/18-editor-setup.md).

## Current status

Xenith is under active development. The tutorial describes the language and
standard library, while the compiler notes describe the implementation.
