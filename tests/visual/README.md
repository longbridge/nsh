# Visual parity

`cargo xtask visual` compares what a platform draws with what the web draws. The same cases run on the web target (the
reference, in headless Chrome) and on a native target, through `nsh test --target`; each gives a picture and its layout
tree in light and in dark, and `target/visual/index.html` shows them side by side.

```sh
cargo xtask visual                              # every case, web and Linux
cargo xtask visual --case el-button             # the cases whose id contains this
cargo xtask visual --target macos               # another target this machine can run
cargo xtask visual --no-capture                 # compare the last pictures again
```

It needs what `nsh test --target` needs for each target: Chrome, Edge or Chromium, the `wasm32-unknown-unknown` target,
`clang` and `llvm-ar` for the web; GTK 4, Xvfb and the Liberation fonts for Linux (without a session bus, run it under
`dbus-run-session`).

## Reading the report

- **Faults across cases** (the first page) groups the same difference over all cases: `text height -1` in most of them
  is one fault to fix, not one per case.
- **Views** come from the layout trees. A view where a difference starts is listed first; the views that moved or
  stretched with it follow, dimmed. Point at a row to see the view in both pictures.
- **Pixels** give the similarity: the share of the pixels either picture draws on that look the same. The empty page
  does not count, and neither does the smoothing of edges (yellow in the difference picture). A page of thin lines and
  text scores low as soon as it shifts by a point, so read the views first.

A case passes with every frame within a point of the web's and 95% of its drawn pixels alike. `missing` means a side
took no picture; `target/visual/<target>/shard-*.log` says why. `target/visual/results.json` has all of it as data.

## What makes runs comparable

Both sides open the case at the same size, as a desktop, on a test clock at a fixed date, with reduced motion. On Linux
both use the same font files (`fonts.conf`, written by the task). Elsewhere the system fonts differ from the
reference's unless the case ships its font, and so do the text's sizes.

A difference is not always a bug: a platform's own controls and text rasterization are meant to differ. A difference
in position, size, spacing, color, border or clipping is worth explaining.

## Adding a case

Add its id and entry to `cases.json`. An entry is any app module that mounts a screen without the network. Optional
keys: `width` and `height` (390 × 844), and `press`, selectors pressed in order before the picture, for an open menu or
dialog. Demos of video, web views, shaders, terminals and running animations are left out: their pictures change from
run to run.
