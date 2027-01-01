//! The queue of the engine's thread on Apple platforms: crossbeam's unbounded
//! channel, with another way to wait for a message.
//!
//! crossbeam's own `recv` yields the processor a few times before it parks.
//! On Darwin `sched_yield` lowers the thread below all others that wait for a
//! processor, for up to 10 ms and whatever its priority class, so on a busy
//! machine a message sent then waited several milliseconds for the engine.
//! This one yields as often with `swtch`, which gives way to threads of the
//! same priority but lowers nothing, and then parks.
//! Elsewhere the engine uses crossbeam's channel as it is.

use std::{
    mem::ManuallyDrop,
    sync::{
        Arc, OnceLock,
        atomic::{Ordering, fence},
    },
    thread::Thread,
    time::Instant,
};

use crossbeam_channel::{RecvError, RecvTimeoutError, SendError, TryIter, TryRecvError};

/// How often the thread yields before it parks, as crossbeam does.
const YIELDS: u32 = 4;

unsafe extern "C" {
    /// `<mach/mach_traps.h>`: `sched_yield` without the lowered priority.
    safe fn swtch() -> libc::boolean_t;
}

/// A queue without a limit. One thread at most waits on it
/// ([`Receiver::recv`]): the first that does.
pub(crate) fn unbounded<T>() -> (Sender<T>, Receiver<T>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let waiter = Arc::new(Waiter::default());
    (
        Sender {
            tx: ManuallyDrop::new(tx),
            waiter: waiter.clone(),
        },
        Receiver { rx, waiter },
    )
}

/// The thread that waits on the queue, once it has.
#[derive(Default)]
struct Waiter(OnceLock<Thread>);

impl Waiter {
    /// Called by the thread before it looks at the queue and parks.
    fn register(&self) {
        if self.0.get().is_none() {
            self.0.get_or_init(std::thread::current);
            // With the fence in `wake`: either the sender sees the thread or
            // the thread sees the message.
            fence(Ordering::SeqCst);
        }
        debug_assert_eq!(
            self.0.get().map(Thread::id),
            Some(std::thread::current().id()),
            "one thread waits on a mailbox"
        );
    }

    /// Called after a change to the queue. The thread's token
    /// ([`Thread::unpark`]) keeps the wake for a thread about to park.
    fn wake(&self) {
        let thread = self.0.get().or_else(|| {
            fence(Ordering::SeqCst);
            self.0.get()
        });
        if let Some(thread) = thread {
            thread.unpark();
        }
    }
}

pub(crate) struct Sender<T> {
    /// Dropped before the last wake.
    tx: ManuallyDrop<crossbeam_channel::Sender<T>>,
    waiter: Arc<Waiter>,
}

impl<T> Sender<T> {
    pub(crate) fn send(&self, message: T) -> Result<(), SendError<T>> {
        self.tx.send(message)?;
        self.waiter.wake();
        Ok(())
    }

    pub(crate) fn same_channel(&self, other: &Self) -> bool {
        self.tx.same_channel(&other.tx)
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            waiter: self.waiter.clone(),
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        // SAFETY: the field is not used again.
        unsafe { ManuallyDrop::drop(&mut self.tx) };
        // The last one gone ends the wait.
        self.waiter.wake();
    }
}

pub(crate) struct Receiver<T> {
    rx: crossbeam_channel::Receiver<T>,
    waiter: Arc<Waiter>,
}

impl<T> Receiver<T> {
    /// Returns once a message is queued, at the latest after the last yield.
    fn spin(&self) {
        for step in 0..=6 {
            if !self.rx.is_empty() {
                return;
            }
            for _ in 0..1 << step {
                std::hint::spin_loop();
            }
        }
        for _ in 0..YIELDS {
            if !self.rx.is_empty() {
                return;
            }
            swtch();
        }
    }

    /// Waits for a message.
    pub(crate) fn recv(&self) -> Result<T, RecvError> {
        self.spin();
        self.waiter.register();
        loop {
            match self.rx.try_recv() {
                Ok(message) => return Ok(message),
                Err(TryRecvError::Disconnected) => return Err(RecvError),
                Err(TryRecvError::Empty) => std::thread::park(),
            }
        }
    }

    /// Waits for a message until `deadline`; one already queued comes also
    /// after it.
    pub(crate) fn recv_deadline(&self, deadline: Instant) -> Result<T, RecvTimeoutError> {
        self.spin();
        self.waiter.register();
        loop {
            match self.rx.try_recv() {
                Ok(message) => return Ok(message),
                Err(TryRecvError::Disconnected) => return Err(RecvTimeoutError::Disconnected),
                Err(TryRecvError::Empty) => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(RecvTimeoutError::Timeout);
            }
            std::thread::park_timeout(left);
        }
    }

    pub(crate) fn try_recv(&self) -> Result<T, TryRecvError> {
        self.rx.try_recv()
    }

    pub(crate) fn try_iter(&self) -> TryIter<'_, T> {
        self.rx.try_iter()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rx.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.rx.len()
    }
}

impl<T> Clone for Receiver<T> {
    fn clone(&self) -> Self {
        Self {
            rx: self.rx.clone(),
            waiter: self.waiter.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Waits up to 20 s. A wait that misses its wake ends at the deadline and
    /// finds the message then, so only the time tells it.
    fn receive<T>(rx: &Receiver<T>) -> Result<T, RecvTimeoutError> {
        let started = Instant::now();
        let result = rx.recv_deadline(started + Duration::from_secs(20));
        assert!(started.elapsed() < Duration::from_secs(10), "a lost wake");
        result
    }

    #[test]
    fn every_message_wakes_the_thread_that_waits() {
        let (tx, rx) = unbounded();
        let (back_tx, back_rx) = unbounded();
        let thread = std::thread::spawn(move || {
            let mut deadline = false;
            loop {
                let message = if deadline {
                    rx.recv_deadline(Instant::now() + Duration::from_secs(60))
                        .ok()
                } else {
                    rx.recv().ok()
                };
                deadline = !deadline;
                let Some(message) = message else { return };
                back_tx.send(message).unwrap();
            }
        });
        // Each waits for the last one's answer, so a lost wake shows here.
        for n in 0..20_000 {
            tx.send(n).unwrap();
            assert_eq!(receive(&back_rx), Ok(n));
        }
        drop(tx);
        thread.join().unwrap();
    }

    #[test]
    fn messages_of_several_senders_all_arrive() {
        let (tx, rx) = unbounded();
        let senders: Vec<_> = (0..4)
            .map(|_| {
                let tx = tx.clone();
                std::thread::spawn(move || (0..5_000).for_each(|n| tx.send(n).unwrap()))
            })
            .collect();
        drop(tx);
        let mut sum = 0_u64;
        while let Ok(n) = rx.recv() {
            sum += n;
        }
        assert_eq!(sum, 4 * (0..5_000).sum::<u64>());
        for sender in senders {
            sender.join().unwrap();
        }
    }

    #[test]
    fn a_deadline_ends_the_wait_and_a_queued_message_comes_first() {
        let (tx, rx) = unbounded();
        let past = Instant::now();
        assert_eq!(rx.recv_deadline(past), Err(RecvTimeoutError::Timeout));
        let started = Instant::now();
        let soon = started + Duration::from_millis(20);
        assert_eq!(rx.recv_deadline(soon), Err(RecvTimeoutError::Timeout));
        assert!(started.elapsed() >= Duration::from_millis(20));
        tx.send(1).unwrap();
        assert_eq!(rx.recv_deadline(past), Ok(1));
        drop(tx);
        assert_eq!(rx.recv_deadline(past), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn the_last_sender_gone_ends_a_wait() {
        let (tx, rx) = unbounded::<()>();
        let thread = std::thread::spawn(move || rx.recv());
        // Long enough for the thread to park; it ends either way.
        std::thread::sleep(Duration::from_millis(50));
        drop(tx.clone());
        drop(tx);
        assert_eq!(thread.join().unwrap(), Err(RecvError));
    }

    /// A new queue each round, as only a queue's first wait registers the
    /// thread.
    #[test]
    fn a_first_wait_ends_with_whatever_comes_meanwhile() {
        let (give, take) = std::sync::mpsc::channel::<Receiver<usize>>();
        let (back, results) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            for rx in take {
                back.send(receive(&rx)).unwrap();
            }
        });
        for round in 0..10_000 {
            let (tx, rx) = unbounded();
            give.send(rx).unwrap();
            // Meets the thread at another step of its wait each round.
            for _ in 0..round % 1_000 {
                std::hint::spin_loop();
            }
            if round % 2 == 0 {
                tx.send(round).unwrap();
                assert_eq!(results.recv().unwrap(), Ok(round));
            } else {
                drop(tx);
                let gone = Err(RecvTimeoutError::Disconnected);
                assert_eq!(results.recv().unwrap(), gone);
            }
        }
        drop(give);
        thread.join().unwrap();
    }
}
