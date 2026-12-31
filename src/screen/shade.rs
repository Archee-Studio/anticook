use std::env;

use ratatui::{buffer::Buffer, style::Color};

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

const PAPER: [(Color, Color); 10] = [
    (GROUND, Color::Rgb(0xfa, 0xfa, 0xfa)),
    (RAISED, Color::Rgb(0xeb, 0xeb, 0xec)),
    (FAINT, Color::Rgb(0xc0, 0xc0, 0xc4)),
    (ASH, Color::Rgb(0x7e, 0x80, 0x86)),
    (STONE, Color::Rgb(0x58, 0x58, 0x5a)),
    (BONE, Color::Rgb(0x33, 0x34, 0x3a)),
    (LIGHT, Color::Rgb(0x10, 0x11, 0x14)),
    (CRIMSON, Color::Rgb(0xd0, 0x10, 0x3a)),
    (STEEL, Color::Rgb(0x5c, 0x78, 0xe2)),
    (AMBER, Color::Rgb(0x96, 0x73, 0x0f)),
];

pub fn light(buf: &mut Buffer) {
    let paper = |color: Color| PAPER.iter().find(|(dark, _)| *dark == color).map_or(color, |(_, light)| *light);
    for cell in &mut buf.content {
        let ink = if cell.bg == CRIMSON { GROUND } else { cell.fg };
        (cell.fg, cell.bg) = (paper(ink), paper(cell.bg));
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
    fn few_colors_stay_close() {
        assert_eq!(indexed(Color::Rgb(255, 255, 255)), Color::Indexed(255));
        assert_eq!(indexed(CRIMSON), Color::Indexed(16 + 36 * 5 + 1));
        assert_eq!(indexed(GROUND), Color::Indexed(236));
    }
}
