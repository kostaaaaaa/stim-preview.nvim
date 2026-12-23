# /// script
# requires-python = ">=3.10"
# dependencies = ["stim"]
# ///
"""Writes src/gates.rs from Stim's own gate data: `uv run tools/gates.py`."""

import subprocess
from pathlib import Path

import stim

ANNOTATIONS = {"DETECTOR", "OBSERVABLE_INCLUDE", "TICK", "QUBIT_COORDS", "SHIFT_COORDS", "MPAD"}
PAULI = "_XZY"  # x bit | z bit << 1, the encoding src/pauli.rs uses


def images(gate: stim.GateData) -> str:
    """What the gate turns each Pauli into, with its sign, for every input in order."""
    n = 2 if gate.is_two_qubit_gate else 1
    out = []
    for i in range(4**n):
        p = stim.PauliString("".join(PAULI[i >> (2 * q) & 3] for q in range(n)))
        out.append(str(gate.tableau(p)))
    return " ".join(out)


def kind(name: str, gate: stim.GateData) -> str:
    if name in ANNOTATIONS:
        return {"DETECTOR": "Detector", "OBSERVABLE_INCLUDE": "Observable", "TICK": "Tick",
                "QUBIT_COORDS": "Coords", "SHIFT_COORDS": "Shift", "MPAD": "Pad"}[name]
    if name in ("SPP", "SPP_DAG"):
        return f"Spp {{ dag: {str(name.endswith('DAG')).lower()} }}"
    if gate.is_unitary:
        return f'Unitary("{images(gate)}")'
    if name == "MPP":
        return "MeasureProduct"
    if name in ("MXX", "MYY", "MZZ"):
        return f"MeasurePair({PAULI.index(name[1])})"
    if name.startswith("HERALDED"):
        return "Herald"
    if gate.produces_measurements or gate.is_reset:
        basis = PAULI.index(name[-1] if name[-1] in "XY" else "Z")
        return (f"Collapse {{ basis: {basis}, measure: {str(gate.produces_measurements).lower()}, "
                f"reset: {str(gate.is_reset).lower()} }}")
    return "Noise"


rows = []
for name, gate in stim.gate_data().items():
    if name == "REPEAT":
        continue
    args = gate.num_parens_arguments_range
    for alias in gate.aliases:
        rows.append((alias, f'    Gate {{ name: "{name}", alias: "{alias}", kind: Kind::{kind(name, gate)}, '
                            f"args: ({args.start}, {args.stop - 1}), pairs: {str(gate.is_two_qubit_gate).lower()}, "
                            f"paulis: {str(gate.takes_pauli_targets).lower()} }},"))
rows.sort()

out = Path(__file__).parent.parent / "src" / "gates.rs"
out.write_text(f"""\
//! Every Stim gate. Generated from Stim {stim.__version__} by tools/gates.py; don't edit.

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {{
    /// The image of each Pauli, for inputs 0..4 (or 0..16: first qubit in the low bits).
    Unitary(&'static str),
    Spp {{ dag: bool }},
    /// Bases are encoded as in pauli.rs.
    Collapse {{ basis: u8, measure: bool, reset: bool }},
    MeasurePair(u8),
    MeasureProduct,
    Noise,
    Herald,
    Pad,
    Detector,
    Observable,
    Tick,
    Coords,
    Shift,
}}

pub struct Gate {{
    pub name: &'static str,
    pub alias: &'static str,
    pub kind: Kind,
    /// Fewest and most arguments in parentheses.
    pub args: (usize, usize),
    pub pairs: bool,
    pub paulis: bool,
}}

/// Sorted by alias.
#[rustfmt::skip]
pub static GATES: &[Gate] = &[
{chr(10).join(r for _, r in rows)}
];
""")
subprocess.run(["rustfmt", out], check=True)
