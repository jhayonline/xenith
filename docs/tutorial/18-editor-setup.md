# Editor setup

The `xenith-analyzer` binary speaks the Language Server Protocol and uses
Xenith's parser, project loader, and type checker. It provides completion,
hover, signature help, semantic tokens, go to definition, references, rename,
code actions, document symbols, workspace symbol search, and compiler
diagnostics with error codes, explanations, typo suggestions, and quick fixes.
Completion and hover follow the type a place expects: inside `{ }` written
without a struct name they offer that struct's fields, and where an enum is
expected they list its variants first, so bare variants such as `Left` resolve
to their enum. Top-level constants complete and resolve across modules, also
inside string interpolations. These keep working while a file is half typed.
Install it with `cargo install --path .` and configure your editor to launch
`xenith-analyzer` over stdio for `.xen` files.

The repository includes filetype detection, syntax highlighting, indentation,
and LSP configuration for Neovim in `editors/nvim`. The plugin starts the analyzer
that `cargo build --release` made in the same checkout, or the installed one if there
is none. Workspace symbols include
unopened `.xen` files. Local navigation and rename respect lexical scopes;
project-wide reference and rename identity is still being developed.
