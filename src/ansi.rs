//! ANSI sanitizer. Discord's `ansi` code blocks only understand a small SGR subset:
//! bold (1), underline (4), foreground 30-37 and background 40-47 (plus resets).
//! Everything else is mapped to that subset or dropped.

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style {
    pub bold: bool,
    pub underline: bool,
    /// 30..=37
    pub fg: Option<u8>,
    /// 40..=47
    pub bg: Option<u8>,
}

impl Style {
    pub fn is_default(&self) -> bool {
        *self == Style::default()
    }

    /// Full-state SGR sequence (starts with a reset so it is self-contained).
    pub fn sgr(&self) -> String {
        let mut s = String::from("\x1b[0");
        if self.bold {
            s.push_str(";1");
        }
        if self.underline {
            s.push_str(";4");
        }
        if let Some(f) = self.fg {
            s.push_str(&format!(";{f}"));
        }
        if let Some(b) = self.bg {
            s.push_str(&format!(";{b}"));
        }
        s.push('m');
        s
    }

    fn apply(&mut self, params: &[u32]) {
        if params.is_empty() {
            *self = Style::default();
            return;
        }
        let mut i = 0;
        while i < params.len() {
            let p = params[i];
            match p {
                0 => *self = Style::default(),
                1 => self.bold = true,
                22 => self.bold = false,
                4 => self.underline = true,
                24 => self.underline = false,
                30..=37 => self.fg = Some(p as u8),
                39 => self.fg = None,
                40..=47 => self.bg = Some(p as u8),
                49 => self.bg = None,
                90..=97 => self.fg = Some((p - 60) as u8),
                100..=107 => self.bg = Some((p - 60) as u8),
                38 | 48 => {
                    let (color, used) = extended(&params[i + 1..]);
                    if let Some(c) = color {
                        if p == 38 {
                            self.fg = Some(30 + c);
                        } else {
                            self.bg = Some(40 + c);
                        }
                    }
                    i += used;
                }
                _ => {}
            }
            i += 1;
        }
    }
}

/// Returns (0..=7 color, number of params consumed after the 38/48).
fn extended(rest: &[u32]) -> (Option<u8>, usize) {
    match rest.first() {
        Some(5) => match rest.get(1) {
            Some(&n) => (Some(idx256(n)), 2),
            None => (None, rest.len()),
        },
        Some(2) => {
            if rest.len() >= 4 {
                (Some(rgb(rest[1], rest[2], rest[3])), 4)
            } else {
                (None, rest.len())
            }
        }
        _ => (None, 0),
    }
}

fn rgb(r: u32, g: u32, b: u32) -> u8 {
    ((r > 127) as u8) | (((g > 127) as u8) << 1) | (((b > 127) as u8) << 2)
}

fn idx256(n: u32) -> u8 {
    match n {
        0..=7 => n as u8,
        8..=15 => (n - 8) as u8,
        16..=231 => {
            let m = n - 16;
            let (r, g, b) = (m / 36, (m / 6) % 6, m % 6);
            ((r >= 2) as u8) | (((g >= 2) as u8) << 1) | (((b >= 2) as u8) << 2)
        }
        232..=255 => {
            if n >= 244 {
                7
            } else {
                0
            }
        }
        _ => 7,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Ch(char),
    Set(Style),
}

#[derive(Default)]
pub struct Sanitizer {
    style: Style,
}

impl Sanitizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Convert one input line (with or without trailing newline) to items.
    /// Always ends with `Ch('\n')`. Style carries over between lines like a terminal.
    pub fn feed_line(&mut self, line: &str) -> Vec<Item> {
        let line = line.trim_end_matches('\n').trim_end_matches('\r');
        // Progress-bar style output: keep what the last carriage return left visible.
        let line = line.rsplit('\r').find(|s| !s.is_empty()).unwrap_or("");
        let mut out = Vec::new();
        let mut chars = line.chars().peekable();
        let mut ticks = 0;
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                ticks = 0;
                match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        let mut fin = None;
                        for n in chars.by_ref() {
                            if ('\u{40}'..='\u{7e}').contains(&n) {
                                fin = Some(n);
                                break;
                            }
                            params.push(n);
                        }
                        if fin == Some('m') {
                            let before = self.style;
                            let nums: Vec<u32> = if params.is_empty() {
                                vec![0]
                            } else {
                                params
                                    .split([';', ':'])
                                    .map(|p| p.parse().unwrap_or(0))
                                    .collect()
                            };
                            self.style.apply(&nums);
                            if self.style != before {
                                out.push(Item::Set(self.style));
                            }
                        }
                    }
                    Some(']') | Some('P') | Some('X') | Some('^') | Some('_') => {
                        // OSC / DCS / etc: skip to BEL or ST.
                        while let Some(n) = chars.next() {
                            if n == '\x07' {
                                break;
                            }
                            if n == '\x1b' {
                                chars.next();
                                break;
                            }
                        }
                    }
                    Some('(') | Some(')') | Some('*') | Some('+') | Some('#') | Some('%') => {
                        chars.next();
                    }
                    _ => {}
                }
                continue;
            }
            if c == '\t' {
                ticks = 0;
                for _ in 0..4 {
                    out.push(Item::Ch(' '));
                }
                continue;
            }
            if c.is_control() {
                continue;
            }
            if c == '`' {
                ticks += 1;
                if ticks == 3 {
                    // Break up ``` so the log cannot close our code block.
                    out.push(Item::Ch('\u{200b}'));
                    ticks = 1;
                }
            } else {
                ticks = 0;
            }
            out.push(Item::Ch(c));
        }
        out.push(Item::Ch('\n'));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &str) -> (String, Vec<Style>) {
        let mut san = Sanitizer::new();
        let items = san.feed_line(s);
        let mut text = String::new();
        let mut styles = vec![];
        for it in items {
            match it {
                Item::Ch(c) => text.push(c),
                Item::Set(s) => styles.push(s),
            }
        }
        (text, styles)
    }

    #[test]
    fn plain_text() {
        assert_eq!(run("hello").0, "hello\n");
    }

    #[test]
    fn basic_colors_kept() {
        let (t, s) = run("\x1b[1;31merr\x1b[0m ok");
        assert_eq!(t, "err ok\n");
        assert_eq!(s[0], Style { bold: true, fg: Some(31), ..Default::default() });
        assert!(s[1].is_default());
    }

    #[test]
    fn bright_maps_to_normal() {
        let (_, s) = run("\x1b[92mx");
        assert_eq!(s[0].fg, Some(32));
        let (_, s) = run("\x1b[101mx");
        assert_eq!(s[0].bg, Some(41));
    }

    #[test]
    fn extended_colors_map_to_nearest() {
        let (_, s) = run("\x1b[38;5;196mx"); // pure red in 256 palette
        assert_eq!(s[0].fg, Some(31));
        let (_, s) = run("\x1b[48;2;0;200;255mx"); // cyan-ish
        assert_eq!(s[0].bg, Some(46));
        let (_, s) = run("\x1b[38;5;9mx");
        assert_eq!(s[0].fg, Some(31));
    }

    #[test]
    fn unsupported_codes_dropped() {
        let (t, s) = run("\x1b[2K\x1b[1Ahi\x1b[3m\x1b[7m there\x1b[?25l");
        assert_eq!(t, "hi there\n");
        assert!(s.is_empty());
    }

    #[test]
    fn osc_and_charset_stripped() {
        let (t, _) = run("\x1b]0;title\x07abc\x1b(Bdef\x1b]8;;http://x\x1b\\link");
        assert_eq!(t, "abcdeflink\n");
    }

    #[test]
    fn carriage_return_progress() {
        assert_eq!(run("10%\r50%\r100%").0, "100%\n");
        assert_eq!(run("line\r\n").0, "line\n");
    }

    #[test]
    fn triple_backticks_escaped() {
        let (t, _) = run("a```b````c");
        assert!(!t.contains("```"));
        assert!(t.replace('\u{200b}', "").contains("a```b````c"));
    }

    #[test]
    fn style_persists_across_lines() {
        let mut san = Sanitizer::new();
        san.feed_line("\x1b[31mred");
        let items = san.feed_line("still");
        assert!(items.iter().all(|i| matches!(i, Item::Ch(_))));
        let items = san.feed_line("\x1b[0mdone");
        assert!(matches!(items[0], Item::Set(s) if s.is_default()));
    }

    #[test]
    fn tabs_and_controls() {
        assert_eq!(run("a\tb\x07c").0, "a    bc\n");
    }

    #[test]
    fn colon_separated_params() {
        let (_, s) = run("\x1b[38:5:34mx");
        assert_eq!(s[0].fg, Some(32));
    }
}
