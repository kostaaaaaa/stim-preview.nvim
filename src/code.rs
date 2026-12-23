//! The code a set of checks defines: how many qubits it encodes, and the
//! shortest strings that act as its logical operators.

use crate::pauli::{anticommute, Pauli};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

#[derive(Clone)]
pub struct Logical {
    /// "X" or "Z"; "1" and "2" in a code that mixes them.
    pub name: &'static str,
    pub ops: Pauli,
}

pub struct Code {
    pub k: usize,
    pub distance: Option<usize>,
    pub logicals: Vec<Logical>,
    /// Two operators that tell the logical classes apart, when k = 1.
    pub classes: Vec<Pauli>,
}

type Bits = Vec<u64>;

fn get(v: &Bits, i: usize) -> bool {
    v[i / 64] >> (i % 64) & 1 == 1
}

fn flip(v: &mut Bits, i: usize) {
    v[i / 64] ^= 1 << (i % 64);
}

fn add(v: &mut Bits, w: &Bits) {
    v.iter_mut().zip(w).for_each(|(a, b)| *a ^= b);
}

/// Gauss-Jordan elimination: independent rows, each with its pivot column.
fn reduce(rows: Vec<Bits>, width: usize) -> Vec<(usize, Bits)> {
    let mut out: Vec<(usize, Bits)> = vec![];
    for mut v in rows {
        remainder(&mut v, &out);
        if let Some(p) = (0..width).find(|&i| get(&v, i)) {
            out.iter_mut().filter(|(_, r)| get(r, p)).for_each(|(_, r)| add(r, &v));
            out.push((p, v));
        }
    }
    out
}

fn remainder(v: &mut Bits, rows: &[(usize, Bits)]) {
    for (p, r) in rows {
        if get(v, *p) {
            add(v, r);
        }
    }
}

/// None if the checks don't commute. `at` has the qubits' positions, used to
/// choose the straightest, topmost, leftmost of equally short strings.
pub fn analyse(checks: &[&Pauli], data: &[usize], at: &[Option<(f64, f64)>]) -> Option<Code> {
    if checks.iter().enumerate().any(|(i, a)| checks[..i].iter().any(|b| a.anticommutes(b))) {
        return None;
    }
    // x bits, then z bits; `dual` swaps them, so its kernel commutes with the checks
    let n = data.len();
    let bits = |x: usize, z: usize| {
        let bits = |c: &&Pauli| {
            let mut v = vec![0; (2 * n).div_ceil(64)];
            for (j, &q) in data.iter().enumerate() {
                (c.ops[q] & 1 != 0).then(|| flip(&mut v, j + x));
                (c.ops[q] & 2 != 0).then(|| flip(&mut v, j + z));
            }
            v
        };
        checks.iter().map(bits).collect::<Vec<_>>()
    };
    let mut span = reduce(bits(0, n), 2 * n);
    let k = n - span.len();
    if k != 1 {
        return Some(Code { k, distance: None, logicals: vec![], classes: vec![] });
    }

    let dual = reduce(bits(n, 0), 2 * n);
    let mut classes = vec![];
    for free in (0..2 * n).filter(|f| dual.iter().all(|(p, _)| p != f)) {
        let mut v = vec![0; (2 * n).div_ceil(64)];
        flip(&mut v, free);
        dual.iter().filter(|(_, r)| get(r, free)).for_each(|(p, _)| flip(&mut v, *p));
        let mut rest = v.clone();
        remainder(&mut rest, &span);
        if let Some(p) = (0..2 * n).find(|&i| get(&rest, i)) {
            span.push((p, rest));
            let mut op = Pauli::identity(at.len());
            for (j, &q) in data.iter().enumerate() {
                op.ops[q] = get(&v, j) as u8 | (get(&v, n + j) as u8) << 1;
            }
            classes.push(op);
        }
    }

    let mut found = shortest(checks, data, at, &classes);
    found.sort_by_key(|p| (p.weight(), p.ops.contains(&2)));
    found.truncate(2);
    let kind = |p: &Pauli| match (p.ops.contains(&1), p.ops.contains(&2), p.ops.contains(&3)) {
        (true, false, false) => Some("X"),
        (false, true, false) => Some("Z"),
        _ => None,
    };
    let pure = found.len() == 2 && found.iter().all(|p| kind(p).is_some()) && kind(&found[0]) != kind(&found[1]);
    // only then is some shortest logical operator all X or all Z
    let css = checks.iter().all(|c| kind(c).is_some());
    let distance = (pure && css).then(|| found[0].weight());
    let mut logicals: Vec<Logical> = found
        .into_iter()
        .zip(["1", "2"])
        .map(|(ops, nth)| Logical { name: if pure { kind(&ops).unwrap() } else { nth }, ops })
        .collect();
    logicals.sort_by_key(|l| l.name);
    Some(Code { k, distance, logicals, classes })
}

/// The shortest operator of each logical class. An X or Z on one qubit flips
/// at most two checks of a surface code, so it is an edge between them (or to
/// the boundary), and a logical operator is a closed walk.
fn shortest(checks: &[&Pauli], data: &[usize], at: &[Option<(f64, f64)>], classes: &[Pauli]) -> Vec<Pauli> {
    let boundary = checks.len();
    let mut edges: Vec<Vec<(usize, usize, u8, u8)>> = vec![vec![]; checks.len() + 1]; // (to, qubit, Pauli, class)
    for &q in data {
        for op in [1, 2] {
            let hit: Vec<usize> = (0..checks.len()).filter(|&c| anticommute(checks[c].ops[q], op)).collect();
            let class = classes.iter().enumerate().fold(0, |v, (i, c)| v | (anticommute(c.ops[q], op) as u8) << i);
            let (a, b) = match hit[..] {
                [] => (boundary, boundary),
                [a] => (a, boundary),
                [a, b] => (a, b),
                _ => return vec![],
            };
            edges[a].push((b, q, op, class));
            if a != b {
                edges[b].push((a, q, op, class));
            }
        }
    }
    let point = |q: usize| at[q].unwrap_or((0.0, 0.0));
    let left = data.iter().map(|&q| point(q).0).fold(f64::INFINITY, f64::min);
    let top = data.iter().map(|&q| point(q).1).fold(f64::INFINITY, f64::min);

    let mut best: HashMap<u8, (u64, Pauli)> = HashMap::new();
    for start in (0..=boundary).rev() {
        if start != boundary && best.len() >= 2 {
            break; // a patch: strings run from boundary to boundary
        }
        type State = (usize, u8, usize); // node, class, last qubit
        let origin: State = (start, 0, usize::MAX);
        let mut seen: HashMap<State, (u64, State, u8)> = HashMap::from([(origin, (0, origin, 0))]);
        let mut heap = BinaryHeap::from([Reverse((0u64, origin))]);
        while let Some(Reverse((cost, state))) = heap.pop() {
            let (node, class, last) = state;
            if seen[&state].0 < cost {
                continue;
            }
            if node == start && class != 0 {
                if best.get(&class).is_none_or(|b| cost < b.0) {
                    let mut p = Pauli::identity(at.len());
                    let mut s = state;
                    while s != origin {
                        let (_, prev, op) = seen[&s];
                        p.ops[s.2] ^= op;
                        s = prev;
                    }
                    best.insert(class, (cost, p));
                }
                continue;
            }
            for &(to, q, op, c) in &edges[node] {
                let ((x, y), far) = (point(q), if last == usize::MAX { q } else { last });
                let bend = (x - point(far).0).hypot(y - point(far).1);
                let step = 1e10 + bend * 1e6 + (x - left + y - top) * 10.0;
                let (next, cost) = ((to, class ^ c, q), cost + step as u64);
                if seen.get(&next).is_none_or(|s| cost < s.0) {
                    seen.insert(next, (cost, state, op));
                    heap.push(Reverse((cost, next)));
                }
            }
        }
    }
    best.into_values().map(|(_, p)| p).collect()
}
