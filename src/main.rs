//! stim-render: follows and draws the Stim circuit open in Neovim. Reads one
//! JSON request per line on stdin and writes one reply per line on stdout.

mod circuit;
mod code;
mod draw;
mod gates;
mod pauli;
mod track;

use circuit::Target;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::time::Instant;
use track::Tracker;

/// Must match server.lua.
const PROTOCOL: u32 = 1;

#[derive(Default)]
struct Server {
    cache: draw::Cache,
    last: Option<(String, Tracker)>,
}

impl Server {
    fn handle(&mut self, req: &Value) -> Result<Value, String> {
        let t0 = Instant::now();
        let text = req["text"].as_str().ok_or("no circuit text")?;
        if self.last.as_ref().is_none_or(|(old, _)| old != text) {
            self.last = Some((text.to_string(), Tracker::new(text)));
        }
        let t = &mut self.last.as_mut().unwrap().1;
        let mut reply = if req["cmd"] == "check" { check(t) } else { preview(t, req, &mut self.cache)? };
        reply["ms"] = json!(t0.elapsed().as_secs_f64() * 1e3);
        Ok(reply)
    }
}

fn check(t: &mut Tracker) -> Value {
    let diags = t.diagnostics().iter().map(|d| {
        json!({"line": d.line, "col": d.span.0, "end_col": d.span.1, "severity": d.severity as u8, "message": d.message})
    });
    json!({ "diags": diags.collect::<Vec<_>>() })
}

fn preview(t: &Tracker, req: &Value, cache: &mut draw::Cache) -> Result<Value, String> {
    let int = |k: &str| req[k].as_u64().unwrap_or(0) as usize;
    let Some((at, steps)) = t.layer(int("line")) else { return Ok(json!({ "empty": true })) };
    let gates = t.gates(&steps);
    let (focus, mut notes) = focus(t, at, int("line"), int("col"), &gates);
    let logicals: Vec<_> = t.logicals.iter().map(|l| t.follow(l, steps.end)).collect();
    for (l, cut) in &logicals {
        if let Some(cut) = cut {
            let by = t.inst(cut.step);
            notes.push(format!("{}_L cut by {} on line {}", l.name, by.gate.name, by.line + 1));
        }
    }
    let checks = t.checks_at(&steps);
    let title = title(t, at, &gates);

    let o = &req["opts"];
    let Some(path) = o["out"].as_str() else {
        // the operators as text, for tests/oracle.py
        let checks: Vec<String> = checks.iter().map(|c| t.show(&c.ops)).collect();
        let logicals: Vec<Value> =
            logicals.iter().map(|(l, _)| json!({"name": l.name, "ops": t.show(&l.ops)})).collect();
        return Ok(json!({"title": title, "checks": checks, "logicals": logicals}));
    };
    let opts = options(o).ok_or("bad opts")?;
    let view = draw::View { checks, gates, focus, logicals };
    let Some((pixels, cells)) = draw::draw(t, &view, &opts, cache) else { return Ok(json!({ "empty": true })) };
    let (w, h) = (pixels.width(), pixels.height());
    write(pixels, path).map_err(|e| format!("{path}: {e}"))?;
    let lines = steps.chain([at]).map(|s| t.inst(s).line);
    Ok(json!({
        "title": title,
        "notes": notes,
        "layer": [lines.clone().min(), lines.max()],
        "path": path,
        "w": w,
        "h": h,
        "cols": cells.0,
        "rows": cells.1,
    }))
}

/// The qubits to ring, and what the records among them are: the target under
/// the cursor, or the whole instruction unless it is the layer's only one.
fn focus(t: &Tracker, at: usize, line: usize, col: usize, gates: &[(usize, usize)]) -> (Vec<usize>, Vec<String>) {
    let (step, inst) = (&t.c.steps[at], t.inst(at));
    let (mut qubits, mut notes) = (vec![], vec![]);
    if inst.line != line {
        return (qubits, notes);
    }
    let alone = inst.acts() && gates.iter().all(|&(i, _)| i == step.inst);
    let groups = match inst.groups.iter().position(|g| (g.span.0..=g.span.1).contains(&col)) {
        Some(g) => &inst.groups[g..=g],
        None if alone => &[],
        None => &inst.groups[..],
    };
    for target in groups.iter().flat_map(|g| &g.targets) {
        match *target {
            Target::Qubit(q, _) => qubits.push(q),
            Target::Rec(k) => {
                if let Some(r) = step.record.checked_sub(k) {
                    notes.push(format!("rec[-{k}]={}", t.measured(r)));
                    let (s, g) = t.records[r];
                    qubits.extend(t.inst(s).groups[g].qubits());
                }
            }
            Target::Classical => {}
        }
    }
    (qubits, notes)
}

fn title(t: &Tracker, at: usize, gates: &[(usize, usize)]) -> String {
    let code = match t.params {
        Some((n, k, Some(d))) => format!("[[{n},{k},{d}]] "),
        Some((n, k, None)) => format!("[[{n},{k}]] "),
        None => String::new(),
    };
    let mut names: Vec<&str> = gates.iter().map(|&(i, _)| t.c.insts[i].gate.name).collect();
    names.dedup();
    let colon = if names.is_empty() { "" } else { ": " };
    format!("{code}tick {}{colon}{}", t.c.steps[at].tick, names.join(" "))
}

fn options(o: &Value) -> Option<draw::Opts> {
    let color = |k: &str| {
        let v = u32::from_str_radix(o["colors"][k].as_str()?.strip_prefix('#')?, 16).ok()?;
        Some([16, 8, 0].map(|s| (v >> s & 255) as f64 / 255.0))
    };
    let cell = (o["cell"][0].as_f64()?, o["cell"][1].as_f64()?);
    Some(draw::Opts {
        fg: color("fg")?,
        bg: color("bg")?,
        accent: color("accent")?,
        warn: color("warn")?,
        unit: 4.0 * cell.1 * o["scale"].as_f64()?,
        max: (o["max_w"].as_f64()?, o["max_h"].as_f64()?),
        cell,
    })
}

/// Raw RGBA, which kitty takes as it is, or a PNG to send over SSH.
fn write(pixels: tiny_skia::Pixmap, path: &str) -> std::io::Result<()> {
    let (w, h) = (pixels.width(), pixels.height());
    let mut data = pixels.take();
    // premultiplied to straight alpha
    #[allow(unknown_lints, clippy::chunks_exact_to_as_chunks)] // as_chunks: Rust 1.88+
    for px in data.chunks_exact_mut(4).filter(|px| px[3] != 0 && px[3] != 255) {
        let a = px[3] as u32;
        px[..3].iter_mut().for_each(|c| *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8);
    }
    if !path.ends_with(".png") {
        return std::fs::write(path, data);
    }
    let mut png = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), w, h);
    png.set_color(png::ColorType::Rgba);
    png.set_compression(png::Compression::Fast);
    let mut png = png.write_header()?;
    png.write_image_data(&data)?;
    Ok(png.finish()?)
}

fn answer(server: &mut Server, line: &str) -> Value {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return json!({"error": format!("bad request: {e}")}),
    };
    // a bug on one odd circuit shouldn't end the preview
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| server.handle(&req)));
    let mut reply = match result {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => json!({ "error": e }),
        Err(_) => json!({"error": "the renderer failed on this circuit (see :Stim status)"}),
    };
    reply["id"] = req["id"].clone();
    reply
}

fn main() {
    std::panic::set_hook(Box::new(|info| eprintln!("stim-render: {info}")));
    let mut server = Server::default();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", json!({"ready": true, "protocol": PROTOCOL}));
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if writeln!(out, "{}", answer(&mut server, &line)).is_err() {
            break;
        }
    }
}
