use jiff::SignedDuration;
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
};

use super::{
    Hit, View,
    font::Font,
    shade::{AMBER, ASH, BONE, CRIMSON, FAINT, GROUND, LIGHT, RAISED, STEEL, STONE},
};
use crate::{
    burn::{Dish, Plate, State},
    quota::{Tool, Units, WEEK, local, masked, minutes, span},
    tools::Mode,
};

type Hits = Vec<(Rect, Hit)>;

struct Pen<'a> {
    buf: &'a mut Buffer,
    font: Font,
    beat: f64,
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

    fn dots(&mut self, area: Rect, plate: Option<&Plate>, reading: bool) {
        let (full, open, bare, now) = self.rich(("●", "○", "·", "┃"), ("#", "o", ".", "|"));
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
            } else if plate.state == State::Cooked {
                self.put(x, area.y, bare, STONE);
            } else if at < stale {
                self.put(x, area.y, open, ASH);
            } else {
                self.put(x, area.y, full, if plate.hurry { CRIMSON } else { LIGHT });
            }
        }
    }

    fn tank(&mut self, area: Rect, units: &Units, most: f64) {
        let (full, bare) = self.rich(("●", "·"), ("#", "."));
        let left = share(100.0 * units.left / most.max(1.0), area.width);
        for at in 0..area.width {
            let on = at < left;
            self.put(area.x + at, area.y, if on { full } else { bare }, if on { AMBER } else { FAINT });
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

fn verdict(view: &View) -> (&'static str, Color) {
    if view.filter == Some(Tool::Colab) {
        let on = view.labs().any(|dish| dish.state == State::On);
        return if on { ("COOKING", AMBER) } else { ("LET IT COOK", LIGHT) };
    }
    match view.agents().any(|dish| dish.state == State::Cook) {
        true => ("LET IT COOK", LIGHT),
        false if view.agents().next().is_none() => ("NO ACCOUNTS YET", LIGHT),
        false if view.all.iter().any(|dish| dish.state == State::Reading) => ("READING", LIGHT),
        false if view.all.iter().all(|dish| dish.state != State::Cooked) => ("NOTHING TO COOK", LIGHT),
        false => ("WE'RE COOKED", CRIMSON),
    }
}

fn orders(view: &View) -> Vec<(String, Color)> {
    if view.filter == Some(Tool::Colab) {
        let on = view.labs().filter(|dish| dish.state == State::On);
        let lines: Vec<_> = on.take(2).map(|dish| (format!("{}: {}", dish.name(), dish.why), BONE)).collect();
        let left: f64 = view.labs().filter_map(|dish| dish.account.units.as_ref()).map(|units| units.left).sum();
        return if lines.is_empty() { vec![(format!("{left:.0} units, nothing is on"), BONE)] } else { lines };
    }
    let mut lines = Vec::new();
    if let Some(dish) = view.all.iter().filter(|dish| dish.hurry).max_by(|a, b| a.waste().total_cmp(&b.waste())) {
        let first = view.all.iter().find(|dish| dish.hurry && !dish.pinned).unwrap_or(dish);
        lines.push((format!("{}: {}", first.name(), first.why), BONE));
    }
    if let Some((dish, bank)) =
        view.all.iter().find_map(|dish| dish.bank.filter(|bank| bank.now).map(|bank| (dish, bank)))
    {
        let until = bank.minutes.map_or("any time".into(), |at| format!("within {}", span(at)));
        lines.push((format!("{}: use the banked reset {until}", dish.name()), STEEL));
    }
    if lines.is_empty() {
        let line = match view.agents().next() {
            Some(dish) if dish.state == State::Cooked => format!(
                "{} is first, back in {}",
                dish.name(),
                span(dish.plate.as_ref().map_or(0, |plate| plate.minutes))
            ),
            Some(dish) if dish.state == State::Cook => "no hurry, nothing goes to waste soon".into(),
            Some(dish) if dish.state == State::Reading => "asking every account for its quota".into(),
            Some(dish) => format!("{}: {}", dish.name(), dish.why),
            None => "install and sign in to Claude Code, Codex or Antigravity".into(),
        };
        lines.push((line, BONE));
    }
    lines
}

fn outlook(view: &View, tool: Tool, room: usize) -> (String, f64) {
    let pick = |long: String, short: String| if long.chars().count() <= room { long } else { short };
    if tool == Tool::Colab {
        let units = || view.labs().filter_map(|dish| dish.account.units.as_ref());
        let (on, left): (usize, f64) = (units().map(|units| units.on).sum(), units().map(|units| units.left).sum());
        return if on > 0 { (format!("{on} on"), 1.0) } else { (format!("{left:.0} units"), 0.0) };
    }
    let (news, now) = (&view.status.news, view.status.at);
    if news.read_at.is_none() && view.waiting {
        return ("asking".into(), 0.0);
    }
    if let Some(at) =
        news.resets.iter().filter(|reset| reset.tool == tool && reset.at > now).map(|reset| reset.at).min()
    {
        let left = span(minutes(now, at));
        return (
            pick(format!("resets {}, {left}", local(at)), pick(format!("resets in {left}"), format!("in {left}"))),
            1.0,
        );
    }
    if let Some(odds) = news.odds.iter().find(|odds| odds.tool == tool) {
        return (
            pick(format!("{:.0}% chance today", odds.day * 100.0), format!("{:.0}% today", odds.day * 100.0)),
            odds.day,
        );
    }
    match news.past.iter().find(|past| past.tool == tool) {
        Some(past) => {
            let ago = minutes(past.last, now) / 1440;
            let short = pick(format!("last {ago}d ago"), format!("{ago}d ago"));
            (past.every_days.map_or(short.clone(), |days| pick(format!("{short}, every ~{days}d"), short.clone())), 0.0)
        }
        None if news.offline => ("offline".into(), 0.0),
        None => ("no news".into(), 0.0),
    }
}

fn head(pen: &mut Pen, area: Rect, view: &View) {
    let (title, color) = verdict(view);
    pen.bold(area.x + 2, area.y, title, color);
    let width = area.width as usize - 4;
    for (y, (line, color)) in (area.y + 1..area.bottom()).zip(orders(view)) {
        let line = fit(&line, width);
        pen.clear(Rect::new(area.x + 1, y, line.chars().count() as u16 + 2, 1), GROUND);
        pen.put(area.x + 2, y, &line, color);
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
        pen.tab(column.x, column.y, stop.map_or("all", Tool::name), on, Hit::Filter(stop));
        let room = column.width.saturating_sub(2) as usize;
        let Some(tool) = stop else {
            let count = view.agents().count();
            pen.put(
                column.x + 1,
                column.y + 1,
                &format!("{count} account{}", if count == 1 { "" } else { "s" }),
                STONE,
            );
            continue;
        };
        let (text, chance) = outlook(view, tool, room);
        pen.put(column.x + 1, column.y + 1, &fit(&text, room), if chance > 0.0 { hot } else { STONE });
        for at in 0..room.saturating_sub(1) as u16 {
            let lit = f64::from(at) < chance * (room - 1) as f64;
            let mark = if lit { pen.rich("●", "#") } else { pen.rich("·", ".") };
            pen.put(column.x + 1 + at, column.y + 2, mark, if lit { hot } else { FAINT });
        }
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
    let first = (view.cursor + 1).saturating_sub(((area.height + pitch - thick) / pitch) as usize);
    let tops = (area.y..(area.bottom() + 1).saturating_sub(thick)).step_by(pitch.into());
    if let Some(y) = tops.clone().nth(view.rows.len().saturating_sub(first)).filter(|_| view.query.is_empty()) {
        new(pen, Rect { y, height: thick, ..area }, &columns, view);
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
            let plan = dish.account.plan.as_deref().unwrap_or_default();
            pen.put(columns.name + 7, y + 1, &fit(plan, columns.long + 8), ASH);
            let who = dish.account.email.as_deref().map(masked).unwrap_or_default();
            pen.put(columns.bar.x, y + 1, &fit(&who, columns.bar.width.into()), ASH);
            let ends = plate.map(|plate| plate.minutes).or(units.and_then(Units::lasts).filter(|at| *at < WEEK));
            let when = ends.map(|at| local(view.status.at + SignedDuration::from_mins(at)));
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
    let at = pen.bold(columns.name + 7, row.y, &new.name, LIGHT);
    pen.put(at, row.y, "_", if new.tool.is_some() { CRIMSON } else { ASH });
    if new.name.is_empty() {
        pen.put(at + 1, row.y, "type a name", ASH);
    }
    let end = if new.name.is_empty() { at + 12 } else { at };
    let at = pen.chips(columns.bar.x.max(end + 3), row.y, &view.tools(), new.tool);
    let folder = new.tool.filter(|_| !new.name.is_empty()).map(|tool| format!("~/{}{}", tool.folder(), new.name));
    pen.put(at + 2, row.y, &folder.unwrap_or_default(), ASH);
}

fn details(pen: &mut Pen, area: Rect, view: &View, big: bool) {
    let Some(dish) = view.chosen() else { return };
    let (account, now) = (&dish.account, view.status.at);
    let x = area.x + 2;
    let end = pen.bold(x, area.y, &dish.name(), LIGHT);
    pen.put(end + 2, area.y, &fit(&dish.why, (area.right().saturating_sub(end + 18)) as usize), BONE);
    let read =
        if account.reading { "reading".into() } else { format!("read {} ago", span(minutes(account.read_at, now))) };
    pen.right(area.right() - 1, area.y, &read, if account.trouble.is_some() { CRIMSON } else { ASH });
    let area = if big {
        pace(pen, Rect { x, width: area.width - 3, y: area.y + 1, height: 4 }, dish, view);
        Rect { y: area.y + PACE, height: area.height - PACE, ..area }
    } else {
        area
    };
    let half = area.width * 11 / 20;
    let mut windows = Vec::new();
    for pool in &account.quota.pools {
        for window in &pool.windows {
            let long = window.minutes >= WEEK;
            let name = match (pool.name.as_str(), long) {
                ("all", true) => "week".into(),
                ("all", false) | (_, false) => "5 hours".into(),
                (name, true) => name.to_owned(),
            };
            windows.push((name, window));
        }
    }
    for (y, (name, window)) in (area.y + 1..area.bottom()).zip(&windows) {
        pen.put(x, y, name, STONE);
        let bar = half.saturating_sub(34).clamp(6, 60);
        for at in 0..bar {
            let on = at < share(window.used, bar);
            let mark = if on { pen.rich("●", "#") } else { pen.rich("·", ".") };
            pen.put(x + 9 + at, y, mark, if on { STONE } else { FAINT });
        }
        pen.right(x + bar + 14, y, &format!("{:.0}%", window.used), BONE);
        pen.put(x + bar + 16, y, &local(window.resets_at), STONE);
    }
    let units = account.units.as_ref().filter(|_| account.signed_in);
    let machines = units.map_or(&[][..], |units| &units.machines);
    for (y, machine) in (area.y + 1..area.bottom()).zip(machines) {
        pen.put(x, y, &fit(&machine.kind, 8), AMBER);
        pen.put(x + 9, y, machine.name.as_deref().unwrap_or("started somewhere else"), BONE);
    }
    if units.is_some() && machines.is_empty() {
        pen.put(x, area.y + 1, "cook colab run --gpu T4 train.py", BONE);
        pen.put(x, area.y + 2, "your agents run it, the machine stops after", ASH);
    } else if windows.is_empty() && machines.is_empty() {
        pen.put(x, area.y + 1, "no quota to show", ASH);
    }
    let login = match (account.signed_in, account.login_until) {
        _ if account.reading && account.quota.pools.is_empty() => "-".into(),
        (false, _) => "signed out".into(),
        (true, Some(at)) => format!("{} left", span(minutes(now, at))),
        (true, None) => "signed in".into(),
    };
    let bank = match (dish.bank, dish.bank.and_then(|bank| bank.minutes)) {
        (Some(bank), Some(at)) => {
            format!("{} reset{}, use within {}", bank.count, if bank.count == 1 { "" } else { "s" }, span(at))
        }
        (Some(bank), None) => format!("{} reset{}", bank.count, if bank.count == 1 { "" } else { "s" }),
        _ => "none".into(),
    };
    let unsaid = || if account.reading { "-" } else { "the tool does not say" }.to_owned();
    let same = |tool: Tool| {
        let email = account.email.as_ref()?;
        view.all
            .iter()
            .map(|dish| &dish.account)
            .find(|other| other.tool == tool && other.email.as_ref() == Some(email))
    };
    let plan = match account.tool {
        Tool::Colab => same(Tool::Agy).and_then(|other| other.plan.clone()),
        Tool::Agy => account.plan.clone().map(|plan| match same(Tool::Colab).and_then(|other| other.units.as_ref()) {
            Some(units) => format!("{plan}, colab {:.0} units", units.left),
            None => plan,
        }),
        _ => account.plan.clone(),
    };
    let last = match units {
        Some(units) if units.rate > 0.0 => ("rate", format!("{:.1} units an hour", units.rate)),
        Some(_) => ("rate", "nothing is on".into()),
        None => ("bank", bank),
    };
    let facts = [
        ("email", account.email.as_deref().map_or_else(unsaid, masked)),
        ("plan", plan.unwrap_or_else(unsaid)),
        ("login", login),
        last,
    ];
    let x = area.x + half;
    let key = Rect { x: x + 37, width: area.right().saturating_sub(x + 37), ..area };
    let keyed = !big && key.width >= 22 && dish.plate.is_some();
    let end = if keyed { key.x } else { area.right() };
    for (y, (name, text)) in (area.y + 1..area.bottom()).zip(facts) {
        pen.put(x, y, name, STONE);
        pen.put(x + 7, y, &fit(&text, end.saturating_sub(x + 8) as usize), BONE);
    }
    if keyed {
        explain(pen, key, dish);
    }
}

fn pace(pen: &mut Pen, area: Rect, dish: &Dish, view: &View) {
    let bars = [area.y + 1, area.y + 2].map(|y| Rect { y, height: 1, ..area });
    if let Some(units) = dish.account.units.as_ref().filter(|_| dish.account.signed_in) {
        let most =
            view.labs().filter_map(|dish| dish.account.units.as_ref()).map(|units| units.left).fold(0.0, f64::max);
        pen.bold(
            area.x,
            area.y,
            &format!("{:.0} units left", units.left),
            if units.left < 1.0 { CRIMSON } else { AMBER },
        );
        if units.rate > 0.0 {
            pen.right(area.right(), area.y, &format!("{:.0} units a day", units.rate * 24.0), STONE);
        }
        return bars.into_iter().for_each(|bar| pen.tank(bar, units, most));
    }
    bars.into_iter().for_each(|bar| pen.dots(bar, dish.plate.as_ref(), dish.account.reading));
    let Some(plate) = &dish.plate else { return };
    let used = format!("{:.0}% used", plate.used);
    let end = pen.bold(area.x, area.y, &used, STONE);
    let waste = plate.waste.filter(|waste| *waste >= 1.0 && plate.state == State::Cook);
    let mut right = area.right();
    if let Some(waste) = waste {
        let text = format!("{waste:.0}% wasted");
        right = right.saturating_sub(text.len() as u16);
        pen.bold(right, area.y, &text, if plate.hurry { CRIMSON } else { LIGHT });
    }
    let rest = (100.0 - plate.used - waste.unwrap_or(0.0)).max(0.0);
    if rest >= 1.0 {
        let text = format!("{rest:.0}% {}", if plate.waste.is_some() { "more at this pace" } else { "left" });
        let last = right.saturating_sub(text.len() as u16 + 3);
        let at = (area.x + share(plate.used, area.width)).max(end + 3);
        if last >= end + 3 {
            pen.put(at.min(last), area.y, &text, STONE);
        }
    }
    let text = pen.rich("now → ", "now > ").to_owned() + &format!("{:.0}% of the time is gone", plate.time);
    let at = share(plate.time, area.width).min(area.width.saturating_sub(text.chars().count() as u16));
    pen.put(area.x + at, area.y + 3, &text, STONE);
}

fn explain(pen: &mut Pen, area: Rect, dish: &Dish) {
    let Some(plate) = &dish.plate else { return };
    let (full, open, bare, now, on) = pen.rich(("●", "○", "·", "┃", "→"), ("#", "o", ".", "|", ">"));
    let waste = plate.waste.unwrap_or(0.0);
    let rest = (100.0 - plate.used - waste).max(0.0);
    let hot = if plate.hurry { CRIMSON } else { LIGHT };
    let lines = match (plate.state, plate.waste) {
        (State::Cooked, _) => {
            vec![(full, FAINT, format!("{:.0}% used", plate.used)), (bare, STONE, format!("{:.0}% left", plate.left))]
        }
        (_, None) => {
            vec![(full, FAINT, format!("{:.0}% used", plate.used)), (open, ASH, format!("{:.0}% left", plate.left))]
        }
        _ => vec![
            (full, FAINT, format!("{:.0}% used", plate.used)),
            (open, ASH, format!("{rest:.0}% at this pace")),
            (full, hot, format!("{waste:.0}% wasted")),
        ],
    };
    let clock = (now, STONE, format!("{:.0}% of the time {on}", plate.time));
    for (y, (mark, color, text)) in (area.y + 1..area.bottom()).zip(lines.into_iter().chain([clock])) {
        pen.put(area.x, y, mark, color);
        pen.put(area.x + 2, y, &text, STONE);
    }
}

fn foot(pen: &mut Pen, area: Rect, view: &View) {
    let y = area.y;
    let modes = area.right().saturating_sub(23);
    if let Some(said) = &view.said {
        pen.bold(area.x + 2, y, &fit(said, area.width.saturating_sub(4) as usize), LIGHT);
        return;
    }
    let mut at = area.x + 2;
    if view.query.is_empty() {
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
            None if view.chosen().is_some_and(|dish| dish.state == State::On) => {
                [(up, "account"), (left, "tool"), ("Enter", enter), ("Delete", "stop it")]
            }
            None => [(up, "account"), (left, "tool"), ("Enter", enter), ("type", "search")],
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

const PACE: u16 = 5;

fn big(area: Rect, rows: u16) -> bool {
    area.width >= 80 && area.height >= rows + 17 + PACE
}

fn pitch(area: Rect, rows: u16) -> u16 {
    let free = area.height.saturating_sub(17);
    (2..=3).rev().find(|pitch| rows.saturating_mul(*pitch) <= free + pitch / 3).unwrap_or(1)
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
    let big = big(area, rows);
    let extra = if big { PACE } else { 0 };
    let free = Rect { height: area.height - extra, ..area };
    let pitch = pitch(free, rows);
    let room = room(free, rows * pitch - pitch / 3);
    let spare = free.height.saturating_sub(room + 17);
    let gap = if more { 1 + (spare / 4).min(1) } else { 0 };
    let [_, top, _, tabs, _, line, body, _, card, _, keys, _] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Length(gap),
        Constraint::Length(3),
        Constraint::Length(gap),
        Constraint::Length(1),
        Constraint::Length(room),
        Constraint::Length(gap),
        Constraint::Length(if more { 5 + extra } else { 0 }),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(spare.min(1)),
    ])
    .areas(area);
    let edge = if area.width >= 100 { 3 } else { 2 };
    let inner = |zone: Rect| Rect { x: area.x + edge, width: area.width - 2 * edge, ..zone };
    head(pen, inner(top), view);
    radar(pen, inner(tabs), view);
    legend(pen, inner(line), view);
    list(pen, inner(body), view, pitch);
    if more {
        details(pen, inner(card), view, big);
    }
    foot(pen, inner(keys), view);
}

pub fn draw(buf: &mut Buffer, view: &View) -> Hits {
    let area = buf.area;
    let mut pen = Pen { buf, font: view.font, beat: view.playing.as_secs_f64(), hits: Vec::new() };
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

    #[test]
    fn nothing_moves_when_you_choose_another_row_or_tool() {
        let place = |view: &View| {
            let still = |hit: &Hit| !matches!(hit, Hit::New) && !matches!(hit, Hit::Row(at) if *at > 0);
            draw(&mut sheet(80, 24), view)
                .into_iter()
                .filter(|(_, hit)| still(hit))
                .map(|(area, _)| area)
                .collect::<Vec<_>>()
        };
        for (scene, _) in SCENES {
            let mut view = view(scene);
            let before = place(&view);
            view.filter = Some(Tool::Codex);
            view.sift();
            assert_eq!(before, place(&view), "{scene}");
        }
    }

    #[test]
    fn no_page_shows_a_whole_email() {
        for (wide, high) in [(80, 24), (145, 47)] {
            let mut buf = sheet(wide, high);
            draw(&mut buf, &view("rush"));
            let text: String = buf.content.iter().map(|cell| cell.symbol()).collect();
            assert!(text.contains("@ex…") && !text.contains("example"));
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
