//! A `<Video>`'s `blob:` URL or `data:` URI: players open neither, so the
//! bytes go to a temporary file ([`super::temp_media`]) off the engine
//! thread, and the platform gets that file's path.
//!
//! `nsh-js` hands a `blob:` URL over as a [`Prop::Source`] with its bytes,
//! the URI being the URL followed by [`TYPE`] and the blob's media type.

use std::{rc::Rc, sync::Arc};

use rustc_hash::FxHashMap;

use super::{
    Core, Key, dirty,
    temp_media::{self, Session, TempFile},
};
use crate::{
    Command, EventKind, EventPayload, NativeProp, NativeProps, NodeId, PayloadValue, Prop,
    WebSource,
    element::task::{self, Action},
    image::ImageData,
};

/// Ends the URL in the URI of a blob's source.
const TYPE: &str = "#nsh-type=";

#[derive(Default)]
pub(super) struct Videos {
    session: Option<Arc<Session>>,
    /// The last file asked for: a `NodeId` may be another node's by the
    /// time its file is written.
    serial: u64,
    nodes: FxHashMap<NodeId, Video>,
}

struct Video {
    origin: Origin,
    state: State,
}

#[derive(PartialEq)]
enum Origin {
    Blob(Arc<str>),
    Data(Arc<str>),
}

enum State {
    Writing { serial: u64, seek: Option<Command> },
    Ready { _file: TempFile },
    Failed,
}

/// The bytes a file is written from.
enum Bytes {
    Blob { data: ImageData, mime: String },
    Data(Arc<str>),
}

/// Why a file was not written: the `onError`'s `message` and `code`.
type Failure = (String, Option<&'static str>);

/// A file written off the engine thread, or why not.
pub(crate) struct VideoWritten {
    id: NodeId,
    serial: u64,
    result: Result<TempFile, Failure>,
}

fn is_data_uri(uri: &str) -> bool {
    uri.get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}

fn write(session: &Arc<Session>, bytes: Bytes) -> Result<TempFile, Failure> {
    let decoded;
    let (mime, data): (&str, &[u8]) = match &bytes {
        Bytes::Blob { data, mime } => (mime, data.bytes()),
        Bytes::Data(uri) => {
            let (mime, data) = crate::image::decode_data(&uri[5..])
                .map_err(|e| (format!("the video's source does not decode: {e}"), None))?;
            decoded = data;
            (mime, &decoded)
        }
    };
    session
        .write(temp_media::extension(mime, data), data)
        .map_err(|e| {
            (
                format!("cannot write the video to a temporary file: {e}"),
                crate::element::io_code(&e),
            )
        })
}

impl<M: crate::TextEngine> Core<M> {
    /// Takes over a source prop of video `key` that needs a file (`None`);
    /// gives back the prop to apply otherwise, dropping the file the video
    /// had.
    pub(super) fn video_source(&mut self, key: Key, prop: Prop) -> Option<Prop> {
        let id = self.nodes[key as usize].id;
        let current = self.videos.nodes.get(&id).map(|v| &v.origin);
        let (origin, bytes) = match &prop {
            Prop::Source(Some(source)) if let Some(data) = &source.data => {
                let (url, mime) = source.uri.rsplit_once(TYPE).unwrap_or((&source.uri, ""));
                let bytes = Bytes::Blob {
                    data: data.clone(),
                    mime: mime.to_owned(),
                };
                (Origin::Blob(url.into()), bytes)
            }
            // Refused (`check_prop`): the video has no source.
            Prop::Source(_) => {
                self.videos.nodes.remove(&id);
                return Some(Prop::Native(NativeProp::Src(None)));
            }
            Prop::Native(NativeProp::Src(Some(uri)) | NativeProp::Source(WebSource::Uri(uri))) => {
                if is_data_uri(uri) {
                    (Origin::Data(uri.clone()), Bytes::Data(uri.clone()))
                } else if matches!(current, Some(Origin::Blob(url)) if url == uri) {
                    // Set again after it was revoked: its bytes are here.
                    return None;
                } else {
                    self.videos.nodes.remove(&id);
                    return Some(prop);
                }
            }
            Prop::Native(NativeProp::Src(None) | NativeProp::Source(_)) => {
                self.videos.nodes.remove(&id);
                return Some(prop);
            }
            _ => return Some(prop),
        };
        if current != Some(&origin) {
            self.write_video(id, origin, bytes);
            self.set_video_path(key, None);
        }
        None
    }

    fn write_video(&mut self, id: NodeId, origin: Origin, bytes: Bytes) {
        self.videos.serial += 1;
        let serial = self.videos.serial;
        let state = State::Writing { serial, seek: None };
        self.videos.nodes.insert(id, Video { origin, state });
        let session = self
            .videos
            .session
            .get_or_insert_with(|| Session::new(temp_media::root()))
            .clone();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let job = move || {
            let result = write(&session, bytes);
            // Before the send: the core's drop then removes the session at once.
            drop(session);
            // A result nothing receives is dropped, and its file with it.
            drop(sender.send(result));
        };
        match self.components.executor.runtime() {
            Some(runtime) => drop(runtime.spawn_blocking(job)),
            // A core driven without a runtime (tests).
            None => {
                if let Err(err) = std::thread::Builder::new()
                    .name("nsh-media".into())
                    .spawn(job)
                {
                    log::warn!("media: cannot start a thread: {err}");
                }
            }
        }
        let executor = Rc::downgrade(&self.components.executor);
        task::spawn_raw(
            &self.components.executor,
            crate::ROOT_ID,
            Box::pin(async move {
                let result = receiver
                    .await
                    .unwrap_or_else(|_| Err(("the video was not written".into(), None)));
                if let Some(executor) = executor.upgrade() {
                    executor.act(Action::VideoWritten(VideoWritten { id, serial, result }));
                }
            }),
        );
    }

    fn set_video_path(&mut self, key: Key, path: Option<Arc<str>>) {
        let rare = self.nodes[key as usize].rare.as_deref_mut();
        if let Some(NativeProps::Video(props)) = rare.and_then(|r| r.control.as_deref_mut())
            && props.source != path
        {
            props.source = path;
            self.mark(key, dirty::NATIVE);
        }
    }

    pub(super) fn video_written(&mut self, written: VideoWritten) {
        let VideoWritten { id, serial, result } = written;
        let Ok(key) = self.key(id) else {
            return;
        };
        let Some(video) = self.videos.nodes.get_mut(&id) else {
            return;
        };
        let State::Writing {
            serial: wanted,
            seek,
        } = &mut video.state
        else {
            return;
        };
        if *wanted != serial {
            return;
        }
        let seek = seek.take();
        let result = result.and_then(|file| match file.path().to_str() {
            Some(path) => Ok((Arc::<str>::from(path), file)),
            None => Err(("the temporary file's path is not UTF-8".into(), None)),
        });
        match result {
            Ok((path, file)) => {
                video.state = State::Ready { _file: file };
                self.set_video_path(key, Some(path));
                // Commands go out after the props of their commit.
                self.commands.extend(seek.map(|seek| (id, seek)));
            }
            Err((message, code)) => {
                video.state = State::Failed;
                log::warn!(target: "js", "{message}");
                let mut fields = vec![("message", PayloadValue::Str(message))];
                fields.extend(code.map(|c| ("code", PayloadValue::Str(c.into()))));
                self.events.push(crate::element::JsEvent::Event(
                    id,
                    EventKind::Error,
                    EventPayload::Map(fields),
                ));
            }
        }
    }

    /// Keeps a seek of video `key` while its file is written, the last one:
    /// the player has no source to seek in yet.
    pub(super) fn hold_seek(&mut self, key: Key, command: &Command) -> bool {
        if !matches!(command, Command::Seek(_)) {
            return false;
        }
        let id = self.nodes[key as usize].id;
        match self.videos.nodes.get_mut(&id).map(|v| &mut v.state) {
            Some(State::Writing { seek, .. }) => {
                *seek = Some(command.clone());
                true
            }
            _ => false,
        }
    }

    /// How many files were asked for.
    #[cfg(test)]
    pub(super) fn videos_written(&self) -> u64 {
        self.videos.serial
    }

    /// Video `id` went: so does its file.
    pub(super) fn release_video(&mut self, id: NodeId) {
        self.videos.nodes.remove(&id);
    }
}
