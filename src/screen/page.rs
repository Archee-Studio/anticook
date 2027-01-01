use jiff::{SignedDuration, Timestamp};
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyCode,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
};

use super::{
    Hit, View,
    advice::{Kind, QUARTER, ahead, brief, days, heading, notes, orders, plan, quarter, week},
    font::Font,
    morph::{Morph, glyph, noise},
    pen::{self, Pen, fit, tail},
    shade::{AMBER, ASH, BONE, CRIMSON, FAINT, GROUND, LIGHT, RAISED, STEEL, STONE},
    within,
};
use crate::{
    burn::{Dish, Plate, State},
    quota::{GPUS, Tool, Units, WEEK, date, local, masked, minutes, span},
    tools::Mode,
};

type Hits = Vec<(Rect, Hit)>;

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
        let longest = view.all.iter().map(|dish| pen::wide(&dish.account.name) as u16).max().unwrap_or(0);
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

fn share(value: f64, width: u16) -> u16 {
    ((value / 100.0 * width as f64).round() as u16).min(width)
}

impl Pen<'_, Hit> {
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
        self.tip(area, |_| format!("{:.0}% left", plate.left));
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

    fn days(&mut self, area: Rect, days: &[f64]) {
        let most = days.iter().copied().fold(0.0, f64::max);
        let marks = self.rich(["·", "•", "●"], [".", "-", "#"]);
        for (x, units) in (area.x..area.right()).zip(days) {
            let (size, color) = match units / most.max(0.01) {
                0.0 => (0, FAINT),
                ..0.34 => (1, AMBER),
                _ => (2, AMBER),
            };
            self.put(x, area.y, marks[size], color);
        }
    }

    fn blank(&mut self, columns: &Columns, y: u16, lab: bool) {
        let bar = Rect { width: columns.bar.width.saturating_sub(lab.into()), ..columns.bar };
        let step = (self.beat * 5.0) as u32;
        let line = self.rich("─", "-");
        for (x, room) in [(columns.name, 5), (bar.right() + 2, 7)] {
            for at in x..x + room + (noise(x, y, 1) % 6) as u16 {
                let turn = (step + noise(at, y, 2) % 9) / 9;
                self.put(at, y, &glyph(noise(at, y, turn)).to_string(), FAINT);
            }
        }
        for at in 0..bar.width {
            self.put(bar.x + at, y, line, FAINT);
        }
    }

    fn mark(&mut self, row: Rect) {
        self.clear(row, RAISED);
        for y in row.rows().map(|line| line.y) {
            self.put(row.x, y, self.rich("▌", ">"), LIGHT);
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

fn several(each: &[String]) -> String {
    if each.len() > 1 { each.join(", ") } else { String::new() }
}

fn waste(view: &View) -> Option<(f64, String)> {
    view.coders().find(|dish| dish.plate.is_some())?;
    let lost = |dish: &&Dish| dish.state == State::Cook && dish.waste() >= 1.0;
    let each: Vec<_> = view.all.iter().filter(lost).map(|dish| (dish.waste().round(), dish.name())).collect();
    let says: Vec<_> = each.iter().map(|(waste, name)| format!("{name} {waste:.0}%")).collect();
    Some((each.iter().map(|(waste, _)| waste).fold(0.0, |all, waste| all + waste), several(&says)))
}

fn total(view: &View, tool: Tool) -> (String, String) {
    let (mut left, mut each, colab) = (0.0, Vec::new(), tool == Tool::Colab);
    for dish in view.all.iter().filter(|dish| dish.account.tool == tool && dish.account.signed_in) {
        let units = dish.account.units.as_ref().map(|units| units.left);
        if let Some(mine) = dish.plate.as_ref().map(|plate| plate.left).or(units) {
            left += mine;
            each.push(format!("{} {mine:.0}{}", dish.account.name, if colab { "" } else { "%" }));
        }
    }
    let sum = match each.len() {
        0 => String::new(),
        _ if colab => format!("{left:.0} units"),
        _ => format!("{left:.0}% left"),
    };
    (sum, several(&each))
}

fn soon(view: &View, tool: Tool) -> Option<(String, &'static str)> {
    let (news, now) = (&view.status.news, view.status.at);
    let resets = news.resets.iter().filter(|reset| reset.tool == tool && reset.at > now);
    if let Some(at) = resets.map(|reset| reset.at).min() {
        return Some((format!("resets in {}", span(minutes(now, at))), "https://codex-resets.com"));
    }
    let odds = news.odds.iter().find(|odds| odds.tool == tool)?;
    Some((format!("{:.0}% resets today", odds.day * 100.0), "https://codex.lunarwerx.com"))
}

fn radar(pen: &mut Pen<Hit>, area: Rect, view: &View) {
    let stops: Vec<_> = [None].into_iter().chain(view.tools().into_iter().map(Some)).collect();
    let narrow = if area.width >= 100 { 17 } else { 13 };
    let sizes = stops.iter().map(|stop| match stop {
        None => Constraint::Length(narrow.max(15)),
        Some(Tool::Colab) => Constraint::Length(narrow),
        _ => Constraint::Fill(1),
    });
    let columns = Layout::horizontal(sizes).split(Rect { x: area.x + 1, width: area.width - 1, ..area });
    for (stop, column) in stops.into_iter().zip(columns.iter().copied()) {
        let colab = stop == Some(Tool::Colab);
        let on = (view.filter == stop).then_some((GROUND, if colab { AMBER } else { BONE }));
        pen.hits.push((Rect { width: column.width.saturating_sub(1), ..column }, Hit::Filter(stop)));
        let end = pen.tab(column.x, column.y, stop.map_or("all", Tool::title), on, Hit::Filter(stop));
        let many = view.all.iter().filter(|dish| within(stop, dish.account.tool));
        pen.put(end + u16::from(on.is_some()), column.y, &many.count().to_string(), ASH);
        let line = Rect { x: column.x + 1, y: column.y + 2, width: column.width.saturating_sub(3), height: 1 };
        pen.fuse(line, &ahead(view, stop));
        let cell = WEEK / i64::from(line.width.saturating_sub(1).max(1));
        pen.tip(line, |at| week(view, stop, i64::from(at) * cell - cell / 2, i64::from(at) * cell + cell - cell / 2));
        let Some(tool) = stop else {
            if let Some((lost, each)) = waste(view) {
                let hot = view.coders().any(|dish| dish.hurry);
                let (x, y) = (column.x + 1, column.y + 1);
                let end = pen.put(x, y, &format!("{lost:.0}% to waste"), if hot { CRIMSON } else { ASH });
                pen.tip(Rect::new(x, y, end - x, 1), |_| each);
            }
            continue;
        };
        let (y, room) = (column.y + 1, column.width.saturating_sub(2));
        let on: usize = view.labs().filter_map(|dish| dish.account.units.as_ref()).map(|units| units.on).sum();
        let (sum, each) = total(view, tool);
        let running = (colab && on > 0).then(|| format!("{on} on"));
        let both = running.as_ref().is_some_and(|text| sum.len() + text.len() < room.into());
        let sum = if running.is_some() && !both { String::new() } else { sum };
        let mut end = pen.put(column.x + 1, y, &fit(&sum, room.into()), ASH);
        pen.tip(Rect::new(column.x + 1, y, end - column.x - 1, 1), |_| each);
        if let Some(text) = running {
            pen.put(end + u16::from(both), y, &text, AMBER);
        } else if let Some((text, site)) = soon(view, tool)
            && end + 2 + text.chars().count() as u16 <= column.x + 1 + room
        {
            let start = end + 2;
            end = pen.put(start, y, &text, STEEL);
            let says = Rect::new(start, y, end - start, 1);
            pen.hits.push((says, Hit::Open(site)));
            pen.tip(says, |_| format!("from {}, click to open", &site[8..]));
        }
    }
}

fn head(pen: &mut Pen<Hit>, area: Rect, view: &View) {
    let x = area.x + 2;
    pen.bold(x, area.y, "INBOX", LIGHT);
    let orders = orders(view);
    let wide = orders.iter().map(|order| pen::wide(&order.does)).max().unwrap_or(0) as u16;
    for ((at, order), y) in orders.iter().enumerate().zip(area.y + 1..area.bottom()) {
        let mut start = x;
        if order.open.is_some() {
            if view.mail() == Some(at) {
                pen.mark(Rect::new(area.x, y, area.width, 1));
            }
            let key = pen.rich(format!(" {} ", at + 1), format!("[{}]", at + 1));
            let back = if order.color == BONE { RAISED } else { order.color };
            let look = Style::new().add_modifier(Modifier::BOLD);
            pen.style(x, y, &key, if pen.font == Font::Rich { look.fg(LIGHT).bg(back) } else { look.fg(order.color) });
            pen.bold(x + 4, y, &order.does, LIGHT);
            pen.hits.push((Rect::new(area.x, y, area.width, 1), Hit::Order(at)));
            start = x + 4 + wide + 2;
        }
        if !order.hot.is_empty() {
            start = pen.bold(start, y, &order.hot, order.color) + 1;
        }
        let ink = if order.hot.is_empty() { order.color } else { STONE };
        pen.put(start, y, &fit(&order.why, area.right().saturating_sub(start) as usize), ink);
    }
}

fn legend(pen: &mut Pen<Hit>, area: Rect, view: &View, pitch: u16) {
    let columns = Columns::of(area, view);
    let y = area.y;
    pen.put(columns.name, y, "account", ASH);
    let lab = view.filter == Some(Tool::Colab);
    let [left, right, until, bank] =
        if lab { ["left", "units", "lasts", "rate"] } else { ["used", "wasted", "until", "bank"] };
    pen.put(columns.bar.x, y, left, ASH);
    let middle = "at this pace";
    let time = view.shown().and_then(|dish| dish.plate.as_ref()).map(|plate| plate.time);
    if let Some(time) = time.filter(|_| pitch == 1 && !lab) {
        let bar = Rect { x: columns.bar.x + 5, y, width: columns.bar.width.saturating_sub(12), height: 1 };
        let at = share(time, columns.bar.width).saturating_sub(5);
        pen.now(bar, 100.0 * f64::from(at) / f64::from(bar.width.max(1)));
    } else if !lab && columns.bar.width >= 36 {
        pen.put(columns.bar.x + (columns.bar.width - middle.len() as u16) / 2, y, middle, ASH);
    }
    pen.right(if lab { columns.waste } else { columns.bar.right() }, y, right, ASH);
    pen.put(columns.reset, y, until, ASH);
    pen.put(columns.bank, y, bank, ASH);
}

fn list(pen: &mut Pen<Hit>, area: Rect, view: &View, pitch: u16) {
    let columns = Columns::of(area, view);
    if view.rows.is_empty() {
        pen.dots(Rect { y: area.y, height: 1, ..columns.bar }, None, false);
    }
    let in_list = view.mail().is_none();
    let first = (view.cursor + 1).saturating_sub(area.height.div_ceil(pitch).into());
    let tops = (area.y..(area.bottom() + 1).saturating_sub(pitch)).step_by(pitch.into());
    let y = area.y + view.rows.len().saturating_sub(first) as u16 * pitch;
    if y < area.bottom() && view.query.is_empty() {
        new(pen, Rect { y, height: 1, ..area }, &columns, view);
    }
    for ((at, dish), y) in view.rows.iter().enumerate().skip(first).zip(tops) {
        let row = Rect::new(area.x, y, area.width, pitch);
        let chosen = at == view.cursor && in_list;
        pen.hits.push((row, Hit::Row(at)));
        if chosen {
            pen.mark(row);
        }
        let live = dish.state == State::Cook;
        let ink = if chosen {
            LIGHT
        } else if dish.hurry {
            BONE
        } else {
            STONE
        };
        pen.put(columns.name, y, dish.account.tool.name(), STONE);
        let typed = view.name.as_ref().filter(|_| chosen);
        if let Some(typed) = typed {
            let end = pen.bold(columns.name + 7, y, tail(typed, columns.long + 7), LIGHT);
            pen.put(end, y, "_", CRIMSON);
        } else {
            pen.bold(columns.name + 7, y, &fit(&dish.account.name, columns.long), ink);
        }
        let units = dish.account.units.as_ref().filter(|_| dish.account.signed_in);
        let picked = dish.account.tool == Tool::Colab && dish.account.name == view.picked;
        let note = if typed.is_some() {
            ""
        } else if picked {
            "picked"
        } else if dish.spare {
            "others"
        } else {
            ""
        };
        pen.put(columns.note, y, note, if picked { AMBER } else { STONE });
        let place = |x: u16, wide: u16| Rect::new(x, y, wide, 1);
        let plain = pitch == 1;
        let hide = pen.rich('•', '*');
        let who = || -> Vec<String> {
            let email = dish.account.email.as_deref().map(|email| masked(email, hide));
            plan(view, &dish.account).into_iter().chain(email).collect()
        };
        pen.tip(place(columns.name, 7 + columns.long as u16), |_| {
            if plain && !chosen { who().join("  ") } else { String::new() }
        });
        pen.tip(place(columns.note, 7), |_| match note {
            "picked" => "your agents use this one".into(),
            "others" => "gemini is empty, this is the quota of the other models".into(),
            _ => String::new(),
        });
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
        let over = pen.over.is_some_and(|spot| row.contains(spot.into()));
        if (chosen || over) && pitch > 1 && y + 1 < area.bottom() {
            let mut who = who();
            let whole = who.join(" ");
            let short = whole.chars().count() > columns.long + 8;
            let who = if short { who.pop().unwrap_or_default() } else { whole };
            pen.put(columns.name + 7, y + 1, &fit(&who, columns.long + 8), ASH);
            if let Some(trouble) = &dish.account.trouble {
                pen.put(bar.x, y + 1, &fit(trouble, bar.width.into()), CRIMSON);
            } else {
                let ends = plate.map(|plate| plate.minutes);
                let when = ends.map(|at| local(view.status.at + SignedDuration::from_mins(at)));
                pen.put(columns.reset, y + 1, &when.unwrap_or_default(), ASH);
                if let Some(plate) = plate {
                    pen.now(Rect { y: y + 1, ..bar }, plate.time);
                }
            }
        }
        if let Some(units) = units {
            let guess = view.rate(&view.gpu).filter(|(rate, _)| *rate > 0.0 && units.left >= 1.0);
            let guess = guess.map(|(rate, _)| match units.left / rate {
                hours if hours < 48.0 => format!("~{hours:.0}h"),
                hours => format!("~{:.0}d", hours / 24.0),
            });
            pen.right(columns.waste, y, &format!("{:.0}", units.left), if chosen { LIGHT } else { STONE });
            pen.put(
                columns.reset,
                y,
                &units.lasts().map(span).or(guess).unwrap_or_default(),
                if dish.state == State::On { ink } else { STONE },
            );
            let rate = if units.rate > 0.0 { format!("{:.1}", units.rate) } else { String::new() };
            pen.put(columns.bank, y, &rate, AMBER);
            pen.tip(place(columns.reset, 8), |_| match units.lasts() {
                Some(at) => {
                    format!("empty {}", date(view.status.at + SignedDuration::from_mins(at), "%a %-d %b %H:%M"))
                }
                None => format!("with one {} on all the time", view.gpu),
            });
            pen.tip(place(columns.bank, 5), |_| if units.rate > 0.0 { "units an hour".into() } else { String::new() });
            let on = dish.state == State::On && !units.machines.is_empty();
            let word = if on { fit(&units.kinds(), 8) } else { dish.state.text().into() };
            pen.bold(columns.state + 2, y, &word, [AMBER, LIGHT, CRIMSON][(dish.state as usize).min(2)]);
            continue;
        }
        if let Some(waste) = plate.filter(|_| live).and_then(|plate| plate.waste).filter(|waste| *waste >= 1.0) {
            pen.right(columns.waste, y, &format!("{waste:.0}%"), if dish.hurry { CRIMSON } else { STONE });
        }
        pen.put(
            columns.reset,
            y,
            &plate.map_or(String::new(), |plate| span(plate.minutes)),
            if live { ink } else { STONE },
        );
        if let Some(bank) = dish.bank {
            pen.put(columns.bank, y, &format!("+{}", bank.count), if bank.now { STEEL } else { STONE });
        }
        if let Some(plate) = plate {
            let ends = date(view.status.at + SignedDuration::from_mins(plate.minutes), "%a %-d %b %H:%M");
            pen.tip(place(columns.reset, 8), |_| if plain { format!("fresh again {ends}") } else { String::new() });
        }
        if let Some(bank) = dish.bank.filter(|_| !chosen) {
            let ends = bank.minutes.map_or(String::new(), |at| format!(", the first is gone in {}", span(at)));
            pen.tip(place(columns.bank, 3), |_| {
                format!(
                    "{} saved{ends}",
                    if bank.count == 1 { "1 reset".into() } else { format!("{} resets", bank.count) }
                )
            });
        }
        pen.tip(place(columns.state, 10), |_| match dish.state {
            State::Cook if dish.hurry => "use it first, a lot goes to waste soon".into(),
            State::Cook => "it has quota, click twice to open".into(),
            State::Unread if plain && !chosen => dish.why.clone(),
            _ => String::new(),
        });
        pen.put(columns.state, y, if dish.hurry { pen.rich("\u{f06d}", "!") } else { " " }, CRIMSON);
        let word = dish.state.text();
        match dish.state {
            State::Cook => pen.bold(columns.state + 2, y, word, if dish.hurry || chosen { LIGHT } else { STONE }),
            State::Cooked => pen.bold(columns.state + 2, y, word, CRIMSON),
            _ => pen.put(columns.state + 2, y, word, STONE),
        };
    }
}

fn new(pen: &mut Pen<Hit>, row: Rect, columns: &Columns, view: &View) {
    pen.hits.push((row, Hit::New));
    let chosen = view.on_new();
    if chosen {
        pen.mark(row);
    }
    let Some(new) = &view.new else {
        pen.put(columns.name, row.y, "+", STONE);
        pen.put(columns.name + 7, row.y, "new account", if chosen { LIGHT } else { STONE });
        return;
    };
    pen.put(columns.name, row.y, "+", LIGHT);
    let room = columns.bar.x.saturating_sub(columns.name + 10) as usize;
    let at = pen.bold(columns.name + 7, row.y, tail(&new.name, room), LIGHT);
    pen.put(at, row.y, "_", if new.tool.is_some() { CRIMSON } else { ASH });
    if new.name.is_empty() {
        pen.put(at + 1, row.y, "type a name", ASH);
    }
    let at = pen.chips(columns.bar.x, row.y, &view.tools(), new.tool);
    let folder = new.tool.filter(|_| !new.name.is_empty()).map(|tool| format!("~/{}{}", tool.folder(), new.name));
    pen.put(at + 2, row.y, &folder.unwrap_or_default(), ASH);
}

fn details(pen: &mut Pen<Hit>, area: Rect, view: &View, thin: bool) {
    let columns = Columns::of(area, view);
    let Some(dish) = view.shown() else {
        return area.rows().for_each(|row| pen.blank(&columns, row.y, view.filter == Some(Tool::Colab)));
    };
    let (account, now) = (&dish.account, view.status.at);
    let (title, text, color) = heading(dish);
    let end = pen.bold(columns.name, area.y, title, LIGHT);
    let end = pen.bold(end + 2, area.y, &fit(&text, area.right().saturating_sub(end + 4) as usize), color);
    let lab = title == "USAGE";
    let sum = quarter(view, dish).filter(|_| lab);
    let end = if sum.is_some() { columns.waste } else { end };
    let read = match minutes(account.read_at, now) {
        _ if account.reading => Some("reading".into()),
        _ if account.read_at == Timestamp::UNIX_EPOCH => None,
        0 => Some("now".into()),
        long => Some(format!("{} ago", span(long))),
    };
    let read_ink = if account.trouble.is_some() { CRIMSON } else { ASH };
    let facts = [
        (account.email.as_deref().map(|email| masked(email, pen.rich('•', '*'))).filter(|_| thin), ASH),
        (plan(view, account).filter(|_| thin), ASH),
        (
            account
                .login_until
                .filter(|_| account.signed_in)
                .map(|at| format!("login expires in {}", brief(minutes(now, at)))),
            ASH,
        ),
        (read, read_ink),
    ];
    let mut at = area.right() - 1 - 7;
    pen.put(at, area.y, "refresh", BONE);
    pen.hits.push((Rect::new(at, area.y, 7, 1), Hit::Key(KeyCode::F(5).into())));
    at -= 2;
    for (fact, ink) in facts.into_iter().rev().filter_map(|(fact, ink)| Some((fact?, ink))) {
        let start = at.saturating_sub(fact.chars().count() as u16);
        if start < end + 3 {
            break;
        }
        pen.put(start, area.y, &fact, ink);
        at = start.saturating_sub(3);
    }
    if lab {
        let bar = Rect { y: area.y, height: 1, width: columns.bar.width.saturating_sub(1), ..columns.bar };
        let all = days(view, dish, bar.width.into());
        pen.days(bar, &all);
        pen.tip(bar, |at| {
            let ago = f64::from(bar.width - 1 - at) * QUARTER as f64 / f64::from(bar.width);
            let day = date(view.status.at - SignedDuration::from_hours((ago * 24.0) as i64), "%-d %b %Y, %a");
            let units = all.get(usize::from(at)).copied().unwrap_or_default();
            if units > 0.0 { format!("{day}, about {units:.1} units") } else { day }
        });
        if let Some((sum, says)) = sum {
            pen.right(columns.waste, area.y, &sum, LIGHT);
            pen.tip(Rect::new(bar.right(), area.y, columns.waste - bar.right(), 1), |_| says);
        }
    }
    let top = area.y + 1;
    let wide = area.width >= 100;
    let notes = notes(view, dish);
    for y in (top..area.bottom()).skip(notes.len()) {
        pen.blank(&columns, y, lab);
    }
    for (y, note) in (top..area.bottom()).zip(notes) {
        let end = if note.kind.is_empty() { columns.bar.x } else { columns.note };
        let ghost = note.look == Kind::Ghost;
        let ink = if ghost { FAINT } else { STONE };
        if note.look == Kind::Button {
            pen.tab(columns.name, y, &note.name, Some((GROUND, BONE)), Hit::Key(KeyCode::Enter.into()));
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
                pen.put(x + at, y, if at < on { dot } else { bare }, if at < on { bar.color } else { FAINT });
            }
            x = columns.bar.right() + 2;
        }
        if let Some([units, long, day, says]) = &note.cells {
            let ink = if ghost { FAINT } else { BONE };
            pen.right(columns.waste, y, units, ink);
            pen.put(columns.reset, y, long, ink);
            let bad = says == "failed" || says.starts_with("idle");
            if wide || !bad {
                pen.put(columns.bank, y, day, ink);
            }
            if wide || bad || day == "now" {
                pen.put(columns.state + 2, y, &fit(says, 8), if bad { CRIMSON } else { STONE });
            }
            continue;
        }
        pen.put(x, y, &fit(&note.text, area.right().saturating_sub(x) as usize), if ghost { FAINT } else { BONE });
    }
}

fn search(pen: &mut Pen<Hit>, area: Rect, query: &str) {
    let at = pen.put(area.x, area.y, "search ", STONE);
    let at = pen.bold(at, area.y, tail(query, area.width.saturating_sub(8).into()), LIGHT);
    pen.put(at, area.y, "_", CRIMSON);
}

fn foot(pen: &mut Pen<Hit>, area: Rect, view: &View) {
    let y = area.y;
    let lab = view.filter == Some(Tool::Colab);
    let wide = area.width >= pen.rich(90, 100);
    let modes = area.right().saturating_sub(if lab && wide { 34 } else { 22 });
    let mut at = area.x + 2;
    if let Some(said) = &view.said {
        let end = pen.bold(at, y, &fit(said, area.width.saturating_sub(4) as usize), LIGHT);
        if end + 2 > modes {
            return;
        }
    } else if view.query.is_empty() {
        let (up, left) = pen.rich(("↑↓", "←→"), ("up/down", "left/right"));
        let enter = match view.shown() {
            _ if view.mail().is_some() => "open",
            None => "add",
            Some(dish) if dish.state == State::Out => "sign in",
            Some(dish) if dish.account.tool == Tool::Colab && dish.account.name == view.picked => "copy",
            Some(dish) if dish.account.tool == Tool::Colab => "pick",
            Some(_) => "open",
        };
        let keys = match &view.new {
            None if view.name.is_some() => &[("type", "name"), ("Enter", "keep"), ("Esc", "back")][..],
            Some(new) if new.tool.is_none() => &[(left, "choose a tool"), ("type", "name"), ("Esc", "back")],
            Some(_) => &[(left, "tool"), ("type", "name"), ("Enter", "sign in"), ("Esc", "back")],
            None => &[(up, "account"), (left, "tool"), ("type", "search"), ("Enter", enter)],
        };
        for (key, does) in keys.iter().filter(|(key, does)| wide || (*key, *does) != ("type", "search")) {
            if at as usize + key.chars().count() + does.len() + 2 > modes as usize {
                break;
            }
            let from = at;
            at = pen.put(at, y, key, BONE);
            at = pen.put(at + 1, y, does, ASH) + 2;
            let press = match *key {
                "Enter" => KeyCode::Enter,
                "Space" => KeyCode::Char(' '),
                "Esc" => KeyCode::Esc,
                _ => continue,
            };
            pen.hits.push((Rect::new(from, y, at - from - 2, 1), Hit::Key(press.into())));
        }
    } else {
        search(pen, Rect { x: at, width: modes.saturating_sub(at + 1), ..area }, &view.query);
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
    pen.tip(Rect::new(at, y, 6, 1), |_| "the tool asks before it does something risky".into());
    pen.tip(Rect::new(at + 6, y, 6, 1), |_| "the tool never asks, its permission checks are off".into());
    let at = pen.tab(at, y, "auto", auto, Hit::Mode(Mode::Auto));
    pen.tab(at, y, "yolo", (view.mode == Mode::Yolo).then_some((LIGHT, CRIMSON)), Hit::Mode(Mode::Yolo));
}

fn small(area: Rect) -> bool {
    area.width < 64 || area.height < 14
}

fn tall(rows: u16, pitch: u16) -> u16 {
    rows.saturating_mul(pitch).saturating_sub(pitch - 1)
}

fn card(area: Rect, rows: u16) -> u16 {
    match area.height.saturating_sub(rows.min(5) + 14) {
        ..5 => 0,
        5 => 5,
        _ => 6,
    }
}

fn pitch(area: Rect, rows: u16) -> u16 {
    if tall(rows, 2) + 20 <= area.height { 2 } else { 1 }
}

fn page(pen: &mut Pen<Hit>, area: Rect, view: &View) {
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
                State::On => AMBER,
                State::Cook if !dish.hurry => LIGHT,
                State::Cook | State::Cooked => CRIMSON,
                _ => STONE,
            };
            pen.hits.push((Rect::new(area.x, y, area.width, 1), Hit::Row(at)));
            pen.put(area.x, y, if chosen { ">" } else { " " }, LIGHT);
            pen.put(area.x + 2, y, dish.state.text(), color);
            let text = match view.name.as_ref().filter(|_| chosen) {
                Some(typed) => format!("{} {typed}_", dish.account.tool.name()),
                None => format!("{}  {}", dish.name(), dish.why),
            };
            pen.put(area.x + 10, y, &text, if chosen { LIGHT } else { STONE });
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
        let last = Rect { y: area.bottom().saturating_sub(1), height: 1, ..area };
        if let Some(said) = view.said.as_ref().filter(|_| !columns.is_empty()) {
            pen.bold(last.x, last.y, &fit(said, last.width.into()), LIGHT);
        } else if !view.query.is_empty() && !columns.is_empty() {
            search(pen, last, &view.query);
        }
        return;
    }
    let rows = view.coders().count().max(view.labs().count()) as u16 + 1;
    let pitch = pitch(area, rows);
    let card = card(area, rows);
    let gap = u16::from(card > 0);
    let room = tall(rows, pitch).min(area.height.saturating_sub(9 + 5 * gap + card));
    let [_, top, _, tabs, _, line, body, _, zone, _, keys, _] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Length(gap),
        Constraint::Length(3),
        Constraint::Length(gap),
        Constraint::Length(1),
        Constraint::Length(room),
        Constraint::Min(gap),
        Constraint::Length(card),
        Constraint::Length(gap),
        Constraint::Length(1),
        Constraint::Length(gap),
    ])
    .areas(area);
    let edge = if area.width >= 100 { 3 } else { 2 };
    let inner = |zone: Rect| Rect { x: area.x + edge, width: area.width - 2 * edge, ..zone };
    head(pen, inner(top), view);
    radar(pen, inner(tabs), view);
    legend(pen, inner(line), view, pitch);
    list(pen, inner(body), view, pitch);
    if card > 0 {
        pen.hits.push((inner(zone), Hit::Card));
        details(pen, inner(zone), view, pitch == 1);
    }
    foot(pen, inner(keys), view);
}

pub fn draw(buf: &mut Buffer, view: &View) -> Hits {
    let area = buf.area;
    let mut pen = Pen::new(buf, view.font, view.playing.as_secs_f64(), view.alive, &view.over);
    page(&mut pen, area, view);
    pen.end()
}

pub fn alive(buf: &mut Buffer, view: &View, morph: &mut Morph) -> Hits {
    let hits = draw(buf, view);
    if let Some((area, _)) = hits.iter().find(|(_, hit)| *hit == Hit::Card) {
        let key = view.shown().map(|dish| {
            let notes = notes(view, dish).into_iter().map(|note| note.name + &note.text);
            notes.fold(dish.name(), |all, note| all + "\n" + &note)
        });
        morph.paint(buf, *area, key.unwrap_or_default());
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mock::SCENES, screen::stage::Over};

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
    fn long_and_wide_names_draw_at_the_edges_of_every_size() {
        for name in ["\u{5de5}".repeat(60), "a".repeat(90)] {
            let mut view = view("rush");
            for account in &mut view.status.accounts {
                (account.name, account.trouble) = (name.clone(), Some(name.clone()));
            }
            view.update(Vec::new());
            let steps = |view: &mut View, step: usize| {
                (view.cursor, view.new, view.name) = (0, None, None);
                (view.query, view.said) = (String::new(), None);
                match step {
                    0 => view.name = Some(name.clone()),
                    1 => view.said = Some(name.clone()),
                    2 => view.query = name.clone(),
                    _ => {
                        view.cursor = view.rows.len();
                        view.new = Some(super::super::New { tool: Some(Tool::Agy), name: name.clone() });
                    }
                }
            };
            for (wide, high) in [(0, 0), (1, 3), (3, 3), (63, 40), (64, 13), (64, 14), (99, 31), (600, 200)] {
                for (step, tab) in (0..4).flat_map(|step| [None, Some(Tool::Colab)].map(|tab| (step, tab))) {
                    view.filter = tab;
                    view.sift();
                    steps(&mut view, step);
                    view.over = Over::still(wide / 2, high / 2);
                    draw(&mut sheet(wide, high), &view);
                }
            }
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

    #[test]
    fn a_tip_never_repeats_the_row_it_is_on() {
        for (scene, tab, high) in
            [("rush", None, 30), ("rush", None, 60), ("rush", Some(Tool::Colab), 40), ("morning", None, 60)]
        {
            let mut view = view(scene);
            view.filter = tab;
            view.sift();
            for (x, y) in (0..130).step_by(2).flat_map(|x| (0..high).map(move |y| (x, y))) {
                view.over = Over::still(x, y);
                let mut buf = sheet(130, high);
                let area = buf.area;
                let mut pen = Pen::new(&mut buf, view.font, 0.0, true, &view.over);
                page(&mut pen, area, &view);
                let Some(tip) = pen.tip.take() else { continue };
                let near: String = text(&buf).chars().skip(usize::from(y) * 130).take(260).collect();
                assert!(!near.contains(&tip), "{scene} {x},{y}: {tip}");
            }
        }
    }

    fn text(buf: &Buffer) -> String {
        buf.content().iter().map(|cell| cell.symbol()).collect()
    }

    #[test]
    fn a_resting_mouse_gets_a_tip_and_a_lit_row() {
        let mut view = view("rush");
        let size = (130, 40);
        let hits = draw(&mut sheet(size.0, size.1), &view);
        let row = hits.iter().find(|(_, hit)| *hit == Hit::Row(1)).map(|(area, _)| *area).unwrap_or_default();
        view.over = Over::still(row.x + 45, row.y);
        let mut buf = sheet(size.0, size.1);
        assert_eq!(draw(&mut buf, &view).len(), hits.len());
        assert_eq!(buf[(row.right() - 1, row.y)].bg, RAISED);
        assert!(text(&buf).contains("% "), "{}", text(&buf));
        assert!(buf.content().iter().any(|cell| cell.bg == BONE && cell.symbol() == "%"));
    }

    #[test]
    fn a_tip_stays_on_the_screen_wherever_the_mouse_is() {
        for (wide, high) in [(80, 24), (130, 40)] {
            for (scene, tab) in [("rush", None), ("rush", Some(Tool::Colab))] {
                let mut view = view(scene);
                view.filter = tab;
                view.sift();
                for (x, y) in (0..wide).step_by(3).flat_map(|x| (0..high).map(move |y| (x, y))) {
                    view.over = Over::still(x, y);
                    draw(&mut sheet(wide, high), &view);
                }
            }
        }
    }

    #[test]
    fn the_new_line_is_one_line_high() {
        let mut view = view("rush");
        view.cursor = view.rows.len();
        let hits = draw(&mut sheet(130, 50), &view);
        assert!(hits.iter().filter(|(_, hit)| *hit == Hit::New).all(|(area, _)| area.height == 1));
    }

    fn place(view: &View, size: (u16, u16)) -> Vec<(u16, u16)> {
        let mut buf = sheet(size.0, size.1);
        let hits = draw(&mut buf, view);
        let tabs = hits.iter().filter(|(_, hit)| matches!(hit, Hit::Filter(_))).map(|(area, _)| (area.x, area.y));
        let line = |y| (0..size.0).filter_map(|x| buf.cell((x, y))).map(|cell| cell.symbol()).collect::<String>();
        let titles = ["PACE", "USAGE", "LIMITS", "SIGNED OUT"];
        let card =
            (0..size.1).find(|y| titles.iter().any(|title| line(*y).trim_start_matches(['>', ' ']).starts_with(title)));
        tabs.chain(card.map(|y| (0, y))).collect()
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
            let after = place(&view, size);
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
            assert!(!text.contains("example") && (high < 40 || text.contains("@ex**")));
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

    #[test]
    fn a_name_in_wide_letters_stays_in_its_column() {
        let now = jiff::Timestamp::now();
        let named = |name: &str| {
            let mut status = crate::mock::load("rush", now).unwrap_or_else(|err| unreachable!("{err}"));
            status.accounts[0].name = name.into();
            let view = View::new(status, Mode::Auto);
            let mut buf = sheet(130, 40);
            let hits = draw(&mut buf, &view);
            let at = view.rows.iter().position(|dish| dish.account.name == name);
            let row = hits.iter().find(|(_, hit)| Some(*hit) == at.map(Hit::Row)).map(|hit| hit.0).unwrap_or_default();
            let note = Columns::of(row, &view).note;
            (note..row.right()).map(|x| buf[(x, row.y)].symbol().to_owned()).collect::<String>()
        };
        let plain = named(&"a".repeat(40));
        assert_eq!(named(&"\u{5de5}".repeat(20)), plain);
        assert_eq!(named(&"e\u{301}".repeat(40)), plain);
        assert_eq!(
            (fit("\u{5de5}\u{5de5}", 4), fit("\u{5de5}\u{5de5}", 3)),
            ("\u{5de5}\u{5de5}".into(), "\u{5de5}…".into())
        );
        assert_eq!(fit("ab", 0), "");
    }

    fn shown(view: &View, size: (u16, u16)) -> Vec<String> {
        let mut buf = sheet(size.0, size.1);
        draw(&mut buf, view);
        buf.content.chunks(size.0.into()).map(|row| row.iter().map(|cell| cell.symbol()).collect()).collect()
    }

    fn has(view: &View, size: (u16, u16), text: &str) -> bool {
        shown(view, size).iter().any(|line| line.contains(text))
    }

    #[test]
    fn a_small_window_shows_the_warning_the_search_and_the_new_name() {
        let mut view = view("rush");
        view.click(Hit::Filter(Some(Tool::Colab)));
        view.press(KeyCode::Delete.into());
        for size in [(60, 12), (40, 4), (64, 13), (24, 20)] {
            assert!(has(&view, size, "Delete again stops"), "{size:?} {:?}", shown(&view, size));
        }
        view.press(KeyCode::Char('m').into());
        assert!(has(&view, (40, 6), "search m_"));
        view.press(KeyCode::Esc.into());
        view.name = Some("typed".into());
        assert!(has(&view, (40, 6), "colab typed_"));
    }

    #[test]
    fn what_you_type_last_is_always_in_sight() {
        let mut view = view("rush");
        let long = format!("{}-last", "a".repeat(19));
        for size in [(64, 14), (80, 24), (130, 40)] {
            view.name = Some(long.clone());
            assert!(has(&view, size, "-last_"), "{size:?} {:?}", shown(&view, size));
            view.name = None;
        }
        view.query = format!("{}-last", "\u{5de5}".repeat(90));
        for size in [(40, 6), (64, 14), (80, 24), (130, 40)] {
            let lines = shown(&view, size);
            assert!(lines.iter().any(|line| line.contains("-last_")), "{size:?} {lines:?}");
            assert!(
                small(Rect::new(0, 0, size.0, size.1)) || lines.iter().any(|line| line.contains("Shift+Tab [auto]"))
            );
        }
    }

    #[test]
    fn the_word_picked_never_covers_the_name_you_type() {
        let mut view = view("rush");
        view.click(Hit::Filter(Some(Tool::Colab)));
        view.cursor = view.rows.iter().position(|dish| dish.account.name == view.picked).unwrap_or_default();
        view.name = Some("a-name-of-15-ab".into());
        assert!(has(&view, (130, 40), "a-name-of-15-ab_"), "{:?}", shown(&view, (130, 40)));
    }

    #[test]
    fn an_account_that_was_never_read_has_no_age() {
        let mut view = view("rush");
        for account in &mut view.status.accounts {
            (account.read_at, account.trouble) = (jiff::Timestamp::UNIX_EPOCH, Some("no answer in time".into()));
        }
        view.update(Vec::new());
        assert!(has(&view, (130, 40), "refresh") && !has(&view, (130, 40), " ago"));
    }
}
