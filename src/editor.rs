//! The egui editor: a dark, minimal UI with big knobs (Attack, Mix) and small knobs
//! (Recovery, Delay), an in/out waveform
//! display, a live ducking-curve graph with a playhead, and a GR meter. Toggling PRO at
//! the top makes the graph editable: double-click empty space to add a point,
//! double-click a point to remove it, drag points to move them.
//!
//! `apply_visuals` and `draw_frame` are public so the headless renderer in
//! `examples/screenshot.rs` can draw the exact same UI without a window.

use crate::dsp::{self, MAX_DEPTH_DB, MAX_POINTS};
use crate::{
    DuckyParams, SharedFx, DEFAULT_ATTACK, DEFAULT_DELAY, DEFAULT_RECOVERY, EDITOR_H, EDITOR_W,
};
use nih_plug::prelude::*;
use nih_plug_egui::{create_egui_editor, egui};
use std::f32::consts::PI;
use std::sync::atomic::Ordering;
use std::sync::Arc;

const BG: egui::Color32 = egui::Color32::from_rgb(15, 17, 23);
/// Text is drawn at twice the layout scale so it stays readable when the host window
/// is smaller than the design size.
const FONT_SCALE: f32 = 2.0;
const PANEL: egui::Color32 = egui::Color32::from_rgb(26, 29, 38);
const INSET: egui::Color32 = egui::Color32::from_rgb(10, 11, 15);
const BORDER: egui::Color32 = egui::Color32::from_rgb(44, 48, 61);
const TRACK: egui::Color32 = egui::Color32::from_rgb(40, 44, 57);
const TEXT: egui::Color32 = egui::Color32::from_rgb(233, 236, 243);
const DIM: egui::Color32 = egui::Color32::from_rgb(126, 133, 148);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(245, 158, 11);
const IN_WAVE: egui::Color32 = egui::Color32::from_rgb(96, 145, 210);

/// Per-session editor state (the draw closure's `T`).
pub struct UiState {
    pub pro: bool,
    pub drag_point: Option<usize>,
    /// True once the user has manually edited the curve points. Until then, pro mode keeps
    /// the curve collapsed to two envelope points (peak + release).
    pub custom_points: bool,
    last_delay: f32,
    last_attack: f32,
    last_recovery: f32,
}

impl UiState {
    pub fn new(pro: bool) -> Self {
        Self {
            pro,
            drag_point: None,
            custom_points: false,
            last_delay: f32::NAN,
            last_attack: f32::NAN,
            last_recovery: f32::NAN,
        }
    }
}

pub fn spawn(params: Arc<DuckyParams>, shared: Arc<SharedFx>) -> Option<Box<dyn Editor>> {
    let egui_state = params.editor_state.clone();
    create_egui_editor(
        egui_state,
        UiState::new(false),
        |ctx, _state| apply_visuals(ctx),
        move |ctx, setter, ui_state| {
            draw_frame(ctx, &params, setter, &shared, ui_state);
        },
    )
}

/// The dark theme, applied once when the editor is created.
pub fn apply_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = BG;
    visuals.faint_bg_color = BG;
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, DIM);
    visuals.widgets.inactive.bg_fill = PANEL;
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(34, 38, 50);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    visuals.widgets.active.bg_fill = egui::Color32::from_rgb(40, 45, 60);
    visuals.selection.bg_fill = ACCENT.linear_multiply(0.4);
    ctx.set_visuals(visuals);
}

/// One frame of the editor UI.
pub fn draw_frame(
    ctx: &egui::Context,
    params: &Arc<DuckyParams>,
    setter: &ParamSetter,
    shared: &Arc<SharedFx>,
    ui_state: &mut UiState,
) {
    // Turning the Delay, Attack or Recovery knob regenerates the dense default point set
    // on the audio thread; mirror that here so pro mode collapses it back to two points.
    let delay_now = params.delay.value();
    let attack_now = params.curve.value();
    let recovery_now = params.recovery.value();
    if delay_now != ui_state.last_delay
        || attack_now != ui_state.last_attack
        || recovery_now != ui_state.last_recovery
    {
        ui_state.last_delay = delay_now;
        ui_state.last_attack = attack_now;
        ui_state.last_recovery = recovery_now;
        ui_state.custom_points = false;
    }

    // Scale the fixed-size design to fill whatever window the host actually gave us —
    // up or down (FL Studio's plugin window size differs from the reported size; a
    // smaller window would clip the UI, a larger one would leave blank space). All
    // sizes and font sizes below are multiplied by `s`, so at the design size
    // (540x584) s = 1 and the layout is exactly as designed.
    let avail = ctx.screen_rect().size();
    let s = (avail.x / EDITOR_W as f32)
        .min(avail.y / EDITOR_H as f32)
        .clamp(0.5, 2.5);
    let k = |v: f32| v * s;
    // The right-column panels stretch to fill any extra width (22 margin + 118 knob
    // column + 26 gap + 22 margin are taken by the left side), so there is never a
    // blank strip on the right.
    let panel_w = (avail.x - k(188.0)).max(k(200.0));

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(BG))
        .show(ctx, |ui| {
            header(ui, params, setter, ui_state, k);

            ui.add_space(k(8.0));
            let (divider, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width() - k(44.0), 1.0),
                egui::Sense::hover(),
            );
            ui.painter().rect_filled(divider, 0.0, BORDER);
            ui.add_space(k(14.0));

            ui.horizontal(|ui| {
                ui.add_space(k(22.0));

                // Left column: the two big knobs stacked vertically, centered over the
                // column width, with the four small knobs in a 2x2 grid underneath,
                // staying within the column width
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(k(9.0));
                        ui.vertical(|ui| {
                            knob(ui, Some((&params.curve, setter)), DEFAULT_ATTACK, k(100.0), "ATTACK", k);
                        });
                    });
                    ui.add_space(k(12.0));
                    ui.horizontal(|ui| {
                        ui.add_space(k(9.0));
                        ui.vertical(|ui| {
                            knob(ui, Some((&params.mix, setter)), 1.0, k(100.0), "MIX", k);
                        });
                    });
                    ui.add_space(k(14.0));

                    // Small knobs: recovery steepness and delay (peak width), then two
                    // disabled placeholders for now. Each knob (rect + label + value)
                    // gets its own vertical so they don't spread side by side.
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            knob(ui, Some((&params.recovery, setter)), DEFAULT_RECOVERY, k(54.0), "RECOVERY", k);
                        });
                        ui.add_space(k(10.0));
                        ui.vertical(|ui| {
                            knob(ui, Some((&params.delay, setter)), DEFAULT_DELAY, k(54.0), "DELAY", k);
                        });
                    });
                    ui.add_space(k(8.0));
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            knob(ui, None, 0.0, k(54.0), "\u{00b7}\u{00b7}\u{00b7}", k);
                        });
                        ui.add_space(k(10.0));
                        ui.vertical(|ui| {
                            knob(ui, None, 0.0, k(54.0), "\u{00b7}\u{00b7}\u{00b7}", k);
                        });
                    });
                });

                ui.add_space(k(26.0));

                // Display: one big envelope panel with the in/out waveform overlaid
                // behind it (in phase with the envelope), plus the GR meter. Stretched
                // to fill the remaining width and to end level with the knob column.
                ui.vertical(|ui| {
                    curve_panel(ui, shared, ui_state, panel_w, k(546.0), k);
                    ui.add_space(k(10.0));
                    gr_meter(ui, shared, panel_w, k);
                });
            });
        });
}

/// Top bar: logo on the left; PRO toggle and the rate control (halve/double buttons
/// around a number starting at 1) on the right. `k` scales sizes to the actual window.
fn header(
    ui: &mut egui::Ui,
    params: &Arc<DuckyParams>,
    setter: &ParamSetter,
    ui_state: &mut UiState,
    k: impl Fn(f32) -> f32,
) {
    ui.add_space(k(14.0));
    ui.horizontal(|ui| {
        ui.add_space(k(22.0));
        ui.label(
            egui::RichText::new("DUCKY")
                .font(egui::FontId::proportional(k(24.0 * FONT_SCALE)))
                .strong()
                .color(TEXT),
        );
        ui.label(
            egui::RichText::new("\u{00b7}") // middle dot
                .font(egui::FontId::proportional(k(24.0 * FONT_SCALE)))
                .color(ACCENT),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(k(22.0));

            // PRO toggle (rightmost)
            let (fill, txt) = if ui_state.pro {
                (ACCENT, BG)
            } else {
                (egui::Color32::TRANSPARENT, DIM)
            };
            let pro_btn = egui::Button::new(
                egui::RichText::new("PRO")
                    .font(egui::FontId::proportional(k(11.0 * FONT_SCALE)))
                    .strong()
                    .color(txt),
            )
            .fill(fill)
            .stroke(egui::Stroke::new(
                1.0_f32,
                if ui_state.pro { ACCENT } else { BORDER },
            ));
            if ui.add(pro_btn).clicked() {
                ui_state.pro = !ui_state.pro;
            }

            ui.add_space(k(14.0));

            // Rate control, forced left-to-right so it reads [÷2] [1] [×2]
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let exp = params.rate.value();
                if small_button(ui, "\u{00f7}2", &k).clicked() && exp > -3 {
                    // ÷2: halve the rate
                    set_int_param(setter, &params.rate, exp - 1);
                }
                ui.label(
                    egui::RichText::new(dsp::rate_label(exp))
                        .font(egui::FontId::monospace(k(15.0 * FONT_SCALE)))
                        .color(TEXT),
                );
                if small_button(ui, "\u{00d7}2", &k).clicked() && exp < 3 {
                    // ×2: double the rate
                    set_int_param(setter, &params.rate, exp + 1);
                }
            });
        });
    });
}

fn small_button(ui: &mut egui::Ui, text: &str, k: impl Fn(f32) -> f32) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(k(11.0 * FONT_SCALE)).color(DIM))
            .small()
            .fill(PANEL)
            .stroke(egui::Stroke::new(1.0_f32, BORDER)),
    )
}

fn set_int_param(setter: &ParamSetter, param: &IntParam, value: i32) {
    setter.begin_set_parameter(param);
    setter.set_parameter(param, value);
    setter.end_set_parameter(param);
}

fn centered_text(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        font,
        color,
    );
}

/// A custom rotary knob for a `[0, 1]` parameter. Drag vertically, scroll, or double-click
/// to reset. Pass `param: None` to render a disabled placeholder knob. The label and value
/// are drawn underneath. `k` scales the fixed sizes to the actual window.
fn knob(
    ui: &mut egui::Ui,
    param: Option<(&FloatParam, &ParamSetter)>,
    default: f32,
    size: f32,
    label: &str,
    k: impl Fn(f32) -> f32 + Copy,
) -> egui::Response {
    let enabled = param.is_some();
    let small = size < k(90.0);
    let arc_w = if small { 4.0_f32 } else { 7.0_f32 };
    let sense = if enabled {
        egui::Sense::drag()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), sense);

    let mut value = param.map(|(p, _)| p.value()).unwrap_or(0.0);
    if enabled {
        if response.dragged() {
            value -= response.drag_delta().y * 0.006;
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y + i.raw_scroll_delta.y);
            if scroll != 0.0 {
                value += scroll * 0.0008;
            }
        }
        if response.double_clicked() {
            value = default;
        }
        let new_value = value.clamp(0.0, 1.0);
        if let Some((p, setter)) = param {
            if new_value != p.value() {
                setter.begin_set_parameter(p);
                setter.set_parameter(p, new_value);
                setter.end_set_parameter(p);
            }
            value = p.value();
        }
    }

    let painter = ui.painter();
    let center = rect.center();
    let radius = size / 2.0 - k(6.0);

    // 270-degree sweep starting at the bottom-left (7:30 position).
    let start = 0.75 * PI;
    let sweep = 1.5 * PI;
    let norm = value.clamp(0.0, 1.0);

    let arc = |from: f32, to: f32| -> Vec<egui::Pos2> {
        let steps = (((to - from).abs() / sweep) * 64.0).ceil().max(2.0) as usize;
        (0..=steps)
            .map(|i| {
                let a = from + (to - from) * i as f32 / steps as f32;
                center + radius * egui::vec2(a.cos(), a.sin())
            })
            .collect()
    };

    let track_col = if enabled { TRACK } else { TRACK.linear_multiply(0.5) };
    painter.add(egui::Shape::line(
        arc(start, start + sweep),
        egui::Stroke::new(arc_w, track_col),
    ));
    if enabled && norm > 0.001 {
        painter.add(egui::Shape::line(
            arc(start, start + sweep * norm),
            egui::Stroke::new(arc_w, ACCENT),
        ));
    }

    painter.circle_filled(center, radius * 0.66, if enabled { PANEL } else { INSET });
    painter.circle_stroke(
        center,
        radius * 0.66,
        egui::Stroke::new(1.0_f32, if enabled { BORDER } else { TRACK }),
    );
    if enabled {
        let a = start + sweep * norm;
        let dir = egui::vec2(a.cos(), a.sin());
        painter.line_segment(
            [
                center + dir * (radius * 0.30),
                center + dir * (radius * 0.92),
            ],
            egui::Stroke::new(if small { 2.5_f32 } else { 3.5_f32 }, TEXT),
        );
    }

    ui.add_space(k(3.0));
    let dim = if enabled { DIM } else { DIM.linear_multiply(0.5) };
    centered_text(
        ui,
        size,
        if small { k(11.0 * FONT_SCALE) } else { k(14.0 * FONT_SCALE) },
        label,
        egui::FontId::proportional(if small { k(8.5 * FONT_SCALE) } else { k(10.0 * FONT_SCALE) }),
        dim,
    );
    let value_text = if enabled {
        format!("{:.0}%", value * 100.0)
    } else {
        "\u{00b7}\u{00b7}\u{00b7}".to_string()
    };
    centered_text(
        ui,
        size,
        if small { k(15.0 * FONT_SCALE) } else { k(19.0 * FONT_SCALE) },
        &value_text,
        egui::FontId::proportional(if small { k(11.0 * FONT_SCALE) } else { k(14.0 * FONT_SCALE) }),
        if enabled { ACCENT } else { dim },
    );

    response
}

// The graph plots GAIN in dB: 0 dB at the top, -MAX_DEPTH_DB at the bottom. Envelope
// values are duck amounts (1.0 = full duck), so env maps to the bottom of the plot.
fn graph_to_screen(x: f32, env: f32, plot: egui::Rect) -> egui::Pos2 {
    egui::pos2(
        plot.left() + x * plot.width(),
        plot.top() + env * plot.height(),
    )
}

fn screen_to_graph(pos: egui::Pos2, plot: egui::Rect) -> (f32, f32) {
    let x = ((pos.x - plot.left()) / plot.width()).clamp(0.0, 0.99);
    let y = ((pos.y - plot.top()) / plot.height()).clamp(0.0, 1.0);
    (x, y)
}

fn hit_point(pts: &[(f32, f32)], pos: egui::Pos2, plot: egui::Rect, max_d: f32) -> Option<usize> {
    let mut best = None;
    let mut best_d = max_d;
    for (i, &(x, y)) in pts.iter().enumerate() {
        let d = (graph_to_screen(x, y, plot) - pos).length();
        if d < best_d {
            best_d = d;
            best = Some(i);
        }
    }
    best
}

/// The ducking-curve graph over one cycle, with a playhead. In pro mode the points are
/// editable: double-click empty space to add, double-click a point to remove, drag to move.
fn curve_panel(
    ui: &mut egui::Ui,
    shared: &Arc<SharedFx>,
    ui_state: &mut UiState,
    width: f32,
    height: f32,
    k: impl Fn(f32) -> f32 + Copy,
) {
    let sense = if ui_state.pro {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), sense);
    let painter = ui.painter();
    painter.rect_filled(rect, k(10.0), INSET);
    painter.rect_stroke(
        rect,
        k(10.0),
        egui::Stroke::new(1.0_f32, BORDER),
        egui::StrokeKind::Inside,
    );

    let label_font = egui::FontId::proportional(k(9.0 * FONT_SCALE));
    let plot = egui::Rect::from_min_size(
        egui::pos2(rect.left() + k(46.0), rect.top() + k(10.0)),
        egui::vec2(
            rect.width() - k(46.0) - k(10.0),
            rect.height() - k(10.0) - k(24.0),
        ),
    );

    // In/out waveform as a muted background layer, drawn in envelope phase so it lines
    // up with the envelope: one cycle of audio spans the full plot width.
    let wave = shared.wave.lock().unwrap().snapshot();
    if wave.len() > 1 {
        let mid = plot.center().y;
        let x_of = |t: f32| egui::pos2(plot.left() + t.clamp(0.0, 1.0) * plot.width(), 0.0).x;
        let y_of = |v: f32| mid - v * plot.height() * 0.42;
        let in_pts: Vec<egui::Pos2> = wave
            .iter()
            .map(|&(t, i, _)| egui::pos2(x_of(t), y_of(i)))
            .collect();
        let out_pts: Vec<egui::Pos2> = wave
            .iter()
            .map(|&(t, _, o)| egui::pos2(x_of(t), y_of(o)))
            .collect();
        painter.line_segment(
            [egui::pos2(plot.left(), mid), egui::pos2(plot.right(), mid)],
            egui::Stroke::new(1.0_f32, TRACK),
        );
        painter.add(egui::Shape::line(
            in_pts,
            egui::Stroke::new(1.0_f32, IN_WAVE.linear_multiply(0.45)),
        ));
        painter.add(egui::Shape::line(
            out_pts,
            egui::Stroke::new(1.0_f32, ACCENT.linear_multiply(0.5)),
        ));
    }
    painter.text(
        egui::pos2(plot.left() + k(2.0), rect.top() + k(6.0)),
        egui::Align2::LEFT_TOP,
        "IN",
        label_font.clone(),
        IN_WAVE.linear_multiply(0.7),
    );
    painter.text(
        egui::pos2(rect.right() - k(34.0), rect.top() + k(6.0)),
        egui::Align2::LEFT_TOP,
        "OUT",
        label_font.clone(),
        ACCENT.linear_multiply(0.7),
    );
    if !shared.playing.load(Ordering::Relaxed) {
        painter.text(
            egui::pos2(rect.right() - k(8.0), rect.bottom() - k(6.0)),
            egui::Align2::RIGHT_BOTTOM,
            "paused",
            label_font.clone(),
            DIM,
        );
    }

    // dB grid lines with labels (0 dB at the top, -24 dB at the bottom).
    for db in [0.0f32, -6.0, -12.0, -18.0, -24.0] {
        let y = plot.top() + (-db / MAX_DEPTH_DB) * plot.height();
        painter.line_segment(
            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
            egui::Stroke::new(1.0_f32, TRACK.linear_multiply(0.55)),
        );
        painter.text(
            egui::pos2(rect.left() + k(5.0), y),
            egui::Align2::LEFT_CENTER,
            format!("{db:.0}"),
            label_font.clone(),
            DIM,
        );
    }

    // Beat ticks (quarters of the cycle).
    for q in 0..=4 {
        let x = plot.left() + plot.width() * q as f32 / 4.0;
        painter.line_segment(
            [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
            egui::Stroke::new(1.0_f32, TRACK.linear_multiply(0.4)),
        );
    }

    // In pro mode an untouched curve is described by just two envelope points: the peak
    // at the cycle start and a release point where the envelope has decayed to ~2%,
    // so the recovery ("back-up") edge is sharp but still smooth.
    if ui_state.pro && !ui_state.custom_points {
        let mut guard = shared.points.lock().unwrap();
        if guard.len() > 2 {
            let y0 = dsp::envelope_from_points(0.0, &guard);
            let mut x1 = 0.5_f32;
            let mut y1 = dsp::envelope_from_points(0.5, &guard);
            let mut x = 0.02_f32;
            while x < 0.95 {
                let e = dsp::envelope_from_points(x, &guard);
                if e <= 0.02 {
                    x1 = x;
                    y1 = e;
                    break;
                }
                x += 0.01;
            }
            *guard = vec![(0.0, y0), (x1, y1)];
        }
    }

    // The curve itself, sampled from the current points.
    let pts = shared.points.lock().unwrap().clone();
    let n = 160;
    let curve_pts: Vec<egui::Pos2> = (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let env = dsp::envelope_from_points(t, &pts);
            graph_to_screen(t, env, plot)
        })
        .collect();
    // The envelope as a line only — the waveform background stays visible behind it.
    painter.add(egui::Shape::line(curve_pts, egui::Stroke::new(2.0_f32, ACCENT)));

    // Playhead at the current cycle position.
    let ph = shared.beat_phase.load(Ordering::Relaxed).clamp(0.0, 1.0);
    let x = plot.left() + ph * plot.width();
    painter.line_segment(
        [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
        egui::Stroke::new(1.5_f32, TEXT.linear_multiply(0.55)),
    );

    // Pro-mode point editing.
    if ui_state.pro {
        for (i, &(px, py)) in pts.iter().enumerate() {
            let p = graph_to_screen(px, py, plot);
            let active = ui_state.drag_point == Some(i);
            painter.circle_filled(p, k(5.0), if active { TEXT } else { ACCENT });
            painter.circle_stroke(p, k(5.0), egui::Stroke::new(1.0_f32, BG));
        }

        let pos = response.interact_pointer_pos();
        if response.double_clicked() {
            if let Some(pos) = pos {
                let mut guard = shared.points.lock().unwrap();
                if let Some(idx) = hit_point(&guard, pos, plot, k(12.0)) {
                    if guard.len() > 2 {
                        guard.remove(idx);
                        ui_state.custom_points = true;
                    }
                } else if guard.len() < MAX_POINTS {
                    let (x, y) = screen_to_graph(pos, plot);
                    let at = guard.iter().position(|&(px, _)| px > x).unwrap_or(guard.len());
                    guard.insert(at, (x, y));
                    ui_state.custom_points = true;
                }
            }
        }
        if response.drag_started() {
            if let Some(pos) = pos {
                ui_state.drag_point = hit_point(&pts, pos, plot, k(12.0));
            }
        }
        if response.dragged() {
            if let (Some(idx), Some(pos)) = (ui_state.drag_point, pos) {
                let (x, y) = screen_to_graph(pos, plot);
                let mut guard = shared.points.lock().unwrap();
                let prev_x = if idx > 0 { Some(guard[idx - 1].0) } else { None };
                let next_x = if idx + 1 < guard.len() {
                    Some(guard[idx + 1].0)
                } else {
                    None
                };
                if let Some(p) = guard.get_mut(idx) {
                    let eps = 0.01;
                    let mut x = x.clamp(0.0, 0.99);
                    if let Some(px) = prev_x {
                        x = x.max(px + eps);
                    }
                    if let Some(nx) = next_x {
                        x = x.min(nx - eps);
                    }
                    *p = (x, y);
                    ui_state.custom_points = true;
                }
            }
        }
        if response.drag_stopped() {
            ui_state.drag_point = None;
        }

        painter.text(
            egui::pos2(plot.left(), rect.bottom() - k(17.0)),
            egui::Align2::LEFT_TOP,
            "dbl-click: add/remove \u{00b7} drag: move",
            label_font.clone(),
            DIM,
        );
    } else {
        painter.text(
            egui::pos2(plot.left(), rect.bottom() - k(17.0)),
            egui::Align2::LEFT_TOP,
            "one cycle",
            label_font.clone(),
            DIM,
        );
        painter.text(
            egui::pos2(plot.right(), rect.bottom() - k(17.0)),
            egui::Align2::RIGHT_TOP,
            "gain (dB)",
            label_font,
            DIM,
        );
    }
}

/// Horizontal gain-reduction meter driven by the value shared from the audio thread.
fn gr_meter(ui: &mut egui::Ui, shared: &Arc<SharedFx>, width: f32, k: impl Fn(f32) -> f32) {
    let height = k(24.0);
    let (rect, _response) =
        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter();

    painter.text(
        egui::pos2(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        "GR",
        egui::FontId::proportional(k(10.0 * FONT_SCALE)),
        DIM,
    );

    let bar = egui::Rect::from_min_size(
        egui::pos2(rect.left() + k(22.0), rect.center().y - k(5.0)),
        egui::vec2(width - k(22.0) - k(62.0), k(10.0)),
    );
    let gr = shared.gr_db.load(Ordering::Relaxed);
    let frac = (-gr / MAX_DEPTH_DB).clamp(0.0, 1.0);

    painter.rect_filled(bar, k(5.0), TRACK);
    if frac > 0.001 {
        let fill_rect =
            egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * frac, bar.height()));
        painter.rect_filled(fill_rect, k(5.0), ACCENT);
    }

    painter.text(
        egui::pos2(rect.right(), rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format!("{gr:.1} dB"),
        egui::FontId::proportional(k(12.0 * FONT_SCALE)),
        if frac > 0.01 { ACCENT } else { DIM },
    );
}
