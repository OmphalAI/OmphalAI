//! The model, on the processor or on the graphics card, one step at a time.
//! The scheduler owns the only `Engine`; each conversation has its own `Cache`.
use pythia_core::model::{KvCache, Model, Ws};
use pythia_gpu::{GKv, GpuModel};

pub enum Engine {
    Cpu { model: Box<Model>, ws: Box<Ws> },
    Gpu(Box<GpuModel>),
}

pub enum Cache {
    Cpu(KvCache),
    Gpu(GKv),
}

/// Rows are added to a cache in blocks of this many tokens.
const BLOCK: usize = 256;

impl Engine {
    pub fn cpu(model: Model) -> Engine {
        Engine::Cpu { model: Box::new(model), ws: Box::new(Ws::new()) }
    }
    pub fn gpu(model: GpuModel) -> Engine {
        Engine::Gpu(Box::new(model))
    }

    /// The longest text, question and answer together, in tokens.
    pub fn context(&self) -> usize {
        match self {
            Engine::Cpu { model, .. } => model.cfg.max_pos,
            Engine::Gpu(g) => g.context(),
        }
    }

    /// Memory one token of a conversation takes: a key and a value per layer, in f32.
    pub fn bytes_per_token(&self) -> usize {
        let cfg = match self {
            Engine::Cpu { model, .. } => &model.cfg,
            Engine::Gpu(g) => &g.cfg,
        };
        cfg.layers * 2 * cfg.kdim() * 4
    }

    /// The room really reserved for a conversation of `tokens`.
    pub fn room(&self, tokens: usize) -> usize {
        tokens.next_multiple_of(BLOCK).min(self.context())
    }

    /// `old`, or an empty cache, cut to its first `keep` tokens, with room for `cap` tokens in all.
    pub fn cache(&self, old: Option<Cache>, keep: usize, cap: usize) -> Cache {
        match (self, old) {
            (Engine::Cpu { .. }, Some(Cache::Cpu(mut kv))) => {
                kv.len = keep;
                Cache::Cpu(kv)
            }
            (Engine::Cpu { model, .. }, _) => Cache::Cpu(KvCache::new(model)),
            (Engine::Gpu(g), Some(Cache::Gpu(mut kv))) => {
                kv.len = keep;
                // exactly the size asked for: the scheduler counts on it
                Cache::Gpu(if kv.cap() == cap { kv } else { g.grow_kv(kv, cap) })
            }
            (Engine::Gpu(g), _) => Cache::Gpu(g.new_kv(cap)),
        }
    }

    /// Read `tokens` after what `cache` holds; the scores of the token that comes next.
    pub fn step(&mut self, tokens: &[u32], cache: &mut Cache) -> Vec<f32> {
        match (self, cache) {
            (Engine::Cpu { model, ws }, Cache::Cpu(kv)) => model.infer(tokens, kv, ws),
            (Engine::Gpu(g), Cache::Gpu(kv)) => g.infer(tokens, kv),
            _ => unreachable!("a cache never changes engine"),
        }
    }
}
