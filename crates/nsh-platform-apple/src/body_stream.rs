//! Request bodies that are still in a file ([`Pieces`]), for `NSURLSession`:
//! a thread reads them a part at a time into one end of a bound stream pair,
//! whose other end the task sends.

use std::{ptr::NonNull, sync::mpsc::Receiver};

use nsh_core::pieces::{PART, Pieces};
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSInputStream, NSOutputStream, NSStream, NSURLSessionTask};

/// Bytes the pair buffers between the thread and the task.
const BUFFER: usize = 64 << 10;

struct Output {
    stream: Retained<NSOutputStream>,
    task: Retained<NSURLSessionTask>,
}

// SAFETY: the stream is used by one thread at a time: made on one, then only
// touched by the thread that writes to it. The task is thread-safe (`cancel`).
unsafe impl Send for Output {}

/// The stream `task` sends `pieces` from. Its request says how long they are
/// (`Content-Length`): it would go out chunked otherwise. `reads` hears once
/// that the task has sent some of them, and loses its sender when the task is
/// gone. A read that fails calls `failed` with why and cancels the task.
/// `None`: no stream.
pub fn body_stream(
    task: Retained<NSURLSessionTask>,
    pieces: Pieces,
    reads: Receiver<()>,
    failed: impl FnOnce(String) + Send + 'static,
) -> Option<Retained<NSInputStream>> {
    let (mut input, mut output) = (None, None);
    NSStream::getBoundStreamsWithBufferSize_inputStream_outputStream(
        BUFFER,
        Some(&mut input),
        Some(&mut output),
    );
    let stream = output?;
    let (input, output) = (input?, Output { stream, task });
    std::thread::Builder::new()
        .name("nsh-net-body".into())
        .spawn(move || {
            let output = output;
            autoreleasepool(|_| {
                output.stream.open();
                if let Err(e) = write(&output.stream, &pieces, reads) {
                    failed(e.to_string());
                    output.task.cancel();
                }
                output.stream.close();
            });
        })
        .ok()?;
    Some(input)
}

/// Writes all of `pieces`, or what there is until the task is gone.
fn write(output: &NSOutputStream, pieces: &Pieces, reads: Receiver<()>) -> std::io::Result<()> {
    let mut part = vec![0; PART.min(pieces.len() as usize)];
    let mut at = 0;
    let mut reads = Some(reads);
    loop {
        let read = pieces.read_at(at, &mut part)?;
        if read == 0 {
            return Ok(());
        }
        at += read as u64;
        let mut rest = &part[..read];
        while !rest.is_empty() {
            // A task that fails or is canceled before it is connected neither
            // opens the other end nor closes it: a write would wait for room
            // forever.
            if let Some(word) = &reads
                && !output.hasSpaceAvailable()
            {
                if word.recv().is_err() {
                    return Ok(());
                }
                reads = None;
            }
            // SAFETY: a valid buffer of `rest.len()` bytes. An unscheduled
            // stream blocks until the task has read enough of the pair.
            let n = unsafe { output.write_maxLength(NonNull::from(rest).cast::<u8>(), rest.len()) };
            if n <= 0 {
                return Ok(());
            }
            rest = &rest[n as usize..];
        }
    }
}
