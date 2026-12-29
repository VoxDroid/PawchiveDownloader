//! Telling the window: every change of the add-ons, at most four times a
//! second, and now and then that found tags changed. One thread does both, so
//! whoever reports a change never waits and can hold any lock of its own.

use std::sync::Weak;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use super::{AddonInfo, Addons, Work};

/// The least time between two lists.
const GAP: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct Teller {
    asked: Mutex<Asked>,
    wake: Condvar,
}

#[derive(Default)]
struct Asked {
    changed: bool,
    /// What can be seen of the tags changed: said at once.
    words: bool,
    stop: bool,
}

/// Whether the Library has anything new to read. While pictures are looked
/// at, that is said now and then, and once more at the end of a round.
#[derive(Default)]
struct Words {
    done: u64,
    pending: bool,
    ended: bool,
    at: Option<Instant>,
}

impl Words {
    fn look(&mut self, work: Option<Work>) {
        if let Some(work) = work.filter(|w| w.done != self.done) {
            self.done = work.done;
            self.pending = true;
        }
        self.ended = work.is_none_or(|w| w.done >= w.total);
    }

    fn due(&self, every: Duration) -> bool {
        self.pending && (self.ended || self.at.is_none_or(|at| at.elapsed() >= every))
    }

    /// How long what is new still waits, when something does.
    fn left(&self, every: Duration) -> Option<Duration> {
        let at = self.at.filter(|_| self.pending)?;
        Some(every.saturating_sub(at.elapsed()))
    }

    fn told(&mut self) {
        self.pending = false;
        self.at = Some(Instant::now());
    }
}

impl Teller {
    fn ask(&self, change: impl FnOnce(&mut Asked)) {
        change(&mut self.asked.lock());
        self.wake.notify_all();
    }

    pub fn changed(&self) {
        self.ask(|a| a.changed = true);
    }

    pub fn words(&self) {
        self.ask(|a| a.words = true);
    }

    pub fn stop(&self) {
        self.ask(|a| a.stop = true);
    }

    /// Runs until stopped. `every` is the least time between two words about
    /// the tags of a round that goes on.
    pub fn run(
        &self,
        of: Weak<Addons>,
        on_change: impl Fn(Vec<AddonInfo>),
        on_words: impl Fn(),
        every: Duration,
    ) {
        let mut words = Words::default();
        let mut asked = self.asked.lock();
        while !asked.stop {
            if !asked.changed && !asked.words && !words.due(every) {
                match words.left(every) {
                    Some(left) => drop(self.wake.wait_for(&mut asked, left)),
                    None => self.wake.wait(&mut asked),
                }
                continue;
            }
            let changed = std::mem::take(&mut asked.changed);
            let now = std::mem::take(&mut asked.words);
            drop(asked);
            if let Some(addons) = of.upgrade().filter(|_| changed) {
                on_change(addons.list());
                words.look(addons.work());
            }
            if now || words.due(every) {
                words.told();
                on_words();
            }
            asked = self.asked.lock();
            if changed {
                let until = Instant::now() + GAP;
                while !asked.stop && !self.wake.wait_until(&mut asked, until).timed_out() {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(done: u64, total: u64) -> Option<Work> {
        Some(Work {
            done,
            total,
            failed: 0,
            waiting: None,
        })
    }

    #[test]
    fn tags_are_spoken_of_now_and_then_and_at_the_end_of_a_round() {
        let hour = Duration::from_secs(3600);
        let mut words = Words::default();
        words.look(work(0, 5));
        assert!(
            !words.due(hour) && words.left(hour).is_none(),
            "nothing yet"
        );
        words.look(work(1, 5));
        assert!(words.due(hour), "the first at once");
        words.told();
        words.look(work(2, 5));
        assert!(!words.due(hour), "not so soon again");
        assert!(words.left(hour).unwrap() > hour / 2);
        assert!(words.due(Duration::ZERO), "after the time");
        words.look(work(5, 5));
        assert!(words.due(hour), "the end of a round");
        words.told();
        words.look(work(5, 5));
        assert!(!words.due(hour), "nothing new");
        words.look(work(6, 9));
        words.look(None);
        assert!(words.due(hour), "the work went away");
    }
}
