use std::env;

use ratatui::{buffer::Buffer, style::Color};

pub const GROUND: Color = Color::Rgb(0x14, 0x13, 0x15);
pub const RAISED: Color = Color::Rgb(0x26, 0x24, 0x26);
pub const FAINT: Color = Color::Rgb(0x42, 0x3e, 0x3e);
pub const ASH: Color = Color::Rgb(0x6c, 0x65, 0x62);
pub const STONE: Color = Color::Rgb(0x92, 0x89, 0x84);
pub const BONE: Color = Color::Rgb(0xe0, 0xd6, 0xcf);
pub const LIGHT: Color = Color::Rgb(0xfb, 0xf0, 0xe6);
pub const CRIMSON: Color = Color::Rgb(0xdc, 0x14, 0x3c);
pub const STEEL: Color = Color::Rgb(0xb2, 0xbb, 0xcd);

pub const AMBER: Color = Color::Rgb(0xdd, 0xae, 0x55);

const PAPER: [(Color, Color); 10] = [
    (GROUND, Color::Rgb(0xf8, 0xf4, 0xef)),
    (RAISED, Color::Rgb(0xeb, 0xe4, 0xdc)),
    (FAINT, Color::Rgb(0xc6, 0xbd, 0xb5)),
    (ASH, Color::Rgb(0x92, 0x89, 0x82)),
    (STONE, Color::Rgb(0x6c, 0x64, 0x5f)),
    (BONE, Color::Rgb(0x38, 0x32, 0x30)),
    (LIGHT, Color::Rgb(0x17, 0x13, 0x12)),
    (CRIMSON, Color::Rgb(0xc4, 0x10, 0x35)),
    (STEEL, Color::Rgb(0x4d, 0x61, 0x8a)),
    (AMBER, Color::Rgb(0x9c, 0x6a, 0x0c)),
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
        assert_eq!(indexed(CRIMSON), Color::Indexed(16 + 36 * 4 + 1));
        assert_eq!(indexed(GROUND), Color::Indexed(233));
    }
}
