use std::time::{Duration, Instant};

use ratatui::{
    buffer::{Buffer, Cell},
    layout::Rect,
};

use super::shade::STONE;

const SPAN: Duration = Duration::from_millis(480);
const GLYPHS: &[u8] = b"abcdefghiklmnoprstuvxz0123456789:=+-/*<>";
const GLYPH_SYMS: [&str; GLYPHS.len()] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "k", "l", "m", "n", "o", "p", "r", "s", "t", "u", "v", "x", "z", "0",
    "1", "2", "3", "4", "5", "6", "7", "8", "9", ":", "=", "+", "-", "/", "*", "<", ">",
];

#[inline(always)]
fn mix_x(x_mix: u32, y_step: u32) -> u32 {
    let mut seed = x_mix ^ y_step;
    seed = (seed ^ (seed >> 15)).wrapping_mul(0xc2b2_ae3d);
    seed = (seed ^ (seed >> 13)).wrapping_mul(0xc2b2_ae3d);
    seed = (seed ^ (seed >> 16)).wrapping_mul(0xc2b2_ae3d);
    seed ^ (seed >> 16)
}

#[inline]
fn noise_mix(x: u16, y_step: u32) -> u32 {
    mix_x(u32::from(x).wrapping_mul(0x9e37_79b1), y_step)
}

pub fn noise(x: u16, y: u16, step: u32) -> u32 {
    noise_mix(x, u32::from(y).wrapping_mul(0x85eb_ca77) ^ step)
}

pub fn glyph(seed: u32) -> char {
    char::from(GLYPHS[(seed % GLYPHS.len() as u32) as usize])
}

#[inline(always)]
fn glyph_sym(seed: u32) -> &'static str {
    GLYPH_SYMS[(seed % GLYPHS.len() as u32) as usize]
}

#[derive(Clone, Copy)]
struct BlendParams {
    skip_below: u32,
    old_from: u32,
    step: u32,
}

impl BlendParams {
    fn new(part: f64) -> Option<Self> {
        if part >= 1.0 || part.is_nan() {
            return None;
        }
        let skip_below = first_matching(|n| part < 0.3 + 0.7 * f64::from(n) / 1000.0);
        if skip_below >= 1000 {
            return None;
        }
        let old_from = first_matching(|n| part < 0.3 + 0.7 * f64::from(n) / 1000.0 - 0.45);
        Some(Self { skip_below, old_from, step: (part * 12.0) as u32 })
    }
}

#[derive(Debug, Default)]
pub struct Morph {
    key: String,
    area: Rect,
    old: Vec<Cell>,
    last: Vec<Cell>,
    since: Option<Instant>,
}

impl Morph {
    pub fn paint(&mut self, buf: &mut Buffer, area: Rect, key: String) {
        let same_area = area == self.area;
        let same_key = same_area && !key.is_empty() && key == self.key;
        let part = if same_area { self.part() } else { None };
        if part.is_none() {
            self.since = None;
        }
        if same_key && !self.last.is_empty() && part.is_none() {
            return;
        }
        let mut active = part;
        if !same_area {
            self.last.clear();
            self.area = area;
        } else if key != self.key && !self.last.is_empty() {
            std::mem::swap(&mut self.old, &mut self.last);
            self.since = Some(Instant::now());
            active = Some(0.0);
        }
        if !same_key {
            self.key = key;
        }
        let width = usize::from(area.width);
        let height = usize::from(area.height);
        let total = width * height;
        let blend_params = if width > 0 { active.and_then(BlendParams::new) } else { None };
        if width > 0 && height > 0 {
            let stride = usize::from(buf.area.width);
            let off_x = usize::from(area.x.saturating_sub(buf.area.x));
            let off_y = usize::from(area.y.saturating_sub(buf.area.y));
            if self.last.len() == total {
                let old = &self.old;
                let mut old_at = 0;
                for (row, dst_row) in self.last.chunks_exact_mut(width).enumerate() {
                    let start = (off_y + row) * stride + off_x;
                    if let Some(params) = blend_params
                        && old_at < old.len()
                    {
                        if let Some(src_row) = buf.content.get_mut(start..start + width) {
                            let old_end = (old_at + width).min(old.len());
                            capture_and_blend_row(
                                area.x,
                                area.y + row as u16,
                                dst_row,
                                src_row,
                                &old[old_at..old_end],
                                params,
                            );
                        }
                        old_at += width;
                    } else if let Some(src_row) = buf.content.get(start..start + width) {
                        for (dst, src) in dst_row.iter_mut().zip(src_row) {
                            dst.fg = src.fg;
                            dst.bg = src.bg;
                            dst.modifier = src.modifier;
                            dst.diff_option = src.diff_option;
                            let sym = src.symbol();
                            if dst.symbol() != sym {
                                dst.set_symbol(sym);
                            }
                        }
                    }
                }
            } else {
                self.last.clear();
                self.last.reserve(total);
                let old = &self.old;
                let mut old_at = 0;
                for row in 0..height {
                    let start = (off_y + row) * stride + off_x;
                    if let Some(src_row) = buf.content.get_mut(start..start + width) {
                        self.last.extend_from_slice(src_row);
                        if let Some(params) = blend_params
                            && old_at < old.len()
                        {
                            let old_end = (old_at + width).min(old.len());
                            blend_row(area.x, area.y + row as u16, src_row, &old[old_at..old_end], params);
                        }
                    }
                    if blend_params.is_some() {
                        old_at += width;
                    }
                }
            }
        } else {
            self.last.clear();
        }
    }

    pub fn moving(&self) -> bool {
        self.part().is_some()
    }

    fn part(&self) -> Option<f64> {
        let part = self.since?.elapsed().as_secs_f64() / SPAN.as_secs_f64();
        (part < 1.0).then_some(part)
    }
}

fn is_dot(sym: &str) -> bool {
    matches!(
        sym.as_bytes(),
        [b'#' | b'.'] | [0xc2, 0xb7] | [0xe2, 0x97, 0x8f] | [0xe2, 0x80, 0xa2] | [0xe2, 0x94, 0x80]
    )
}

fn first_matching(pred: impl Fn(u32) -> bool) -> u32 {
    let (mut lo, mut hi) = (0u32, 1000u32);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if pred(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

fn capture_and_blend_row(
    area_x: u16,
    y: u16,
    dst_row: &mut [Cell],
    src_row: &mut [Cell],
    old_row: &[Cell],
    params: BlendParams,
) {
    let y_mix = u32::from(y).wrapping_mul(0x85eb_ca77);
    let y_step7 = y_mix ^ 7;
    let y_step = y_mix ^ params.step;
    let mut x_mix = u32::from(area_x).wrapping_mul(0x9e37_79b1);
    let len = dst_row.len().min(src_row.len());
    let old_len = old_row.len().min(len);
    let (dst_head, dst_tail) = dst_row[..len].split_at_mut(old_len);
    let (src_head, src_tail) = src_row[..len].split_at_mut(old_len);
    let old_head = &old_row[..old_len];
    for ((dst, src), old) in dst_head.iter_mut().zip(src_head.iter_mut()).zip(old_head.iter()) {
        let x = x_mix;
        x_mix = x_mix.wrapping_add(0x9e37_79b1);
        dst.fg = src.fg;
        dst.bg = src.bg;
        dst.modifier = src.modifier;
        dst.diff_option = src.diff_option;
        let sym = src.symbol();
        if dst.symbol() != sym {
            dst.set_symbol(sym);
        }
        let old_sym = old.symbol();
        if sym == old_sym {
            continue;
        }
        let bucket = mix_x(x, y_step7) % 1000;
        if bucket < params.skip_below {
            continue;
        }
        let take_old = bucket >= params.old_from || is_dot(sym) || is_dot(old_sym);
        if take_old {
            src.set_symbol(old_sym);
            src.fg = old.fg;
        } else {
            src.set_symbol(glyph_sym(mix_x(x, y_step)));
            src.fg = STONE;
        }
    }
    for (dst, src) in dst_tail.iter_mut().zip(src_tail.iter()) {
        dst.fg = src.fg;
        dst.bg = src.bg;
        dst.modifier = src.modifier;
        dst.diff_option = src.diff_option;
        let sym = src.symbol();
        if dst.symbol() != sym {
            dst.set_symbol(sym);
        }
    }
}

fn blend_row(area_x: u16, y: u16, new_row: &mut [Cell], old_row: &[Cell], params: BlendParams) {
    let y_mix = u32::from(y).wrapping_mul(0x85eb_ca77);
    let y_step7 = y_mix ^ 7;
    let y_step = y_mix ^ params.step;
    let mut x_mix = u32::from(area_x).wrapping_mul(0x9e37_79b1);
    for (new, old) in new_row.iter_mut().zip(old_row) {
        let x = x_mix;
        x_mix = x_mix.wrapping_add(0x9e37_79b1);
        let new_sym = new.symbol();
        let old_sym = old.symbol();
        if new_sym == old_sym {
            continue;
        }
        let bucket = mix_x(x, y_step7) % 1000;
        if bucket < params.skip_below {
            continue;
        }
        let take_old = bucket >= params.old_from || is_dot(new_sym) || is_dot(old_sym);
        if take_old {
            new.set_symbol(old_sym);
            new.fg = old.fg;
        } else {
            new.set_symbol(glyph_sym(mix_x(x, y_step)));
            new.fg = STONE;
        }
    }
}

#[cfg(test)]
fn blend(buf: &mut Buffer, area: Rect, old: &[Cell], part: f64) {
    let width = usize::from(area.width);
    if width == 0 {
        return;
    }
    let Some(params) = BlendParams::new(part) else { return };
    let stride = usize::from(buf.area.width);
    let off_x = usize::from(area.x.saturating_sub(buf.area.x));
    let off_y = usize::from(area.y.saturating_sub(buf.area.y));
    let mut old_at = 0;
    for row in 0..usize::from(area.height) {
        if old_at >= old.len() {
            break;
        }
        let old_end = (old_at + width).min(old.len());
        let start = (off_y + row) * stride + off_x;
        if let Some(new_row) = buf.content.get_mut(start..start + width) {
            blend_row(area.x, area.y + row as u16, new_row, &old[old_at..old_end], params);
        }
        old_at += width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_dissolve_from_the_old_to_the_new_in_place() {
        let area = Rect::new(0, 0, 11, 1);
        let old = Buffer::with_lines(["fable  ●●··"]);
        let new = Buffer::with_lines(["5 hours●···"]);
        let at = |part: f64| {
            let mut buf = new.clone();
            blend(&mut buf, area, &old.content, part);
            buf.content.iter().map(|cell| cell.symbol().to_owned()).collect::<String>()
        };
        assert_eq!((at(0.0).as_str(), at(1.0).as_str()), ("fable  ●●··", "5 hours●···"));
        assert!(at(0.5) != at(0.0) && at(0.5) != at(1.0));
    }

    #[test]
    fn a_new_size_starts_without_a_change() {
        let mut morph = Morph::default();
        for (wide, key, moving) in [(9, "a", false), (9, "a", false), (9, "b", true), (8, "c", false)] {
            let area = Rect::new(0, 0, wide, 2);
            morph.paint(&mut Buffer::empty(area), area, key.into());
            assert_eq!(morph.moving(), moving, "{key}");
        }
    }

    #[test]
    fn glyph_syms_match_glyphs_table() {
        for (idx, &byte) in GLYPHS.iter().enumerate() {
            assert_eq!(GLYPH_SYMS[idx], char::from(byte).to_string());
        }
    }
}
