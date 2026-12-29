//! The graphics card must say what the processor says: in every weight format, with an adapter, one token at a
//! time or many, and when it learns. Without a card there is nothing to compare, and the tests say so.
use pythia_core::{
    io,
    model::{Grads, KvCache, Model, Ws},
};
use pythia_gpu::{dequant, probe, GpuModel, WFmt};
use std::path::Path;

fn model() -> Model {
    let mut m = io::load_dir(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../learn/base-3m"))).unwrap().0;
    m.add_lora(6, 12.0, &["q_proj", "v_proj", "down_proj"], 3); // 6: not a multiple of four
    for i in 0..m.p.len() {
        if m.names[i].contains("lora_B") {
            for (j, x) in m.p[i].iter_mut().enumerate() {
                *x = ((j * 37 % 101) as f32 - 50.0) * 2e-4
            }
        }
    }
    m
}
fn ids(n: usize, seed: u32) -> Vec<u32> {
    (0..n as u32).map(|i| (i * 31 + seed) % 4000).collect()
}
fn worst(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

#[test]
fn it_answers_like_the_processor() {
    if let Err(e) = probe() {
        return eprintln!("not checked: {e}");
    }
    for f in [WFmt::F32, WFmt::F16, WFmt::Q8, WFmt::Q4] {
        let mut m = model();
        let mut g = GpuModel::new(&mut m, f).unwrap();
        // the processor gets the same rounded weights
        for i in 0..m.p.len() {
            if m.shapes[i].len() == 2 && !m.train[i] {
                m.p[i] = dequant(&m.p[i], f)
            }
        }
        let (mut kc, mut kg, mut ws) = (KvCache::new(&m), g.new_kv(280), Ws::new());
        for (n, seed) in [(200, 3), (1, 5), (1, 8), (60, 11), (1, 2), (130, 9), (1, 4)] {
            if n == 130 {
                kg = g.grow_kv(kg, 450)
            }
            let t = ids(n, seed);
            let off = worst(&m.infer(&t, &mut kc, &mut ws), &g.infer(&t, &mut kg));
            assert!(off < 1e-3, "{}: {n} tokens differ by {off}", f.tag());
        }
        assert_eq!((kg.len, kg.cap()), (394, 450));
    }
}

#[test]
fn it_learns_like_the_processor() {
    if let Err(e) = probe() {
        return eprintln!("not checked: {e}");
    }
    let mut m = model();
    let mut g = GpuModel::new(&mut m, WFmt::F32).unwrap();
    let x = ids(2 * 70, 1);
    let y: Vec<i32> = ids(2 * 70, 32).iter().map(|&t| t as i32).collect();
    let mut want = Grads::new(&m);
    let (a, _) = m.forward_backward(&x, &y, 2, 70, &mut Ws::new(), Some(&mut want));
    let (b, _) = g.forward_backward(&x, &y, 2, 70, true);
    assert!((a - b).abs() / a < 1e-4, "loss {a} and {b}");
    let got = g.read_grads();
    assert!(!got.is_empty());
    for (name, _, v) in got {
        let w = &want.g[m.names.iter().position(|n| *n == name).unwrap()];
        let top = w.iter().fold(0f32, |t, x| t.max(x.abs()));
        let off = worst(w, &v);
        assert!(top > 0.0 && off <= top * 1e-3, "{name}: off by {off}, largest {top}");
    }
}
