//! Headless renderer for the Ducky editor UI: runs the real `editor::draw_frame` in an
//! egui context without any window, rasterizes the tessellated output with a small
//! software rasterizer, and writes a PNG. Use this to visually check the UI:
//!
//!     cargo run --release --example screenshot            # -> screenshot.png
//!     cargo run --release --example screenshot -- --pro   # -> screenshot_pro.png
//!
//! The demo state fed to the UI (waveform, playhead, GR) is synthesized so the displays
//! look like they do mid-duck.

use ducky::dsp;
use ducky::editor::{self, UiState};
use ducky::{DuckyParams, SharedFx, WaveRing, EDITOR_H, EDITOR_W, WAVE_CAP};
use nih_plug::prelude::*;
use nih_plug_egui::egui;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

// Defaults to the design size (EguiState::from_size in src/lib.rs); `--size WxH`
// overrides it to simulate a host that opens the plugin window at another size.

/// A no-op GUI context, just enough to construct a `ParamSetter` for `draw_frame`.
struct StubGui;

impl GuiContext for StubGui {
    fn plugin_api(&self) -> PluginApi {
        PluginApi::Clap
    }
    fn request_resize(&self) -> bool {
        false
    }
    unsafe fn raw_begin_set_parameter(&self, _param: ParamPtr) {}
    unsafe fn raw_set_parameter_normalized(&self, _param: ParamPtr, _normalized: f32) {}
    unsafe fn raw_end_set_parameter(&self, _param: ParamPtr) {}
    fn get_state(&self) -> PluginState {
        unimplemented!("not used by the editor")
    }
    fn set_state(&self, _state: PluginState) {
        unimplemented!("not used by the editor")
    }
}

fn demo_shared(paused: bool) -> Arc<SharedFx> {
    let delay = ducky::DEFAULT_DELAY;
    let attack = ducky::DEFAULT_ATTACK;
    let recovery = ducky::DEFAULT_RECOVERY;
    let pts = dsp::default_points(delay, attack, recovery);

    // Synthesize a plausible waveform spanning one full envelope cycle: a busy input
    // signal and its ducked output, each stored with its cycle phase.
    let mut wave = WaveRing::new();
    for i in 0..WAVE_CAP {
        let t = i as f32 / WAVE_CAP as f32;
        let input = 0.8 * (std::f32::consts::TAU * 7.0 * t).sin()
            + 0.2 * (std::f32::consts::TAU * 23.0 * t).sin();
        let env = dsp::envelope_from_points(t, &pts);
        let out = input * dsp::gain_from_envelope(env);
        wave.push((t, input, out));
    }

    let playhead = 0.62_f32;
    let env_at = dsp::envelope_from_points(playhead, &pts);

    Arc::new(SharedFx {
        points: Arc::new(Mutex::new(pts)),
        gr_db: Arc::new(AtomicF32::new(-dsp::MAX_DEPTH_DB * env_at)),
        beat_phase: Arc::new(AtomicF32::new(playhead)),
        wave: Arc::new(Mutex::new(wave)),
        playing: Arc::new(AtomicBool::new(!paused)),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let pro = args.iter().any(|a| a == "--pro");
    let paused = args.iter().any(|a| a == "--paused");
    // Optional window size override, e.g. `--size 456x430`, to simulate a host that
    // opens the plugin window smaller than the design size.
    let (w, h) = args
        .iter()
        .position(|a| a == "--size")
        .map(|i| {
            let (a, b) = args[i + 1].split_once('x').expect("--size expects WxH");
            (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap())
        })
        .unwrap_or((EDITOR_W as usize, EDITOR_H as usize));
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".scratch");
    let out_path = args
        .iter()
        .position(|a| a == "--out")
        .map(|i| args[i + 1].clone())
        .unwrap_or_else(|| {
            let name = if pro {
                "screenshot_pro.png"
            } else if paused {
                "screenshot_paused.png"
            } else {
                "screenshot.png"
            };
            scratch.join(name).to_string_lossy().into_owned()
        });
    std::fs::create_dir_all(&scratch).expect("failed to create .scratch directory");

    let params = Arc::new(DuckyParams::default());
    let shared = demo_shared(paused);
    let gui = StubGui;
    let mut ui_state = UiState::new(pro);

    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(1.0);

    // Run a few warm-up frames so fonts/layout settle and the adaptive
    // pixels_per_point in draw_frame converges.
    let mut full_output = None;
    for _ in 0..6 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w as f32, h as f32),
            )),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            editor::apply_visuals(ctx);
            let setter = ParamSetter::new(&gui);
            editor::draw_frame(ctx, &params, &setter, &shared, &mut ui_state);
        });
        full_output = Some(out);
    }
    let full_output = full_output.unwrap();
    println!(
        "ppp after warm-up: {} (output {}), screen_rect {:?}",
        ctx.pixels_per_point(),
        full_output.pixels_per_point,
        ctx.screen_rect()
    );

    // The font atlas (TextureId::default() = Managed(0)); solid shapes sample its white
    // top-left pixel, glyphs sample their own region (uv is in atlas pixels).
    let font_img = ctx.fonts(|f| f.texture_atlas().lock().image().clone());
    let (tw, th) = (font_img.size[0], font_img.size[1]);
    let mut tex_px = vec![0u8; tw * th * 4];
    for (i, a) in font_img.pixels.iter().enumerate() {
        let a = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        tex_px[i * 4] = 255;
        tex_px[i * 4 + 1] = 255;
        tex_px[i * 4 + 2] = 255;
        tex_px[i * 4 + 3] = a;
    }
    let font_tex = Some((tex_px, tw, th));

    let prims = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
    let fb = rasterize(&prims, font_tex.as_ref(), w, h, full_output.pixels_per_point);

    // Report the bottom-most row that differs from the background, so the window height
    // can be fitted to the content exactly.
    let bg = [15u8, 17, 23, 255];
    let mut last_row = 0usize;
    for y in 0..h {
        for x in 0..w {
            let o = (y * w + x) * 4;
            if fb[o..o + 4] != bg {
                last_row = y;
                break;
            }
        }
    }
    println!("content bottom row: {last_row} of {h}");
    let mut last_col = 0usize;
    'outer: for x in (0..w).rev() {
        for y in 0..h {
            let o = (y * w + x) * 4;
            if fb[o..o + 4] != bg {
                last_col = x;
                break 'outer;
            }
        }
    }
    println!("content right col: {last_col} of {w}");
    if std::env::var("DIAG").is_ok() {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut start: Option<usize> = None;
        for y in 0..h {
            let mut any = false;
            for x in 0..160.min(w) {
                let o = (y * w + x) * 4;
                if fb[o..o + 4] != bg {
                    any = true;
                    break;
                }
            }
            match (any, start) {
                (true, None) => start = Some(y),
                (false, Some(s)) => {
                    ranges.push((s, y - 1));
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            ranges.push((s, h - 1));
        }
        println!("left-column content row ranges: {ranges:?}");
    }
    // Per-region bottom rows to spot blank areas.
    for (name, x0, x1) in [("left", 0, 160), ("right", 160, w)] {
        let mut lr = 0usize;
        for y in 0..h {
            for x in x0..x1 {
                let o = (y * w + x) * 4;
                if fb[o..o + 4] != bg {
                    lr = y;
                    break;
                }
            }
        }
        println!("  {name}: bottom {lr}");
    }

    let file = std::fs::File::create(&out_path).expect("failed to create output file");
    let mut encoder = png::Encoder::new(file, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("failed to write PNG header");
    writer
        .write_image_data(&fb)
        .expect("failed to write PNG data");

    println!("wrote {out_path} ({w}x{h})");
}

/// Tiny software rasterizer for tessellated egui meshes. Vertex colors are straight
/// (non-premultiplied) alpha, blended src-over, matching egui's GL renderer.
fn rasterize(
    prims: &[egui::ClippedPrimitive],
    font_tex: Option<&(Vec<u8>, usize, usize)>,
    w: usize,
    h: usize,
    ppp: f32,
) -> Vec<u8> {
    let mut fb = vec![0u8; w * h * 4];
    for px in fb.chunks_exact_mut(4) {
        px[0] = 15;
        px[1] = 17;
        px[2] = 23;
        px[3] = 255;
    }

    for cp in prims {
        let mesh = match &cp.primitive {
            egui::epaint::Primitive::Mesh(m) => m,
            egui::epaint::Primitive::Callback(_) => continue,
        };
        let clip = cp.clip_rect;
        let verts = &mesh.vertices;
        let tex = font_tex;

        for tri in mesh.indices.chunks_exact(3) {
            // egui 0.31 tessellates in logical points; scale to framebuffer pixels.
            let v = [
                egui::epaint::Vertex {
                    pos: verts[tri[0] as usize].pos * ppp,
                    uv: verts[tri[0] as usize].uv,
                    color: verts[tri[0] as usize].color,
                },
                egui::epaint::Vertex {
                    pos: verts[tri[1] as usize].pos * ppp,
                    uv: verts[tri[1] as usize].uv,
                    color: verts[tri[1] as usize].color,
                },
                egui::epaint::Vertex {
                    pos: verts[tri[2] as usize].pos * ppp,
                    uv: verts[tri[2] as usize].uv,
                    color: verts[tri[2] as usize].color,
                },
            ];

            let min_x = v
                .iter()
                .map(|v| v.pos.x)
                .fold(f32::INFINITY, f32::min)
                .max(clip.left() * ppp)
                .max(0.0)
                .floor() as i32;
            let max_x = v
                .iter()
                .map(|v| v.pos.x)
                .fold(f32::NEG_INFINITY, f32::max)
                .min(clip.right() * ppp)
                .min(w as f32)
                .ceil() as i32;
            let min_y = v
                .iter()
                .map(|v| v.pos.y)
                .fold(f32::INFINITY, f32::min)
                .max(clip.top() * ppp)
                .max(0.0)
                .floor() as i32;
            let max_y = v
                .iter()
                .map(|v| v.pos.y)
                .fold(f32::NEG_INFINITY, f32::max)
                .min(clip.bottom() * ppp)
                .min(h as f32)
                .ceil() as i32;

            let d = (v[1].pos.x - v[0].pos.x) * (v[2].pos.y - v[0].pos.y)
                - (v[2].pos.x - v[0].pos.x) * (v[1].pos.y - v[0].pos.y);
            if d.abs() < 1e-9 {
                continue;
            }

            for y in min_y..max_y {
                for x in min_x..max_x {
                    let p = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((v[1].pos.x - p.x) * (v[2].pos.y - p.y)
                        - (v[2].pos.x - p.x) * (v[1].pos.y - p.y))
                        / d;
                    let w1 = ((v[2].pos.x - p.x) * (v[0].pos.y - p.y)
                        - (v[0].pos.x - p.x) * (v[2].pos.y - p.y))
                        / d;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }

                    let uv = egui::pos2(
                        v[0].uv.x * w0 + v[1].uv.x * w1 + v[2].uv.x * w2,
                        v[0].uv.y * w0 + v[1].uv.y * w1 + v[2].uv.y * w2,
                    );
                    let col = lerp_color(v[0].color, v[1].color, v[2].color, w0, w1, w2);

                    // Sample the font atlas. `tessellate` normalizes glyph uvs to [0, 1]
                    // over the atlas; solid shapes use the white pixel at uv (0, 0).
                    let (tr, tg, tb, ta) = match tex {
                        Some((px, tw, th)) => {
                            let tx = (uv.x * *tw as f32).round().clamp(0.0, *tw as f32 - 1.0) as usize;
                            let ty = (uv.y * *th as f32).round().clamp(0.0, *th as f32 - 1.0) as usize;
                            let o = (ty * tw + tx) * 4;
                            (px[o], px[o + 1], px[o + 2], px[o + 3])
                        }
                        None => (255, 255, 255, 255),
                    };

                    // Tint texture by vertex color, then src-over blend.
                    let sa = (ta as f32 / 255.0) * (col.a() as f32 / 255.0);
                    let sr = (tr as f32 / 255.0) * (col.r() as f32 / 255.0);
                    let sg = (tg as f32 / 255.0) * (col.g() as f32 / 255.0);
                    let sb = (tb as f32 / 255.0) * (col.b() as f32 / 255.0);

                    let o = (y as usize * w + x as usize) * 4;
                    let da = fb[o + 3] as f32 / 255.0;
                    fb[o] = (sr * sa * 255.0 + (fb[o] as f32 / 255.0) * da * (1.0 - sa) * 255.0) as u8;
                    fb[o + 1] =
                        (sg * sa * 255.0 + (fb[o + 1] as f32 / 255.0) * da * (1.0 - sa) * 255.0) as u8;
                    fb[o + 2] =
                        (sb * sa * 255.0 + (fb[o + 2] as f32 / 255.0) * da * (1.0 - sa) * 255.0) as u8;
                    fb[o + 3] = (sa * 255.0 + da * (1.0 - sa) * 255.0) as u8;
                }
            }
        }
    }

    fb
}

fn lerp_color(a: egui::Color32, b: egui::Color32, c: egui::Color32, w0: f32, w1: f32, w2: f32) -> egui::Color32 {
    let ch = |get: fn(egui::Color32) -> u8| -> u8 {
        (get(a) as f32 * w0 + get(b) as f32 * w1 + get(c) as f32 * w2).round().clamp(0.0, 255.0) as u8
    };
    egui::Color32::from_rgba_unmultiplied(ch(|c| c.r()), ch(|c| c.g()), ch(|c| c.b()), ch(|c| c.a()))
}
