//! Request bodies that are still in a file ([`Pieces`]), for `NSURLSession`:
//! a thread reads them a part at a time into one end of a bound stream pair,
//! whose other end the task sends.

use std::ptr::{self, NonNull};

use nsh_core::pieces::{PART, Pieces};
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSInputStream, NSOutputStream, NSStream, NSStreamStatus, NSURLSessionTask};

/// Bytes the pair buffers between the thread and the task.
const BUFFER: usize = 64 << 10;

/// The key of the stream a task sends its body from (associated with the
/// task): the static's address.
static STREAM: u8 = 0;

/// Keeps `stream`, the end of a bound pair that `task` sends its body from,
/// with the task for [`finish`].
pub fn attach(task: &NSURLSessionTask, stream: &NSInputStream) {
    // A task that asks for another one is done with the one before.
    finish(task);
    // SAFETY: two live objects, and the task retains the stream.
    unsafe {
        objc2::ffi::objc_setAssociatedObject(
            ptr::from_ref(task).cast_mut().cast(),
            (&raw const STREAM).cast(),
            ptr::from_ref(stream).cast_mut().cast(),
            objc2::ffi::OBJC_ASSOCIATION_RETAIN,
        );
    }
}

/// Ends the stream of `task`, which has completed, unless the task opened it.
/// A task that fails or is cancelled before it is connected leaves its stream
/// as it was, and the thread that writes the other end would wait for room
/// forever.
pub fn finish(task: &NSURLSessionTask) {
    // SAFETY: what `attach` keeps with the task, or null.
    let stream = unsafe {
        objc2::ffi::objc_getAssociatedObject(ptr::from_ref(task).cast(), (&raw const STREAM).cast())
            .cast::<NSInputStream>()
            .as_ref()
    };
    if let Some(stream) = stream
        && stream.streamStatus() == NSStreamStatus::NotOpen
    {
        // Closing one that is not open does nothing.
        stream.open();
        stream.close();
    }
}

struct Output {
    stream: Retained<NSOutputStream>,
    task: Retained<NSURLSessionTask>,
}

// SAFETY: the stream is used by one thread at a time: made on one, then only
// touched by the thread that writes to it. The task is thread-safe (`cancel`).
unsafe impl Send for Output {}

/// The stream `task` sends `pieces` from. Its request says how long they are
/// (`Content-Length`): it would go out chunked otherwise. A read that fails
/// calls `failed` with why and cancels the task. `None`: no stream.
pub fn body_stream(
    task: Retained<NSURLSessionTask>,
    pieces: Pieces,
    failed: impl FnOnce(String) + Send + 'static,
) -> Option<Retained<NSInputStream>> {
    let (mut input, mut output) = (None, None);
    NSStream::getBoundStreamsWithBufferSize_inputStream_outputStream(
        BUFFER,
        Some(&mut input),
        Some(&mut output),
    );
    let (input, stream) = (input?, output?);
    attach(&task, &input);
    let output = Output { stream, task };
    std::thread::Builder::new()
        .name("nsh-net-body".into())
        .spawn(move || {
            let output = output;
            autoreleasepool(|_| {
                output.stream.open();
                if let Err(e) = write(&output.stream, &pieces) {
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
fn write(output: &NSOutputStream, pieces: &Pieces) -> std::io::Result<()> {
    let mut part = vec![0; PART.min(pieces.len() as usize)];
    let mut at = 0;
    loop {
        let read = pieces.read_at(at, &mut part)?;
        if read == 0 {
            return Ok(());
        }
        at += read as u64;
        let mut rest = &part[..read];
        while !rest.is_empty() {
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
