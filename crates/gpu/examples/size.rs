//! Speed at the size of Qwen2.5 0.5B, with random weights, on the card and on the processor:
//! `cargo run --release -p pythia-gpu --example size -- [q8]`
use pythia_core::{config::Cfg, model::{KvCache, Model, Ws}};
use pythia_gpu::{GpuModel, WFmt};
use std::time::Instant;
fn main() {
    let cfg = r#"{"model_type":"qwen2","hidden_size":896,"intermediate_size":4864,"num_hidden_layers":24,"num_attention_heads":14,"num_key_value_heads":2,"vocab_size":151936,"max_position_embeddings":4096,"tie_word_embeddings":true}"#;
    let mut m = Model::random(Cfg::from_json(cfg).unwrap(), 1);
    let ids: Vec<u32> = (0..512).map(|i| i * 131 % 150000).collect();
    for f in std::env::args().nth(1).unwrap_or("q8".into()).split(',') {
        let mut g = GpuModel::new(&mut m, WFmt::parse(f).unwrap()).unwrap(); let mut kv = g.new_kv(1024); g.infer(&[1], &mut kv); kv.len = 0;
        let t = Instant::now(); for c in ids.chunks(256) { g.infer(c, &mut kv); } let r = 512.0 / t.elapsed().as_secs_f64();
        let t = Instant::now(); for i in 0..20 { g.infer(&[i], &mut kv); } println!("card, {f}: reads {r:.0} tokens/s, writes {:.1} tokens/s", 20.0 / t.elapsed().as_secs_f64());
    }
    m.quicken().unwrap(); let (mut kv, mut ws) = (KvCache::new(&m), Ws::new());
    let t = Instant::now(); for c in ids.chunks(256) { m.infer(c, &mut kv, &mut ws); } let r = 512.0 / t.elapsed().as_secs_f64();
    let t = Instant::now(); for i in 0..20 { m.infer(&[i], &mut kv, &mut ws); } println!("processor: reads {r:.0} tokens/s, writes {:.1} tokens/s", 20.0 / t.elapsed().as_secs_f64());
}
