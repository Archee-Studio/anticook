use std::env;

use ratatui::{buffer::Buffer, style::Color};

use super::theme::{Rgb, bright};

pub const GROUND: Color = Color::Rgb(0x28, 0x2c, 0x33);
pub const RAISED: Color = Color::Rgb(0x36, 0x3c, 0x46);
pub const FAINT: Color = Color::Rgb(0x59, 0x60, 0x6e);
pub const ASH: Color = Color::Rgb(0x87, 0x8a, 0x98);
pub const STONE: Color = Color::Rgb(0xa9, 0xaf, 0xbc);
pub const BONE: Color = Color::Rgb(0xdc, 0xe0, 0xe5);
pub const LIGHT: Color = Color::Rgb(0xff, 0xff, 0xff);
pub const CRIMSON: Color = Color::Rgb(0xec, 0x2f, 0x50);
pub const STEEL: Color = Color::Rgb(0x74, 0xad, 0xe8);
pub const AMBER: Color = Color::Rgb(0xde, 0xc1, 0x84);

#[inline(always)]
fn map_fg(fg: Color, faint: Color, ash: Color, stone: Color, steel: Color, ground_ink: Color) -> Color {
    match fg {
        BONE | LIGHT => Color::Reset,
        STONE => stone,
        ASH => ash,
        FAINT => faint,
        STEEL => steel,
        AMBER => Color::Yellow,
        CRIMSON => Color::Red,
        GROUND => ground_ink,
        other => other,
    }
}

#[derive(Clone, Copy)]
struct Palette {
    faint: Color,
    ash: Color,
    stone: Color,
    steel: Color,
    ground_ink: Color,
    raised_bg: Color,
    bone_bg: Color,
}

#[inline(always)]
fn own_apply(buf: &mut Buffer, pal: Palette) {
    let mut prev_fg = BONE;
    let mut prev_fg_out = Color::Reset;
    for cell in &mut buf.content {
        let bg = cell.bg;
        if bg == GROUND {
            cell.bg = Color::Reset;
        } else {
            match bg {
                Color::Reset => {}
                RAISED => cell.bg = pal.raised_bg,
                BONE => {
                    cell.fg = pal.ground_ink;
                    cell.bg = pal.bone_bg;
                    continue;
                }
                CRIMSON => {
                    cell.fg = pal.ground_ink;
                    cell.bg = Color::Red;
                    continue;
                }
                AMBER => {
                    cell.fg = pal.ground_ink;
                    cell.bg = Color::Yellow;
                    continue;
                }
                STEEL => {
                    cell.fg = pal.ground_ink;
                    cell.bg = pal.steel;
                    continue;
                }
                _ => {}
            }
        }
        let fg = cell.fg;
        if fg == prev_fg {
            cell.fg = prev_fg_out;
        } else {
            prev_fg = fg;
            prev_fg_out = map_fg(fg, pal.faint, pal.ash, pal.stone, pal.steel, pal.ground_ink);
            cell.fg = prev_fg_out;
        }
    }
}

fn own_known(buf: &mut Buffer, ground: Rgb, ink: Rgb) {
    let mix = |part: f64| {
        let [red, green, blue] =
            [0, 1, 2].map(|at| (f64::from(ground[at]) * (1.0 - part) + f64::from(ink[at]) * part).round() as u8);
        Color::Rgb(red, green, blue)
    };
    let steel = if bright(ground) { Color::Blue } else { Color::LightBlue };
    own_apply(
        buf,
        Palette {
            faint: mix(0.3),
            ash: mix(0.55),
            stone: mix(0.75),
            steel,
            ground_ink: mix(0.0),
            raised_bg: mix(0.1),
            bone_bg: mix(0.85),
        },
    );
}

fn own_plain(buf: &mut Buffer, is_bright: bool) {
    let steel = if is_bright { Color::Blue } else { Color::LightBlue };
    own_apply(
        buf,
        Palette {
            faint: Color::DarkGray,
            ash: Color::DarkGray,
            stone: Color::Reset,
            steel,
            ground_ink: Color::Black,
            raised_bg: Color::Reset,
            bone_bg: Color::Gray,
        },
    );
}

pub fn own(buf: &mut Buffer, ground: Option<Rgb>, ink: Option<Rgb>) {
    if let (Some(ground), Some(ink)) = (ground, ink) {
        own_known(buf, ground, ink);
    } else {
        own_plain(buf, ground.is_some_and(bright));
    }
}

pub fn full() -> bool {
    let has = |name: &str, any: &[&str]| {
        env::var(name).is_ok_and(|value| any.iter().any(|known| value.to_lowercase().contains(known)))
    };
    cfg!(windows)
        || has("COLORTERM", &["truecolor", "24bit"])
        || has("TERM", &["ghostty", "kitty", "direct", "alacritty"])
        || has("TERM_PROGRAM", &["ghostty", "wezterm", "iterm", "vscode", "zed"])
}

pub fn thin(buf: &mut Buffer) {
    let mut prev_bg = GROUND;
    let mut prev_bg_out = indexed_rgb(0x28, 0x2c, 0x33);
    let mut prev_fg = BONE;
    let mut prev_fg_out = indexed_rgb(0xdc, 0xe0, 0xe5);
    for cell in &mut buf.content {
        let bg = cell.bg;
        if bg == prev_bg {
            cell.bg = prev_bg_out;
        } else if let Color::Rgb(r, g, b) = bg {
            prev_bg = bg;
            prev_bg_out = indexed_rgb(r, g, b);
            cell.bg = prev_bg_out;
        }
        let fg = cell.fg;
        if fg == prev_fg {
            cell.fg = prev_fg_out;
        } else if let Color::Rgb(r, g, b) = fg {
            prev_fg = fg;
            prev_fg_out = indexed_rgb(r, g, b);
            cell.fg = prev_fg_out;
        }
    }
}

#[cfg(test)]
fn indexed(color: Color) -> Color {
    let Color::Rgb(r, g, b) = color else { return color };
    indexed_rgb(r, g, b)
}

#[inline]
fn indexed_rgb(r: u8, g: u8, b: u8) -> Color {
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    if high - low < 16 {
        return Color::Indexed(232 + (high.saturating_sub(8) / 10).min(23));
    }
    let level = |part: u8| {
        if part < 48 {
            0
        } else if part < 115 {
            1
        } else {
            (part - 35) / 40
        }
    };
    Color::Indexed(16 + 36 * level(r) + 6 * level(g) + level(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_keeps_its_own_colors() {
        let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 3, 1));
        for (cell, (ink, back)) in buf.content.iter_mut().zip([(CRIMSON, GROUND), (FAINT, RAISED), (LIGHT, CRIMSON)]) {
            (cell.fg, cell.bg) = (ink, back);
        }
        let mut blind = buf.clone();
        own(&mut buf, Some([0, 0, 0]), Some([200, 200, 200]));
        let seen: Vec<_> = buf.content.iter().map(|cell| (cell.fg, cell.bg)).collect();
        let gray = |part| Color::Rgb(part, part, part);
        assert_eq!(seen, [(Color::Red, Color::Reset), (gray(60), gray(20)), (gray(0), Color::Red)]);
        own(&mut blind, None, None);
        assert!(
            blind.content.iter().all(|cell| !matches!((cell.fg, cell.bg), (Color::Rgb(..), _) | (_, Color::Rgb(..))))
        );
    }

    #[test]
    fn few_colors_stay_close() {
        assert_eq!(indexed(Color::Rgb(255, 255, 255)), Color::Indexed(255));
        assert_eq!(indexed(CRIMSON), Color::Indexed(16 + 36 * 5 + 1));
        assert_eq!(indexed(STEEL), Color::Indexed(16 + 36 * 2 + 6 * 3 + 4));
        assert_eq!(indexed(GROUND), Color::Indexed(236));
    }
}
