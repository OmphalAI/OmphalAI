//! From tokens to the text a client sees: whole characters only, nothing past a stop string,
//! and nothing that may still turn out to be a tool call.
use crate::tools;
use pythia_core::tokenizer::Tokenizer;

const BROKEN: char = '\u{FFFD}';

pub struct Writer<'t> {
    tok: &'t Tokenizer,
    stops: Vec<String>,
    /// the client gave tools, so the model may call one
    calls: bool,
    ids: Vec<u32>,
    /// `ids[from..to]` is already in `text`; it is decoded again with what follows, because a
    /// tokenizer may write a token differently at the start of a text
    from: usize,
    to: usize,
    text: String,
    sent: usize,
    stopped: bool,
}

impl<'t> Writer<'t> {
    pub fn new(tok: &'t Tokenizer, stops: Vec<String>, calls: bool) -> Writer<'t> {
        Writer { tok, stops, calls, ids: vec![], from: 0, to: 0, text: String::new(), sent: 0, stopped: false }
    }

    /// With tools the special tokens are kept: for some models they are what marks a call.
    fn decode(&self, a: usize, b: usize) -> String {
        self.tok.decode(&self.ids[a..b], !self.calls)
    }

    /// Add a token; the text that is now safe to send, often empty.
    pub fn push(&mut self, id: u32) -> String {
        self.ids.push(id);
        let whole = self.decode(self.from, self.ids.len());
        if !whole.ends_with(BROKEN) {
            self.take(whole)
        }
        self.ready(false)
    }

    /// The answer is over: whatever was held back and is not a tool call.
    pub fn finish(&mut self) -> String {
        if self.to < self.ids.len() && !self.stopped {
            let whole = self.decode(self.from, self.ids.len());
            self.take(whole.trim_end_matches(BROKEN).to_string());
        }
        self.ready(true)
    }

    fn take(&mut self, whole: String) {
        let before = self.decode(self.from, self.to);
        let Some(new) = whole.strip_prefix(before.as_str()) else { return };
        let look = self.stops.iter().map(|s| s.len()).max().unwrap_or(0);
        let mut start = self.text.len().saturating_sub(look);
        while !self.text.is_char_boundary(start) {
            start -= 1;
        }
        self.text.push_str(new);
        (self.from, self.to) = (self.to, self.ids.len());
        if let Some(at) = self.stops.iter().filter_map(|s| self.text[start..].find(s.as_str())).min() {
            self.text.truncate(start + at);
            self.stopped = true;
        }
    }

    fn ready(&mut self, last: bool) -> String {
        let mut end = self.text.len();
        if self.calls {
            end = tools::plain(&self.text, last);
        }
        if !last && !self.stopped {
            for s in &self.stops {
                end = end.min(self.text.len() - started(&self.text, s));
            }
        }
        if end <= self.sent {
            return String::new();
        }
        let out = self.text[self.sent..end].to_string();
        self.sent = end;
        out
    }

    /// A stop string was written: the answer ends here.
    pub fn stopped(&self) -> bool {
        self.stopped
    }
    /// What `finish` still holds back because it looks like a tool call.
    pub fn rest(&mut self) -> String {
        let s = self.text[self.sent..].to_string();
        self.sent = self.text.len();
        s
    }
    /// Everything written so far, tool calls included.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// How many bytes at the end of `text` could be the start of `mark`.
pub fn started(text: &str, mark: &str) -> usize {
    (1..mark.len()).rev().filter(|&n| mark.is_char_boundary(n)).find(|&n| text.ends_with(&mark[..n])).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pythia_core::io;
    use std::path::Path;

    fn tok() -> Tokenizer {
        io::load_tokenizer(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../learn/base-3m"))).unwrap()
    }
    fn write(t: &Tokenizer, text: &str, stops: &[&str], calls: bool) -> (Vec<String>, bool) {
        let mut w = Writer::new(t, stops.iter().map(|s| s.to_string()).collect(), calls);
        let mut out = vec![];
        for id in t.encode(text, false) {
            out.push(w.push(id));
            if w.stopped() {
                break;
            }
        }
        out.push(w.finish());
        (out, w.stopped())
    }

    #[test]
    fn characters_are_never_cut() {
        let t = tok();
        for text in ["héllo wörld", "日本語のテキスト", "a 👩‍👩‍👧 family 🎉🎉", "  spaces\n\n\ttabs ", "selamat pagi, apa kabar?"] {
            let (parts, _) = write(&t, text, &[], false);
            assert_eq!(parts.concat(), text);
            assert!(parts.iter().all(|p| !p.contains(BROKEN)), "{parts:?}");
        }
    }

    #[test]
    fn an_unfinished_character_at_the_end_is_dropped() {
        let t = tok();
        let ids = t.encode("ok 👩", false);
        let mut w = Writer::new(&t, vec![], false);
        let mut out = String::new();
        for &i in &ids[..ids.len() - 1] {
            out += &w.push(i)
        }
        out += &w.finish();
        assert_eq!(out.trim_end(), "ok");
    }

    #[test]
    fn stop_strings_and_their_beginnings_are_never_sent() {
        let t = tok();
        let (parts, hit) = write(&t, "one two\nUser: three", &["\nUser:"], false);
        assert!(hit);
        assert_eq!(parts.concat(), "one two");
        let (parts, hit) = write(&t, "one two\nUse it", &["\nUser:"], false);
        assert!(!hit);
        assert_eq!(parts.concat(), "one two\nUse it");
        assert_eq!(write(&t, "a é b", &["é"], false).0.concat(), "a ");
        assert_eq!(write(&t, "the end", &["zz", "end", "the end"], false).0.concat(), "");
    }

    #[test]
    fn a_tool_call_is_held_back_and_plain_text_is_not() {
        let t = tok();
        let call = "Let me look.\n<tool_call>\n{\"name\": \"f\", \"arguments\": {}}\n</tool_call>";
        assert_eq!(write(&t, call, &[], true).0.concat(), "Let me look.\n");
        assert_eq!(write(&t, "{\"name\": \"f\", \"parameters\": {}}", &[], true).0.concat(), "");
        assert_eq!(write(&t, "{\"just\": \"json\"}", &[], true).0.concat(), "{\"just\": \"json\"}");
        let (parts, _) = write(&t, "a < b and <tool shed>", &[], true);
        assert_eq!(parts.concat(), "a < b and <tool shed>");
        assert!(parts[0].starts_with('a'), "{parts:?}");
    }
}
