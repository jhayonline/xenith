-- The icon of Xenith files: a flame, wherever nvim-web-devicons draws file icons
-- (file tree, tabs, status line, pickers). It needs a Nerd Font, as every other
-- file icon does.

local function set_icon()
  local found, devicons = pcall(require, "nvim-web-devicons")
  if not found then
    return false
  end

  local flame = {
    icon = vim.fn.nr2char(0xf0238), -- nf-md-fire
    color = "#f4511e",
    cterm_color = "202",
    name = "Xenith",
  }
  devicons.set_icon({
    xen = flame,
    ["xenith.toml"] = flame,
  })
  devicons.set_icon_by_filetype({ xenith = "xen" })

  return true
end

-- A plugin manager may put nvim-web-devicons on the runtime path only after this
-- file ran, so try once more when the editor has started.
if not set_icon() then
  vim.api.nvim_create_autocmd("VimEnter", {
    once = true,
    callback = set_icon,
  })
end
