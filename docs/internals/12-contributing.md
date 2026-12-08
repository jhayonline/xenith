# Contributing

## Build

```sh
cargo check
cargo build --release
```

`cargo check` covers the compiler, CLI, and language server. Native integration
tests compile sample Xenith programs and require the host C toolchain.

## Compiler changes

Most language features cross three files:

1. Parse source and represent it in `src/native/syntax.rs`.
2. Resolve and type-check it in `src/native/check.rs`.
3. Lower the checked representation in `src/native/codegen.rs`.

Add a runtime function in `src/native/runtime.rs` only when the operation needs
host services or cannot be expressed in generated code. If it is public library
functionality, expose a wrapper in `src/native/project.rs` as well.

Changes to value layouts, closure captures, error propagation, or ABI calls must
be kept consistent across checker, codegen, and runtime. The runtime is C held
inside a Rust string; Rust's type checker cannot validate its struct offsets.

## Compiler-backed language server

`src/bin/xenith-analyzer.rs` must use the shared project loader, parser, and
checker. Keep diagnostic spans byte-based internally and convert them to UTF-16
positions at the LSP boundary. Add editor features through `native::analyzer`
and keep source-range conversion covered for Unicode text.
