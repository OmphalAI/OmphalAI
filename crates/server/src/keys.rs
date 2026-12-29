//! Who may use the server: one key per person or app, in `keys.json`. Only a hash of each key is kept;
//! the key itself is shown once, when it is made. The file is read again when it changes, so keys can
//! be added and removed while the server runs.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub name: String,
    pub hash: String,
    /// sees everybody's usage on the status page
    #[serde(default)]
    pub admin: bool,
    /// requests a minute
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_minute: Option<u32>,
    /// tokens a day, questions and answers together
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_day: Option<u64>,
    /// requests at the same time
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel: Option<u32>,
    #[serde(default)]
    pub created: u64,
}
/// The name under which everybody without a key is counted, with --guests.
pub const GUESTS: &str = "guests";
impl Key {
    /// All visitors without a key together: they leave room for those who have one.
    pub fn guests() -> Key {
        Key { name: GUESTS.into(), admin: false, per_day: Some(300_000), parallel: Some(2), ..Key::local() }
    }
    /// One visitor without a key, known by address only while the server runs.
    pub fn visitor(address: String) -> Key {
        Key { name: address, admin: false, per_minute: Some(5), per_day: Some(8_000), parallel: Some(1), ..Key::local() }
    }
    /// Whoever sits at this computer, while there are no keys.
    pub fn local() -> Key {
        Key { name: "local".into(), hash: String::new(), admin: true, per_minute: None, per_day: None, parallel: None, created: 0 }
    }
}

fn hash(secret: &str) -> String {
    Sha256::digest(secret.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Write a file whole or not at all.
pub fn write_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text).and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn read(path: &Path) -> Result<Vec<Key>, String> {
    match fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}
fn write(path: &Path, keys: &[Key]) -> Result<(), String> {
    write_file(path, &serde_json::to_string_pretty(keys).expect("keys are plain data"))
}

/// Add a key and return the secret, which is not kept anywhere.
pub fn add(path: &Path, mut key: Key) -> Result<String, String> {
    let ok = |c: char| c.is_alphanumeric() || "-_.@ ".contains(c);
    if key.name.trim() != key.name || key.name.is_empty() || key.name.chars().count() > 64 || !key.name.chars().all(ok) {
        return Err("a name has 1 to 64 letters, digits, spaces or - _ . @".into());
    }
    if key.name == GUESTS {
        return Err(format!("{GUESTS} is the name for visitors without a key; choose another"));
    }
    if [key.per_minute, key.parallel].contains(&Some(0)) || key.per_day == Some(0) {
        return Err("a limit must be at least 1; leave it out for no limit".into());
    }
    let mut keys = read(path)?;
    if keys.iter().any(|k| k.name == key.name) {
        return Err(format!("there is already a key named {}", key.name));
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| format!("no random numbers: {e}"))?;
    let secret = format!("ps-{}", raw.iter().map(|b| format!("{b:02x}")).collect::<String>());
    (key.hash, key.created) = (hash(&secret), now());
    keys.push(key);
    write(path, &keys)?;
    Ok(secret)
}

pub fn remove(path: &Path, name: &str) -> Result<(), String> {
    let mut keys = read(path)?;
    let n = keys.len();
    keys.retain(|k| k.name != name);
    if keys.len() == n {
        return Err(format!("there is no key named {name}"));
    }
    write(path, &keys)
}

type Stamp = Option<(SystemTime, u64)>;
fn stamp(path: &Path) -> Stamp {
    fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())))
}

pub struct Keyring {
    path: PathBuf,
    now: Mutex<(Stamp, Vec<Key>)>,
}
impl Keyring {
    pub fn open(path: PathBuf) -> Result<Keyring, String> {
        let (at, keys) = (stamp(&path), read(&path)?);
        Ok(Keyring { path, now: Mutex::new((at, keys)) })
    }
    fn with<T>(&self, f: impl FnOnce(&[Key]) -> T) -> T {
        let mut g = self.now.lock().unwrap_or_else(|e| e.into_inner());
        let at = stamp(&self.path);
        if at != g.0 {
            g.0 = at;
            // a damaged file must not lock everybody out, nor let everybody in
            match read(&self.path) {
                Ok(k) => g.1 = k,
                Err(e) => eprintln!("error: {e}; the keys from before stay in use"),
            }
        }
        f(&g.1)
    }
    pub fn is_empty(&self) -> bool {
        self.with(|k| k.is_empty())
    }
    pub fn find(&self, secret: &str) -> Option<Key> {
        let h = hash(secret);
        self.with(|k| k.iter().find(|k| k.hash == h).cloned())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("omphalai-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    pub fn named(name: &str) -> Key {
        Key { name: name.into(), admin: false, ..Key::local() }
    }

    #[test]
    fn keys_come_and_go_while_the_server_runs() {
        let p = dir("keys").join("keys.json");
        let ring = Keyring::open(p.clone()).unwrap();
        assert!(ring.is_empty());
        let ann = add(&p, named("ann")).unwrap();
        let bob = add(&p, named("bob")).unwrap();
        assert!(!fs::read_to_string(&p).unwrap().contains(&ann), "the key itself is not kept");
        assert_eq!(ring.find(&ann).unwrap().name, "ann");
        assert!(ring.find("").is_none() && ring.find("ps-1").is_none());
        assert!(add(&p, named("ann")).is_err() && add(&p, named("")).is_err() && add(&p, named("a\nb")).is_err());
        remove(&p, "ann").unwrap();
        assert!(ring.find(&ann).is_none());
        assert_eq!(ring.find(&bob).unwrap().name, "bob");
        assert!(remove(&p, "ann").is_err());
    }

    #[test]
    fn a_damaged_file_changes_nothing() {
        let p = dir("damaged").join("keys.json");
        let ann = add(&p, named("ann")).unwrap();
        let ring = Keyring::open(p.clone()).unwrap();
        fs::write(&p, "[{").unwrap();
        assert!(ring.find(&ann).is_some());
        assert!(!ring.is_empty());
        assert!(Keyring::open(p).is_err(), "at the start it is an error");
    }
}
