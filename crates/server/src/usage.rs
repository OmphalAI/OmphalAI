//! What each user used today, and whether they may ask for more. Days are UTC days. The counts are in
//! `usage.json`, so a restart does not give a day's tokens again.
use crate::keys::{now, write_file, Key};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Count {
    pub day: u64,
    pub requests: u64,
    pub prompt_tokens: u64,
    pub answer_tokens: u64,
}
impl Count {
    fn tokens(&self) -> u64 {
        self.prompt_tokens + self.answer_tokens
    }
}

#[derive(Default)]
struct Live {
    /// tokens promised to requests in progress
    held: u64,
    running: u32,
    recent: VecDeque<Instant>,
}
#[derive(Default)]
struct State {
    count: BTreeMap<String, Count>,
    live: HashMap<String, Live>,
    changed: bool,
}

pub struct Usage {
    path: PathBuf,
    state: Mutex<State>,
}

#[derive(Debug, PartialEq)]
pub enum Over {
    Minute { limit: u32, wait: u64 },
    Parallel(u32),
    Day(u64),
}

const MINUTE: Duration = Duration::from_secs(60);
fn today() -> u64 {
    now() / 86400
}

impl Usage {
    pub fn open(path: PathBuf) -> Result<Arc<Usage>, String> {
        let count = match fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Arc::new(Usage { path, state: Mutex::new(State { count, ..Default::default() }) }))
    }
    /// Counts that are only in memory, for visitors: their addresses are never written down.
    pub fn memory() -> Arc<Usage> {
        Arc::new(Usage { path: PathBuf::new(), state: Mutex::default() })
    }
    /// Forget whoever has nothing left to count.
    pub fn tidy(&self) {
        let (mut s, day) = (self.lock(), today());
        s.count.retain(|_, c| c.day == day && c.requests > 0);
        s.live.retain(|_, l| l.running > 0 || l.recent.back().is_some_and(|t| t.elapsed() < MINUTE));
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// May this request run? Its tokens are set aside until the permit is dropped, so that several
    /// requests at once cannot pass a limit together. The permit says how long the answer may be.
    pub fn begin(self: &Arc<Self>, key: &Key, prompt: usize, max: usize) -> Result<Permit, Over> {
        let mut s = self.lock();
        let s = &mut *s;
        let c = s.count.entry(key.name.clone()).or_default();
        if c.day != today() {
            *c = Count { day: today(), ..Default::default() };
        }
        let l = s.live.entry(key.name.clone()).or_default();
        while l.recent.front().is_some_and(|t| t.elapsed() >= MINUTE) {
            l.recent.pop_front();
        }
        if let Some(limit) = key.per_minute.filter(|&n| l.recent.len() >= n as usize) {
            let wait = l.recent.front().map_or(60, |t| MINUTE.saturating_sub(t.elapsed()).as_secs() + 1);
            return Err(Over::Minute { limit, wait });
        }
        if let Some(n) = key.parallel.filter(|&n| l.running >= n) {
            return Err(Over::Parallel(n));
        }
        let mut max = max as u64;
        if let Some(limit) = key.per_day {
            let left = limit.saturating_sub(c.tokens() + l.held + prompt as u64);
            if left == 0 {
                return Err(Over::Day(limit));
            }
            max = max.min(left);
        }
        if key.per_minute.is_some() {
            l.recent.push_back(Instant::now());
        }
        let held = prompt as u64 + max;
        l.held += held;
        l.running += 1;
        Ok(Permit { usage: self.clone(), user: key.name.clone(), held, max: max as usize, prompt: prompt as u64, started: false, made: 0 })
    }

    /// Today's counts, of one user or of all.
    pub fn today(&self, only: Option<&str>) -> Vec<(String, Count)> {
        let day = today();
        self.lock().count.iter().filter(|(n, c)| c.day == day && only.is_none_or(|o| o == *n)).map(|(n, c)| (n.clone(), c.clone())).collect()
    }

    /// Write the counts if they changed.
    pub fn save(&self) -> Result<(), String> {
        let text = {
            let mut s = self.lock();
            if !s.changed {
                return Ok(());
            }
            s.changed = false;
            serde_json::to_string_pretty(&s.count).expect("counts are plain data")
        };
        write_file(&self.path, &text).inspect_err(|_| self.lock().changed = true)
    }
}

/// The right to one answer. Dropped at its end, however it ends: only what was really used is counted.
pub struct Permit {
    usage: Arc<Usage>,
    user: String,
    held: u64,
    pub max: usize,
    prompt: u64,
    /// the model has read the question
    pub started: bool,
    pub made: u64,
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut s = self.usage.lock();
        if let Some(l) = s.live.get_mut(&self.user) {
            l.held -= self.held;
            l.running -= 1;
        }
        if !self.started {
            return;
        }
        let c = s.count.entry(self.user.clone()).or_default();
        if c.day != today() {
            *c = Count { day: today(), ..Default::default() };
        }
        c.requests += 1;
        c.prompt_tokens += self.prompt;
        c.answer_tokens += self.made;
        s.changed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::tests::{dir, named};

    #[test]
    fn a_day_limit_holds_for_requests_at_once_and_after_a_restart() {
        let p = dir("usage").join("usage.json");
        let u = Usage::open(p.clone()).unwrap();
        let k = Key { per_day: Some(100), ..named("ann") };
        let mut a = u.begin(&k, 20, 50).ok().unwrap();
        let b = u.begin(&k, 20, 50).ok().unwrap();
        assert_eq!((a.max, b.max), (50, 10), "the second gets what is left");
        assert_eq!(u.begin(&k, 5, 5).err(), Some(Over::Day(100)));
        (a.started, a.made) = (true, 30);
        drop((a, b)); // b never started: free
        let got = u.today(Some("ann"));
        assert_eq!((got[0].1.requests, got[0].1.prompt_tokens, got[0].1.answer_tokens), (1, 20, 30));
        u.save().unwrap();
        let u = Usage::open(p).unwrap();
        assert_eq!(u.begin(&k, 20, 500).ok().unwrap().max, 30);
        assert!(u.today(Some("bob")).is_empty());
    }

    #[test]
    fn minute_and_parallel_limits() {
        let u = Usage::open(dir("minute").join("usage.json")).unwrap();
        let k = Key { per_minute: Some(2), ..named("ann") };
        drop(u.begin(&k, 1, 1).ok().unwrap());
        drop(u.begin(&k, 1, 1).ok().unwrap());
        assert!(matches!(u.begin(&k, 1, 1).err(), Some(Over::Minute { limit: 2, wait: 1..=61 })));
        let k = Key { parallel: Some(1), ..named("bob") };
        let one = u.begin(&k, 1, 1).ok().unwrap();
        assert_eq!(u.begin(&k, 1, 1).err(), Some(Over::Parallel(1)));
        drop(one);
        assert!(u.begin(&k, 1, 1).is_ok());
    }
}
