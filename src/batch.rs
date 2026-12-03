//! Packs sanitized log items into ```ansi blocks, filling each block to the
//! character limit. Blocks break only at line boundaries: when the next
//! character would overflow, the block is closed at its last newline and the
//! partial line moves to the next block. A single line longer than a block is
//! hard-split mid-line, since it cannot fit any other way. Style is
//! re-established at the start of every block so colors survive block/request
//! boundaries.
use crate::ansi::{Item, Style};

/// "```ansi\n" + "\n```"
pub const FENCE_OVERHEAD: usize = 8 + 4;
pub const CONTENT_LIMIT: usize = 2000;
pub const EMBED_DESC_LIMIT: usize = 4096;
/// Discord caps the sum of all embed text per message.
pub const EMBED_TOTAL_LIMIT: usize = 6000;

/// Block sizes (total chars including fences) for one request.
pub fn units_content_only() -> Vec<usize> {
    vec![CONTENT_LIMIT]
}

/// content (2000) + two embeds totalling 6000 = 8000 chars per request.
pub fn units_with_embeds() -> Vec<usize> {
    vec![CONTENT_LIMIT, EMBED_DESC_LIMIT, EMBED_TOTAL_LIMIT - EMBED_DESC_LIMIT]
}

pub struct Batcher {
    units: Vec<usize>,
    blocks: Vec<String>,
    cur: String,
    cur_len: usize,
    want: Style,
    emitted: Style,
    ready: Vec<Vec<String>>,
}

impl Batcher {
    pub fn new(units: Vec<usize>) -> Self {
        assert!(!units.is_empty() && units.iter().all(|&u| u > FENCE_OVERHEAD + 64));
        Batcher {
            units,
            blocks: vec![],
            cur: String::new(),
            cur_len: 0,
            want: Style::default(),
            emitted: Style::default(),
            ready: vec![],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cur.is_empty() && self.blocks.is_empty()
    }

    pub fn push_items(&mut self, items: &[Item]) {
        for it in items {
            match *it {
                Item::Set(s) => self.want = s,
                Item::Ch(c) => self.put(c),
            }
        }
    }

    /// Requests that are completely full.
    pub fn take_ready(&mut self) -> Vec<Vec<String>> {
        std::mem::take(&mut self.ready)
    }

    /// Close the partial block and return everything pending (full and partial requests).
    pub fn flush(&mut self) -> Vec<Vec<String>> {
        self.close_block();
        if !self.blocks.is_empty() {
            let b = std::mem::take(&mut self.blocks);
            self.ready.push(b);
        }
        self.take_ready()
    }

    fn put(&mut self, c: char) {
        if c == '\n' && self.cur.is_empty() {
            return;
        }
        loop {
            let cap = self.units[self.blocks.len()] - FENCE_OVERHEAD;
            let sgr = if c != '\n' && self.emitted != self.want {
                Some(self.want.sgr())
            } else {
                None
            };
            let need = sgr.as_ref().map_or(0, |s| s.len()) + c.len_utf16();
            if self.cur_len + need > cap && !self.cur.is_empty() {
                if !self.close_block_at_last_newline() {
                    self.close_block();
                }
                continue;
            }
            if let Some(s) = sgr {
                self.cur.push_str(&s);
                self.emitted = self.want;
            }
            self.cur.push(c);
            self.cur_len += need;
            break;
        }
    }

    /// Split the pending block at its last newline: everything before it
    /// becomes a closed block, the partial line after it stays pending. The
    /// kept tail is replayed through `put` so the current style is
    /// re-established at the start of the new block. Returns false when there
    /// is no usable newline to split at (caller falls back to a hard split).
    fn close_block_at_last_newline(&mut self) -> bool {
        let Some(idx) = self.cur.rfind('\n') else {
            return false;
        };
        if self.cur[..idx].trim_end().is_empty() {
            return false;
        }
        let tail: Vec<char> = self.cur[idx + 1..].chars().collect();
        let head = self.cur[..idx].trim_end().to_string();
        self.push_block(head);
        self.cur.clear();
        self.cur_len = 0;
        self.emitted = Style::default();
        for c in tail {
            self.put(c);
        }
        true
    }

    fn close_block(&mut self) {
        let body = self.cur.trim_end();
        if !body.is_empty() {
            self.push_block(body.to_string());
        }
        self.cur.clear();
        self.cur_len = 0;
        self.emitted = Style::default();
    }

    fn push_block(&mut self, body: String) {
        self.blocks.push(format!("```ansi\n{body}\n```"));
        if self.blocks.len() == self.units.len() {
            let b = std::mem::take(&mut self.blocks);
            self.ready.push(b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::Sanitizer;

    fn utf16(s: &str) -> usize {
        s.encode_utf16().count()
    }

    fn feed(b: &mut Batcher, san: &mut Sanitizer, line: &str) {
        let items = san.feed_line(line);
        b.push_items(&items);
    }

    #[test]
    fn small_input_single_block() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        feed(&mut b, &mut s, "hello");
        feed(&mut b, &mut s, "world");
        assert!(b.take_ready().is_empty());
        let out = b.flush();
        assert_eq!(out, vec![vec!["```ansi\nhello\nworld\n```".to_string()]]);
        assert!(b.is_empty());
        assert!(b.flush().is_empty());
    }

    #[test]
    fn blocks_never_exceed_limit_and_are_nearly_full() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        for i in 0..400 {
            feed(&mut b, &mut s, &format!("\x1b[3{}mline {i} é😀 {}\x1b[0m", i % 8, "x".repeat(i % 97)));
        }
        let mut reqs = b.take_ready();
        reqs.extend(b.flush());
        assert!(reqs.len() > 3);
        for (n, r) in reqs.iter().enumerate() {
            assert_eq!(r.len(), 1);
            assert!(utf16(&r[0]) <= CONTENT_LIMIT, "{}", utf16(&r[0]));
            if n + 1 < reqs.len() {
                // full blocks are within one line-fragment of the limit
                assert!(utf16(&r[0]) > CONTENT_LIMIT - 130, "{}", utf16(&r[0]));
            }
        }
    }

    #[test]
    fn long_line_is_split_to_exact_fill() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        feed(&mut b, &mut s, &"a".repeat(5000));
        let mut reqs = b.take_ready();
        reqs.extend(b.flush());
        assert_eq!(reqs.len(), 3);
        assert_eq!(utf16(&reqs[0][0]), 2000);
        assert_eq!(utf16(&reqs[1][0]), 2000);
        let total: usize = reqs.iter().map(|r| r[0].trim_start_matches("```ansi\n").matches('a').count()).sum();
        assert_eq!(total, 5000);
    }

    #[test]
    fn blocks_split_at_newlines_not_mid_line() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        let line1 = "x".repeat(1500);
        let line2 = "y".repeat(900);
        feed(&mut b, &mut s, &line1);
        feed(&mut b, &mut s, &line2);
        let mut reqs = b.take_ready();
        reqs.extend(b.flush());
        // 1500 + 900 chars overflow one 2000 block; the break must land on the
        // line boundary, not partway through line2.
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0][0], format!("```ansi\n{line1}\n```"));
        assert_eq!(reqs[1][0], format!("```ansi\n{line2}\n```"));
    }

    #[test]
    fn newline_split_reestablishes_style_in_next_block() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        let line1 = "r".repeat(1500);
        let line2 = "r".repeat(900);
        feed(&mut b, &mut s, &format!("\x1b[1;31m{line1}"));
        feed(&mut b, &mut s, &line2);
        let mut reqs = b.take_ready();
        reqs.extend(b.flush());
        assert_eq!(reqs.len(), 2);
        assert!(reqs[0][0].starts_with("```ansi\n\x1b[0;1;31m"));
        assert!(reqs[1][0].starts_with("```ansi\n\x1b[0;1;31m"));
        assert_eq!(reqs[0][0].matches('r').count(), 1500);
        assert_eq!(reqs[1][0].matches('r').count(), 900);
    }

    #[test]
    fn style_reestablished_in_next_block() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        feed(&mut b, &mut s, &format!("\x1b[1;31m{}", "r".repeat(3000)));
        let mut reqs = b.take_ready();
        reqs.extend(b.flush());
        assert_eq!(reqs.len(), 2);
        assert!(reqs[0][0].starts_with("```ansi\n\x1b[0;1;31mrrr"));
        assert!(reqs[1][0].starts_with("```ansi\n\x1b[0;1;31mrrr"));
    }

    #[test]
    fn reset_emitted_when_style_cleared() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        feed(&mut b, &mut s, "\x1b[32mgreen\x1b[0m plain");
        let out = b.flush();
        assert_eq!(out[0][0], "```ansi\n\x1b[0;32mgreen\x1b[0m plain\n```");
    }

    #[test]
    fn embed_mode_packs_8000_chars_per_request() {
        let mut b = Batcher::new(units_with_embeds());
        let mut s = Sanitizer::new();
        for _ in 0..200 {
            feed(&mut b, &mut s, &"z".repeat(99));
        }
        let ready = b.take_ready();
        assert!(!ready.is_empty());
        let r = &ready[0];
        assert_eq!(r.len(), 3);
        assert!(utf16(&r[0]) <= 2000);
        assert!(utf16(&r[1]) <= 4096);
        assert!(utf16(&r[2]) <= 1904);
        assert!(utf16(&r[1]) + utf16(&r[2]) <= EMBED_TOTAL_LIMIT);
        // blocks break at line boundaries, so each block can fall short of its
        // limit by up to one 100-char line
        assert!(utf16(&r[0]) + utf16(&r[1]) + utf16(&r[2]) > 7600);
    }

    #[test]
    fn blank_lines_inside_kept_edges_trimmed() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        feed(&mut b, &mut s, "");
        feed(&mut b, &mut s, "a");
        feed(&mut b, &mut s, "");
        feed(&mut b, &mut s, "b");
        feed(&mut b, &mut s, "");
        assert_eq!(b.flush()[0][0], "```ansi\na\n\nb\n```");
    }

    #[test]
    fn whitespace_only_input_sends_nothing() {
        let mut b = Batcher::new(units_content_only());
        let mut s = Sanitizer::new();
        feed(&mut b, &mut s, "");
        feed(&mut b, &mut s, "   ");
        assert!(b.flush().is_empty());
    }
}
