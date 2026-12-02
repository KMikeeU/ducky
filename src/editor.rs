//! The egui editor: a dark, minimal UI with big knobs (Attack, Mix) and small knobs
//! (Recovery, Delay), an in/out waveform
//! display, and a live ducking-curve graph with a playhead.
//!
//! `apply_visuals` and `draw_frame` are public so the headless renderer in
//! `examples/screenshot.rs` can draw the exact same UI without a window.

use crate::dsp;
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

pub fn spawn(params: Arc<DuckyParams>, shared: Arc<SharedFx>) -> Option<Box<dyn Editor>> {
    let egui_state = params.editor_state.clone();
    create_egui_editor(
        egui_state,
        (),
        |ctx, _state| apply_visuals(ctx),
        move |ctx, setter, _state| {
            draw_frame(ctx, &params, setter, &shared);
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
) {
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
            header(ui, params, setter, k);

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
                    curve_panel(ui, shared, panel_w, k(546.0), k);
                });
            });
        });
}

/// Top bar: logo on the left; the rate control (halve/double buttons around a number
/// starting at 1) at the top right. `k` scales sizes to the actual window.
fn header(
    ui: &mut egui::Ui,
    params: &Arc<DuckyParams>,
    setter: &ParamSetter,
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

        // Claim the full remaining header width and right-align the rate control in it
        // (a plain with_layout child sizes itself to its content, which leaves the
        // control next to the logo on the left instead of at the right edge). In a
        // right-to-left layout the first widget added sits at the right edge, so the
        // [÷2] [1] [×2] control is added in reverse visual order.
        let remaining = ui.available_rect_before_wrap();
        ui.allocate_ui_with_layout(
            remaining.size(),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.add_space(k(22.0));
                let exp = params.rate.value();
                if small_button(ui, "\u{00d7}2", &k).clicked() && exp < 3 {
                    // ×2: double the rate
                    set_int_param(setter, &params.rate, exp + 1);
                }
                ui.label(
                    egui::RichText::new(dsp::rate_label(exp))
                        .font(egui::FontId::monospace(k(15.0 * FONT_SCALE)))
                        .color(TEXT),
                );
                if small_button(ui, "\u{00f7}2", &k).clicked() && exp > -3 {
                    // ÷2: halve the rate
                    set_int_param(setter, &params.rate, exp - 1);
                }
            },
        );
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

// The graph plots the envelope directly: full duck at the bottom, no duck at the top.
fn graph_to_screen(x: f32, env: f32, plot: egui::Rect) -> egui::Pos2 {
    egui::pos2(
        plot.left() + x * plot.width(),
        plot.top() + env * plot.height(),
    )
}

/// The ducking-curve graph over one cycle, with a playhead.
fn curve_panel(
    ui: &mut egui::Ui,
    shared: &Arc<SharedFx>,
    width: f32,
    height: f32,
    k: impl Fn(f32) -> f32 + Copy,
) {
    let (rect, _response) = ui.allocate_exact_size(
        egui::vec2(width, height),
        egui::Sense::hover(),
    );

    let painter = ui.painter();
    painter.rect_filled(rect, k(10.0), INSET);
    painter.rect_stroke(
        rect,
        k(10.0),
        egui::Stroke::new(1.0_f32, BORDER),
        egui::StrokeKind::Inside,
    );

    let plot = egui::Rect::from_min_size(
        egui::pos2(rect.left() + k(10.0), rect.top() + k(10.0)),
        egui::vec2(
            rect.width() - k(10.0) - k(10.0),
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
    // Paused indicator: a pause symbol (two bars) in the top-left of the visualizer.
    if !shared.playing.load(Ordering::Relaxed) {
        let bar_w = k(3.0);
        let bar_h = k(11.0);
        let gap = k(2.5);
        let top_left = egui::pos2(plot.left() + k(2.0), rect.top() + k(6.0));
        for i in 0..2 {
            let bar = egui::Rect::from_min_size(
                top_left + egui::vec2((bar_w + gap) * i as f32, 0.0),
                egui::vec2(bar_w, bar_h),
            );
            painter.rect_filled(bar, 0.0, DIM);
        }
    }

    // Beat ticks (quarters of the cycle).
    for q in 0..=4 {
        let x = plot.left() + plot.width() * q as f32 / 4.0;
        painter.line_segment(
            [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
            egui::Stroke::new(1.0_f32, TRACK.linear_multiply(0.4)),
        );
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

}

