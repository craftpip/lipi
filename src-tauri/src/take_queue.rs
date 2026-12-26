//! The takes whose words are still being worked out or typed, oldest first.
//!
//! A new take can be recorded while earlier ones are still worked on. Each
//! waits for the ones before it, so the words are typed in the order they were
//! said. The tray and the overlay follow the newest take.

use std::sync::{Condvar, Mutex, MutexGuard};
use tokio::sync::oneshot;

/// Whether Enter is to follow a take's words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EnterAfter {
    #[default]
    No,
    /// Also when nothing was said.
    Always,
    /// Only when there are words.
    Words,
}

struct Working {
    id: u64,
    enter: EnterAfter,
}

struct State {
    last_id: u64,
    /// The take the tray and the overlay show.
    shown: u64,
    working: Vec<Working>,
    /// Ends once the take that stopped last has been worked out.
    last_turn: Option<oneshot::Receiver<()>>,
    /// The takes whose words aren't typed yet, or never will be known to be.
    untyped: Vec<u64>,
}

pub struct TakeQueue {
    state: Mutex<State>,
    typed: Condvar,
}

/// One recorded take's place in the queue.
pub struct Take {
    pub id: u64,
    pub before: Before,
    /// Lets the next take begin when dropped.
    pub done: oneshot::Sender<()>,
    pub typing: TypingTurn,
}

/// The takes before one.
pub struct Before(Option<oneshot::Receiver<()>>);

impl Before {
    /// Waits until they have been worked out.
    pub async fn wait(self) {
        if let Some(turn) = self.0 {
            let _ = turn.await;
        }
    }
}

/// Holds back the typing of later takes until dropped.
pub struct TypingTurn {
    queue: &'static TakeQueue,
    id: u64,
}

impl TypingTurn {
    /// Waits until the words of the takes before this one are typed.
    pub fn wait(&self) {
        let mut state = self.queue.lock();
        while state.untyped.iter().any(|id| *id < self.id) {
            state = self
                .queue
                .typed
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for TypingTurn {
    fn drop(&mut self) {
        self.queue.lock().untyped.retain(|id| *id != self.id);
        self.queue.typed.notify_all();
    }
}

pub static TAKES: TakeQueue = TakeQueue::new();

impl TakeQueue {
    const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                last_id: 0,
                shown: 0,
                working: Vec::new(),
                last_turn: None,
                untyped: Vec::new(),
            }),
            typed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A recording starts: the tray and the overlay are its own. Returns
    /// whether it took them from an earlier take, which then leaves them alone
    /// when it ends.
    pub fn recording_started(&self) -> bool {
        let mut state = self.lock();
        state.last_id += 1;
        state.shown = state.last_id;
        !state.untyped.is_empty()
    }

    /// The recording didn't begin, or was thrown away. The tray and the
    /// overlay go back to the latest take still worked on or being typed;
    /// false if none is.
    pub fn recording_dropped(&self) -> bool {
        let mut state = self.lock();
        let latest = state.untyped.last().copied();
        if let Some(id) = latest {
            state.shown = id;
        }
        latest.is_some()
    }

    /// The recording has ended and joins the queue. `enter`: Enter follows
    /// its words.
    pub fn recording_stopped(&'static self, enter: EnterAfter) -> Take {
        let (done, turn) = oneshot::channel();
        let mut state = self.lock();
        let id = state.last_id;
        state.working.push(Working { id, enter });
        state.untyped.push(id);
        Take {
            id,
            before: Before(state.last_turn.replace(turn)),
            done,
            typing: TypingTurn { queue: self, id },
        }
    }

    /// Whether the tray and the overlay show this take, not a newer one.
    pub fn is_shown(&self, id: u64) -> bool {
        self.lock().shown == id
    }

    /// The take is over. Returns whether the tray and the overlay show it, and
    /// so are its to take down; if not, no later take gives them back to it.
    pub fn ended(&self, id: u64) -> bool {
        let mut state = self.lock();
        state.untyped.retain(|other| *other != id);
        self.typed.notify_all();
        state.shown == id
    }

    /// How many takes are still worked on, not counting those being typed.
    pub fn working(&self) -> usize {
        self.lock().working.len()
    }

    /// Has Enter follow the words of the latest take; false when there is none
    /// it could follow.
    pub fn enter_after_latest(&self) -> bool {
        match self.lock().working.last_mut() {
            Some(take) => {
                take.enter = EnterAfter::Always;
                true
            }
            None => false,
        }
    }

    /// Whether Enter is to follow this take's words; asked once.
    pub fn take_enter(&self, id: u64) -> bool {
        self.lock()
            .working
            .iter_mut()
            .find(|take| take.id == id)
            .is_some_and(|take| std::mem::take(&mut take.enter) != EnterAfter::No)
    }

    /// The take has been worked out. Returns whether an Enter for it wasn't
    /// taken along with its words.
    pub fn worked_out(&self, id: u64) -> bool {
        let mut state = self.lock();
        let enter = state
            .working
            .iter()
            .any(|take| take.id == id && take.enter == EnterAfter::Always);
        state.working.retain(|take| take.id != id);
        enter
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn queue() -> &'static TakeQueue {
        Box::leak(Box::new(TakeQueue::new()))
    }

    fn record(queue: &'static TakeQueue, enter: bool) -> Take {
        let enter = if enter {
            EnterAfter::Always
        } else {
            EnterAfter::No
        };
        queue.recording_started();
        queue.recording_stopped(enter)
    }

    #[test]
    fn takes_are_worked_out_in_the_order_they_were_said() {
        let queue = queue();
        let first = record(queue, false);
        let second = record(queue, false);
        let third = record(queue, false);
        tauri::async_runtime::block_on(async {
            first.before.wait().await;
            let mut waiting = Box::pin(second.before.wait());
            let early = tokio::time::timeout(Duration::from_millis(30), &mut waiting).await;
            assert!(early.is_err(), "the second must wait for the first");
            drop(first.done);
            waiting.await;
            drop(second.done);
            third.before.wait().await;
        });
    }

    /// The second take has nothing to type, which must not let the third type
    /// ahead of the first.
    #[test]
    fn words_are_typed_in_order_past_an_empty_take() {
        let queue = queue();
        let first = record(queue, false);
        let second = record(queue, false);
        let third = record(queue, false);
        drop(second.typing);

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            third.typing.wait();
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        drop(first.typing);
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn only_the_newest_take_is_shown() {
        let queue = queue();
        let first = record(queue, false);
        assert!(queue.is_shown(first.id));
        queue.recording_started();
        assert!(!queue.is_shown(first.id));
        // Thrown away: back to the one still worked on.
        assert!(queue.recording_dropped());
        assert!(queue.is_shown(first.id));
        queue.worked_out(first.id);
        assert!(queue.ended(first.id));
        assert!(!queue.recording_dropped());
    }

    /// A tap on Enter while the words of the take before it are being typed
    /// must leave the overlay to that take, or nothing takes it down.
    #[test]
    fn a_tap_while_words_are_typed_gives_the_overlay_back() {
        let queue = queue();
        let first = record(queue, false);
        queue.worked_out(first.id);
        assert!(queue.recording_started(), "taken from the first");
        assert!(queue.recording_dropped());
        assert!(queue.ended(first.id), "the first takes it down");
    }

    /// The words are typed before the tap is over: the tap takes it down.
    #[test]
    fn a_tap_that_outlasts_the_typing_takes_the_overlay_down() {
        let queue = queue();
        let first = record(queue, false);
        queue.worked_out(first.id);
        assert!(queue.recording_started());
        assert!(!queue.ended(first.id));
        // Its typing turn isn't dropped yet, but it no longer cares.
        assert!(!queue.recording_dropped());
        drop(first.typing);
        assert!(!queue.recording_started(), "nothing left to take it from");
    }

    #[test]
    fn enter_that_needs_words_is_dropped_without_them() {
        let queue: &'static TakeQueue = Box::leak(Box::new(TakeQueue::new()));
        queue.recording_started();
        let silent = queue.recording_stopped(EnterAfter::Words);
        assert!(!queue.worked_out(silent.id));
        queue.recording_started();
        let said = queue.recording_stopped(EnterAfter::Words);
        assert!(queue.take_enter(said.id));
        queue.recording_started();
        let tapped = queue.recording_stopped(EnterAfter::Words);
        assert!(queue.enter_after_latest(), "a tap of its own");
        assert!(queue.worked_out(tapped.id));
    }

    #[test]
    fn enter_follows_its_own_take() {
        let queue = queue();
        assert!(!queue.enter_after_latest(), "nothing to follow");
        let first = record(queue, false);
        let second = record(queue, true);
        assert!(!queue.take_enter(first.id));
        assert!(queue.take_enter(second.id));
        assert!(!queue.take_enter(second.id), "only once");

        assert!(queue.enter_after_latest());
        assert!(!queue.worked_out(first.id));
        assert!(queue.worked_out(second.id), "not taken along with words");
        assert_eq!(queue.working(), 0);
    }
}
