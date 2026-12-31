use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
};

use jiff::Timestamp;

use crate::{
    burn::{Dish, rank},
    news,
    quota::{Account, News, Status, Tool},
    runs::{self, Run},
    shell::Shell,
    store::Picks,
    tools::{Home, homes},
};

#[derive(Debug)]
pub enum Found {
    Account(Box<Account>),
    News(News),
    Runs(Vec<Run>),
}

#[derive(Debug, Clone, Default)]
struct Queue(Arc<Mutex<VecDeque<Home>>>);

impl Queue {
    fn homes(&self) -> MutexGuard<'_, VecDeque<Home>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> Option<Home> {
        self.homes().pop_front()
    }

    fn near(&self, rows: &[Dish], cursor: usize) {
        let away = |home: &Home| {
            rows.iter().position(|dish| home.is(&dish.account)).map_or(usize::MAX, |at| at.abs_diff(cursor))
        };
        self.homes().make_contiguous().sort_by_key(away);
    }
}

pub struct Reader {
    shell: Shell,
    found: Receiver<Found>,
    queue: Queue,
    left: usize,
    began: Timestamp,
    picks: Picks,
    at_work: Vec<JoinHandle<()>>,
}

const FRESH: i64 = 5 * 60;
const HANDS: usize = 8;

fn stale(account: &Account, now: Timestamp) -> bool {
    let age = now.as_second() - account.read_at.as_second();
    !(0..FRESH).contains(&age) || account.trouble.is_some() || !account.signed_in
}

impl Reader {
    pub fn start(before: Option<Status>, picks: &Picks) -> (Self, Status) {
        let (shell, now) = (Shell::default(), Timestamp::now());
        let (send, found) = mpsc::channel();
        let before = before.unwrap_or(Status {
            version: 1,
            at: now,
            news: News::default(),
            runs: Vec::new(),
            accounts: Vec::new(),
        });
        let homes = homes(&picks.names);
        let known = |home: &Home| {
            let mut account = Account::blank(home.tool, home.name.clone(), home.path.clone());
            if let Some(old) = before.accounts.iter().find(|old| old.same(&account)) {
                account = Account { home: account.home, ..old.clone() };
            }
            account.last =
                picks.last.as_ref().is_some_and(|(tool, name)| *tool == account.tool && *name == account.name);
            account.hidden = picks.hidden.contains(&home.title());
            account.signed_in &= !(account.hidden && account.read_at == Timestamp::UNIX_EPOCH);
            account.reading = stale(&account, now);
            account
        };
        let status = Status { at: now, accounts: homes.iter().map(known).collect(), ..before };
        let rows = rank(&status);
        let labs: Vec<Home> = homes.iter().filter(|home| home.tool == Tool::Colab).cloned().collect();
        let mut waiting: Vec<Home> = homes
            .into_iter()
            .filter_map(|mut home| {
                let account = status.accounts.iter().find(|account| account.reading && home.is(account))?;
                home.remember(account);
                Some(home)
            })
            .collect();
        waiting.sort_by_key(|home| rows.iter().position(|dish| home.is(&dish.account)).unwrap_or(usize::MAX));
        let left = waiting.len();
        let queue = Queue(Arc::new(Mutex::new(waiting.into())));
        let mut at_work: Vec<JoinHandle<()>> = (0..left.min(HANDS))
            .map(|_| {
                let (send, shell, queue) = (send.clone(), shell.clone(), queue.clone());
                thread::spawn(move || {
                    while let Some(home) = queue.next() {
                        let _ = send.send(Found::Account(Box::new(home.read(&shell))));
                    }
                })
            })
            .collect();
        let told = status.news.read_at.map_or(FRESH, |at| now.as_second() - at.as_second());
        let news = !(0..FRESH).contains(&told) || status.news.offline;
        if news {
            let (send, shell) = (send.clone(), shell.clone());
            at_work.push(thread::spawn(move || {
                let _ = send.send(Found::News(news::read(&shell)));
            }));
        }
        let runs = !labs.is_empty();
        if runs {
            at_work.push(thread::spawn(move || {
                let _ = send.send(Found::Runs(runs::read(&labs)));
            }));
        }
        let left = left + usize::from(news) + usize::from(runs);
        (Self { shell, found, queue, left, began: now, picks: picks.clone(), at_work }, status)
    }

    pub fn old(&self) -> bool {
        self.left == 0 && Timestamp::now().as_second() - self.began.as_second() >= FRESH
    }

    pub fn again(&mut self, status: &Status) -> Status {
        let hidden = status.accounts.iter().filter(|account| account.hidden).map(Account::title).collect();
        let (reader, status) = Self::start(Some(status.clone()), &Picks { hidden, ..self.picks.clone() });
        *self = reader;
        status
    }

    pub fn left(&self) -> usize {
        self.left
    }

    pub fn take(&mut self) -> Vec<Found> {
        let found: Vec<Found> = self.found.try_iter().collect();
        self.left = self.left.saturating_sub(found.len());
        found
    }

    pub fn near(&self, rows: &[Dish], cursor: usize) {
        self.queue.near(rows, cursor);
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.queue.homes().clear();
        self.shell.stop();
        for thread in self.at_work.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock;

    fn homes(status: &Status) -> Vec<Home> {
        status.accounts.iter().map(Home::of).collect()
    }

    fn rush() -> Status {
        mock::load("rush", Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"))
    }

    #[test]
    fn the_row_you_are_on_is_asked_next() {
        let status = rush();
        let queue = Queue(Arc::new(Mutex::new(homes(&status).into())));
        let rows = rank(&status);
        queue.near(&rows, 6);
        assert!(queue.next().is_some_and(|home| home.is(&rows[6].account)));
        queue.near(&rows[3..4], 0);
        assert!(queue.next().is_some_and(|home| home.is(&rows[3].account)));
    }
}
