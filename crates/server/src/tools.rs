//! Tool calls: what the client sends, made ready for the chat template, and what the model wrote, read back.
//! `parse` and its helpers are from Pythia (crates/agent/src/calls.rs).
//!
//! Reading tool calls out of what a model wrote. Model families mark them differently:
//! Qwen and Hermes-style `<tool_call>{json}</tool_call>`, Mistral `[TOOL_CALLS] [...]`,
//! Llama 3.1 a bare `{"name": ..., "parameters": ...}` object (optionally after `<|python_tag|>`).
use crate::text::started;
use serde_json::{json, Value as J};

#[derive(Debug, Clone, PartialEq)]
pub struct Call { pub name: String, pub arguments: J }

fn from_obj(v: &J) -> Option<Call> {
    let name = v.get("name")?.as_str()?.to_string();
    let mut args = v.get("arguments").or_else(|| v.get("parameters")).cloned().unwrap_or(J::Object(Default::default()));
    if let J::String(s) = &args { if let Ok(p) = serde_json::from_str::<J>(s) { args = p } } // some models write the arguments as a JSON string
    Some(Call { name, arguments: args })
}

/// The first complete JSON value at the start of `s` (after spaces), and the rest of the text.
fn first_json(s: &str) -> Option<(J, &str)> {
    let s = s.trim_start(); let mut it = serde_json::Deserializer::from_str(s).into_iter::<J>();
    let v = it.next()?.ok()?; let used = it.byte_offset(); Some((v, &s[used..]))
}

/// All tool calls in `text`, in order. Empty when the model answered in plain words.
pub fn parse(text: &str) -> Vec<Call> {
    let mut out = vec![];
    // <tool_call> ... </tool_call>
    let mut rest = text;
    while let Some(i) = rest.find("<tool_call>") {
        let after = &rest[i + "<tool_call>".len()..];
        let body = after.find("</tool_call>").map_or(after, |j| &after[..j]);
        if let Some((v, _)) = first_json(body) { out.extend(from_obj(&v)) }
        rest = after.find("</tool_call>").map_or("", |j| &after[j + "</tool_call>".len()..]);
    }
    if !out.is_empty() { return out }
    // [TOOL_CALLS] [ {...}, ... ]
    if let Some(i) = text.find("[TOOL_CALLS]") {
        if let Some((v, _)) = first_json(&text[i + "[TOOL_CALLS]".len()..]) {
            match &v { J::Array(a) => out.extend(a.iter().filter_map(from_obj)), o => out.extend(from_obj(o)) }
        }
        return out;
    }
    // a bare JSON object (or several separated by ';'), as Llama 3.1 writes them
    let t = text.trim().trim_start_matches("<|python_tag|>").trim();
    if t.starts_with('{') {
        let mut rest = t;
        while let Some((v, r)) = first_json(rest) {
            if let Some(c) = from_obj(&v).filter(|_| v.get("name").is_some() && (v.get("parameters").is_some() || v.get("arguments").is_some())) { out.push(c) } else { break }
            rest = r.trim_start().trim_start_matches(';');
        }
    }
    out
}

const MARKS: [&str; 3] = ["<tool_call>", "[TOOL_CALLS]", "<|python_tag|>"];

/// How much of `text` is plain words for sure. While the answer goes on (`last` is false), the end of
/// it may be the start of a call; a text that starts with `{` may be one as a whole.
pub fn plain(text: &str, last: bool) -> usize {
    if let Some(at) = MARKS.iter().filter_map(|m| text.find(m)).min() {
        return at;
    }
    if text.trim_start().starts_with('{') && (!last || !parse(text).is_empty()) {
        return 0;
    }
    if last {
        return text.len();
    }
    text.len() - MARKS.iter().map(|m| started(text, m)).max().unwrap_or(0)
}

/// The calls in an answer, in OpenAI's form. Only functions the client offered: small models make names up.
pub fn calls(text: &str, tools: &J, id: &str) -> Vec<J> {
    let known = |n: &str| tools.as_array().is_some_and(|a| a.iter().any(|t| t["function"]["name"] == n));
    parse(text).into_iter().filter(|c| known(&c.name)).enumerate()
        .map(|(i, c)| json!({"id": format!("call_{id}_{i}"), "type": "function", "function": {"name": c.name, "arguments": c.arguments.to_string()}}))
        .collect()
}

/// Messages as chat templates expect them: text parts joined, no null content, and the arguments of
/// earlier calls as objects (clients send them as a string of JSON).
pub fn messages(v: &J) -> Result<J, String> {
    let list = v.as_array().filter(|m| !m.is_empty()).ok_or("\"messages\" must be a list with at least one message")?;
    let mut out = list.clone();
    for (i, m) in out.iter_mut().enumerate() {
        if !m["role"].is_string() {
            return Err(format!("messages[{i}] has no \"role\""));
        }
        let content = match &m["content"] {
            J::String(s) => s.clone(),
            J::Null => String::new(),
            J::Array(parts) => {
                if parts.iter().any(|p| p["type"] != "text") {
                    return Err("this model reads text only".into());
                }
                parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n")
            }
            _ => return Err(format!("messages[{i}]: \"content\" must be text")),
        };
        m["content"] = json!(content);
        if let Some(calls) = m.get_mut("tool_calls").and_then(|c| c.as_array_mut()) {
            for c in calls {
                let args = c["function"]["arguments"].as_str().and_then(|s| serde_json::from_str::<J>(s).ok());
                if let Some(a) = args {
                    c["function"]["arguments"] = a
                }
            }
        }
    }
    Ok(J::Array(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_in_each_style() {
        let tools = json!([{"type": "function", "function": {"name": "weather"}}]);
        for t in [
            "Sure.\n<tool_call>\n{\"name\": \"weather\", \"arguments\": {\"city\": \"Jambi\"}}\n</tool_call>",
            "[TOOL_CALLS] [{\"name\": \"weather\", \"arguments\": {\"city\": \"Jambi\"}}]",
            "{\"name\": \"weather\", \"parameters\": {\"city\": \"Jambi\"}}",
        ] {
            let c = calls(t, &tools, "x");
            assert_eq!(c.len(), 1, "{t}");
            assert_eq!(c[0]["function"]["name"], "weather");
            assert_eq!(c[0]["function"]["arguments"], "{\"city\":\"Jambi\"}");
        }
        assert!(calls("<tool_call>{\"name\": \"rm\", \"arguments\": {}}</tool_call>", &tools, "x").is_empty());
        assert!(calls("It is sunny.", &tools, "x").is_empty());
    }

    #[test]
    fn messages_are_made_ready_for_templates() {
        let m = messages(&json!([
            {"role": "user", "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]},
            {"role": "assistant", "content": null, "tool_calls": [{"id": "1", "type": "function", "function": {"name": "f", "arguments": "{\"x\":1}"}}]}
        ])).unwrap();
        assert_eq!(m[0]["content"], "a\nb");
        assert_eq!(m[1]["content"], "");
        assert_eq!(m[1]["tool_calls"][0]["function"]["arguments"]["x"], 1);
        for bad in [json!(null), json!([]), json!([{"content": "x"}]), json!([{"role": "user", "content": 5}]), json!([{"role": "user", "content": [{"type": "image_url"}]}])] {
            assert!(messages(&bad).is_err(), "{bad}");
        }
    }
}
