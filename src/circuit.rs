//! Reading Stim text. A line that doesn't parse is reported and left out, so
//! the rest of the circuit still previews while you type.

use crate::gates::{Gate, Kind, GATES};
use crate::pauli::{self, Table};
use std::collections::HashMap;

/// Numbered as in vim.diagnostic.severity.
#[derive(Clone, Copy)]
pub enum Severity {
    Error = 1,
    Warning = 2,
}

/// Byte columns.
pub type Span = (usize, usize);

pub struct Diag {
    pub line: usize,
    pub span: Span,
    pub severity: Severity,
    pub message: String,
}

#[derive(Clone, Copy)]
pub enum Target {
    /// An index into `Circuit::qubits`, and its Pauli in a product (else 0).
    Qubit(usize, u8),
    /// rec[-k]
    Rec(usize),
    /// A sweep bit or an MPAD constant.
    Classical,
}

/// What a gate acts on at a time: a qubit, a pair or a Pauli product.
pub struct Group {
    pub targets: Vec<Target>,
    pub span: Span,
}

impl Group {
    pub fn terms(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        self.targets.iter().filter_map(|t| if let Target::Qubit(q, p) = *t { Some((q, p)) } else { None })
    }

    pub fn qubits(&self) -> impl Iterator<Item = usize> + '_ {
        self.terms().map(|(q, _)| q)
    }

    /// The ends of a gate, the same one twice if it has one. None if a
    /// classical bit controls it.
    pub fn wire(&self) -> Option<(usize, usize)> {
        match self.targets[..] {
            [Target::Qubit(a, _)] => Some((a, a)),
            [Target::Qubit(a, _), Target::Qubit(b, _)] => Some((a, b)),
            _ => None,
        }
    }
}

pub struct Inst {
    pub line: usize,
    pub gate: &'static Gate,
    pub args: Vec<f64>,
    pub groups: Vec<Group>,
    /// `Group::wire` of a unitary gate's groups, where there is one.
    pub wires: Vec<(usize, usize)>,
    pub span: Span,
    /// Index into `Circuit::tables`.
    pub table: usize,
}

impl Inst {
    pub fn is(&self, kind: Kind) -> bool {
        self.gate.kind == kind
    }

    /// Whether it does something to qubits, noise aside.
    pub fn acts(&self) -> bool {
        use Kind::*;
        matches!(self.gate.kind, Unitary(_) | Spp { .. } | Collapse { .. } | MeasurePair(_) | MeasureProduct)
    }

    pub fn measures(&self) -> bool {
        use Kind::*;
        matches!(self.gate.kind, Collapse { measure: true, .. } | MeasurePair(_) | MeasureProduct | Herald | Pad)
    }

    /// The Pauli product that a measurement or reset of group `g` fixes.
    pub fn observable(&self, g: usize) -> Vec<(usize, u8)> {
        let group = &self.groups[g];
        match self.gate.kind {
            Kind::Collapse { basis, .. } | Kind::MeasurePair(basis) => group.qubits().map(|q| (q, basis)).collect(),
            Kind::MeasureProduct => group.terms().collect(),
            _ => vec![],
        }
    }
}

enum Node {
    Inst(usize),
    Repeat { count: u64, body: Vec<Node> },
}

/// One instruction as it runs, with loops unrolled.
#[derive(Clone, Copy)]
pub struct Step {
    pub inst: usize,
    /// Measurements made before it.
    pub record: usize,
    /// TICKs before it, counting every pass of a loop.
    pub tick: u64,
}

#[derive(Default)]
pub struct Circuit {
    pub insts: Vec<Inst>,
    pub steps: Vec<Step>,
    pub diags: Vec<Diag>,
    /// Stim's index of each qubit.
    pub qubits: Vec<u32>,
    pub coords: Vec<Option<(f64, f64)>>,
    /// Forward and backward action of the unitary gates used.
    pub tables: Vec<(Table, Table)>,
}

const MAX_STEPS: usize = 200_000;

impl Circuit {
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        let mut ids = HashMap::new();
        // open blocks: count, line, span, body
        let mut stack: Vec<(u64, usize, Span, Vec<Node>)> = vec![(1, 0, (0, 0), vec![])];
        for (line, raw) in text.lines().enumerate() {
            let code = raw.split('#').next().unwrap_or("");
            let trimmed = code.trim();
            if trimmed.is_empty() {
                continue;
            }
            let start = code.len() - code.trim_start().len();
            let span = (start, start + trimmed.len());
            let parsed = if trimmed == "}" {
                match stack.pop() {
                    Some((count, .., body)) if !stack.is_empty() => {
                        stack.last_mut().unwrap().3.push(Node::Repeat { count, body });
                        Ok(())
                    }
                    root => {
                        stack.extend(root);
                        Err((span, "this } closes nothing".to_string()))
                    }
                }
            } else if trimmed.get(..6).is_some_and(|word| word.eq_ignore_ascii_case("REPEAT")) {
                repeat_count(&trimmed[6..]).map(|n| stack.push((n, line, span, vec![]))).map_err(|e| (span, e))
            } else {
                c.instruction(line, code, span, &mut ids).map(|inst| {
                    stack.last_mut().unwrap().3.push(Node::Inst(c.insts.len()));
                    c.insts.push(inst);
                })
            };
            if let Err((span, message)) = parsed {
                c.diags.push(Diag { line, span, severity: Severity::Error, message });
            }
        }
        while stack.len() > 1 {
            let (count, line, span, body) = stack.pop().unwrap();
            let message = "this block is never closed: } is missing".to_string();
            c.diags.push(Diag { line, span, severity: Severity::Error, message });
            stack.last_mut().unwrap().3.push(Node::Repeat { count, body });
        }
        let mut index = HashMap::new();
        for inst in &mut c.insts {
            if let Kind::Unitary(images) = inst.gate.kind {
                inst.wires = inst.groups.iter().filter_map(|g| g.wire()).collect();
                inst.table = *index.entry(images).or_insert_with(|| {
                    c.tables.push(pauli::tables(images));
                    c.tables.len() - 1
                });
            }
        }
        let body = stack.pop().unwrap().3;
        let lookback = c.insts.iter().flat_map(|i| &i.groups).flat_map(|g| &g.targets);
        let lookback = lookback.filter_map(|t| if let Target::Rec(k) = t { Some(*k) } else { None }).max().unwrap_or(0);
        let mut now = Step { inst: 0, record: 0, tick: 0 };
        c.unroll(&body, lookback, &mut now);
        c.place();
        c
    }

    /// Loops run only as often as it takes for every rec[-k] to land where it
    /// would in the full loop.
    fn unroll(&mut self, body: &[Node], lookback: usize, now: &mut Step) {
        for node in body {
            if self.steps.len() >= MAX_STEPS {
                return;
            }
            match node {
                Node::Inst(i) => {
                    self.steps.push(Step { inst: *i, ..*now });
                    let inst = &self.insts[*i];
                    if inst.measures() {
                        now.record += inst.groups.len();
                    }
                    now.tick += inst.is(Kind::Tick) as u64;
                }
                Node::Repeat { count, body } => {
                    let before = *now;
                    self.unroll(body, lookback, now);
                    let (records, ticks) = (now.record - before.record, now.tick - before.tick);
                    let need = 3 + lookback.checked_div(records).unwrap_or(0) as u64;
                    // one-qubit Cliffords repeat with a period that divides 12
                    let passes = if *count <= need { *count } else { need + (count - need) % 12 };
                    for _ in 1..passes {
                        self.unroll(body, lookback, now);
                    }
                    now.tick = before.tick + ticks * count;
                }
            }
        }
    }

    fn place(&mut self) {
        self.coords = vec![None; self.qubits.len()];
        let mut shift = (0.0, 0.0);
        let at = |a: &[f64], i: usize| a.get(i).copied().unwrap_or(0.0);
        for step in &self.steps {
            let inst = &self.insts[step.inst];
            if inst.is(Kind::Shift) {
                shift = (shift.0 + at(&inst.args, 0), shift.1 + at(&inst.args, 1));
            } else if inst.is(Kind::Coords) && !inst.args.is_empty() {
                for q in inst.groups.iter().flat_map(|g| g.qubits()) {
                    self.coords[q] = Some((shift.0 + at(&inst.args, 0), shift.1 + at(&inst.args, 1)));
                }
            }
        }
    }

    fn instruction(
        &mut self,
        line: usize,
        code: &str,
        span: Span,
        ids: &mut HashMap<u32, usize>,
    ) -> Result<Inst, (Span, String)> {
        let s = &code[..span.1];
        let name_end =
            s[span.0..].find(|c: char| !c.is_ascii_alphanumeric() && c != '_').map_or(s.len(), |i| span.0 + i);
        let name = (span.0, name_end);
        let word = s[name.0..name.1].to_ascii_uppercase();
        let gate = match GATES.binary_search_by(|g| g.alias.cmp(&word)) {
            Ok(i) => &GATES[i],
            Err(_) => return Err((name, unknown(&word))),
        };

        let mut at = name.1;
        if s[at..].starts_with('[') {
            at += s[at..].find(']').ok_or((span, "this tag is never closed: ] is missing".to_string()))? + 1;
        }
        let mut args = vec![];
        if s[at..].starts_with('(') {
            let end = at + s[at..].find(')').ok_or((span, "missing )".to_string()))?;
            for a in s[at + 1..end].split(',').map(str::trim).filter(|a| !a.is_empty()) {
                args.push(a.parse().map_err(|_| ((at, end + 1), format!("{a} isn't a number")))?);
            }
            at = end + 1;
        }
        let (lo, hi) = gate.args;
        if args.len() < lo || args.len() > hi {
            let want = if lo == hi { lo.to_string() } else { format!("{lo} to {hi}") };
            let s = if lo == 1 && hi == 1 { "" } else { "s" };
            return Err(((name.0, at), format!("{} takes {want} argument{s} in ( ), not {}", gate.name, args.len())));
        }

        let mut groups: Vec<Group> = vec![];
        let mut joined = false; // by a * at the end of the last token
        for tok in tokens(s, at) {
            let text = &s[tok.0..tok.1];
            if text.contains('*') && !gate.paulis {
                return Err((tok, format!("{} can't act on {text}", gate.name)));
            }
            let mut targets = vec![];
            for part in text.split('*').filter(|p| !p.is_empty()) {
                targets.push(self.target(gate, part, ids).map_err(|e| (tok, e))?);
            }
            let glued = joined || text.starts_with('*');
            joined = text.ends_with('*');
            let partner = gate.pairs && groups.last().is_some_and(|g| g.targets.len() == 1);
            match groups.last_mut() {
                Some(g) if glued || partner => {
                    g.targets.extend(targets);
                    g.span.1 = tok.1;
                }
                _ => groups.push(Group { targets, span: tok }),
            }
        }
        if gate.pairs {
            for g in &groups {
                match g.targets[..] {
                    [_] => return Err((g.span, format!("{} acts on pairs: this target has no partner", gate.name))),
                    [Target::Qubit(a, _), Target::Qubit(b, _)] if a == b => {
                        return Err((g.span, format!("{} can't act on one qubit twice", gate.name)));
                    }
                    _ => {}
                }
            }
        }
        if gate.kind == Kind::Tick && !groups.is_empty() {
            return Err((span, "TICK takes no targets".into()));
        }
        Ok(Inst { line, gate, args, groups, wires: vec![], span, table: 0 })
    }

    fn target(&mut self, gate: &Gate, text: &str, ids: &mut HashMap<u32, usize>) -> Result<Target, String> {
        let bad = || format!("{} can't act on {text}", gate.name);
        let records = matches!(gate.kind, Kind::Detector | Kind::Observable) || controlled(gate).is_some();
        if let Some(k) = text.strip_prefix("rec[-").and_then(|t| t.strip_suffix(']')) {
            return match k.parse() {
                Ok(k) if k > 0 && records => Ok(Target::Rec(k)),
                _ => Err(bad()),
            };
        }
        if text.starts_with("sweep[") && text.ends_with(']') && controlled(gate).is_some() {
            return Ok(Target::Classical);
        }
        let body = match text.strip_prefix('!') {
            Some(t) if inverts(gate) => t,
            Some(_) => return Err(bad()),
            None => text,
        };
        let (pauli, digits) = match body.chars().next().and_then(pauli::from_letter) {
            Some(p) if gate.paulis => (p, &body[1..]),
            None if !gate.paulis && !matches!(gate.kind, Kind::Detector | Kind::Shift) => (0, body),
            _ => return Err(bad()),
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        let id: u32 = digits.parse().map_err(|_| bad())?;
        if gate.kind == Kind::Pad {
            return Ok(Target::Classical);
        }
        let next = self.qubits.len();
        let q = *ids.entry(id).or_insert(next);
        if q == next {
            self.qubits.push(id);
        }
        Ok(Target::Qubit(q, pauli))
    }
}

fn inverts(gate: &Gate) -> bool {
    use Kind::*;
    matches!(gate.kind, Collapse { measure: true, .. } | MeasurePair(_) | MeasureProduct | Spp { .. })
}

/// The Pauli a classical bit applies when it stands in for the first, and for
/// the second, qubit of this gate.
pub fn controlled(gate: &Gate) -> Option<(Option<u8>, Option<u8>)> {
    match gate.name {
        "CX" => Some((Some(1), None)),
        "CY" => Some((Some(3), None)),
        "CZ" => Some((Some(2), Some(2))),
        "XCZ" => Some((None, Some(1))),
        "YCZ" => Some((None, Some(3))),
        _ => None,
    }
}

fn tokens(s: &str, from: usize) -> Vec<Span> {
    let mut out = vec![];
    let mut start = None;
    for (i, c) in s[from..].char_indices().chain([(s.len() - from, ' ')]) {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(from + i),
            (true, Some(a)) => {
                out.push((a, from + i));
                start = None;
            }
            _ => {}
        }
    }
    out
}

fn repeat_count(rest: &str) -> Result<u64, String> {
    let rest = rest.trim();
    // REPEAT[tag] 5 {
    let rest = if rest.starts_with('[') { rest.split_once(']').map_or("", |(_, r)| r) } else { rest };
    let Some(count) = rest.strip_suffix('{') else {
        return Err("a loop starts with REPEAT <count> { and ends with } on its own line".into());
    };
    match count.trim().parse() {
        Ok(0) | Err(_) => Err(format!("REPEAT needs a positive count, not {:?}", count.trim())),
        Ok(n) => Ok(n),
    }
}

fn unknown(word: &str) -> String {
    let near =
        GATES.iter().map(|g| (edit_distance(word, g.alias), g.alias)).min().filter(|&(d, a)| d <= 2 && d < a.len());
    match near {
        Some((_, a)) => format!("unknown instruction {word}; did you mean {a}?"),
        None => format!("unknown instruction {word}"),
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.bytes().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.bytes().enumerate() {
            let sub = diag + (ca != cb) as usize;
            diag = row[j + 1];
            row[j + 1] = sub.min(diag + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
