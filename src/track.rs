//! What the circuit does to its code: the check each measurement reads, the
//! logical operators, and where those are after any step.

use crate::circuit::{controlled, Circuit, Diag, Group, Inst, Severity, Target};
use crate::code::{self, Logical};
use crate::gates::Kind;
use crate::pauli::{anticommute, Pauli, LETTERS};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

/// The Pauli product a measurement reads off the data qubits.
#[derive(Clone)]
pub struct Check {
    pub ops: Pauli,
    /// Ancillas that make the outcome random; empty when it is a real check.
    pub random: Vec<usize>,
    /// The step that prepared the ancilla.
    from: usize,
}

/// The step that measures or resets part of a logical operator away.
pub struct Cut {
    pub step: usize,
    pub qubits: Vec<usize>,
}

pub struct Tracker {
    pub c: Circuit,
    /// (step, group) of each measurement.
    pub records: Vec<(usize, usize)>,
    /// The records that read each check, in order.
    readings: Vec<Vec<usize>>,
    pub ancilla: Vec<bool>,
    /// Qubits some gate acts on.
    pub used: Vec<bool>,
    pub logicals: Vec<Logical>,
    /// Data qubits, encoded qubits, distance.
    pub params: Option<(usize, usize, Option<usize>)>,
    /// The step the logical operators are followed from.
    start: usize,
    linted: bool,
}

/// An instruction, the group at fault if it is only one, and what is wrong.
type Problem = (usize, Option<usize>, Severity, String);

/// Detectors times gates: past this, checking them would stall typing.
const MAX_WORK: usize = 200_000_000;

impl Tracker {
    pub fn new(text: &str) -> Self {
        let c = Circuit::parse(text);
        let n = c.qubits.len();
        let mut t = Self {
            c,
            records: vec![],
            readings: vec![],
            ancilla: vec![false; n],
            used: vec![false; n],
            logicals: vec![],
            params: None,
            start: 0,
            linted: false,
        };
        t.classify();
        t.find_logicals();
        t
    }

    pub fn inst(&self, step: usize) -> &Inst {
        &self.c.insts[self.c.steps[step].inst]
    }

    /// Ancillas are the qubits measured again and again; in a circuit with one
    /// round, those measured first, up to where only data qubits are left.
    fn classify(&mut self) {
        let mut times = vec![0; self.ancilla.len()];
        let mut first: Option<(u64, Vec<Vec<usize>>)> = None; // a layer's measurements, by instruction
        for (s, step) in self.c.steps.iter().enumerate() {
            let inst = &self.c.insts[step.inst];
            let qubits: Vec<usize> = inst.groups.iter().flat_map(|g| g.qubits()).collect();
            if inst.acts() {
                qubits.iter().for_each(|&q| self.used[q] = true);
            }
            if inst.measures() {
                self.records.extend((0..inst.groups.len()).map(|g| (s, g)));
            }
            if matches!(inst.gate.kind, Kind::Collapse { measure: true, .. }) {
                qubits.iter().for_each(|&q| times[q] += 1);
                let (tick, layer) = first.get_or_insert((step.tick, vec![]));
                if *tick == step.tick {
                    layer.push(qubits);
                }
            }
        }
        for (q, &t) in times.iter().enumerate() {
            self.ancilla[q] = t > 1;
        }
        if !self.ancilla.contains(&true) {
            for qubits in first.map_or(vec![], |(_, l)| l) {
                let before = self.ancilla.clone();
                qubits.iter().for_each(|&q| self.ancilla[q] = true);
                if (0..self.used.len()).all(|q| self.ancilla[q] || !self.used[q]) {
                    self.ancilla = before;
                    break;
                }
            }
        }

        let mut readings: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        for (r, &(s, g)) in self.records.iter().enumerate() {
            let terms = self.inst(s).observable(g);
            if terms.len() > 1 || terms.iter().any(|&(q, _)| self.ancilla[q]) {
                readings.entry(terms).or_default().push(r);
            }
        }
        self.readings = readings.into_values().collect();
    }

    /// Carry `p` through a unitary step, or back through it. Targets can share
    /// qubits (CX 0 1 1 2), so going back undoes them last to first. Classically
    /// controlled Paulis only change signs that depend on the outcome.
    fn conjugate(&self, inst: &Inst, p: &mut Pauli, back: bool) {
        match inst.gate.kind {
            Kind::Unitary(_) => {
                let (forward, backward) = &self.c.tables[inst.table];
                if back {
                    inst.wires.iter().rev().for_each(|&(a, b)| p.apply(backward, a, b));
                } else {
                    inst.wires.iter().for_each(|&(a, b)| p.apply(forward, a, b));
                }
            }
            Kind::Spp { dag } => {
                let mut products: Vec<Vec<_>> = inst.groups.iter().map(|g| g.terms().collect()).collect();
                if back {
                    products.reverse();
                }
                products.iter().for_each(|terms| p.apply_sqrt(terms, dag != back));
            }
            _ => {}
        }
    }

    /// Follow measurement `r` back to where its ancilla was prepared.
    fn check(&self, r: usize) -> Check {
        let (s, g) = self.records[r];
        let mut p = Pauli::from_terms(self.ancilla.len(), &self.inst(s).observable(g));
        let own: Vec<usize> = p.support().map(|(q, _)| q).filter(|&q| self.ancilla[q]).collect();
        let mut random = vec![];
        let mut from = s;
        if own.is_empty() {
            return Check { ops: p, random, from };
        }
        let mut prepared = false;
        for i in (0..s).rev() {
            let inst = self.inst(i);
            if let Kind::Collapse { basis, .. } = inst.gate.kind {
                for q in inst.groups.iter().flat_map(|g| g.qubits()).filter(|&q| self.ancilla[q]) {
                    if anticommute(p.ops[q], basis) {
                        random.push(q);
                    }
                    p.ops[q] = 0;
                    if own.contains(&q) && !prepared {
                        (prepared, from) = (true, i);
                    }
                }
            } else if prepared && inst.acts() {
                break; // the previous round
            } else {
                self.conjugate(inst, &mut p, true);
            }
        }
        if !prepared {
            from = 0; // from the start, where qubits are |0>
        }
        for q in (0..p.ops.len()).filter(|&q| self.ancilla[q]) {
            if anticommute(p.ops[q], 2) {
                random.push(q);
            }
            p.ops[q] = 0;
        }
        Check { ops: p, random, from }
    }

    /// For each check, the measurement that reads it next after step `s`, or else last.
    fn round_at(&self, s: usize) -> Vec<(usize, Check)> {
        let next = |rs: &Vec<usize>| rs[rs.partition_point(|&r| self.records[r].0 < s).min(rs.len() - 1)];
        self.readings.iter().map(next).map(|r| (r, self.check(r))).collect()
    }

    /// The checks around a layer: as the next round will read them, or after
    /// the last round, as the gates since then have left them.
    pub fn checks_at(&self, layer: &Range<usize>) -> Vec<Check> {
        let mut round = self.round_at(layer.start);
        for (r, check) in &mut round {
            for step in self.records[*r].0 + 1..layer.end {
                self.conjugate(self.inst(step), &mut check.ops, false);
            }
            (0..self.ancilla.len()).filter(|&q| self.ancilla[q]).for_each(|q| check.ops.ops[q] = 0);
        }
        round.into_iter().map(|(_, c)| c).collect()
    }

    fn find_logicals(&mut self) {
        let first = self.round_at(0);
        let data: Vec<usize> = (0..self.used.len()).filter(|&q| self.used[q] && !self.ancilla[q]).collect();
        let checks: Vec<&Pauli> =
            first.iter().filter(|(_, c)| c.random.is_empty() && c.ops.weight() > 0).map(|(_, c)| &c.ops).collect();
        if checks.is_empty() || data.is_empty() {
            return;
        }
        let Some(code) = code::analyse(&checks, &data, &self.positions()) else { return };
        self.params = Some((data.len(), code.k, code.distance));
        self.logicals = code.logicals;

        // start once every ancilla is fresh, past the resets around that point
        let from = first.iter().map(|(_, c)| c.from).max().unwrap_or(0);
        let resets = |i: &Inst| matches!(i.gate.kind, Kind::Collapse { reset: true, measure: false, .. });
        let after = from + 1..self.c.steps.len();
        self.start = after.map(|s| (s, self.inst(s))).find(|(_, i)| i.acts() && !resets(i)).map_or(from, |(s, _)| s);

        // the circuit's own observable is a better pick than an equivalent string
        for id in self.observables() {
            let Ok(p) = self.trace(&self.observable(id), self.start) else { continue };
            if checks.iter().any(|c| c.anticommutes(&p)) {
                continue;
            }
            let class = |q: &Pauli| code.classes.iter().map(|c| c.anticommutes(q)).collect::<Vec<_>>();
            if let Some(l) = self.logicals.iter_mut().find(|l| class(&l.ops) == class(&p)) {
                l.ops = Pauli { neg: false, ..p };
            }
        }
    }

    /// Positions of the qubits, or a line in Stim's order when there are none.
    pub fn positions(&self) -> Vec<Option<(f64, f64)>> {
        if self.c.coords.iter().any(|p| p.is_some()) {
            return self.c.coords.clone();
        }
        let mut order: Vec<usize> = (0..self.c.qubits.len()).filter(|&q| self.used[q]).collect();
        order.sort_by_key(|&q| self.c.qubits[q]);
        let mut at = vec![None; self.c.qubits.len()];
        order.iter().enumerate().for_each(|(i, &q)| at[q] = Some((i as f64, 0.0)));
        at
    }

    /// `l` just before step `to`, or as it was when a step cut it.
    pub fn follow(&self, l: &Logical, to: usize) -> (Logical, Option<Cut>) {
        let mut l = l.clone();
        for step in self.start..to {
            let inst = self.inst(step);
            let mut p = l.ops.clone();
            let mut lost = vec![];
            match inst.gate.kind {
                Kind::Collapse { basis, measure, reset } => {
                    for q in inst.groups.iter().flat_map(|g| g.qubits()).filter(|&q| l.ops.ops[q] != 0) {
                        if anticommute(p.ops[q], basis) || !measure {
                            lost.push(q);
                        } else if self.ancilla[q] || reset {
                            p.ops[q] = 0; // now a known sign
                        }
                    }
                }
                Kind::MeasurePair(_) | Kind::MeasureProduct => {
                    let products = (0..inst.groups.len()).map(|g| inst.observable(g));
                    lost.extend(products.filter(|terms| p.clashes(terms)).flatten().map(|(q, _)| q));
                }
                _ => self.conjugate(inst, &mut p, false),
            }
            if !lost.is_empty() {
                return (l, Some(Cut { step, qubits: lost }));
            }
            l.ops = p;
        }
        (l, None)
    }

    fn observables(&self) -> Vec<u64> {
        let mut ids: Vec<u64> =
            self.c.insts.iter().filter(|i| i.is(Kind::Observable)).map(|i| i.args[0] as u64).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// The annotation steps that make up observable `id`.
    fn observable(&self, id: u64) -> Vec<usize> {
        let mine = |&s: &usize| self.inst(s).is(Kind::Observable) && self.inst(s).args[0] as u64 == id;
        (0..self.c.steps.len()).filter(mine).collect()
    }

    /// The measurements that `annotations` compare: those named an odd number of times.
    fn compared(&self, annotations: &[usize]) -> BTreeSet<usize> {
        let mut set = BTreeSet::new();
        for &s in annotations {
            for t in self.inst(s).groups.iter().flat_map(|g| &g.targets) {
                if let Target::Rec(k) = t {
                    self.c.steps[s].record.checked_sub(*k).into_iter().for_each(|r| toggle(&mut set, r));
                }
            }
        }
        set
    }

    /// The operator that `annotations` compare the value of, just before step
    /// `to`; or the step and qubit that make it random.
    fn trace(&self, annotations: &[usize], to: usize) -> Result<Pauli, (usize, usize)> {
        let mut p = Pauli::identity(self.ancilla.len());
        let mut wanted = self.compared(annotations);
        // OBSERVABLE_INCLUDE can also name Paulis
        let mut paulis: Vec<(usize, Vec<(usize, u8)>)> =
            annotations.iter().map(|&s| (s, self.inst(s).groups.iter().flat_map(|g| g.terms()).collect())).collect();
        paulis.retain(|(_, terms)| !terms.is_empty());
        let last = wanted.last().map(|&r| self.records[r].0).max(paulis.last().map(|(s, _)| *s));

        for i in (to..last.map_or(to, |s| s + 1)).rev() {
            if paulis.last().is_some_and(|(s, _)| *s == i) {
                p.toggle(&paulis.pop().unwrap().1);
            }
            let (inst, record) = (self.inst(i), self.c.steps[i].record);
            match inst.gate.kind {
                Kind::Collapse { basis, measure, reset } => {
                    for (g, group) in inst.groups.iter().enumerate().rev() {
                        let [Target::Qubit(q, _)] = group.targets[..] else { continue };
                        if anticommute(p.ops[q], basis) {
                            return Err((i, q));
                        }
                        if reset {
                            p.ops[q] = 0;
                        }
                        if measure && wanted.remove(&(record + g)) {
                            p.ops[q] ^= basis;
                        }
                    }
                }
                Kind::MeasurePair(_) | Kind::MeasureProduct => {
                    for g in (0..inst.groups.len()).rev() {
                        let terms = inst.observable(g);
                        if p.clashes(&terms) {
                            return Err((i, terms.iter().find(|&&(q, _)| p.ops[q] != 0).map_or(0, |t| t.0)));
                        }
                        if wanted.remove(&(record + g)) {
                            p.toggle(&terms);
                        }
                    }
                }
                Kind::Unitary(_) if inst.wires.len() < inst.groups.len() => {
                    for group in inst.groups.iter().rev() {
                        if let Some(r) = feedback(inst, group, record, &p) {
                            toggle(&mut wanted, r);
                        }
                        if let Some((a, b)) = group.wire() {
                            p.apply(&self.c.tables[inst.table].1, a, b);
                        }
                    }
                }
                Kind::Unitary(_) | Kind::Spp { .. } => self.conjugate(inst, &mut p, true),
                _ => continue,
            }
            if wanted.is_empty() && paulis.is_empty() && p.is_identity() {
                break;
            }
        }
        // qubits start in |0>
        let random = p.support().find(|&(_, op)| to == 0 && anticommute(op, 2));
        random.map_or(Ok(p), |(q, _)| Err((0, q)))
    }

    pub fn diagnostics(&mut self) -> &[Diag] {
        if !self.linted {
            self.linted = true;
            for (inst, group, severity, message) in self.lint() {
                let inst = &self.c.insts[inst];
                let (line, span) = (inst.line, group.map_or(inst.span, |g| inst.groups[g].span));
                if !self.c.diags.iter().any(|d| d.line == line && d.span == span) {
                    self.c.diags.push(Diag { line, span, severity, message });
                }
            }
            self.c.diags.sort_by_key(|d| (d.line, d.span));
        }
        &self.c.diags
    }

    /// Several problems in one place are listed most basic first.
    fn lint(&self) -> Vec<Problem> {
        let mut out = vec![];
        self.lint_records(&mut out);
        self.lint_layers(&mut out);
        let sound = self.lint_detectors(&mut out);
        self.lint_ancillas(&sound, &mut out);
        self.lint_commuting(&mut out);
        out
    }

    fn lint_records(&self, out: &mut Vec<Problem>) {
        for step in &self.c.steps {
            let record = step.record;
            for (g, group) in self.c.insts[step.inst].groups.iter().enumerate() {
                let far = |t: &Target| if let Target::Rec(k) = *t { (k > record).then_some(k) } else { None };
                if let Some(k) = group.targets.iter().find_map(far) {
                    let s = if record == 1 { "" } else { "s" };
                    let msg = format!("rec[-{k}] looks too far back: {record} measurement{s} so far");
                    out.push((step.inst, Some(g), Severity::Error, msg));
                }
            }
        }
    }

    fn lint_layers(&self, out: &mut Vec<Problem>) {
        if !self.c.insts.iter().any(|i| i.is(Kind::Tick)) {
            return;
        }
        let mut busy = HashSet::new();
        for step in &self.c.steps {
            let inst = &self.c.insts[step.inst];
            if inst.is(Kind::Tick) {
                busy.clear();
            } else if inst.gate.pairs && matches!(inst.gate.kind, Kind::Unitary(_)) {
                for (g, group) in inst.groups.iter().enumerate() {
                    if let Some(q) = group.qubits().find(|q| busy.contains(q)) {
                        let q = self.c.qubits[q];
                        let msg = format!("qubit {q} is already in a gate of this layer (missing TICK?)");
                        out.push((step.inst, Some(g), Severity::Warning, msg));
                    }
                    busy.extend(group.qubits());
                }
            }
        }
    }

    /// Returns the records that deterministic detectors compare.
    fn lint_detectors(&self, out: &mut Vec<Problem>) -> BTreeSet<usize> {
        let mut sound = BTreeSet::new();
        let detectors: Vec<usize> = (0..self.c.steps.len()).filter(|&s| self.inst(s).is(Kind::Detector)).collect();
        let gates: usize = self.c.steps.iter().map(|s| self.c.insts[s.inst].groups.len()).sum();
        if gates * detectors.len() > MAX_WORK {
            return sound;
        }
        let observables = self.observables().into_iter().map(|id| self.observable(id));
        for job in detectors.into_iter().map(|s| vec![s]).chain(observables) {
            match self.trace(&job, 0) {
                Ok(_) => sound.append(&mut self.compared(&job)),
                Err((at, q)) => {
                    let (by, q) = (self.inst(at), self.c.qubits[q]);
                    let msg =
                        format!("not deterministic: {} on line {} randomises qubit {q}", by.gate.name, by.line + 1);
                    out.push((self.c.steps[job[job.len() - 1]].inst, None, Severity::Warning, msg));
                }
            }
        }
        sound
    }

    fn lint_ancillas(&self, sound: &BTreeSet<usize>, out: &mut Vec<Problem>) {
        let mut records = self.readings.concat();
        records.retain(|r| !sound.contains(r));
        records.sort();
        for r in records {
            let Some(&by) = self.check(r).random.first() else { continue };
            let (s, g) = self.records[r];
            let own: Vec<usize> = self.inst(s).groups[g].qubits().collect();
            let (me, other) = (self.c.qubits[own[0]], self.c.qubits[by]);
            let why = if own.contains(&by) {
                "it is measured in the wrong basis (missing H?)".to_string()
            } else {
                format!("it is still entangled with ancilla {other} (check the gate order)")
            };
            let msg = format!("qubit {me} gives a random bit: {why}");
            out.push((self.c.steps[s].inst, Some(g), Severity::Warning, msg));
        }
    }

    fn lint_commuting(&self, out: &mut Vec<Problem>) {
        let mut round = self.round_at(0);
        round.retain(|(_, c)| c.random.is_empty());
        for (i, (r, a)) in round.iter().enumerate() {
            if let Some((other, _)) = round[..i].iter().find(|(_, b)| a.ops.anticommutes(&b.ops)) {
                let msg =
                    format!("the checks measured by {} and {} anticommute", self.measured(*other), self.measured(*r));
                let (s, g) = self.records[*r];
                out.push((self.c.steps[s].inst, Some(g), Severity::Warning, msg));
            }
        }
    }

    /// The qubits record `r` measures, as 3 or 1*2.
    pub fn measured(&self, r: usize) -> String {
        let (s, g) = self.records[r];
        let names: Vec<String> = self.inst(s).groups[g].qubits().map(|q| self.c.qubits[q].to_string()).collect();
        names.join("*")
    }

    /// As +X1*Z2.
    pub fn show(&self, p: &Pauli) -> String {
        let terms: Vec<String> =
            p.support().map(|(q, op)| format!("{}{}", LETTERS[op as usize], self.c.qubits[q])).collect();
        format!("{}{}", if p.neg { "-" } else { "+" }, terms.join("*"))
    }

    /// (instruction, group) of the gates in a layer, noise and annotations aside.
    pub fn gates(&self, layer: &Range<usize>) -> Vec<(usize, usize)> {
        let insts = self.c.steps[layer.clone()].iter().map(|s| s.inst).filter(|&i| self.c.insts[i].acts());
        insts.flat_map(|i| (0..self.c.insts[i].groups.len()).map(move |g| (i, g))).collect()
    }

    /// The layer (steps between TICKs) that shows what `line` does.
    pub fn layer(&self, line: usize) -> Option<(usize, Range<usize>)> {
        let steps = &self.c.steps;
        let near = self.c.insts.iter().enumerate().filter(|(_, i)| i.line <= line).max_by_key(|(_, i)| i.line);
        let inst = near.map_or(0, |(i, _)| i);
        let at = steps.iter().position(|s| s.inst == inst)?;
        let tick = |s: usize| self.inst(s).is(Kind::Tick);
        if !(0..steps.len()).any(tick) {
            return Some((at, at..at + 1));
        }
        let from = (0..at).rev().find(|&s| tick(s)).map_or(0, |s| s + 1);
        let to = (at..steps.len()).find(|&s| tick(s)).unwrap_or(steps.len());
        Some((at, from..to))
    }
}

fn toggle(set: &mut BTreeSet<usize>, r: usize) {
    if !set.remove(&r) {
        set.insert(r);
    }
}

/// The measurement whose outcome flips `p` by controlling a Pauli.
fn feedback(inst: &Inst, group: &Group, record: usize, p: &Pauli) -> Option<usize> {
    let (as_first, as_second) = controlled(inst.gate)?;
    let (k, q, op) = match group.targets[..] {
        [Target::Rec(k), Target::Qubit(q, _)] => (k, q, as_first?),
        [Target::Qubit(q, _), Target::Rec(k)] => (k, q, as_second?),
        _ => return None,
    };
    anticommute(p.ops[q], op).then(|| record.checked_sub(k))?
}
