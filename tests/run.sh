#!/bin/sh
# Build the renderer, then check it against Stim and the plugin with it.
cd "$(dirname "$0")/.." || exit 1
cargo build --release --locked || exit 1
uv run -q tests/oracle.py &
oracle=$!
# the user's treesitter parsers, for the Python part
nvim --cmd "set rtp+=${XDG_DATA_HOME:-$HOME/.local/share}/nvim/site" -l tests/test_preview.lua
plugin=$?
wait $oracle && exit $plugin
