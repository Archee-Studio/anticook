use std::{env, fs, path::Path};

use jiff::Timestamp;
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyCode,
    layout::Rect,
    style::{Color, Modifier},
};

use super::{
    View,
    font::Font,
    page,
    shade::{AMBER, ASH, BONE, CRIMSON, FAINT, GROUND, LIGHT, RAISED, STEEL, STONE},
};
use crate::quota::Tool;

const NOON: &str = "2026-06-16T12:00:00Z";
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

type Page<'a> = (&'a str, &'a str, Option<Tool>, &'a [KeyCode], (u16, u16));

fn letter(color: Color) -> char {
    let known = [
        (FAINT, 'f'),
        (ASH, 'a'),
        (STONE, 's'),
        (BONE, 'b'),
        (LIGHT, 'L'),
        (CRIMSON, 'R'),
        (STEEL, 'B'),
        (AMBER, 'Y'),
        (GROUND, '.'),
        (RAISED, '-'),
        (Color::Reset, ' '),
    ];
    known.iter().find(|(one, _)| *one == color).map_or('?', |(_, letter)| *letter)
}

fn lines(buf: &Buffer, of: impl Fn(&ratatui::buffer::Cell) -> char) -> String {
    let row = |cells: &[ratatui::buffer::Cell]| cells.iter().map(&of).collect::<String>().trim_end().to_owned() + "\n";
    buf.content.chunks(buf.area.width.into()).map(row).collect()
}

fn picture(buf: &Buffer) -> String {
    let mut text = lines(buf, |cell| cell.symbol().chars().next().unwrap_or(' '));
    text = text.chars().map(|letter| if letter.is_ascii_digit() { '0' } else { letter }).collect();
    for day in DAYS {
        text = text.replace(&format!(" {day}"), " Day");
    }
    let ink = lines(buf, |cell| match (cell.symbol(), cell.modifier.contains(Modifier::BOLD)) {
        (" ", _) => ' ',
        (_, true) => letter(cell.fg).to_ascii_uppercase(),
        _ => letter(cell.fg).to_ascii_lowercase(),
    });
    format!("{text}\nink\n{ink}\nback\n{}", lines(buf, |cell| if cell.bg == GROUND { ' ' } else { letter(cell.bg) }))
}

fn seen(scene: &str, tab: Option<Tool>, keys: &[KeyCode], size: (u16, u16)) -> String {
    let now: Timestamp = NOON.parse().unwrap_or_else(|err| unreachable!("{err}"));
    let mut view = View::demo_at(scene, now).unwrap_or_else(|err| unreachable!("{err}"));
    (view.font, view.filter) = (Font::Rich, tab);
    view.sift();
    for key in keys {
        view.press((*key).into());
    }
    let mut buf = Buffer::empty(Rect::new(0, 0, size.0, size.1));
    page::draw(&mut buf, &view);
    picture(&buf)
}

#[test]
fn the_page_looks_as_it_was_agreed() {
    let (big, small, colab) = ((130, 40), (80, 24), Some(Tool::Colab));
    let pages: [Page; 10] = [
        ("all", "rush", None, &[], big),
        ("all-tall", "last-call", None, &[], (130, 50)),
        ("all-small", "rush", None, &[], small),
        ("inbox", "rush", None, &[KeyCode::Up], big),
        ("cooked", "closed", None, &[], big),
        ("colab", "rush", colab, &[], big),
        ("colab-small", "rush", colab, &[], small),
        ("signed-out", "rush", None, &[KeyCode::Down; 11], big),
        ("search", "rush", None, &[KeyCode::Char('z'); 2], big),
        ("new", "rush", None, &[&[KeyCode::Down; 12][..], &[KeyCode::Enter, KeyCode::Right]].concat(), big),
    ];
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("mock/look");
    let mut changed = Vec::new();
    for (name, scene, tab, keys, size) in pages {
        let (path, now) = (folder.join(format!("{name}.txt")), seen(scene, tab, keys, size));
        if env::var_os("COOK_LOOK").is_some() {
            fs::write(&path, &now).unwrap_or_else(|err| unreachable!("{err}"));
        }
        let agreed = fs::read_to_string(&path).unwrap_or_default().replace('\r', "");
        let line = agreed.lines().zip(now.lines()).position(|(old, new)| old != new);
        if let Some(line) = line.or((agreed != now).then_some(0)) {
            let at = |text: &str| text.lines().nth(line).unwrap_or_default().to_owned();
            changed.push(format!("{name}, line {}\n- {}\n+ {}", line + 1, at(&agreed), at(&now)));
        }
    }
    assert!(changed.is_empty(), "the look changed; if that was asked for, run `just look`\n{}", changed.join("\n"));
}
