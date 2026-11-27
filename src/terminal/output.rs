use std::collections::VecDeque;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use vte::Perform;

use super::{
    Error,
    compact::{Savings, compact},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Format {
    #[default]
    Compact,
    Plain,
    Raw,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReadMode {
    #[default]
    Delta,
    Tail,
    Full,
    Screen,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Output {
    pub output: String,
    pub encoding: &'static str,
    pub next_cursor: String,
    pub oldest_available_cursor: String,
    pub truncated: bool,
    pub history_gap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alternate_screen: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) compaction: Option<Savings>,
}

impl Output {
    pub(super) fn empty(format: Format, mode: ReadMode) -> Self {
        Self {
            output: String::new(),
            encoding: if format == Format::Raw {
                "base64"
            } else {
                "utf8"
            },
            next_cursor: "0".into(),
            oldest_available_cursor: "0".into(),
            truncated: false,
            history_gap: false,
            alternate_screen: (mode == ReadMode::Screen).then_some(false),
            compaction: None,
        }
    }
}

struct Ring {
    bytes: VecDeque<u8>,
    end: u64,
    capacity: usize,
}

impl Ring {
    fn new(capacity: usize) -> Self {
        Self {
            bytes: VecDeque::with_capacity(capacity),
            end: 0,
            capacity,
        }
    }

    fn oldest(&self) -> u64 {
        self.end - self.bytes.len() as u64
    }

    fn push(&mut self, bytes: &[u8]) {
        self.end += bytes.len() as u64;
        if bytes.len() >= self.capacity {
            self.bytes.clear();
            self.bytes.extend(&bytes[bytes.len() - self.capacity..]);
        } else {
            let evicted = (self.bytes.len() + bytes.len()).saturating_sub(self.capacity);
            self.bytes.drain(..evicted);
            self.bytes.extend(bytes);
        }
    }

    fn read(
        &self,
        format: Format,
        mode: ReadMode,
        cursor: u64,
        max: usize,
    ) -> Result<Output, Error> {
        let oldest = self.oldest();
        if mode == ReadMode::Delta && cursor > self.end {
            return Err(Error::Invalid("cursor is ahead of this output stream; use a cursor from the same session and format".into()));
        }
        let start = match mode {
            ReadMode::Delta => cursor.max(oldest),
            ReadMode::Tail => self.end.saturating_sub(max as u64).max(oldest),
            ReadMode::Full => oldest,
            ReadMode::Screen => unreachable!("screen reads use the emulator"),
        };
        let mut first = (start - oldest) as usize;
        let mut end = (first + max).min(self.bytes.len());
        if format != Format::Raw {
            while self.continuation(first) {
                first += 1;
            }
            while end > first && self.continuation(end) {
                end -= 1;
            }
            end = end.max(first);
        }
        let bytes: Vec<_> = self.bytes.range(first..end).copied().collect();
        let starts_line =
            oldest + first as u64 == 0 || (first > 0 && self.bytes[first - 1] == b'\n');
        let (output, encoding, compaction) = match format {
            Format::Raw => (STANDARD.encode(bytes), "base64", None),
            Format::Compact => {
                let (text, stats) =
                    compact(String::from_utf8_lossy(&bytes).into_owned(), starts_line);
                (text, "utf8", stats)
            }
            Format::Plain => (String::from_utf8_lossy(&bytes).into_owned(), "utf8", None),
        };
        let history_gap =
            mode == ReadMode::Delta && (cursor < oldest || start != oldest + first as u64);
        Ok(Output {
            output,
            encoding,
            oldest_available_cursor: oldest.to_string(),
            next_cursor: (oldest + end as u64).to_string(),
            truncated: history_gap
                || end != self.bytes.len()
                || (mode != ReadMode::Delta && oldest + first as u64 != 0),
            history_gap,
            alternate_screen: None,
            compaction,
        })
    }

    fn continuation(&self, at: usize) -> bool {
        self.bytes.get(at).is_some_and(|byte| byte & 0xc0 == 0x80)
    }
}

#[derive(Default)]
struct Plain {
    bytes: Vec<u8>,
    carriage_return: bool,
}

impl Plain {
    fn flush_carriage_return(&mut self) {
        if std::mem::take(&mut self.carriage_return) {
            self.bytes.push(b'\r');
        }
    }
}

impl Perform for Plain {
    fn print(&mut self, c: char) {
        self.flush_carriage_return();
        self.bytes
            .extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => {
                self.carriage_return = false;
                self.bytes.push(b'\n');
            }
            b'\r' => {
                self.flush_carriage_return();
                self.carriage_return = true;
            }
            b'\x08' | b'\t' => {
                self.flush_carriage_return();
                self.bytes.push(byte);
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct CursorReports {
    enabled: bool,
    bytes: Vec<u8>,
}

impl vt100::Callbacks for CursorReports {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        use std::io::Write as _;
        if self.enabled
            && self.bytes.len() < 128
            && i1.is_none()
            && i2.is_none()
            && command == 'n'
            && params == [&[6]]
        {
            let (row, col) = screen.cursor_position();
            let (_, cols) = screen.size();
            let _ = write!(self.bytes, "\x1b[{};{}R", row + 1, cols.get().min(col + 1));
        }
    }
}

pub(super) struct History {
    raw: Ring,
    plain: Ring,
    parser: vte::Parser,
    text: Plain,
    screen: vt100::Parser<CursorReports>,
}

impl History {
    pub(super) fn new(capacity: usize, rows: u16, cols: u16) -> Self {
        Self {
            raw: Ring::new(capacity),
            plain: Ring::new(capacity),
            parser: vte::Parser::new(),
            text: Plain::default(),
            screen: vt100::Parser::new_with_callbacks(
                std::num::NonZeroU16::new(rows).unwrap_or(std::num::NonZeroU16::MIN),
                std::num::NonZeroU16::new(cols).unwrap_or(std::num::NonZeroU16::MIN),
                0,
                CursorReports::default(),
            ),
        }
    }

    pub(super) fn enable_cursor_reports(&mut self) {
        self.screen.callbacks_mut().enabled = true;
    }

    pub(super) fn take_cursor_reports(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.screen.callbacks_mut().bytes)
    }

    pub(super) fn push_raw(&mut self, bytes: &[u8]) {
        self.raw.push(bytes);
    }

    pub(super) fn push_text(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.text, bytes);
        self.screen.process(bytes);
        self.plain.push(&self.text.bytes);
        self.text.bytes.clear();
    }

    pub(super) fn finish(&mut self) {
        self.text.flush_carriage_return();
        self.plain.push(&self.text.bytes);
        self.text.bytes.clear();
    }

    fn ring(&self, format: Format) -> &Ring {
        match format {
            Format::Raw => &self.raw,
            Format::Compact | Format::Plain => &self.plain,
        }
    }

    pub(super) fn cursor(&self, format: Format) -> u64 {
        self.ring(format).end
    }

    pub(super) fn read(
        &self,
        format: Format,
        mode: ReadMode,
        cursor: u64,
        max: usize,
    ) -> Result<Output, Error> {
        if mode != ReadMode::Screen {
            return self.ring(format).read(format, mode, cursor, max);
        }
        let screen = self.screen.screen();
        let mut output = screen.contents();
        let truncated = output.len() > max;
        let mut end = max.min(output.len());
        while !output.is_char_boundary(end) {
            end -= 1;
        }
        output.truncate(end);
        Ok(Output {
            output,
            encoding: "utf8",
            oldest_available_cursor: self.plain.oldest().to_string(),
            next_cursor: self.plain.end.to_string(),
            truncated,
            history_gap: false,
            alternate_screen: Some(screen.alternate_screen()),
            compaction: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn raw_ring_preserves_exact_retained_bytes(data in prop::collection::vec(any::<u8>(), 0..800), capacity in 4usize..128, batch in 1usize..128, page in 4usize..128) {
            let mut ring = Ring::new(capacity);
            for bytes in data.chunks(batch) {
                ring.push(bytes);
                prop_assert!(ring.bytes.len() <= capacity);
            }
            let mut read = Vec::new();
            let mut cursor = 0;
            loop {
                let out = ring.read(Format::Raw, ReadMode::Delta, cursor, page).unwrap();
                prop_assert_eq!(out.history_gap, cursor < ring.oldest());
                read.extend(STANDARD.decode(out.output).unwrap());
                cursor = out.next_cursor.parse().unwrap();
                if cursor == ring.end { break; }
            }
            prop_assert_eq!(read, &data[data.len().saturating_sub(capacity)..]);
        }
    }

    #[test]
    fn fragmented_text_and_screen() {
        let mut h = History::new(1024, 4, 16);
        for byte in b"first\r\n\x1b[?1049h\x1b[31m5%\r100%\x08!\xc3\xa9\xff\x1b[0m" {
            h.push_raw(&[*byte]);
            h.push_text(&[*byte]);
        }
        let plain = h.read(Format::Plain, ReadMode::Full, 0, 1024).unwrap();
        assert_eq!(plain.output, "first\n5%\r100%\x08!é�");
        let screen = h.read(Format::Plain, ReadMode::Screen, 0, 1024).unwrap();
        assert_eq!(screen.alternate_screen, Some(true));
        assert!(screen.output.contains("100!é"));
        h.push_text(b"\x1b[?1049l");
        assert_eq!(
            h.read(Format::Plain, ReadMode::Screen, 0, 1024)
                .unwrap()
                .output,
            "first"
        );
    }

    #[test]
    fn text_and_screen_recover_after_a_long_fragmented_title() {
        let mut history = History::new(1024, 4, 16);
        history.push_text(b"\x1b]2;");
        for _ in 0..8 {
            history.push_text(&[b't'; 256]);
        }
        history.push_text(b"\x07ready");
        for mode in [ReadMode::Full, ReadMode::Screen] {
            assert_eq!(
                history.read(Format::Plain, mode, 0, 1024).unwrap().output,
                "ready"
            );
        }
    }

    #[test]
    fn enabled_cursor_reports_use_the_screen_position() {
        let mut history = History::new(1024, 8, 16);
        history.push_text(b"\x1b[6n");
        assert!(history.take_cursor_reports().is_empty());
        history.enable_cursor_reports();
        history.push_text(b"\x1b[3;6H\x1b[");
        history.push_text(b"6n");
        assert_eq!(history.take_cursor_reports(), b"\x1b[3;6R");
        assert!(history.take_cursor_reports().is_empty());
    }

    #[test]
    fn tail_and_full_align_text_and_reject_a_future_cursor() {
        let mut history = History::new(8, 4, 16);
        history.push_text("a🙂deéfg".as_bytes());
        let full = history.read(Format::Plain, ReadMode::Full, 0, 4).unwrap();
        assert_eq!(full.output, "de");
        assert!(full.truncated);
        let delta = history
            .read(Format::Compact, ReadMode::Delta, 0, 4)
            .unwrap();
        assert_eq!(full.next_cursor, delta.next_cursor);
        assert!(delta.history_gap);
        let second_page = history
            .read(
                Format::Plain,
                ReadMode::Delta,
                full.next_cursor.parse().unwrap(),
                4,
            )
            .unwrap();
        assert_eq!(second_page.output, "éfg");
        let tail = history.read(Format::Plain, ReadMode::Tail, 0, 4).unwrap();
        assert_eq!(tail.output, "éfg");
        assert!(
            history
                .read(Format::Plain, ReadMode::Delta, 100, 4)
                .is_err()
        );
    }
}
