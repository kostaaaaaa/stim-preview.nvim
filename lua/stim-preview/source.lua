-- Finds the Stim circuits in a buffer: a whole .stim file, or the string
-- literals given to stim.Circuit("""...""") in Python.

local M = {}

---@class stim-preview.Circuit
---@field text string
---@field first integer 0-based line the text starts on
---@field last integer
---@field col integer byte column of the text on its first line

-- calls whose first argument is Stim text
local CALLS = { Circuit = true, append_from_stim_program_text = true }

local query

local function python(buf)
  local ok, parser = pcall(vim.treesitter.get_parser, buf, "python")
  if not ok or not parser then
    return {}
  end
  query = query
    or vim.treesitter.query.parse(
      "python",
      "(call function: (_) @name arguments: (argument_list . (string) @text))"
    )
  local out = {}
  for _, tree in ipairs(parser:parse()) do
    for _, match in query:iter_matches(tree:root(), buf, 0, -1, { all = true }) do
      local found = {}
      for id, nodes in pairs(match) do
        found[query.captures[id]] = type(nodes) == "table" and nodes[#nodes] or nodes
      end
      local name = vim.treesitter.get_node_text(found.name, buf):match("[%w_]+$")
      local node, plain = found.text, true
      for child in node:iter_children() do
        plain = plain and child:type() ~= "interpolation" -- an f-string's text isn't known here
      end
      if CALLS[name] and plain and node:child_count() >= 2 then
        local _, _, r1, c1 = node:child(0):range()
        local r2, c2 = node:child(node:child_count() - 1):range()
        local lines = vim.api.nvim_buf_get_text(buf, r1, c1, r2, c2, {})
        out[#out + 1] = { text = table.concat(lines, "\n"), first = r1, last = r2, col = c1 }
      end
    end
  end
  return out
end

local cache = {} -- buf -> { tick, circuits }

---@return stim-preview.Circuit[]
function M.circuits(buf)
  local tick = vim.api.nvim_buf_get_changedtick(buf)
  local c = cache[buf]
  if not c or c.tick ~= tick then
    c = { tick = tick }
    if vim.bo[buf].filetype == "python" then
      c.circuits = python(buf)
    else
      local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
      c.circuits = { { text = table.concat(lines, "\n"), first = 0, last = #lines - 1, col = 0 } }
    end
    cache[buf] = c
  end
  return c.circuits
end

--- The circuit at 0-based line `lnum`.
function M.at(buf, lnum)
  for _, c in ipairs(M.circuits(buf)) do
    if lnum >= c.first and lnum <= c.last then
      return c
    end
  end
end

function M.forget(buf)
  cache[buf] = nil
end

return M
