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
    logical: Vec<u8>,
    last_bracket: usize,
    windows_cols: Option<u16>,
    layout: Layout,
    line_break: bool,
    replay_margin: bool,
    bytes: Vec<u8>,
    events: Vec<Event>,
}

#[derive(Clone, Copy, Default)]
enum Layout {
    #[default]
    Text,
    Escape,
    Csi,
}

const MARKER_LIMIT: usize = 112;
const WRAPPED_LIMIT: usize = 512;

impl Decoder {
    pub(super) fn new(marker: &Marker, cols: u16) -> Self {
        Self {
            prefix: format!("[[continuum:{}:", marker.nonce),
            pending: Vec::with_capacity(MARKER_LIMIT),
            logical: Vec::with_capacity(MARKER_LIMIT),
            last_bracket: 0,
            windows_cols: cfg!(windows).then_some(cols),
            layout: Layout::Text,
            line_break: false,
            replay_margin: false,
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
            let index = self.pending.len();
            self.pending.push(byte);
            if self.pending.len() > WRAPPED_LIMIT {
                self.flush();
                continue;
            }
            if let Some(cols) = self.windows_cols {
                match self.layout_byte(byte, cols) {
                    Some(true) => continue,
                    Some(false) => {}
                    None => {
                        self.flush();
                        continue;
                    }
                }
            }
            let previous_bracket =
                (self.logical.last() == Some(&b'[')).then_some(self.last_bracket);
            if byte == b'[' {
                self.last_bracket = index;
            }
            self.logical.push(byte);
            if self.logical.len() <= self.prefix.len() {
                if !self.prefix.as_bytes().starts_with(&self.logical) {
                    if byte == b'[' {
                        // Continue matching a leading bracket or a nested
                        // pair, including any intervening ConPTY layout.
                        let keep = previous_bracket.unwrap_or(index);
                        self.bytes.extend_from_slice(&self.pending[..keep]);
                        self.pending.drain(..keep);
                        self.logical.clear();
                        self.logical
                            .extend_from_slice(if previous_bracket.is_some() {
                                b"[["
                            } else {
                                b"["
                            });
                        self.last_bracket -= keep;
                    } else {
                        self.flush();
                    }
                }
            } else if self.logical.ends_with(b"]]") {
                let body = &self.logical[self.prefix.len()..self.logical.len() - 2];
                if let Some(event) = parse(body) {
                    // ConPTY can position the next cmd prompt with CUP instead
                    // of CRLF. Keep output and the prompt distinct in plain text.
                    if matches!(event, Event::Prompt) {
                        self.bytes.push(b'\n');
                    }
                    self.events.push(event);
                    self.reset();
                } else {
                    self.flush();
                }
            } else if self.logical.len() >= MARKER_LIMIT {
                self.flush();
            }
        }
        (&self.bytes, &self.events)
    }

    /// ConPTY sometimes inserts line breaks and cursor movements inside a
    /// marker, especially when repainting the bottom row of a narrow screen.
    /// Skip those bytes only in the candidate. If it fails validation, return
    /// its original bytes to the normal terminal parser.
    fn layout_byte(&mut self, byte: u8, cols: u16) -> Option<bool> {
        self.layout = match (self.layout, byte) {
            (Layout::Text, b'\r' | b'\n') => {
                self.line_break = true;
                return Some(true);
            }
            (Layout::Text, b'\x1b') => Layout::Escape,
            (Layout::Text, _) => {
                self.line_break = false;
                return Some(
                    std::mem::take(&mut self.replay_margin) && self.logical.last() == Some(&byte),
                );
            }
            (Layout::Escape, b'[') | (Layout::Csi, b'0'..=b'9' | b';' | b'?') => Layout::Csi,
            (Layout::Csi, b'H' | b'f') if self.line_break => {
                // At the bottom of the viewport, ConPTY can return to the
                // previous row's last column and redraw that cell to wrap.
                let escape = self.pending.iter().rposition(|&b| b == b'\x1b')?;
                let coords =
                    std::str::from_utf8(&self.pending[escape + 2..self.pending.len() - 1]).ok()?;
                self.replay_margin = coords
                    .rsplit_once(';')
                    .and_then(|(_, col)| col.parse().ok())
                    == Some(cols);
                Layout::Text
            }
            (Layout::Csi, b'A'..=b'H' | b'd' | b'f' | b'h' | b'l' | b'm') => Layout::Text,
            _ => return None,
        };
        Some(true)
    }

    fn flush(&mut self) {
        self.bytes.extend_from_slice(&self.pending);
        self.reset();
    }

    fn reset(&mut self) {
        self.pending.clear();
        self.logical.clear();
        self.layout = Layout::Text;
        self.line_break = false;
        self.replay_margin = false;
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
        let mut decoder = Decoder::new(&marker, 120);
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
            let mut decoder = Decoder::new(&marker, 120);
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

        #[test]
        fn conpty_wraps_before_or_after_the_nonce(chunk in 1usize..40, width in 10u16..120, redraw_margin in any::<bool>()) {
            let marker = Marker::new();
            let id = Uuid::new_v4();
            let frame = format!("[[continuum:{}:done:{id}:?]]", marker.nonce);
            let mut wrapped = String::new();
            for line in frame.as_bytes().chunks(usize::from(width)) {
                if !wrapped.is_empty() {
                    let margin = wrapped.as_bytes().last().copied().unwrap();
                    if redraw_margin {
                        wrapped.push_str(&format!("\r\n\x1b[29;{width}H{}", char::from(margin)));
                    } else {
                        wrapped.push_str("\r\n");
                    }
                }
                wrapped.push_str(std::str::from_utf8(line).unwrap());
            }
            let noise = b"[\r\n\x1b[29;120H ordinary";
            let input = [noise.as_slice(), wrapped.as_bytes(), b"suffix"].concat();
            let mut decoder = Decoder::new(&marker, width);
            decoder.windows_cols = Some(width);
            let mut visible = Vec::new();
            let mut events = Vec::new();
            for part in input.chunks(chunk) {
                let (text, observed) = decoder.push(part);
                visible.extend_from_slice(text);
                events.extend_from_slice(observed);
            }
            visible.extend_from_slice(decoder.finish());
            prop_assert_eq!(visible, [noise.as_slice(), b"suffix"].concat());
            prop_assert!(matches!(events.as_slice(), [Event::Done(actual, None)] if *actual == id));
        }
    }
}
