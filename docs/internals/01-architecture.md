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

`xenith-analyzer` uses the same parser, project loader, and checker as the
compiler. Its syntax-backed source index provides compiler diagnostics,
completion, hover, signature help, semantic tokens, navigation, references,
rename, code actions, document and workspace symbols. Workspace symbol search
indexes `.xen` files under the project root and overlays open buffers. Local
name resolution respects function and brace-delimited scopes. It applies
incremental LSP text edits, checks diagnostics off the async executor, and
discards stale document versions. Parsing and type checking still rerun against
the updated project after edits. The analyzer is not yet backed by a persistent, project-wide semantic database;
cross-file references and rename need stronger symbol identity before they can
be considered safe.

## Native backend

`codegen.rs` lowers checked functions and data layouts through Cranelift. The
compiler writes an object file and invokes the host linker. The runtime source
is embedded in `runtime.rs`. It is compiled with optimisations the first time a
version of the compiler builds something, and kept in the user's cache folder:
`$XENITH_CACHE_DIR`, `$XDG_CACHE_HOME/xenith`, `~/Library/Caches/xenith` on macOS
or `~/.cache/xenith`. Deleting it is safe. Calls crossing the
generated-code/runtime boundary must agree on names, argument layouts, return
layouts, and ownership conventions.

SQLite support links the bundled SQLite implementation. Other operating-system
operations are provided by runtime functions exposed through standard modules.

Work that succeeds shouldn't pay for errors:

- A place that can raise has a constant `XenithErrorSite` in the object, with its
  function and source offset. The runtime finds the line and column only when an
  error is raised.
- Overflow, division and index checks are inline, and raise out of line in a cold
  block that leaves the function or goes to the `catch`.
- Runtime functions can raise unless they are listed in `NEVER_RAISE`. The
  compiler checks for an error after them.
- `for` over `range(...)` counts without making the list, and `items =
  append(items, value)` grows the list in place if nothing else uses it.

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
