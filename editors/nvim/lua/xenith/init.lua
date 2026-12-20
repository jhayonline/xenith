-- Neovim support for Xenith.
--
-- Syntax highlighting, filetype detection and indenting come from the
-- ftdetect/syntax/indent directories and need no configuration. This module
-- only registers the language server.

local M = {}

local defaults = {
  -- Command used to start the server. When nil, the one built in this checkout by
  -- `cargo build --release` if there is one, so that the editor always knows the same
  -- language as the compiler next to it. Otherwise `xenith-analyzer` from PATH.
  cmd = nil,
  -- Files that mark the project root. The analyzer indexes Xenith files in
  -- this workspace and overlays open buffers for unsaved edits.
  root_markers = { "xenith.toml", ".git" },
  -- Extra options merged into the vim.lsp.config table (capabilities,
  -- on_attach, and so on).
  server = {},
  keymaps = true,
  -- Set false to handle the server registration yourself.
  enable = true,
}

local function default_command()
  local here = debug.getinfo(1, "S").source:sub(2)
  local built = vim.fn.fnamemodify(here, ":p:h:h:h:h:h") .. "/target/release/xenith-analyzer"
  return { vim.fn.executable(built) == 1 and built or "xenith-analyzer" }
end

---@param opts table|nil
function M.setup(opts)
  opts = vim.tbl_deep_extend("force", defaults, opts or {})
  opts.cmd = opts.cmd or default_command()

  if vim.fn.executable(opts.cmd[1]) == 0 then
    -- Not an error: the highlighting half of this plugin still works, and the
    -- user may simply not have built the server yet.
    vim.notify_once(
      ("xenith: %s not found on PATH; language features are off. Run `cargo install --path .` in the Xenith repo.")
        :format(opts.cmd[1]),
      vim.log.levels.WARN
    )
    return
  end

  if not opts.enable then
    return
  end

  local server_opts = vim.deepcopy(opts.server)
  local user_on_attach = server_opts.on_attach
  server_opts.on_attach = function(client, bufnr)
    if user_on_attach then
      user_on_attach(client, bufnr)
    end
    if not opts.keymaps then
      return
    end

    local mappings = {
      { "gd", vim.lsp.buf.definition, "Go to definition" },
      { "gr", vim.lsp.buf.references, "Find references" },
      { "K", vim.lsp.buf.hover, "Hover documentation" },
      { "<leader>rn", vim.lsp.buf.rename, "Rename symbol" },
      { "<leader>ca", vim.lsp.buf.code_action, "Code actions and quick fixes" },
      { "<leader>ws", vim.lsp.buf.workspace_symbol, "Search workspace symbols" },
      { "<C-s>", vim.lsp.buf.signature_help, "Function signature help", "i" },
    }
    for _, mapping in ipairs(mappings) do
      local mode = mapping[4] or "n"
      if vim.fn.maparg(mapping[1], mode, false, true).lhs == nil then
        vim.keymap.set(mode, mapping[1], mapping[2], {
          buffer = bufnr,
          silent = true,
          desc = "Xenith: " .. mapping[3],
        })
      end
    end
  end

  local config = vim.tbl_deep_extend("force", {
    cmd = opts.cmd,
    filetypes = { "xenith" },
    root_markers = opts.root_markers,
  }, server_opts)

  -- vim.lsp.config landed in 0.11; older versions get a plain autocmd.
  if vim.lsp.config ~= nil and vim.lsp.enable ~= nil then
    vim.lsp.config("xenith_analyzer", config)
    vim.lsp.enable("xenith_analyzer")
    return
  end

  vim.api.nvim_create_autocmd("FileType", {
    pattern = "xenith",
    group = vim.api.nvim_create_augroup("XenithLsp", { clear = true }),
    callback = function(event)
      local file = vim.api.nvim_buf_get_name(event.buf)
      local markers = vim.fs.find(opts.root_markers, {
        path = file,
        upward = true,
      })
      local root = markers[1] and vim.fs.dirname(markers[1]) or vim.fs.dirname(file)

      vim.lsp.start(vim.tbl_extend("force", config, {
        name = "xenith_analyzer",
        root_dir = root,
      }), { bufnr = event.buf })
    end,
  })
end

return M
