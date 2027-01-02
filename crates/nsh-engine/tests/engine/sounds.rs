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
    audio::{AudioBackend, AudioCommand, AudioEvent, AudioSink},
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

/// Async player backend controlled directly by the test so command/event
/// interleaving is deterministic.
struct AsyncPlayerBackend {
    tx: Sender<(u32, String)>,
    sinks: Mutex<HashMap<u32, AudioSink>>,
}

impl AsyncPlayerBackend {
    fn new() -> (Arc<Self>, Receiver<(u32, String)>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        (
            Arc::new(Self {
                tx,
                sinks: Mutex::default(),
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
        let _ = self.tx.send((id, label));
    }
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
fn pausing_audio_player_while_loading_aborts_play_and_resumes_cleanly() {
    const PLAYER_APP: &str = r#"import { AudioPlayer, mount, signal, Text, View } from "nsh";

const status = signal("");
const player = new AudioPlayer("https://example.com/slow.m4a");
const errors: string[] = [];
const settle = (p: Promise<void>) =>
  p.then(
    () => "ok",
    (err: any) => `${err?.name}:${err?.code}`,
  );
let sLoading = "";
let p1: Promise<string> | null = null;
player.on("error", (e) => errors.push(e.code));
player.on("buffer", async (b) => {
  if (!b.buffering || !p1) return;
  const pending = p1;
  p1 = null;
  player.pause();
  const r1 = await pending;
  const sPaused = player.state;
  // Same-turn play -> pause -> play while loading: only pre-pause play aborts.
  const p2 = settle(player.play());
  player.pause();
  const p3 = settle(player.play());
  const [r2, r3] = await Promise.all([p2, p3]);
  const sPlaying = player.state;
  // Same-turn pause -> play while playing must still resolve cleanly.
  player.pause();
  const r4 = await settle(player.play());
  const sRestarted = player.state;
  status.set(
    `DONE:${sLoading}|${sPaused}|${r1}|${r2}|${r3}|${sPlaying}|${r4}|${sRestarted}|${errors.length}`,
  );
});
player.on("load", () => {
  p1 = settle(player.play());
  sLoading = player.state;
});
player.preload();

mount(() => (
  <View>
    <Text>{status()}</Text>
  </View>
));
"#;

    let (backend, cmd_rx) = AsyncPlayerBackend::new();
    let mut config = app_config(
        PLAYER_APP,
        Environment::default(),
        Some(r#"{ "audio": true, "network": { "hosts": ["example.com"] } }"#),
        None,
    );
    config.audio = Some(backend.clone());
    let (tx, mount_rx) = crossbeam_channel::unbounded();
    let _engine = Engine::start(config, || nsh_core::ApproxTextEngine, ChannelSink(tx)).unwrap();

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
    backend.emit(id, AudioEvent::Buffer { buffering: true });
    assert_eq!(next_cmd(&cmd_rx), (id, "pause".into()));
    backend.emit(id, AudioEvent::Buffer { buffering: false });
    backend.emit(id, AudioEvent::Paused);
    // Same-turn play -> pause -> play while loading.
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    assert_eq!(next_cmd(&cmd_rx), (id, "pause".into()));
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Paused);
    backend.emit(id, AudioEvent::Playing);
    // Same-turn pause -> play while playing.
    assert_eq!(next_cmd(&cmd_rx), (id, "pause".into()));
    assert_eq!(next_cmd(&cmd_rx), (id, "resume".into()));
    backend.emit(id, AudioEvent::Paused);
    backend.emit(id, AudioEvent::Playing);
    assert_eq!(
        wait_for_text(&mount_rx, "DONE:"),
        "DONE:loading|paused|AbortError:ABORT_ERR|AbortError:ABORT_ERR|ok|playing|ok|playing|0"
    );
}
