#![allow(dead_code)]

use std::time::Instant;

pub fn is_gate() -> bool {
    std::env::args().any(|arg| arg == "--gate")
}

pub fn emit(bench: &str, metrics: &[(&str, f64)]) {
    let mut out = String::new();
    out.push_str("{\"bench\":\"");
    out.push_str(bench);
    out.push_str("\",\"metrics\":{");
    for (idx, (key, value)) in metrics.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(key);
        out.push_str("\":");
        out.push_str(&format!("{value:.6}"));
    }
    out.push_str("}}");
    println!("BENCH_JSON {out}");
}

pub fn median7<F: FnMut() -> f64>(mut f: F) -> f64 {
    let mut samples = Vec::with_capacity(7);
    for _ in 0..7 {
        samples.push(f());
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    samples.get(3).copied().unwrap_or(0.0)
}

pub fn ns_per_iter<F: FnMut()>(mut f: F, warmup: usize, iters: usize) -> f64 {
    for _ in 0..warmup {
        f();
    }
    let start = Instant::now();
    for _ in 0..iters {
        f();
    }
    start.elapsed().as_nanos() as f64 / iters as f64
}
