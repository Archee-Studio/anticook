use jiff::SignedDuration;
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
};

use super::{
    Hit, View,
    advice::{Look, ahead, heading, notes, orders, twin, verdict},
    font::Font,
    shade::{AMBER, ASH, BONE, CRIMSON, FAINT, GROUND, LIGHT, RAISED, STEEL, STONE},
};
use crate::{
    burn::{Plate, State},
    quota::{GPUS, Tool, Units, WEEK, local, masked, minutes, span},
    tools::Mode,
};

type Hits = Vec<(Rect, Hit)>;

struct Pen<'a> {
    buf: &'a mut Buffer,
    font: Font,
    beat: f64,
    alive: bool,
    hits: Hits,
}

struct Columns {
    name: u16,
    long: usize,
    note: u16,
    bar: Rect,
    waste: u16,
    reset: u16,
    bank: u16,
    state: u16,
}

impl Columns {
    fn of(area: Rect, view: &View) -> Self {
        let longest = view.all.iter().map(|dish| dish.account.name.chars().count() as u16).max().unwrap_or(0);
        let long = longest.clamp(8, (area.width / 6).max(8));
        let gap = if area.width >= 100 { 4 } else { 2 };
        let [_, name, note, bar, waste, _, reset, bank, state] =
            Layout::horizontal([2, 8 + long, 8, 0, 5, gap, 8 + gap, 2 + gap, 10].map(|size| match size {
                0 => Constraint::Fill(1),
                size => Constraint::Length(size),
            }))
            .areas(area);
        Self {
            name: name.x,
            long: long.into(),
            note: note.x,
            bar,
            waste: waste.right(),
            reset: reset.x,
            bank: bank.x,
            state: state.x,
        }
    }
}

fn fit(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.into();
    }
    text.chars().take(width.saturating_sub(1)).chain(['…']).collect()
}

fn share(value: f64, width: u16) -> u16 {
    ((value / 100.0 * width as f64).round() as u16).min(width)
}

impl Pen<'_> {
    fn style(&mut self, x: u16, y: u16, text: &str, style: Style) -> u16 {
        let area = self.buf.area;
        if y >= area.bottom() || x >= area.right() {
            return x;
        }
        self.buf.set_stringn(x, y, text, (area.right() - x) as usize, style).0
    }

    fn put(&mut self, x: u16, y: u16, text: &str, color: Color) -> u16 {
        self.style(x, y, text, Style::new().fg(color))
    }

    fn bold(&mut self, x: u16, y: u16, text: &str, color: Color) -> u16 {
        self.style(x, y, text, Style::new().fg(color).add_modifier(Modifier::BOLD))
    }

    fn right(&mut self, end: u16, y: u16, text: &str, color: Color) {
        self.put(end.saturating_sub(text.chars().count() as u16), y, text, color);
    }

    fn clear(&mut self, area: Rect, color: Color) {
        let area = area.intersection(self.buf.area);
        for spot in area.positions() {
            self.buf[spot].reset();
            self.buf[spot].set_bg(color).set_fg(BONE);
        }
    }

    fn rich<T>(&self, rich: T, plain: T) -> T {
        if self.font == Font::Rich { rich } else { plain }
    }

    fn tab(&mut self, x: u16, y: u16, text: &str, on: Option<(Color, Color)>, hit: Hit) -> u16 {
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

    fn pop(&self, at: u16, y: u16, dot: &'static str) -> &'static str {
        let wave = (self.beat * 1.6 - f64::from(at) * 0.45 + f64::from(y)).sin();
        if self.font == Font::Rich && self.alive && wave > 0.8 { "•" } else { dot }
    }

    fn dots(&mut self, area: Rect, plate: Option<&Plate>, reading: bool) {
        let (full, bare, now) = self.rich(("●", "·", "┃"), ("#", ".", "|"));
        let wide = area.width;
        let Some(plate) = plate else {
            let head = (self.beat * 14.0 + f64::from(area.y) * 3.0) % f64::from(wide.max(1) + 8);
            for at in 0..wide {
                let near = reading && (0.0..4.0).contains(&(head - f64::from(at)));
                self.put(area.x + at, area.y, bare, if near { LIGHT } else { FAINT });
            }
            return;
        };
        let (used, time) = (share(plate.used, wide), share(plate.time, wide).min(wide.saturating_sub(1)));
        let stale = wide - share(plate.waste.unwrap_or(0.0), wide).min(wide - used);
        for at in 0..wide {
            let x = area.x + at;
            if at == time {
                self.bold(x, area.y, now, STONE);
            } else if at < used {
                self.put(x, area.y, full, FAINT);
            } else if at < stale || plate.state == State::Cooked {
                self.put(x, area.y, bare, STONE);
            } else {
                let dot = if plate.hurry { self.pop(at, area.y, full) } else { full };
                self.put(x, area.y, dot, if plate.hurry { CRIMSON } else { LIGHT });
            }
        }
    }

    fn fuse(&mut self, area: Rect, marks: &[(i64, Color)]) {
        let (full, bare) = self.rich(("●", "·"), ("#", "."));
        let spot = |at: i64| share(100.0 * at as f64 / WEEK as f64, area.width.saturating_sub(1));
        for at in 0..area.width {
            self.put(area.x + at, area.y, bare, FAINT);
        }
        let hot = marks.iter().filter(|(_, color)| ![STONE, LIGHT].contains(color)).min_by_key(|(at, _)| *at);
        if let Some((end, color)) = hot.filter(|_| self.alive && self.font == Font::Rich) {
            let end = spot(*end);
            let head = (self.beat * 9.0) % f64::from(end + 12);
            for at in (0..end).filter(|at| (0.0..3.0).contains(&(head - f64::from(*at)))) {
                self.put(area.x + at, area.y, "•", *color);
            }
        }
        for (at, color) in marks {
            self.put(area.x + spot(*at), area.y, full, *color);
        }
    }

    fn now(&mut self, area: Rect, time: f64) {
        let text = self.rich("now →", "now >");
        let at = share(time, area.width).min(area.width.saturating_sub(5));
        if area.width > 5 {
            self.put(area.x + at, area.y, text, STONE);
        }
    }

    fn tank(&mut self, area: Rect, units: &Units, most: f64) {
        let (full, bare) = self.rich(("●", "·"), ("#", "."));
        let left = share(100.0 * units.left / most.max(1.0), area.width);
        for at in 0..area.width {
            let on = at < left;
            let dot = if units.on > 0 { self.pop(at, area.y, full) } else { full };
            self.put(area.x + at, area.y, if on { dot } else { bare }, if on { AMBER } else { FAINT });
        }
    }

    fn chips(&mut self, x: u16, y: u16, stops: &[Tool], on: Option<Tool>) -> u16 {
        let (left, right) = self.rich(("←", "→"), ("<", ">"));
        let mut at = self.put(x, y, left, BONE) + 1;
        for tool in stops {
            at = self.tab(at, y, tool.name(), (on == Some(*tool)).then_some((GROUND, BONE)), Hit::Tool(*tool));
        }
        self.put(at + 1, y, right, BONE)
    }
}

fn outlook(view: &View, tool: Tool, room: usize) -> (String, bool) {
    let pick = |long: String, short: String| if long.chars().count() <= room { long } else { short };
    if tool == Tool::Colab {
        let units = || view.labs().filter_map(|dish| dish.account.units.as_ref());
        let (on, left): (usize, f64) = (units().map(|units| units.on).sum(), units().map(|units| units.left).sum());
        return if on > 0 { (format!("{on} on"), true) } else { (format!("{left:.0} units"), false) };
    }
    let (news, now) = (&view.status.news, view.status.at);
    if news.read_at.is_none() && view.waiting {
        return ("asking".into(), false);
    }
    if let Some(at) =
        news.resets.iter().filter(|reset| reset.tool == tool && reset.at > now).map(|reset| reset.at).min()
    {
        let left = span(minutes(now, at));
        return (
            pick(format!("resets {}, {left}", local(at)), pick(format!("resets in {left}"), format!("in {left}"))),
            true,
        );
    }
    if let Some(odds) = news.odds.iter().find(|odds| odds.tool == tool) {
        return (
            pick(format!("{:.0}% chance today", odds.day * 100.0), format!("{:.0}% today", odds.day * 100.0)),
            true,
        );
    }
    match news.past.iter().find(|past| past.tool == tool) {
        Some(past) => {
            let ago = minutes(past.last, now) / 1440;
            let short = pick(format!("last {ago}d ago"), format!("{ago}d ago"));
            (
                past.every_days.map_or(short.clone(), |days| pick(format!("{short}, every ~{days}d"), short.clone())),
                false,
            )
        }
        None if news.offline => ("offline".into(), false),
        None => ("no news".into(), false),
    }
}

fn head(pen: &mut Pen, area: Rect, view: &View) {
    let (title, color) = verdict(view);
    let x = area.x + 2;
    pen.bold(x, area.y, title, color);
    let orders = orders(view);
    let wide = orders.iter().map(|order| order.does.chars().count()).max().unwrap_or(0) as u16;
    for ((at, order), y) in orders.iter().enumerate().zip(area.y + 1..area.bottom()) {
        let mut start = x;
        if order.open.is_some() {
            let key = pen.rich(format!(" {} ", at + 1), format!("[{}]", at + 1));
            pen.style(x, y, &key, Style::new().fg(LIGHT).bg(pen.rich(RAISED, GROUND)).add_modifier(Modifier::BOLD));
            pen.bold(x + 4, y, &order.does, LIGHT);
            pen.hits.push((Rect::new(x, y, 4 + wide, 1), Hit::Order(at)));
            start = x + 4 + wide + 2;
        }
        pen.put(start, y, &fit(&order.why, area.right().saturating_sub(start) as usize), order.color);
    }
}

fn radar(pen: &mut Pen, area: Rect, view: &View) {
    let stops: Vec<_> = [None].into_iter().chain(view.tools().into_iter().map(Some)).collect();
    let narrow = Constraint::Length(if area.width >= 100 { 17 } else { 13 });
    let sizes =
        stops.iter().map(|stop| if matches!(stop, None | Some(Tool::Colab)) { narrow } else { Constraint::Fill(1) });
    let columns = Layout::horizontal(sizes).split(Rect { x: area.x + 1, width: area.width - 1, ..area });
    for (stop, column) in stops.into_iter().zip(columns.iter().copied()) {
        let hot = if stop == Some(Tool::Colab) { AMBER } else { STEEL };
        let on = (view.filter == stop).then_some((GROUND, if stop == Some(Tool::Colab) { AMBER } else { BONE }));
        pen.tab(column.x, column.y, stop.map_or("all", Tool::title), on, Hit::Filter(stop));
        let room = column.width.saturating_sub(2) as usize;
        let Some(tool) = stop else {
            let count = view.agents().count();
            pen.put(
                column.x + 1,
                column.y + 1,
                &format!("{count} account{}", if count == 1 { "" } else { "s" }),
                STONE,
            );
            pen.put(column.x + 1, column.y + 2, "next 7 days", ASH);
            continue;
        };
        let (text, lit) = outlook(view, tool, room);
        pen.put(column.x + 1, column.y + 1, &fit(&text, room), if lit { hot } else { STONE });
        let line = Rect { x: column.x + 1, y: column.y + 2, width: room.saturating_sub(1) as u16, height: 1 };
        pen.fuse(line, &ahead(view, tool));
    }
}

fn legend(pen: &mut Pen, area: Rect, view: &View) {
    let columns = Columns::of(area, view);
    let y = area.y;
    pen.put(columns.name, y, "account", ASH);
    let lab = view.filter == Some(Tool::Colab);
    let [left, right, until, bank] =
        if lab { ["left", "units", "lasts", "rate"] } else { ["used", "wasted", "until", "bank"] };
    pen.put(columns.bar.x, y, left, ASH);
    let middle = "at this pace";
    if !lab && columns.bar.width >= 36 {
        pen.put(columns.bar.x + (columns.bar.width - middle.len() as u16) / 2, y, middle, ASH);
    }
    pen.right(if lab { columns.waste } else { columns.bar.right() }, y, right, ASH);
    pen.put(columns.reset, y, until, ASH);
    pen.put(columns.bank, y, bank, ASH);
}

fn list(pen: &mut Pen, area: Rect, view: &View, pitch: u16) {
    let columns = Columns::of(area, view);
    if view.rows.is_empty() {
        pen.put(columns.name, area.y, "nothing matches; Esc clears the search", STONE);
    }
    let thick = pitch.min(2);
    let last = if view.on_new() { 1 } else { thick };
    let first = (view.cursor + 1).saturating_sub(((area.height + pitch - last) / pitch) as usize);
    let tops = (area.y..(area.bottom() + 1).saturating_sub(thick)).step_by(pitch.into());
    let y = area.y + view.rows.len().saturating_sub(first) as u16 * pitch;
    if y < area.bottom() && view.query.is_empty() {
        new(pen, Rect { y, height: thick.min(area.bottom() - y), ..area }, &columns, view);
    }
    for ((at, dish), y) in view.rows.iter().enumerate().skip(first).zip(tops) {
        let row = Rect::new(area.x, y, area.width, thick);
        let chosen = at == view.cursor;
        pen.hits.push((row, Hit::Row(at)));
        if chosen {
            pen.clear(row, RAISED);
            for y in row.rows().map(|line| line.y) {
                pen.put(area.x, y, pen.rich("▌", ">"), LIGHT);
            }
        }
        let live = dish.state == State::Cook;
        let ink = if chosen {
            LIGHT
        } else if live {
            BONE
        } else {
            STONE
        };
        pen.put(columns.name, y, dish.account.tool.name(), STONE);
        pen.bold(columns.name + 7, y, &fit(&dish.account.name, columns.long), ink);
        let units = dish.account.units.as_ref().filter(|_| dish.account.signed_in);
        let picked = dish.account.tool == Tool::Colab && dish.account.name == view.picked;
        let note = if picked {
            "picked"
        } else if dish.spare {
            "others"
        } else if dish.pinned {
            "last"
        } else {
            ""
        };
        pen.put(columns.note, y, note, if picked { AMBER } else { STONE });
        let plate = dish.plate.as_ref();
        let bar = Rect { y, height: 1, ..columns.bar };
        match units {
            Some(units) => {
                let all = view.labs().filter_map(|dish| dish.account.units.as_ref());
                pen.tank(
                    Rect { width: bar.width.saturating_sub(1), ..bar },
                    units,
                    all.map(|units| units.left).fold(0.0, f64::max),
                );
            }
            _ => pen.dots(bar, plate, dish.account.reading),
        }
        if thick > 1 {
            let hide = pen.rich('•', '*');
            let who = [dish.account.plan.clone(), dish.account.email.as_deref().map(|email| masked(email, hide))];
            let who = who.into_iter().flatten().collect::<Vec<_>>().join("  ");
            pen.put(columns.name + 7, y + 1, &fit(&who, columns.long + 8), ASH);
            let ends = plate.map(|plate| plate.minutes).or(units.and_then(Units::lasts).filter(|at| *at < WEEK));
            let when = ends.map(|at| local(view.status.at + SignedDuration::from_mins(at)));
            if chosen && plate.is_some_and(|plate| plate.state == State::Cook) {
                pen.now(Rect { y: y + 1, ..bar }, plate.map_or(0.0, |plate| plate.time));
            }
            pen.put(columns.reset, y + 1, &when.unwrap_or_default(), ASH);
        }
        if let Some(units) = units {
            pen.right(columns.waste, y, &format!("{:.0}", units.left), if chosen { LIGHT } else { STONE });
            pen.put(
                columns.reset,
                y,
                &units.lasts().map_or("-".into(), span),
                if dish.state == State::On { ink } else { STONE },
            );
            let rate = if units.rate > 0.0 { format!("{:.1}", units.rate) } else { String::new() };
            pen.put(columns.bank, y, &rate, AMBER);
            let kinds = units.kinds();
            let on = dish.state == State::On && !units.machines.is_empty();
            let word = if on { fit(&kinds, 8) } else { dish.state.text().into() };
            let (word, color) = (&word, [AMBER, LIGHT, CRIMSON][(dish.state as usize).min(2)]);
            pen.bold(columns.state + 2, y, word, color);
            continue;
        }
        let waste =
            plate.filter(|_| live).and_then(|plate| plate.waste).map_or("-".into(), |waste| format!("{waste:.0}%"));
        pen.right(columns.waste, y, &waste, if dish.hurry { CRIMSON } else { STONE });
        pen.put(
            columns.reset,
            y,
            &plate.map_or("-".into(), |plate| span(plate.minutes)),
            if live { ink } else { STONE },
        );
        if let Some(bank) = dish.bank {
            pen.put(columns.bank, y, &format!("+{}", bank.count), if bank.now { STEEL } else { STONE });
        }
        let icon = match (dish.state, dish.hurry) {
            (State::Cook, true) => pen.rich("\u{f06d}", "!"),
            _ => " ",
        };
        pen.put(columns.state, y, icon, CRIMSON);
        let word = dish.state.text();
        match dish.state {
            State::Cook => pen.bold(columns.state + 2, y, word, LIGHT),
            State::Cooked => pen.bold(columns.state + 2, y, word, CRIMSON),
            _ => pen.put(columns.state + 2, y, word, STONE),
        };
    }
}

fn new(pen: &mut Pen, row: Rect, columns: &Columns, view: &View) {
    pen.hits.push((row, Hit::New));
    let chosen = view.on_new();
    if chosen {
        pen.clear(row, RAISED);
        for y in row.rows().map(|line| line.y) {
            pen.put(row.x, y, pen.rich("▌", ">"), LIGHT);
        }
    }
    let Some(new) = &view.new else {
        pen.put(columns.name, row.y, "+", STONE);
        pen.put(columns.name + 7, row.y, "new account", if chosen { LIGHT } else { STONE });
        return;
    };
    pen.put(columns.name, row.y, "+", LIGHT);
    let room = columns.bar.x.saturating_sub(columns.name + 10) as usize;
    let shown: String = new.name.chars().skip(new.name.len().saturating_sub(room)).collect();
    let at = pen.bold(columns.name + 7, row.y, &shown, LIGHT);
    pen.put(at, row.y, "_", if new.tool.is_some() { CRIMSON } else { ASH });
    if new.name.is_empty() {
        pen.put(at + 1, row.y, "type a name", ASH);
    }
    let at = pen.chips(columns.bar.x, row.y, &view.tools(), new.tool);
    let folder = new.tool.filter(|_| !new.name.is_empty()).map(|tool| format!("~/{}{}", tool.folder(), new.name));
    pen.put(at + 2, row.y, &folder.unwrap_or_default(), ASH);
}

fn details(pen: &mut Pen, area: Rect, view: &View, thin: bool) {
    let Some(dish) = view.chosen() else { return };
    let (account, now) = (&dish.account, view.status.at);
    let columns = Columns::of(area, view);
    let end = pen.bold(columns.name, area.y, &dish.name(), LIGHT);
    let end = pen.put(end + 2, area.y, &fit(&heading(view, dish), area.right().saturating_sub(end + 4) as usize), BONE);
    let read = match minutes(account.read_at, now) {
        _ if account.reading => "reading".into(),
        0 => "read now".into(),
        long => format!("read {} ago", span(long)),
    };
    let plan = account.plan.clone().or_else(|| twin(view, account, Tool::Agy)?.plan.clone());
    let facts = [
        account.email.as_deref().map(|email| masked(email, pen.rich('•', '*'))).filter(|_| thin),
        plan.filter(|_| thin || account.tool == Tool::Colab),
        account.login_until.filter(|_| account.signed_in).map(|at| format!("login {} left", span(minutes(now, at)))),
        Some(read),
    ];
    let mut at = area.right() - 1;
    for (part, fact) in facts.into_iter().rev().flatten().enumerate() {
        let start = at.saturating_sub(fact.chars().count() as u16);
        if start < end + 3 {
            break;
        }
        pen.put(start, area.y, &fact, if part == 0 && account.trouble.is_some() { CRIMSON } else { ASH });
        at = start.saturating_sub(3);
    }
    for (y, note) in (area.y + 1..area.bottom()).zip(notes(view, dish)) {
        let end = if note.kind.is_empty() { columns.bar.x } else { columns.note };
        let ghost = note.look == Look::Ghost;
        let ink = if ghost { FAINT } else { STONE };
        if note.look == Look::Button {
            pen.tab(columns.name, y, &note.name, Some((GROUND, BONE)), Hit::Enter);
        } else {
            pen.put(columns.name, y, &fit(&note.name, end.saturating_sub(columns.name + 1) as usize), ink);
        }
        pen.put(columns.note, y, &fit(&note.kind, 7), ink);
        let mut x = columns.bar.x;
        if let Some(bar) = &note.bar {
            let (full, bare) = pen.rich(("●", "·"), ("#", "."));
            let width = columns.bar.width.saturating_sub(bar.open.into());
            let on = share(bar.share, width).max(u16::from(bar.share > 0.0));
            for at in 0..width {
                let dot = if bar.alive { pen.pop(at, y, full) } else { full };
                if at < on || !bar.open {
                    pen.put(x + at, y, if at < on { dot } else { bare }, if at < on { bar.color } else { FAINT });
                }
            }
            x = columns.bar.right() + 2;
        }
        pen.put(x, y, &fit(&note.text, area.right().saturating_sub(x) as usize), if ghost { FAINT } else { BONE });
    }
}

fn foot(pen: &mut Pen, area: Rect, view: &View) {
    let y = area.y;
    let lab = view.filter == Some(Tool::Colab);
    let wide = area.width >= pen.rich(90, 100);
    let modes = area.right().saturating_sub(if wide { 36 } else { 23 });
    let mut at = area.x + 2;
    if let Some(said) = &view.said {
        let end = pen.bold(at, y, &fit(said, area.width.saturating_sub(4) as usize), LIGHT);
        if end + 2 > modes {
            return;
        }
    } else if view.query.is_empty() {
        let (up, left) = pen.rich(("↑↓", "←→"), ("up/down", "left/right"));
        let enter = match view.chosen() {
            None => "add",
            Some(dish) if dish.state == State::Out => "sign in",
            Some(dish) if dish.account.tool == Tool::Colab => "pick",
            Some(_) => "cook",
        };
        let keys = match &view.new {
            Some(new) if new.tool.is_none() => [(left, "choose a tool"), ("type", "name"), ("Esc", "back"), ("", "")],
            Some(_) => [(left, "tool"), ("type", "name"), ("Enter", "sign in"), ("Esc", "back")],
            None => [(up, "account"), (left, "tool"), ("type", "search"), ("Enter", enter)],
        };
        for (key, does) in keys {
            if key.is_empty() || at as usize + key.chars().count() + does.len() + 2 > modes as usize {
                break;
            }
            at = pen.put(at, y, key, BONE);
            at = pen.put(at + 1, y, does, ASH) + 2;
        }
    } else {
        at = pen.put(at, y, "search ", STONE);
        at = pen.bold(at, y, &view.query, LIGHT);
        pen.put(at, y, "_", CRIMSON);
    }
    let at = pen.put(modes, y, "Shift+Tab", BONE) + 1;
    if lab {
        let on = GPUS.iter().position(|gpu| gpu.name == view.gpu).unwrap_or(0);
        if wide {
            GPUS.iter().enumerate().fold(at, |at, (spot, gpu)| {
                pen.tab(at, y, gpu.name, (spot == on).then_some((GROUND, AMBER)), Hit::Gpu(spot))
            });
        } else {
            let next = (on + 1) % GPUS.len();
            pen.tab(at, y, GPUS[on].name, Some((GROUND, AMBER)), Hit::Gpu(next));
            pen.tab(at + 6, y, GPUS[next].name, None, Hit::Gpu(next));
        }
        return;
    }
    let auto = (view.mode == Mode::Auto).then_some((GROUND, BONE));
    let at = pen.tab(at, y, "auto", auto, Hit::Mode(Mode::Auto));
    pen.tab(at, y, "yolo", (view.mode == Mode::Yolo).then_some((LIGHT, CRIMSON)), Hit::Mode(Mode::Yolo));
}

fn small(area: Rect) -> bool {
    area.width < 64 || area.height < 14
}

fn roomy(area: Rect, rows: u16) -> bool {
    area.height >= rows.min(5) + 17
}

fn tall(rows: u16, pitch: u16) -> u16 {
    rows.saturating_mul(pitch).saturating_sub(pitch - 1)
}

fn pitch(area: Rect, rows: u16) -> u16 {
    let free = area.height.saturating_sub(17);
    match rows {
        _ if tall(rows, 3) <= free => 3,
        _ if tall(rows, 2) <= free + 2 => 2,
        _ => 1,
    }
}

fn room(area: Rect, rows: u16) -> u16 {
    let used = match area {
        _ if small(area) => 2,
        _ if roomy(area, rows) => 17,
        _ => 11,
    };
    area.height.saturating_sub(used).min(rows)
}

fn page(pen: &mut Pen, area: Rect, view: &View) {
    pen.clear(area, GROUND);
    if small(area) {
        let columns = Rect { height: area.height.saturating_sub(2), ..area };
        for ((at, dish), y) in view
            .rows
            .iter()
            .enumerate()
            .skip((view.cursor + 1).saturating_sub(columns.height as usize))
            .zip(columns.y..columns.bottom())
        {
            let chosen = at == view.cursor;
            let color = match dish.state {
                State::Cook if dish.hurry => CRIMSON,
                State::On => AMBER,
                State::Cook => LIGHT,
                State::Cooked => CRIMSON,
                _ => STONE,
            };
            let why = &dish.why;
            pen.hits.push((Rect::new(area.x, y, area.width, 1), Hit::Row(at)));
            pen.put(area.x, y, if chosen { ">" } else { " " }, LIGHT);
            pen.put(area.x + 2, y, dish.state.text(), color);
            pen.put(area.x + 10, y, &format!("{}  {why}", dish.name()), if chosen { LIGHT } else { STONE });
        }
        let y = columns.y + (view.rows.len() as u16).min(columns.height.saturating_sub(1));
        if view.on_new() && !columns.is_empty() {
            let line = Rect::new(area.x, y, area.width, 1);
            pen.clear(line, GROUND);
            pen.hits.push((line, Hit::New));
            let text = view.new.as_ref().map_or("+ new account".into(), |new| {
                format!("+ {} {}_", new.tool.map_or("left/right: tool", Tool::name), new.name)
            });
            pen.put(area.x + 2, y, &text, LIGHT);
        }
        return;
    }
    let rows = view.agents().count().max(view.labs().count()) as u16 + 1;
    let more = roomy(area, rows);
    let pitch = pitch(area, rows);
    let tight = u16::from(pitch == 2 && tall(rows, 2) + 17 > area.height);
    let room = if tight > 0 { tall(rows, 2) } else { room(area, tall(rows, pitch)) };
    let spare = area.height.saturating_sub(room + 17);
    let gap = if more { 1 + (spare / 5).min(1) } else { 0 };
    let card = 5 - tight + spare.min(1) + spare.saturating_sub(5).min(1);
    let [_, top, _, tabs, _, line, body, _, zone, _, keys, _] = Layout::vertical([
        Constraint::Length(1 - tight),
        Constraint::Length(3),
        Constraint::Length(gap),
        Constraint::Length(3),
        Constraint::Length(gap),
        Constraint::Length(1),
        Constraint::Length(room),
        Constraint::Length(gap),
        Constraint::Length(if more { card } else { 0 }),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(spare.saturating_sub(1).min(1)),
    ])
    .areas(area);
    let edge = if area.width >= 100 { 3 } else { 2 };
    let inner = |zone: Rect| Rect { x: area.x + edge, width: area.width - 2 * edge, ..zone };
    head(pen, inner(top), view);
    radar(pen, inner(tabs), view);
    legend(pen, inner(line), view);
    list(pen, inner(body), view, pitch);
    if more {
        details(pen, inner(zone), view, pitch == 1);
    }
    foot(pen, inner(keys), view);
}

pub fn draw(buf: &mut Buffer, view: &View) -> Hits {
    let area = buf.area;
    let mut pen = Pen { buf, font: view.font, beat: view.playing.as_secs_f64(), alive: view.alive, hits: Vec::new() };
    page(&mut pen, area, view);
    pen.hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::SCENES;

    fn view(scene: &str) -> View {
        View::demo(scene).unwrap_or_else(|err| unreachable!("{err}"))
    }

    fn sheet(wide: u16, high: u16) -> Buffer {
        Buffer::empty(Rect::new(0, 0, wide, high))
    }

    const SIZES: [(u16, u16); 7] = [(1, 1), (30, 8), (64, 14), (80, 24), (100, 30), (145, 47), (220, 60)];

    #[test]
    fn every_scene_draws_at_every_size() {
        for (scene, _) in SCENES {
            let mut view = view(scene);
            view.cursor = view.rows.len().saturating_sub(1);
            for ((wide, high), font) in SIZES.into_iter().flat_map(|size| [(size, Font::Rich), (size, Font::Plain)]) {
                view.font = font;
                draw(&mut sheet(wide, high), &view);
            }
            view.query = "zzz".into();
            view.sift();
            draw(&mut sheet(80, 24), &view);
        }
    }

    #[test]
    fn the_chosen_row_is_always_on_screen() {
        let mut view = view("rush");
        for (cursor, high) in
            (0..view.rows.len()).flat_map(|cursor| [14, 24, 32, 47, 60, 80].map(|high| (cursor, high)))
        {
            view.cursor = cursor;
            let hits = draw(&mut sheet(80, high), &view);
            assert!(hits.iter().any(|(_, hit)| *hit == Hit::Row(cursor)), "row {cursor}, {high} high");
        }
    }

    #[test]
    fn a_tall_window_shows_every_account() {
        for (scene, _) in SCENES {
            let view = view(scene);
            for high in 32..90 {
                let hits = draw(&mut sheet(145, high), &view);
                let rows = hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(_))).count();
                assert_eq!(rows, view.rows.len(), "{scene}, {high} high");
            }
        }
    }

    fn place(view: &View, size: (u16, u16)) -> Vec<(u16, u16)> {
        let mut buf = sheet(size.0, size.1);
        let hits = draw(&mut buf, view);
        let lines: Vec<String> = buf
            .content
            .chunks(size.0.into())
            .map(|line| line.iter().map(|cell| cell.symbol().chars().next().unwrap_or(' ')).collect())
            .collect();
        let find = |text: &str| {
            let spot = |(y, line): (usize, &String)| Some((line.find(text)? as u16, y as u16));
            lines.iter().enumerate().rev().find_map(spot).unwrap_or_default()
        };
        let tabs = hits.iter().filter(|(_, hit)| matches!(hit, Hit::Filter(_))).map(|(area, _)| (area.x, area.y));
        let card = (0, find("read ").1);
        tabs.chain(["Shift+Tab", "type search", "account "].map(find)).chain([card]).collect()
    }

    #[test]
    fn nothing_moves_when_you_choose_another_row_tool_or_gpu() {
        for (size, scene) in
            SIZES[3..].iter().copied().chain([(140, 42), (140, 43)]).flat_map(|size| [(size, "rush"), (size, "storm")])
        {
            let mut view = view(scene);
            let before = place(&view, size);
            for filter in [None].into_iter().chain(view.tools().into_iter().map(Some)) {
                (view.filter, view.cursor) = (filter, 0);
                view.sift();
                for row in 0..view.rows.len() {
                    view.cursor = row;
                    view.gpu = GPUS[row % GPUS.len()].name.into();
                    assert_eq!(before, place(&view, size), "{scene} {size:?} {filter:?} row {row}");
                }
            }
            view.said = Some("short".into());
            let mut after = place(&view, size);
            let keys = before.len() - 3..before.len() - 1;
            after[keys.clone()].copy_from_slice(&before[keys]);
            assert_eq!(before, after, "{scene} {size:?} with a message");
        }
    }

    #[test]
    fn every_gpu_is_a_click_away_and_none_moves() {
        let mut view = view("rush");
        view.filter = Some(Tool::Colab);
        view.sift();
        let mut shown = |size: (u16, u16), gpu: usize| {
            view.gpu = GPUS[gpu].name.into();
            let hits = draw(&mut sheet(size.0, size.1), &view);
            hits.into_iter().filter(|(_, hit)| matches!(hit, Hit::Gpu(_))).map(|hit| hit.0).collect::<Vec<_>>()
        };
        let first = shown((140, 42), 0);
        assert_eq!(first.len(), GPUS.len());
        for gpu in 0..GPUS.len() {
            assert_eq!(shown((140, 42), gpu), first);
            let small = shown((80, 24), gpu);
            assert!(small.len() == 2 && small[0].right() <= small[1].x && small[1].right() <= 80, "{small:?}");
        }
    }

    #[test]
    fn the_tools_stay_where_they_are_while_you_type_a_name() {
        let mut view = view("rush");
        view.cursor = view.rows.len();
        let mut spots = Vec::new();
        for name in ["", "a", "a-name-that-is-quite-long"] {
            view.new = Some(super::super::New { tool: None, name: name.into() });
            let hits = draw(&mut sheet(140, 42), &view);
            spots.push(
                hits.into_iter().filter(|(_, hit)| matches!(hit, Hit::Tool(_))).map(|hit| hit.0).collect::<Vec<_>>(),
            );
        }
        assert!(spots[0].len() == 4 && spots[0] == spots[1] && spots[1] == spots[2]);
    }

    #[test]
    fn no_page_shows_a_whole_email() {
        for (wide, high) in [(80, 24), (145, 47)] {
            let mut buf = sheet(wide, high);
            draw(&mut buf, &view("rush"));
            let text: String = buf.content.iter().map(|cell| cell.symbol()).collect();
            assert!(text.contains("@ex**") && !text.contains("example"));
        }
    }

    #[test]
    fn a_plain_font_gets_only_ascii_marks() {
        let mut buf = sheet(80, 24);
        draw(&mut buf, &view("rush"));
        let odd: Vec<&str> =
            buf.content.iter().map(|cell| cell.symbol()).filter(|mark| !mark.is_ascii() && *mark != "…").collect();
        assert!(odd.is_empty(), "{odd:?}");
    }
}
