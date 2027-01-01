use std::time::{Duration, Instant};

use ratatui::{
    buffer::{Buffer, Cell},
    layout::Rect,
};

use super::shade::STONE;

const SPAN: Duration = Duration::from_millis(480);
const GLYPHS: &[u8] = b"abcdefghiklmnoprstuvxz0123456789:=+-/*<>";
const DOTS: [&str; 6] = ["●", "•", "·", "─", "#", "."];

pub fn noise(x: u16, y: u16, step: u32) -> u32 {
    let mut seed = u32::from(x).wrapping_mul(0x9e37_79b1) ^ u32::from(y).wrapping_mul(0x85eb_ca77) ^ step;
    for turn in [15, 13, 16] {
        seed = (seed ^ (seed >> turn)).wrapping_mul(0xc2b2_ae3d);
    }
    seed ^ (seed >> 16)
}

pub fn glyph(seed: u32) -> char {
    char::from(GLYPHS[seed as usize % GLYPHS.len()])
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
        if area != self.area {
            (self.since, self.last) = (None, Vec::new());
        } else if key != self.key && !self.last.is_empty() {
            (self.old, self.since) = (std::mem::take(&mut self.last), Some(Instant::now()));
        }
        (self.key, self.area) = (key, area);
        self.last = area.positions().map(|spot| buf[spot].clone()).collect();
        if let Some(part) = self.part() {
            blend(buf, area, &self.old, part);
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

fn blend(buf: &mut Buffer, area: Rect, old: &[Cell], part: f64) {
    for (spot, old) in area.positions().zip(old) {
        let new = &mut buf[spot];
        if new.symbol() == old.symbol() {
            continue;
        }
        let ends = 0.3 + 0.7 * f64::from(noise(spot.x, spot.y, 7) % 1000) / 1000.0;
        let dots = DOTS.contains(&new.symbol()) || DOTS.contains(&old.symbol());
        if part >= ends {
            continue;
        }
        if dots || part < ends - 0.45 {
            new.set_symbol(old.symbol()).set_fg(old.fg);
        } else {
            new.set_char(glyph(noise(spot.x, spot.y, (part * 12.0) as u32))).set_fg(STONE);
        }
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
}
