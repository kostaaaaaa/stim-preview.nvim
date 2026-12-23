# /// script
# requires-python = ">=3.10"
# dependencies = ["stim"]
# ///
"""Checks stim-render against Stim: `uv run tests/oracle.py [path to stim-render]`."""

import json
import multiprocessing
import random
import subprocess
import sys
from pathlib import Path

import stim

BIN = sys.argv[1] if len(sys.argv) > 1 else Path(__file__).parent.parent / "target/release/stim-render"
failures = 0


def ask(text, **req):
    proc.stdin.write(json.dumps({"text": str(text), **req}) + "\n")
    proc.stdin.flush()
    return json.loads(proc.stdout.readline())


def expect(ok, *what):
    global failures
    if not ok:
        failures += 1
        print("FAIL", *what)


def pauli(s, n):
    p = stim.PauliString(n)
    for term in s[1:].split("*"):
        if term:
            p[int(term[1:])] = term[0]
    return p * (-1 if s[0] == "-" else 1)


def layers(circuit):
    """(line of the first gate, operations so far) after each layer, loops unrolled."""
    lines = str(circuit.flattened()).splitlines()
    for i, line in enumerate(lines):
        if line == "TICK":
            yield i - 1, stim.Circuit("\n".join(lines[:i]))


UNITARY = [n for n, g in stim.gate_data().items() if g.is_unitary and not g.name.startswith("SPP")]


def gate_action():
    """Random Clifford layers after a d=3 round: X_L and Z_L must go where Stim sends them."""
    base = stim.Circuit.generated("surface_code:rotated_memory_z", distance=3, rounds=1)
    base = base[:-1 - 5]  # without the data measurement and what follows it
    n = base.num_qubits
    data = [1, 3, 5, 8, 10, 12, 15, 17, 19]
    for name in UNITARY * 3 + ["SPP", "SPP_DAG"] * 6:
        extra = stim.Circuit()
        for gate in random.sample(UNITARY, 3) + [name]:
            extra.append("TICK")
            qs = random.sample(data, 8)
            if gate.startswith("SPP"):
                terms = "*".join(f"{random.choice('XYZ')}{q}" for q in qs[:3])
                extra += stim.Circuit(f"{gate} {terms}")
            else:
                extra.append(gate, qs)
        text = f"{base}\n{extra}\n"
        before = ask(base, line=10**6, cmd="preview")["logicals"]
        after = ask(text, line=10**6, cmd="preview")["logicals"]
        expect(len(before) == len(after) == 2, name, "logicals", before, after)
        for a, b in zip(before, after):
            want = pauli(a["ops"], n).after(extra)
            expect(pauli(b["ops"], n) == want, name, a, "->", b, "want", want, "\n", extra)


def codes():
    """After each layer the logicals commute with every detecting region, anticommute
    with each other, and the measured one is Stim's up to those regions."""
    for task, d in [("surface_code:rotated_memory_z", 3), ("surface_code:rotated_memory_x", 3),
                    ("surface_code:unrotated_memory_z", 3), ("surface_code:unrotated_memory_x", 3),
                    ("surface_code:rotated_memory_z", 5), ("repetition_code:memory", 4)]:
        one = ask(stim.Circuit.generated(task, distance=d, rounds=1), line=0, cmd="preview")
        c = stim.Circuit.generated(task, distance=d, rounds=4)
        many = ask(c, line=0, cmd="preview")
        expect(one["title"] == many["title"] and one["logicals"] == many["logicals"], task, d, "one round", one["title"], many["title"])
        flat = c.flattened()
        n = c.num_qubits
        expect(ask(c, cmd="check")["diags"] == [], task, d, "has diagnostics", ask(c, cmd="check")["diags"][:2])
        regions = flat.detecting_regions(ignore_anticommutation_errors=False)
        for tick, (line, _) in enumerate(layers(c)):
            if tick < 1:
                continue
            r = ask(flat, line=line, cmd="preview")
            ops = {l["name"]: pauli(l["ops"], n) for l in r["logicals"]}
            expect(set(ops) == {"X", "Z"}, task, d, "logicals", r["logicals"])
            expect(not ops["X"].commutes(ops["Z"]), task, d, tick, "X_L and Z_L commute")
            here = {str(k): v[tick] for k, v in regions.items() if tick in v}
            stabs = [p for k, p in here.items() if k.startswith("D")]
            for p in stabs:
                expect(all(o.commutes(p) for o in ops.values()), task, d, tick, "crosses", p)
            if "L0" in here:
                mine = ops["X" if task.endswith("x") else "Z"]
                group = stim.Tableau.from_stabilizers(
                    [p * p.sign for p in stabs] or [stim.PauliString(n)],
                    allow_redundant=True, allow_underconstrained=True)
                product = here["L0"] * mine
                rank = sum(1 for i in range(n) if any(not group.x_output(i).commutes(p) for p in stabs))
                inside = all(product.commutes(group.z_output(i)) for i in range(n)) and all(
                    product.commutes(group.x_output(i)) for i in range(rank, n))
                expect(inside, task, d, tick, "observable", here["L0"], "is not", mine)


def checks():
    """What each ancilla reads, through random Cliffords: Stim's Z propagated backwards."""
    for _ in range(200):
        n, ancillas = 8, [5, 6, 7]
        body = stim.Circuit()
        for name in random.choices(UNITARY, k=8):
            body.append(name, random.sample(range(n), 4))
        r = ask(f"R {' '.join(map(str, range(n)))}\nTICK\n{body}\nTICK\nM 5 6 7", line=0, cmd="preview")
        want = []
        for a in ancillas:
            p = stim.PauliString(n)
            p[a] = "Z"
            p = p.before(body)
            for b in ancillas:
                p[b] = "I"
            want.append(str(p)[1:])
        got = [str(pauli(c, n))[1:] for c in r["checks"]]
        expect(sorted(got) == sorted(want), "checks", got, want, "\n", body)


def syntax():
    good = ["H 0", "h 0", "H[tag] 0", "CX 0 1 2 3", "MPP X1*Z2 Z4", "MPP X1 * X2", "M !1", "CX rec[-1] 3", "CZ 3 rec[-1]",
            "CX sweep[1] 2", "DETECTOR(1 ,2) rec[-1]", "OBSERVABLE_INCLUDE(0) rec[-1]", "OBSERVABLE_INCLUDE(0) X1", "MR(0.1) 3",
            "REPEAT 3 {\n    H 0\n}", "TICK", "H", "# note", "SPP X1*Z2", "E(0.1) X1 Y2", "MPAD 0 1", "MXX 1 2", "CNOT 0 1"]
    bad = ["CX 1", "FOO 1", "H 1 x", "M rec[-1]", "H X1", "CX 0 0", "MXX 1 1", "DEPOLARIZE1 1", "}", "REPEAT 0 {\nH 0\n}", "TICK 1",
           "DETECTOR 3", "H !1", "REPEAT 2 { H 0 }", "H 0 1,2", "H 0\n}", "H 0*1", "CX 0*1", "REPEAT 2 {\nH 0", "M 0\nDETECTOR rec[-2]", "H(0.1) 0"]
    for text in good + bad:
        errors = [d["message"] for d in ask("M 0\n" + text if text in good else text, cmd="check")["diags"] if d["severity"] == 1]
        expect(bool(errors) == (text in bad), repr(text), errors)


def typing():
    """Every state of a file while it is typed, loops of any length, and junk: always an answer."""
    opts = {"cell": [10, 22], "max_w": 800, "max_h": 400, "scale": 1, "out": "/dev/null",
            "colors": {"fg": "#d8dee9", "bg": "#1e2030", "accent": "#ffd23f", "warn": "#e05050"}}
    expect("empty" in ask("TICK", line=0, opts=opts), "a picture without qubits")
    text = str(stim.Circuit.generated("surface_code:rotated_memory_x", distance=3, rounds=10**9))
    cuts = list(range(0, len(text), 7))
    junk = ["REPEAT 99999999999 {\n" * 6 + "H 0\nTICK\nM 0\n" + "}\n" * 6, "é 1", "H é", "REPEATé 2 {", "M", "MR 1\nMR 1", "DETECTOR(", "[", "QUBIT_COORDS 1",
            "QUBIT_COORDS(nan, inf) 1\nQUBIT_COORDS(0, 0) 2\nCX 1 2", "QUBIT_COORDS(0, 0) 1 2\nCX 1 2\nM 1", "H 4294967295", "H 4294967296", "MPP X1*X1 Z1",
            "TICK", "TICK\nH 0\nTICK\nTICK"]
    for t in [text[:c] for c in cuts] + junk:
        r = ask(t, line=t.count("\n"), col=3, opts=opts)
        expect("error" not in r and r["ms"] < 1000, "typing", repr(t[-40:]), r.get("error"), r.get("ms"))
        expect("empty" in r or None not in r["layer"], "typing", repr(t[-40:]), "layer", r.get("layer"))
        r = ask(t, cmd="check")
        expect("error" not in r, "typing", repr(t[-40:]), r)


def determinism():
    """Break a circuit in random places: a detector is flagged exactly when a
    noiseless sample of it isn't constant."""
    codes = [str(stim.Circuit.generated(task, distance=3, rounds=3).flattened()).splitlines()
             for task in ("surface_code:rotated_memory_z", "color_code:memory_xyz")]
    flagged = 0
    for k in range(300):
        lines = list(codes[k % 2])
        i = random.choice([i for i, l in enumerate(lines) if l.split()[0] in ("CX", "H", "C_XYZ", "MR", "MRX", "M", "R")])
        words = lines[i].split()
        j = random.randrange(1, len(words) - 1)
        if random.random() < 0.3 and words[0] == "H":
            del words[j]
        else:
            words[j], words[j + 1] = words[j + 1], words[j]
        lines[i] = " ".join(words)
        if random.random() < 0.2:  # feedback from an earlier measurement
            m = next(i for i, l in enumerate(lines) if l.startswith("MR"))
            lines.insert(m + 1, f"{random.choice(['CX', 'CY', 'CZ'])} rec[-{random.randint(1, 3)}] {random.randint(1, 5)}")
        text = "\n".join(lines)
        shots = stim.Circuit(text).compile_detector_sampler().sample(64, append_observables=True)
        marks = [i for i, l in enumerate(lines) if l.startswith(("DETECTOR", "OBSERVABLE"))]
        want = {i for i, bad in zip(marks, shots.any(axis=0)) if bad}
        got = {d["line"] for d in ask(text, cmd="check")["diags"] if d["message"].startswith("not deterministic")}
        flagged += bool(want)
        expect(got == want, "determinism", got ^ want, lines[i])
    expect(flagged > 20, "too few broken circuits to mean anything:", flagged)


def run(test):
    global proc
    random.seed(1)
    proc = subprocess.Popen([BIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    proc.stdout.readline()
    test()
    proc.stdin.close()
    print(test.__name__, "failed" if failures else "ok", flush=True)
    return failures


if __name__ == "__main__":
    tests = [syntax, typing, gate_action, checks, codes, determinism]
    with multiprocessing.Pool(maxtasksperchild=1) as pool:
        sys.exit(1 if sum(pool.map(run, tests, chunksize=1)) else 0)
