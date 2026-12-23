//! The picture: a layer's gates on the lattice, and beside it the logical
//! operators. Lengths are in lattice units: data qubits are one apart.

use crate::circuit::Target;
use crate::code::Logical;
use crate::pauli::{Pauli, LETTERS};
use crate::track::{Check, Cut, Tracker};
use std::collections::HashMap;
use std::f64::consts::SQRT_2;
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};

type Pt = (f64, f64);
type Rgb = [f64; 3];

/// By Pauli (mixed, X, Z, Y). X red, Z blue and Y green, as in Stim's diagrams.
const SOFT: [Rgb; 4] = [[0.62, 0.62, 0.62], [0.910, 0.475, 0.361], [0.525, 0.710, 0.961], [0.38, 0.76, 0.62]];
const DEEP: [Rgb; 4] = [[0.4, 0.4, 0.4], [0.702, 0.188, 0.110], [0.114, 0.310, 0.620], [0.118, 0.541, 0.431]];

const QUBIT: f64 = 0.19;
/// Size of the logical operators' lattices, relative to the main one.
const SMALL: f64 = 0.44;
const LABEL: f64 = 0.36;

#[derive(Clone, PartialEq)]
pub struct Opts {
    pub fg: Rgb,
    pub bg: Rgb,
    pub accent: Rgb,
    pub warn: Rgb,
    /// Pixels per lattice unit, if that fits in `max`.
    pub unit: f64,
    pub max: Pt,
    pub cell: Pt,
}

impl Opts {
    fn dark(&self) -> bool {
        self.bg.iter().sum::<f64>() < 1.5
    }

    fn tint(&self, c: Rgb, strength: f64) -> Rgb {
        [0, 1, 2].map(|i| c[i] * strength + self.bg[i] * (1.0 - strength))
    }

    fn plaquette(&self, pauli: u8, on_dark: f64, on_light: f64) -> Rgb {
        self.tint(SOFT[pauli as usize], if self.dark() { on_dark } else { on_light })
    }

    fn pauli(&self, pauli: u8, faded: bool) -> Rgb {
        let c = if self.dark() { SOFT } else { DEEP }[pauli as usize];
        if faded {
            self.tint(c, 0.45)
        } else {
            c
        }
    }
}

pub struct View {
    pub checks: Vec<Check>,
    /// (instruction, group) of each gate in the layer.
    pub gates: Vec<(usize, usize)>,
    /// Qubits to ring.
    pub focus: Vec<usize>,
    pub logicals: Vec<(Logical, Option<Cut>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Mark {
    Idle,
    Tagged,
    Control,
    Target,
}

/// Small drawings that repeat within a frame and from one frame to the next.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Sprite {
    Qubit { number: u32, ancilla: bool, mark: Mark },
    Unused,
    Tag(&'static str),
    SmallData,
    SmallPauli { pauli: u8, faded: bool },
}

#[derive(Default)]
pub struct Cache {
    faces: HashMap<&'static str, ttf_parser::Face<'static>>,
    sprites: HashMap<Sprite, Pixmap>,
    /// The scale and options the sprites were drawn for.
    made_for: Option<(f64, Opts)>,
}

/// The picture and its size in terminal cells. None if there is nothing to show.
pub fn draw(t: &Tracker, v: &View, opts: &Opts, cache: &mut Cache) -> Option<(Pixmap, (u32, u32))> {
    let at = layout(t);
    let shown: Vec<Pt> = at.iter().flatten().copied().collect();
    if shown.is_empty() {
        return None;
    }
    let mid = center(&shown);
    let plaquettes: Vec<(Shape, u8)> = v.checks.iter().filter_map(|c| plaquette(&c.ops, &at, mid)).collect();

    // there is always room for a tag on the right, so the size doesn't depend on the layer
    let around = shown.iter().flat_map(|&(x, y)| [(x - 0.3, y - 0.3), (x + 0.54, y + 0.3)]);
    let corners: Vec<Pt> = around.chain(plaquettes.iter().flat_map(|(s, _)| s.extent())).collect();
    let least = |f: fn(&Pt) -> f64| corners.iter().map(f).fold(f64::INFINITY, f64::min);
    let (x0, y0, x1, y1) = (least(|p| p.0), least(|p| p.1), -least(|p| -p.0), -least(|p| -p.1));
    let (w, h) = (x1 - x0, y1 - y0);

    // logical operators go right of the lattice, or below a flat one
    let n = v.logicals.len() as f64;
    let below = w > 1.8 * h;
    let small = (SMALL * w, SMALL * h + LABEL);
    let (across, down) = (n * small.0 + (n - 1.0) * 0.4, n * small.1 + (n - 1.0) * 0.15);
    let total = match (v.logicals.is_empty(), below) {
        (true, _) => (w, h),
        (false, true) => (w.max(across), h + 0.15 + small.1),
        (false, false) => (w + 0.4 + small.0, h.max(down)),
    };

    let u = opts.unit.min(opts.max.0 / total.0).min(opts.max.1 / total.1);
    // whole terminal cells, so kitty doesn't stretch the picture
    let cells = |len: f64, cell: f64| (len * u / cell - 0.01).ceil().max(1.0);
    let (cols, rows) = (cells(total.0, opts.cell.0), cells(total.1, opts.cell.1));
    let (pw, ph) = ((cols * opts.cell.0).floor(), (rows * opts.cell.1).floor());
    let pixels = Pixmap::new(pw as u32, ph as u32)?;
    let corner = ((pw - total.0 * u) / 2.0, (ph - total.1 * u) / 2.0);

    let made_for = Some((u, opts.clone()));
    if cache.made_for != made_for || cache.sprites.len() > 5000 {
        cache.sprites.clear();
        cache.made_for = made_for;
    }
    let mut pen = Pen { pixels, scale: u, origin: (0.0, 0.0), opts, cache };
    let (x, y) = if below { ((total.0 - w) / 2.0, 0.0) } else { (0.0, (total.1 - h) / 2.0) };
    pen.origin = (corner.0 + (x - x0) * u, corner.1 + (y - y0) * u);
    pen.lattice(t, v, &at, &plaquettes);

    for (i, (l, cut)) in v.logicals.iter().enumerate() {
        let i = i as f64;
        let (x, y) = if below {
            ((total.0 - across) / 2.0 + i * (small.0 + 0.4), h + 0.15)
        } else {
            (w + 0.4, (total.1 - down) / 2.0 + i * (small.1 + 0.15))
        };
        (pen.scale, pen.origin) = (u, (corner.0 + x * u, corner.1 + y * u));
        pen.name(l, cut.is_some(), (small.0 / 2.0, LABEL * 0.42));
        pen.scale = u * SMALL;
        pen.origin = (corner.0 + (x - x0 * SMALL) * u, corner.1 + (y + LABEL - y0 * SMALL) * u);
        pen.logical(t, v, &l.ops, cut.as_ref(), &at, &plaquettes);
    }
    Some((pen.pixels, (cols as u32, rows as u32)))
}

/// Qubit positions in lattice units. The nearest qubits of a surface code are
/// a data qubit and its ancilla, 1/√2 apart.
fn layout(t: &Tracker) -> Vec<Option<Pt>> {
    let mut at = t.positions();
    let points: Vec<Pt> = at.iter().flatten().copied().collect();
    let pairs = points.iter().enumerate().flat_map(|(i, a)| points[..i].iter().map(move |b| (a, b)));
    let near = pairs.map(|(a, b)| (a.0 - b.0).hypot(a.1 - b.1)).filter(|&d| d > 1e-6).fold(f64::INFINITY, f64::min);
    let k = if near.is_finite() { 1.0 / (near * SQRT_2) } else { 1.0 };
    at.iter_mut().flatten().for_each(|p| *p = (p.0 * k, p.1 * k));
    at
}

fn center(points: &[Pt]) -> Pt {
    let n = points.len() as f64;
    (points.iter().map(|p| p.0).sum::<f64>() / n, points.iter().map(|p| p.1).sum::<f64>() / n)
}

enum Shape {
    Polygon(Vec<Pt>),
    /// A weight-2 check: a half disc on this chord, bulging along the vector.
    Half(Pt, Pt, Pt),
    /// A weight-1 check, as in a round that is only partly written.
    Dot(Pt),
}

impl Shape {
    fn extent(&self) -> Vec<Pt> {
        match self {
            Shape::Polygon(p) => p.clone(),
            Shape::Half(a, b, out) => vec![*a, *b, ((a.0 + b.0) / 2.0 + out.0, (a.1 + b.1) / 2.0 + out.1)],
            Shape::Dot(p) => vec![*p],
        }
    }
}

/// A check's outline, and its Pauli (0 if mixed).
fn plaquette(ops: &Pauli, at: &[Option<Pt>], mid: Pt) -> Option<(Shape, u8)> {
    let first = ops.support().next()?.1;
    let kind = if ops.support().all(|(_, p)| p == first) { first } else { 0 };
    let mut corners: Vec<Pt> = ops.support().filter_map(|(q, _)| at[q]).collect();
    let shape = match corners[..] {
        [] => return None,
        [p] => Shape::Dot(p),
        [a, b] => {
            let (dx, dy) = ((b.0 - a.0) / 2.0, (b.1 - a.1) / 2.0);
            let outwards = (a.0 + dx - mid.0) * -dy + (a.1 + dy - mid.1) * dx >= 0.0;
            Shape::Half(a, b, if outwards { (-dy, dx) } else { (dy, -dx) })
        }
        _ => {
            let m = center(&corners);
            let angle = |p: &Pt| (p.1 - m.1).atan2(p.0 - m.0);
            corners.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
            Shape::Polygon(corners)
        }
    };
    Some((shape, kind))
}

struct Pen<'a> {
    pixels: Pixmap,
    /// Pixels per lattice unit.
    scale: f64,
    /// Where (0, 0) is, in pixels.
    origin: Pt,
    opts: &'a Opts,
    cache: &'a mut Cache,
}

fn paint(c: Rgb) -> Paint<'static> {
    let [r, g, b] = c.map(|v| v.clamp(0.0, 1.0) as f32);
    let mut paint = Paint { anti_alias: true, ..Default::default() };
    paint.set_color(Color::from_rgba(r, g, b, 1.0).unwrap());
    paint
}

impl Pen<'_> {
    fn px(&self, p: Pt) -> (f32, f32) {
        ((self.origin.0 + p.0 * self.scale) as f32, (self.origin.1 + p.1 * self.scale) as f32)
    }

    fn fill(&mut self, b: PathBuilder, c: Rgb) {
        let Some(path) = b.finish() else { return };
        match as_rect(&path) {
            Some(r) => self.pixels.fill_rect(r, &paint(c), Transform::identity(), None), // twice as fast
            None => self.pixels.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None),
        }
    }

    fn stroke(&mut self, b: PathBuilder, c: Rgb, width: f64) {
        let width = (width * self.scale).max(1.0) as f32;
        let stroke = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
        if let Some(path) = b.finish() {
            self.pixels.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
        }
    }

    fn circle(&self, p: Pt, r: f64) -> PathBuilder {
        let (x, y) = self.px(p);
        let mut b = PathBuilder::new();
        b.push_circle(x, y, (r * self.scale) as f32);
        b
    }

    fn polyline(&self, points: &[Pt]) -> PathBuilder {
        let mut b = PathBuilder::new();
        let (x, y) = self.px(points[0]);
        b.move_to(x, y);
        points[1..].iter().map(|&p| self.px(p)).for_each(|(x, y)| b.line_to(x, y));
        b
    }

    fn shape(&self, s: &Shape) -> PathBuilder {
        match s {
            Shape::Dot(p) => self.circle(*p, 0.3),
            Shape::Polygon(points) => {
                let mut b = self.polyline(points);
                b.close();
                b
            }
            Shape::Half(a, b, out) => {
                const K: f64 = 0.5523; // a quarter circle as a Bézier curve
                let r = ((b.0 - a.0) / 2.0, (b.1 - a.1) / 2.0);
                let top = (a.0 + r.0 + out.0, a.1 + r.1 + out.1);
                let from = |p: &Pt, d: Pt, k: f64| self.px((p.0 + d.0 * k, p.1 + d.1 * k));
                let mut path = self.polyline(&[*a]);
                for (c1, c2, end) in [
                    (from(a, *out, K), from(&top, r, -K), self.px(top)),
                    (from(&top, r, K), from(b, *out, K), self.px(*b)),
                ] {
                    path.cubic_to(c1.0, c1.1, c2.0, c2.1, end.0, end.1);
                }
                path.close();
                path
            }
        }
    }

    fn lattice(&mut self, t: &Tracker, v: &View, at: &[Option<Pt>], plaquettes: &[(Shape, u8)]) {
        let o = self.opts;
        for (shape, kind) in plaquettes {
            self.fill(self.shape(shape), o.plaquette(*kind, 0.42, 0.55));
        }
        for p in v.focus.iter().filter_map(|&q| at[q]) {
            self.fill(self.circle(p, QUBIT + 0.1), o.accent);
        }

        let mut marks = vec![(Mark::Idle, ""); at.len()];
        for &(i, g) in &v.gates {
            let (gate, group) = (t.c.insts[i].gate, &t.c.insts[i].groups[g]);
            let ends: Vec<Pt> = group.qubits().filter_map(|q| at[q]).collect();
            if ends.len() > 1 {
                let focused = group.qubits().all(|q| v.focus.contains(&q));
                let (color, width) = if focused { (o.accent, 0.075) } else { (o.fg, 0.05) };
                self.stroke(self.polyline(&ends), color, width);
            }
            for (k, target) in group.targets.iter().enumerate() {
                if let Target::Qubit(q, pauli) = *target {
                    marks[q] = match (pair_marks(gate.name), pauli) {
                        (Some(m), _) => (m[k], ""),
                        (None, 0) => (Mark::Tagged, gate.name),
                        (None, _) => (Mark::Tagged, LETTERS[pauli as usize]),
                    };
                }
            }
        }

        for (q, p) in at.iter().enumerate().filter_map(|(q, p)| Some((q, (*p)?))) {
            if !t.used[q] && !v.focus.contains(&q) {
                self.stamp(Sprite::Unused, p);
                continue;
            }
            let (mark, tag) = marks[q];
            self.stamp(Sprite::Qubit { number: t.c.qubits[q], ancilla: t.ancilla[q], mark }, p);
            if !tag.is_empty() {
                self.stamp(Sprite::Tag(tag), (p.0 + QUBIT * 0.55, p.1 - QUBIT));
            }
        }
        for p in v.checks.iter().flat_map(|c| &c.random).filter_map(|&q| at[q]) {
            self.stroke(self.circle(p, QUBIT + 0.07), o.warn, 0.05);
        }
    }

    fn logical(
        &mut self,
        t: &Tracker,
        v: &View,
        ops: &Pauli,
        cut: Option<&Cut>,
        at: &[Option<Pt>],
        plaquettes: &[(Shape, u8)],
    ) {
        let (o, faded) = (self.opts, cut.is_some());
        for (shape, kind) in plaquettes {
            self.fill(self.shape(shape), o.plaquette(*kind, 0.2, 0.3));
        }
        for p in (0..at.len()).filter(|&q| t.used[q] && !t.ancilla[q]).filter_map(|q| at[q]) {
            self.stamp(Sprite::SmallData, p);
        }
        // the string runs through checks that hold two of its qubits
        for c in &v.checks {
            let shared: Vec<usize> = ops.support().map(|(q, _)| q).filter(|&q| c.ops.ops[q] != 0).collect();
            if let [a, b] = shared[..] {
                if let (Some(pa), Some(pb)) = (at[a], at[b]) {
                    self.stroke(self.polyline(&[pa, pb]), o.pauli(ops.ops[a], faded), 0.13);
                }
            }
        }
        for (p, pauli) in ops.support().filter_map(|(q, pauli)| Some((at[q]?, pauli))) {
            self.stamp(Sprite::SmallPauli { pauli, faded }, p);
        }
        for p in cut.iter().flat_map(|c| &c.qubits).filter_map(|&q| at[q]) {
            self.stroke(self.circle(p, 0.3), o.warn, 0.08);
        }
    }

    /// X_L or Z_L, with its sign.
    fn name(&mut self, l: &Logical, faded: bool, p: Pt) {
        let (letter, sub, color) = match l.name {
            "X" => ("X", "L", self.opts.pauli(1, faded)),
            "Z" => ("Z", "L", self.opts.pauli(2, faded)),
            nth => ("L", nth, self.opts.fg),
        };
        let em = 0.34;
        self.text("Math-Italic", letter, p, em, color);
        self.text("Main-Regular", sub, (p.0 + em * 0.55, p.1 + em * 0.28), em * 0.65, color);
        if l.ops.neg {
            self.stroke(self.polyline(&[(p.0 - em * 0.95, p.1), (p.0 - em * 0.55, p.1)]), color, 0.03);
        }
    }

    /// Draw a sprite centred on `p`, or a tag starting there.
    fn stamp(&mut self, sprite: Sprite, p: Pt) {
        if !self.cache.sprites.contains_key(&sprite) {
            let half = match sprite {
                Sprite::Qubit { .. } | Sprite::SmallPauli { .. } => 0.32,
                Sprite::Unused | Sprite::SmallData => 0.1,
                Sprite::Tag(name) => self.tag_size(name).0 + 0.02,
            };
            let half = (half * self.scale).ceil().max(2.0);
            let Some(pixels) = Pixmap::new(2 * half as u32, 2 * half as u32) else { return };
            let mut pen =
                Pen { pixels, scale: self.scale, origin: (half, half), opts: self.opts, cache: &mut *self.cache };
            pen.sprite(sprite);
            let pixels = pen.pixels;
            self.cache.sprites.insert(sprite, pixels);
        }
        let image = &self.cache.sprites[&sprite];
        let half = image.width() as i32 / 2;
        let (x, y) = self.px(p);
        // a long tag on the rightmost qubit moves left to fit
        let x = (x.round() as i32 - half).min(self.pixels.width() as i32 - 2 * half);
        let y = y.round() as i32 - half;
        self.pixels.draw_pixmap(x, y, image.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    }

    fn sprite(&mut self, sprite: Sprite) {
        let (o, p) = (self.opts, (0.0, 0.0));
        match sprite {
            Sprite::Unused => self.fill(self.circle(p, 0.06), o.tint(o.fg, 0.35)),
            Sprite::SmallData => self.fill(self.circle(p, 0.07), o.tint(o.fg, 0.4)),
            Sprite::SmallPauli { pauli, faded } => self.fill(self.circle(p, 0.23), o.pauli(pauli, faded)),
            Sprite::Tag(name) => {
                let (w, h) = self.tag_size(name);
                let mut b = PathBuilder::new();
                let ((x0, y0), (x1, y1)) = (self.px((0.0, -h / 2.0)), self.px((w, h / 2.0)));
                b.push_rect(tiny_skia::Rect::from_ltrb(x0, y0, x1, y1).unwrap());
                self.fill(b, o.fg);
                self.text("SansSerif-Bold", name, (w / 2.0, 0.0), h / 0.95, o.bg);
            }
            Sprite::Qubit { number, ancilla, mark } => {
                let r = if ancilla { QUBIT * 0.88 } else { QUBIT };
                let busy = mark != Mark::Idle;
                let ink = if busy || !ancilla { o.fg } else { o.tint(o.fg, 0.6) };
                let (face, text) = if mark == Mark::Control { (o.fg, o.bg) } else { (o.bg, ink) };
                if mark == Mark::Target {
                    // ⊕ with its arms outside, so the number stays readable
                    let far = r + 0.09;
                    self.stroke(self.polyline(&[(-far, 0.0), (far, 0.0)]), o.fg, 0.05);
                    self.stroke(self.polyline(&[(0.0, -far), (0.0, far)]), o.fg, 0.05);
                }
                let rim = if busy { 0.045 } else { 0.018_f64.max(1.0 / self.scale) };
                self.fill(self.circle(p, r), ink);
                self.fill(self.circle(p, r - rim), face);
                if QUBIT * self.scale > 7.0 {
                    let number = number.to_string();
                    let em = 0.21_f64.min(1.6 * r / self.width("SansSerif-Regular", &number));
                    self.text("SansSerif-Regular", &number, p, em, text);
                }
            }
        }
    }

    fn tag_size(&mut self, name: &str) -> Pt {
        let em = 0.2_f64.max(9.0 / self.scale);
        (self.width("SansSerif-Bold", name) * em + 0.08, em * 0.95)
    }

    fn face(&mut self, font: &'static str) -> &ttf_parser::Face<'static> {
        self.cache.faces.entry(font).or_insert_with(|| {
            let bytes = ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{font}.ttf")).expect("a KaTeX font");
            ttf_parser::Face::parse(Box::leak(bytes.into_owned().into_boxed_slice()), 0).expect("a font file")
        })
    }

    /// In em.
    fn width(&mut self, font: &'static str, text: &str) -> f64 {
        let face = self.face(font);
        let advance = |c| face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g)).unwrap_or(0) as f64;
        text.chars().map(advance).sum::<f64>() / face.units_per_em() as f64
    }

    /// Centred on `p`.
    fn text(&mut self, font: &'static str, text: &str, p: Pt, em: f64, c: Rgb) {
        let em = (em * self.scale) as f32;
        let width = self.width(font, text) as f32 * em;
        let (x, y) = self.px(p);
        let face = self.face(font);
        let k = em / face.units_per_em() as f32;
        let capital = face.capital_height().filter(|&h| h > 0).unwrap_or(690) as f32 * k;
        let mut glyphs = Glyphs { path: PathBuilder::new(), x: x - width / 2.0, y: y + capital / 2.0, k };
        for g in text.chars().filter_map(|c| face.glyph_index(c)) {
            face.outline_glyph(g, &mut glyphs);
            glyphs.x += face.glyph_hor_advance(g).unwrap_or(0) as f32 * k;
        }
        self.fill(glyphs.path, c);
    }
}

fn as_rect(path: &tiny_skia::Path) -> Option<tiny_skia::Rect> {
    let b = path.bounds();
    let on = |v: f32, lo: f32, hi: f32| (v - lo).abs() < 0.01 || (v - hi).abs() < 0.01;
    let corner = |p: &tiny_skia::Point| on(p.x, b.left(), b.right()) && on(p.y, b.top(), b.bottom());
    (path.len() == 5 && path.points().len() == 4 && path.points().iter().all(corner)).then_some(b)
}

/// Font units, y upwards, to pixels.
struct Glyphs {
    path: PathBuilder,
    x: f32,
    y: f32,
    k: f32,
}

impl Glyphs {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.k, self.y - y * self.k)
    }
}

impl ttf_parser::OutlineBuilder for Glyphs {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.line_to(x, y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        let ((a, b), (x, y)) = (self.at(a, b), self.at(x, y));
        self.path.quad_to(a, b, x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        let ((a, b), (c, d), (x, y)) = (self.at(a, b), self.at(c, d), self.at(x, y));
        self.path.cubic_to(a, b, c, d, x, y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

/// How the two ends of these gates look; others are tagged with their name.
fn pair_marks(gate: &str) -> Option<[Mark; 2]> {
    use Mark::*;
    match gate {
        "CX" => Some([Control, Target]),
        "XCZ" => Some([Target, Control]),
        "CZ" => Some([Control, Control]),
        "XCX" => Some([Target, Target]),
        _ => None,
    }
}
