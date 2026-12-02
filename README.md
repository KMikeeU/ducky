[![GenAI: Vibe Coded](https://git.xn--k-0fa.se/mikee/ai-badges/raw/branch/main/assets/6-vibe-coded.svg)](https://git.xn--k-0fa.se/mikee/ai-badges)


# Ducky

A simple envelope-only ducking plugin.

Built with [nih-plug](https://github.com/robbert-vdh/nih-plug) and an
[egui](https://github.com/emilk/egui).

<p align="center">
  <img src="./assets/screenshot.png" alt="Alt Text" width="500">
</p>


## Build

```sh
cargo clap
```

This runs `cargo build --release` and copies the library to `Ducky.clap` in the target
directory.

## UI screenshots (headless)

```sh
cargo run --release --example screenshot             # .scratch/screenshot.png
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
