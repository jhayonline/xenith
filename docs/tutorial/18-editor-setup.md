# Editor setup

The `xenith-lsp` binary publishes syntax and type diagnostics from the same
parser and checker used by the compiler. Install it with `cargo install --path .`
and configure your editor to launch `xenith-lsp` over stdio for `.xen` files.

The language server publishes compiler diagnostics, and the repository's
Neovim syntax configuration is available in `editors/nvim`.
