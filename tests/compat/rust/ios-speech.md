# iOS speech recording

Run this case on an iPhone with microphone permission and a local speech model.
Headless speech tests use a fake and cannot check the app's shared audio session.

In an iOS host with `nsh-extra`'s `speech` feature, set the audio session to a
playback category and note its mode and options. On the main thread, use the
host's own `AVAudioEngine` with the public recording guards:

```rust
use nsh_extra::speech::{AudioSession, Observers, SpeechError};
use objc2::runtime::AnyObject;

fn prepare(
    engine: &AnyObject,
    interrupted: impl Fn() + Send + Sync + 'static,
) -> Result<(Observers, AudioSession), SpeechError> {
    let session = AudioSession::record()?;
    let observers = session.observe(engine, interrupted);
    Ok((observers, session))
}
```

1. Keep both guards while recording. Verify the category is record and the mode
   is measurement. Stop the engine, remove the tap and drop the observers and
   session in that order. Check that the original category, mode and options
   match and that playback works. Repeat with a return before engine startup.
2. Unplug the active input during capture. From the callback, enqueue cleanup
   on the main queue for this recording only. Check that the engine releases
   the microphone and the previous configuration returns. Reconnect the input
   after cleanup: the old callback must not run again.
3. With the built-in recognizer in `examples/extra`, dictate offline in a
   supported language. Stop and verify a final transcript. Repeat with an
   interruption: expect `ended audio-capture`, no new final result, and a
   working next recording. With a language lacking on-device support and
   microphone permission still undecided, expect `ended language-not-supported`
   without a microphone prompt.
