//! What becomes of a `Sound`'s plays when its object goes: they end with
//! `dispose()`, and are heard to their end when nothing refers to it any
//! more or what loaded it unmounts.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use crossbeam_channel::{Receiver, Sender};
use nsh_core::{
    MountBatch, MountItem,
    audio::{AudioBackend, AudioCommand, AudioError, AudioEvent, AudioSink},
};
use nsh_engine::{Engine, Environment};

use crate::{ChannelSink, components::app_config};

/// The sounds loaded, by id and name, and what was asked of them.
type Heard = (Vec<(u32, char)>, Vec<String>);

/// Decodes anything as a second of sound, and records what it is asked of
/// which sound (`play a`: the last byte of the sound's file).
#[derive(Default)]
struct Speaker(Mutex<Heard>);

impl Speaker {
    fn log(&self) -> Vec<String> {
        self.0.lock().unwrap().1.clone()
    }
}

impl AudioBackend for Speaker {
    fn command(&self, command: AudioCommand, events: &AudioSink) {
        let id = command.id();
        let mut speaker = self.0.lock().unwrap();
        let what = match command {
            AudioCommand::Load { bytes, .. } => {
                speaker.0.push((id, char::from(*bytes.last().unwrap())));
                events.send(AudioEvent::Loaded {
                    duration: Duration::from_secs(1),
                    bytes: 48_000,
                    truncated: false,
                });
                return;
            }
            AudioCommand::Play { .. } => "play",
            AudioCommand::Stop { .. } => "stop",
            AudioCommand::Unload { .. } => "unload",
            other => panic!("{other:?}"),
        };
        let name = speaker.0.iter().find(|(of, _)| *of == id).unwrap().1;
        speaker.1.push(format!("{what} {name}"));
    }
}

const APP: &str = r#"import { cleanup, mount, signal, Sound, Text, View } from "nsh";

const file = (name: string) => new TextEncoder().encode(`RIFF    WAVE${name}`);
const open = signal(true);

// Its object goes as soon as it plays.
const forgotten = () => Sound.load(file("a")).then((s) => s.play());

// What loaded them goes while they play: one goes on, one is stopped by the
// owner's cleanup (which runs after the load's), one is disposed later.
let kept: Sound;
function Notice() {
  let stopped: Sound;
  cleanup(() => stopped.stop());
  Promise.all(["b", "g", "h"].map((name) => Sound.load(file(name)))).then(([b, g, h]) => {
    b.play();
    (stopped = g).play();
    (kept = h).play();
    open.set(false);
    void run();
  });
  return <Text>notice</Text>;
}

async function run() {
  kept.play(); // Freed: nothing.
  kept.dispose();
  await forgotten();
  const c = await Sound.load(file("c"));
  c.play();
  c.dispose();
  // Another holds the source: its plays are that one's too.
  const d = await Sound.load(file("d"));
  const same = await Sound.load(file("d"));
  d.play();
  d.dispose();
  const e = await Sound.load(file("e"));
  e.play();
  e.stop();
  e.dispose();
  same.play();
  // Never played.
  (await Sound.load(file("f"))).dispose();
}

mount(() => (
  <View>
    <If when={open()} else={<Text>gone</Text>}>
      <Notice />
    </If>
  </View>
));
"#;

#[test]
fn only_dispose_cuts_a_sound_off() {
    let speaker = Arc::new(Speaker::default());
    // Stands still: a sound let go plays on.
    let clock = nsh_core::time::Clock::manual(std::time::SystemTime::now());
    let mut config = app_config(
        APP,
        Environment::default(),
        Some(r#"{ "audio": true }"#),
        None,
    );
    config.audio = Some(speaker.clone());
    config.clock = clock;
    let (tx, _rx) = crossbeam_channel::unbounded();
    let _engine = Engine::start(config, || nsh_core::ApproxTextEngine, ChannelSink(tx)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !speaker.log().iter().any(|line| line == "unload f")
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        speaker.log(),
        [
            "play b", "play g", "play h", "unload g", "unload h", "play a", "play c", "unload c",
            "play d", "play e", "stop e", "unload e", "play d", "unload f",
        ]
    );
}

/// Async player backend controlled directly by the test so every command/event
/// interleaving is deterministic.
struct AsyncPlayerBackend {
    tx: Sender<(u32, String)>,
    sinks: Mutex<HashMap<u32, AudioSink>>,
    log: Mutex<Vec<String>>,
}

impl AsyncPlayerBackend {
    fn new() -> (Arc<Self>, Receiver<(u32, String)>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        (
            Arc::new(Self {
                tx,
                sinks: Mutex::default(),
                log: Mutex::default(),
            }),
            rx,
        )
    }

    fn emit(&self, id: u32, event: AudioEvent) {
        let sink = self
            .sinks
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .expect("player sink must be registered");
        sink.send(event);
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl AudioBackend for AsyncPlayerBackend {
    fn command(&self, command: AudioCommand, events: &AudioSink) {
        let id = command.id();
        self.sinks
            .lock()
            .unwrap()
            .entry(id)
            .or_insert_with(|| events.clone());
        let label = match &command {
            AudioCommand::Open { src, .. } => format!("open {src}"),
            AudioCommand::Preload { .. } => "preload".into(),
            AudioCommand::Resume { .. } => "resume".into(),
            AudioCommand::Pause { .. } => "pause".into(),
            AudioCommand::Seek { position, .. } => format!("seek {}", position.as_secs()),
            AudioCommand::Set { .. } => "set".into(),
            AudioCommand::Close { .. } => "close".into(),
            other => format!("{other:?}"),
        };
        self.log.lock().unwrap().push(label.clone());
        let _ = self.tx.send((id, label));
    }
}

type PlayerHarness = (
    Engine,
    Arc<AsyncPlayerBackend>,
    Receiver<(u32, String)>,
    Receiver<MountBatch>,
);

fn start_player_app(app: &str) -> PlayerHarness {
    let (backend, cmd_rx) = AsyncPlayerBackend::new();
    let mut config = app_config(
        app,
        Environment::default(),
        Some(r#"{ "audio": true, "network": { "hosts": ["example.com"] } }"#),
        None,
    );
    config.audio = Some(backend.clone());
    let (tx, mount_rx) = crossbeam_channel::unbounded();
    let engine = Engine::start(config, || nsh_core::ApproxTextEngine, ChannelSink(tx)).unwrap();
    (engine, backend, cmd_rx, mount_rx)
}

fn next_cmd(cmd_rx: &Receiver<(u32, String)>) -> (u32, String) {
    cmd_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for AudioCommand")
}

fn wait_for_text(mount_rx: &Receiver<MountBatch>, prefix: &str) -> String {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for text `{prefix}`"
        );
        let batch = mount_rx
            .recv_timeout(remaining)
            .expect("timed out waiting for mount batch");
        for item in batch.items {
            if let MountItem::Text { text, .. } = item
                && text.text.starts_with(prefix)
            {
                return text.text.clone();
            }
        }
    }
}

#[test]
fn player_pause_during_loading_rejects_with_abort_error_and_recovers() {
    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");
const player = new AudioPlayer("https://example.com/slow.m4a");
const errors: string[] = [];
let sLoading = "";
let sPaused = "";
let p1: Promise<void> | null = null;
player.on("error", (e) => errors.push(e.code));
player.on("buffer", async (b) => {
  if (!b.buffering || !p1) return;
  const pending = p1;
  p1 = null;
  player.pause();
  sPaused = player.state;
  let rejected = "";
  try {
    await pending;
    rejected = "resolved";
  } catch (err: any) {
    rejected = `${err?.name}:${err?.code}`;
  }
  const p2 = player.play();
  const sLoading2 = player.state;
  await p2;
  const sPlaying = player.state;
  status.set(`DONE:${sLoading}|${sPaused}|${rejected}|${errors.length}|${sLoading2}|${sPlaying}`);
});
player.on("load", () => {
  p1 = player.play();
  sLoading = player.state;
});
player.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (_engine, backend, cmd_rx, mount_rx) = start_player_app(APP);
    let (id, cmd) = next_cmd(&cmd_rx);
    assert_eq!(cmd, "open https://example.com/slow.m4a");
    assert_eq!(next_cmd(&cmd_rx), (id, "preload".into()));
    backend.emit(
        id,
        AudioEvent::Load {
            duration: Some(Duration::from_secs(60)),
        },
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    // Trigger pause in a subsequent turn while the backend is actively loading.
    backend.emit(id, AudioEvent::Buffer { buffering: true });
    assert_eq!(next_cmd(&cmd_rx), (id, "pause".into()));
    backend.emit(id, AudioEvent::Paused);
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Playing);
    assert_eq!(
        wait_for_text(&mount_rx, "DONE:"),
        "DONE:loading|paused|AbortError:ABORT_ERR|0|loading|playing"
    );
}

#[test]
fn player_same_turn_toggle_and_seek_after_pause_isolate_generations() {
    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");

// 1. Pre-open same-turn play -> pause -> play.
const pre = new AudioPlayer("https://example.com/pre.m4a");
const pre1 = pre.play();
pre.pause();
const pre2 = pre.play();

// 2. Post-open multi-turn play -> pause -> play (isolating stale Playing and
//    Paused ack), then same-turn pause -> seek(0) -> play.
const post = new AudioPlayer("https://example.com/post.m4a");
let preErr = "";
let b1: Promise<void> | null = null;
let b1Err = "";
let post2Resolved = false;
const progressChecks: string[] = [];

post.on("buffer", async (b) => {
  if (!b.buffering || !b1) return;
  const pending = b1;
  b1 = null;
  post.pause();
  b1Err = await pending.then(
    () => "resolved",
    (e: any) => `${e?.name}:${e?.code}`,
  );
});

post.on("progress", async (p) => {
  if (p.currentTime === 9) {
    // Next turn while Paused ack is still in flight: start generation 2.
    const b2 = post.play();
    b2.then(() => {
      post2Resolved = true;
    });
    await b2;
    const afterB2 = post.state;
    post.pause();
    post.seek(0);
    const b3 = post.play();
    await b3;
    status.set(
      `DONE:${preErr}|${pre.state}|${b1Err}|${afterB2}|${post.state}|${post.currentTime}|${progressChecks.join(",")}`,
    );
    return;
  }
  const entry = `${p.currentTime}:${post.state}:${post2Resolved}`;
  progressChecks.push(entry);
  if (p.currentTime === 1) {
    status.set(`STEP1:${entry}`);
  } else if (p.currentTime === 2) {
    status.set(`STEP2:${entry}`);
  }
});

post.on("load", async () => {
  preErr = await pre1.then(
    () => "resolved",
    (e: any) => `${e?.name}:${e?.code}`,
  );
  await pre2;
  b1 = post.play();
});
post.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (_engine, backend, cmd_rx, mount_rx) = start_player_app(APP);
    let mut pre_id = None;
    let mut post_id = None;
    let mut pre_cmds = Vec::new();
    let mut post_cmds = Vec::new();
    while pre_cmds.len() < 2 || post_cmds.len() < 2 {
        let (id, cmd) = next_cmd(&cmd_rx);
        if cmd == "open https://example.com/pre.m4a" {
            pre_id = Some(id);
            pre_cmds.push(cmd);
        } else if cmd == "open https://example.com/post.m4a" {
            post_id = Some(id);
            post_cmds.push(cmd);
        } else if Some(id) == pre_id {
            pre_cmds.push(cmd);
        } else if Some(id) == post_id {
            post_cmds.push(cmd);
        }
    }
    let pre_id = pre_id.unwrap();
    let post_id = post_id.unwrap();
    // Pre-open play -> pause -> play strips redundant Preload and dispatches Resume directly (no Pause).
    assert_eq!(pre_cmds, ["open https://example.com/pre.m4a", "resume"]);
    assert_eq!(post_cmds, ["open https://example.com/post.m4a", "preload"]);

    backend.emit(pre_id, AudioEvent::Playing);
    backend.emit(
        post_id,
        AudioEvent::Load {
            duration: Some(Duration::from_secs(60)),
        },
    );

    assert_eq!(next_cmd(&cmd_rx), (post_id, "resume".into()));
    backend.emit(post_id, AudioEvent::Buffer { buffering: true });
    assert_eq!(next_cmd(&cmd_rx), (post_id, "pause".into()));
    // Trigger generation-2 play() in the next turn before Paused ack arrives.
    backend.emit(
        post_id,
        AudioEvent::Progress {
            position: Duration::from_secs(9),
            duration: None,
        },
    );

    // Stale Playing from b1 must NOT resolve b2, flip state to playing, or
    // release the pause barrier for generation-2 resume.
    backend.emit(post_id, AudioEvent::Playing);
    backend.emit(
        post_id,
        AudioEvent::Progress {
            position: Duration::from_secs(1),
            duration: None,
        },
    );
    assert_eq!(wait_for_text(&mount_rx, "STEP1:"), "STEP1:1:loading:false");
    assert!(
        cmd_rx.try_recv().is_err(),
        "generation-2 resume must stay held until Paused ack settles"
    );
    // Pause ack releases the held generation-2 resume without aborting b2.
    backend.emit(post_id, AudioEvent::Paused);
    assert_eq!(next_cmd(&cmd_rx), (post_id, "resume".into()));
    backend.emit(
        post_id,
        AudioEvent::Progress {
            position: Duration::from_secs(2),
            duration: None,
        },
    );
    assert_eq!(wait_for_text(&mount_rx, "STEP2:"), "STEP2:2:loading:false");
    // Playing for b2 resolves b2.
    backend.emit(post_id, AudioEvent::Playing);

    // Same-turn pause -> seek(0) -> play while already playing coalesces away
    // redundant Pause+Resume and dispatches seek(0) directly.
    assert_eq!(next_cmd(&cmd_rx), (post_id, "seek 0".into()));
    assert_eq!(
        wait_for_text(&mount_rx, "DONE:"),
        "DONE:AbortError:ABORT_ERR|playing|AbortError:ABORT_ERR|playing|playing|0|1:loading:false,2:loading:false"
    );
}

#[test]
fn player_unsolicited_pause_during_loading_rejects_play_with_abort_error() {
    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");
const player = new AudioPlayer("https://example.com/os-pause.m4a");
const errors: string[] = [];
player.on("error", (e) => errors.push(e.code));
player.on("load", async () => {
  const p = player.play();
  let rejected = "";
  try {
    await p;
    rejected = "resolved";
  } catch (err: any) {
    rejected = `${err?.name}:${err?.code}`;
  }
  status.set(`DONE:${rejected}|${player.state}|${errors.length}`);
});
player.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (_engine, backend, cmd_rx, mount_rx) = start_player_app(APP);
    let (id, cmd) = next_cmd(&cmd_rx);
    assert_eq!(cmd, "open https://example.com/os-pause.m4a");
    assert_eq!(next_cmd(&cmd_rx), (id, "preload".into()));
    backend.emit(
        id,
        AudioEvent::Load {
            duration: Some(Duration::from_secs(30)),
        },
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Paused);
    assert_eq!(
        wait_for_text(&mount_rx, "DONE:"),
        "DONE:AbortError:ABORT_ERR|paused|0"
    );
    assert!(!backend.log().iter().any(|c| c == "pause"));
}

#[test]
fn player_pause_on_idle_and_ended_keeps_state_unchanged() {
    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");
const player = new AudioPlayer("https://example.com/ended.m4a");
player.pause();
const sIdleBefore = player.state;
let sIdleAfterLoad = "";
player.on("end", () => {
  player.pause();
  status.set(`DONE:${sIdleBefore}|${sIdleAfterLoad}|${player.state}`);
});
player.on("load", async () => {
  player.pause();
  sIdleAfterLoad = player.state;
  await player.play();
});
player.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (_engine, backend, cmd_rx, mount_rx) = start_player_app(APP);
    let (id, cmd) = next_cmd(&cmd_rx);
    assert_eq!(cmd, "open https://example.com/ended.m4a");
    assert_eq!(next_cmd(&cmd_rx), (id, "preload".into()));
    backend.emit(
        id,
        AudioEvent::Load {
            duration: Some(Duration::from_secs(10)),
        },
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Playing);
    backend.emit(id, AudioEvent::Ended);
    assert_eq!(wait_for_text(&mount_rx, "DONE:"), "DONE:idle|idle|ended");
    assert!(!backend.log().iter().any(|c| c == "pause"));
}

#[test]
fn player_play_while_already_playing_resolves_and_does_not_block_ended() {
    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");
const player = new AudioPlayer("https://example.com/dup-play.m4a");
let ended = 0;
let secondResolved = false;
player.on("end", () => {
  ended += 1;
  status.set(`DONE:${secondResolved}|${ended}|${player.state}|${player.duration}|${player.currentTime}`);
});
player.on("load", async () => {
  await player.play();
  // Read getters (triggering State::sync() with run()'s saved waker) and call
  // play() again while already playing.
  const before = `${player.state}:${player.duration}:${player.currentTime}`;
  await player.play();
  secondResolved = before === "playing:10:0";
  status.set(`PLAYING:${secondResolved}`);
});
player.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (_engine, backend, cmd_rx, mount_rx) = start_player_app(APP);
    let (id, cmd) = next_cmd(&cmd_rx);
    assert_eq!(cmd, "open https://example.com/dup-play.m4a");
    assert_eq!(next_cmd(&cmd_rx), (id, "preload".into()));
    backend.emit(
        id,
        AudioEvent::Load {
            duration: Some(Duration::from_secs(10)),
        },
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Playing);
    // Second play() must resolve immediately without sending a second Resume,
    // and State::sync() must preserve run()'s waker so the later Ended wakes it.
    assert_eq!(wait_for_text(&mount_rx, "PLAYING:"), "PLAYING:true");
    backend.emit(id, AudioEvent::Ended);
    assert_eq!(wait_for_text(&mount_rx, "DONE:"), "DONE:true|1|ended|10|10");
    let resume_count = backend
        .log()
        .iter()
        .filter(|c| c.as_str() == "resume")
        .count();
    assert_eq!(
        resume_count, 1,
        "redundant Resume must not be sent while playing"
    );
}

#[test]
fn player_failed_in_flight_before_pause_and_retry_play_recovers() {
    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");
const player = new AudioPlayer("https://example.com/retry-fail.m4a");
const errors: string[] = [];
let p1: Promise<void> | null = null;
let p1Result = "";
player.on("error", (e) => errors.push(e.code));
player.on("buffer", async (b) => {
  if (!b.buffering || !p1) return;
  const pending = p1;
  p1 = null;
  player.pause();
  p1Result = await pending.then(
    () => "resolved",
    (err: any) => `${err?.name}:${err?.code}`,
  );
});
player.on("progress", async (p) => {
  if (p.currentTime === 1) {
    status.set(`AFTER_FAIL:${player.state}`);
    return;
  }
  const p2 = player.play();
  status.set(`QUEUED:${player.state}`);
  let p2Result = "ok";
  try {
    await p2;
  } catch (err: any) {
    p2Result = `${err?.name}:${err?.code}`;
  }
  status.set(`DONE:${p1Result}|${p2Result}|${player.state}|${errors.length}`);
});
player.on("load", () => {
  p1 = player.play();
});
player.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (_engine, backend, cmd_rx, mount_rx) = start_player_app(APP);
    let (id, cmd) = next_cmd(&cmd_rx);
    assert_eq!(cmd, "open https://example.com/retry-fail.m4a");
    assert_eq!(next_cmd(&cmd_rx), (id, "preload".into()));
    backend.emit(
        id,
        AudioEvent::Load {
            duration: Some(Duration::from_secs(20)),
        },
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Buffer { buffering: true });
    assert_eq!(next_cmd(&cmd_rx), (id, "pause".into()));
    backend.emit(
        id,
        AudioEvent::Progress {
            position: Duration::ZERO,
            duration: None,
        },
    );
    assert_eq!(wait_for_text(&mount_rx, "QUEUED:"), "QUEUED:loading");
    assert!(
        cmd_rx.try_recv().is_err(),
        "generation-2 resume must stay held until Pause ack/failure settles"
    );
    // Generation-1 Failed arrives before Pause_1's Paused ack: generation-2
    // resume MUST stay held behind pending_pauses == 1 across Failed.
    backend.emit(
        id,
        AudioEvent::Failed {
            error: AudioError::Network,
            message: "stale failure".into(),
        },
    );
    backend.emit(
        id,
        AudioEvent::Progress {
            position: Duration::from_secs(1),
            duration: None,
        },
    );
    assert_eq!(
        wait_for_text(&mount_rx, "AFTER_FAIL:"),
        "AFTER_FAIL:loading"
    );
    assert!(
        cmd_rx.try_recv().is_err(),
        "generation-2 resume must stay held across Failed until Paused ack settles"
    );
    // Pause_1's Paused ack releases pending_pauses (1 -> 0) and flushes
    // generation-2 resume, followed by Playing on retry.
    backend.emit(id, AudioEvent::Paused);
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Playing);
    assert_eq!(
        wait_for_text(&mount_rx, "DONE:"),
        "DONE:AbortError:ABORT_ERR|ok|playing|0"
    );
}

#[test]
fn player_open_refusal_and_dispose_mid_pause_settle_pending_plays() {
    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");

// (a) Core open refusal: `file:` passes JS AudioPlayer constructor (`granted`
// checks `http(s)`), then Core refuses `media_source` with `AudioError::NotAllowed`
// and immediately closes the event sink (EOF).
const denied = new AudioPlayer("file:///denied/x.m4a");
const deniedErrors: string[] = [];
denied.on("error", (e) => deniedErrors.push(e.code));
const d1 = denied.play();

// (b) `dispose()` mid-flight while `pending_pauses == 1` (`pause` sent, no
// `Paused` ack yet) and a generation-2 `play()` is waiting in `queued`.
const live = new AudioPlayer("https://example.com/dispose-mid-pause.m4a");
let p1: Promise<void> | null = null;
let p1Err = "";
let p2: Promise<void> | null = null;
let d1Code = "";
let d2Code = "";
let deniedState = "";

live.on("load", async () => {
  d1Code = await d1.then(
    () => "resolved",
    (e: any) => String(e?.code ?? e?.message),
  );
  d2Code = await denied.play().then(
    () => "resolved",
    (e: any) => String(e?.code ?? e?.message),
  );
  deniedState = denied.state;
  p1 = live.play();
});

live.on("buffer", async (b) => {
  if (!b.buffering || !p1) return;
  const pending = p1;
  p1 = null;
  live.pause();
  p1Err = await pending.then(
    () => "resolved",
    (e: any) => `${e?.name}:${e?.code}`,
  );
});

live.on("progress", async (p) => {
  if (p.currentTime === 1) {
    p2 = live.play();
    status.set(`QUEUED:${live.state}`);
    return;
  }
  if (p.currentTime === 2 && p2) {
    const pending2 = p2;
    p2 = null;
    live.dispose();
    const p2Err = await pending2.then(
      () => "resolved",
      (e: any) => String(e?.message ?? e),
    );
    let afterDispose = "";
    try {
      afterDispose = live.state;
    } catch (e: any) {
      afterDispose = String(e?.message ?? e);
    }
    status.set(
      `DONE:${deniedErrors.join(",")}|${d1Code}|${d2Code}|${deniedState}|${p1Err}|${p2Err}|${afterDispose}`,
    );
  }
});

live.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (_engine, backend, cmd_rx, mount_rx) = start_player_app(APP);
    let (id, cmd) = next_cmd(&cmd_rx);
    assert_eq!(cmd, "open https://example.com/dispose-mid-pause.m4a");
    assert_eq!(next_cmd(&cmd_rx), (id, "preload".into()));
    backend.emit(
        id,
        AudioEvent::Load {
            duration: Some(Duration::from_secs(30)),
        },
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Buffer { buffering: true });
    assert_eq!(next_cmd(&cmd_rx), (id, "pause".into()));
    // Generation-2 play() stays queued while Paused ack has not arrived.
    backend.emit(
        id,
        AudioEvent::Progress {
            position: Duration::from_secs(1),
            duration: None,
        },
    );
    assert_eq!(wait_for_text(&mount_rx, "QUEUED:"), "QUEUED:loading");
    assert!(
        cmd_rx.try_recv().is_err(),
        "generation-2 resume must stay held while pending_pauses == 1"
    );
    // Dispose while pending_pauses == 1 (no Paused ack emitted).
    backend.emit(
        id,
        AudioEvent::Progress {
            position: Duration::from_secs(2),
            duration: None,
        },
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "close".into()));
    assert_eq!(
        wait_for_text(&mount_rx, "DONE:"),
        "DONE:not-allowed|ERR_ACCESS_DENIED|ERR_ACCESS_DENIED|idle|AbortError:ABORT_ERR|the player was closed|AudioPlayer is disposed"
    );
}

#[test]
fn player_os_resume_after_pause_and_pause_after_os_pause() {
    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");
const player = new AudioPlayer("https://example.com/os-controls.m4a");

player.on("load", async () => {
  await player.play();
  player.pause();
  status.set(`PAUSED:${player.state}`);
});

player.on("progress", (p) => {
  if (p.currentTime === 1) {
    status.set(`OS_RESUMED:${player.state}`);
  } else if (p.currentTime === 2) {
    const before = player.state;
    player.pause();
    player.pause();
    status.set(`AFTER_OS_PAUSE:${before}|${player.state}`);
  } else if (p.currentTime === 3) {
    status.set(`DONE:${player.state}`);
  }
});

player.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (_engine, backend, cmd_rx, mount_rx) = start_player_app(APP);
    let (id, cmd) = next_cmd(&cmd_rx);
    assert_eq!(cmd, "open https://example.com/os-controls.m4a");
    assert_eq!(next_cmd(&cmd_rx), (id, "preload".into()));
    backend.emit(
        id,
        AudioEvent::Load {
            duration: Some(Duration::from_secs(60)),
        },
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Playing);
    assert_eq!(next_cmd(&cmd_rx), (id, "pause".into()));
    assert_eq!(wait_for_text(&mount_rx, "PAUSED:"), "PAUSED:paused");
    backend.emit(id, AudioEvent::Paused);

    // 1. Unsolicited headset / media-key resume after settled app pause
    //    transitions to "playing" without dispatching a corrective "pause".
    backend.emit(id, AudioEvent::Playing);
    backend.emit(
        id,
        AudioEvent::Progress {
            position: Duration::from_secs(1),
            duration: None,
        },
    );
    assert_eq!(
        wait_for_text(&mount_rx, "OS_RESUMED:"),
        "OS_RESUMED:playing"
    );
    assert!(
        cmd_rx.try_recv().is_err(),
        "OS resume after settled app pause must not dispatch a corrective pause"
    );

    // 2. Unsolicited OS pause (e.g. incoming phone call) followed by two app
    //    pause() calls dispatches "pause" exactly once so native backends
    //    release audio focus / `held`.
    backend.emit(id, AudioEvent::Paused);
    backend.emit(
        id,
        AudioEvent::Progress {
            position: Duration::from_secs(2),
            duration: None,
        },
    );
    assert_eq!(
        wait_for_text(&mount_rx, "AFTER_OS_PAUSE:"),
        "AFTER_OS_PAUSE:paused|paused"
    );
    assert_eq!(next_cmd(&cmd_rx), (id, "pause".into()));
    backend.emit(
        id,
        AudioEvent::Progress {
            position: Duration::from_secs(3),
            duration: None,
        },
    );
    assert_eq!(wait_for_text(&mount_rx, "DONE:"), "DONE:paused");
    assert!(
        cmd_rx.try_recv().is_err(),
        "second pause() after OS pause must not dispatch another pause"
    );
    let pause_count = backend
        .log()
        .iter()
        .filter(|c| c.as_str() == "pause")
        .count();
    assert_eq!(pause_count, 2);
}

#[test]
fn player_open_failure_without_eof_rejects_pre_open_play_and_posts_error() {
    struct FailOnOpenBackend {
        log: Mutex<Vec<String>>,
    }

    impl AudioBackend for FailOnOpenBackend {
        fn command(&self, command: AudioCommand, events: &AudioSink) {
            let label = match &command {
                AudioCommand::Open { .. } => {
                    // Emit Failed synchronously on Open WITHOUT closing the
                    // sink (as Linux/Apple do when the source cannot resolve),
                    // and emit nothing on any subsequent Resume.
                    events.send(AudioEvent::Failed {
                        error: AudioError::NotSupported,
                        message: "cannot resolve the source".into(),
                    });
                    "open"
                }
                AudioCommand::Preload { .. } => "preload",
                AudioCommand::Resume { .. } => "resume",
                AudioCommand::Pause { .. } => "pause",
                AudioCommand::Close { .. } => "close",
                _ => "other",
            };
            self.log.lock().unwrap().push(label.into());
        }
    }

    const APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");
const player = new AudioPlayer("https://example.com/bad-open.m4a");
const errors: string[] = [];
let rejected = "";
const update = () => {
  if (rejected && errors.length > 0) {
    status.set(`DONE:${rejected}|${player.state}|${errors.join(",")}`);
  }
};
player.on("error", (e) => {
  errors.push(e.code);
  update();
});
player.play().then(
  () => {
    rejected = "resolved";
    update();
  },
  (e: any) => {
    rejected = String(e?.code ?? e?.message);
    update();
  },
);

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let backend = Arc::new(FailOnOpenBackend {
        log: Mutex::default(),
    });
    let mut config = app_config(
        APP,
        Environment::default(),
        Some(r#"{ "audio": true, "network": { "hosts": ["example.com"] } }"#),
        None,
    );
    config.audio = Some(backend.clone());
    let (tx, mount_rx) = crossbeam_channel::unbounded();
    let _engine = Engine::start(config, || nsh_core::ApproxTextEngine, ChannelSink(tx)).unwrap();

    assert_eq!(
        wait_for_text(&mount_rx, "DONE:"),
        "DONE:not-supported|idle|not-supported"
    );
    let log = backend.log.lock().unwrap().clone();
    assert_eq!(
        log.first().map(String::as_str),
        Some("open"),
        "expected Open to be delivered to backend: {log:?}"
    );
}
