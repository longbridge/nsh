//! How much of a socket one poll of its task reads. The WebSocket clients
//! ([`runtime`](crate::runtime)'s and `nsh-js`'s) are polled on the
//! engine's thread, outside tokio's own tasks and so without its budget.
//! Counting frames there ends a poll only at the frames the protocol hands
//! over; the pieces of a message that is not complete are taken below it,
//! in a loop that goes on while the stream has bytes. So the stream itself
//! stops: below the protocol, and below TLS.
use std::{
    future::{Future, poll_fn},
    io::{IoSlice, Result},
    pin::{Pin, pin},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    task::{Context, Poll},
};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The least a read takes of the share: a call that brings a few bytes
/// costs as much time as one that brings this many.
const READ: usize = 4096;

/// The bytes a task reads in one poll, known to the task
/// ([`ReadShare::run`]) and to its stream ([`ReadShare::stream`]). Only
/// `run` renews the share, so every future that reads the stream runs in it.
#[derive(Debug)]
pub struct ReadShare {
    bytes: usize,
    left: Arc<AtomicUsize>,
}

impl ReadShare {
    /// A share of `bytes` for every poll. The read that uses it up is not cut
    /// short, so a poll may read a buffer more.
    pub fn new(bytes: usize) -> Self {
        Self {
            bytes,
            left: Arc::new(AtomicUsize::new(bytes)),
        }
    }

    /// `stream`, whose reads are pending for the rest of a poll that has
    /// used its share up. They wake the task, whose next poll goes on.
    pub fn stream<S>(&self, stream: S) -> SharedStream<S> {
        SharedStream {
            stream,
            left: self.left.clone(),
        }
    }

    /// Runs `future`, which reads the stream, with a whole share for each
    /// time it is polled.
    pub async fn run<F: Future>(&self, future: F) -> F::Output {
        let mut future = pin!(future);
        poll_fn(|cx| {
            self.left.store(self.bytes, Relaxed);
            future.as_mut().poll(cx)
        })
        .await
    }
}

/// A stream that reads a [`ReadShare`]. Writes pass through: what the app
/// sends bounds them.
#[derive(Debug)]
pub struct SharedStream<S> {
    stream: S,
    left: Arc<AtomicUsize>,
}

impl<S: AsyncRead + Unpin> AsyncRead for SharedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        let left = self.left.load(Relaxed);
        if left == 0 {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.stream).poll_read(cx, buf);
        if polled.is_ready() {
            let read = (buf.filled().len() - before).max(READ);
            self.left.store(left.saturating_sub(read), Relaxed);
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
    use std::task::{Wake, Waker};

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

    const SHARE: usize = 64 * 1024;

    #[test]
    fn a_poll_ends_when_its_share_is_read() {
        use tokio::io::AsyncReadExt;
        // Reads of 16 KiB take what they bring, those of 2 bytes `READ`.
        for (step, reads) in [(16 * 1024, 4), (2, SHARE / READ)] {
            let share = ReadShare::new(SHARE);
            let total = 10 * reads * step;
            let mut stream = share.stream(Ready::new(vec![0; total], step));
            let (_, polls) = polls(share.run(async {
                let mut buf = vec![0; step];
                for _ in 0..10 * reads {
                    assert_eq!(stream.read(&mut buf).await.unwrap(), step);
                }
            }));
            assert_eq!(polls, 10, "{step} bytes a read");
        }
    }

    #[test]
    fn every_poll_has_a_whole_share() {
        // What earlier polls read does not count: a task that reads less
        // than its share a poll is never cut short.
        let share = ReadShare::new(SHARE);
        let mut stream = share.stream(Ready::new(vec![0; 64 * SHARE], usize::MAX));
        let mut buf = vec![0; SHARE - 1];
        let mut task = pin!(share.run(poll_fn(|cx| {
            let read = Pin::new(&mut stream).poll_read(cx, &mut ReadBuf::new(&mut buf));
            assert!(read.is_ready());
            Poll::<()>::Pending
        })));
        for _ in 0..50 {
            let _ = task.as_mut().poll(&mut Context::from_waker(Waker::noop()));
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

        /// The next message of a peer that sent `bytes`, and the polls it
        /// took to read it.
        fn next(bytes: Vec<u8>) -> (Option<Message>, usize) {
            let share = ReadShare::new(SHARE);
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
                assert!(polls > 8 * 1024 * 1024 / (4 * SHARE), "{polls} polls");
            }
        }

        #[test]
        fn pieces_of_a_message_without_an_end_do_not_hold_a_poll() {
            for piece in [&[0x00, 0x00][..], &[0x00, 0x01, b'a']] {
                let mut bytes = vec![0x01, 0x00];
                bytes.extend(piece.repeat(1024 * 1024));
                let least = bytes.len() / (4 * SHARE);
                // The peer is gone in the end.
                let (message, polls) = next(bytes);
                assert_eq!(message, None);
                assert!(polls > least, "{polls} polls");
            }
        }
    }
}
