//! How long one step takes on the card, and whether it says the same as the processor: `cargo run --release -p pythia-gpu --example steps -- <model> [q8]`
use pythia_core::{io, model::{KvCache, Ws}};
use pythia_gpu::{GpuModel, WFmt};
use std::{path::Path, time::Instant};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mut m, _) = io::load_dir_lazy(Path::new(&a[1])).unwrap();
    let mut g = GpuModel::new(&mut m, WFmt::parse(a.get(2).map_or("q8", |s| s)).unwrap()).unwrap();
    println!("{} {}, {} layers, {} MB", g.g.name, g.g.backend, g.cfg.layers, g.vram >> 20);
    let mut kv = g.new_kv(1024);
    for n in [1, 1, 32, 256] { let t = Instant::now(); g.infer(&vec![5; n], &mut kv); println!("{n:4} tokens: {:?}", t.elapsed()); }
    let t = Instant::now(); for i in 0..50 { g.infer(&[i], &mut kv); } println!("one at a time: {:?} each", t.elapsed() / 50);
    // the same text on both, in full precision
    let (mut m, _) = io::load_dir(Path::new(&a[1])).unwrap(); let mut g = GpuModel::new(&mut m, WFmt::F32).unwrap();
    let (mut kc, mut kg, mut ws) = (KvCache::new(&m), g.new_kv(400), Ws::new()); let mut worst = 0f32;
    for (n, seed) in [(200usize, 3u32), (1, 5), (1, 8), (60, 11), (1, 2)] {
        let ids: Vec<u32> = (0..n as u32).map(|i| (i * 31 + seed) % 4000).collect(); if n == 60 { kg = g.grow_kv(kg, 500) }
        let (c, d) = (m.infer(&ids, &mut kc, &mut ws), g.infer(&ids, &mut kg)); worst = c.iter().zip(&d).fold(worst, |w, (x, y)| w.max((x - y).abs()));
    }
    println!("largest difference from the processor: {worst:e}"); assert!(worst < 1e-2);
    let b = g.g.buf(1000); let t = Instant::now(); for _ in 0..50 { g.g.read_f32(&b, 1000); } println!("only reading a result: {:?} each", t.elapsed() / 50);
}
