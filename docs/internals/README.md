# Compiler internals

Xenith has one execution pipeline:

```text
Xenith source -> native parser -> static checker -> Cranelift object -> host linker -> executable
```

The frontend and backend live in `src/native/`:

- `syntax.rs` tokenizes and parses source into the compiler's program model.
- `check.rs` validates types, control flow, imports, and entry-point rules.
- `mutation.rs` turns `mut` parameters into return values, and `shadow.rs` gives
  variables that hide others their own names.
- `codegen.rs` lowers checked programs to Cranelift's representation.
- `checks.rs` removes checks whose outcome is already known.
- `compile.rs` turns functions into machine code on all processor cores.
- `frames.rs` makes saving registers faster on AArch64.
- `runtime.rs` emits the C runtime used by generated programs.
- `project.rs` loads modules, exposes standard modules, and manages projects.
- `interface.rs` describes a library to the program that loads it.
- `analyzer.rs` indexes sources for the language server.

`src/main.rs` implements `new`, `check`, `build`, and `run`. The LSP calls the
same parser and checker. There is no interpreter fallback or alternate runtime.

What makes programs fast, and who frees what, is in the
[architecture notes](01-architecture.md#speed).

For code changes, see [contributing](12-contributing.md). The generated C
runtime contains layout and ABI details that must stay synchronized with
codegen.
