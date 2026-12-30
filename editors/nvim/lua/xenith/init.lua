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
  -- Show the type of each name written without one, and the names of parameters at
  -- calls, beside the code. Set false to leave that to your own configuration.
  inlay_hints = true,
  -- Set false to handle the server registration yourself.
  enable = true,
}

local function default_command()
  local here = debug.getinfo(1, "S").source:sub(2)
  local built = vim.fn.fnamemodify(here, ":p:h:h:h:h:h") .. "/target/release/xenith-analyzer"
  return { vim.fn.executable(built) == 1 and built or "xenith-analyzer" }
end

-- Restarts the language server whenever its binary changes, such as after
-- `cargo build --release`, so that an open editor never keeps checking code with
-- the language as it was before. A running server keeps the old program in memory.
local function restart_when_rebuilt(command)
  local binary = vim.fn.exepath(command)
  if binary == "" or not vim.uv then
    return
  end
  local watcher = vim.uv.new_fs_poll()
  if not watcher then
    return
  end
  local last = (vim.uv.fs_stat(binary) or {}).mtime
  watcher:start(binary, 2000, vim.schedule_wrap(function(_, _, now)
    if not now or (last and now.mtime.sec == last.sec and now.mtime.nsec == last.nsec) then
      return
    end
    last = now.mtime
    local buffers = {}
    local clients = vim.lsp.get_clients({ name = "xenith_analyzer" })
    for _, client in ipairs(clients) do
      for buffer in pairs(client.attached_buffers) do
        buffers[#buffers + 1] = buffer
      end
      client:stop()
    end
    if #buffers == 0 then
      return
    end
    -- A client that is still stopping would be reused, so wait for them all to be gone,
    -- and force any that take longer than three seconds.
    local waited = 0
    local function start_again()
      local stopping = vim.tbl_filter(function(client)
        return not client:is_stopped()
      end, clients)
      if #stopping > 0 and waited < 3000 then
        waited = waited + 100
        vim.defer_fn(start_again, 100)
        return
      end
      for _, client in ipairs(stopping) do
        client:stop(true)
      end
      -- Starting again goes through FileType, as opening the buffer did.
      for _, buffer in ipairs(buffers) do
        if vim.api.nvim_buf_is_valid(buffer) then
          vim.api.nvim_exec_autocmds("FileType", { buffer = buffer })
        end
      end
      vim.notify("xenith: the analyzer was rebuilt, so it started again", vim.log.levels.INFO)
    end
    vim.defer_fn(start_again, 100)
  end))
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
    if opts.inlay_hints and vim.lsp.inlay_hint and client:supports_method("textDocument/inlayHint") then
      vim.lsp.inlay_hint.enable(true, { bufnr = bufnr })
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

  restart_when_rebuilt(opts.cmd[1])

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
