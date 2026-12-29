//! The HTTP side: OpenAI's chat completions and completions, the list of models, and a status page.
//! What this server cannot do is refused with a clear message, never ignored in silence.
use crate::{
    keys::{now, Key, Keyring, GUESTS},
    sched::{Event, Job, Refused, Scheduler},
    text::Writer,
    token::{is_address, is_ticker, Posted, Token},
    tools,
    usage::{Over, Permit, Usage},
};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{self, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use pythia_core::{chat::ChatTemplate, generate::Sampler, tokenizer::Tokenizer};
use serde_json::{json, Value as J};
use std::{convert::Infallible, sync::Arc, time::Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio_stream::{wrappers::UnboundedReceiverStream, StreamExt};

const MAX_BODY: usize = 8 << 20;
const DEFAULT_MAX: usize = 1024;

pub struct App {
    pub name: String,
    pub device: String,
    pub tok: Tokenizer,
    pub template: Option<ChatTemplate>,
    pub eos: Vec<u32>,
    pub sched: Scheduler,
    pub keys: Keyring,
    pub usage: Arc<Usage>,
    pub token: Posted,
    /// Host names answered to. None: any, for a server opened to the network.
    pub hosts: Option<Vec<String>>,
    /// While there are no keys, whoever reaches the server may use it. Only ever on this computer.
    pub open: bool,
    /// Set when visitors may try the model without a key: what each of them used, by address.
    pub guests: Option<Arc<Usage>>,
    pub since: Instant,
}
/// What one question of a visitor may have.
const GUEST_READ: usize = 1200;
const GUEST_WRITE: usize = 256;
type Shared = State<Arc<App>>;

pub struct Fail {
    status: StatusCode,
    message: String,
    wait: Option<u64>,
}
fn fail(status: StatusCode, message: impl Into<String>) -> Fail {
    Fail { status, message: message.into(), wait: None }
}
fn bad(message: impl Into<String>) -> Fail {
    fail(StatusCode::BAD_REQUEST, message)
}
fn error_json(status: StatusCode, message: &str) -> J {
    let kind = match status.as_u16() {
        401 => "authentication_error",
        403 => "permission_error",
        429 => "rate_limit_error",
        500.. => "server_error",
        _ => "invalid_request_error",
    };
    json!({"error": {"message": message, "type": kind, "param": null, "code": null}})
}
impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let mut r = (self.status, Json(error_json(self.status, &self.message))).into_response();
        if let Some(w) = self.wait {
            r.headers_mut().insert(header::RETRY_AFTER, w.into());
        }
        r
    }
}
impl From<Over> for Fail {
    fn from(o: Over) -> Fail {
        let (message, wait) = match o {
            Over::Minute { limit, wait } => (format!("this key may send {limit} requests a minute; try again in {wait} s"), Some(wait)),
            Over::Parallel(n) => (format!("this key may have {n} requests in progress at once"), Some(1)),
            Over::Day(n) => (format!("this key has used its {n} tokens for today; the count starts again at 00:00 UTC"), Some(86400 - now() % 86400)),
        };
        Fail { status: StatusCode::TOO_MANY_REQUESTS, message, wait }
    }
}
fn guest_over(o: Over, who: &str) -> Fail {
    let what = match &o {
        Over::Minute { limit, .. } => format!("{limit} questions a minute"),
        Over::Parallel(n) => format!("{n} at once"),
        Over::Day(n) => format!("{n} tokens a day"),
    };
    let f = Fail::from(o);
    Fail { message: format!("without a key {who} may ask {what}; try again in {} s", f.wait.unwrap_or(1)), ..f }
}
impl From<Refused> for Fail {
    fn from(r: Refused) -> Fail {
        match r {
            Refused::Busy => Fail { wait: Some(5), ..fail(StatusCode::SERVICE_UNAVAILABLE, "too many requests are waiting; try again in a moment") },
            Refused::TooLarge { need, have } => bad(format!(
                "this conversation needs {} MB of memory and the server gives {} MB; send less text, a smaller max_tokens, or start it with a larger --cache-mb",
                need.div_ceil(1 << 20), have >> 20
            )),
            Refused::Down => fail(StatusCode::SERVICE_UNAVAILABLE, "the server is stopping"),
        }
    }
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("status.html")) }))
        .route("/scene.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("scene.js")) }))
        .route("/gsap.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("gsap.js")) }))
        .route("/scroll.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("scroll.js")) }))
        .route("/scene.glb", get(|| async { ([(header::CONTENT_TYPE, "model/gltf-binary")], include_bytes!("scene.glb").as_slice()) }))
        .route("/icon.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], include_bytes!("icon.png").as_slice()) }))
        .route("/icon-dark.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], include_bytes!("icon-dark.png").as_slice()) }))
        .route("/card.jpg", get(|| async { ([(header::CONTENT_TYPE, "image/jpeg")], include_bytes!("card.jpg").as_slice()) }))
        .route("/admin", get(|| async { Html(include_str!("admin.html")) }))
        .route("/health", get(health))
        .route("/v1/token", get(token).post(post_token))
        .route("/v1/models", get(models))
        .route("/v1/status", get(status))
        .route("/v1/chat/completions", post(|s: Shared, h: HeaderMap, b: Bytes| complete(s, h, b, true)))
        .route("/v1/completions", post(|s: Shared, h: HeaderMap, b: Bytes| complete(s, h, b, false)))
        .fallback(|| async { fail(StatusCode::NOT_FOUND, "unknown path; this server has /v1/models, /v1/chat/completions, /v1/completions and /v1/status") })
        .method_not_allowed_fallback(|| async { fail(StatusCode::METHOD_NOT_ALLOWED, "this path does not take that method; /v1/chat/completions and /v1/completions take POST with JSON") })
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// The host name without its port.
fn host_name(h: &str) -> String {
    let h = if h.starts_with('[') { h.split_inclusive(']').next().unwrap_or(h) } else { h.split(':').next().unwrap_or(h) };
    h.to_ascii_lowercase()
}

/// A server for this computer answers only to its own names, so that no web page can reach it
/// through a domain that points here.
async fn guard(State(app): Shared, req: Request, next: Next) -> Response {
    if let Some(ok) = &app.hosts {
        let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).map(host_name).unwrap_or_default();
        if !ok.contains(&host) {
            return fail(StatusCode::FORBIDDEN, "this server does not answer to that host name; allow it with --allow-host").into_response();
        }
    }
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    h.insert(header::X_FRAME_OPTIONS, header::HeaderValue::from_static("DENY"));
    r
}

fn who(app: &App, h: &HeaderMap) -> Result<Key, Fail> {
    if app.open && app.keys.is_empty() {
        return Ok(Key::local());
    }
    if app.guests.is_some() && !h.contains_key(header::AUTHORIZATION) {
        return Ok(Key::guests());
    }
    let secret = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").trim();
    app.keys.find(secret).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "wrong or missing API key; send it as Authorization: Bearer KEY"))
}

/// Who a visitor is: the address that the proxy in front adds last. Of IPv6 the first half, which one home shares.
fn visitor(h: &HeaderMap) -> String {
    let last = h.get_all("x-forwarded-for").iter().next_back().and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit(',').next()).unwrap_or("").trim();
    match last.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(a)) if a.to_ipv4_mapped().is_none() => format!("{:x?}", &a.segments()[..4]),
        Ok(a) => a.to_canonical().to_string(),
        Err(_) => "direct".into(),
    }
}

async fn health(State(app): Shared) -> Response {
    match app.sched.is_up() {
        true => Json(json!({"status": "ok"})).into_response(),
        false => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"status": "down"}))).into_response(),
    }
}

/// The token's address is for everybody.
async fn token(State(app): Shared) -> Json<Token> {
    Json(app.token.get())
}

/// Only an admin posts it, or takes it away with null.
async fn post_token(State(app): Shared, h: HeaderMap, Json(v): Json<J>) -> Result<Json<Token>, Fail> {
    let key = who(&app, &h)?;
    if !key.admin {
        return Err(fail(StatusCode::FORBIDDEN, "only an admin key can change the address"));
    }
    let address = match v.get("address") {
        Some(J::Null) => None,
        Some(J::String(a)) if is_address(a) => match v.get("ticker").and_then(J::as_str) {
            Some(t) if is_ticker(t) => Some((a.clone(), t.to_string())),
            _ => return Err(bad("\"ticker\" must be 1 to 12 capital letters and digits")),
        },
        _ => return Err(bad("\"address\" must be 0x and 40 hexadecimal digits, or null to remove it")),
    };
    let t = app.token.set(address).map_err(|e| {
        eprintln!("error: {e}");
        fail(StatusCode::INTERNAL_SERVER_ERROR, "the address could not be saved")
    })?;
    println!("token address changed by {}: {}", key.name, t.address.as_deref().unwrap_or("removed"));
    Ok(Json(t))
}

async fn models(State(app): Shared, h: HeaderMap) -> Result<Json<J>, Fail> {
    who(&app, &h)?;
    Ok(Json(json!({"object": "list", "data": [{"id": app.name, "object": "model", "created": 0, "owned_by": "local"}]})))
}

async fn status(State(app): Shared, h: HeaderMap) -> Result<Json<J>, Fail> {
    let key = who(&app, &h)?;
    let guest = key.name == GUESTS;
    let own = if guest { Key::visitor(String::new()) } else { key.clone() };
    let l = app.sched.load();
    let users: Vec<J> = app.usage.today((!key.admin).then_some(key.name.as_str())).into_iter()
        .map(|(name, c)| json!({"name": name, "requests": c.requests, "prompt_tokens": c.prompt_tokens, "answer_tokens": c.answer_tokens}))
        .collect();
    Ok(Json(json!({
        "model": app.name, "device": app.device, "context": app.sched.context(), "up": app.sched.is_up(), "uptime_seconds": app.since.elapsed().as_secs(),
        "active": l.active, "waiting": l.waiting, "kept_conversations": l.kept, "cache_bytes": l.cache_bytes,
        "answers": l.answers, "tokens": l.tokens, "tokens_per_second": l.rate,
        "you": {"name": key.name, "admin": key.admin, "guest": guest, "per_minute": own.per_minute, "per_day": key.per_day, "parallel": own.parallel},
        "today": users,
    })))
}

/// A request, checked and ready for the model.
struct Ask {
    ids: Vec<u32>,
    max: usize,
    sampler: Sampler,
    seed: u64,
    stop: Vec<u32>,
    stops: Vec<String>,
    tools: Option<J>,
    stream: bool,
    stream_usage: bool,
}

fn number(v: &J, k: &str, default: f64, lo: f64, hi: f64) -> Result<f32, Fail> {
    match &v[k] {
        J::Null => Ok(default as f32),
        x => x.as_f64().filter(|x| (lo..=hi).contains(x)).map(|x| x as f32).ok_or_else(|| bad(format!("\"{k}\" must be a number from {lo} to {hi}"))),
    }
}
fn whole(v: &J, k: &str) -> Result<Option<u64>, Fail> {
    match &v[k] {
        J::Null => Ok(None),
        x => x.as_u64().map(Some).ok_or_else(|| bad(format!("\"{k}\" must be a whole number, 0 or more"))),
    }
}
fn flag(v: &J, k: &str) -> Result<bool, Fail> {
    match &v[k] {
        J::Null => Ok(false),
        x => x.as_bool().ok_or_else(|| bad(format!("\"{k}\" must be true or false"))),
    }
}

/// Things OpenAI's API has and this server does not.
fn unsupported(v: &J) -> Result<(), Fail> {
    let no = |what: &str| Err(bad(format!("{what} is not supported by this server")));
    if !matches!(v["n"].as_u64(), None | Some(1)) {
        return no("\"n\" above 1");
    }
    if !matches!(v["best_of"].as_u64(), None | Some(1)) {
        return no("\"best_of\" above 1");
    }
    if !matches!(&v["logprobs"], J::Null | J::Bool(false)) {
        return no("\"logprobs\"");
    }
    for k in ["presence_penalty", "frequency_penalty"] {
        if v[k].as_f64().is_some_and(|x| x != 0.0) {
            return no(&format!("\"{k}\" (use \"repeat_penalty\")"));
        }
    }
    if v["logit_bias"].as_object().is_some_and(|o| !o.is_empty()) {
        return no("\"logit_bias\"");
    }
    if !v["response_format"].is_null() && v["response_format"]["type"] != "text" {
        return no("\"response_format\" other than text");
    }
    if !matches!(&v["tool_choice"], J::Null) && v["tool_choice"] != "auto" && v["tool_choice"] != "none" {
        return no("\"tool_choice\" other than auto or none");
    }
    if flag(v, "echo")? || v["suffix"].as_str().is_some_and(|s| !s.is_empty()) {
        return no("\"echo\" or \"suffix\"");
    }
    Ok(())
}

fn prepare(app: &App, body: &[u8], chat: bool) -> Result<Ask, Fail> {
    let v: J = serde_json::from_slice(body).map_err(|e| bad(format!("the body is not JSON: {e}")))?;
    if !v.is_object() {
        return Err(bad("the body must be a JSON object"));
    }
    unsupported(&v)?;
    let mut offered = None;
    let (ids, stop) = if chat {
        let t = app.template.as_ref().ok_or_else(|| bad("this model has no chat template; use /v1/completions, or an instruct model"))?;
        let msgs = tools::messages(&v["messages"]).map_err(bad)?;
        match &v["tools"] {
            J::Null => {}
            J::Array(a) if a.iter().all(|t| t["type"] == "function" && t["function"]["name"].is_string()) => {
                if !a.is_empty() && v["tool_choice"] != "none" {
                    offered = Some(v["tools"].clone())
                }
            }
            _ => return Err(bad("\"tools\" must be a list of {\"type\": \"function\", \"function\": {\"name\": ...}}")),
        }
        let text = t.render(&msgs, offered.as_ref(), true).map_err(bad)?;
        (app.tok.encode(&text, false), t.stop_tokens(&app.tok, &app.eos))
    } else {
        let p = match &v["prompt"] {
            J::String(s) => s.as_str(),
            J::Array(a) if a.len() == 1 && a[0].is_string() => a[0].as_str().unwrap_or(""),
            _ => return Err(bad("\"prompt\" must be one text")),
        };
        (app.tok.encode(p, true), app.eos.clone())
    };
    if ids.is_empty() {
        return Err(bad("the prompt is empty"));
    }
    let context = app.sched.context();
    if ids.len() >= context {
        return Err(bad(format!("the prompt is {} tokens and this model holds {context}, with its answer", ids.len())));
    }
    let max = whole(&v, "max_completion_tokens")?.or(whole(&v, "max_tokens")?);
    if max == Some(0) {
        return Err(bad("\"max_tokens\" must be at least 1"));
    }
    let max = max.map_or(DEFAULT_MAX, |m| m.min(context as u64) as usize).min(context - ids.len());
    let stops: Vec<String> = match &v["stop"] {
        J::Null => vec![],
        J::String(s) => vec![s.clone()],
        J::Array(a) if a.len() <= 16 && a.iter().all(|s| s.is_string()) => a.iter().filter_map(|s| s.as_str().map(String::from)).collect(),
        _ => return Err(bad("\"stop\" must be a text or a list of up to 16 texts")),
    };
    // A penalty keeps small models from going round in circles, but a second tool call has to repeat most of the
    // first one: with it, Qwen2.5 leaves calls out or stops in the middle of one.
    let penalty = if offered.is_some() { 1.0 } else { 1.1 };
    let sampler = Sampler {
        temperature: number(&v, "temperature", 0.7, 0.0, 2.0)?,
        top_p: number(&v, "top_p", 0.95, 0.0, 1.0)?,
        top_k: whole(&v, "top_k")?.map_or(50, |k| k.min(1 << 20) as usize),
        repeat_penalty: number(&v, "repeat_penalty", penalty, 0.5, 2.0)?,
    };
    Ok(Ask {
        ids, max, sampler, stop, tools: offered,
        // any whole number will do, OpenAI allows negative ones too
        seed: v["seed"].as_u64().or(v["seed"].as_i64().map(|s| s as u64)).unwrap_or_else(random),
        stops: stops.into_iter().filter(|s| !s.is_empty()).collect(),
        stream: flag(&v, "stream")?,
        stream_usage: flag(&v["stream_options"], "include_usage")?,
    })
}
fn random() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    u64::from_le_bytes(b)
}

/// An answer on its way: the model's events, and how to turn them into text.
struct Run {
    app: Arc<App>,
    events: UnboundedReceiver<Event>,
    permit: Permit,
    /// the same answer, counted for the visitor alone
    visit: Option<Permit>,
    stops: Vec<String>,
    tools: Option<J>,
    id: String,
    prompt: usize,
    user: String,
    began: Instant,
}
struct End {
    calls: Vec<J>,
    finish: &'static str,
    usage: J,
}

impl Run {
    /// Hand each piece of text to `out` as it comes, until the answer ends.
    async fn drive(&mut self, mut out: impl FnMut(String)) -> Result<End, String> {
        let app = self.app.clone();
        let mut w = Writer::new(&app.tok, std::mem::take(&mut self.stops), self.tools.is_some());
        let (mut full, mut cached) = (false, 0);
        loop {
            let e = self.events.recv().await;
            self.permit.started = true;
            if let Some(v) = &mut self.visit {
                v.started = true;
            }
            match e {
                Some(Event::Token(t)) => {
                    self.permit.made += 1;
                    if let Some(v) = &mut self.visit {
                        v.made += 1;
                    }
                    let s = w.push(t);
                    if !s.is_empty() {
                        out(s)
                    }
                    if w.stopped() {
                        break;
                    }
                }
                Some(Event::Done { reused, full: f }) => {
                    (cached, full) = (reused, f);
                    break;
                }
                Some(Event::Failed(e)) => return Err(e),
                None => return Err("the server is stopping".into()),
            }
        }
        // the model stops here, also when it was a stop string that ended the answer
        self.events.close();
        let calls = self.tools.as_ref().map(|t| tools::calls(w.text(), t, &self.id)).unwrap_or_default();
        let mut tail = w.finish();
        if calls.is_empty() {
            tail += &w.rest(); // it looked like a call and is none: the client gets it as it is
        }
        if !tail.is_empty() {
            out(tail)
        }
        let made = self.permit.made;
        println!("{} {} · {} + {made} tokens ({cached} from memory) · {:.1} s", clock(), self.user, self.prompt, self.began.elapsed().as_secs_f32());
        Ok(End {
            finish: if !calls.is_empty() { "tool_calls" } else if full { "length" } else { "stop" },
            calls,
            usage: json!({"prompt_tokens": self.prompt, "completion_tokens": made, "total_tokens": self.prompt as u64 + made, "prompt_tokens_details": {"cached_tokens": cached}}),
        })
    }
}
fn clock() -> String {
    let t = now() % 86400;
    format!("{:02}:{:02}:{:02}Z", t / 3600, t / 60 % 60, t % 60)
}

async fn complete(State(app): Shared, h: HeaderMap, body: Bytes, chat: bool) -> Result<Response, Fail> {
    let key = who(&app, &h)?;
    // a web page cannot send this type to another site without asking first
    if !h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json")) {
        return Err(fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "send Content-Type: application/json"));
    }
    let began = Instant::now();
    let a = app.clone();
    let ask = tokio::task::spawn_blocking(move || prepare(&a, &body, chat)).await.map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "this request could not be read"))??;
    // what is kept in memory, and the turns, are for each visitor alone
    let (mut max, mut visit, mut user) = (ask.max, None, key.name.clone());
    if let Some(all) = app.guests.as_ref().filter(|_| key.name == GUESTS) {
        if ask.ids.len() > GUEST_READ {
            return Err(bad(format!("without a key a question may have {GUEST_READ} tokens, and this one has {}", ask.ids.len())));
        }
        let one = Key::visitor(visitor(&h));
        user = format!("{GUESTS} {}", one.name);
        let p = all.begin(&one, ask.ids.len(), max.min(GUEST_WRITE)).map_err(|o| guest_over(o, "you"))?;
        (max, visit) = (p.max, Some(p));
    }
    let permit = app.usage.begin(&key, ask.ids.len(), max).map_err(|o| if visit.is_some() { guest_over(o, "all visitors together") } else { o.into() })?;
    let (tx, events) = unbounded_channel();
    let prompt = ask.ids.len();
    app.sched.submit(Job { user, prompt: ask.ids, max: permit.max, sampler: ask.sampler, seed: ask.seed, stop: ask.stop, events: tx })?;
    let id = format!("{:016x}", random());
    let mut run = Run { app: app.clone(), events, permit, visit, stops: ask.stops, tools: ask.tools, id: id.clone(), prompt, user: key.name, began };
    let (id, made, model) = (format!("{}-{id}", if chat { "chatcmpl" } else { "cmpl" }), now(), app.name.clone());

    if !ask.stream {
        // if the client leaves, this whole function is dropped, and the model stops with it
        let mut text = String::new();
        let end = run.drive(|s| text += &s).await.map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let (object, choice) = if chat {
            let mut m = json!({"role": "assistant", "content": text});
            if !end.calls.is_empty() {
                if text.trim().is_empty() {
                    m["content"] = J::Null
                }
                m["tool_calls"] = json!(end.calls)
            }
            ("chat.completion", json!({"index": 0, "message": m, "logprobs": null, "finish_reason": end.finish}))
        } else {
            ("text_completion", json!({"index": 0, "text": text, "logprobs": null, "finish_reason": end.finish}))
        };
        return Ok(Json(json!({"id": id, "object": object, "created": made, "model": model, "choices": [choice], "usage": end.usage})).into_response());
    }

    let (tx, rx) = unbounded_channel::<String>();
    tokio::spawn(async move {
        let chunk = |delta: J, finish: J| {
            let (object, choice) = if chat {
                ("chat.completion.chunk", json!({"index": 0, "delta": delta, "finish_reason": finish}))
            } else {
                ("text_completion", json!({"index": 0, "text": delta["content"].as_str().unwrap_or(""), "finish_reason": finish}))
            };
            json!({"id": id, "object": object, "created": made, "model": model, "choices": [choice]})
        };
        let send = |v: J| {
            let _ = tx.send(v.to_string());
        };
        if chat {
            send(chunk(json!({"role": "assistant", "content": ""}), J::Null));
        }
        let end = tokio::select! {
            r = run.drive(|s| send(chunk(json!({"content": s}), J::Null))) => r,
            _ = tx.closed() => return, // the client left; `run` goes, and the model stops
        };
        match end {
            Ok(end) => {
                for (i, mut c) in end.calls.into_iter().enumerate() {
                    c["index"] = json!(i);
                    send(chunk(json!({"tool_calls": [c]}), J::Null));
                }
                send(chunk(json!({}), json!(end.finish)));
                if ask.stream_usage {
                    let mut v = chunk(json!({}), J::Null);
                    (v["choices"], v["usage"]) = (json!([]), end.usage);
                    send(v);
                }
                let _ = tx.send("[DONE]".into());
            }
            Err(e) => send(error_json(StatusCode::INTERNAL_SERVER_ERROR, &e)),
        }
    });
    let stream = UnboundedReceiverStream::new(rx).map(|s| Ok::<_, Infallible>(sse::Event::default().data(s)));
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::Engine, keys, keys::tests::{dir, named}, sched::Limits};
    use pythia_core::io;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{SocketAddr, TcpStream},
        path::{Path, PathBuf},
        time::Duration,
    };

    const TEMPLATE: &str = "{% for m in messages %}{{ m['role'] }}: {{ m['content'] }}\n{% endfor %}{% if add_generation_prompt %}assistant: {% endif %}";
    struct Srv {
        at: SocketAddr,
        app: Arc<App>,
        keys: PathBuf,
        _rt: tokio::runtime::Runtime,
    }
    fn start(name: &str, open: bool) -> Srv {
        start_with(name, open, false)
    }
    fn start_with(name: &str, open: bool, guests: bool) -> Srv {
        let d = dir(name);
        let (mut m, tok) = io::load_dir_lazy(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../learn/base-3m"))).unwrap();
        m.quicken().unwrap();
        // no end tokens: answers are always as long as asked, so that the tests decide when they end
        let app = Arc::new(App {
            name: "tiny".into(), device: "test".into(), tok, template: Some(ChatTemplate::new(TEMPLATE, "", "").unwrap()), eos: vec![],
            sched: Scheduler::start(Engine::cpu(m), Limits { slots: 4, queue: 16, cache_bytes: 256 << 20 }),
            keys: Keyring::open(d.join("keys.json")).unwrap(), usage: Usage::open(d.join("usage.json")).unwrap(), token: Posted::open(d.join("token.json")).unwrap(),
            hosts: Some(vec!["127.0.0.1".into()]), open, guests: guests.then(Usage::memory), since: Instant::now(),
        });
        let rt = tokio::runtime::Runtime::new().unwrap();
        let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let at = l.local_addr().unwrap();
        let r = router(app.clone());
        rt.spawn(async move { axum::serve(l, r).await });
        Srv { at, app, keys: d.join("keys.json"), _rt: rt }
    }
    impl Srv {
        fn raw(&self, head: &str, body: &str) -> TcpStream {
            let mut s = TcpStream::connect(self.at).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
            write!(s, "{head}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            s
        }
        fn send(&self, head: &str, body: &str) -> (u16, String) {
            let mut t = String::new();
            self.raw(head, body).read_to_string(&mut t).unwrap();
            let (h, b) = t.split_once("\r\n\r\n").unwrap();
            let b = if h.to_ascii_lowercase().contains("transfer-encoding: chunked") { dechunk(b) } else { b.to_string() };
            (h.split(' ').nth(1).unwrap().parse().unwrap(), b)
        }
        fn post(&self, path: &str, key: &str, v: J) -> (u16, J) {
            let (c, b) = self.send(&head(path, key), &v.to_string());
            (c, serde_json::from_str(&b).unwrap_or(J::String(b)))
        }
        fn get(&self, path: &str, key: &str) -> (u16, J) {
            let (c, b) = self.send(&format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {key}"), "");
            (c, serde_json::from_str(&b).unwrap_or(J::String(b)))
        }
    }
    fn head(path: &str, key: &str) -> String {
        format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAuthorization: Bearer {key}")
    }
    fn dechunk(mut b: &str) -> String {
        let mut out = String::new();
        while let Some((n, rest)) = b.split_once("\r\n") {
            let n = usize::from_str_radix(n, 16).unwrap();
            out += &rest[..n];
            b = &rest[(n + 2).min(rest.len())..];
        }
        out
    }
    fn chunks(body: &str) -> Vec<J> {
        body.split("\n\n").filter_map(|l| l.strip_prefix("data: ")).filter(|l| *l != "[DONE]").map(|l| serde_json::from_str(l).unwrap()).collect()
    }
    const CHAT: &str = "/v1/chat/completions";
    #[test]
    fn tools_turn_the_repeat_penalty_off() {
        let s = start("api-penalty", true);
        let tools = json!([{"type": "function", "function": {"name": "f"}}]);
        for (more, want) in [
            (json!({}), 1.1), (json!({"tools": tools}), 1.0), (json!({"tools": []}), 1.1),
            (json!({"tools": tools, "tool_choice": "none"}), 1.1), (json!({"tools": tools, "repeat_penalty": 1.2}), 1.2),
        ] {
            let mut v = json!({"messages": [{"role": "user", "content": "hi"}]});
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            let got = prepare(&s.app, v.to_string().as_bytes(), true).ok().unwrap().sampler.repeat_penalty;
            assert_eq!(got, want as f32, "{more}");
        }
    }
    fn ask(max: usize) -> J {
        json!({"model": "any", "messages": [{"role": "user", "content": "The market is"}], "temperature": 0, "max_tokens": max})
    }
    fn with(mut v: J, k: &str, x: J) -> J {
        v[k] = x;
        v
    }

    #[test]
    fn chat_streamed_and_whole_are_the_same() {
        let s = start("same", true);
        let (c, v) = s.post(CHAT, "", ask(40));
        assert_eq!(c, 200, "{v}");
        let text = v["choices"][0]["message"]["content"].as_str().unwrap().to_string();
        assert!(text.len() > 20);
        assert_eq!(v["usage"]["completion_tokens"], 40);
        assert_eq!(v["choices"][0]["finish_reason"], "length");
        let (_, b) = s.send(&head(CHAT, ""), &with(with(ask(40), "stream", json!(true)), "stream_options", json!({"include_usage": true})).to_string());
        assert!(b.trim_end().ends_with("data: [DONE]"), "{b}");
        let parts = chunks(&b);
        let got: String = parts.iter().filter_map(|p| p["choices"][0]["delta"]["content"].as_str()).collect();
        assert_eq!(got, text);
        assert!(parts.len() > 10);
        assert_eq!(parts.last().unwrap()["usage"]["completion_tokens"], 40);
        let word = text.split_whitespace().nth(4).unwrap();
        let (_, v) = s.post(CHAT, "", with(ask(40), "stop", json!(word)));
        assert_eq!(v["choices"][0]["message"]["content"], text[..text.find(word).unwrap()]);
        assert_eq!(v["choices"][0]["finish_reason"], "stop");
        let (c, v) = s.post("/v1/completions", "", json!({"prompt": "The market", "max_tokens": 5}));
        assert!(c == 200 && v["choices"][0]["text"].is_string(), "{v}");
    }

    #[test]
    fn a_silent_connection_and_a_long_answer_hold_up_nobody() {
        let s = start("silent", true);
        let _silent = TcpStream::connect(s.at).unwrap();
        let mut half = TcpStream::connect(s.at).unwrap();
        half.write_all(b"POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 99999\r\n\r\n{").unwrap();
        let mut long = BufReader::new(s.raw(&head(CHAT, ""), &with(ask(400), "stream", json!(true)).to_string()));
        let mut l = String::new();
        while !l.contains("\"content\":\"") || l.contains("\"content\":\"\"") {
            l.clear();
            long.read_line(&mut l).unwrap();
        }
        let t = Instant::now();
        assert_eq!(s.get("/v1/models", "").0, 200);
        assert_eq!(s.post(CHAT, "", ask(3)).0, 200);
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_client_that_leaves_stops_its_answer_and_pays_for_what_was_made() {
        let s = start("leaves", true);
        for stream in [true, false] {
            let c = s.raw(&head(CHAT, ""), &with(ask(1900), "stream", json!(stream)).to_string());
            let t = Instant::now();
            while s.app.sched.load().active == 0 {
                assert!(t.elapsed().as_secs() < 20);
            }
            drop(c);
            let t = Instant::now();
            while s.app.sched.load().active > 0 {
                assert!(t.elapsed().as_secs() < 20, "it goes on");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let made = s.app.sched.load().tokens;
        assert!(made < 1900, "both were stopped early: {made}");
        assert!(s.app.usage.today(None).iter().all(|u| u.1.answer_tokens <= made));
    }

    #[test]
    fn keys_limits_and_what_each_may_see() {
        let s = start("limits", true);
        assert_eq!(s.get("/v1/models", "").0, 200, "open while there are no keys");
        let ann = keys::add(&s.keys, keys::Key { per_day: Some(60), ..named("ann") }).unwrap();
        let boss = keys::add(&s.keys, keys::Key { admin: true, ..named("boss") }).unwrap();
        assert_eq!(s.get("/v1/models", "").0, 401, "closed by the first key");
        assert_eq!(s.post(CHAT, "ps-wrong", ask(2)).0, 401);
        assert_eq!(s.get("/health", "").0, 200);
        for file in ["/scene.js", "/gsap.js", "/scroll.js"] {
            assert_eq!(s.get(file, "").0, 200, "{file}");
        }
        let (c, v) = s.post(CHAT, &ann, ask(500));
        assert_eq!((c, v["usage"]["total_tokens"].as_u64()), (200, Some(60)), "cut at the limit: {v}");
        let (c, v) = s.post(CHAT, &ann, ask(5));
        assert_eq!((c, v["error"]["type"].as_str()), (429, Some("rate_limit_error")));
        assert_eq!(s.post(CHAT, &boss, ask(5)).0, 200);
        assert_eq!(s.get("/v1/status", &ann).1["today"].as_array().unwrap().len(), 1);
        assert_eq!(s.get("/v1/status", &boss).1["today"].as_array().unwrap().len(), 2);
        for n in ["ann", "boss"] {
            keys::remove(&s.keys, n).unwrap()
        }
    }

    #[test]
    fn visitors_try_it_within_their_limits() {
        let s = start_with("guests", false, true);
        let from = |ip: &str, v: J| {
            let (c, b) = s.send(&format!("POST {CHAT} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Forwarded-For: {ip}"), &v.to_string());
            (c, serde_json::from_str::<J>(&b).unwrap())
        };
        let (c, v) = from("9.9.9.9", ask(900));
        assert_eq!((c, v["usage"]["completion_tokens"].as_u64()), (200, Some(GUEST_WRITE as u64)), "{v}");
        for _ in 0..4 {
            assert_eq!(from("1.1.1.1, 9.9.9.9", ask(1)).0, 200, "only the address the proxy added counts");
        }
        let (c, v) = from("9.9.9.9", ask(1));
        assert!(c == 429 && v["error"]["message"].as_str().unwrap().starts_with("without a key you may ask 5 questions a minute"), "{v}");
        let (c, v) = from("8.8.8.8", ask(1));
        assert_eq!((c, v["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64()), (200, Some(0)), "others go on, with a memory of their own");
        assert_eq!(from("8.8.8.8", json!({"messages": [{"role": "user", "content": "x ".repeat(1500)}]})).0, 400);
        assert_eq!(s.post(CHAT, "ps-wrong", ask(1)).0, 401, "a wrong key is not a visitor");
        let (c, b) = s.send("GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1", "");
        let v: J = serde_json::from_str(&b).unwrap();
        assert_eq!((c, &v["you"]["guest"], &v["you"]["admin"], v["today"].as_array().unwrap().len()), (200, &json!(true), &json!(false), 1));
        assert!(!b.contains("9.9.9.9"));
        assert_eq!(s.send("POST /v1/token HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json", "{\"address\":null}").0, 403);
        assert!(keys::add(&s.keys, named("guests")).is_err());
        s.app.guests.as_ref().unwrap().tidy();
        assert_eq!(from("9.9.9.9", ask(1)).0, 429, "tidying does not give more");
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "2001:db8:1:2:3::4".parse().unwrap());
        let a = visitor(&h);
        h.insert("x-forwarded-for", "2001:db8:1:2:9::9".parse().unwrap());
        assert_eq!(a, visitor(&h));
    }

    #[test]
    fn only_an_admin_posts_the_token_address() {
        let s = start("token", false);
        let (path, a) = ("/v1/token", "0x0478AF5d301ac1cae8d5e7ff2a56eb0c6a397852");
        let file = s.keys.with_file_name("token.json");
        assert_eq!(s.post(path, "", json!({"address": a})).0, 401, "closed without keys");
        let ann = keys::add(&s.keys, named("ann")).unwrap();
        let boss = keys::add(&s.keys, keys::Key { admin: true, ..named("boss") }).unwrap();
        for (key, want) in [("", 401), ("ps-wrong", 401), (ann.as_str(), 403)] {
            assert_eq!(s.post(path, key, json!({"address": a})).0, want);
        }
        assert_eq!(s.get(path, ""), (200, json!({"address": null, "ticker": null, "updated": 0})));
        for x in [json!("0x12"), json!("<b>"), json!(5), json!(format!("0x{}", "0".repeat(40))), json!(format!("{a}0")), json!(format!(" {a}"))] {
            assert_eq!(s.post(path, &boss, json!({"address": x, "ticker": "ABC"})).0, 400, "{x}");
        }
        for x in [json!(null), json!(""), json!("abc"), json!("<B>"), json!("ABCDEFGHIJKLM")] {
            assert_eq!(s.post(path, &boss, json!({"address": a, "ticker": x})).0, 400, "{x}");
        }
        assert_eq!(s.post(path, &boss, json!({})).0, 400);
        assert!(!file.exists());
        assert_eq!(s.post(path, &boss, json!({"address": a, "ticker": "ABC"})).0, 200);
        let seen = s.get(path, "").1;
        assert_eq!((seen["address"].as_str(), seen["ticker"].as_str()), (Some(a), Some("ABC")), "everybody sees it");
        assert_eq!(Posted::open(file.clone()).unwrap().get().address.as_deref(), Some(a), "it stays after a restart");
        assert_eq!(s.post(path, &boss, json!({"address": null})).0, 200);
        assert!(s.get(path, "").1["address"].is_null() && s.get(path, "").1["ticker"].is_null());
        for p in ["/admin", "/icon.png", "/icon-dark.png"] {
            assert_eq!(s.raw(&format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1"), "").bytes().skip(9).take(3).map(|b| b.unwrap() as char).collect::<String>(), "200", "{p}");
        }
    }

    #[test]
    fn a_closed_server_stays_closed_without_keys() {
        let s = start("closed", false);
        assert_eq!(s.get("/v1/models", "").0, 401);
    }

    #[test]
    fn what_cannot_be_done_is_said() {
        let s = start("refused", true);
        for (k, v) in [
            ("n", json!(2)), ("logprobs", json!(true)), ("response_format", json!({"type": "json_object"})), ("tool_choice", json!("required")), ("temperature", json!(9)),
            ("temperature", json!("hot")), ("max_tokens", json!(0)), ("max_tokens", json!(-1)), ("stop", json!(5)), ("messages", json!([])), ("messages", json!("hi")), ("tools", json!([{"a": 1}])),
            ("presence_penalty", json!(1)), ("stream", json!("yes")), ("messages", json!([{"role": "user", "content": "x ".repeat(5000)}])),
        ] {
            let (c, r) = s.post(CHAT, "", with(ask(2), k, v));
            assert_eq!((c, r["error"]["type"].as_str()), (400, Some("invalid_request_error")), "{k}: {r}");
        }
        assert_eq!(s.send(&head(CHAT, ""), "{{{").0, 400);
        assert_eq!(s.send(&head(CHAT, "").replace("application/json", "text/plain"), &ask(2).to_string()).0, 415);
        assert_eq!(s.send(&head(CHAT, "").replace("127.0.0.1", "evil.com"), &ask(2).to_string()).0, 403);
        assert_eq!(s.get("/nothing", "").0, 404);
        assert_eq!(s.get(CHAT, "").0, 405);
        let v = with(ask(2), "seed", json!(-3));
        assert_eq!(s.post(CHAT, "", v).0, 200);
    }

    #[test]
    fn host_names() {
        for (h, n) in [("LocalHost:8080", "localhost"), ("[::1]:80", "[::1]"), ("127.0.0.1", "127.0.0.1"), ("127.0.0.1.evil.com:1", "127.0.0.1.evil.com")] {
            assert_eq!(host_name(h), n);
        }
    }
}
