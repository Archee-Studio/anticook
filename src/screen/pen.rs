use ratatui::{
    buffer::Buffer,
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

pub fn wide(text: &str) -> usize {
    Span::raw(text).width()
}

pub fn fit(text: &str, width: usize) -> String {
    if wide(text) <= width {
        return text.into();
    }
    let mut room = width.saturating_sub(1);
    let fits = |letter: &char| {
        let left = room.checked_sub(wide(letter.encode_utf8(&mut [0; 4])));
        room = left.unwrap_or(room);
        left.is_some()
    };
    let short: String = text.chars().take_while(fits).collect();
    if width > 0 { short + "…" } else { short }
}

pub fn tail(text: &str, width: usize) -> &str {
    let mut letters = text.chars();
    while wide(letters.as_str()) > width {
        letters.next();
    }
    letters.as_str()
}

impl<'a, H> Pen<'a, H> {
    pub fn new(buf: &'a mut Buffer, font: Font, beat: f64, alive: bool, over: &Over) -> Self {
        Self { buf, font, beat, alive, hits: Vec::new(), over: over.at, tips: over.waited(), tip: None }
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
                    self.buf[at].set_bg(RAISED);
                }
            }
        }
        if let Some(text) = self.tip.take() {
            let text = fit(&text, area.width.saturating_sub(4).into());
            let long = wide(&text) as u16 + 2;
            let x = (x + 1).min(area.right().saturating_sub(long + 1));
            let (top, end) = spot.map_or((y, y + 1), |spot| (spot.y, spot.bottom()));
            let y = if end < area.bottom() { end } else { top.saturating_sub(1) };
            self.style(x, y, &format!(" {text} "), Style::reset().fg(GROUND).bg(BONE));
        }
        self.hits
    }

    pub fn style(&mut self, x: u16, y: u16, text: &str, style: Style) -> u16 {
        let area = self.buf.area;
        if y >= area.bottom() || x >= area.right() {
            return x;
        }
        self.buf.set_stringn(x, y, text, (area.right() - x) as usize, style).0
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
        let area = area.intersection(self.buf.area);
        for spot in area.positions() {
            self.buf[spot].reset();
            self.buf[spot].set_bg(color).set_fg(BONE);
        }
    }

    pub fn rich<T>(&self, rich: T, plain: T) -> T {
        if self.font == Font::Rich { rich } else { plain }
    }

    pub fn tab(&mut self, x: u16, y: u16, text: &str, on: Option<(Color, Color)>, hit: H) -> u16 {
        let end = match (on, self.font) {
            (Some((ink, back)), Font::Rich) => {
                self.style(x, y, &format!(" {text} "), Style::new().fg(ink).bg(back).add_modifier(Modifier::BOLD))
            }
            (Some(_), Font::Plain) => self.bold(x, y, &format!("[{text}]"), LIGHT),
            (None, _) => self.put(x, y, &format!(" {text} "), STONE),
        };
        self.hits.push((Rect::new(x, y, end.saturating_sub(x), 1), hit));
        end
    }
}
