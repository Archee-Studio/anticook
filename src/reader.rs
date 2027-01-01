use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread::{self, JoinHandle},
};

use jiff::Timestamp;

use crate::{
    burn::{Dish, rank},
    doctor, news,
    quota::{Account, News, Status, Tool},
    runs::{self, Run},
    shell::Shell,
    store::{Picks, Store},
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
    ask: Ask,
    oldest: Timestamp,
    picks: Picks,
    store: Option<Store>,
    at_work: Vec<JoinHandle<()>>,
}

const FRESH: i64 = 5 * 60;
const HANDS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Old,
    All,
}

fn old(read_at: Timestamp, now: Timestamp) -> bool {
    !(0..FRESH).contains(&(now.as_second() - read_at.as_second()))
}

fn stale(account: &Account, now: Timestamp) -> bool {
    old(account.read_at, now) || account.trouble.is_some() || !account.signed_in
}

impl Reader {
    pub fn start(before: Option<Status>, picks: &Picks, store: Option<&Store>, ask: Ask) -> (Self, Status) {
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
            if let Some(old) = before.accounts.iter().find(|old| old.same(&account) && old.home == account.home) {
                account = old.clone();
            }
            account.last =
                picks.last.as_ref().is_some_and(|(tool, name)| *tool == account.tool && *name == account.name);
            account.hidden = picks.hidden.contains(&home.title());
            account.reading = (ask == Ask::All || stale(&account, now)) && !account.hidden;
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
        let kept = status.accounts.iter().filter(|account| !account.reading && !account.hidden);
        let oldest = kept.map(|account| account.read_at).min().unwrap_or(now);
        let news = ask == Ask::All || status.news.read_at.is_none_or(|at| old(at, now)) || status.news.offline;
        if news {
            let (send, shell, before) = (send.clone(), shell.clone(), status.news.clone());
            at_work.push(thread::spawn(move || {
                let _ = send.send(Found::News(news::read(&shell, &before)));
            }));
        }
        if let Some(store) = store.cloned() {
            at_work.push(thread::spawn(move || doctor::tend(&store)));
        }
        let runs = !labs.is_empty();
        if runs {
            at_work.push(thread::spawn(move || {
                let _ = send.send(Found::Runs(runs::read(&labs)));
            }));
        }
        let left = left + usize::from(news) + usize::from(runs);
        (Self { shell, found, queue, left, ask, oldest, picks: picks.clone(), store: store.cloned(), at_work }, status)
    }

    pub fn again(&mut self, status: &Status, asks: &mut bool) -> Option<Status> {
        if self.left > 0 && self.ask == Ask::All {
            *asks = false;
        }
        let asked = *asks;
        if self.left > 0 || !(asked || old(self.oldest, Timestamp::now())) {
            return None;
        }
        let ask = if asked { Ask::All } else { Ask::Old };
        let hidden = status.accounts.iter().filter(|account| account.hidden).map(Account::title).collect();
        let (reader, status) =
            Self::start(Some(status.clone()), &Picks { hidden, ..self.picks.clone() }, self.store.as_ref(), ask);
        *self = reader;
        *asks = false;
        Some(status)
    }

    pub fn left(&self) -> usize {
        self.left
    }

    pub fn take(&mut self) -> Vec<Found> {
        let mut found = Vec::new();
        loop {
            match self.found.try_recv() {
                Ok(one) => found.push(one),
                Err(TryRecvError::Empty) => break self.left = self.left.saturating_sub(found.len()),
                Err(TryRecvError::Disconnected) => break self.left = 0,
            }
        }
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

    fn at_work(ask: Ask) -> Reader {
        Reader {
            shell: Shell::default(),
            found: mpsc::channel().1,
            queue: Queue::default(),
            left: 1,
            ask,
            oldest: Timestamp::now(),
            picks: Picks::default(),
            store: None,
            at_work: Vec::new(),
        }
    }

    #[test]
    fn a_second_f5_waits_only_for_what_was_not_asked() {
        let status = mock::load("rush", Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"));
        for (ask, kept) in [(Ask::All, false), (Ask::Old, true)] {
            let mut asks = true;
            assert!(at_work(ask).again(&status, &mut asks).is_none());
            assert_eq!(asks, kept, "{ask:?}");
        }
    }

    #[test]
    fn the_row_you_are_on_is_asked_next() {
        let status = mock::load("rush", Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"));
        let queue = Queue(Arc::new(Mutex::new(status.accounts.iter().map(Home::of).collect())));
        let rows = rank(&status);
        queue.near(&rows, 6);
        assert!(queue.next().is_some_and(|home| home.is(&rows[6].account)));
        queue.near(&rows[3..4], 0);
        assert!(queue.next().is_some_and(|home| home.is(&rows[3].account)));
    }

    #[test]
    fn an_answer_is_good_for_five_minutes() {
        let now = Timestamp::now();
        let read = |ago: i64| {
            let mut account = Account::blank(Tool::Codex, "lab".into(), None);
            account.read_at = now - jiff::SignedDuration::from_secs(ago);
            account
        };
        assert_eq!([0, FRESH - 1, FRESH, -5].map(|ago| stale(&read(ago), now)), [false, false, true, true]);
        assert!(stale(&Account { signed_in: false, ..read(1) }, now));
        assert!(stale(&Account { trouble: Some("no answer in time".into()), ..read(1) }, now));
    }

    #[test]
    fn it_waits_until_the_last_answer_is_in() {
        let (send, found) = mpsc::channel();
        let mut reader = at_work(Ask::Old);
        (reader.found, reader.left) = (found, 3);
        for _ in 0..2 {
            let _ = send.send(Found::News(News::default()));
        }
        assert_eq!((reader.take().len(), reader.left()), (2, 1));
    }

    #[test]
    fn it_does_not_wait_for_a_reader_that_is_gone() {
        let (send, found) = mpsc::channel();
        let mut reader = at_work(Ask::Old);
        (reader.found, reader.left) = (found, 3);
        let _ = send.send(Found::News(News::default()));
        drop(send);
        assert_eq!((reader.take().len(), reader.left()), (1, 0));
    }

    #[cfg(unix)]
    fn kept(home: Option<&str>, ago: i64) -> Status {
        let now = Timestamp::now();
        let read_at = now - jiff::SignedDuration::from_secs(ago);
        let blank = Account::blank(Tool::Codex, "main".into(), home.map(Into::into));
        let accounts = vec![Account { read_at, reading: false, email: Some("chef@example.com".into()), ..blank }];
        let news = News { read_at: Some(now), ..News::default() };
        Status { version: 1, at: now, news, runs: Vec::new(), accounts }
    }

    #[cfg(unix)]
    #[test]
    fn an_answer_kept_from_before_is_asked_again_once_it_is_old() -> std::io::Result<()> {
        let test = "reader::tests::an_answer_kept_from_before_is_asked_again_once_it_is_old";
        if crate::shell::tests::den(test, &[("codex", "")])?.is_none() {
            return Ok(());
        }
        let (mut reader, status) = Reader::start(Some(kept(None, FRESH - 2)), &Picks::default(), None, Ask::Old);
        assert_eq!((reader.left(), reader.again(&status, &mut false).is_some()), (0, false));
        thread::sleep(std::time::Duration::from_millis(2100));
        assert!(reader.again(&status, &mut false).is_some_and(|status| status.accounts[0].reading));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_moved_to_another_folder_does_not_take_its_numbers_along() -> std::io::Result<()> {
        let test = "reader::tests::a_name_that_moved_to_another_folder_does_not_take_its_numbers_along";
        if crate::shell::tests::den(test, &[("codex", "")])?.is_none() {
            return Ok(());
        }
        let seen = |home| {
            let account = Reader::start(Some(kept(home, 1)), &Picks::default(), None, Ask::Old).1.accounts.remove(0);
            (account.email.is_some(), account.reading)
        };
        assert_eq!((seen(None), seen(Some("/gone"))), ((true, false), (false, true)));
        Ok(())
    }
}
