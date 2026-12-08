# Editor setup

The `xenith-analyzer` binary speaks the Language Server Protocol and uses
Xenith's parser, project loader, and type checker. It provides completion,
hover, signature help, semantic tokens, go to definition, references, rename,
code actions, document symbols, workspace symbol search, and compiler
diagnostics with error codes, explanations, typo suggestions, and quick fixes.
Install it with `cargo install --path .` and configure your editor to launch
`xenith-analyzer` over stdio for `.xen` files.

The repository includes filetype detection, syntax highlighting, indentation,
and LSP configuration for Neovim in `editors/nvim`. Workspace symbols include
unopened `.xen` files. Local navigation and rename respect lexical scopes;
project-wide reference and rename identity is still being developed.
