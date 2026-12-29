//! Who is answered when. One thread owns the model and gives every active answer one step in turn:
//! one new token, or one piece of its question. Several people are then answered at the same time,
//! and a long question does not hold up the others.
//!
//! - The next answer to start is one from the user with the fewest answers in progress; between
//!   equals, the one who has waited longest since their last start.
//! - An answer whose receiver is gone (the client left) stops at its next step.
//! - Finished conversations stay in memory, oldest out first, so that the next question of the same
//!   conversation is not read again from the start. They are never shared between users.
use crate::engine::{Cache, Engine};
use pythia_core::{
    generate::{penalized, shared, Sampler},
    util::Rng,
};
use std::{
    collections::{HashMap, VecDeque},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::Instant,
};
use tokio::sync::mpsc::UnboundedSender;

/// How much of a question is read in one step.
const READ: usize = 256;

#[derive(Clone, Debug)]
pub struct Limits {
    /// answers in progress at the same time
    pub slots: usize,
    /// questions waiting
    pub queue: usize,
    /// memory for conversations, in progress and kept
    pub cache_bytes: usize,
}

pub struct Job {
    pub user: String,
    pub prompt: Vec<u32>,
    pub max: usize,
    pub sampler: Sampler,
    pub seed: u64,
    pub stop: Vec<u32>,
    pub events: UnboundedSender<Event>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Token(u32),
    /// `reused`: tokens of the question that were already in memory. `full`: stopped at `max`.
    Done { reused: usize, full: bool },
    Failed(String),
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    /// too many questions waiting
    Busy,
    /// would never fit in the memory given to conversations
    TooLarge { need: usize, have: usize },
    /// the model thread is gone or stopping
    Down,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Load {
    pub active: usize,
    pub waiting: usize,
    pub kept: usize,
    pub cache_bytes: usize,
    pub answers: u64,
    pub tokens: u64,
    /// new tokens a second, over the last steps
    pub rate: f64,
}

struct Waiting {
    job: Job,
    arrived: u64,
}
#[derive(Default)]
struct State {
    waiting: VecDeque<Waiting>,
    arrivals: u64,
    load: Load,
    stop: bool,
    down: bool,
}
struct Inner {
    state: Mutex<State>,
    wake: Condvar,
}
impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Scheduler {
    inner: Arc<Inner>,
    limits: Limits,
    context: usize,
    token_bytes: usize,
}

impl Scheduler {
    pub fn start(engine: Engine, limits: Limits) -> Scheduler {
        let inner = Arc::new(Inner { state: Mutex::default(), wake: Condvar::new() });
        let (context, token_bytes) = (engine.context(), engine.bytes_per_token());
        let mut worker = Worker {
            engine, limits: limits.clone(), token_bytes, active: vec![], kept: VecDeque::new(), last_start: HashMap::new(), starts: 0,
        };
        let shared = inner.clone();
        std::thread::Builder::new()
            .name("model".into())
            .spawn(move || {
                // whatever happens in there, nobody may be left waiting for an answer that never comes
                let run = catch_unwind(AssertUnwindSafe(|| worker.run(&shared)));
                let mut s = shared.lock();
                s.down = true;
                s.waiting.clear();
                if run.is_err() {
                    eprintln!("error: the model thread stopped");
                }
            })
            .expect("a thread for the model");
        Scheduler { inner, limits, context, token_bytes }
    }

    pub fn context(&self) -> usize {
        self.context
    }

    pub fn submit(&self, job: Job) -> Result<(), Refused> {
        let need = room(job.prompt.len() + job.max, self.context) * self.token_bytes;
        if need > self.limits.cache_bytes {
            return Err(Refused::TooLarge { need, have: self.limits.cache_bytes });
        }
        let mut s = self.inner.lock();
        if s.down || s.stop {
            return Err(Refused::Down);
        }
        s.waiting.retain(|w| !w.job.events.is_closed());
        if s.waiting.len() >= self.limits.queue {
            return Err(Refused::Busy);
        }
        s.arrivals += 1;
        let arrived = s.arrivals;
        s.waiting.push_back(Waiting { job, arrived });
        self.inner.wake.notify_one();
        Ok(())
    }

    pub fn load(&self) -> Load {
        let s = self.inner.lock();
        Load { waiting: s.waiting.len(), ..s.load.clone() }
    }
    pub fn is_up(&self) -> bool {
        !self.inner.lock().down
    }
    pub fn stop(&self) {
        self.inner.lock().stop = true;
        self.inner.wake.notify_one();
    }
}
impl Drop for Scheduler {
    fn drop(&mut self) {
        self.stop()
    }
}

/// The same rounding as `Engine::room`, known without the engine.
fn room(tokens: usize, context: usize) -> usize {
    tokens.next_multiple_of(256).min(context)
}

struct Active {
    job: Job,
    /// everything in the conversation: the question, then the answer
    ids: Vec<u32>,
    /// how many of `ids` the cache holds
    read: usize,
    cache: Option<Cache>,
    cap: usize,
    made: usize,
    reused: usize,
    rng: Rng,
}
struct Kept {
    user: String,
    ids: Vec<u32>,
    cache: Cache,
    cap: usize,
}
struct Worker {
    engine: Engine,
    limits: Limits,
    token_bytes: usize,
    active: Vec<Active>,
    /// oldest first
    kept: VecDeque<Kept>,
    last_start: HashMap<String, u64>,
    starts: u64,
}

enum Step {
    Goes,
    Ends { full: bool },
    Left,
    Broke,
}

impl Worker {
    fn run(&mut self, inner: &Inner) {
        let (mut since, mut fresh) = (Instant::now(), 0u32);
        loop {
            {
                let mut s = inner.lock();
                loop {
                    if s.stop {
                        return;
                    }
                    s.waiting.retain(|w| !w.job.events.is_closed());
                    self.admit(&mut s.waiting);
                    if !self.active.is_empty() {
                        break;
                    }
                    self.report(&mut s.load);
                    s.load.rate = 0.0;
                    s = inner.wake.wait(s).unwrap_or_else(|e| e.into_inner());
                    (since, fresh) = (Instant::now(), 0);
                }
                self.report(&mut s.load);
                let secs = since.elapsed().as_secs_f64();
                if secs >= 1.0 {
                    s.load.rate = f64::from(fresh) / secs;
                    (since, fresh) = (Instant::now(), 0);
                }
            }
            let (mut answers, mut tokens, mut i) = (0, 0, 0);
            while i < self.active.len() {
                let before = self.active[i].made;
                let step = self.step(i);
                tokens += (self.active[i].made - before) as u64;
                match step {
                    Step::Goes => i += 1,
                    end => {
                        answers += 1;
                        let a = self.active.remove(i);
                        self.finish(a, end);
                    }
                }
            }
            fresh += tokens as u32;
            let mut s = inner.lock();
            s.load.answers += answers;
            s.load.tokens += tokens;
        }
    }

    fn report(&self, l: &mut Load) {
        (l.active, l.kept, l.cache_bytes) = (self.active.len(), self.kept.len(), self.used());
    }
    fn used(&self) -> usize {
        (self.active.iter().map(|a| a.cap).sum::<usize>() + self.kept.iter().map(|k| k.cap).sum::<usize>()) * self.token_bytes
    }

    /// Start as many waiting answers as there are places and memory for.
    fn admit(&mut self, waiting: &mut VecDeque<Waiting>) {
        while self.active.len() < self.limits.slots {
            let busy = |u: &str| self.active.iter().filter(|a| a.job.user == u).count();
            let next = (0..waiting.len()).min_by_key(|&i| {
                let w = &waiting[i];
                (busy(&w.job.user), self.last_start.get(&w.job.user).copied().unwrap_or(0), w.arrived)
            });
            let Some(i) = next else { return };
            let job = &waiting[i].job;
            let cap = self.engine.room(job.prompt.len() + job.max);
            // it waits for memory rather than letting smaller ones pass it for ever
            let held: usize = self.active.iter().map(|a| a.cap).sum();
            if (held + cap) * self.token_bytes > self.limits.cache_bytes {
                return;
            }
            let job = waiting.remove(i).expect("just found").job;
            self.starts += 1;
            if self.last_start.len() > 10_000 {
                self.last_start.clear();
            }
            self.last_start.insert(job.user.clone(), self.starts);
            self.begin(job, cap);
        }
    }

    fn begin(&mut self, job: Job, cap: usize) {
        // a kept conversation of the same user that this question continues. When the two only start
        // alike (the same instructions, say), the kept one stays as it is.
        let best = (0..self.kept.len())
            .filter(|&i| self.kept[i].user == job.user)
            .map(|i| (shared(&self.kept[i].ids, &job.prompt), i))
            .filter(|&(n, i)| n > 0 && n * 2 >= self.kept[i].ids.len())
            .max();
        let (reused, old) = match best {
            Some((n, i)) => (n, self.kept.remove(i).map(|k| k.cache)),
            None => (0, None),
        };
        while !self.kept.is_empty() && self.used() + cap * self.token_bytes > self.limits.cache_bytes {
            self.kept.pop_front();
        }
        let engine = &self.engine;
        match catch_unwind(AssertUnwindSafe(|| engine.cache(old, reused, cap))) {
            Ok(cache) => self.active.push(Active {
                ids: job.prompt.clone(), read: reused, cache: Some(cache), cap, made: 0, reused, rng: Rng::new(job.seed), job,
            }),
            Err(_) => {
                let _ = job.events.send(Event::Failed("there is not enough memory for this conversation".into()));
            }
        }
    }

    fn step(&mut self, i: usize) -> Step {
        let a = &mut self.active[i];
        if a.job.events.is_closed() {
            return Step::Left;
        }
        if a.made >= a.job.max {
            return Step::Ends { full: true };
        }
        let to = a.ids.len().min(a.read + READ);
        let cache = a.cache.as_mut().expect("active answers have one");
        let engine = &mut self.engine;
        let picked = catch_unwind(AssertUnwindSafe(|| {
            let mut scores = engine.step(&a.ids[a.read..to], cache);
            if to < a.ids.len() {
                return None; // the question is not read to its end yet
            }
            Some(a.job.sampler.pick(&mut scores, &penalized(&a.ids, &a.job.stop), &mut a.rng))
        }));
        let Ok(picked) = picked else { return Step::Broke };
        a.read = to;
        let Some(t) = picked else { return Step::Goes };
        if a.job.stop.contains(&t) {
            return Step::Ends { full: false };
        }
        a.ids.push(t);
        a.made += 1;
        if a.job.events.send(Event::Token(t)).is_err() {
            return Step::Left;
        }
        if a.made >= a.job.max {
            return Step::Ends { full: true };
        }
        Step::Goes
    }

    fn finish(&mut self, mut a: Active, end: Step) {
        match end {
            Step::Ends { full } => {
                let _ = a.job.events.send(Event::Done { reused: a.reused, full });
            }
            Step::Broke => {
                let _ = a.job.events.send(Event::Failed("the model failed on this request".into()));
                return; // its cache may be half written
            }
            Step::Left | Step::Goes => {}
        }
        a.ids.truncate(a.read);
        if let Some(cache) = a.cache.take().filter(|_| !a.ids.is_empty()) {
            self.kept.push_back(Kept { user: a.job.user, ids: a.ids, cache, cap: a.cap });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pythia_core::{config::Cfg, generate::generate, model::Model};
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

    fn model() -> Model {
        let cfg = r#"{"hidden_size":64,"intermediate_size":128,"num_hidden_layers":3,"num_attention_heads":4,"num_key_value_heads":2,"vocab_size":97,"max_position_embeddings":4096}"#;
        Model::random(Cfg::from_json(cfg).unwrap(), 7)
    }
    const TOKEN: usize = 3 * 2 * 32 * 4;
    fn limits(slots: usize) -> Limits {
        Limits { slots, queue: 64, cache_bytes: 64 << 20 }
    }
    fn sampler() -> Sampler {
        Sampler { temperature: 0.7, ..Default::default() }
    }
    fn ask(s: &Scheduler, user: &str, prompt: &[u32], max: usize, seed: u64) -> (Result<(), Refused>, UnboundedReceiver<Event>) {
        let (tx, rx) = unbounded_channel();
        (s.submit(Job { user: user.into(), prompt: prompt.to_vec(), max, sampler: sampler(), seed, stop: vec![], events: tx }), rx)
    }
    fn answer(mut rx: UnboundedReceiver<Event>) -> (Vec<u32>, usize) {
        let mut out = vec![];
        loop {
            match rx.blocking_recv() {
                Some(Event::Token(t)) => out.push(t),
                Some(Event::Done { reused, .. }) => return (out, reused),
                x => panic!("{x:?}"),
            }
        }
    }
    fn wait(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed().as_secs() < 20, "never happened: {what}");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn answers_made_together_are_the_ones_made_alone() {
        let s = Scheduler::start(Engine::cpu(model()), limits(4));
        let prompts: Vec<Vec<u32>> = (0..6u32).map(|i| (0..40 + i * 130).map(|j| (j * 31 + i) % 97).collect()).collect();
        let got: Vec<_> = prompts.iter().enumerate().map(|(i, p)| ask(&s, &format!("u{i}"), p, 30, i as u64)).collect();
        for (i, (r, rx)) in got.into_iter().enumerate() {
            assert_eq!(r, Ok(()));
            assert_eq!(answer(rx).0, generate(&mut model(), &prompts[i], 30, &sampler(), i as u64, &[], |_| true), "answer {i}");
        }
    }

    #[test]
    fn a_kept_conversation_is_only_for_its_user() {
        let s = Scheduler::start(Engine::cpu(model()), limits(2));
        let mut talk: Vec<u32> = (0..600).map(|i| i * 31 % 97).collect();
        let (a, _) = answer(ask(&s, "ann", &talk, 20, 1).1);
        talk.extend(&a);
        talk.extend([5, 6, 7]);
        let (other, reused) = answer(ask(&s, "bob", &talk, 20, 2).1);
        assert_eq!(reused, 0, "another user must not learn what somebody else asked");
        let (same, reused) = answer(ask(&s, "ann", &talk, 20, 2).1);
        assert!(reused >= 600);
        assert_eq!(same, other);
    }

    #[test]
    fn a_flood_from_one_user_does_not_hold_up_another() {
        let s = Scheduler::start(Engine::cpu(model()), limits(1));
        let flood: Vec<_> = (0..8).map(|i| ask(&s, "ann", &[1, 2, 3], 300, i).1).collect();
        wait("the first one starts", || s.load().active == 1);
        let bob = ask(&s, "bob", &[4, 5, 6], 5, 0).1;
        answer(bob);
        assert!(s.load().waiting >= 5, "bob waited for the whole flood: {:?}", s.load());
        drop(flood);
    }

    #[test]
    fn leaving_frees_the_place() {
        let s = Scheduler::start(Engine::cpu(model()), limits(1));
        let mut long = ask(&s, "ann", &[1, 2, 3], 4000, 0).1;
        assert!(matches!(long.blocking_recv(), Some(Event::Token(_))));
        let waiting = ask(&s, "ann", &[1, 2, 3], 4000, 0).1;
        drop((long, waiting));
        assert_eq!(answer(ask(&s, "bob", &[4], 5, 0).1).0.len(), 5);
        assert!(s.load().tokens < 4000);
    }

    #[test]
    fn a_full_queue_and_too_large_a_question_are_refused() {
        let s = Scheduler::start(Engine::cpu(model()), Limits { slots: 1, queue: 2, cache_bytes: 1024 * TOKEN });
        assert_eq!(ask(&s, "a", &[1; 900], 200, 0).0, Err(Refused::TooLarge { need: 1280 * TOKEN, have: 1024 * TOKEN }));
        let first = ask(&s, "a", &[1], 900, 0);
        wait("it starts", || s.load().active == 1);
        let rest: Vec<_> = (0..3).map(|i| ask(&s, "a", &[1], 5, i)).collect();
        assert_eq!(rest[0].0, Ok(()));
        assert_eq!(rest[1].0, Ok(()));
        assert_eq!(rest[2].0, Err(Refused::Busy));
        drop(first);
    }

    #[test]
    fn memory_stays_under_its_limit() {
        let have = 1024 * TOKEN;
        let s = Scheduler::start(Engine::cpu(model()), Limits { slots: 4, queue: 64, cache_bytes: have });
        let all: Vec<_> = (0..12u32).map(|i| ask(&s, &format!("u{}", i % 3), &[i, i + 1, i + 2], 300, 0).1).collect();
        for rx in all {
            assert_eq!(answer(rx).0.len(), 300);
            assert!(s.load().cache_bytes <= have, "{:?}", s.load());
        }
        wait("all done", || s.load().active == 0);
        assert_eq!(s.load().kept, 2);
    }

    #[test]
    fn a_broken_request_breaks_nothing_else() {
        let s = Scheduler::start(Engine::cpu(model()), limits(2));
        let good = ask(&s, "a", &[1, 2], 50, 0).1;
        let mut bad = ask(&s, "b", &[96, 5000], 50, 0).1; // no such token
        assert!(matches!(bad.blocking_recv(), Some(Event::Failed(_))));
        assert_eq!(answer(good).0.len(), 50);
        assert!(s.is_up());
    }
}
