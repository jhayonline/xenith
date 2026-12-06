# Xenith for Neovim

Filetype detection, syntax highlighting, indenting, and the `xenith-lsp`
language server.

## Install

Build and install the binaries first — the plugin runs the server by name:

```sh
cargo install --path /path/to/xenith
```

That puts `xenith` and `xenith-lsp` in `~/.cargo/bin`.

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
  cmd = { "xenith-lsp" },   -- server command
  root_markers = { ".git" },-- project root detection
  enable = true,            -- false to skip the server entirely
  server = {                -- merged into vim.lsp.config
    capabilities = require("cmp_nvim_lsp").default_capabilities(),
  },
})
```

Highlighting and indenting work with no setup call at all; `setup()` only
registers the language server.

## What the server does

`xenith-lsp` publishes syntax and type diagnostics as you edit. It uses the
compiler's parser and checker, so those diagnostics follow the same rules as
`xenith check`. Completion, hover, navigation, and rename are not implemented
yet.
