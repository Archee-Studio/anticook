use std::{
    collections::VecDeque,
    io, panic,
    time::{Duration, Instant},
};

use ratatui::{
    DefaultTerminal,
    buffer::Buffer,
    crossterm::{
        event::{
            self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
            KeyboardEnhancementFlags, MouseEventKind, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        },
        execute,
        style::Print,
        terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate},
    },
    layout::Rect,
};

use super::{
    shade,
    theme::{EVERY, Ear},
};

pub struct Stage {
    hand: Option<bool>,
    ear: Ear,
    early: VecDeque<Event>,
    full: bool,
    drawn: Instant,
}

const PATIENCE: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, Copy, Default)]
pub struct Over {
    pub at: Option<(u16, u16)>,
    since: Option<Instant>,
}

impl Over {
    pub fn waited(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() >= PATIENCE)
    }

    pub fn moved(&mut self, x: u16, y: u16) {
        let near = self.at.is_some_and(|(old_x, old_y)| old_x.abs_diff(x) < 9 && old_y.abs_diff(y) < 3);
        if !(near && self.waited()) {
            self.since = Some(Instant::now());
        }
        self.at = Some((x, y));
    }

    #[cfg(test)]
    pub fn still(x: u16, y: u16) -> Self {
        Self { at: Some((x, y)), since: Instant::now().checked_sub(PATIENCE) }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        while let Some(wait) = self.ear.owes()
            && event::poll(wait).is_ok_and(|came| came)
            && let Ok(event) = event::read()
        {
            self.ear.hears(&event);
        }
    }
}

const ARROW: &str = "\x1b]22;default\x1b\\";
const HAND: &str = "\x1b]22;pointer\x1b\\";

fn points() -> bool {
    std::env::var("TERM").map_or(cfg!(windows), |term| !["linux", "dumb"].contains(&&*term))
}

pub fn enter() -> io::Result<DefaultTerminal> {
    let terminal = ratatui::try_init()?;
    let hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        loose();
        hook(info);
    }));
    let _ = execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste);
    if !cfg!(windows) {
        let _ =
            execute!(io::stdout(), PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES));
    }
    Ok(terminal)
}

fn loose() {
    if points() {
        let _ = execute!(io::stdout(), Print(ARROW));
    }
    if !cfg!(windows) {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(io::stdout(), DisableBracketedPaste, DisableMouseCapture);
}

pub fn leave() {
    loose();
    ratatui::restore();
}

pub fn under<H: Copy>(hits: &[(Rect, H)], spot: (u16, u16)) -> Option<H> {
    let spot = spot.into();
    hits.iter().rev().find(|(area, _)| area.contains(spot)).map(|(_, hit)| *hit)
}

impl Stage {
    pub fn here() -> io::Result<Self> {
        let mut stage = Self {
            hand: points().then_some(false),
            ear: Ear::here(),
            early: VecDeque::new(),
            full: shade::full(),
            drawn: Instant::now(),
        };
        stage.listen()?;
        Ok(stage)
    }

    fn listen(&mut self) -> io::Result<()> {
        self.ear.ask()?;
        while let Some(wait) = self.ear.wait() {
            if event::poll(wait)? {
                let event = event::read()?;
                if !self.ear.hears(&event) {
                    self.early.push_back(event);
                }
            } else {
                self.ear.rest();
            }
        }
        Ok(())
    }

    pub fn draw(&mut self, terminal: &mut DefaultTerminal, paint: impl FnOnce(&mut Buffer)) -> io::Result<()> {
        self.listen()?;
        self.drawn = Instant::now();
        execute!(io::stdout(), BeginSynchronizedUpdate)?;
        terminal.draw(|frame| {
            let buf = frame.buffer_mut();
            paint(buf);
            shade::own(buf, self.ear.ground, self.ear.ink);
            if !self.full {
                shade::thin(buf);
            }
        })?;
        execute!(io::stdout(), EndSynchronizedUpdate)
    }

    pub fn point(&mut self, on: bool) -> io::Result<()> {
        if self.hand.is_some_and(|hand| hand != on) {
            self.hand = Some(on);
            execute!(io::stdout(), Print(if on { HAND } else { ARROW }))?;
        }
        Ok(())
    }

    fn last(&mut self, mut event: Event) -> io::Result<Event> {
        let moves = |event: &Event| matches!(event, Event::Mouse(mouse) if mouse.kind == MouseEventKind::Moved);
        while moves(&event) && event::poll(Duration::ZERO)? {
            let next = event::read()?;
            if self.ear.hears(&next) {
                continue;
            }
            if !moves(&next) {
                self.early.push_back(next);
                break;
            }
            event = next;
        }
        Ok(event)
    }

    pub fn next(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        if let Some(event) = self.early.pop_front() {
            return Ok(Some(event));
        }
        let wait = if self.ear.asks() { wait.min(EVERY) } else { wait };
        if !event::poll(wait.saturating_sub(self.drawn.elapsed()))? {
            return Ok(None);
        }
        let event = event::read()?;
        Ok(if self.ear.hears(&event) { None } else { Some(self.last(event)?) })
    }
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;

    const FALLS: &str = "COOK_TEST_FALLS";

    #[test]
    fn falls_when_it_is_told_to() {
        if env::var_os(FALLS).is_some() {
            drop(enter());
            unreachable!("told to");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_panic_leaves_the_terminal_as_it_was() -> Result<(), Box<dyn std::error::Error>> {
        use std::io::Read;

        use portable_pty::{CommandBuilder, PtySize, native_pty_system};

        let pty = native_pty_system().openpty(PtySize::default())?;
        let mut command = CommandBuilder::new(env::current_exe()?);
        command.args(["--exact", "screen::stage::tests::falls_when_it_is_told_to"]);
        command.env(FALLS, "1");
        let mut child = pty.slave.spawn_command(command)?;
        drop(pty.slave);
        let mut said = Vec::new();
        let _ = pty.master.try_clone_reader()?.read_to_end(&mut said);
        child.wait()?;
        let said = String::from_utf8_lossy(&said);
        for (on, off) in [("[?1003h", "[?1003l"), ("[?2004h", "[?2004l"), ("[>1u", "[<1u"), ("[?1049h", "[?1049l")] {
            assert!(said.contains(on) && said.contains(off), "{off} is missing in {said:?}");
        }
        Ok(())
    }

    #[test]
    fn what_was_drawn_last_gets_the_click() {
        let hits = [(Rect::new(0, 0, 10, 3), 'a'), (Rect::new(2, 1, 3, 1), 'b')];
        assert_eq!(
            [(1, 1), (2, 1), (5, 1), (10, 1)].map(|spot| under(&hits, spot)),
            [Some('a'), Some('b'), Some('a'), None]
        );
    }

    #[test]
    fn a_tip_waits_for_a_resting_mouse_and_follows_a_small_move() {
        let mut over = Over::default();
        over.moved(5, 5);
        assert!(!over.waited());
        let half = Instant::now().checked_sub(PATIENCE / 2);
        over.since = half;
        over.moved(6, 5);
        assert!(over.since > half, "it moved before it rested");
        over = Over::still(5, 5);
        over.moved(6, 5);
        assert!(over.waited() && over.at == Some((6, 5)));
        over.moved(50, 5);
        assert!(!over.waited());
    }
}
