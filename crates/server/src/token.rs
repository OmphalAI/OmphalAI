//! The ticker and contract address of the token, shown on the page once posted. An admin posts it at /admin; it is kept in `token.json`.
use crate::keys::{now, write_file};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, sync::Mutex};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Token {
    /// none until one is posted
    pub address: Option<String>,
    #[serde(default)]
    pub ticker: Option<String>,
    #[serde(default)]
    pub updated: u64,
}

pub struct Posted {
    path: PathBuf,
    now: Mutex<Token>,
}
impl Posted {
    pub fn open(path: PathBuf) -> Result<Posted, String> {
        let t = match fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Token::default(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Posted { path, now: Mutex::new(t) })
    }
    pub fn get(&self) -> Token {
        self.now.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// The page changes only once the file is written.
    pub fn set(&self, posted: Option<(String, String)>) -> Result<Token, String> {
        let mut g = self.now.lock().unwrap_or_else(|e| e.into_inner());
        let (address, ticker) = posted.unzip();
        let t = Token { address, ticker, updated: now() };
        write_file(&self.path, &serde_json::to_string_pretty(&t).expect("plain data"))?;
        *g = t.clone();
        Ok(t)
    }
}

/// 1 to 12 capital letters and digits.
pub fn is_ticker(s: &str) -> bool {
    (1..=12).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// An address on Robinhood Chain: 0x and 40 hexadecimal digits, and not the empty address.
pub fn is_address(s: &str) -> bool {
    s.strip_prefix("0x").is_some_and(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()) && h.bytes().any(|b| b != b'0'))
}
