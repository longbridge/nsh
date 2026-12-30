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
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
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

/// The most a poll may have read that is in no message, for the time of the
/// app's handlers not to count ([`ReadShare::handed`]). The start of the next
/// message is not above it: the protocol reads up to 128 KiB ahead, and the
/// stream goes on for [`UNTIMED`] until it looks.
const LOOSE: usize = 192 * 1024;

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
    /// The bytes of the messages handed over since the stream last looked at
    /// the clock.
    handed: AtomicUsize,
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
            loose: 0,
            clock: None,
            stopped: false,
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

    /// Tells the stream that the app gets a message of `bytes`, whose handler
    /// runs in this poll. Its time is not the socket's, and a clock around it
    /// is felt in ordinary messages; so the stream stops its clock where it
    /// would look at it, if there was a message since the last time. Not once
    /// more than [`LOOSE`] is in none: a flood of pieces would hide behind a
    /// few short messages.
    pub fn handed(&self, bytes: usize) {
        // With the least a frame has around them, so an empty one counts too.
        let handed = self.spent.handed.load(Relaxed) + bytes + 2;
        self.spent.handed.store(handed, Relaxed);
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
    /// The bytes this poll read that are in no message handed over, as of the
    /// last look; and those it read since.
    loose: usize,
    /// Runs from when this poll had read [`UNTIMED`].
    clock: Option<Clock>,
    /// The clock stands still since it was last looked at. It goes on at the
    /// next look, so what is read from the stop to there, in no message,
    /// costs nothing either: once a stop, however many looks it lasted, and
    /// at most one stretch past [`LOOSE`], above which nothing stops it.
    stopped: bool,
}

#[derive(Debug, Clone, Copy)]
struct Clock {
    /// When the share began, later by the time that does not count.
    since: Instant,
    looked: Instant,
}

impl<S> SharedStream<S> {
    /// Takes the messages handed over off `loose`. Whether there were any.
    fn settle(&mut self) -> bool {
        let handed = self.spent.handed.load(Relaxed);
        self.spent.handed.store(0, Relaxed);
        // The start of a message may be an earlier poll's.
        self.loose = self.loose.saturating_sub(handed);
        handed > 0
    }

    /// Whether the share is used up. Looks at the clock, which shows `now`,
    /// or stops it: a look is felt in ordinary messages too.
    fn over(&mut self, mut clock: Clock, now: impl FnOnce() -> Instant) -> bool {
        if self.settle() && self.loose <= LOOSE {
            self.stopped = true;
            return false;
        }
        let now = now();
        if std::mem::replace(&mut self.stopped, false) {
            clock.since += now - clock.looked;
        }
        clock.looked = now;
        self.clock = Some(clock);
        now - clock.since >= self.time
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for SharedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        if self.spent.renewed.load(Relaxed) {
            self.spent.renewed.store(false, Relaxed);
            self.spent.handed.store(0, Relaxed);
            self.read = 0;
            self.loose = 0;
            self.clock = None;
            self.stopped = false;
        }
        if self.read >= UNTIMED
            && let Some(clock) = self.clock
        {
            if self.over(clock, Instant::now) {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            self.read = 0;
        }
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.stream).poll_read(cx, buf);
        if polled.is_ready() {
            let bytes = buf.filled().len() - before;
            self.loose += bytes;
            self.read += bytes.max(READ);
            if self.read >= UNTIMED && self.clock.is_none() {
                let now = Instant::now();
                self.clock = Some(Clock {
                    since: now,
                    looked: now,
                });
                self.settle();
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

    const MINUTE: Duration = Duration::from_secs(60);

    /// A share of an hour, and its stream in a poll whose clock has just
    /// started. The tests look at the clock themselves, at a time of theirs.
    fn started() -> (ReadShare, SharedStream<Ready>, Instant) {
        let share = ReadShare::new(60 * MINUTE);
        let mut stream = share.stream(Ready::new(vec![0; 1024 * UNTIMED], UNTIMED));
        read(&mut stream);
        let start = stream.clock.unwrap().looked;
        (share, stream, start)
    }

    /// Reads [`UNTIMED`] bytes without a look at the clock.
    fn read(stream: &mut SharedStream<Ready>) {
        stream.read = 0;
        let mut buf = vec![0; UNTIMED];
        let mut buf = ReadBuf::new(&mut buf);
        let read = Pin::new(stream).poll_read(&mut Context::from_waker(Waker::noop()), &mut buf);
        assert!(read.is_ready());
        assert_eq!(buf.filled().len(), UNTIMED);
    }

    fn over(stream: &mut SharedStream<Ready>, now: Instant) -> bool {
        stream.over(stream.clock.unwrap(), || now)
    }

    /// [`over`] after a message, where the clock is stopped, not looked at.
    fn stops(stream: &mut SharedStream<Ready>) {
        let clock = stream.clock.unwrap();
        assert!(!stream.over(clock, || panic!("a look at the clock")));
    }

    #[test]
    fn a_message_stops_the_clock() {
        // An empty message has a handler too.
        for bytes in [0, UNTIMED] {
            let (share, mut stream, start) = started();
            share.handed(bytes);
            stops(&mut stream);
            // It goes on at the next look, and is not stopped any more.
            assert!(!over(&mut stream, start + 90 * MINUTE), "{bytes}");
            assert!(!over(&mut stream, start + 149 * MINUTE), "{bytes}");
            assert!(over(&mut stream, start + 150 * MINUTE), "{bytes}");
        }
        let (_, mut stream, start) = started();
        assert!(over(&mut stream, start + 60 * MINUTE));
    }

    #[test]
    fn a_stop_leaves_out_the_time_since_the_last_look_only() {
        // However many looks it lasts.
        for messages in 1..4 {
            let (share, mut stream, start) = started();
            // 45 minutes are the socket's, and 75 the handlers'.
            assert!(!over(&mut stream, start + 45 * MINUTE));
            for _ in 0..messages {
                share.handed(UNTIMED);
                stops(&mut stream);
            }
            assert!(!over(&mut stream, start + 120 * MINUTE));
            assert!(!over(&mut stream, start + 134 * MINUTE));
            assert!(over(&mut stream, start + 135 * MINUTE));
        }
    }

    #[test]
    fn a_stop_does_not_outlast_its_poll() {
        let (share, mut stream, _) = started();
        share.handed(0);
        stops(&mut stream);
        polls(share.run(async { read(&mut stream) }));
        let start = stream.clock.unwrap().looked;
        assert!(over(&mut stream, start + 60 * MINUTE));
    }

    #[test]
    fn a_message_before_the_clock_starts_leaves_nothing_out() {
        let share = ReadShare::new(60 * MINUTE);
        let mut stream = share.stream(Ready::new(vec![0; UNTIMED], UNTIMED));
        share.handed(UNTIMED);
        read(&mut stream);
        let start = stream.clock.unwrap().looked;
        assert!(over(&mut stream, start + 60 * MINUTE));
    }

    #[test]
    fn a_large_message_uses_the_share_until_it_is_whole() {
        // Larger than `LOOSE`, and the start of the next one with it: as much
        // as the protocol and the stream read ahead.
        const READS: usize = 2 * LOOSE / UNTIMED;
        const AHEAD: usize = 5;
        for (whole, used_up) in [(false, true), (true, false)] {
            let (share, mut stream, start) = started();
            for _ in 1..READS + AHEAD {
                read(&mut stream);
            }
            assert!(!over(&mut stream, start + 30 * MINUTE));
            if whole {
                share.handed(READS * UNTIMED);
                stops(&mut stream);
            }
            assert_eq!(over(&mut stream, start + 90 * MINUTE), used_up, "{whole}");
        }
    }

    #[test]
    fn short_messages_do_not_hide_a_flood() {
        // A message in every 32 KiB, whose handler takes two hours. After how
        // many of them the share is used up:
        let used_up = |first: usize, bytes: usize| {
            let (share, mut stream, start) = started();
            share.handed(first);
            (1..100).find(|&reads| {
                let used_up = over(&mut stream, start + reads * 120 * MINUTE);
                read(&mut stream);
                share.handed(bytes);
                used_up
            })
        };
        // The last stop hides one look more.
        let most = (LOOSE / UNTIMED) as u32 + 1;
        assert_eq!(used_up(0, 0), Some(most + 1));
        // A message that began in an earlier poll is larger than what this one
        // read. It hides that much, and nothing that comes later.
        assert_eq!(used_up(8 * 1024 * 1024, 0), Some(most + 2));
        // What is all messages goes on.
        assert_eq!(used_up(0, UNTIMED - 4), None);
    }

    #[test]
    fn stops_do_not_add_up() {
        // The clock goes on and is stopped again in turns: a short message in
        // every other 32 KiB. Each of them takes two hours. They hide no more
        // of the flood than a message in every one does.
        let (share, mut stream, start) = started();
        let looks = (1..100).find(|&looks| {
            read(&mut stream);
            if looks % 2 == 1 {
                share.handed(0);
            }
            over(&mut stream, start + looks * 120 * MINUTE)
        });
        assert_eq!(looks, Some((LOOSE / UNTIMED) as u32 + 1));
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
    fn a_small_read_is_in_no_message_for_its_bytes_only() {
        // For the clock it counts for more ([`READ`]).
        let share = ReadShare::new(ENDLESS);
        let mut stream = share.stream(Ready::new(vec![0; 100], 2));
        for _ in 0..50 {
            let mut buf = [0; 2];
            let mut cx = Context::from_waker(Waker::noop());
            let read = Pin::new(&mut stream).poll_read(&mut cx, &mut ReadBuf::new(&mut buf));
            assert!(read.is_ready());
        }
        assert_eq!(stream.loose, 100);
    }

    #[test]
    fn what_is_in_no_message_counts_for_its_own_poll() {
        use tokio::io::AsyncReadExt;
        // The first poll ends with half a message, or with a large one handed
        // over after its last look. A connection has many such polls: neither
        // counts for the next.
        for handed in [None, Some(LOOSE)] {
            let share = ReadShare::new(ENDLESS);
            let mut stream = share.stream(Ready::new(vec![0; 4 * UNTIMED], UNTIMED));
            let (_, polls) = polls(share.run(async {
                let mut buf = vec![0; UNTIMED];
                for _ in 0..3 {
                    stream.read_exact(&mut buf).await.unwrap();
                }
                if let Some(bytes) = handed {
                    share.handed(bytes);
                }
                next_poll().await;
                stream.read_exact(&mut buf).await.unwrap();
            }));
            assert_eq!(polls, 2);
            assert_eq!(stream.loose, UNTIMED, "{handed:?}");
        }
    }

    #[test]
    fn the_clock_starts_anew_in_every_poll() {
        use tokio::io::AsyncReadExt;
        let share = ReadShare::new(ENDLESS);
        let mut stream = share.stream(Ready::new(vec![0; 2 * UNTIMED], UNTIMED));
        let (_, polls) = polls(share.run(async {
            let mut buf = vec![0; UNTIMED];
            stream.read_exact(&mut buf).await.unwrap();
            assert!(stream.clock.is_some());
            next_poll().await;
            // Later than the first poll's, also where the clock is coarse.
            let mut began = Instant::now();
            while began <= stream.clock.unwrap().since {
                began = Instant::now();
            }
            stream.read_exact(&mut buf).await.unwrap();
            assert!(
                stream.clock.unwrap().since >= began,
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
            let share = ReadShare::new(ENDLESS);
            let mut stream = share.stream(Ready::new(vec![0; 64 * READS], 2));
            let (_, polls) = polls(share.run(async {
                let mut buf = [0; 2];
                for read in 0..2 * READS + more {
                    // Only the first look finds time left.
                    stream.time = if read == READS { ENDLESS } else { NONE };
                    stream.read_exact(&mut buf).await.unwrap();
                }
            }));
            assert_eq!(polls, 1 + more);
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
