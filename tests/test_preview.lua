-- The plugin with the real renderer: nvim -l tests/test_preview.lua
-- Captures what would go to the terminal. $STIM_RENDER picks the binary.

local root = vim.fn.fnamemodify(debug.getinfo(1, "S").source:sub(2), ":p:h:h")
vim.opt.rtp:prepend(root)
vim.env.KITTY_WINDOW_ID = vim.env.KITTY_WINDOW_ID or "1"
vim.env.SSH_CONNECTION, vim.env.SSH_CLIENT, vim.env.SSH_TTY, vim.env.TMUX = nil, nil, nil, nil
vim.o.termguicolors, vim.o.columns, vim.o.lines, vim.o.swapfile = true, 140, 50, false

local pass, fail = 0, 0
local function check(name, ok, detail)
  if ok then
    pass = pass + 1
  else
    fail = fail + 1
    print("FAIL " .. name .. (detail ~= nil and ("\n     " .. vim.inspect(detail)) or ""))
  end
end

local sent = {}
vim.api.nvim_ui_send = function(data)
  sent[#sent + 1] = data
end
local function frames()
  return #vim.tbl_filter(function(d)
    return d:find("a=T", 1, true)
  end, sent)
end

vim.cmd("filetype plugin on")
vim.cmd("runtime! ftdetect/*.lua")
local plugin = require("stim-preview")
local float = require("stim-preview.float")
plugin.setup({ binary = vim.env.STIM_RENDER })
vim.notify = function(msg)
  check("no message: " .. msg, false)
end

--- Put the cursor on the line that starts with `text` and wait for its frame.
local function go(text, col)
  local n = frames()
  vim.fn.cursor(1, 1)
  local l = vim.fn.search("^\\s*\\V" .. text, "cW")
  vim.api.nvim_win_set_cursor(0, { l, col or 0 })
  vim.api.nvim_exec_autocmds("CursorMoved", { buffer = 0 })
  vim.wait(2000, function()
    return frames() > n
  end, 5)
  vim.wait(20)
  return l
end
local function title()
  local t = float.is_open() and vim.api.nvim_win_get_config(float.win()).title
  return t and t[1][1] or nil
end
local function footer()
  local f = vim.api.nvim_win_get_config(float.win()).footer
  return f and f[1] and f[1][1] or ""
end

-- a .stim file --------------------------------------------------------------
vim.cmd.edit(root .. "/examples/surface_d3.stim")
check("filetype", vim.bo.filetype == "stim", vim.bo.filetype)
go("CX 2 3", 3)
check("float opens with the code and layer", title() == " [[9,1,3]] tick 2: CX ", title())
local cfg = vim.api.nvim_win_get_config(float.win())
check("at the right edge", cfg.col + cfg.width + 2 == vim.o.columns, cfg)
local lines = vim.api.nvim_buf_get_lines(vim.api.nvim_win_get_buf(float.win()), 0, -1, false)
check("one line of placeholders per row", #lines == cfg.height, #lines)
local first = sent[1]
local keys, payload = first:match("\27_G([^;]*);([^\27]*)")
check("raw RGBA from a file", keys:find("f=32", 1, true) and keys:find("t=f", 1, true), keys)
local stat = vim.uv.fs_stat(vim.base64.decode(payload))
check("the file is s x v pixels", stat and stat.size == keys:match("s=(%d+)") * keys:match("v=(%d+)") * 4, { keys, stat and stat.size })

local n = frames()
vim.api.nvim_win_set_cursor(0, { vim.fn.line("."), 4 })
vim.api.nvim_exec_autocmds("CursorMoved", { buffer = 0 })
vim.wait(150)
local same = frames() - n
check("a new target redraws", go("CX 2 3", 8) and frames() > n + same)
n = frames()
vim.api.nvim_exec_autocmds("CursorMoved", { buffer = 0 })
vim.wait(150)
check("the same target doesn't", frames() == n, frames() - n)

go("DETECTOR(2, 2, 0) rec", 20)
check("a record names its qubit", footer():find("rec[-7]=9", 1, true), footer())
go("M 1 3")
check("the last measurement cuts X_L", footer():find("X_L cut by M", 1, true), footer())

-- the float keeps off the cursor
local l = go("QUBIT_COORDS(1, 1)")
vim.cmd("normal! zt")
vim.wait(50)
float.place()
check("below, with the cursor at the top", vim.api.nvim_win_get_config(float.win()).row > 0, l)
check("sides", float.pick_side("top", 20, 24, 20, 50, 15) == "top" and float.pick_side("top", 5, 9, 5, 50, 15) == "bottom"
  and float.pick_side("bottom", 1, 50, 40, 50, 15) == "top")

-- typing -----------------------------------------------------------------
local function diagnostics_after(edit)
  local seen = false
  local id = vim.api.nvim_create_autocmd("DiagnosticChanged", {
    callback = function()
      seen = true
    end,
  })
  edit()
  vim.api.nvim_exec_autocmds("TextChanged", { buffer = 0 })
  vim.wait(2000, function()
    return seen
  end, 5)
  vim.api.nvim_del_autocmd(id)
  return vim.diagnostic.get(0)
end
check("the example is clean", #vim.diagnostic.get(0) == 0, vim.diagnostic.get(0))
local at = go("CX 2 1")
local line = vim.api.nvim_get_current_line()
local d = diagnostics_after(function()
  vim.api.nvim_set_current_line((line:gsub("11 10", "11 12")))
end)
check("a wrong target is found", #d > 1 and vim.iter(d):any(function(x)
  return x.lnum == at - 1 and x.message:find("qubit 12 is already", 1, true)
end), d)
d = diagnostics_after(function()
  vim.api.nvim_set_current_line("CZX 2 1")
end)
check("a typo is found", vim.iter(d):any(function(x)
  return x.lnum == at - 1 and x.severity == vim.diagnostic.severity.ERROR and x.message:find("did you mean", 1, true)
end), d)
d = diagnostics_after(function()
  vim.api.nvim_set_current_line(line)
end)
check("fixing it clears them", #d == 0, d)
vim.bo.modified = false

-- a file with a problem, opened and not edited
local broken = vim.fn.tempname() .. ".stim"
vim.fn.writefile({ "R 0 1 2", "TICK", "CX 0 1 2", "TICK", "M 1" }, broken)
vim.cmd.edit(broken)
vim.wait(2000, function()
  return #vim.diagnostic.get(0) > 0
end, 5)
d = vim.diagnostic.get(0)
check("problems show on opening a file", #d == 1 and d[1].lnum == 2, d)

-- Python -------------------------------------------------------------------
if pcall(vim.treesitter.language.inspect, "python") then
  vim.cmd.edit(root .. "/examples/repetition.py")
  check("leaving a buffer closes the float", not float.is_open())
  go("CX 0 1", 8)
  check("a circuit in a Python string", title() == " [[3,1,1]] tick 1: CX ", title())
  vim.api.nvim_win_set_cursor(0, { 1, 0 })
  vim.api.nvim_exec_autocmds("CursorMoved", { buffer = 0 })
  vim.wait(300, function()
    return not float.is_open()
  end)
  check("no float outside it", not float.is_open())
  at = go("MR 1 3")
  d = diagnostics_after(function()
    vim.api.nvim_set_current_line("    MR 1 x")
  end)
  local e = d[1] or {}
  check("a problem lands on its line and column", e.lnum == at - 1 and e.col == 9 and e.end_col == 10, d)
  vim.bo.modified = false
else
  print("skipped Python: no treesitter parser")
end

-- closing ------------------------------------------------------------------
vim.cmd.enew()
check("both images are freed", sent[#sent]:find("a=d", 1, true) and sent[#sent - 1]:find("a=d", 1, true), sent[#sent])
vim.api.nvim_exec_autocmds("VimLeavePre", {})
check("frames are cleaned up", vim.fn.isdirectory(plugin.dir) == 0)
print(("%d passed, %d failed"):format(pass, fail))
os.exit(fail == 0 and 0 or 1)
