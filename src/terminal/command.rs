use schemars::JsonSchema;
use serde::Serialize;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CommandState {
    Idle,
    Submitted,
    Running,
    Completed,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Event {
    Ready,
    Prompt,
    Start(Uuid),
    Done(Uuid, Option<i32>),
}

pub(super) struct Marker {
    pub(super) nonce: String,
}

impl Marker {
    pub(super) fn new() -> Self {
        Self {
            nonce: Uuid::new_v4().simple().to_string(),
        }
    }

    pub(super) fn cmd_prompt(&self) -> String {
        format!("[[continuum:{}:prompt]]$P$G", self.nonce)
    }
}

/// Streaming matcher with a short maximum frame length. Only markers matching
/// the session nonce are removed from the normalized history and screen.
pub(super) struct Decoder {
    prefix: String,
    pending: Vec<u8>,
    bytes: Vec<u8>,
    events: Vec<Event>,
}

impl Decoder {
    pub(super) fn new(marker: &Marker) -> Self {
        Self {
            prefix: format!("[[continuum:{}:", marker.nonce),
            pending: Vec::with_capacity(112),
            bytes: Vec::with_capacity(8192),
            events: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, input: &[u8]) -> (&[u8], &[Event]) {
        self.bytes.clear();
        self.events.clear();
        for &byte in input {
            if self.pending.is_empty() && byte != b'[' {
                self.bytes.push(byte);
                continue;
            }
            self.pending.push(byte);
            if self.pending.len() <= self.prefix.len() {
                while !self.prefix.as_bytes().starts_with(&self.pending) {
                    self.bytes.push(self.pending.remove(0));
                }
            } else if self.pending.ends_with(b"]]") {
                let body = &self.pending[self.prefix.len()..self.pending.len() - 2];
                if let Some(event) = parse(body) {
                    // ConPTY can position the next cmd prompt with CUP instead
                    // of CRLF. Keep output and the prompt distinct in plain text.
                    if matches!(event, Event::Prompt) {
                        self.bytes.push(b'\n');
                    }
                    self.events.push(event);
                } else {
                    self.bytes.extend_from_slice(&self.pending);
                }
                self.pending.clear();
            } else if self.pending.len() >= 112 {
                self.bytes.append(&mut self.pending);
            }
        }
        (&self.bytes, &self.events)
    }

    pub(super) fn finish(&mut self) -> &[u8] {
        &self.pending
    }
}

fn parse(body: &[u8]) -> Option<Event> {
    let body = std::str::from_utf8(body).ok()?;
    match body {
        "ready" => Some(Event::Ready),
        "prompt" => Some(Event::Prompt),
        _ => {
            let (kind, value) = body.split_once(':')?;
            if kind == "start" {
                return Some(Event::Start(value.parse().ok()?));
            }
            let (id, code) = value.split_once(':')?;
            match (kind, code) {
                ("done", "?") => Some(Event::Done(id.parse().ok()?, None)),
                ("done", code) => Some(Event::Done(id.parse().ok()?, Some(code.parse().ok()?))),
                _ => None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn recognized_ready_and_prompt_split_and_other_frames_remain_visible() {
        let marker = Marker::new();
        let mut decoder = Decoder::new(&marker);
        let malformed = format!("[[continuum:{}:done:bad:0]]", marker.nonce);
        let data = format!(
            "{malformed}[[continuum:{}:ready]][[continuum:{}:prompt]]x[",
            marker.nonce, marker.nonce
        );
        let (visible, events) = decoder.push(data.as_bytes());
        assert_eq!(visible, format!("{malformed}\nx").as_bytes());
        assert!(matches!(events, [Event::Ready, Event::Prompt]));
        assert_eq!(decoder.finish(), b"[");
    }

    proptest! {
        #[test]
        fn fragmented_markers_are_lossless_outside_frames(chunk in 1usize..150) {
            let marker = Marker::new();
            let id = Uuid::new_v4();
            let input = format!("[[other]]before[[continuum:{}:start:{id}]]middle[[continuum:{}:done:{id}:17]]after", marker.nonce, marker.nonce);
            let mut decoder = Decoder::new(&marker);
            let mut output = Vec::new();
            let mut events = Vec::new();
            for piece in input.as_bytes().chunks(chunk) {
                let (bytes, observed) = decoder.push(piece);
                output.extend_from_slice(bytes);
                events.extend_from_slice(observed);
            }
            output.extend_from_slice(decoder.finish());
            prop_assert_eq!(output, b"[[other]]beforemiddleafter");
            prop_assert!(matches!(events.as_slice(), [Event::Start(a), Event::Done(b, Some(17))] if *a == id && *b == id));
        }
    }
}
