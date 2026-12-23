-- lazy.nvim runs this when it installs or updates the plugin.
local root = vim.fn.fnamemodify(debug.getinfo(1, "S").source:sub(2), ":p:h")
local done = vim.system({ "cargo", "build", "--release", "--locked" }, { cwd = root }):wait()
if done.code ~= 0 then
  error("stim-preview: cargo build failed:\n" .. done.stderr, 0)
end
