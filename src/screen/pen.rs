use ratatui::{
    buffer::{Buffer, Cell, CellDiffOption},
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Span,
};

use super::{
    font::Font,
    shade::{BONE, GROUND, LIGHT, RAISED, STONE},
    stage::Over,
};

pub struct Pen<'a, H> {
    pub buf: &'a mut Buffer,
    pub font: Font,
    pub beat: f64,
    pub alive: bool,
    pub hits: Vec<(Rect, H)>,
    pub over: Option<(u16, u16)>,
    pub tips: bool,
    pub tip: Option<String>,
}

const ASCII: [&str; 95] = [
    " ", "!", "\"", "#", "$", "%", "&", "'", "(", ")", "*", "+", ",", "-", ".", "/", "0", "1", "2", "3", "4", "5", "6",
    "7", "8", "9", ":", ";", "<", "=", ">", "?", "@", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M",
    "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "[", "\\", "]", "^", "_", "`", "a", "b", "c", "d",
    "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "{",
    "|", "}", "~",
];

pub(crate) fn ascii_sym(byte: u8) -> Option<&'static str> {
    ASCII.get(usize::from(byte.wrapping_sub(0x20))).copied()
}

fn is_single_width(ch: char) -> bool {
    matches!(
        ch,
        ' '..='~'
            | '·'
            | '×'
            | '•'
            | '…'
            | '\u{2190}'..='\u{2193}'
            | '\u{2500}'..='\u{257f}'
            | '\u{2580}'..='\u{259f}'
            | '■'
            | '□'
            | '▪'
            | '▫'
            | '▲'
            | '▼'
            | '◀'
            | '▶'
            | '▸'
            | '▾'
            | '◆'
            | '◇'
            | '◈'
            | '○'
            | '◎'
            | '●'
            | '◦'
            | '★'
            | '✦'
            | '✓'
            | '✗'
            | '\u{e000}'..='\u{f8ff}'
    )
}

#[inline]
fn fast_char_width(ch: char) -> Option<usize> {
    if ch.is_ascii() {
        return ((ch as u8).wrapping_sub(0x20) < 0x5f).then_some(1);
    }
    if ch >= '\u{3000}' {
        return match ch {
            '\u{3000}'..='\u{3029}'
            | '\u{3030}'..='\u{303e}'
            | '\u{3041}'..='\u{3096}'
            | '\u{30a1}'..='\u{30fe}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7a3}'
            | '\u{ff01}'..='\u{ff60}' => Some(2),
            '\u{e000}'..='\u{f8ff}' => Some(1),
            _ => None,
        };
    }
    if matches!(ch, '\u{0300}'..='\u{036f}') {
        return Some(0);
    }
    is_single_width(ch).then_some(1)
}

fn fast_width(text: &str) -> Option<usize> {
    let mut width = 0;
    for ch in text.chars() {
        width += fast_char_width(ch)?;
    }
    Some(width)
}

fn fast_single_width(text: &str) -> Option<usize> {
    let mut count = 0;
    for ch in text.chars() {
        if !is_single_width(ch) {
            return None;
        }
        count += 1;
    }
    Some(count)
}

fn is_fast_single_width(text: &str) -> bool {
    text.chars().all(is_single_width)
}

pub fn wide(text: &str) -> usize {
    if is_plain_ascii(text) {
        return text.len();
    }
    fast_width(text).unwrap_or_else(|| Span::raw(text).width())
}

fn is_plain_ascii(text: &str) -> bool {
    text.bytes().all(|byte| byte.wrapping_sub(0x20) < 0x5f)
}

pub(crate) fn char_width(ch: char, buf: &mut [u8; 4]) -> usize {
    if ch.is_ascii() {
        usize::from((ch as u8).wrapping_sub(0x20) < 0x5f)
    } else if let Some(width) = fast_char_width(ch) {
        width
    } else {
        Span::raw(&*ch.encode_utf8(buf)).width()
    }
}

pub fn fit(text: &str, width: usize) -> String {
    if is_plain_ascii(text) {
        if text.len() <= width {
            return text.to_owned();
        }
        return match width {
            0 => String::new(),
            1 => "…".to_owned(),
            _ => {
                let mut out = String::with_capacity(width - 1 + '…'.len_utf8());
                out.push_str(&text[..width - 1]);
                out.push('…');
                out
            }
        };
    }
    let room = width.saturating_sub(1);
    let mut total = 0;
    let mut cut = 0;
    let mut cutting = true;
    let mut all_fast = true;
    for (idx, ch) in text.char_indices() {
        let Some(cw) = fast_char_width(ch) else {
            all_fast = false;
            break;
        };
        let next = total + cw;
        if cutting {
            if next <= room {
                cut = idx + ch.len_utf8();
            } else {
                cutting = false;
            }
        }
        total = next;
        if total > width {
            if width == 0 {
                return String::new();
            }
            let mut out = String::with_capacity(cut + '…'.len_utf8());
            out.push_str(&text[..cut]);
            out.push('…');
            return out;
        }
    }
    if all_fast {
        return text.to_owned();
    }
    if Span::raw(text).width() <= width {
        return text.to_owned();
    }
    let mut left = room;
    let mut end = 0;
    let mut buf = [0; 4];
    for ch in text.chars() {
        let Some(rem) = left.checked_sub(char_width(ch, &mut buf)) else { break };
        left = rem;
        end += ch.len_utf8();
    }
    let mut out = String::with_capacity(end + if width > 0 { '…'.len_utf8() } else { 0 });
    out.push_str(&text[..end]);
    if width > 0 {
        out.push('…');
    }
    out
}

pub fn tail(text: &str, width: usize) -> &str {
    if is_plain_ascii(text) {
        return if text.len() <= width { text } else { &text[text.len() - width..] };
    }
    let mut acc = 0usize;
    let mut cut = text.len();
    let mut all_fast = true;
    for (idx, ch) in text.char_indices().rev() {
        let Some(cw) = fast_char_width(ch) else {
            all_fast = false;
            break;
        };
        let next = acc + cw;
        if next > width {
            return &text[cut..];
        }
        acc = next;
        cut = idx;
    }
    if all_fast {
        return text;
    }
    let total = Span::raw(text).width();
    if total <= width {
        return text;
    }
    let mut need = total - width;
    let mut drop_at = 0;
    let mut buf = [0; 4];
    for ch in text.chars() {
        if need == 0 {
            break;
        }
        if matches!(ch, '\u{200d}' | '\u{fe0f}') {
            let mut letters = text.chars();
            while wide(letters.as_str()) > width {
                letters.next();
            }
            return letters.as_str();
        }
        need = need.saturating_sub(char_width(ch, &mut buf));
        drop_at += ch.len_utf8();
    }
    let mut letters = text[drop_at..].chars();
    while wide(letters.as_str()) > width {
        letters.next();
    }
    letters.as_str()
}

impl<'a, H> Pen<'a, H> {
    pub fn new(buf: &'a mut Buffer, font: Font, beat: f64, alive: bool, over: &Over) -> Self {
        let cap = if buf.area.width < 64 || buf.area.height < 14 { 16 } else { 32 };
        Self { buf, font, beat, alive, hits: Vec::with_capacity(cap), over: over.at, tips: over.waited(), tip: None }
    }

    pub fn tip(&mut self, area: Rect, text: impl FnOnce(u16) -> String) {
        if let Some((x, _)) = self.over.filter(|spot| self.tips && area.contains((*spot).into())) {
            self.tip = Some(text(x - area.x)).filter(|text| !text.is_empty());
        }
    }

    pub fn end(mut self) -> Vec<(Rect, H)> {
        let Some((x, y)) = self.over else { return self.hits };
        let area = self.buf.area;
        let spot =
            self.hits.iter().rev().map(|(spot, _)| *spot).find(|spot| spot.height < 4 && spot.contains((x, y).into()));
        if let Some(spot) = spot {
            for at in spot.intersection(area).positions() {
                if self.buf[at].bg == GROUND {
                    self.buf[at].bg = RAISED;
                }
            }
        }
        if let Some(text) = self.tip.take() {
            let text = fit(&text, area.width.saturating_sub(4).into());
            let long = wide(&text) as u16 + 2;
            let x = (x + 1).min(area.right().saturating_sub(long + 1));
            let (top, end) = spot.map_or((y, y + 1), |spot| (spot.y, spot.bottom()));
            let y = if end < area.bottom() { end } else { top.saturating_sub(1) };
            let style = Style::reset().fg(GROUND).bg(BONE);
            let mid = self.style(x, y, " ", style);
            let mid = self.style(mid, y, &text, style);
            self.style(mid, y, " ", style);
        }
        self.hits
    }

    pub(crate) fn row_mut(&mut self, x: u16, y: u16, count: usize) -> Option<&mut [Cell]> {
        let area = self.buf.area;
        if count == 0 || y < area.y || y >= area.bottom() || x < area.x || x >= area.right() {
            return None;
        }
        let count = count.min(usize::from(area.right() - x));
        let row_start = usize::from(y - area.y) * usize::from(area.width) + usize::from(x - area.x);
        self.buf.content.get_mut(row_start..row_start + count)
    }

    pub(crate) fn repeat(&mut self, x: u16, y: u16, count: usize, sym: &str, color: Color) -> u16 {
        let Some(cells) = self.row_mut(x, y, count) else { return x };
        let wrote = cells.len() as u16;
        for cell in cells {
            cell.set_symbol(sym);
            cell.fg = color;
        }
        x.saturating_add(wrote)
    }

    fn style_ascii(&mut self, x: u16, y: u16, text: &str, style: Style) -> u16 {
        let area = self.buf.area;
        if y < area.y || y >= area.bottom() || x < area.x || x >= area.right() {
            return x;
        }
        let avail = usize::from(area.right() - x);
        let count = text.len().min(avail);
        let row_start = usize::from(y - area.y) * usize::from(area.width) + usize::from(x - area.x);
        if let Some(cells) = self.buf.content.get_mut(row_start..row_start + count)
            && let Some(bytes) = text.as_bytes().get(..count)
        {
            let fg = style.fg;
            let bg = style.bg;
            let add = style.add_modifier;
            let sub = style.sub_modifier;
            if bg.is_none() && sub.is_empty() {
                if let Some(fg) = fg {
                    if add.is_empty() {
                        for (cell, &byte) in cells.iter_mut().zip(bytes) {
                            if let Some(sym) = ascii_sym(byte) {
                                cell.set_symbol(sym);
                                cell.fg = fg;
                            }
                        }
                    } else {
                        for (cell, &byte) in cells.iter_mut().zip(bytes) {
                            if let Some(sym) = ascii_sym(byte) {
                                cell.set_symbol(sym);
                                cell.fg = fg;
                                cell.modifier |= add;
                            }
                        }
                    }
                } else {
                    for (cell, &byte) in cells.iter_mut().zip(bytes) {
                        if let Some(sym) = ascii_sym(byte) {
                            cell.set_symbol(sym);
                            cell.modifier |= add;
                        }
                    }
                }
            } else {
                for (cell, &byte) in cells.iter_mut().zip(bytes) {
                    if let Some(sym) = ascii_sym(byte) {
                        cell.set_symbol(sym);
                        if let Some(fg) = fg {
                            cell.fg = fg;
                        }
                        if let Some(bg) = bg {
                            cell.bg = bg;
                        }
                        if !sub.is_empty() {
                            cell.modifier.remove(sub);
                        }
                        cell.modifier |= add;
                    }
                }
            }
        }
        x.saturating_add(count as u16)
    }

    fn style_single_width(&mut self, x: u16, y: u16, text: &str, style: Style) -> u16 {
        let area = self.buf.area;
        if y < area.y || y >= area.bottom() || x < area.x || x >= area.right() {
            return x;
        }
        let avail = usize::from(area.right() - x);
        let row_start = usize::from(y - area.y) * usize::from(area.width) + usize::from(x - area.x);
        let max_end = (row_start + avail).min(self.buf.content.len());
        if let Some(cells) = self.buf.content.get_mut(row_start..max_end) {
            let fg = style.fg;
            let bg = style.bg;
            let add = style.add_modifier;
            let sub = style.sub_modifier;
            let mut col = 0u16;
            if bg.is_none() && sub.is_empty() {
                if let Some(fg) = fg {
                    if add.is_empty() {
                        for ((start, ch), cell) in text.char_indices().zip(cells.iter_mut()) {
                            cell.set_symbol(&text[start..start + ch.len_utf8()]);
                            cell.fg = fg;
                            col += 1;
                        }
                    } else {
                        for ((start, ch), cell) in text.char_indices().zip(cells.iter_mut()) {
                            cell.set_symbol(&text[start..start + ch.len_utf8()]);
                            cell.fg = fg;
                            cell.modifier |= add;
                            col += 1;
                        }
                    }
                } else {
                    for ((start, ch), cell) in text.char_indices().zip(cells.iter_mut()) {
                        cell.set_symbol(&text[start..start + ch.len_utf8()]);
                        cell.modifier |= add;
                        col += 1;
                    }
                }
            } else {
                for ((start, ch), cell) in text.char_indices().zip(cells.iter_mut()) {
                    cell.set_symbol(&text[start..start + ch.len_utf8()]);
                    if let Some(fg) = fg {
                        cell.fg = fg;
                    }
                    if let Some(bg) = bg {
                        cell.bg = bg;
                    }
                    if !sub.is_empty() {
                        cell.modifier.remove(sub);
                    }
                    cell.modifier |= add;
                    col += 1;
                }
            }
            return x.saturating_add(col);
        }
        x
    }

    pub fn style(&mut self, x: u16, y: u16, text: &str, style: Style) -> u16 {
        let area = self.buf.area;
        if y < area.y || y >= area.bottom() || x < area.x || x >= area.right() {
            return x;
        }
        if is_plain_ascii(text) {
            return self.style_ascii(x, y, text, style);
        }
        if is_fast_single_width(text) {
            return self.style_single_width(x, y, text, style);
        }
        let avail = usize::from(area.right() - x);
        self.buf.set_stringn(x, y, text, avail, style).0
    }

    pub(crate) fn fit_style(&mut self, x: u16, y: u16, text: &str, width: usize, style: Style) -> u16 {
        let area = self.buf.area;
        if width == 0 || y < area.y || y >= area.bottom() || x < area.x || x >= area.right() {
            return x;
        }
        if is_plain_ascii(text) {
            if text.len() <= width {
                return self.style_ascii(x, y, text, style);
            }
            if width == 1 {
                return self.style_single_width(x, y, "…", style);
            }
            let mid = self.style_ascii(x, y, &text[..width - 1], style);
            return self.style_single_width(mid, y, "…", style);
        }
        if let Some(len) = fast_single_width(text) {
            if len <= width {
                return self.style_single_width(x, y, text, style);
            }
            if width == 1 {
                return self.style_single_width(x, y, "…", style);
            }
            let keep = width - 1;
            let end = text.char_indices().nth(keep).map_or(text.len(), |(at, _)| at);
            let mid = self.style_single_width(x, y, &text[..end], style);
            return self.style_single_width(mid, y, "…", style);
        }
        if wide(text) <= width {
            return self.style(x, y, text, style);
        }
        let mut room = width.saturating_sub(1);
        let mut end = 0;
        let mut buf = [0; 4];
        for ch in text.chars() {
            let Some(left) = room.checked_sub(char_width(ch, &mut buf)) else { break };
            room = left;
            end += ch.len_utf8();
        }
        let mid = self.style(x, y, &text[..end], style);
        self.style_single_width(mid, y, "…", style)
    }

    pub(crate) fn fit_put(&mut self, x: u16, y: u16, text: &str, width: usize, color: Color) -> u16 {
        self.fit_style(x, y, text, width, Style::new().fg(color))
    }

    pub(crate) fn fit_bold(&mut self, x: u16, y: u16, text: &str, width: usize, color: Color) -> u16 {
        self.fit_style(x, y, text, width, Style::new().fg(color).add_modifier(Modifier::BOLD))
    }

    pub fn put(&mut self, x: u16, y: u16, text: &str, color: Color) -> u16 {
        self.style(x, y, text, Style::new().fg(color))
    }

    pub fn bold(&mut self, x: u16, y: u16, text: &str, color: Color) -> u16 {
        self.style(x, y, text, Style::new().fg(color).add_modifier(Modifier::BOLD))
    }

    pub fn right(&mut self, end: u16, y: u16, text: &str, color: Color) {
        self.put(end.saturating_sub(wide(text) as u16), y, text, color);
    }

    pub fn clear(&mut self, area: Rect, color: Color) {
        let buf_area = self.buf.area;
        if area == buf_area {
            for cell in &mut self.buf.content {
                if cell.symbol() != " " {
                    cell.set_symbol(" ");
                }
                cell.fg = BONE;
                cell.bg = color;
                cell.modifier = Modifier::empty();
                cell.diff_option = CellDiffOption::None;
            }
            return;
        }
        let area = area.intersection(buf_area);
        if area.is_empty() {
            return;
        }
        let stride = usize::from(buf_area.width);
        let width = usize::from(area.width);
        let off_x = usize::from(area.x - buf_area.x);
        let off_y = usize::from(area.y - buf_area.y);
        for row in 0..usize::from(area.height) {
            let start = (off_y + row) * stride + off_x;
            if let Some(cells) = self.buf.content.get_mut(start..start + width) {
                for cell in cells {
                    if cell.symbol() != " " {
                        cell.set_symbol(" ");
                    }
                    cell.fg = BONE;
                    cell.bg = color;
                    cell.modifier = Modifier::empty();
                    cell.diff_option = CellDiffOption::None;
                }
            }
        }
    }

    pub fn rich<T>(&self, rich: T, plain: T) -> T {
        if self.font == Font::Rich { rich } else { plain }
    }

    pub fn tab(&mut self, x: u16, y: u16, text: &str, on: Option<(Color, Color)>, hit: H) -> u16 {
        let (left, right, style) = match (on, self.font) {
            (Some((ink, back)), Font::Rich) => (" ", " ", Style::new().fg(ink).bg(back).add_modifier(Modifier::BOLD)),
            (Some(_), Font::Plain) => ("[", "]", Style::new().fg(LIGHT).add_modifier(Modifier::BOLD)),
            (None, _) => (" ", " ", Style::new().fg(STONE)),
        };
        let end = if is_plain_ascii(text) {
            let mid = self.style_ascii(x, y, left, style);
            let mid = self.style_ascii(mid, y, text, style);
            self.style_ascii(mid, y, right, style)
        } else if is_fast_single_width(text) {
            let mid = self.style_ascii(x, y, left, style);
            let mid = self.style_single_width(mid, y, text, style);
            self.style_ascii(mid, y, right, style)
        } else {
            self.style(x, y, &format!("{left}{text}{right}"), style)
        };
        self.hits.push((Rect::new(x, y, end.saturating_sub(x), 1), hit));
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_single_width_matches_span_width() {
        let mut buf = [0u8; 4];
        for code in 0x20u32..=0x10000 {
            let Some(ch) = char::from_u32(code) else { continue };
            if is_single_width(ch) {
                let s = ch.encode_utf8(&mut buf);
                assert_eq!(Span::raw(&*s).width(), 1, "U+{code:04X} ({s:?})");
            }
        }
    }

    #[test]
    fn fast_char_width_ranges_match_span_width() {
        let mut buf = [0u8; 4];
        for code in 0x0300u32..=0x036f {
            let Some(ch) = char::from_u32(code) else { continue };
            let s = ch.encode_utf8(&mut buf);
            assert_eq!(fast_char_width(ch), Some(0), "U+{code:04X}");
            assert_eq!(Span::raw(&*s).width(), 0, "U+{code:04X} ({s:?})");
        }
        for range in [
            0x3000u32..=0x3029,
            0x3030..=0x303e,
            0x3041..=0x3096,
            0x30a1..=0x30fe,
            0x4e00..=0x9fff,
            0xac00..=0xd7a3,
            0xff01..=0xff60,
        ] {
            for code in range {
                let Some(ch) = char::from_u32(code) else { continue };
                let s = ch.encode_utf8(&mut buf);
                assert_eq!(fast_char_width(ch), Some(2), "U+{code:04X}");
                assert_eq!(Span::raw(&*s).width(), 2, "U+{code:04X} ({s:?})");
            }
        }
    }

    #[test]
    fn fit_tail_and_wide_handle_unicode_accurately() {
        let sample = "日本語テストe\u{0301}한글ＡＢＣ";
        assert_eq!(wide(sample), Span::raw(sample).width());
        for w in 0..=wide(sample) + 2 {
            assert!(wide(&fit(sample, w)) <= w);
            assert!(wide(tail(sample, w)) <= w);
        }
        assert_eq!(fit("\u{5de5}\u{5de5}", 3), "\u{5de5}…");
        assert_eq!(tail("\u{5de5}\u{5de5}a", 3), "\u{5de5}a");
        assert_eq!(tail("e\u{0301}ab", 2), "\u{0301}ab");
        assert_eq!(tail("ae\u{0301}b", 2), "e\u{0301}b");
        assert_eq!(tail("ae\u{0301}", 1), "e\u{0301}");
        assert_eq!(tail("abe\u{0301}c", 2), "e\u{0301}c");
        assert_eq!(tail("e\u{0301}e\u{0301}", 1), "\u{0301}e\u{0301}");
        assert_eq!(tail("e\u{0301}", 0), "\u{0301}");
        for case in
            [sample, "e\u{0301}ab", "ae\u{0301}b", "abe\u{0301}c", "日本語e\u{0301}テスト", "e\u{0301}\u{0301}ab"]
        {
            let total = fast_width(case).unwrap_or_default();
            for w in 0..=total + 2 {
                let expected = if total <= w {
                    case
                } else {
                    let mut need = total - w;
                    let mut drop_at = 0;
                    for ch in case.chars() {
                        if need == 0 {
                            break;
                        }
                        need = need.saturating_sub(fast_char_width(ch).unwrap_or(0));
                        drop_at += ch.len_utf8();
                    }
                    &case[drop_at..]
                };
                assert_eq!(tail(case, w), expected, "{case:?} width={w}");
            }
        }
        let zwj = "👩\u{200d}💻abc";
        assert_eq!(wide(zwj), Span::raw(zwj).width());
        assert_eq!(tail(zwj, 3), "abc");
    }
}
