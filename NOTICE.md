`crates/core`, `crates/gpu`, `learn/base-3m` and the tool-call parser in `crates/server/src/tools.rs` come from
Pythia (https://github.com/PythiaLearning/pythia), version 1.4.0, commit 9e9d8e0c1450850a39007bf94a1b25809d0130cb.
Copyright (c) 2026 The Pythia authors, MIT license: see `LICENSE`.

Changed here:
- `crates/gpu/src/kernels.rs`: matrix kernels for one row (`MATVEC`, `MATVEC4`), and a tighter one for blocks (`MATMUL`).
- `crates/gpu/src/lib.rs`: commands share one pass and one parameter buffer; `GpuModel::grow_kv` and `GKv::cap`.
- `crates/core/src/tokenizer.rs`: the word cache is behind a lock, so that several threads can share one tokenizer,
  and keeps short words only.

`crates/server/src/gsap.js` is GSAP 3.15.1 with its ScrollTrigger and ScrollToPlugin (https://gsap.com), joined into one file and otherwise unchanged.
Copyright 2026, GreenSock. It is not under the MIT license, but under GSAP's own free license: https://gsap.com/standard-license
