# stim-preview.nvim

A live picture of the [Stim](https://github.com/quantumlib/Stim) circuit you are writing, in a
float beside the code. Built like quantikz-preview.nvim: a small Rust process follows and draws
the circuit, and kitty shows the frames. Python and Stim aren't needed to use it.

- **The layer under the cursor.** The gates between two `TICK`s, drawn on the lattice with
  Stim's qubit numbers. The target under the cursor is ringed, so in `CX 2 3 16 17 11 12` you see
  which pair you are on. On a `DETECTOR`, `rec[-7]` rings the qubit it refers to and names it.
- **The checks.** Each plaquette is what an ancilla really measures, worked out by following its
  measurement back through your gates. A wrong target changes the picture.
- **X_L and Z_L.** The two small lattices show both logical operators just after this layer:
  spreading onto ancillas in the middle of a round, swapped by a transversal H, or cut by a
  measurement. Both are found from the checks, not only the one the circuit measures.
- **The code.** The title has [[n, k, d]], and changes as you add checks.
- **Problems**, as diagnostics: typos, targets without a partner, `rec[-k]` too far back, a qubit
  in two gates of one layer, an ancilla left entangled with another or measured in the wrong
  basis, and detectors or observables that aren't deterministic, with the line that randomises
  them.

It works in `.stim` files and in Python, inside `stim.Circuit("""...""")`.

## Install

Needs Neovim (tested on 0.13), [cargo](https://rustup.rs), and kitty or Ghostty; Python buffers also
need the `python` treesitter parser. With lazy.nvim, which builds the renderer on install and update:

```lua
return {
  "kostaaaaaa/stim-preview.nvim",
  ft = { "stim", "python" },
  opts = {},
}
```

Without lazy.nvim, run `cargo build --release` in the plugin's folder.

Options, with their defaults:

```lua
opts = {
  binary = nil,        -- a stim-render to use instead of the plugin's own
  scale = 1.0,         -- 1.0 makes qubit numbers a little smaller than your text
  max_width = 0.5,     -- of the window, at most
  max_height = 0.5,
  debounce = 25,       -- ms after a keystroke before redrawing
  lint_debounce = 150, -- ms after a keystroke before re-checking
  preview = true,
  diagnostics = true,
}
```

Commands: `:Stim preview [on|off]`, `:Stim diagnostics [on|off]`, `:Stim status`, `:Stim restart`.

## Limits

- **Circuits built by Python code** (`circuit.append(...)`, `stim.Circuit.generated(...)`,
  f-strings) aren't seen: that would mean running your file. Write them out with
  `circuit.to_file("x.stim")` and open that.
- **X_L and Z_L** are shown for codes with one logical qubit where an X or Z error flips at most
  two checks: surface codes and repetition codes, not colour codes. They are followed as fixed
  strings, so when a patch changes shape, a string that could have been moved out of the way is
  reported as cut.
- **[[n, k, d]]** describes the checks of the first round. d is the code's distance, not the
  circuit's: hook errors don't count.
- In a `REPEAT` block, the first pass is shown.
- Without `TICK`s, only the instruction under the cursor is drawn; without `QUBIT_COORDS`, the
  qubits are drawn in a line.

## How it works

`src/circuit.rs` reads the text, `track.rs` moves Paulis through the gates, `code.rs` finds the
logical operators, `draw.rs` draws. `src/gates.rs` is generated from Stim's own gate data
(`uv run tools/gates.py`).

`tests/run.sh` builds and tests everything. `tests/oracle.py` compares the renderer with Stim:
every gate's action, the checks, the logicals after every layer of Stim's own codes, which lines
parse, and which detectors are deterministic in randomly broken circuits.
