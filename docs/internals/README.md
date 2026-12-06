# Compiler internals

Xenith has one execution pipeline:

```text
Xenith source -> native parser -> static checker -> Cranelift object -> host linker -> executable
```

The frontend and backend live in `src/native/`:

- `syntax.rs` tokenizes and parses source into the compiler's program model.
- `check.rs` validates types, control flow, imports, and entry-point rules.
- `codegen.rs` lowers checked programs to native object code.
- `runtime.rs` emits the C runtime used by generated programs.
- `project.rs` loads modules, exposes standard modules, and manages projects.
- `orm.rs` contains SQLite schema and query support.

`src/main.rs` implements `new`, `check`, `build`, and `run`. The LSP calls the
same parser and checker. There is no interpreter fallback or alternate runtime.

For code changes, see [contributing](12-contributing.md). The generated C
runtime contains layout and ABI details that must stay synchronized with
codegen.
