//! `omphalai`: a private AI server for several users, on the Pythia engine.
mod api;
mod engine;
mod keys;
mod pull;
mod sched;
mod text;
mod token;
mod tools;
mod usage;

use engine::Engine;
use pythia_core::{chat::ChatTemplate, io};
use pythia_gpu::{GpuModel, WFmt};
use sched::{Limits, Scheduler};
use std::{
    collections::HashMap,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const HELP: &str = "A private AI server for several users.

  omphalai serve <model>          answer on http://localhost:8080 (API: /v1, status page: /)
  omphalai keys add <name>        make a key for a person or an app; it is shown once
  omphalai keys list
  omphalai keys remove <name>
  omphalai pull <model>           download a model without starting

  <model> is a folder, or a Hugging Face name such as Qwen/Qwen2.5-1.5B-Instruct

SERVE
  --gpu | --cpu        where to run (default: the graphics card, for models of 50M weights or more)
  --weights q8         how weights are kept on the graphics card: q8, q4, f16 or f32
  --adapter DIR        a LoRA adapter trained with Pythia or PEFT
  --slots 4            answers in progress at the same time
  --queue 64           requests that may wait
  --cache-mb 1024      memory for conversations
  --port 8080
  --host 127.0.0.1     another address opens the server to the network, and needs at least one key
  --allow-host NAME    also answer to this host name, for a tunnel or a proxy (comma-separated)
  --guests             with --allow-host: visitors may try the model without a key, 5 short questions a minute each
  --name NAME          the model's name in the API

KEYS ADD
  --per-minute N       requests a minute      --per-day N    tokens a day (UTC)
  --parallel N         requests at once       --admin        sees everybody's usage

BOTH
  --data DIR           where keys and usage are kept (default: data)
  --models DIR         where models are kept (default: models)";

type Res<T> = Result<T, String>;

struct Args {
    words: Vec<String>,
    options: HashMap<String, String>,
}
impl Args {
    fn read(args: impl Iterator<Item = String>, flags: &[&str], valued: &[&str]) -> Res<Args> {
        let (mut words, mut options, mut it) = (vec![], HashMap::new(), args);
        while let Some(a) = it.next() {
            let Some(k) = a.strip_prefix("--") else {
                words.push(a);
                continue;
            };
            let (k, inline) = k.split_once('=').map_or((k, None), |(k, v)| (k, Some(v.to_string())));
            let v = if flags.contains(&k) {
                String::new()
            } else if valued.contains(&k) {
                inline.or_else(|| it.next()).ok_or(format!("--{k} needs a value"))?
            } else {
                return Err(format!("unknown option --{k}; see omphalai help"));
            };
            options.insert(k.to_string(), v);
        }
        Ok(Args { words, options })
    }
    fn has(&self, k: &str) -> bool {
        self.options.contains_key(k)
    }
    fn text(&self, k: &str) -> Option<&str> {
        self.options.get(k).map(|s| s.as_str())
    }
    fn number<T: std::str::FromStr>(&self, k: &str) -> Res<Option<T>> {
        self.text(k).map(|v| v.parse().map_err(|_| format!("--{k}: {v} is not a number it can take"))).transpose()
    }
    fn at_least_one(&self, k: &str, default: usize) -> Res<usize> {
        match self.number(k)?.unwrap_or(default) {
            0 => Err(format!("--{k} must be at least 1")),
            n => Ok(n),
        }
    }
    fn word(&self, i: usize, what: &str) -> Res<&str> {
        self.words.get(i).map(|s| s.as_str()).ok_or(format!("{what} is missing; see omphalai help"))
    }
}

fn main() {
    let args = Args::read(
        std::env::args().skip(1),
        &["gpu", "cpu", "admin", "guests", "help", "version"],
        &["weights", "adapter", "slots", "queue", "cache-mb", "port", "host", "allow-host", "name", "per-minute", "per-day", "parallel", "data", "models"],
    );
    if let Err(e) = args.and_then(|a| run(&a)) {
        eprintln!("error: {e}");
        std::process::exit(1)
    }
}

fn run(a: &Args) -> Res<()> {
    if a.has("version") {
        println!("omphalai {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let data = PathBuf::from(a.text("data").unwrap_or("data"));
    let models = PathBuf::from(a.text("models").unwrap_or("models"));
    let file = data.join("keys.json");
    match a.words.first().map(|s| s.as_str()).unwrap_or("help") {
        _ if a.has("help") => println!("{HELP}"),
        "help" => println!("{HELP}"),
        "serve" => return serve(a, &data, &models),
        "pull" => println!("ready: {}", pull::resolve(a.word(1, "the model")?, &models)?.display()),
        "keys" => match a.word(1, "add, list or remove")? {
            "add" => {
                let key = keys::Key {
                    name: a.word(2, "a name")?.into(), admin: a.has("admin"), per_minute: a.number("per-minute")?, per_day: a.number("per-day")?, parallel: a.number("parallel")?, ..keys::Key::local()
                };
                let secret = keys::add(&file, key)?;
                println!("{secret}"); // alone, so that a script can read it
                eprintln!("This is the only time this key is shown. It works at once, also on a server that is running.");
            }
            "remove" => {
                keys::remove(&file, a.word(2, "a name")?)?;
                println!("removed");
            }
            "list" => {
                let all = keys::read(&file)?;
                if all.is_empty() {
                    println!("no keys yet: only this computer can use the server")
                }
                let n = |x: Option<u64>| x.map_or("no limit".to_string(), |x| x.to_string());
                for k in all {
                    println!("{}{}  ·  a minute: {}  ·  tokens a day: {}  ·  at once: {}", k.name, if k.admin { " (admin)" } else { "" }, n(k.per_minute.map(u64::from)), n(k.per_day), n(k.parallel.map(u64::from)));
                }
            }
            x => return Err(format!("keys {x}: it is add, list or remove")),
        },
        x => return Err(format!("unknown command {x}\n\n{HELP}")),
    }
    Ok(())
}

/// The model, where it runs best, and a line that says where that is.
fn load(a: &Args, dir: &Path) -> Res<(Engine, pythia_core::tokenizer::Tokenizer, Vec<u32>, String)> {
    let fmt = WFmt::parse(a.text("weights").unwrap_or("q8")).ok_or("--weights is q8, q4, f16 or f32")?;
    if a.has("gpu") && a.has("cpu") {
        return Err("choose --gpu or --cpu".into());
    }
    let (mut m, tok) = io::load_dir_lazy(dir)?;
    if let Some(d) = a.text("adapter") {
        io::load_adapter_dir(&mut m, Path::new(d))?;
    }
    let eos = m.cfg.eos.clone();
    let gpu = a.has("gpu") || !a.has("cpu") && m.n_params() >= 50_000_000 && pythia_gpu::probe().is_ok_and(|g| g.kind == "discrete");
    if gpu {
        let g = GpuModel::new(&mut m, fmt)?;
        let device = format!("{} ({}), weights {}, {} MB", g.g.name, g.g.backend, fmt.tag(), g.vram >> 20);
        return Ok((Engine::gpu(g), tok, eos, device));
    }
    m.quicken()?;
    let n = std::thread::available_parallelism().map_or(1, |n| n.get());
    let device = format!("processor, {n} thread{}", if n == 1 { "" } else { "s" });
    Ok((Engine::cpu(m), tok, eos, device))
}

fn serve(a: &Args, data: &Path, models: &Path) -> Res<()> {
    let model = a.word(1, "the model")?;
    let limits = Limits { slots: a.at_least_one("slots", 4)?, queue: a.at_least_one("queue", 64)?, cache_bytes: a.at_least_one("cache-mb", 1024)? << 20 };
    let port: u16 = a.number("port")?.unwrap_or(8080);
    let host = match a.text("host").unwrap_or("127.0.0.1") {
        "localhost" => "127.0.0.1",
        h => h,
    };
    let ip: IpAddr = host.parse().map_err(|_| format!("--host {host}: an address such as 0.0.0.0 or 192.168.1.10"))?;
    let keys = keys::Keyring::open(data.join("keys.json"))?;
    let usage = usage::Usage::open(data.join("usage.json"))?;
    let token = token::Posted::open(data.join("token.json"))?;
    let local = ip.is_loopback();
    // a tunnel or a proxy brings other people here just as another address does
    let public = !local || a.has("allow-host");
    if public && keys.is_empty() {
        return Err("a server open to others needs a key first: omphalai keys add NAME".into());
    }
    if a.has("guests") && !(local && a.has("allow-host")) {
        return Err("--guests is for a server behind a proxy, which tells the visitors apart: use it with --allow-host".into());
    }
    let guests = a.has("guests").then(usage::Usage::memory);
    let hosts = local.then(|| {
        let more = a.text("allow-host").unwrap_or("").split(',').map(|h| h.trim().to_ascii_lowercase()).filter(|h| !h.is_empty());
        ["localhost", "127.0.0.1", "[::1]"].into_iter().map(String::from).chain(more).collect()
    });

    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    // before the model, which takes a while: a port in use is known at once
    let listener = rt.block_on(tokio::net::TcpListener::bind((ip, port))).map_err(|e| format!("{ip}:{port}: {e}. Try another --port"))?;
    let port = listener.local_addr().map_or(port, |a| a.port());
    // Windows tries `localhost` on IPv6 first, and waits two seconds before it tries the other address
    let mut listeners = vec![listener];
    if ip == IpAddr::from([127, 0, 0, 1]) {
        listeners.extend(rt.block_on(tokio::net::TcpListener::bind(("::1", port))).ok());
    }

    let dir = pull::resolve(model, models)?;
    let name = a.text("name").map(String::from).unwrap_or_else(|| {
        let last = dir.file_name().and_then(|n| n.to_str()).unwrap_or("model");
        last.rsplit("--").next().unwrap_or(last).to_string()
    });
    println!("opening {name}");
    let (engine, tok, eos, device) = load(a, &dir)?;
    let template = ChatTemplate::from_dir(&dir)?;
    if pull::is_base(&dir) {
        println!("note: this model has no chat template; only /v1/completions will work");
    }
    let app = Arc::new(api::App {
        name, device, tok, template, eos, sched: Scheduler::start(engine, limits), keys, usage: usage.clone(), token, hosts, open: !public, guests: guests.clone(), since: Instant::now(),
    });
    println!("{} is ready on {}\n  status page     http://localhost:{port}\n  for other apps  http://localhost:{port}/v1", app.name, app.device);
    if !public && app.keys.is_empty() {
        println!("  no keys yet: anybody on this computer can use it");
    }

    rt.block_on(async {
        let u = usage.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if let Some(g) = &guests {
                    g.tidy();
                }
                let u = u.clone();
                if let Ok(Err(e)) = tokio::task::spawn_blocking(move || u.save()).await {
                    eprintln!("error: usage is not saved: {e}");
                }
            }
        });
        let (tx, mut stop) = tokio::sync::watch::channel(0u64); // seconds left to answers in progress
        let mut servers = tokio::task::JoinSet::new();
        for l in listeners {
            let (router, mut stop) = (api::router(app.clone()), tx.subscribe());
            servers.spawn(async move {
                axum::serve(l, router)
                    .with_graceful_shutdown(async move {
                        let _ = stop.wait_for(|x| *x > 0).await;
                    })
                    .await
            });
        }
        tokio::spawn(async move {
            let secs = asked_to_stop().await;
            println!("stopping; answers in progress have {secs} seconds");
            let _ = tx.send(secs);
            std::future::pending::<()>().await // keeps `tx`: dropping it would look like a stop
        });
        let all = async {
            while let Some(r) = servers.join_next().await {
                r.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
            }
            Ok(())
        };
        tokio::select! {
            r = all => r,
            _ = async { let secs = stop.wait_for(|x| *x > 0).await.map_or(0, |s| *s); tokio::time::sleep(Duration::from_secs(secs)).await } => Ok::<(), String>(()),
        }
    })?;
    app.sched.stop();
    rt.shutdown_timeout(Duration::from_secs(1));
    usage.save()
}

/// Ctrl+C, or the window being closed; how many seconds there are then to finish.
#[cfg(windows)]
async fn asked_to_stop() -> u64 {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};
    let (Ok(mut c), Ok(mut brk), Ok(mut close)) = (ctrl_c(), ctrl_break(), ctrl_close()) else { return std::future::pending().await };
    tokio::select! {
        _ = c.recv() => 10,
        _ = brk.recv() => 10,
        _ = close.recv() => 3, // Windows ends the program itself after five
    }
}
#[cfg(not(windows))]
async fn asked_to_stop() -> u64 {
    match tokio::signal::ctrl_c().await {
        Ok(()) => 10,
        Err(_) => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(s: &str) -> Res<Args> {
        Args::read(s.split_whitespace().map(String::from), &["gpu"], &["port", "slots"])
    }
    #[test]
    fn options() {
        let a = read("serve --gpu m --port 81 --slots=2").unwrap();
        assert_eq!(a.words, ["serve", "m"], "a flag does not swallow the word after it");
        assert_eq!((a.number::<u16>("port"), a.at_least_one("slots", 4)), (Ok(Some(81)), Ok(2)));
        assert!(read("serve --prot 81").is_err() && read("serve --port").is_err());
        assert!(read("--port 99999").unwrap().number::<u16>("port").is_err() && read("--slots 0").unwrap().at_least_one("slots", 4).is_err());
    }
}
