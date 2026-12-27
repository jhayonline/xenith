# Xenith

Xenith is a blazingly fast, memory-safe, strictly typed, general-purpose
language. The native compiler is the only execution path.

## Layout

| Path | Purpose |
|---|---|
| `src/native/syntax.rs` | Lexer, parser, and source program model |
| `src/native/check.rs` | Name and type checking, generic specialization |
| `src/native/codegen.rs` | Cranelift object generation and host linking |
| `src/native/runtime.rs` | Generated C runtime and host primitives |
| `src/native/project.rs` | Projects, module loading, standard module wrappers |
| `src/native/names.rs` | What each name in a file stands for; joins modules into one program |
| `src/native/analyzer.rs` | Syntax-backed indexes for LSP editor features |
| `src/bin/xenith-analyzer.rs` | LSP server for compiler diagnostics and editor features |
| `tests/native_*.rs` | Compiled program and runtime integration coverage |

## Development

Use `cargo check` for a compile check. Native integration tests invoke the host
C compiler. Do not add a second parser or execution path: language behavior
belongs in the compiler frontend and checked representation.

Standard modules are declared in `standard_native_source()` in
`src/native/project.rs`; host operations are implemented in `runtime.rs` and
lowered from `codegen.rs`.

Imports resolve in one place, `project::resolve_import`: a declared
`[dependencies]` package (`"name"` is its `src/lib.xen`, `"name/part"` its
`src/part.xen`), otherwise a file next to the importer. `xenith-analyzer` calls
the same function, so editor features see the modules a build loads. Never
resolve an import path anywhere else.

## Language changes

A change to the language is finished only when these know it too:

- `xenith-analyzer`: diagnostics, completion, hover, `KEYWORDS` and quick fixes
- the Neovim syntax and indent files in `editors/nvim`
- the standard modules, code that `check.rs` generates, `examples` and `docs/tutorial`

Then run `cargo build --release`: the Neovim plugin starts that analyzer.

## Xenith style

For every `.xen` file and every example in the docs:

- Each field of a `struct` goes on its own line. Only an empty struct is one line.
- A struct value with many or nested fields also gets a line for each field.
- A body of one short statement goes on the same line, without braces:
  `if (done) return;` or `for (brick in bricks) despawn(brick.entity);`. A longer
  body, or one of several statements, goes in braces on its own lines.
- Blank lines separate the steps of a function: after early exits, between groups of
  `let`s and assignments, around blocks, and before the final `return`.

## Runtime caution

The generated C runtime and Cranelift lowering share ABI and memory-layout
assumptions that Rust cannot verify. When changing runtime data structures,
inspect every codegen offset and keep ownership behavior consistent. Run the
relevant compiled integration coverage after such changes.
