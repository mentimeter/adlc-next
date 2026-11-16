//! Small, deterministic terminal-cell widths. No locale or terminal state is read.
//! Emoji joins, modifiers and flag pairs stay together when cutting. Rendering
//! pins columns with cursor moves so terminal-specific emoji widths cannot drift.

fn zero(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036f | 0x0483..=0x0489 | 0x0591..=0x05bd | 0x05bf |
        0x05c1..=0x05c2 | 0x05c4..=0x05c5 | 0x05c7 | 0x0610..=0x061a |
        0x064b..=0x065f | 0x0670 | 0x06d6..=0x06dc | 0x06df..=0x06e4 |
        0x06e7..=0x06e8 | 0x06ea..=0x06ed | 0x0711 | 0x0730..=0x074a |
        0x07a6..=0x07b0 | 0x07eb..=0x07f3 | 0x0816..=0x082d |
        0x0859..=0x085b | 0x08d3..=0x0902 | 0x093a | 0x093c |
        0x0941..=0x0948 | 0x094d | 0x0951..=0x0957 | 0x0962..=0x0963 |
        0x0e31 | 0x0e34..=0x0e3a | 0x0e47..=0x0e4e |
        0x0eb1 | 0x0eb4..=0x0ebc | 0x0ec8..=0x0ecd |
        0x1160..=0x11ff | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200b..=0x200f |
        0x202a..=0x202e | 0x2060..=0x206f | 0x20d0..=0x20ff |
        0x302a..=0x302f | 0x3099..=0x309a | 0xfe00..=0xfe0f |
        0xfe20..=0xfe2f | 0xfeff | 0x1f3fb..=0x1f3ff | 0xe0100..=0xe01ef)
}

fn cells(c: char) -> usize {
    if zero(c) || c.is_control() {
        0
    } else if matches!(c as u32,
        0x1100..=0x115f | 0x231a..=0x231b | 0x2329..=0x232a |
        0x23e9..=0x23ec | 0x23f0 | 0x23f3 | 0x25fd..=0x25fe |
        0x2614..=0x2615 | 0x2630..=0x2637 | 0x2648..=0x2653 | 0x267f |
        0x268a..=0x268f | 0x2693 | 0x26a1 |
        0x26aa..=0x26ab | 0x26bd..=0x26be | 0x26c4..=0x26c5 | 0x26ce |
        0x26d4 | 0x26ea | 0x26f2..=0x26f3 | 0x26f5 | 0x26fa | 0x26fd |
        0x2705 | 0x270a..=0x270b | 0x2728 | 0x274c | 0x274e |
        0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27b0 | 0x27bf |
        0x2b1b..=0x2b1c | 0x2b50 | 0x2b55 | 0x2e80..=0x303e |
        0x3040..=0xa4cf | 0xa960..=0xa97f | 0xac00..=0xd7a3 | 0xf900..=0xfaff |
        0xfe10..=0xfe19 | 0xfe30..=0xfe6f | 0xff01..=0xff60 |
        0xffe0..=0xffe6 | 0x16fe0..=0x16fe4 | 0x16ff0..=0x16ff6 |
        0x17000..=0x18dff | 0x1aff0..=0x1b2ff | 0x1d300..=0x1d376 |
        0x1f000..=0x1faff | 0x20000..=0x3fffd)
    {
        2
    } else {
        1
    }
}

// Wide ranges follow Unicode 17 EastAsianWidth.txt, rounding gaps within the
// blocks above wider rather than risking overflow. No dependency is needed.
// https://www.unicode.org/Public/17.0.0/ucd/EastAsianWidth.txt
fn emoji_base(c: char) -> bool {
    matches!(c as u32, 0x23 | 0x2a | 0x30..=0x39 | 0xa9 | 0xae |
        0x203c | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x2199 | 0x21a9..=0x21aa |
        0x231a..=0x231b | 0x2328 | 0x23cf | 0x23e9..=0x23fa | 0x24c2 |
        0x25aa..=0x25ab | 0x25b6 | 0x25c0 | 0x25fb..=0x25fe | 0x2600..=0x27bf |
        0x2934..=0x2935 | 0x2b05..=0x2b07 | 0x2b1b..=0x2b1c | 0x2b50 | 0x2b55 |
        0x3030 | 0x303d | 0x3297 | 0x3299 | 0x1f000..=0x1faff)
}

fn regional(c: char) -> bool {
    matches!(c as u32, 0x1f1e6..=0x1f1ff)
}

// This is a terminal-cell model, not a complete Unicode grapheme segmenter.
// Keep modifiers, flag pairs and joined bases in one indivisible display unit.
fn units(text: &str) -> Vec<(&str, usize)> {
    let mut result = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let mut width = cells(c);
        let mut base = c;
        let mut emoji = emoji_base(c);
        if regional(c) && chars.peek().is_some_and(|(_, next)| regional(*next)) {
            chars.next();
        }
        while let Some(&(_, mark)) = chars.peek() {
            if mark == '\u{200d}' {
                chars.next();
                while chars
                    .peek()
                    .is_some_and(|(_, c)| zero(*c) && *c != '\u{200d}')
                {
                    chars.next();
                }
                if let Some((_, joined)) = chars.next() {
                    emoji |= emoji_base(joined);
                    width = if emoji {
                        width.max(cells(joined))
                    } else {
                        width + cells(joined)
                    };
                    base = joined;
                }
                continue;
            }
            if !zero(mark) {
                break;
            }
            if mark == '\u{fe0f}' && emoji_base(base) && width != 0 {
                width = width.max(2);
            }
            chars.next();
        }
        let end = chars.peek().map_or(text.len(), |(i, _)| *i);
        result.push((&text[start..end], width));
    }
    result
}

pub fn display_width(text: &str) -> usize {
    units(text).iter().map(|(_, width)| width).sum()
}

pub fn cut_end(text: &str, cols: usize) -> String {
    cut_end_with(text, cols, '…')
}

pub fn cut_middle(text: &str, cols: usize) -> String {
    cut_middle_with(text, cols, '…')
}

pub fn cut_end_with(text: &str, cols: usize, ellipsis: char) -> String {
    cut(text, cols, false, ellipsis)
}

pub fn cut_middle_with(text: &str, cols: usize, ellipsis: char) -> String {
    cut(text, cols, true, ellipsis)
}

fn cut(text: &str, cols: usize, middle: bool, ellipsis: char) -> String {
    let units = units(text);
    if units.iter().map(|(_, w)| w).sum::<usize>() <= cols {
        return text.into();
    }
    if cols == 0 {
        return String::new();
    }
    let left = if middle { cols / 2 } else { cols - 1 };
    let right = cols - 1 - left;
    let mut used = 0;
    let mut output = String::new();
    for (text, w) in &units {
        if used + w > left {
            break;
        }
        output.push_str(text);
        used += w;
    }
    output.push(ellipsis);
    if middle {
        let mut used = 0;
        let suffix: Vec<_> = units
            .iter()
            .rev()
            .take_while(|(_, w)| {
                used += w;
                used <= right
            })
            .collect();
        for (text, _) in suffix.into_iter().rev() {
            output.push_str(text);
        }
    }
    output
}

/// Untrusted saved text must not add rows, escapes or directional controls.
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || matches!(c as u32, 0x2028..=0x202e | 0x2066..=0x2069) {
                ' '
            } else {
                c
            }
        })
        .collect()
}
