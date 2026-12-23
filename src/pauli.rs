//! Pauli strings, and how gates change them. A Pauli is x | z << 1, so I, X,
//! Z, Y are 0, 1, 2, 3.

pub const LETTERS: [&str; 4] = ["I", "X", "Z", "Y"];

pub fn from_letter(c: char) -> Option<u8> {
    match c.to_ascii_uppercase() {
        'X' => Some(1),
        'Z' => Some(2),
        'Y' => Some(3),
        _ => None,
    }
}

pub fn anticommute(a: u8, b: u8) -> bool {
    (a & b >> 1 ^ a >> 1 & b) & 1 == 1
}

/// The power of i in a·b = i^k (a ^ b).
fn phase(a: u8, b: u8) -> u8 {
    match (a, b) {
        (1, 3) | (3, 2) | (2, 1) => 1,
        (3, 1) | (2, 3) | (1, 2) => 3,
        _ => 0,
    }
}

#[derive(Clone)]
pub struct Pauli {
    pub neg: bool,
    pub ops: Vec<u8>,
}

impl Pauli {
    pub fn identity(n: usize) -> Self {
        Self { neg: false, ops: vec![0; n] }
    }

    pub fn from_terms(n: usize, terms: &[(usize, u8)]) -> Self {
        let mut p = Self::identity(n);
        p.toggle(terms);
        p
    }

    /// Multiply, ignoring the sign.
    pub fn toggle(&mut self, terms: &[(usize, u8)]) {
        for &(q, p) in terms {
            self.ops[q] ^= p;
        }
    }

    pub fn support(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        self.ops.iter().copied().enumerate().filter(|&(_, p)| p != 0)
    }

    pub fn weight(&self) -> usize {
        self.support().count()
    }

    pub fn is_identity(&self) -> bool {
        self.ops.iter().all(|&p| p == 0)
    }

    pub fn clashes(&self, terms: &[(usize, u8)]) -> bool {
        terms.iter().filter(|&&(q, p)| anticommute(self.ops[q], p)).count() % 2 == 1
    }

    pub fn anticommutes(&self, other: &Pauli) -> bool {
        self.ops.iter().zip(&other.ops).fold(false, |odd, (&a, &b)| odd ^ anticommute(a, b))
    }

    /// Conjugate by a gate on `a` and `b`, or on one qubit if they are the same.
    pub fn apply(&mut self, table: &Table, a: usize, b: usize) {
        let (x, y) = (self.ops[a], self.ops[b]);
        if x | y == 0 {
            return;
        }
        let (neg, out) = table[if a == b { x } else { x | y << 2 } as usize];
        self.neg ^= neg;
        self.ops[b] = out >> 2;
        self.ops[a] = out & 3;
    }

    /// Conjugate by the square root of a Pauli product: P -> iPQ if they
    /// anticommute (-iPQ for its inverse).
    pub fn apply_sqrt(&mut self, product: &[(usize, u8)], dag: bool) {
        if !self.clashes(product) {
            return;
        }
        let mut k = if dag { 3 } else { 1 };
        for &(q, p) in product {
            k += phase(self.ops[q], p);
            self.ops[q] ^= p;
        }
        self.neg ^= k % 4 == 2;
    }
}

/// Sign and image of each input, two bits per qubit, first qubit lowest.
pub type Table = Vec<(bool, u8)>;

/// Forward and backward tables from a gate's `Kind::Unitary` images.
pub fn tables(images: &str) -> (Table, Table) {
    let forward: Table = images
        .split(' ')
        .map(|s| {
            let ops = s[1..].chars().map(|c| from_letter(c).unwrap_or(0));
            (s.starts_with('-'), ops.enumerate().fold(0, |v, (k, p)| v | p << (2 * k)))
        })
        .collect();
    let mut backward = vec![(false, 0); forward.len()];
    for (i, &(neg, out)) in forward.iter().enumerate() {
        backward[out as usize] = (neg, i as u8);
    }
    (forward, backward)
}
