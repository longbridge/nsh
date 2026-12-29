//! How long one poll of a socket's task reads. The WebSocket clients
//! ([`runtime`](crate::runtime)'s and `nsh-js`'s) are polled on the
//! engine's thread, outside tokio's own tasks and so without its budget.
//! Counting frames there ends a poll only at the frames the protocol hands
//! over; the pieces of a message that is not complete are taken below it,
//! in a loop that goes on while the stream has bytes. So the stream itself
//! stops: below the protocol, and below TLS.
//!
//! The share is time, not bytes: the bytes of a large message cost next to
//! nothing, the same number of them in empty pieces takes far longer.
use std::{
    future::{Future, poll_fn},
    io::{IoSlice, Result},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The least a read counts for: a call that brings a few bytes costs as much
/// time as one that brings this many.
const READ: usize = 4096;

/// What a poll reads before its clock starts, and from one look at it to the
/// next: 32 KiB or eight reads, whichever comes first ([`READ`]). TLS reads 4
/// KiB at a time, so a look at each read is felt in ordinary messages.
const UNTIMED: usize = 32 * 1024;

/// The time a task reads in one poll, known to the task
/// ([`ReadShare::run`]) and to its stream ([`ReadShare::stream`]). `run`
/// renews the share for each poll, so every future that reads the stream runs
/// in it.
#[derive(Debug)]
pub struct ReadShare {
    time: Duration,
    spent: Arc<Spent>,
}

/// What the task and its stream tell each other. Both are on one thread; the
/// protocol asks for a stream that could move to another.
#[derive(Debug, Default)]
struct Spent {
    /// A poll began that has not read yet.
    renewed: AtomicBool,
    /// The stream looks at the clock in this poll.
    timed: AtomicBool,
    /// Nanoseconds of this poll that are not the socket's.
    apart: AtomicU64,
}

impl ReadShare {
    /// A share of `time` for every poll, from its first 32 KiB on. What was
    /// read is not taken back, so a poll may last a buffer longer.
    pub fn new(time: Duration) -> Self {
        Self {
            time,
            spent: Arc::default(),
        }
    }

    /// `stream`, whose reads are pending for the rest of a poll that has
    /// used its share up. They wake the task, whose next poll goes on.
    pub fn stream<S>(&self, stream: S) -> SharedStream<S> {
        SharedStream {
            stream,
            time: self.time,
            spent: self.spent.clone(),
            read: 0,
            since: None,
        }
    }

    /// Runs `future`, which reads the stream, with a whole share for each
    /// time it is polled.
    pub fn run<F: Future>(&self, future: F) -> impl Future<Output = F::Output> + use<F> {
        let spent = self.spent.clone();
        // Boxed, not awaited: a connection is polled for every few messages,
        // and each `async` layer around it would cost all of them.
        let mut future = Box::pin(future);
        poll_fn(move |cx| {
            spent.renewed.store(true, Relaxed);
            future.as_mut().poll(cx)
        })
    }

    /// Calls `f`, whose time is not the socket's: the app's handler of a
    /// message, which the task calls as it reads.
    pub fn apart<T>(&self, f: impl FnOnce() -> T) -> T {
        // A small message's poll does not look at the clock here either.
        if self.spent.renewed.load(Relaxed) || !self.spent.timed.load(Relaxed) {
            return f();
        }
        let start = Instant::now();
        let output = f();
        let took = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        let apart = self.spent.apart.load(Relaxed).saturating_add(took);
        self.spent.apart.store(apart, Relaxed);
        output
    }
}

/// A stream that reads a [`ReadShare`]. Writes pass through: what the app
/// sends bounds them.
#[derive(Debug)]
pub struct SharedStream<S> {
    stream: S,
    time: Duration,
    spent: Arc<Spent>,
    /// What this poll read since it last looked at the clock, or began.
    read: usize,
    /// When this poll had read that many.
    since: Option<Instant>,
}

impl<S: AsyncRead + Unpin> AsyncRead for SharedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        if self.spent.renewed.load(Relaxed) {
            self.spent.renewed.store(false, Relaxed);
            self.spent.timed.store(false, Relaxed);
            self.read = 0;
            self.since = None;
        }
        if self.read >= UNTIMED
            && let Some(since) = self.since
        {
            let apart = Duration::from_nanos(self.spent.apart.load(Relaxed));
            if since.elapsed() >= self.time.saturating_add(apart) {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            self.read = 0;
        }
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.stream).poll_read(cx, buf);
        if polled.is_ready() {
            self.read += (buf.filled().len() - before).max(READ);
            if self.read >= UNTIMED && self.since.is_none() {
                self.since = Some(Instant::now());
                self.spent.apart.store(0, Relaxed);
                self.spent.timed.store(true, Relaxed);
            }
        }
        polled
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for SharedStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        pin::pin,
        sync::atomic::AtomicUsize,
        task::{Wake, Waker},
    };

    use super::*;

    /// Bytes that are always there, at most `step` of them a read; what
    /// is written goes nowhere.
    struct Ready {
        bytes: Vec<u8>,
        at: usize,
        step: usize,
    }

    impl Ready {
        fn new(bytes: Vec<u8>, step: usize) -> Self {
            Self { bytes, at: 0, step }
        }
    }

    impl AsyncRead for Ready {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<Result<()>> {
            let end = (self.at + self.step.min(buf.remaining())).min(self.bytes.len());
            buf.put_slice(&self.bytes[self.at..end]);
            self.at = end;
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for Ready {
        fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<Result<usize>> {
            Poll::Ready(Ok(b.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[derive(Default)]
    struct Woken(AtomicUsize);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Relaxed);
        }
    }

    /// Polls `future` until it is ready; every poll that is pending must
    /// have woken its task. Its output and the polls it took.
    fn polls<F: Future>(future: F) -> (F::Output, usize) {
        let woken = Arc::new(Woken::default());
        let waker = Waker::from(woken.clone());
        let mut future = pin!(future);
        for poll in 1.. {
            if let Poll::Ready(output) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
                return (output, poll);
            }
            assert!(woken.0.swap(0, Relaxed) > 0, "poll {poll} sleeps for good");
        }
        unreachable!()
    }

    /// Over at the first look at the clock, and never.
    const NONE: Duration = Duration::ZERO;
    const ENDLESS: Duration = Duration::MAX;

    /// The polls it takes to read `reads` times `step` bytes.
    fn reading(time: Duration, reads: usize, step: usize) -> usize {
        use tokio::io::AsyncReadExt;
        let share = ReadShare::new(time);
        let mut stream = share.stream(Ready::new(vec![0; reads * step], step));
        let (_, polls) = polls(share.run(async {
            let mut buf = vec![0; step];
            for _ in 0..reads {
                assert_eq!(stream.read(&mut buf).await.unwrap(), step);
            }
        }));
        polls
    }

    #[test]
    fn a_poll_ends_when_its_share_is_over() {
        // Reads of 8 KiB count for what they bring, those of 2 bytes for
        // `READ`.
        for (step, reads) in [(8 * 1024, 4), (2, UNTIMED / READ)] {
            assert_eq!(reading(NONE, 10 * reads, step), 10, "{step} bytes a read");
            assert_eq!(reading(ENDLESS, 10 * reads, step), 1);
        }
    }

    #[test]
    fn every_poll_has_a_whole_share() {
        // What earlier polls read does not count: a task that reads less
        // than the untimed bytes a poll is never cut short.
        let share = ReadShare::new(NONE);
        let mut stream = share.stream(Ready::new(vec![0; 64 * UNTIMED], usize::MAX));
        let mut buf = vec![0; UNTIMED - 1];
        let mut task = pin!(share.run(poll_fn(|cx| {
            let read = Pin::new(&mut stream).poll_read(cx, &mut ReadBuf::new(&mut buf));
            assert!(read.is_ready());
            Poll::<()>::Pending
        })));
        for _ in 0..50 {
            let _ = task.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        }
    }

    #[test]
    fn the_time_of_a_handler_is_not_the_sockets() {
        use tokio::io::AsyncReadExt;
        // Without a share the second read ends the poll, unless an hour of
        // it was the handler's.
        for (hours, polled) in [(0, 2), (1, 1)] {
            let share = ReadShare::new(NONE);
            let mut stream = share.stream(Ready::new(vec![0; 2 * UNTIMED], UNTIMED));
            let (_, polls) = polls(share.run(async {
                let mut buf = vec![0; UNTIMED];
                stream.read_exact(&mut buf).await.unwrap();
                let nanos = hours * 3600 * 1_000_000_000;
                share.spent.apart.store(nanos, Relaxed);
                stream.read_exact(&mut buf).await.unwrap();
            }));
            assert_eq!(polls, polled, "{hours} hours");
        }
    }

    /// Ends the poll; the next one goes on.
    async fn next_poll() {
        let mut ended = false;
        poll_fn(|cx| {
            if std::mem::replace(&mut ended, true) {
                return Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        })
        .await;
    }

    #[test]
    fn the_time_of_a_handler_is_its_own_polls() {
        use tokio::io::AsyncReadExt;
        // An hour in the first poll does not let the second one go on: its
        // second read is left to a third.
        let share = ReadShare::new(NONE);
        let mut stream = share.stream(Ready::new(vec![0; 3 * UNTIMED], UNTIMED));
        let (_, polls) = polls(share.run(async {
            let mut buf = vec![0; UNTIMED];
            stream.read_exact(&mut buf).await.unwrap();
            share.spent.apart.store(3600 * 1_000_000_000, Relaxed);
            next_poll().await;
            stream.read_exact(&mut buf).await.unwrap();
            stream.read_exact(&mut buf).await.unwrap();
        }));
        assert_eq!(polls, 3);
    }

    #[test]
    fn the_clock_starts_anew_in_every_poll() {
        use tokio::io::AsyncReadExt;
        let share = ReadShare::new(ENDLESS);
        let mut stream = share.stream(Ready::new(vec![0; 2 * UNTIMED], UNTIMED));
        let (_, polls) = polls(share.run(async {
            let mut buf = vec![0; UNTIMED];
            stream.read_exact(&mut buf).await.unwrap();
            assert!(stream.since.is_some());
            next_poll().await;
            // Later than the first poll's, also where the clock is coarse.
            let mut began = Instant::now();
            while Some(began) <= stream.since {
                began = Instant::now();
            }
            stream.read_exact(&mut buf).await.unwrap();
            assert!(
                stream.since.unwrap() >= began,
                "the clock of the poll before"
            );
        }));
        assert_eq!(polls, 2);
    }

    #[test]
    fn the_clock_is_not_looked_at_for_every_read() {
        use tokio::io::AsyncReadExt;
        // Reads of 2 bytes, which count for `READ` each: after a look that
        // finds time left, as many again go without one.
        const READS: usize = UNTIMED / READ;
        for more in [0, 1] {
            let share = ReadShare::new(NONE);
            let mut stream = share.stream(Ready::new(vec![0; 64 * READS], 2));
            let (_, polls) = polls(share.run(async {
                let mut buf = [0; 2];
                for read in 0..2 * READS + more {
                    // An hour is the handler's at the first look only.
                    let hours = u64::from(read == READS);
                    let nanos = hours * 3600 * 1_000_000_000;
                    share.spent.apart.store(nanos, Relaxed);
                    stream.read_exact(&mut buf).await.unwrap();
                }
            }));
            assert_eq!(polls, 1 + more);
        }
    }

    #[test]
    fn a_handler_is_timed_only_while_the_clock_runs() {
        let share = ReadShare::new(ENDLESS);
        let mut stream = share.stream(Ready::new(vec![0; 2 * UNTIMED], usize::MAX));
        let handled = || {
            share.apart(|| std::thread::sleep(Duration::from_millis(2)));
            Duration::from_nanos(share.spent.apart.load(Relaxed))
        };
        for size in [UNTIMED - 1, UNTIMED] {
            let mut buf = vec![0; size];
            let mut task = pin!(share.run(poll_fn(|cx| {
                let read = Pin::new(&mut stream).poll_read(cx, &mut ReadBuf::new(&mut buf));
                assert!(read.is_ready());
                Poll::Ready(handled())
            })));
            let Poll::Ready(apart) = task.as_mut().poll(&mut Context::from_waker(Waker::noop()))
            else {
                unreachable!()
            };
            assert_eq!(apart >= Duration::from_millis(2), size == UNTIMED);
        }
    }

    #[cfg(feature = "websocket")]
    mod websocket {
        use futures_util::StreamExt;
        use tokio_tungstenite::{
            WebSocketStream,
            tungstenite::{Message, protocol::Role},
        };

        use super::*;

        /// The most the protocol reads at once, unless a frame is larger.
        const BUFFER: usize = 128 * 1024;

        /// The next message of a peer that sent `bytes`, and the polls it
        /// took to read it.
        fn next(bytes: Vec<u8>) -> (Option<Message>, usize) {
            let share = ReadShare::new(NONE);
            let stream = share.stream(Ready::new(bytes, usize::MAX));
            polls(share.run(async {
                let mut socket = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
                socket.next().await.and_then(|message| message.ok())
            }))
        }

        #[test]
        fn a_large_message_is_whole_after_many_polls() {
            let data: Vec<u8> = (0..8 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
            // In one frame, and in frames of 1,000,003 bytes.
            for frame in [data.len(), 1_000_003] {
                let mut bytes = Vec::new();
                let last = data.chunks(frame).count() - 1;
                for (i, part) in data.chunks(frame).enumerate() {
                    let opcode = if i == 0 { 2 } else { 0 };
                    bytes.push(opcode | if i == last { 0x80 } else { 0 });
                    bytes.push(127);
                    bytes.extend((part.len() as u64).to_be_bytes());
                    bytes.extend(part);
                }
                let (message, polls) = next(bytes);
                assert!(message == Some(Message::binary(data.clone())), "{frame}");
                assert!(polls > 8 * 1024 * 1024 / BUFFER / 2, "{polls} polls");
            }
        }

        #[test]
        fn pieces_of_a_message_without_an_end_do_not_hold_a_poll() {
            for piece in [&[0x00, 0x00][..], &[0x00, 0x01, b'a']] {
                let mut bytes = vec![0x01, 0x00];
                bytes.extend(piece.repeat(1024 * 1024));
                let least = bytes.len() / BUFFER / 2;
                // The peer is gone in the end.
                let (message, polls) = next(bytes);
                assert_eq!(message, None);
                assert!(polls > least, "{polls} polls");
            }
        }
    }
}
