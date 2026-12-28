//! What becomes of a `Sound`'s plays when its object goes: they end with
//! `dispose()`, and are heard to their end when nothing refers to it any
//! more or what loaded it unmounts.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use nsh_core::audio::{AudioBackend, AudioCommand, AudioEvent, AudioSink};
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
