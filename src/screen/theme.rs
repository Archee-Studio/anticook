use std::{
    env,
    io::{self, Write},
    time::{Duration, Instant},
};

use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    Dark,
    Light,
}

const PATIENCE: Duration = Duration::from_millis(80);
const ANSWER: Duration = Duration::from_millis(250);
pub const EVERY: Duration = Duration::from_secs(2);

pub struct Ear {
    pub theme: Option<Theme>,
    asks: bool,
    began: Instant,
    asked: Option<Instant>,
    heard: Option<(Instant, String)>,
}

impl Ear {
    pub fn here() -> Self {
        let set = |name: &str| env::var(name).unwrap_or_default().to_lowercase();
        let theme = match set("COOK_THEME").as_str() {
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        };
        let asks = theme.is_none() && !cfg!(windows) && !["linux", "dumb", ""].contains(&set("TERM").as_str());
        Self { theme, asks, began: Instant::now(), asked: None, heard: None }
    }

    pub fn ask(&mut self) -> io::Result<()> {
        if self.asks && self.heard.is_none() && self.asked.is_none_or(|at| at.elapsed() >= EVERY) {
            self.asked = Some(Instant::now());
            io::stdout().write_all(b"\x1b]11;?\x1b\\")?;
            io::stdout().flush()?;
        }
        Ok(())
    }

    pub fn wait(&self) -> Option<Duration> {
        if let Some((at, _)) = &self.heard {
            return Some(ANSWER.saturating_sub(at.elapsed()));
        }
        let left = PATIENCE.saturating_sub(self.began.elapsed());
        (self.asks && self.theme.is_none() && !left.is_zero()).then_some(left)
    }

    pub fn asks(&self) -> bool {
        self.asks
    }

    pub fn hears(&mut self, event: &Event) -> bool {
        let Event::Key(key) = event else { return false };
        if !self.asks || key.kind == KeyEventKind::Release {
            return false;
        }
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let end = (alt && key.code == KeyCode::Char('\\'))
            || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('g'));
        match (&mut self.heard, key.code) {
            (_, KeyCode::Char(']')) if alt => self.heard = Some((Instant::now(), String::new())),
            (Some((at, _)), _) if at.elapsed() > ANSWER => {
                self.heard = None;
                return false;
            }
            (Some((_, text)), _) if end => {
                self.theme = color(text).or(self.theme);
                self.heard = None;
            }
            (Some((_, text)), KeyCode::Char(letter)) if "11;rgba:/".contains(letter) || letter.is_ascii_hexdigit() => {
                text.push(letter);
            }
            (Some(_), _) => {
                self.heard = None;
                return false;
            }
            (None, _) => return false,
        }
        true
    }

    pub fn rest(&mut self) {
        self.heard = None;
    }
}

fn color(answer: &str) -> Option<Theme> {
    let parts = answer.strip_prefix("11;rgb")?.trim_start_matches('a').strip_prefix(':')?;
    let part = |text: &str| {
        let top = 16f64.powi(text.len().try_into().ok()?) - 1.0;
        Some(f64::from(u32::from_str_radix(text, 16).ok()?) / top)
    };
    let parts: Vec<f64> = parts.split('/').map(part).collect::<Option<_>>()?;
    let [red, green, blue, ..] = parts[..] else { return None };
    Some(if 0.299 * red + 0.587 * green + 0.114 * blue > 0.5 { Theme::Light } else { Theme::Dark })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyEvent;

    fn ear() -> Ear {
        Ear { theme: None, asks: true, began: Instant::now(), asked: None, heard: None }
    }

    fn key(letter: char, with: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(letter), with))
    }

    #[test]
    fn an_answer_is_a_theme_and_never_a_search() {
        for (text, theme) in [("11;rgb:1414/1313/1515", Theme::Dark), ("11;rgba:f0/F1/ec/ff", Theme::Light)] {
            let mut ear = ear();
            assert!(ear.hears(&key(']', KeyModifiers::ALT)));
            assert!(text.chars().all(|letter| ear.hears(&key(letter, KeyModifiers::NONE))), "{text}");
            assert!(ear.hears(&key('\\', KeyModifiers::ALT)));
            assert_eq!(ear.theme, Some(theme));
            assert!(!ear.hears(&key('1', KeyModifiers::NONE)));
        }
    }

    #[test]
    fn a_key_that_is_no_answer_goes_through() {
        let mut ear = ear();
        assert!(!ear.hears(&key('b', KeyModifiers::NONE)));
        ear.hears(&key(']', KeyModifiers::ALT));
        assert!(!ear.hears(&key('w', KeyModifiers::NONE)) && !ear.hears(&key('1', KeyModifiers::NONE)));
    }
}
