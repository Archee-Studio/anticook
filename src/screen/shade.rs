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

pub fn own(buf: &mut Buffer, ground: Option<Rgb>, ink: Option<Rgb>) {
    let mix = |part: f64, plain: Color| {
        let (Some(ground), Some(ink)) = (ground, ink) else { return plain };
        let [red, green, blue] =
            [0, 1, 2].map(|at| (f64::from(ground[at]) * (1.0 - part) + f64::from(ink[at]) * part).round() as u8);
        Color::Rgb(red, green, blue)
    };
    let steel = if ground.is_some_and(bright) { Color::Blue } else { Color::LightBlue };
    let inks = [
        (FAINT, mix(0.3, Color::DarkGray)),
        (ASH, mix(0.55, Color::DarkGray)),
        (STONE, mix(0.75, Color::Reset)),
        (BONE, Color::Reset),
        (LIGHT, Color::Reset),
        (CRIMSON, Color::Red),
        (STEEL, steel),
        (AMBER, Color::Yellow),
        (GROUND, mix(0.0, Color::Black)),
    ];
    let backs = [
        (GROUND, Color::Reset),
        (RAISED, mix(0.1, Color::Reset)),
        (BONE, mix(0.85, Color::Gray)),
        (CRIMSON, Color::Red),
        (AMBER, Color::Yellow),
        (STEEL, steel),
    ];
    let find = |all: &[(Color, Color)], color: Color| {
        all.iter().find(|(known, _)| *known == color).map_or(color, |(_, own)| *own)
    };
    for cell in &mut buf.content {
        let ink = if [CRIMSON, AMBER, STEEL, BONE].contains(&cell.bg) { GROUND } else { cell.fg };
        (cell.fg, cell.bg) = (find(&inks, ink), find(&backs, cell.bg));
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
    for cell in &mut buf.content {
        (cell.fg, cell.bg) = (indexed(cell.fg), indexed(cell.bg));
    }
}

fn indexed(color: Color) -> Color {
    let Color::Rgb(r, g, b) = color else { return color };
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    if high - low < 16 {
        return Color::Indexed((232 + (u16::from(high).saturating_sub(8) / 10).min(23)) as u8);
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
