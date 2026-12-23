-- The floating window with the picture, at the right edge of the window, top or
-- bottom, whichever keeps off the code it shows. Each frame is sent under the
-- image id that isn't on screen before the placeholders switch to it, so the
-- float never shows half a frame.

local kitty = require("stim-preview.kitty")

local M = {}

local ns = vim.api.nvim_create_namespace("stim-preview.float")

local state = {
  win = nil, ---@type integer?
  buf = nil, ---@type integer?
  src_win = nil, ---@type integer?
  side = nil, ---@type "top"|"bottom"|nil
  frame = nil, ---@type table? the last one shown
  ids = nil, ---@type integer[]? the two image ids in use
  slot = 0, -- which of `ids` is on screen; 0 when nothing is
  sent = {}, ---@type table<integer, boolean> ids with image data in kitty
}

function M.available()
  return kitty.supported()
end

local function buf()
  if state.buf and vim.api.nvim_buf_is_valid(state.buf) then
    return state.buf
  end
  state.buf = vim.api.nvim_create_buf(false, true)
  vim.bo[state.buf].bufhidden = "hide"
  vim.bo[state.buf].undolevels = -1
  vim.bo[state.buf].filetype = "stim_preview"
  return state.buf
end

local function free_all()
  for id in pairs(state.sent) do
    kitty.delete(id)
  end
  state.sent, state.slot = {}, 0
end

--- The edge for a float `h` rows high: where it already is, unless that covers
--- the layer's rows (`first` to `last`, 1 = the window's top) or, if both edges
--- do, the cursor's.
---@return "top"|"bottom"
function M.pick_side(current, first, last, cursor, win_h, h)
  local function clear(side, a, b)
    if side == "top" then
      return a > h
    end
    return b <= win_h - h
  end
  current = current or "top"
  local other = current == "top" and "bottom" or "top"
  for _, rows in ipairs({ { first, last }, { cursor, cursor } }) do
    for _, side in ipairs({ current, other }) do
      if clear(side, rows[1], rows[2]) then
        return side
      end
    end
  end
  return cursor > win_h / 2 and "top" or "bottom"
end

--- Screen rows of lines first..last in `win`, cut to what it shows.
local function rows(win, first, last)
  local top, bottom = vim.fn.line("w0", win), vim.fn.line("w$", win)
  local origin = vim.fn.win_screenpos(win)[1] - 1
  local function row(l)
    return vim.fn.screenpos(win, math.min(math.max(l, top), bottom), 1).row - origin
  end
  return row(first), row(last)
end

local function config(src_win, frame)
  local win_w, win_h = vim.api.nvim_win_get_width(src_win), vim.api.nvim_win_get_height(src_win)
  local cursor = vim.api.nvim_win_get_cursor(src_win)[1]
  local first, last = rows(src_win, frame.first, frame.last)
  local row = rows(src_win, cursor, cursor)
  local h = frame.rows + 2
  state.side = M.pick_side(state.src_win == src_win and state.side or nil, first, last, row, win_h, h)
  local width = math.max(frame.cols, math.min(vim.fn.strdisplaywidth(frame.title) + 2, win_w - 2))
  return {
    relative = "win",
    win = src_win,
    row = state.side == "top" and 0 or math.max(0, win_h - h),
    col = math.max(0, win_w - width - 2),
    width = width,
    height = frame.rows,
    style = "minimal",
    border = "rounded",
    title = " " .. frame.title .. " ",
    title_pos = "center",
    footer = frame.note ~= "" and { { " " .. frame.note .. " ", "Comment" } } or "",
    footer_pos = "center",
    focusable = false,
    zindex = 45,
  }
end

--- Show a frame ({path, w, h, cols, rows, title, note, first, last}) over `src_win`.
function M.show(src_win, frame)
  if not M.available() or not vim.api.nvim_win_is_valid(src_win) then
    return
  end
  local ids = kitty.ids()
  if state.ids and state.ids[1] ~= ids[1] then
    free_all() -- 'termguicolors' changed, and with it the ids
  end
  state.ids = ids
  local slot = state.slot == 1 and 2 or 1
  local id = ids[slot]
  if not kitty.show(id, frame) then
    return
  end
  state.sent[id] = true

  local cfg = config(src_win, frame)
  local b = buf()
  local pad = (" "):rep(math.floor((cfg.width - frame.cols) / 2))
  local lines = vim.tbl_map(function(l)
    return pad .. l
  end, kitty.lines(id, frame.cols, frame.rows))
  vim.bo[b].modifiable = true
  vim.api.nvim_buf_set_lines(b, 0, -1, false, lines)
  vim.bo[b].modifiable = false
  vim.api.nvim_buf_clear_namespace(b, ns, 0, -1)
  vim.api.nvim_buf_set_extmark(b, ns, 0, 0, {
    end_row = #lines - 1,
    end_col = #lines[#lines],
    hl_group = kitty.hl(id),
    priority = 1000,
  })
  state.slot = slot

  if M.is_open() then
    vim.api.nvim_win_set_config(state.win, cfg)
  else
    cfg.noautocmd = true
    state.win = vim.api.nvim_open_win(b, false, cfg)
    vim.wo[state.win].winblend = 0
    vim.wo[state.win].wrap = false
  end
  vim.api.nvim_win_set_cursor(state.win, { 1, 0 })
  state.src_win, state.frame = src_win, frame
end

--- Move the float if it now covers the layer, without redrawing.
function M.place()
  if M.is_open() and vim.api.nvim_win_is_valid(state.src_win) then
    local before = state.side
    local cfg = config(state.src_win, state.frame)
    if state.side ~= before then
      vim.api.nvim_win_set_config(state.win, cfg)
    end
  end
end

--- A colour scheme change clears the highlight that names the image.
function M.refresh_hl()
  if state.slot > 0 and state.ids then
    kitty.hl(state.ids[state.slot])
  end
end

function M.close()
  if M.is_open() then
    pcall(vim.api.nvim_win_close, state.win, true)
  end
  free_all()
  state.win, state.src_win, state.side, state.frame = nil, nil, nil, nil
end

function M.win()
  return state.win
end

function M.src_win()
  return M.is_open() and state.src_win or nil
end

function M.is_open()
  return state.win ~= nil and vim.api.nvim_win_is_valid(state.win)
end

return M
