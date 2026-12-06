# Compiler architecture

Xenith has one supported execution path: parse, type-check, generate native
object code, link the runtime, and execute the resulting program.

```text
src/main.xen
    -> native lexer and parser     src/native/syntax.rs
    -> static checker              src/native/check.rs
    -> Cranelift code generation    src/native/codegen.rs
    -> host linker and C runtime   src/native/project.rs, runtime.rs
```

`xenith check` runs through static checking. `xenith build` generates an
executable under `target/host/debug`, and `xenith run` builds as needed before
launching it. Unsupported programs fail during parsing, checking, or code
generation; no alternate evaluator runs them.

## The compiler frontend

The frontend owns the language model used by code generation. It parses modules,
types, expressions, and statements into `native::syntax::Program`. The checker
resolves names, validates types and control flow, specializes generic uses, and
produces a `TypedProgram`. Code generation consumes only checked programs.

The language server uses the same parser and checker to publish diagnostics.
Keeping that path shared means an error shown in the editor comes from the same
frontend as `xenith check`.

## Native backend

`codegen.rs` lowers checked functions and data layouts through Cranelift. The
compiler writes an object file and invokes the host linker. The runtime source
is embedded in `runtime.rs` and emitted beside the object. Calls crossing the
generated-code/runtime boundary must agree on names, argument layouts, return
layouts, and ownership conventions.

SQLite support links the bundled SQLite implementation. Other operating-system
operations are provided by runtime functions exposed through standard modules.

## Project and module loading

`project.rs` locates `xenith.toml`, loads imported source and standard modules,
and prepares the complete program before checking. Standard modules are source
strings in `standard_native_source`; their public functions wrap compiler
runtime primitives.

## Important constraints

- The compiler's source parser and checker define the language. Do not add a
  feature only to a runtime helper or documentation example.
- Keep frontend diagnostics and the LSP aligned with source spans and types.
- Runtime struct layouts are mirrored by codegen offsets. Change both sides
  together and verify all consumers.
- Generic code is specialized for concrete types before code generation.
