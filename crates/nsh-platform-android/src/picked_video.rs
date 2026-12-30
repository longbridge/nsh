//! A picked video on Android, for `nsh-extra`'s `Photos.pickVideo`: the
//! picker's intent ([`intent`]) and what it answered as a file of the app's
//! ([`prepare`]). `PickedVideo.java` opens the video and has the system read
//! its size and duration; the bytes never pass through Java, whose heap could
//! not hold them.
//!
//! The bytes stay in a file without a name instead of in the process's
//! memory: it is removed from its directory before anything is written to it,
//! so no other code can open or change it, and its space is free again once
//! the process has let go of it, or has ended in whatever way. Mapped, its
//! pages do not count as the process's own memory, and the system drops them
//! when memory is short.

use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    mem::ManuallyDrop,
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::fs::OpenOptionsExt,
    },
    path::Path,
    ptr::{self, NonNull},
    slice,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};

use jni::{
    JNIEnv,
    objects::{JClass, JIntArray, JLongArray, JObject, JObjectArray, JString, JValue},
    signature::ReturnType,
};
use nsh_core::{
    ImageData,
    geometry::{DevicePixels, Size},
    picker::{PickedFile, mime_for_file},
};

use crate::java::java;

/// What is copied at a time.
const PIECE: usize = 256 * 1024;

/// How long a copy waits for its provider before it looks whether the app
/// still waits for the video, in milliseconds: a pipe may never end.
const LOOK_MS: libc::c_int = 250;

/// The `Intent` that shows the system's picker with the user's videos, one of
/// them to pick ([`crate::activity::start_for_result`]). Any thread.
pub fn intent<'local>(env: &mut JNIEnv<'local>) -> jni::errors::Result<JObject<'local>> {
    // SAFETY: the signature checked in `java::init`.
    unsafe {
        env.call_static_method_unchecked(
            <&JClass<'_>>::from(java().picked_video.as_obj()),
            java().picked_video_intent,
            ReturnType::Object,
            &[],
        )
    }?
    .l()
}

/// The video the picker answered with (`answer`, its `Intent`), copied, and
/// its duration, zero when the file does not say. The copy has no name and is
/// mapped: it goes with the last holder of the file's bytes, or with the
/// process. Setting `cancelled` ends a copy under way. Runs on any thread but
/// the UI thread, as long as the video takes to come and to be copied.
pub fn prepare(answer: &JObject<'_>, cancelled: &AtomicBool) -> io::Result<(PickedFile, Duration)> {
    crate::with_env(|env| Ok(copied(env, answer, cancelled)))
        .map_err(io::Error::other)
        .flatten()
}

fn copied(
    env: &mut JNIEnv<'_>,
    answer: &JObject<'_>,
    cancelled: &AtomicBool,
) -> io::Result<(PickedFile, Duration)> {
    let source = Source::open(env, answer)?;
    let copy = copy(
        source.fd,
        source.offset,
        source.length,
        &source.directory,
        cancelled,
    );
    let closed = source.close(env);
    let copy = copy?;
    // What came of the video is not all of it.
    if let Some(why) = closed? {
        return Err(io::Error::other(why));
    }
    let measured = measure(env, &copy)
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "it is not a video"))?;
    let data = ImageData::new(Mapped::of(&copy)?);
    let mut file = PickedFile::new(
        source.name.as_str(),
        media_type(&source.name, &data, &measured.mime),
        data,
    );
    file.size = measured.size;
    Ok((file, measured.duration))
}

/// The type of the video `name`: what its name says, as for every picked
/// file, unless that is no video's, then `read`, what the system read of it.
fn media_type(name: &str, bytes: &[u8], read: &str) -> String {
    let named = mime_for_file(name, bytes);
    if !named.starts_with("video/") && read.starts_with("video/") {
        return read.to_owned();
    }
    named.to_owned()
}

/// The picked video as `PickedVideo.java` opened it.
struct Source<'local> {
    name: String,
    /// The open `AssetFileDescriptor`, which holds `fd`.
    file: JObject<'local>,
    fd: RawFd,
    offset: i64,
    /// Negative: to the end.
    length: i64,
    /// Where a copy goes.
    directory: String,
}

impl<'local> Source<'local> {
    fn open(env: &mut JNIEnv<'local>, answer: &JObject<'_>) -> io::Result<Self> {
        let mut open = || -> jni::errors::Result<Result<Self, String>> {
            // SAFETY: the signature checked in `java::init`.
            let opened = unsafe {
                env.call_static_method_unchecked(
                    <&JClass<'_>>::from(java().picked_video.as_obj()),
                    java().picked_video_open,
                    ReturnType::Array,
                    &[JValue::Object(answer).as_jni()],
                )
            }?
            .l()?;
            let opened = JObjectArray::from(opened);
            let name = string_at(env, &opened, 0)?;
            if env.get_array_length(&opened)? < 5 {
                return Ok(Err(name));
            }
            let file = env.get_object_array_element(&opened, 1)?;
            let mut fd = [-1];
            let fds: JIntArray<'_> = env.get_object_array_element(&opened, 2)?.into();
            env.get_int_array_region(&fds, 0, &mut fd)?;
            let mut range = [0, -1];
            let ranges: JLongArray<'_> = env.get_object_array_element(&opened, 3)?.into();
            env.get_long_array_region(&ranges, 0, &mut range)?;
            Ok(Ok(Self {
                name,
                file,
                fd: fd[0],
                offset: range[0],
                length: range[1],
                directory: string_at(env, &opened, 4)?,
            }))
        };
        open().map_err(io::Error::other)?.map_err(io::Error::other)
    }

    /// Closes the file: why its provider could not give all of it, if it
    /// could not.
    fn close(&self, env: &mut JNIEnv<'_>) -> io::Result<Option<String>> {
        // SAFETY: the signature checked in `java::init`.
        let why = unsafe {
            env.call_static_method_unchecked(
                <&JClass<'_>>::from(java().picked_video.as_obj()),
                java().picked_video_close,
                ReturnType::Object,
                &[JValue::Object(&self.file).as_jni()],
            )
        }
        .and_then(|why| why.l())
        .map_err(io::Error::other)?;
        if why.is_null() {
            return Ok(None);
        }
        let why = JString::from(why);
        let why = env.get_string(&why).map_err(io::Error::other)?;
        Ok(Some(why.into()))
    }
}

fn string_at(
    env: &mut JNIEnv<'_>,
    array: &JObjectArray<'_>,
    i: i32,
) -> jni::errors::Result<String> {
    let value: JString<'_> = env.get_object_array_element(array, i)?.into();
    Ok(env.get_string(&value)?.into())
}

/// What the system read of a video.
struct Measured {
    mime: String,
    /// As it shows.
    size: Size<DevicePixels>,
    duration: Duration,
}

/// The video in `file`; `None` when the system finds none in it.
fn measure(env: &mut JNIEnv<'_>, file: &File) -> jni::errors::Result<Option<Measured>> {
    // SAFETY: the signature checked in `java::init`; `file` stays open for
    // the call, which borrows its descriptor.
    let read = unsafe {
        env.call_static_method_unchecked(
            <&JClass<'_>>::from(java().picked_video.as_obj()),
            java().picked_video_measure,
            ReturnType::Array,
            &[JValue::Int(file.as_raw_fd()).as_jni()],
        )
    }?
    .l()?;
    if read.is_null() {
        return Ok(None);
    }
    let read = JObjectArray::from(read);
    let mime = string_at(env, &read, 0)?;
    let numbers: JLongArray<'_> = env.get_object_array_element(&read, 1)?.into();
    let mut out = [0; 3];
    env.get_long_array_region(&numbers, 0, &mut out)?;
    let [width, height, milliseconds] = out;
    let side = |pixels: i64| DevicePixels(i32::try_from(pixels).unwrap_or(i32::MAX));
    Ok(Some(Measured {
        mime,
        size: Size::new(side(width), side(height)),
        duration: Duration::from_millis(u64::try_from(milliseconds).unwrap_or(0)),
    }))
}

/// Copies `length` bytes (negative: all there are) of descriptor `fd` from
/// `offset` to a new file in `directory`, which has no name by the time
/// anything is in it, and returns it to read. The descriptor stays open.
fn copy(
    fd: RawFd,
    offset: i64,
    length: i64,
    directory: impl AsRef<Path>,
    cancelled: &AtomicBool,
) -> io::Result<File> {
    if fd < 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no descriptor"));
    }
    // SAFETY: Java keeps `fd` open until `Source::close`; `ManuallyDrop`
    // never closes it here.
    let source = ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
    let mut source: &File = &source;
    let offset = u64::try_from(offset).unwrap_or(0);
    // A pipe cannot seek: it starts where it is.
    if let Err(error) = source.seek(SeekFrom::Start(offset))
        && offset > 0
    {
        return Err(error);
    }
    let (mut copy, read) = unnamed(directory.as_ref())?;
    let told = u64::try_from(length).ok();
    let mut left = told.unwrap_or(u64::MAX);
    let mut piece = vec![0; PIECE];
    while left > 0 {
        if cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "nobody waits for it",
            ));
        }
        if !readable(fd)? {
            continue;
        }
        let most = usize::try_from(left).map_or(PIECE, |left| left.min(PIECE));
        match source.read(&mut piece[..most]) {
            // Less than told: a video cut off, whose header may still tell
            // all of it.
            Ok(0) if told.is_some() => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(0) => break,
            Ok(read) => {
                copy.write_all(&piece[..read])?;
                left -= read as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(read)
}

/// Whether descriptor `fd` has something to read, its end or an error
/// included, by [`LOOK_MS`].
fn readable(fd: RawFd) -> io::Result<bool> {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one descriptor's entry, there for the call.
    match unsafe { libc::poll(&mut poll, 1, LOOK_MS) } {
        -1 => {
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => Ok(false),
                _ => Err(error),
            }
        }
        ready => Ok(ready > 0),
    }
}

/// A new file in `directory` whose name is gone already: to write, and to
/// read only.
fn unnamed(directory: &Path) -> io::Result<(File, File)> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let path = directory.join(format!(
        "nsh-unnamed-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let write = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    let read = File::open(&path);
    std::fs::remove_file(&path)?;
    Ok((write, read?))
}

/// The bytes of a file, mapped: there as long as this is.
struct Mapped {
    at: NonNull<c_void>,
    length: usize,
}

// SAFETY: the mapping is only read.
unsafe impl Send for Mapped {}
// SAFETY: as above.
unsafe impl Sync for Mapped {}

impl Mapped {
    /// Maps `file`, a file only this process has and nothing writes to any
    /// longer.
    fn of(file: &File) -> io::Result<Self> {
        let length = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
        // SAFETY: a new mapping of an open file.
        let at = unsafe {
            libc::mmap(
                ptr::null_mut(),
                length,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        match NonNull::new(at) {
            Some(at) if at.as_ptr() != libc::MAP_FAILED => Ok(Self { at, length }),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the whole mapping, of a file nothing writes to or shortens.
        unsafe { slice::from_raw_parts(self.at.cast().as_ptr(), self.length) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // The last holder is often a `File` collected on the engine thread,
        // which would wait for the system to give the file's space back: 28 ms
        // for 634 MiB.
        let (at, length) = (self.at.as_ptr() as usize, self.length);
        let unmap = move || {
            // SAFETY: the mapping `of` made, which nothing borrows any longer.
            unsafe { libc::munmap(at as *mut c_void, length) };
        };
        let aside = std::thread::Builder::new().name("nsh-unmap".into());
        if aside.spawn(unmap).is_err() {
            unmap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("nsh-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_copy_has_no_name_and_outlives_its_file() {
        let directory = directory("picked-video");
        let path = directory.join("clip.mp4");
        std::fs::write(&path, b"headera clip").unwrap();
        let file = File::open(&path).unwrap();
        let copied = |offset, length| {
            let copy = copy(
                file.as_raw_fd(),
                offset,
                length,
                &directory,
                &AtomicBool::new(false),
            )
            .unwrap();
            Mapped::of(&copy).unwrap()
        };
        let part = copied(6, 4);
        let whole = copied(0, -1);
        // Still Java's to close.
        assert!(file.metadata().is_ok());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(part.as_ref(), b"a cl");
        assert_eq!(whole.as_ref(), b"headera clip");
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
        std::fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn a_copy_that_ends_early_leaves_nothing() {
        let directory = directory("picked-video-ends");
        let endless = File::open("/dev/zero").unwrap();
        let error = copy(
            endless.as_raw_fd(),
            0,
            -1,
            &directory,
            &AtomicBool::new(true),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(copy(-1, 0, -1, &directory, &AtomicBool::new(false)).is_err());

        // A provider that writes a part and then nothing, its pipe open.
        let (part, mut provider) = io::pipe().unwrap();
        provider.write_all(b"a part").unwrap();
        let cancelled = AtomicBool::new(false);
        let stopped = |length| copy(part.as_raw_fd(), 0, length, &directory, &cancelled);
        std::thread::scope(|scope| {
            let copying = scope.spawn(|| stopped(-1));
            std::thread::sleep(Duration::from_millis(50));
            cancelled.store(true, Ordering::Relaxed);
            let error = copying.join().unwrap().unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        });
        // One that ends before the length it told.
        provider.write_all(b"a part").unwrap();
        drop(provider);
        cancelled.store(false, Ordering::Relaxed);
        assert_eq!(
            stopped(100).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
        std::fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn a_video_has_a_videos_type() {
        assert_eq!(media_type("a.mov", b"clip", "video/mp4"), "video/quicktime");
        assert_eq!(media_type("1000000018", b"clip", "video/mp4"), "video/mp4");
        assert_eq!(
            media_type("a.html", b"clip", "video/x-matroska"),
            "video/x-matroska"
        );
        assert_eq!(media_type("a.mkv", b"clip", ""), "application/octet-stream");
    }
}
