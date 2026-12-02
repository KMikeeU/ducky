[![GenAI: Vibe Coded](https://git.xn--k-0fa.se/mikee/ai-badges/raw/branch/main/assets/6-vibe-coded.svg)](https://git.xn--k-0fa.se/mikee/ai-badges)

<img src="assets/icon.svg" width="64" height="64" alt="">

# Ducky

A CLAP ducking plugin (Kickstart-style) written in Rust. No sidechain input — the duck is
driven by an internal tempo-synced envelope whose cycle length is set by the **rate**
control (1 beat by default, halvable/doublable with the ÷2 / ×2 buttons). The duck shape
is an editable point curve; the **Curve** knob regenerates the default shape (smooth
full-cycle pump at 0% up to a narrow gate-like duck at 100%), and **Mix** is the dry/wet
control. Max duck depth is 24 dB.

Built with [nih-plug](https://github.com/robbert-vdh/nih-plug) (CLAP export) and an
[egui](https://github.com/emilk/egui) editor.

## Editor

- **Curve / Mix knobs** — drag vertically, scroll, or double-click to reset.
- **PRO toggle** (top right) — makes the curve graph editable: double-click empty space
  to add a point, double-click a point to remove it, drag points to move them. The graph
  shows the gain over one cycle (0 dB at the top, -24 dB at the bottom) with a
  live playhead — the duck reads as a valley on the beat, the recovery as the rising edge
  after it.
- **Combined visualization** — the incoming (blue) / outgoing (amber) waveform is drawn
  muted behind the envelope curve, in phase with it (one envelope cycle spans the full
  panel width, showing as many audio samples as fit). The playhead, GR meter and waveform
  freeze while the DAW transport is paused.
- The UI scales fluidly to fill whatever window size the host gives it.
- **÷2 / ×2 buttons** — halve/double the rate (cycle length in beats: 1/8 … 8).

Turning the Curve knob regenerates the default points, so host automation of the `curve`
parameter keeps working; custom point edits are kept until the knob is moved or the
plugin is reloaded.

## Build

```sh
cargo clap
```

This runs `cargo build --release` and copies the library to `Ducky.clap` in the target
directory — `target/release/Ducky.clap` (a `.clap` is just the plugin DLL/shared library renamed —
CLAP hosts only scan for the `.clap` extension, so a bare `ducky.dll` is invisible to
them). On macOS/Linux the `.dylib`/`.so` is copied the same way.

Install by copying `target/release/Ducky.clap` into your CLAP plugins folder, e.g.
`C:\Program Files\Common Files\CLAP\` on Windows, then rescan in your DAW
(FL Studio: Options → Plugin Manager → "Find installed plugins"; needs FL 21.2+).

## UI screenshots (headless)

```sh
cargo run --release --example screenshot             # .scratch/screenshot.png
cargo run --release --example screenshot -- --pro    # .scratch/screenshot_pro.png (two envelope points)
cargo run --release --example screenshot -- --paused # .scratch/screenshot_paused.png
```

Renders the real editor UI with a software rasterizer (no window/DAW needed) so layout
regressions can be checked visually. Output goes to `.scratch/`, which is gitignored.

## Test

```sh
cargo test
```

Runs the DSP unit tests plus an end-to-end smoke test (`tests/clap_smoke.rs`) that loads
`target/release/Ducky.clap` like a CLAP host, checks the factory/descriptor/params, and
processes two
full beats of audio through the plugin to verify the ducking envelope (peak -24 dB on the
beat, recovery mid-beat, no pop at the cycle boundary).

## Layout

- [src/dsp.rs](src/dsp.rs) — envelope math: point-curve interpolation, default curve, mix (unit-tested)
- [src/lib.rs](src/lib.rs) — plugin, parameters, `process()`, CLAP metadata and export
- [src/editor.rs](src/editor.rs) — the egui editor (knobs, waveform, editable curve graph)
- [src/bin/package.rs](src/bin/package.rs) — the `cargo clap` packaging step
- [tests/clap_smoke.rs](tests/clap_smoke.rs) — CLAP host smoke test

Created in [T3 Code](https://t3.codes).
