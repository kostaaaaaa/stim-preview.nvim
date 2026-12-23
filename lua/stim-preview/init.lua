-- A live picture of the Stim circuit you are writing: source.lua finds the
-- circuits, stim-render (src/) draws them, float.lua and kitty.lua show them.

local M = {}

local source = require("stim-preview.source")
local server = require("stim-preview.server")
local float = require("stim-preview.float")
local kitty = require("stim-preview.kitty")

M.config = {
  binary = nil, -- a stim-render to use instead of the plugin's own
  scale = 1.0, -- 1.0 makes qubit numbers a little smaller than your text
  max_width = 0.5, -- of the window, at most
  max_height = 0.5,
  -- ms after a keystroke before redrawing / re-checking
  debounce = 25,
  lint_debounce = 150,
  preview = true,
  diagnostics = true,
}

M.ns = vim.api.nvim_create_namespace("stim-preview")

local FILETYPES = { "stim", "python" }

local timers = {} -- buf -> { update = uv_timer, lint = uv_timer }
local written = {} -- frames in the order they were made
local want ---@type {buf: integer, first: integer}? the circuit the cursor is in
local frame, shown = 0, 0 -- the last one asked for, and the last one shown
local requested_key, shown_key ---@type string?, string?
local warned = false

-- Run fn(buf) once `ms` have passed without another call for `which`.
local function debounced(buf, which, ms, fn)
  timers[buf] = timers[buf] or {}
  local t = timers[buf][which] or vim.uv.new_timer()
  timers[buf][which] = t
  t:stop()
  t:start(ms, 0, function()
    vim.schedule(function()
      if vim.api.nvim_buf_is_valid(buf) then
        fn(buf)
      end
    end)
  end)
end

function M.lint(buf)
  if not vim.api.nvim_buf_is_valid(buf) then
    return
  end
  local circuits = source.circuits(buf)
  if not M.config.diagnostics or #circuits == 0 then
    vim.diagnostic.reset(M.ns, buf)
    return
  end
  local tick = vim.api.nvim_buf_get_changedtick(buf)
  local out, waiting = {}, #circuits
  for _, c in ipairs(circuits) do
    server.request({ cmd = "check", text = c.text }, function(resp)
      vim.schedule(function()
        for _, d in ipairs(resp.diags or {}) do
          local shift = d.line == 0 and c.col or 0
          local lnum = c.first + d.line
          out[#out + 1] = {
            lnum = lnum,
            col = d.col + shift,
            end_lnum = lnum,
            end_col = d.end_col + shift,
            severity = d.severity,
            message = d.message,
            source = "stim",
          }
        end
        waiting = waiting - 1
        if waiting > 0 or not vim.api.nvim_buf_is_valid(buf) then
          return
        end
        if vim.api.nvim_buf_get_changedtick(buf) == tick then
          vim.diagnostic.set(M.ns, buf, out)
        else
          debounced(buf, "lint", M.config.lint_debounce, M.lint)
        end
      end)
    end, true)
  end
end

local function close_preview()
  want, requested_key, shown_key = nil, nil, nil
  float.close()
end

local function colors()
  local function hex(group, attr)
    local ok, hl = pcall(vim.api.nvim_get_hl, 0, { name = group, link = false })
    return ok and hl[attr] and ("#%06x"):format(hl[attr]) or nil
  end
  local dark = vim.o.background == "dark"
  return {
    fg = hex("NormalFloat", "fg") or hex("Normal", "fg") or (dark and "#d8dee9" or "#222222"),
    bg = hex("NormalFloat", "bg") or hex("Normal", "bg") or (dark and "#1e2030" or "#ffffff"),
    accent = dark and "#ffd23f" or "#f0b400",
    warn = hex("DiagnosticError", "fg") or "#e05050",
  }
end

--- kitty reads each frame's file once, so only the last few are kept.
local function remember(path)
  written[#written + 1] = path
  if #written > 20 then
    os.remove(table.remove(written, 1))
  end
end

function M.update(buf)
  local win = vim.api.nvim_get_current_win()
  if not M.config.preview or not float.available() or not vim.api.nvim_buf_is_valid(buf) then
    return
  end
  if vim.api.nvim_win_get_buf(win) ~= buf then
    return
  end
  local cursor = vim.api.nvim_win_get_cursor(win)
  local line, col = cursor[1] - 1, cursor[2]
  local c = source.at(buf, line)
  if not c then
    close_preview()
    return
  end
  want = { buf = buf, first = c.first }

  local size = kitty.cell_size()
  local function limit(cells, share, least)
    return math.min(math.max(least, cells * share - 2), kitty.MAX_CELLS)
  end
  local opts = {
    scale = M.config.scale,
    cell = { size.w, size.h },
    max_w = math.floor(limit(vim.api.nvim_win_get_width(win), M.config.max_width, 20) * size.w),
    max_h = math.floor(limit(vim.api.nvim_win_get_height(win), M.config.max_height, 4) * size.h),
    colors = colors(),
  }
  -- the cursor moved within one target: keep the frame
  local _, target = vim.api.nvim_get_current_line():sub(1, col + 1):gsub("%S+", "")
  local key = vim.json.encode({ buf, vim.api.nvim_buf_get_changedtick(buf), win, line, target, opts })
  if key == requested_key and (key ~= shown_key or float.is_open()) then
    return
  end
  requested_key = key
  frame = frame + 1
  local this = frame
  -- a new file each time: kitty may still be reading the last one
  opts.out = ("%s/%06d.%s"):format(M.dir, this, kitty.remote() and "png" or "rgba")

  local t0 = vim.uv.hrtime()
  local request = { text = c.text, line = line - c.first, col = line == c.first and math.max(0, col - c.col) or col, opts = opts }
  server.request(request, function(resp)
    vim.schedule(function()
      if resp.error then
        requested_key = nil
        if not warned then
          warned = true
          vim.notify("stim-preview: " .. resp.error, vim.log.levels.ERROR)
        end
        return
      end
      if resp.path then
        remember(resp.path)
      end
      -- drop stale frames, and frames for a circuit the cursor has left
      if this < shown or not want or want.buf ~= buf or want.first ~= c.first or vim.api.nvim_get_current_win() ~= win then
        if requested_key == key then
          requested_key = nil
        end
        return
      end
      if resp.empty then
        float.close()
        return
      end
      shown, shown_key = this, key
      M.last = { render_ms = resp.ms, total_ms = (vim.uv.hrtime() - t0) / 1e6, w = resp.w, h = resp.h }
      resp.note = table.concat(resp.notes, "  ")
      resp.first, resp.last = c.first + resp.layer[1] + 1, c.first + resp.layer[2] + 1
      float.show(win, resp)
    end)
  end)
end

function M.attach(buf)
  if vim.b[buf].stim_preview_attached then
    return
  end
  vim.b[buf].stim_preview_attached = true
  local group = vim.api.nvim_create_augroup("stim-preview.buf." .. buf, { clear = true })
  local function on(events, callback)
    vim.api.nvim_create_autocmd(events, { group = group, buffer = buf, callback = callback })
  end
  on({ "TextChanged", "TextChangedI" }, function()
    debounced(buf, "lint", M.config.lint_debounce, M.lint)
    debounced(buf, "update", M.config.debounce, M.update)
  end)
  on({ "CursorMoved", "CursorMovedI", "BufEnter" }, function()
    debounced(buf, "update", M.config.debounce, M.update)
  end)
  on({ "BufLeave", "WinLeave" }, close_preview)
  on("BufWipeout", function()
    source.forget(buf)
    for _, t in pairs(timers[buf] or {}) do
      t:stop()
      t:close()
    end
    timers[buf] = nil
  end)
  M.lint(buf)
  debounced(buf, "update", M.config.debounce, M.update)
end

local function command(args)
  local sub, val = args.fargs[1] or "status", args.fargs[2]
  if sub == "preview" or sub == "diagnostics" then
    local on = not M.config[sub]
    if val == "on" or val == "off" then
      on = val == "on"
    end
    M.config[sub] = on
    if sub == "diagnostics" then
      for buf in pairs(timers) do
        M.lint(buf)
      end
    elseif on then
      M.update(vim.api.nvim_get_current_buf())
    else
      close_preview()
    end
    vim.notify(("stim-preview: %s %s"):format(sub, on and "on" or "off"))
  elseif sub == "restart" then
    close_preview()
    server.stop()
    M.update(vim.api.nvim_get_current_buf())
  elseif sub == "status" then
    local st = server.status()
    local lines = {
      ("renderer: %s (%s)"):format(st.running and (st.ready and "ready" or "starting") or "stopped", st.binary),
    }
    if M.last then
      lines[#lines + 1] = ("last redraw: %.1f ms in the renderer, %.1f ms end to end, %dx%d px"):format(
        M.last.render_ms,
        M.last.total_ms,
        M.last.w,
        M.last.h
      )
    end
    if not float.available() then
      lines[#lines + 1] = "preview off: it needs a terminal with the kitty graphics protocol (kitty, Ghostty)"
    end
    vim.list_extend(lines, st.stderr)
    vim.notify(table.concat(lines, "\n"))
  else
    vim.notify("stim-preview: unknown subcommand " .. sub, vim.log.levels.WARN)
  end
end

function M.setup(opts)
  M.config = vim.tbl_deep_extend("force", M.config, opts or {})
  server.binary = M.config.binary

  local base = vim.env.XDG_RUNTIME_DIR
  if not base or vim.fn.isdirectory(base) == 0 then
    base = vim.fn.stdpath("cache")
  end
  M.dir = base .. "/stim-preview-" .. vim.fn.getpid()
  vim.fn.mkdir(M.dir, "p")

  local group = vim.api.nvim_create_augroup("stim-preview", { clear = true })
  local function on(events, callback, pattern)
    vim.api.nvim_create_autocmd(events, { group = group, pattern = pattern, callback = callback })
  end
  on("FileType", function(ev)
    M.attach(ev.buf)
  end, FILETYPES)
  on({ "VimResized", "WinResized" }, function(ev)
    if ev.event == "VimResized" then
      kitty.reset_cell_size() -- the font size may have changed
    end
    -- the float resizing itself also fires WinResized: ignore that
    local others = vim.tbl_filter(function(w)
      return w ~= float.win()
    end, (vim.v.event or {}).windows or {})
    if float.is_open() and (ev.event == "VimResized" or #others > 0) then
      close_preview()
      M.update(vim.api.nvim_get_current_buf())
    end
  end)
  -- a scroll redraws nothing; the float only changes sides if it must
  on("WinScrolled", function()
    local win = float.src_win()
    if win and (vim.v.event or {})[tostring(win)] then
      float.place()
    end
  end)
  on("ColorScheme", function()
    float.refresh_hl()
    if float.is_open() then
      M.update(vim.api.nvim_get_current_buf())
    end
  end)
  on("VimLeavePre", function()
    float.close() -- also frees the images in kitty
    server.stop()
    vim.fn.delete(M.dir, "rf")
  end)
  vim.api.nvim_create_user_command("Stim", command, {
    nargs = "*",
    desc = "stim-preview: Stim circuit preview and checks",
    complete = function(arglead, line)
      local words = vim.split(line, "%s+")
      local all = #words <= 2 and { "preview", "diagnostics", "status", "restart" }
        or (words[2] == "preview" or words[2] == "diagnostics") and { "on", "off", "toggle" }
        or {}
      return vim.tbl_filter(function(o)
        return vim.startswith(o, arglead)
      end, all)
    end,
  })

  for _, b in ipairs(vim.api.nvim_list_bufs()) do
    if vim.api.nvim_buf_is_loaded(b) and vim.tbl_contains(FILETYPES, vim.bo[b].filetype) then
      M.attach(b)
    end
  end
end

return M
