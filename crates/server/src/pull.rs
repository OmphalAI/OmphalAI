//! Models from Hugging Face, into `models/`. A file is only given its name once it is complete.
use pythia_core::io;
use serde_json::Value as J;
use std::{
    fs,
    path::{Path, PathBuf},
};
#[cfg(feature = "download")]
use std::{
    io::{Read, Write},
    sync::Arc,
    time::{Duration, Instant},
};

fn is_repo(s: &str) -> bool {
    let ok = |p: &str| !p.is_empty() && !p.starts_with('.') && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    s.split('/').count() == 2 && s.split('/').all(ok)
}

/// A folder, or a Hugging Face name such as `Qwen/Qwen2.5-0.5B-Instruct`, downloaded the first time.
pub fn resolve(model: &str, models: &Path) -> Result<PathBuf, String> {
    let p = PathBuf::from(model);
    if p.join("config.json").exists() {
        return Ok(p);
    }
    if !is_repo(model) {
        return Err(format!("{model}: no model there (a folder with config.json), and not a Hugging Face name like Qwen/Qwen2.5-0.5B-Instruct"));
    }
    let dir = models.join(model.replace('/', "--"));
    if !dir.join("config.json").exists() || !io::weight_files(&dir)?.iter().all(|f| f.exists()) {
        println!("downloading {model} from Hugging Face");
        pull(model, &dir)?;
    }
    Ok(dir)
}

#[cfg(not(feature = "download"))]
fn pull(repo: &str, _: &Path) -> Result<(), String> {
    Err(format!("{repo}: this build cannot download models; give it a folder with the model"))
}

#[cfg(feature = "download")]
fn pull(repo: &str, dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tls = native_tls::TlsConnector::new().map_err(|e| format!("TLS: {e}"))?;
    let web = ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(60)).build();
    let main = |f: &str| format!("{repo}/resolve/main/{f}");
    let must = |found: bool, f: &str| if found { Ok(()) } else { Err(format!("{repo} has no {f}")) };
    for f in ["tokenizer_config.json", "chat_template.jinja"] {
        get(&web, &main(f), &dir.join(f))?;
    }
    must(get(&web, &main("tokenizer.json"), &dir.join("tokenizer.json"))?, "tokenizer.json")?;
    if let Some(light) = io::light(repo) {
        must(get(&web, light, &dir.join("model.gguf"))?, "4-bit weights")?;
    } else if get(&web, &main("model.safetensors.index.json"), &dir.join("model.safetensors.index.json"))? {
        for p in io::weight_files(dir)? {
            let f = p.file_name().and_then(|f| f.to_str()).ok_or("a weight file without a name")?;
            // the index comes from the internet: its names must stay in this folder
            if p.parent() != Some(dir) {
                return Err(format!("{repo}: strange file name {}", p.display()));
            }
            must(get(&web, &main(f), &p)?, f)?;
        }
    } else {
        must(get(&web, &main("model.safetensors"), &dir.join("model.safetensors"))?, "model.safetensors")?;
    }
    // last, because its presence says that the model is there
    must(get(&web, &main("config.json"), &dir.join("config.json"))?, "config.json")
}

/// Download one file; false when it does not exist there.
#[cfg(feature = "download")]
fn get(web: &ureq::Agent, path: &str, to: &Path) -> Result<bool, String> {
    if to.exists() {
        return Ok(true);
    }
    let mut req = web.get(&format!("https://huggingface.co/{path}"));
    if let Ok(t) = std::env::var("HF_TOKEN") {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    let name = to.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let r = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => return Ok(false),
        Err(ureq::Error::Status(c @ (401 | 403), _)) => return Err(format!("{path}: refused ({c}). Wrong name, or a model that needs HF_TOKEN")),
        Err(e) => return Err(format!("{path}: {e}")),
    };
    let total: Option<u64> = r.header("Content-Length").and_then(|n| n.parse().ok());
    let part = to.with_file_name(format!("{name}.part"));
    let err = |e: std::io::Error| format!("{name}: {e}");
    let (mut from, mut file) = (r.into_reader(), fs::File::create(&part).map_err(err)?);
    let (mut buf, mut done, mut said) = (vec![0u8; 1 << 20], 0u64, Instant::now());
    loop {
        let n = from.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(err)?;
        done += n as u64;
        if said.elapsed() > Duration::from_secs(5) {
            println!("  {name}: {} of {} MB", done >> 20, total.map_or("?".into(), |t| (t >> 20).to_string()));
            said = Instant::now();
        }
    }
    file.sync_all().map_err(err)?;
    drop(file);
    if total.is_some_and(|t| t != done) {
        return Err(format!("{name}: the download was cut short; run it again"));
    }
    fs::rename(&part, to).map_err(err)?;
    println!("  {name}: done");
    Ok(true)
}

/// Does the model answer in conversations? Only for a hint at the start.
pub fn is_base(dir: &Path) -> bool {
    let cfg: J = fs::read_to_string(dir.join("tokenizer_config.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    cfg["chat_template"].is_null() && !dir.join("chat_template.jinja").exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert!(is_repo("Qwen/Qwen2.5-0.5B-Instruct"));
        for n in ["Qwen", "../x", "a/b/c", "a/..", "/b", "a/b?c", "C:\\x/y"] {
            assert!(!is_repo(n), "{n}");
        }
    }
}
