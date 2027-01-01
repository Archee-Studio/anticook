use std::{
    env,
    io::{self, Write},
    time::{Duration, Instant},
};

use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

pub type Rgb = [u8; 3];

const PATIENCE: Duration = Duration::from_millis(80);
const ANSWER: Duration = Duration::from_millis(250);
pub const EVERY: Duration = Duration::from_secs(2);

pub struct Ear {
    pub ground: Option<Rgb>,
    pub ink: Option<Rgb>,
    asks: bool,
    began: Instant,
    asked: Option<Instant>,
    heard: Option<(Instant, String)>,
    owed: u8,
}

impl Ear {
    pub fn here() -> Self {
        let term = env::var("TERM").unwrap_or_default().to_lowercase();
        let asks = !cfg!(windows) && !["linux", "dumb", ""].contains(&term.as_str());
        Self { ground: None, ink: None, asks, began: Instant::now(), asked: None, heard: None, owed: 0 }
    }

    pub fn ask(&mut self) -> io::Result<()> {
        if self.asks && self.heard.is_none() && self.asked.is_none_or(|at| at.elapsed() >= EVERY) {
            (self.asked, self.owed) = (Some(Instant::now()), 2);
            io::stdout().write_all(b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\")?;
            io::stdout().flush()?;
        }
        Ok(())
    }

    pub fn wait(&self) -> Option<Duration> {
        if let Some((at, _)) = &self.heard {
            return Some(ANSWER.saturating_sub(at.elapsed()));
        }
        let left = PATIENCE.saturating_sub(self.began.elapsed());
        (self.asks && self.ground.is_none() && !left.is_zero()).then_some(left)
    }

    pub fn owes(&self) -> Option<Duration> {
        let left = ANSWER.saturating_sub(self.asked?.elapsed());
        (self.ground.is_some() && self.owed > 0 && !left.is_zero()).then_some(left)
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
                match text.split_once(';') {
                    Some(("10", said)) => self.ink = color(said).or(self.ink),
                    Some(("11", said)) => self.ground = color(said).or(self.ground),
                    _ => {}
                }
                self.heard = None;
                self.owed = self.owed.saturating_sub(1);
            }
            (Some((_, text)), KeyCode::Char(letter)) if ";rgba:/".contains(letter) || letter.is_ascii_hexdigit() => {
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

pub fn bright([red, green, blue]: Rgb) -> bool {
    0.299 * f64::from(red) + 0.587 * f64::from(green) + 0.114 * f64::from(blue) > 127.5
}

fn color(answer: &str) -> Option<Rgb> {
    let parts = answer.strip_prefix("rgb")?.trim_start_matches('a').strip_prefix(':')?;
    let part = |text: &str| {
        let top = 16f64.powi(text.len().try_into().ok()?) - 1.0;
        Some((255.0 * f64::from(u32::from_str_radix(text, 16).ok()?) / top).round() as u8)
    };
    let parts: Vec<u8> = parts.split('/').map(part).collect::<Option<_>>()?;
    let [red, green, blue, ..] = parts[..] else { return None };
    Some([red, green, blue])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyEvent;

    fn ear() -> Ear {
        Ear { asks: true, ..Ear::here() }
    }

    fn key(letter: char, with: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(letter), with))
    }

    #[test]
    fn an_answer_is_a_theme_and_never_a_search() {
        for (text, theme) in
            [("11;rgb:1414/1313/1515", [0x14, 0x13, 0x15]), ("11;rgba:f0/F1/ec/ff", [0xf0, 0xf1, 0xec])]
        {
            let mut ear = ear();
            assert!(ear.hears(&key(']', KeyModifiers::ALT)));
            assert!(text.chars().all(|letter| ear.hears(&key(letter, KeyModifiers::NONE))), "{text}");
            assert!(ear.hears(&key('\\', KeyModifiers::ALT)));
            assert_eq!(ear.ground, Some(theme));
            assert_eq!(bright(theme), theme[0] == 0xf0);
            assert!(!ear.hears(&key('1', KeyModifiers::NONE)));
        }
    }

    #[test]
    fn both_answers_are_waited_for_before_the_terminal_is_given_back() {
        let mut ear = Ear { owed: 2, asked: Some(Instant::now()), ..ear() };
        assert_eq!(ear.owes(), None, "this terminal never answered");
        ear.ground = Some([0, 0, 0]);
        for text in ["10;rgb:d/d/d", "11;rgb:1/1/1"] {
            assert!(ear.owes().is_some(), "{text}");
            ear.hears(&key(']', KeyModifiers::ALT));
            assert!(text.chars().all(|letter| ear.hears(&key(letter, KeyModifiers::NONE))));
            ear.hears(&key('\\', KeyModifiers::ALT));
        }
        assert_eq!(ear.owes(), None);
        ear = Ear { owed: 2, asked: Instant::now().checked_sub(ANSWER), ..ear };
        assert_eq!(ear.owes(), None, "it had its time");
    }

    #[test]
    fn a_key_that_is_no_answer_goes_through() {
        let mut ear = ear();
        assert!(!ear.hears(&key('b', KeyModifiers::NONE)));
        ear.hears(&key(']', KeyModifiers::ALT));
        assert!(!ear.hears(&key('w', KeyModifiers::NONE)) && !ear.hears(&key('1', KeyModifiers::NONE)));
    }

    #[test]
    fn half_an_answer_does_not_eat_the_keys_after_it() {
        let mut ear = ear();
        ear.heard = Instant::now().checked_sub(ANSWER * 2).map(|at| (at, "11;rgb:".into()));
        assert!(!ear.hears(&key('a', KeyModifiers::NONE)) && ear.heard.is_none());
    }
}
