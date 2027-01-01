use std::fmt::Write;

use jiff::{SignedDuration, Timestamp};
use ratatui::{
    buffer::Buffer,
    crossterm::event::KeyCode,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
};

use super::{
    Hit, View,
    advice::{
        Kind, NoteName, NoteRef, NoteText, OrderAction, OrderHot, OrderRef, OrderWhy, QUARTER, StackBuf, heading_ref,
        orders_ref, plan, plan_ref, quarter_says, stack_local, stack_quarter_sum, usage_into, visit_notes, week,
    },
    font::Font,
    morph::{Morph, glyph, noise},
    pen::{self, Pen, tail},
    shade::{AMBER, ASH, BONE, CRIMSON, FAINT, GROUND, LIGHT, RAISED, STEEL, STONE},
    within,
};
use crate::{
    burn::{Deadline, Dish, Plate, State},
    quota::{GPUS, Tool, Units, WEEK, date, masked, minutes, span},
    tools::Mode,
};

type Hits = Vec<(Rect, Hit)>;

fn stack_fmt<'a>(buf: &'a mut [u8], args: std::fmt::Arguments<'_>) -> &'a str {
    let mut writer = StackBuf::new(buf);
    let _ = writer.write_fmt(args);
    writer.finish()
}

fn stack_usize(buf: &mut [u8], value: usize) -> &str {
    let mut writer = StackBuf::new(buf);
    writer.push_i64(value as i64);
    writer.finish()
}

fn stack_plus_i64(buf: &mut [u8], value: i64) -> &str {
    let mut writer = StackBuf::new(buf);
    writer.push_byte(b'+');
    writer.push_i64(value);
    writer.finish()
}

fn stack_key(buf: &mut [u8], num: usize, rich: bool) -> &str {
    let mut writer = StackBuf::new(buf);
    if rich {
        writer.push_byte(b' ');
        writer.push_i64(num as i64);
        writer.push_byte(b' ');
    } else {
        writer.push_byte(b'[');
        writer.push_i64(num as i64);
        writer.push_byte(b']');
    }
    writer.finish()
}

fn stack_span(buf: &mut [u8], mins: i64) -> &str {
    let mut writer = StackBuf::new(buf);
    writer.push_span(mins);
    writer.finish()
}

fn stack_ago(buf: &mut [u8], mins: i64) -> &str {
    let mut writer = StackBuf::new(buf);
    writer.push_span(mins);
    writer.push_bytes(b" ago");
    writer.finish()
}

fn stack_login(buf: &mut [u8], mins: i64) -> &str {
    let mut writer = StackBuf::new(buf);
    writer.push_bytes(b"login expires in ");
    writer.push_brief(mins);
    writer.finish()
}

fn stack_masked<'a>(buf: &'a mut [u8], email: &str, hide: char) -> &'a str {
    let (name, place) = email.split_once('@').unwrap_or((email, ""));
    let mut hide_bytes = [0u8; 4];
    let hide_b = hide.encode_utf8(&mut hide_bytes).as_bytes();
    let mut ch_bytes = [0u8; 4];
    let mut writer = StackBuf::new(buf);
    let mut name_chars = name.chars();
    if let Some(first) = name_chars.next() {
        writer.push_bytes(first.encode_utf8(&mut ch_bytes).as_bytes());
    }
    writer.push_bytes(hide_b);
    writer.push_bytes(hide_b);
    if let Some(last) = name_chars.next_back() {
        writer.push_bytes(last.encode_utf8(&mut ch_bytes).as_bytes());
    }
    writer.push_byte(b'@');
    for ch in place.chars().take(2) {
        writer.push_bytes(ch.encode_utf8(&mut ch_bytes).as_bytes());
    }
    writer.push_bytes(hide_b);
    writer.push_bytes(hide_b);
    writer.finish()
}

fn fit_parts(pen: &mut Pen<Hit>, x: u16, y: u16, room: usize, color: Color, parts: &[&str]) -> u16 {
    if room == 0 {
        return x;
    }
    let mut total = 0usize;
    let mut fits = true;
    for part in parts {
        total += pen::wide(part);
        if total > room {
            fits = false;
            break;
        }
    }
    if fits {
        let mut at = x;
        for part in parts {
            if !part.is_empty() {
                at = pen.put(at, y, part, color);
            }
        }
        return at;
    }
    let mut left = room.saturating_sub(1);
    let mut at = x;
    for part in parts {
        if part.is_empty() {
            continue;
        }
        let w = pen::wide(part);
        if w <= left {
            at = pen.put(at, y, part, color);
            left -= w;
        } else {
            if left > 0 {
                let mut take = 0usize;
                let mut buf = [0u8; 4];
                for ch in part.chars() {
                    let cw = pen::char_width(ch, &mut buf);
                    let Some(rem) = left.checked_sub(cw) else { break };
                    left = rem;
                    take += ch.len_utf8();
                }
                if take > 0 {
                    at = pen.put(at, y, &part[..take], color);
                }
            }
            break;
        }
    }
    pen.put(at, y, "…", color)
}

fn tool_stops(view: &View) -> ([Tool; 4], usize) {
    if view.status.accounts.iter().any(|account| account.tool == Tool::Colab) {
        ([Tool::Claude, Tool::Codex, Tool::Agy, Tool::Colab], 4)
    } else {
        ([Tool::Claude, Tool::Codex, Tool::Agy, Tool::Claude], 3)
    }
}

fn ahead_mark(dish: &Dish, tab: Option<Tool>) -> Option<(i64, Color)> {
    let mark = match (&dish.plate, &dish.account.units) {
        (Some(plate), _) => (
            plate.minutes,
            match plate.deadline {
                _ if plate.hurry && tab.is_none() => CRIMSON,
                Deadline::Everyone => STEEL,
                _ if plate.hurry => CRIMSON,
                _ if dish.waste() >= 1.0 => LIGHT,
                _ => STONE,
            },
        ),
        (None, Some(units)) => (units.lasts()?, AMBER),
        _ => return None,
    };
    (mark.0 <= WEEK).then_some(mark)
}

fn sort_marks(marks: &mut [(i64, Color)]) {
    if marks.len() > 1 {
        marks.sort_by_key(|(at, color)| {
            let rank = match *color {
                STONE => 1u8,
                LIGHT => 2,
                CRIMSON => 3,
                _ => 0,
            };
            (rank, *at)
        });
    }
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
        let longest = view.all.iter().map(|dish| pen::wide(&dish.account.name) as u16).max().unwrap_or(0);
        let long = longest.clamp(8, (area.width / 6).max(8));
        let gap = if area.width >= 100 { 4 } else { 2 };
        let fixed = 43 + long + 3 * gap;
        if area.width >= fixed {
            let bar_w = area.width - fixed;
            let name = area.x + 2;
            let note = name + 8 + long;
            let bar_x = note + 8;
            let waste = bar_x + bar_w + 5;
            let reset = waste + gap;
            let bank = reset + 8 + gap;
            let state = bank + 2 + gap;
            return Self {
                name,
                long: long.into(),
                note,
                bar: Rect::new(bar_x, area.y, bar_w, area.height),
                waste,
                reset,
                bank,
                state,
            };
        }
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
    fn dots(&mut self, area: Rect, plate: Option<&Plate>, reading: bool) {
        let (full, bare, now) = self.rich(("●", "·", "┃"), ("#", ".", "|"));
        let wide = area.width;
        let Some(plate) = plate else {
            let beat = self.beat;
            let Some(cells) = self.row_mut(area.x, area.y, wide.into()) else { return };
            for cell in cells.iter_mut() {
                cell.set_symbol(bare);
                cell.fg = FAINT;
            }
            if reading && wide > 0 {
                let head = (beat * 14.0 + f64::from(area.y) * 3.0) % f64::from(wide.max(1) + 8);
                let lo = usize::from(((head - 4.0).max(0.0) as u16).min(wide));
                let hi = usize::from(((head + 1.0).max(0.0) as u16).min(wide)).min(cells.len());
                for (at, cell) in cells.iter_mut().enumerate().take(hi).skip(lo) {
                    if (0.0..4.0).contains(&(head - f64::from(at as u16))) {
                        cell.fg = LIGHT;
                    }
                }
            }
            return;
        };
        let (used, time) = (share(plate.used, wide), share(plate.time, wide).min(wide.saturating_sub(1)));
        let stale = wide - share(plate.waste.unwrap_or(0.0), wide).min(wide - used);
        let mid_end = if plate.state == State::Cooked { wide } else { stale };
        self.tip(area, |_| format!("{:.0}% left", plate.left));
        let (beat, y, alive_rich) = (self.beat, area.y, self.font == Font::Rich && self.alive);
        let Some(cells) = self.row_mut(area.x, y, wide.into()) else { return };
        let used_i = usize::from(used).min(cells.len());
        let mid_i = usize::from(mid_end).min(cells.len());
        for cell in &mut cells[..used_i] {
            cell.set_symbol(full);
            cell.fg = FAINT;
        }
        if mid_i > used_i {
            for cell in &mut cells[used_i..mid_i] {
                cell.set_symbol(bare);
                cell.fg = STONE;
            }
        }
        if cells.len() > mid_i {
            if !plate.hurry {
                for cell in &mut cells[mid_i..] {
                    cell.set_symbol(full);
                    cell.fg = LIGHT;
                }
            } else if alive_rich {
                for (idx, cell) in cells[mid_i..].iter_mut().enumerate() {
                    let at = mid_end + idx as u16;
                    let wave = (beat * 1.6 - f64::from(at) * 0.45 + f64::from(y)).sin();
                    cell.set_symbol(if wave > 0.8 { "•" } else { full });
                    cell.fg = CRIMSON;
                }
            } else {
                for cell in &mut cells[mid_i..] {
                    cell.set_symbol(full);
                    cell.fg = CRIMSON;
                }
            }
        }
        if let Some(cell) = cells.get_mut(usize::from(time)) {
            cell.set_symbol(now);
            cell.fg = STONE;
            cell.modifier |= Modifier::BOLD;
        }
    }

    fn fuse(&mut self, area: Rect, marks: &[(i64, Color)]) {
        let (full, bare) = self.rich(("●", "·"), ("#", "."));
        let wide = area.width;
        let spot = |at: i64| share(100.0 * at as f64 / WEEK as f64, wide.saturating_sub(1));
        let beat = self.beat;
        let alive_rich = self.alive && self.font == Font::Rich;
        let Some(cells) = self.row_mut(area.x, area.y, wide.into()) else { return };
        for cell in cells.iter_mut() {
            cell.set_symbol(bare);
            cell.fg = FAINT;
        }
        if alive_rich
            && let Some((end, color)) =
                marks.iter().filter(|(_, color)| ![STONE, LIGHT].contains(color)).min_by_key(|(at, _)| *at)
        {
            let end = spot(*end);
            let head = (beat * 9.0) % f64::from(end + 12);
            let lo = ((head - 3.0).max(0.0) as u16).min(end);
            let hi = ((head + 1.0).max(0.0) as u16).min(end);
            let fg = *color;
            for at in lo..hi {
                if (0.0..3.0).contains(&(head - f64::from(at)))
                    && let Some(cell) = cells.get_mut(usize::from(at))
                {
                    cell.set_symbol("•");
                    cell.fg = fg;
                }
            }
        }
        for (at, color) in marks {
            if let Some(cell) = cells.get_mut(usize::from(spot(*at))) {
                cell.set_symbol(full);
                cell.fg = *color;
            }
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
        let most = days.iter().copied().fold(0.0, f64::max).max(0.01);
        let marks = self.rich(["·", "•", "●"], [".", "-", "#"]);
        let Some(cells) = self.row_mut(area.x, area.y, usize::from(area.width)) else { return };
        for (cell, units) in cells.iter_mut().zip(days) {
            let (sym, fg) = match units / most {
                0.0 => (marks[0], FAINT),
                ..0.34 => (marks[1], AMBER),
                _ => (marks[2], AMBER),
            };
            cell.set_symbol(sym);
            cell.fg = fg;
        }
    }

    fn blank(&mut self, columns: &Columns, y: u16, lab: bool) {
        let bar = Rect { width: columns.bar.width.saturating_sub(lab.into()), ..columns.bar };
        let step = (self.beat * 5.0) as u32;
        let line = self.rich("─", "-");
        for (x, room) in [(columns.name, 5), (bar.right() + 2, 7)] {
            let count = usize::from(room + (noise(x, y, 1) % 6) as u16);
            if let Some(cells) = self.row_mut(x, y, count) {
                for (idx, cell) in cells.iter_mut().enumerate() {
                    let at = x + idx as u16;
                    let turn = (step + noise(at, y, 2) % 9) / 9;
                    if let Some(sym) = pen::ascii_sym(glyph(noise(at, y, turn)) as u8) {
                        cell.set_symbol(sym);
                        cell.fg = FAINT;
                    }
                }
            }
        }
        self.repeat(bar.x, y, bar.width.into(), line, FAINT);
    }

    fn mark(&mut self, row: Rect) {
        self.clear(row, RAISED);
        let sym = self.rich("▌", ">");
        for y in row.rows().map(|line| line.y) {
            self.put(row.x, y, sym, LIGHT);
        }
    }

    fn tank(&mut self, area: Rect, units: &Units, most: f64) {
        let (full, bare) = self.rich(("●", "·"), ("#", "."));
        let left = share(100.0 * units.left / most.max(1.0), area.width);
        let (beat, y, alive_rich) = (self.beat, area.y, units.on > 0 && self.font == Font::Rich && self.alive);
        let Some(cells) = self.row_mut(area.x, y, area.width.into()) else { return };
        let left_i = usize::from(left).min(cells.len());
        if left_i > 0 {
            if alive_rich {
                for (idx, cell) in cells[..left_i].iter_mut().enumerate() {
                    let wave = (beat * 1.6 - f64::from(idx as u16) * 0.45 + f64::from(y)).sin();
                    cell.set_symbol(if wave > 0.8 { "•" } else { full });
                    cell.fg = AMBER;
                }
            } else {
                for cell in &mut cells[..left_i] {
                    cell.set_symbol(full);
                    cell.fg = AMBER;
                }
            }
        }
        for cell in &mut cells[left_i..] {
            cell.set_symbol(bare);
            cell.fg = FAINT;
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

fn waste_tip(view: &View) -> String {
    let mut says = Vec::new();
    for dish in view.all.iter().filter(|dish| dish.state == State::Cook && dish.waste() >= 1.0) {
        says.push(format!("{} {:.0}%", dish.name(), dish.waste().round()));
    }
    several(&says)
}

fn total_tip(view: &View, tool: Tool) -> String {
    let colab = tool == Tool::Colab;
    let mut each = Vec::new();
    for dish in view.all.iter().filter(|dish| dish.account.tool == tool && dish.account.signed_in) {
        let units = dish.account.units.as_ref().map(|units| units.left);
        if let Some(mine) = dish.plate.as_ref().map(|plate| plate.left).or(units) {
            each.push(format!("{} {mine:.0}{}", dish.account.name, if colab { "" } else { "%" }));
        }
    }
    several(&each)
}

fn soon_buf<'a>(view: &View, tool: Tool, buf: &'a mut [u8]) -> Option<(&'a str, &'static str)> {
    let (news, now) = (&view.status.news, view.status.at);
    if let Some(at) =
        news.resets.iter().filter(|reset| reset.tool == tool && reset.at > now).map(|reset| reset.at).min()
    {
        let mut writer = StackBuf::new(buf);
        writer.push_bytes(b"resets in ");
        writer.push_span(minutes(now, at));
        return Some((writer.finish(), "https://codex-resets.com"));
    }
    let odds = news.odds.iter().find(|odds| odds.tool == tool)?;
    Some((stack_fmt(buf, format_args!("{:.0}% resets today", odds.day * 100.0)), "https://codex.lunarwerx.com"))
}

fn radar_columns(inner_area: Rect, stops_len: usize, narrow: u16) -> [Rect; 5] {
    let first = narrow.max(15);
    let last = if stops_len == 5 { narrow } else { 0 };
    let fixed = first + last;
    let total = inner_area.width;
    let (w0, w1, w2, w3, w4) = if total >= fixed {
        let rem = total - fixed;
        let q = rem / 3;
        let r = rem % 3;
        (first, q + u16::from(r == 2), q + u16::from(r == 1), q + u16::from(r == 2), last)
    } else if stops_len == 5 {
        let w4 = last.min(total);
        let w0 = first.min(total.saturating_sub(w4));
        (w0, 0, 0, 0, w4)
    } else {
        (first.min(total), 0, 0, 0, 0)
    };
    let y = inner_area.y;
    let h = inner_area.height;
    let x0 = inner_area.x;
    let x1 = x0 + w0;
    let x2 = x1 + w1;
    let x3 = x2 + w2;
    let x4 = x3 + w3;
    [
        Rect::new(x0, y, w0, h),
        Rect::new(x1, y, w1, h),
        Rect::new(x2, y, w2, h),
        Rect::new(x3, y, w3, h),
        if stops_len == 5 { Rect::new(x4, y, w4, h) } else { Rect::default() },
    ]
}

fn radar(pen: &mut Pen<Hit>, area: Rect, view: &View) {
    let (tools, tools_len) = tool_stops(view);
    let mut stops = [None; 5];
    let stops_len = 1 + tools_len;
    for (idx, tool) in tools[..tools_len].iter().enumerate() {
        stops[idx + 1] = Some(*tool);
    }
    let stops = &stops[..stops_len];
    let narrow = if area.width >= 100 { 17 } else { 13 };
    let inner_area = Rect { x: area.x + 1, width: area.width.saturating_sub(1), ..area };
    let columns = radar_columns(inner_area, stops_len, narrow);
    let mut counts = [0usize; 5];
    let mut totals = [0.0f64; 5];
    let mut has_total = [false; 5];
    let (mut has_plate, mut waste_total, mut waste_hot, mut colab_on) = (false, 0.0f64, false, 0usize);
    let mut cached_marks = [(0i64, Color::Reset); 32];
    let mut cached_tool = [0u8; 32];
    let mut everyone_hurry_mask = 0u32;
    let mut cached_len = 0usize;
    let use_stack = view.all.len() <= cached_marks.len();
    for dish in &view.all {
        let tool = dish.account.tool;
        if tool == Tool::Colab
            && let Some(units) = dish.account.units.as_ref()
        {
            colab_on += units.on;
        }
        if within(None, tool) {
            has_plate |= dish.plate.is_some();
            waste_hot |= dish.hurry;
        }
        if dish.state == State::Cook {
            let lost = dish.waste();
            if lost >= 1.0 {
                waste_total += lost.round();
            }
        }
        let mine = if dish.account.signed_in {
            dish.plate.as_ref().map(|plate| plate.left).or_else(|| dish.account.units.as_ref().map(|units| units.left))
        } else {
            None
        };
        if tool == Tool::Colab {
            if stops_len == 5 {
                counts[4] += 1;
                if let Some(left) = mine {
                    totals[4] += left;
                    has_total[4] = true;
                }
            }
        } else {
            let tool_idx = match tool {
                Tool::Claude => 1,
                Tool::Codex => 2,
                Tool::Agy => 3,
                Tool::Colab => 4,
            };
            counts[0] += 1;
            counts[tool_idx] += 1;
            if let Some(left) = mine {
                totals[tool_idx] += left;
                has_total[tool_idx] = true;
            }
        }
        if use_stack
            && dish.account.signed_in
            && let Some(mark) = ahead_mark(dish, None)
        {
            cached_marks[cached_len] = mark;
            cached_tool[cached_len] = tool as u8;
            if let Some(plate) = &dish.plate
                && plate.hurry
                && plate.deadline == Deadline::Everyone
            {
                everyone_hurry_mask |= 1u32 << cached_len;
            }
            cached_len += 1;
        }
    }
    let mut stack_marks = [(0i64, Color::Reset); 32];
    let mut spill_marks = Vec::new();
    let mut num_buf = [0u8; 32];
    let mut on_buf = [0u8; 24];
    let mut sum_buf = [0u8; 32];
    let mut soon_bytes = [0u8; 40];
    for (idx, &stop) in stops.iter().enumerate() {
        let column = columns[idx];
        let count = counts[idx];
        let marks: &mut [(i64, Color)] = if use_stack {
            let mut mlen = 0usize;
            for i in 0..cached_len {
                let matches = match stop {
                    None => cached_tool[i] != Tool::Colab as u8,
                    Some(tool) => cached_tool[i] == tool as u8,
                };
                if matches {
                    let (at, mut color) = cached_marks[i];
                    if stop.is_some() && (everyone_hurry_mask & (1u32 << i)) != 0 {
                        color = STEEL;
                    }
                    stack_marks[mlen] = (at, color);
                    mlen += 1;
                }
            }
            &mut stack_marks[..mlen]
        } else {
            spill_marks.clear();
            for dish in view.all.iter().filter(|dish| dish.account.signed_in && within(stop, dish.account.tool)) {
                if let Some(mark) = ahead_mark(dish, stop) {
                    spill_marks.push(mark);
                }
            }
            &mut spill_marks
        };
        sort_marks(marks);
        let colab = stop == Some(Tool::Colab);
        let on = (view.filter == stop).then_some((GROUND, if colab { AMBER } else { BONE }));
        pen.hits.push((Rect { width: column.width.saturating_sub(1), ..column }, Hit::Filter(stop)));
        let end = pen.tab(column.x, column.y, stop.map_or("all", Tool::title), on, Hit::Filter(stop));
        pen.put(end + u16::from(on.is_some()), column.y, stack_usize(&mut num_buf, count), ASH);
        let line = Rect { x: column.x + 1, y: column.y + 2, width: column.width.saturating_sub(3), height: 1 };
        pen.fuse(line, marks);
        let cell = WEEK / i64::from(line.width.saturating_sub(1).max(1));
        pen.tip(line, |at| week(view, stop, i64::from(at) * cell - cell / 2, i64::from(at) * cell + cell - cell / 2));
        let Some(tool) = stop else {
            if has_plate {
                let (x, y) = (column.x + 1, column.y + 1);
                let text = stack_fmt(&mut sum_buf, format_args!("{waste_total:.0}% to waste"));
                let end = pen.put(x, y, text, if waste_hot { CRIMSON } else { ASH });
                pen.tip(Rect::new(x, y, end - x, 1), |_| waste_tip(view));
            }
            continue;
        };
        let (y, room) = (column.y + 1, column.width.saturating_sub(2));
        let on = if colab { colab_on } else { 0 };
        let sum = if !has_total[idx] {
            ""
        } else if colab {
            stack_fmt(&mut sum_buf, format_args!("{:.0} units", totals[idx]))
        } else {
            stack_fmt(&mut sum_buf, format_args!("{:.0}% left", totals[idx]))
        };
        let running = (colab && on > 0).then(|| stack_fmt(&mut on_buf, format_args!("{on} on")));
        let both = running.is_some_and(|text| sum.len() + text.len() < room.into());
        let sum = if running.is_some() && !both { "" } else { sum };
        let mut end = pen.fit_put(column.x + 1, y, sum, room.into(), ASH);
        pen.tip(Rect::new(column.x + 1, y, end - column.x - 1, 1), |_| total_tip(view, tool));
        if let Some(text) = running {
            pen.put(end + u16::from(both), y, text, AMBER);
        } else if let Some((text, site)) = soon_buf(view, tool, &mut soon_bytes)
            && end + 2 + text.len() as u16 <= column.x + 1 + room
        {
            let start = end + 2;
            end = pen.put(start, y, text, STEEL);
            let says = Rect::new(start, y, end - start, 1);
            pen.hits.push((says, Hit::Open(site)));
            pen.tip(says, |_| format!("from {}, click to open", &site[8..]));
        }
    }
}

fn head(pen: &mut Pen<Hit>, area: Rect, orders: &[Option<OrderRef<'_>>], mail: Option<usize>) {
    let x = area.x + 2;
    pen.bold(x, area.y, "INBOX", LIGHT);
    let wide = orders
        .iter()
        .flatten()
        .map(|order| match order.action {
            OrderAction::None => 0,
            OrderAction::Open(acc) => 5 + acc.tool.name().len() + 1 + pen::wide(&acc.name),
            OrderAction::Renew(acc) => 6 + acc.tool.name().len() + 1 + pen::wide(&acc.name),
        })
        .max()
        .unwrap_or(0) as u16;
    let mut key_buf = [0u8; 16];
    let mut hot_buf = [0u8; 24];
    let mut why_buf = [0u8; 64];
    for ((at, order), y) in orders.iter().flatten().enumerate().zip(area.y + 1..area.bottom()) {
        let mut start = x;
        match order.action {
            OrderAction::None => {}
            OrderAction::Open(acc) | OrderAction::Renew(acc) => {
                if mail == Some(at) {
                    pen.mark(Rect::new(area.x, y, area.width, 1));
                }
                let key = stack_key(&mut key_buf, at + 1, pen.font == Font::Rich);
                let back = if order.color == BONE { RAISED } else { order.color };
                let look = Style::new().add_modifier(Modifier::BOLD);
                pen.style(
                    x,
                    y,
                    key,
                    if pen.font == Font::Rich { look.fg(LIGHT).bg(back) } else { look.fg(order.color) },
                );
                let verb = if matches!(order.action, OrderAction::Renew(_)) { "renew " } else { "open " };
                let mid = pen.bold(x + 4, y, verb, LIGHT);
                let mid = pen.bold(mid, y, acc.tool.name(), LIGHT);
                let mid = pen.bold(mid, y, " ", LIGHT);
                pen.bold(mid, y, &acc.name, LIGHT);
                pen.hits.push((Rect::new(area.x, y, area.width, 1), Hit::Order(at)));
                start = x + 4 + wide + 2;
            }
        }
        let hot = match order.hot {
            OrderHot::None => "",
            OrderHot::Burn(lost) => stack_fmt(&mut hot_buf, format_args!("burn {lost:.0}%")),
            OrderHot::BankedReset => "use its banked reset",
            OrderHot::SignInAgain => "sign in again",
            OrderHot::SignIn => "sign in",
        };
        if !hot.is_empty() {
            start = pen.bold(start, y, hot, order.color) + 1;
        }
        let ink = if hot.is_empty() { order.color } else { STONE };
        let room = area.right().saturating_sub(start) as usize;
        match order.why {
            OrderWhy::Idle(dish) => {
                fit_parts(
                    pen,
                    start,
                    y,
                    room,
                    ink,
                    &[
                        dish.account.tool.name(),
                        " ",
                        &dish.account.name,
                        ": a machine is on and does nothing; Delete stops it",
                    ],
                );
            }
            OrderWhy::Machines { count, rate } => {
                let text =
                    stack_fmt(&mut why_buf, format_args!("{count} machines on, {rate:.1} units an hour together"));
                pen.fit_put(start, y, text, room, ink);
            }
            OrderWhy::Doing { name, file, dish } => {
                fit_parts(
                    pen,
                    start,
                    y,
                    room,
                    ink,
                    &[name, " runs ", file, " on ", dish.account.tool.name(), " ", &dish.account.name],
                );
            }
            OrderWhy::DishWhy(dish) => {
                fit_parts(
                    pen,
                    start,
                    y,
                    room,
                    ink,
                    &[dish.account.tool.name(), " ", &dish.account.name, ": ", &dish.why],
                );
            }
            OrderWhy::Picked(picked, gpu) => {
                let art = if gpu.starts_with(['A', 'L', 'H']) { "an " } else { "a " };
                fit_parts(pen, start, y, room, ink, &["your agents use ", picked, " on ", art, gpu]);
            }
            OrderWhy::BeforeReset(mins) => {
                let mut w = StackBuf::new(&mut why_buf);
                w.push_bytes(b"before the reset in ");
                w.push_span(mins);
                pen.fit_put(start, y, w.finish(), room, ink);
            }
            OrderWhy::BankedDeadline(mins) => {
                let mut w = StackBuf::new(&mut why_buf);
                w.push_bytes(b"then use its banked reset, within ");
                w.push_span(mins);
                pen.fit_put(start, y, w.finish(), room, ink);
            }
            OrderWhy::Within(None) => {
                pen.fit_put(start, y, "any time", room, ink);
            }
            OrderWhy::Within(Some(mins)) => {
                let mut w = StackBuf::new(&mut why_buf);
                w.push_bytes(b"within ");
                w.push_span(mins);
                pen.fit_put(start, y, w.finish(), room, ink);
            }
            OrderWhy::ExpiresIn(left) => {
                let mut w = StackBuf::new(&mut why_buf);
                w.push_bytes(b"its login expires in ");
                w.push_brief(left);
                pen.fit_put(start, y, w.finish(), room, ink);
            }
            OrderWhy::NoHurry(any_soon_waste) => {
                let text = if any_soon_waste {
                    "no hurry, little goes to waste soon"
                } else {
                    "no hurry, nothing goes to waste soon"
                };
                pen.fit_put(start, y, text, room, ink);
            }
            OrderWhy::FirstBack(dish, mins) => {
                let mut w = StackBuf::new(&mut why_buf);
                w.push_bytes(b" is first, back in ");
                w.push_span(mins);
                fit_parts(pen, start, y, room, ink, &[dish.account.tool.name(), " ", &dish.account.name, w.finish()]);
            }
            OrderWhy::Reading => {
                pen.fit_put(start, y, "asking every account for its quota", room, ink);
            }
            OrderWhy::Empty => {}
            OrderWhy::Install => {
                pen.fit_put(start, y, "install and sign in to Claude Code, Codex or Antigravity", room, ink);
            }
        }
    }
}

fn legend(pen: &mut Pen<Hit>, area: Rect, columns: &Columns, view: &View, shown: Option<&Dish>, pitch: u16) {
    let y = area.y;
    pen.put(columns.name, y, "account", ASH);
    let lab = view.filter == Some(Tool::Colab);
    let [left, right, until, bank] =
        if lab { ["left", "units", "lasts", "rate"] } else { ["used", "wasted", "until", "bank"] };
    pen.put(columns.bar.x, y, left, ASH);
    let middle = "at this pace";
    let time = shown.and_then(|dish| dish.plate.as_ref()).map(|plate| plate.time);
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

fn list(pen: &mut Pen<Hit>, area: Rect, columns: &Columns, view: &View, mail: Option<usize>, pitch: u16) {
    if view.rows.is_empty() {
        pen.dots(Rect { y: area.y, height: 1, ..columns.bar }, None, false);
    }
    let in_list = mail.is_none();
    let first = (view.cursor + 1).saturating_sub(area.height.div_ceil(pitch).into());
    let tops = (area.y..(area.bottom() + 1).saturating_sub(pitch)).step_by(pitch.into());
    let y = area.y + view.rows.len().saturating_sub(first) as u16 * pitch;
    if y < area.bottom() && view.query.is_empty() {
        new(pen, Rect { y, height: 1, ..area }, columns, view);
    }
    let mut max_units = None;
    let mut num_buf = [0u8; 32];
    let mut span_buf = [0u8; 24];
    let mut email_buf = [0u8; 40];
    let mut local_buf = [0u8; 16];
    let mut kinds_buf = String::new();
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
            pen.fit_bold(columns.name + 7, y, &dish.account.name, columns.long, ink);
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
        if !note.is_empty() {
            pen.put(columns.note, y, note, if picked { AMBER } else { STONE });
        }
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
                let most = *max_units.get_or_insert_with(|| {
                    view.labs()
                        .filter_map(|dish| dish.account.units.as_ref())
                        .map(|units| units.left)
                        .fold(0.0, f64::max)
                });
                pen.tank(Rect { width: bar.width.saturating_sub(1), ..bar }, units, most);
            }
            _ => pen.dots(bar, plate, dish.account.reading),
        }
        let over = pen.over.is_some_and(|spot| row.contains(spot.into()));
        if (chosen || over) && pitch > 1 && y + 1 < area.bottom() {
            let plan_s = plan_ref(view, &dish.account);
            let email_s = dish.account.email.as_deref().map(|email| stack_masked(&mut email_buf, email, hide));
            let room = columns.long + 8;
            match (plan_s, email_s) {
                (Some(p), Some(e)) => {
                    if p.chars().count() + 1 + e.chars().count() > room {
                        pen.fit_put(columns.name + 7, y + 1, e, room, ASH);
                    } else {
                        fit_parts(pen, columns.name + 7, y + 1, room, ASH, &[p, " ", e]);
                    }
                }
                (Some(p), None) => {
                    pen.fit_put(columns.name + 7, y + 1, p, room, ASH);
                }
                (None, Some(e)) => {
                    pen.fit_put(columns.name + 7, y + 1, e, room, ASH);
                }
                (None, None) => {}
            }
            if let Some(trouble) = &dish.account.trouble {
                pen.fit_put(bar.x, y + 1, trouble, bar.width.into(), CRIMSON);
            } else {
                let when = plate
                    .map(|plate| stack_local(&mut local_buf, view.status.at + SignedDuration::from_mins(plate.minutes)))
                    .unwrap_or("");
                pen.put(columns.reset, y + 1, when, ASH);
                if let Some(plate) = plate {
                    pen.now(Rect { y: y + 1, ..bar }, plate.time);
                }
            }
        }
        if let Some(units) = units {
            let lasts = if let Some(at) = units.lasts() {
                stack_span(&mut span_buf, at)
            } else if let Some((rate, _)) = view.rate(&view.gpu).filter(|(rate, _)| *rate > 0.0 && units.left >= 1.0) {
                match units.left / rate {
                    hours if hours < 48.0 => stack_fmt(&mut span_buf, format_args!("~{hours:.0}h")),
                    hours => stack_fmt(&mut span_buf, format_args!("~{:.0}d", hours / 24.0)),
                }
            } else {
                ""
            };
            pen.right(
                columns.waste,
                y,
                stack_fmt(&mut num_buf, format_args!("{:.0}", units.left)),
                if chosen { LIGHT } else { STONE },
            );
            pen.put(columns.reset, y, lasts, if dish.state == State::On { ink } else { STONE });
            if units.rate > 0.0 {
                pen.put(columns.bank, y, stack_fmt(&mut num_buf, format_args!("{:.1}", units.rate)), AMBER);
            }
            pen.tip(place(columns.reset, 8), |_| match units.lasts() {
                Some(at) => {
                    format!("empty {}", date(view.status.at + SignedDuration::from_mins(at), "%a %-d %b %H:%M"))
                }
                None => format!("with one {} on all the time", view.gpu),
            });
            pen.tip(place(columns.bank, 5), |_| if units.rate > 0.0 { "units an hour".into() } else { String::new() });
            if dish.state == State::On && !units.machines.is_empty() {
                let kinds_str = if units.machines.len() == 1 {
                    units.machines[0].kind.as_str()
                } else {
                    kinds_buf.clear();
                    units.push_kinds(&mut kinds_buf);
                    kinds_buf.as_str()
                };
                pen.fit_bold(columns.state + 2, y, kinds_str, 8, AMBER);
            } else {
                pen.bold(
                    columns.state + 2,
                    y,
                    dish.state.text(),
                    [AMBER, LIGHT, CRIMSON][(dish.state as usize).min(2)],
                );
            }
            continue;
        }
        if let Some(waste) = plate.filter(|_| live).and_then(|plate| plate.waste).filter(|waste| *waste >= 1.0) {
            pen.right(
                columns.waste,
                y,
                stack_fmt(&mut num_buf, format_args!("{waste:.0}%")),
                if dish.hurry { CRIMSON } else { STONE },
            );
        }
        if let Some(plate) = plate {
            pen.put(columns.reset, y, stack_span(&mut span_buf, plate.minutes), if live { ink } else { STONE });
        }
        if let Some(bank) = dish.bank {
            pen.put(
                columns.bank,
                y,
                stack_plus_i64(&mut num_buf, bank.count as i64),
                if bank.now { STEEL } else { STONE },
            );
        }
        if let Some(plate) = plate.filter(|_| plain) {
            pen.tip(place(columns.reset, 8), |_| {
                let ends = date(view.status.at + SignedDuration::from_mins(plate.minutes), "%a %-d %b %H:%M");
                format!("fresh again {ends}")
            });
        }
        if let Some(bank) = dish.bank.filter(|_| !chosen) {
            pen.tip(place(columns.bank, 3), |_| {
                let word = if bank.count == 1 { "reset" } else { "resets" };
                match bank.minutes {
                    Some(at) => format!("{} {word} saved, the first is gone in {}", bank.count, span(at)),
                    None => format!("{} {word} saved", bank.count),
                }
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
    let (stops, stops_len) = tool_stops(view);
    let at = pen.chips(columns.bar.x, row.y, &stops[..stops_len], new.tool);
    if let Some(tool) = new.tool.filter(|_| !new.name.is_empty()) {
        let mut path_buf = [0u8; 64];
        let mut writer = StackBuf::new(&mut path_buf);
        writer.push_bytes(b"~/");
        writer.push_str_slice(tool.folder());
        writer.push_str_slice(&new.name);
        pen.put(at + 2, row.y, writer.finish(), ASH);
    }
}

fn details(
    pen: &mut Pen<Hit>,
    area: Rect,
    columns: &Columns,
    view: &View,
    shown: Option<&Dish>,
    thin: bool,
    need_key: bool,
) -> Option<String> {
    let Some(dish) = shown else {
        area.rows().for_each(|row| pen.blank(columns, row.y, view.filter == Some(Tool::Colab)));
        return None;
    };
    let (account, now) = (&dish.account, view.status.at);
    let mut verdict_buf = [0u8; 32];
    let (title, text, color) = heading_ref(dish, &mut verdict_buf);
    let end = pen.bold(columns.name, area.y, title, LIGHT);
    let end = pen.fit_bold(end + 2, area.y, text, area.right().saturating_sub(end + 4) as usize, color);
    let lab = title == "USAGE";
    let mut days_stack = [0.0f64; 128];
    let mut days_spill = Vec::new();
    let mut sum_buf = [0u8; 24];
    let bar = Rect { y: area.y, height: 1, width: columns.bar.width.saturating_sub(1), ..columns.bar };
    let (sum_str, q_counts) = if lab {
        let width = usize::from(bar.width);
        let all: &mut [f64] = if width <= days_stack.len() {
            &mut days_stack[..width]
        } else {
            days_spill.resize(width, 0.0);
            &mut days_spill[..width]
        };
        let (known, other, units) = usage_into(view, dish, all, true);
        let sum = stack_quarter_sum(known, other, units, &mut sum_buf);
        (sum, Some((known, other)))
    } else {
        (None, None)
    };
    let end = if sum_str.is_some() { columns.waste } else { end };
    let mut email_buf = [0u8; 40];
    let email_fact = thin
        .then(|| account.email.as_deref().map(|email| stack_masked(&mut email_buf, email, pen.rich('•', '*'))))
        .flatten();
    let plan_fact = thin.then(|| plan_ref(view, account)).flatten();
    let mut login_buf = [0u8; 40];
    let login_fact =
        account.login_until.filter(|_| account.signed_in).map(|at| stack_login(&mut login_buf, minutes(now, at)));
    let mut read_buf = [0u8; 28];
    let read = match minutes(account.read_at, now) {
        _ if account.reading => Some("reading"),
        _ if account.read_at == Timestamp::UNIX_EPOCH => None,
        0 => Some("now"),
        long => Some(stack_ago(&mut read_buf, long)),
    };
    let read_ink = if account.trouble.is_some() { CRIMSON } else { ASH };
    let facts = [(email_fact, ASH), (plan_fact, ASH), (login_fact, ASH), (read, read_ink)];
    let mut at = area.right() - 1 - 7;
    pen.put(at, area.y, "refresh", BONE);
    pen.hits.push((Rect::new(at, area.y, 7, 1), Hit::Key(KeyCode::F(5).into())));
    at -= 2;
    for (fact, ink) in facts.into_iter().rev().filter_map(|(fact, ink)| Some((fact?, ink))) {
        let start = at.saturating_sub(fact.chars().count() as u16);
        if start < end + 3 {
            break;
        }
        pen.put(start, area.y, fact, ink);
        at = start.saturating_sub(3);
    }
    if lab {
        let width = usize::from(bar.width);
        let all: &[f64] = if width <= days_stack.len() { &days_stack[..width] } else { &days_spill[..width] };
        pen.days(bar, all);
        pen.tip(bar, |at| {
            let ago = f64::from(bar.width - 1 - at) * QUARTER as f64 / f64::from(bar.width);
            let day = date(view.status.at - SignedDuration::from_hours((ago * 24.0) as i64), "%-d %b %Y, %a");
            let units = all.get(usize::from(at)).copied().unwrap_or_default();
            if units > 0.0 { format!("{day}, about {units:.1} units") } else { day }
        });
        if let (Some(sum), Some((known, other))) = (sum_str, q_counts) {
            pen.right(columns.waste, area.y, sum, LIGHT);
            pen.tip(Rect::new(bar.right(), area.y, columns.waste - bar.right(), 1), |_| quarter_says(known, other));
        }
    }
    let top = area.y + 1;
    let wide = area.width >= 100;
    let mut key = need_key.then(|| {
        let tool = dish.account.tool.name();
        let name = &dish.account.name;
        let mut key = String::with_capacity(tool.len() + 1 + name.len() + 128);
        key.push_str(tool);
        key.push(' ');
        key.push_str(name);
        key
    });
    let mut drawn = 0u16;
    let mut name_buf = [0u8; 64];
    let (full, bare) = pen.rich(("●", "·"), ("#", "."));
    visit_notes(view, dish, |note: NoteRef<'_>| {
        if let Some(ref mut key) = key {
            key.push('\n');
            match note.name {
                NoteName::Plain(s) => key.push_str(s),
                NoteName::Enter(does) => {
                    key.push_str("Enter  ");
                    key.push_str(does);
                }
                NoteName::PoolFive(name) => {
                    key.push_str(name);
                    key.push_str(" 5 hours");
                }
            }
            match note.text {
                NoteText::Plain(s) => key.push_str(s),
                NoteText::Instead(acc, why) => {
                    key.push_str(acc.tool.name());
                    key.push(' ');
                    key.push_str(&acc.name);
                    key.push_str(", ");
                    key.push_str(why);
                }
            }
        }
        let y = top + drawn;
        if y >= area.bottom() {
            return;
        }
        drawn += 1;
        let end = if note.kind.is_empty() { columns.bar.x } else { columns.note };
        let ghost = note.look == Kind::Ghost;
        let ink = if ghost { FAINT } else { STONE };
        if note.look == Kind::Button {
            let label = match note.name {
                NoteName::Enter(does) => {
                    let mut w = StackBuf::new(&mut name_buf);
                    w.push_bytes(b"Enter  ");
                    w.push_str_slice(does);
                    w.finish()
                }
                NoteName::Plain(s) => s,
                NoteName::PoolFive(name) => {
                    let mut w = StackBuf::new(&mut name_buf);
                    w.push_str_slice(name);
                    w.push_bytes(b" 5 hours");
                    w.finish()
                }
            };
            pen.tab(columns.name, y, label, Some((GROUND, BONE)), Hit::Key(KeyCode::Enter.into()));
        } else {
            let room = end.saturating_sub(columns.name + 1) as usize;
            match note.name {
                NoteName::Plain(s) => {
                    pen.fit_put(columns.name, y, s, room, ink);
                }
                NoteName::Enter(does) => {
                    fit_parts(pen, columns.name, y, room, ink, &["Enter  ", does]);
                }
                NoteName::PoolFive(name) => {
                    fit_parts(pen, columns.name, y, room, ink, &[name, " 5 hours"]);
                }
            }
        }
        pen.fit_put(columns.note, y, note.kind, 7, ink);
        let mut x = columns.bar.x;
        if let Some(bar) = &note.bar {
            let width = columns.bar.width.saturating_sub(bar.open.into());
            let on = share(bar.share, width).max(u16::from(bar.share > 0.0)).min(width);
            let (beat, alive_rich, fg) = (pen.beat, bar.alive && pen.font == Font::Rich && pen.alive, bar.color);
            if let Some(cells) = pen.row_mut(x, y, width.into()) {
                let on_i = usize::from(on).min(cells.len());
                if on_i > 0 {
                    if alive_rich {
                        for (idx, cell) in cells[..on_i].iter_mut().enumerate() {
                            let wave = (beat * 1.6 - f64::from(idx as u16) * 0.45 + f64::from(y)).sin();
                            cell.set_symbol(if wave > 0.8 { "•" } else { full });
                            cell.fg = fg;
                        }
                    } else {
                        for cell in &mut cells[..on_i] {
                            cell.set_symbol(full);
                            cell.fg = fg;
                        }
                    }
                }
                for cell in &mut cells[on_i..] {
                    cell.set_symbol(bare);
                    cell.fg = FAINT;
                }
            }
            x = columns.bar.right() + 2;
        }
        if let Some([units, long, day, says]) = note.cells {
            let ink = if ghost { FAINT } else { BONE };
            pen.right(columns.waste, y, units, ink);
            pen.put(columns.reset, y, long, ink);
            let bad = says == "failed" || says.starts_with("idle");
            if wide || !bad {
                pen.put(columns.bank, y, day, ink);
            }
            if wide || bad || day == "now" {
                pen.fit_put(columns.state + 2, y, says, 8, if bad { CRIMSON } else { STONE });
            }
            return;
        }
        let room = area.right().saturating_sub(x) as usize;
        let text_ink = if ghost { FAINT } else { BONE };
        match note.text {
            NoteText::Plain(s) => {
                pen.fit_put(x, y, s, room, text_ink);
            }
            NoteText::Instead(acc, why) => {
                fit_parts(pen, x, y, room, text_ink, &[acc.tool.name(), " ", &acc.name, ", ", why]);
            }
        }
    });
    for y in (top + drawn)..area.bottom() {
        pen.blank(columns, y, lab);
    }
    key
}

fn search(pen: &mut Pen<Hit>, area: Rect, query: &str) {
    let at = pen.put(area.x, area.y, "search ", STONE);
    let at = pen.bold(at, area.y, tail(query, area.width.saturating_sub(8).into()), LIGHT);
    pen.put(at, area.y, "_", CRIMSON);
}

fn foot(pen: &mut Pen<Hit>, area: Rect, view: &View, shown: Option<&Dish>, mail: Option<usize>) {
    let y = area.y;
    let lab = view.filter == Some(Tool::Colab);
    let wide = area.width >= pen.rich(90, 100);
    let modes = area.right().saturating_sub(if lab && wide { 34 } else { 22 });
    let mut at = area.x + 2;
    if let Some(said) = &view.said {
        let end = pen.fit_bold(at, y, said, area.width.saturating_sub(4) as usize, LIGHT);
        if end + 2 > modes {
            return;
        }
    } else if view.query.is_empty() {
        let (up, left) = pen.rich(("↑↓", "←→"), ("up/down", "left/right"));
        let enter = match shown {
            _ if mail.is_some() => "open",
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

fn page(pen: &mut Pen<Hit>, area: Rect, view: &View, need_key: bool) -> Option<String> {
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
            let ink = if chosen { LIGHT } else { STONE };
            let start = area.x + 10;
            if let Some(typed) = view.name.as_ref().filter(|_| chosen) {
                let at = pen.put(start, y, dish.account.tool.name(), ink);
                let at = pen.put(at, y, " ", ink);
                let at = pen.put(at, y, typed, ink);
                pen.put(at, y, "_", ink);
            } else {
                let at = pen.put(start, y, dish.account.tool.name(), ink);
                let at = pen.put(at, y, " ", ink);
                let at = pen.put(at, y, &dish.account.name, ink);
                let at = pen.put(at, y, "  ", ink);
                pen.put(at, y, &dish.why, ink);
            }
        }
        let y = columns.y + (view.rows.len() as u16).min(columns.height.saturating_sub(1));
        if view.on_new() && !columns.is_empty() {
            let line = Rect::new(area.x, y, area.width, 1);
            pen.clear(line, GROUND);
            pen.hits.push((line, Hit::New));
            if let Some(new) = &view.new {
                let at = pen.put(area.x + 2, y, "+ ", LIGHT);
                let at = pen.put(at, y, new.tool.map_or("left/right: tool", Tool::name), LIGHT);
                let at = pen.put(at, y, " ", LIGHT);
                let at = pen.put(at, y, &new.name, LIGHT);
                pen.put(at, y, "_", LIGHT);
            } else {
                pen.put(area.x + 2, y, "+ new account", LIGHT);
            }
        }
        let last = Rect { y: area.bottom().saturating_sub(1), height: 1, ..area };
        if let Some(said) = view.said.as_ref().filter(|_| !columns.is_empty()) {
            pen.fit_bold(last.x, last.y, said, last.width.into(), LIGHT);
        } else if !view.query.is_empty() && !columns.is_empty() {
            search(pen, last, &view.query);
        }
        return None;
    }
    let (mut coders, mut labs) = (0usize, 0usize);
    for dish in &view.all {
        if dish.account.tool == Tool::Colab {
            labs += 1;
        } else {
            coders += 1;
        }
    }
    let rows = coders.max(labs) as u16 + 1;
    let pitch = pitch(area, rows);
    let card = card(area, rows);
    let gap = u16::from(card > 0);
    let room = tall(rows, pitch).min(area.height.saturating_sub(9 + 5 * gap + card));
    let fixed_v = 9 + 5 * gap + room + card;
    let (top, tabs, line, body, zone, keys) = if area.height >= fixed_v {
        let mid_gap = area.height - fixed_v;
        let top_y = area.y + 1;
        let tabs_y = top_y + 3 + gap;
        let line_y = tabs_y + 3 + gap;
        let body_y = line_y + 1;
        let zone_y = body_y + room + gap + mid_gap;
        let keys_y = zone_y + card + gap;
        (
            Rect::new(area.x, top_y, area.width, 3),
            Rect::new(area.x, tabs_y, area.width, 3),
            Rect::new(area.x, line_y, area.width, 1),
            Rect::new(area.x, body_y, area.width, room),
            Rect::new(area.x, zone_y, area.width, card),
            Rect::new(area.x, keys_y, area.width, 1),
        )
    } else {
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
        (top, tabs, line, body, zone, keys)
    };
    let edge = if area.width >= 100 { 3 } else { 2 };
    let inner = |zone: Rect| Rect { x: area.x + edge, width: area.width - 2 * edge, ..zone };
    let (orders_len, all_orders) = orders_ref(view);
    let orders_slice = &all_orders[..orders_len];
    let mail = view
        .inbox
        .filter(|&at| view.sees && orders_slice.get(at).and_then(Option::as_ref).and_then(OrderRef::open).is_some());
    let shown = match mail {
        None => view.chosen(),
        Some(at) => orders_slice
            .get(at)
            .and_then(|order| order.as_ref())
            .and_then(OrderRef::open)
            .and_then(|account| view.all.iter().find(|dish| dish.account.same(account))),
    };
    let columns = Columns::of(inner(line), view);
    head(pen, inner(top), orders_slice, mail);
    radar(pen, inner(tabs), view);
    legend(pen, inner(line), &columns, view, shown, pitch);
    list(pen, inner(body), &columns, view, mail, pitch);
    let key = if card > 0 {
        pen.hits.push((inner(zone), Hit::Card));
        details(pen, inner(zone), &columns, view, shown, pitch == 1, need_key)
    } else {
        None
    };
    foot(pen, inner(keys), view, shown, mail);
    key
}

fn draw_with_key(buf: &mut Buffer, view: &View, need_key: bool) -> (Hits, Option<String>) {
    let area = buf.area;
    let mut pen = Pen::new(buf, view.font, view.playing.as_secs_f64(), view.alive, &view.over);
    let key = page(&mut pen, area, view, need_key);
    (pen.end(), key)
}

pub fn draw(buf: &mut Buffer, view: &View) -> Hits {
    draw_with_key(buf, view, false).0
}

pub fn alive(buf: &mut Buffer, view: &View, morph: &mut Morph) -> Hits {
    let (hits, key) = draw_with_key(buf, view, true);
    if let Some((area, _)) = hits.iter().find(|(_, hit)| *hit == Hit::Card) {
        morph.paint(buf, *area, key.unwrap_or_default());
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::{pen::fit, *};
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
                page(&mut pen, area, &view, false);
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
    fn radar_columns_match_layout_horizontal() {
        for x in [0u16, 1, 3, 4] {
            for narrow in [13u16, 17] {
                for width in 0u16..=400 {
                    let area = Rect::new(x, 4, width, 3);
                    let got5 = radar_columns(area, 5, narrow);
                    let exp5: [Rect; 5] = Layout::horizontal([
                        Constraint::Length(narrow.max(15)),
                        Constraint::Fill(1),
                        Constraint::Fill(1),
                        Constraint::Fill(1),
                        Constraint::Length(narrow),
                    ])
                    .areas(area);
                    assert_eq!(got5, exp5, "5 cols x={x} narrow={narrow} width={width}");
                    let got4 = radar_columns(area, 4, narrow);
                    let [a, b, c, d] = Layout::horizontal([
                        Constraint::Length(narrow.max(15)),
                        Constraint::Fill(1),
                        Constraint::Fill(1),
                        Constraint::Fill(1),
                    ])
                    .areas(area);
                    assert_eq!(got4, [a, b, c, d, Rect::default()], "4 cols x={x} narrow={narrow} width={width}");
                }
            }
        }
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
