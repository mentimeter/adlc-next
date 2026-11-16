//! Small, deterministic terminal-cell widths. No locale or terminal state is read.
//! ZWJ sequences count their bases separately; terminals may join them. Rendering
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
        0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200b..=0x200f |
        0x202a..=0x202e | 0x2060..=0x206f | 0x20d0..=0x20ff |
        0x302a..=0x302f | 0x3099..=0x309a | 0xfe00..=0xfe0f |
        0xfe20..=0xfe2f | 0xe0100..=0xe01ef)
}

fn cells(c: char) -> usize {
    if zero(c) || c.is_control() {
        0
    } else if matches!(c as u32,
        0x1100..=0x115f | 0x231a..=0x231b | 0x2329..=0x232a |
        0x23e9..=0x23ec | 0x23f0 | 0x23f3 | 0x25fd..=0x25fe |
        0x2614..=0x2615 | 0x2648..=0x2653 | 0x267f | 0x2693 | 0x26a1 |
        0x26aa..=0x26ab | 0x26bd..=0x26be | 0x26c4..=0x26c5 | 0x26ce |
        0x26d4 | 0x26ea | 0x26f2..=0x26f3 | 0x26f5 | 0x26fa | 0x26fd |
        0x2705 | 0x270a..=0x270b | 0x2728 | 0x274c | 0x274e |
        0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27b0 | 0x27bf |
        0x2b1b..=0x2b1c | 0x2b50 | 0x2b55 | 0x2e80..=0x303e |
        0x3040..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff |
        0xfe10..=0xfe19 | 0xfe30..=0xfe6f | 0xff01..=0xff60 |
        0xffe0..=0xffe6 | 0x1f000..=0x1faff | 0x20000..=0x3fffd)
    {
        2
    } else {
        1
    }
}

// Keep zero-width characters with their base, including when cutting a suffix.
// VS16 promotes even a normally narrow base to the emoji presentation width.
fn units(text: &str) -> Vec<(&str, usize)> {
    let mut result = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let mut width = cells(c);
        while let Some(&(_, mark)) = chars.peek() {
            if !zero(mark) {
                break;
            }
            if mark == '\u{fe0f}' && width != 0 {
                width = 2;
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
    cut(text, cols, false)
}

pub fn cut_middle(text: &str, cols: usize) -> String {
    cut(text, cols, true)
}

fn cut(text: &str, cols: usize, middle: bool) -> String {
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
    output.push('…');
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
