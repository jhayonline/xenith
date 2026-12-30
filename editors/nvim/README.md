# Xenith for Neovim

Filetype detection, syntax highlighting, indenting, and the `xenith-analyzer`
language server.

## Install

Build and install the binaries first — the plugin runs the server by name:

```sh
cargo install --path /path/to/xenith
```

That puts `xenith` and `xenith-analyzer` in `~/.cargo/bin`.

### lazy.nvim

Point at a local checkout:

```lua
{
  dir = "/path/to/xenith/editors/nvim",
  name = "xenith.nvim",
  lazy = false,
  config = function()
    require("xenith").setup()
  end,
}
```

Or install straight from the repository, which carries the plugin in a
subdirectory:

```lua
{
  "jhayonline/xenith",
  name = "xenith.nvim",
  lazy = false,
  config = function()
    require("xenith").setup()
  end,
}
```

### Without a plugin manager

Copy or symlink the contents of this directory into `~/.config/nvim`, then call
`require("xenith").setup()` from your config.

## Options

```lua
require("xenith").setup({
  cmd = { "xenith-analyzer" },   -- server command
  root_markers = { "xenith.toml", ".git" }, -- project root detection
  enable = true,            -- false to skip the server entirely
  inlay_hints = true,       -- false to hide types and parameter names beside the code
  server = {                -- merged into vim.lsp.config
    capabilities = require("cmp_nvim_lsp").default_capabilities(),
  },
})
```

Highlighting and indenting work with no setup call at all; `setup()` only
registers the language server.

With [nvim-web-devicons](https://github.com/nvim-tree/nvim-web-devicons) installed,
`.xen` files and `xenith.toml` get a flame as their icon in the file tree, tabs, status
line and pickers. It needs a Nerd Font and no setup.

When the server's binary changes, such as after `cargo build --release`, the plugin
starts it again on every open Xenith buffer, so the editor never goes on checking code
with the language as it was before the build.

## What the server does

`xenith-analyzer` provides compiler-backed diagnostics with Xenith error codes,
help text and typo quick fixes; completion, hover, signature help, inlay hints,
semantic tokens, go to definition, references, rename, code actions, document symbols,
and workspace symbol search. Workspace symbols index `.xen` files under the
project root, with open buffers taking precedence over disk contents.

Completion offers names that the file has not imported yet, with the module beside each
one, and choosing one adds its `grab`. Inside a `grab` statement it offers the names of
the module between the braces and the modules between the quotes.

Inlay hints show the type of each name that is written without one, and the names of
the parameters at a call with two or more arguments. They come from the checker, and
the plugin turns them on for Xenith buffers. `:lua vim.lsp.inlay_hint.enable(false)`
hides them for a while, and `inlay_hints = false` in `setup()` for good.

Completions understand explicitly annotated struct receivers. Symbol resolution
respects function and brace-delimited local scopes. Cross-file references and
rename are still limited; use these operations on symbols in the current file
until project-wide semantic identity is implemented.
