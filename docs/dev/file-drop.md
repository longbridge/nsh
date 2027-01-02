# Native file drop

## Scope

Desktop views accept local files and directories dragged from another app, as
well as web links (`http:` / `https:`) dragged from a browser on AppKit, GTK
and Win32. AppKit, GTK, Win32 and the GPUI backend use the same events and
payload (the GPUI backend delivers local files only for now); Rust applications
need no JavaScript runtime. Ordinary pointer drags and title-bar dragging
retain their existing behavior. The application decides how to consume dropped
files and links.

iOS (`UIDropInteraction`) and Android (`View.DRAG_FLAG_GLOBAL` drags from
another app in split screen or a freeform window) deliver the same events. Their
drags carry no local paths until the drop, so `on_file_drag_enter` reports no
URLs there, and the drop copies each item into the app's temporary directory
and reports those copies' `file:` URLs. Neither platform delivers web links yet
(`links` is empty).

Both also deliver a drag of text (see "Text"). On Android the
surface's drag listener (`FileDrops.java`) takes a text drag that no input took:
the drag of another app in split screen or a freeform window, or the app's own
selected text, which `TextView` drags when held. It reads only the text the drag
carries (an item's text, or its HTML as text), never a content URI.

Android sends a drag's events to the window under it, and a modal is a window of its own, so the surface's
view and each modal's content have a listener (`FileDrops`, `ModalHost.Container`). A drop's point is in the
window it was let go in.

On Android an app may read a dropped file from then on, so another app's drag, like the clipboard
(`ClipboardReads.java`, `InputBox.pasted`), gives only that app's own content: `file:` paths and URIs of
this app's own providers are left out (`ShareReceiver.foreign`), except for the image it copied with
`Clipboard.writeImage` and in a drag that started in the same window with a local state
(`DragEvent.getLocalState`, null for every other drag). A text input leaves them out of a paste and a drop
too, where `TextView` inserts the text of any URI whose provider streams it (`ClipboardReads.textIfRefused`); what
another app's provider or intent throws there ends the paste, not the app (`ClipEditText`).

The web backend hands over contents instead of paths, and also delivers web
links from `text/uri-list` when a drop carries no `Files`. A browser gives a
page only each item's kind and MIME type while a drag hovers (names, contents
and link URLs arrive at the drop, never as local paths), so its events carry
`EventPayload::FileContents`: file item types on entry (with `links` empty),
the read files in `files` or classified web links in `links` at the drop, and
`uris` empty.

## Contract

- `Interactive::on_file_drag_enter(listener)` receives
  `FileDragEvent { uris, mime_types, links, allowed_effects }` for the active drop destination
  (unit listeners still work); `on_file_drag_leave(listener)` receives a unit
  event.
- `Interactive::on_file_drag_over(listener)` receives a `MouseEvent` (the
  position in the destination and in its window, the modifier keys) as the
  drag comes over the destination, moves in it, or a modifier key changes
  while it rests there. It repeats no files: entry told them, and a drag can
  carry thousands. The systems repeat a resting drag's updates (OLE's
  `DragOver`, AppKit's `draggingUpdated:`, UIKit's
  `dropInteraction:sessionDidUpdate:`, the DOM's `dragover`), so each backend
  sends one only when `nsh_core::input::file_drag_moved` says it is new, and
  nothing is read or converted for a destination that does not listen. The
  engine merges them as mouse moves: the latest per frame, and always before
  the event after it (`State::mouse_moves`). Android (`ACTION_DRAG_LOCATION`,
  `FileDrops.over`) and iOS (`dropInteraction:sessionDidUpdate:`) report a
  drag's place with no modifier keys, so `modifiers` is empty there. The GPUI
  backend does not raise it.
- `Interactive::on_file_drop(listener)` receives
  `FileDropEvent { uris, mime_types, page_position, files, links, modifiers }`.
  `modifiers` are the keys held at the release: OLE's `grfKeyState` of
  `Drop` (it has no bit for the Windows key, which is asked of the system)
  and the DOM event's, and on AppKit and GTK, whose drops carry none, the
  state as the drop arrives (GTK holds a drop back until its file list has
  loaded, which it mostly has by then). A promised or converted file keeps the
  keys of its release however long it takes. iOS, Android and the GPUI
  backend report none. The source is never told of a move
  (see "A move or a copy").
  `page_position` is where the files were let go, in the coordinates of a mouse
  event's `page_position` (the root view of the window, in points): a drop
  carries it as `EventPayload::FileDropAt` (or `FileContents` with a point);
  entry carries none. AppKit converts `draggingLocation` (window base
  coordinates) to the flipped event root as its mouse events do; Win32
  converts `IDropTarget::Drop`'s screen pixels with `ScreenToClient` and
  divides by the surface's scale; GTK, UIKit, Android and the browser use the
  drop point their pointer input uses. The GPUI backend sends no point yet.
- `mime_types` is derived from each URL's file name in `nsh-core`
  (`platform::file_mime_type`), when a payload is decoded for Rust or JS: the
  platforms send only URLs, no file is read, and every backend reports the
  same type for a name (`""` when the name says none, as `File.type`). On
  `EventPayload::FileContents`, `FileContents::mime_types` describes `files`
  only, and `nsh-core` prepends the name-derived types of `FileContents::uris`
  when decoding. `uris` stays `file:`-only, preserving spaces and escaped
  filenames. Native code converts the platform's local file list; the app can
  use its existing URL parser to obtain paths. AppKit resolves Finder's file
  reference URLs (`file:///.file/id=…`) to the path's URL
  (`file_drop::local_file_uri`), for drops, pastes and `Clipboard.readFiles`
  alike.
- Web links (`http:` and `https:`) travel in `links` (always present, empty
  when none). Every backend classifies candidate URLs through
  `nsh_core::platform::web_link(&str) -> Option<String>`, which accepts only
  absolute `http:` / `https:` URLs with a non-empty host (at most
  `open_url::MAX_URL_LEN` bytes) and returns the normalized URL; other schemes
  (`javascript:`, `data:`, `ftp:`, `file:` as a link) and relative URLs are
  dropped silently. Plain text that looks like a URL is not a link: backends
  read only URL drag flavours (AppKit `public.url`, Win32
  `UniformResourceLocatorW` / `UniformResourceLocator`, GTK `GdkFileList` /
  `text/x-moz-url`, Web `text/uri-list`), never plain-text flavours.
- Payload choice and per-item rule: local-file-only drags keep their existing
  payloads (`EventPayload::FileDrop` / `EventPayload::FileDropAt`, or
  `EventPayload::FileContents` for contents/promises). Any drag carrying links
  sends `EventPayload::FileContents` on both entry and drop, carrying local
  `uris` (if any), any `files` (and their `mime_types`), `links`, and
  `page_position` on drop (`None` on entry). When one dragged item offers
  several representations, it arrives as a file only: local file URL >
  promised file > inline image data > web link; across separate items, each
  item arrives in its own field in the drag's order. (GTK takes no picture data
  or file promises, so a browser image offered only as file contents arrives as
  its link there; Win32 takes promised files via `CFSTR_FILEDESCRIPTORW`/`A` +
  `CFSTR_FILECONTENTS` — skipping `.url`-only shortcut promises when a web link
  is also offered, as Chromium/Edge emit for dragged links — inline image data
  and local `file:` URLs from `UniformResourceLocatorW`/`A`; on Web and Win32,
  the URL flavour carries no per-item association with files, so a drag
  carrying files delivers files only.) A drag offering only web links is
  accepted by a destination listening to `on_file_drop` (Copy operation), and
  `on_file_drag_enter` reports its `links` (on the Web, browsers hide drag
  data until drop, so entry leaves `links` empty and a `text/uri-list` drop
  with no acceptable link emits `on_file_drag_leave` instead of `on_file_drop`).
  A drag with neither acceptable files nor acceptable links remains refused.
- The native destination is the closest eligible ancestor of the hit view.
  It must listen to FileDrop and be enabled. Native modal roots bound the search.
  Native code answers drag acceptance synchronously from mounted state; it
  never waits for a Rust or JS callback.
- Text inputs are part of the destination around them. AppKit offers a drag
  to the deepest view registered for one of its types, and a text view (a
  text area, the field editor of a focused field) registers for files to
  insert their paths: their drag callbacks (`text_input.rs`) send a drag of
  files or web links to the destination hit testing finds (`file_drop::text_*`),
  and leave text drags, and files or links over an input outside any
  destination, to the text view. GTK's text widgets accept strings only and
  the root's capture-phase controller takes the drop first; Win32 and GPUI
  draw their own editors, so hit testing alone routes the drop there.
- Moving between targets emits leave/enter. Leaving the window, cancelling or
  completing the drop clears the active target. Removal/disablement rejects a
  subsequent drop and releases destination state.
- On the GPUI backend the first enter comes with the platform's first move
  report after the drag enters the window, not with the entry itself: the
  layer that receives the drag appears with the drag's next frame.
- The operation is Copy unless the destination chose another
  (`Interactive::file_drop_effect`, "A move or a copy"). AppKit also takes the generic operation when the
  source offers no copy, as chat apps and similar sources do when they drag
  a picture as image data; such pictures, and promised files, drop as their
  contents (`files`; see "File drag metadata" in `macos.md`). A Link
  drag operation is refused, and a Move one where the destination chose nothing (on AppKit always). Delivery means the user dropped the URI list, not
  that the application accepted or read the files. No transfer starts
  automatically.

## A move or a copy

`file_drop_effect` (`ViewProps::file_drop_effect`) is what the cursor shows over the destination, kept apart from what
the source hears: the app moves files itself, often after a prompt that outlives the drag, so a source told of a move
would delete files that were never moved.

- **Mounted, not asked.** The platform answers each of the system's questions from the mounted prop. An app that follows
  the modifier keys sets the prop from `on_file_drag_over`, and the next question shows it: the systems repeat them while a
  drag rests.
- **`allowed_effects`** is what the source allows of what can be shown. It travels in `FileContents::allowed_effects`, which
  only entry fills and only when a move is among them: every other entry keeps its payload, which decodes as a copy alone.
- **Win32.** `DragEnter` and `DragOver` answer `DROPEFFECT_MOVE` where a move was chosen or is all the source allows.
  `Drop` answers Copy, or None to a source that allows no copy, and after a move was shown it sets
  `CFSTR_PERFORMEDDROPEFFECT` to None in the source's data: an
  [optimized move](https://learn.microsoft.com/en-us/windows/win32/shell/datascenarios#handling-optimized-move-operations).
  A destination that chose either effect takes a source that only moves, whatever it shows, to the end of the drag:
  refusing it while Ctrl is held would end the hover, and the key's release would never be heard.
- **AppKit** has one answer for both, so a move is told as `NSDragOperation::Generic`, whose cursor is a move's, and only
  while the source's mask has it. The mask follows the modifier keys and AppKit does not check an answer against it, so it
  is read at every question. `Move` is never answered, and a source that allows nothing else stays refused.
- **Elsewhere** the cursor shows a copy: on Wayland the action selected at the release is the result, and a browser's page
  cannot remove the original.

## Text

iOS, Android, AppKit, GTK, Win32 and the web deliver a drag of text as
`EventKind::TextDrop` (`TextDrop`: the text, its HTML when the drag has some,
and the point). Only Rust components listen: `RichEditor` inserts it where it
was let go, its HTML cleaned as a paste's is. The GPUI backend does
not deliver it yet.

- **Where it goes.** The closest view around the point that listens and is
  enabled (`DISABLED_OFF` has `TextDrop`). A text input or a web view on the way keeps the
  drag: GTK's text widgets and the browser's fields insert it themselves, and
  the editors Win32 draws take none.
- **Files are never text.** File managers offer their files' paths as text
  too. A drag that lists files is refused by a view that takes only text. On
  GTK a `text/uri-list` counts as files unless `text/x-moz-url`, which
  Chromium and Firefox add for a link, is beside it.
- **Links.** Browsers drag a link with its text and HTML. A view around the
  point that takes links (`on_file_drop`) gets the link; otherwise the text
  goes to the view that takes text, where its HTML keeps it a link. Win32
  does the same with a picture that has text beside it.
- **Where it would go.** The view that takes the text hears
  `FileDragOver` as the drag moves in it and `FileDragLeave` when the drag
  leaves, is cancelled or drops, if it listens; it never hears
  `FileDragEnter`, which reports files. `RichEditor` shows its drop cursor
  there. iOS and Android do not send the two for text.
- **Formats.** AppKit registers for `NSPasteboardTypeString` only while a view
  takes text, and reads what a paste of the same pasteboard reads
  (`system::pasted_text`). GTK reads `text/plain;charset=utf-8`, `text/plain` and
  `text/html` with a `GtkDropTargetAsync` of its own, as a `GtkDropTarget`
  reads one type of a drag; it is there only while a view takes text, and is added
  after the `GtkDropTarget`: GTK asks the last one added first, and a
  `GtkDropTarget` ends every drop of its formats, taken or not. Win32
  reads `CF_UNICODETEXT`, else `CF_TEXT`, and `HTML Format`. The web reads
  `text/plain` and `text/html`.
- **Nothing is read before the drop**; only the names of the formats are
  looked at. Another app wrote the data: GTK and Win32 read each format up
  to `MAX_PICKED_FILE_BYTES`, leave out one past it, and replace what does not
  decode.
- **The operation is Copy**, as for files: the source keeps its text. Where a
  Wayland compositor has already chosen Move, GTK takes the text and ends the
  drop with no action, so the source deletes nothing, also when the view put
  none of it in. A selection
  dragged within `RichEditor` is a pointer drag of its own, not a system
  drag, and still moves.

## Implementation sequence

1. Add appended event kinds, a typed payload and Rust callbacks. Keep JS
   declaration/payload conversion and Android event numbering synchronized.
   Verify typed delivery, wrong payload rejection and disabled listeners.
2. Add native destination handling in AppKit, GTK and Win32. Reuse each
   platform's hit testing and modal boundaries; keep file lists off pointer
   move paths. Verify nested targets and target removal.
3. Add Rust/TS examples and matching English/Chinese documentation. Run core,
   engine and workspace checks plus native builds and runtime drag exercises.
   Compare counter trace item counts before/after.
4. Open an upstream PR with every public API and exhaustive-match break listed.
   Omasend continues to use upstream main until this capability is merged.

## Acceptance

Drop one file, several files, directories and filenames containing spaces and
non-ASCII characters. Verify disabled targets, nested targets, modal isolation,
window exit/re-entry and cancellation. Verify that Rust callbacks receive the
same URI list as JS callbacks. AppKit, GTK and Win32 runtime evidence is required
before claiming cross-platform completion; off-platform empty-crate builds do
not count as native validation.

## Current evidence

The shared core and JS protocol tests pass (393 tests); the AppKit crate passes
46 unit tests and two doctests with JavaScript disabled, including local URL
filtering and first/last destination registration. AppKit compilation and strict
Clippy pass. The AppKit destination callbacks are implemented, but a real Finder
drag and native target switching have not been exercised. GTK destination
handling now uses a typed GdkFileList controller, the existing hit testing and
first/last-listener registration. It has not been compiled or exercised on Linux;
no additional tests were run at the user's request. Win32 now implements an OLE
IDropTarget with CF_HDROP delivery, screen-to-client coordinates, modal-bounded
hit testing and destination revocation. It has not been compiled or exercised
on Windows. The Rust gallery includes a file-drop destination, and matching
English/Chinese View reference pages show Rust and TSX callbacks. The new example
has not been compiled or exercised. Complete workspace/platform checks, native
drag exercises and trace comparison remain outstanding. This branch is not ready to merge or consume in Omasend.

The GPUI backend passes its unit tests, including a simulated drag that moves
between nested destinations, leaves the window and drops where nothing listens.
A real Finder drag into a GPUI application was exercised on macOS; real drags
into the GPUI backend on Linux and Windows have not been exercised.
