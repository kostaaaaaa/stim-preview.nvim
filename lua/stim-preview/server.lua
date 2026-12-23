-- The renderer process (stim-render, from src/): one JSON line per request and
-- per reply, one request at a time.

local M = {}

local root = vim.fs.dirname(vim.fs.dirname(vim.fs.dirname(debug.getinfo(1, "S").source:sub(2))))
local PROTOCOL = 1 -- must match src/main.rs

local job ---@type integer?
local ready = false
local partial = ""
local stderr = {}
local inflight ---@type {id: integer, cb: fun(resp: table)}?
local pending ---@type {payload: table, cb: fun(resp: table)}?
local queue = {} ---@type {payload: table, cb: fun(resp: table)}[] those with `keep`
local next_id = 0
local failed_at ---@type integer?

M.binary = nil ---@type string? the `binary` option

local function path()
  return M.binary and vim.fn.expand(M.binary) or root .. "/target/release/stim-render"
end

local function send(payload, cb, keep)
  next_id = next_id + 1
  payload.id = next_id
  inflight = { id = next_id, cb = cb, keep = keep }
  vim.fn.chansend(job, vim.json.encode(payload) .. "\n")
end

local function flush_pending()
  if not ready or inflight then
    return
  end
  local p = table.remove(queue, 1)
  if not p then
    p, pending = pending, nil
  end
  if p then
    send(p.payload, p.cb, p.keep)
  end
end

local function on_line(line)
  if line == "" then
    return
  end
  local ok, msg = pcall(vim.json.decode, line)
  if not ok or type(msg) ~= "table" then
    return
  end
  if msg.ready then
    ready = true
    if msg.protocol ~= PROTOCOL then
      vim.schedule(function()
        vim.notify(
          "stim-preview: the renderer doesn't match the plugin: rebuild it (cargo build --release)",
          vim.log.levels.WARN
        )
      end)
    end
    flush_pending()
    return
  end
  if inflight and msg.id == inflight.id then
    local cb = inflight.cb
    inflight = nil
    cb(msg)
    flush_pending()
  end
end

--- Let go of the process, and answer the requests that must have a reply.
local function drop(message)
  local lost = queue
  if inflight and inflight.keep then
    table.insert(lost, 1, inflight)
  end
  job, ready, inflight, pending, queue = nil, false, nil, nil, {}
  vim.schedule(function()
    for _, q in ipairs(lost) do
      q.cb({ error = message })
    end
  end)
end

local function start()
  if job then
    return true
  end
  -- after a crash, wait 10 s before trying again
  if failed_at and vim.uv.now() - failed_at < 10000 then
    return false
  end
  local bin = path()
  if vim.fn.executable(bin) ~= 1 then
    failed_at = vim.uv.now()
    vim.notify(
      ("stim-preview: the renderer isn't built. Run: cargo build --release --manifest-path %s/Cargo.toml"):format(root),
      vim.log.levels.ERROR
    )
    return false
  end
  ready, partial, stderr, inflight = false, "", {}, nil
  local ok, id = pcall(vim.fn.jobstart, { bin }, {
    stdin = "pipe",
    on_stdout = function(id, data)
      if id ~= job then
        return
      end
      data[1] = partial .. data[1]
      partial = data[#data]
      for i = 1, #data - 1 do
        on_line(data[i])
      end
    end,
    on_stderr = function(id, data)
      if id ~= job then
        return
      end
      for _, l in ipairs(data) do
        if l ~= "" then
          stderr[#stderr + 1] = l
          if #stderr > 40 then
            table.remove(stderr, 1)
          end
        end
      end
    end,
    on_exit = function(id, code)
      if id ~= job then
        return
      end
      drop("the renderer stopped")
      failed_at = vim.uv.now()
      local tail = table.concat(vim.list_slice(stderr, math.max(1, #stderr - 8)), "\n")
      vim.schedule(function()
        vim.notify(("stim-preview: the renderer stopped (exit %d).\n%s"):format(code, tail), vim.log.levels.ERROR)
      end)
    end,
  })
  if not ok or id <= 0 then
    failed_at = vim.uv.now()
    vim.notify("stim-preview: could not start " .. bin, vim.log.levels.ERROR)
    return false
  end
  job = id
  return true
end

--- `cb` gets the reply, or { error = ... }. A newer request replaces one that is
--- still waiting, whose `cb` then never runs, unless it has `keep`.
function M.request(payload, cb, keep)
  if not start() then
    return
  end
  if keep then
    queue[#queue + 1] = { payload = payload, cb = cb, keep = true }
    flush_pending()
  elseif inflight or not ready then
    pending = { payload = payload, cb = cb }
  else
    send(payload, cb)
  end
end

function M.stop()
  if job then
    pcall(vim.fn.jobstop, job)
  end
  drop("the renderer was stopped")
  failed_at = nil
end

function M.status()
  return {
    running = job ~= nil,
    ready = ready,
    binary = path(),
    stderr = stderr,
  }
end

return M
