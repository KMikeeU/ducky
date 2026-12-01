//! Ducky — a CLAP ducking plugin like Kickstart, but driven by an internal
//! tempo-synced envelope instead of a sidechain. The envelope is an editable
//! point curve (see the editor's pro mode); `delay`, `attack` and `recovery`
//! regenerate the default duck shape, `mix` is the dry/wet control and `rate`
//! sets the cycle length in beats (2^exp).

pub mod dsp;
pub mod editor;

use nih_plug::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Default value of the delay parameter: the flat duck peak at the cycle start is
/// moderately wide by default (hold width ~0.14 of the cycle).
pub const DEFAULT_DELAY: f32 = 0.1;

/// Default value of the attack parameter. Fairly high so the default duck is narrow,
/// but the envelope is always smooth (smoothstep interpolation + a ~2 ms gain
/// smoother), so it never pops.
pub const DEFAULT_ATTACK: f32 = 0.65;

/// Default value of the recovery parameter: the max — the end-of-cycle ramp starts as
/// late (shortest) as possible by default.
pub const DEFAULT_RECOVERY: f32 = 1.0;

/// The editor's design size in logical pixels. `draw_frame` scales the whole UI via
/// `pixels_per_point` so this layout always fits the actual host window, even when the
/// DAW opens the plugin window smaller than this.
pub const EDITOR_W: u32 = 540;
pub const EDITOR_H: u32 = 700;

/// Number of (phase, input, output) samples kept for the waveform display. The audio
/// thread decimates so that this many samples span exactly one envelope cycle, letting
/// the waveform be drawn in phase with the envelope across the full panel width.
pub const WAVE_CAP: usize = 2048;

/// A ring buffer of recent `(cycle_phase, input, output)` samples, shared with the GUI.
pub struct WaveRing {
    buf: [(f32, f32, f32); WAVE_CAP],
    write: usize,
    count: usize,
}

impl Default for WaveRing {
    fn default() -> Self {
        Self::new()
    }
}

impl WaveRing {
    pub fn new() -> Self {
        Self {
            buf: [(0.0, 0.0, 0.0); WAVE_CAP],
            write: 0,
            count: 0,
        }
    }

    pub fn push(&mut self, v: (f32, f32, f32)) {
        self.buf[self.write] = v;
        self.write = (self.write + 1) % WAVE_CAP;
        if self.count < WAVE_CAP {
            self.count += 1;
        }
    }

    /// Oldest-to-newest snapshot for drawing.
    pub fn snapshot(&self) -> Vec<(f32, f32, f32)> {
        (0..self.count)
            .map(|i| {
                let idx = (self.write + WAVE_CAP - self.count + i) % WAVE_CAP;
                self.buf[idx]
            })
            .collect()
    }
}

/// State shared between the audio thread and the editor.
pub struct SharedFx {
    /// The editable ducking curve: sorted `(x, y)` points, `x` in `[0, 1)` across one cycle.
    pub points: Arc<Mutex<Vec<(f32, f32)>>>,
    /// Current gain reduction in dB (0 ..= -MAX_DEPTH_DB), for the meter.
    pub gr_db: Arc<AtomicF32>,
    /// Current position in the cycle, for the playhead.
    pub beat_phase: Arc<AtomicF32>,
    /// Recent in/out waveform.
    pub wave: Arc<Mutex<WaveRing>>,
    /// Whether the host transport is playing (visualization freezes when paused).
    pub playing: Arc<AtomicBool>,
}

pub struct Ducky {
    params: Arc<DuckyParams>,
    shared: Arc<SharedFx>,
    sample_rate: f32,
    /// Position within the current cycle, in `[0, 1)`.
    phase: f32,
    /// Unwrapped position in cycles (not wrapped to `[0, 1)`), kept in f64 and resynced
    /// from the host's beat position every buffer. The cycle wrap is detected from this
    /// (the integer part changes) rather than by comparing consecutive wrapped phases,
    /// which misfires whenever the host-resynced phase lands a hair behind the accumulated
    /// one and would restart the waveform grid mid-cycle.
    cycle_pos: f64,
    /// One-pole smoothed gain, so point edits and curve changes never click.
    gain_state: f32,
    gain_coeff: f32,
    /// Last seen plain parameter values, to detect changes and regenerate default points.
    last_delay: f32,
    last_attack: f32,
    last_recovery: f32,
    /// Next envelope phase at which to record a waveform sample (fixed 1/WAVE_CAP grid,
    /// reset to 0 at each cycle wrap so the first sample of every cycle is at phase 0).
    wave_next_x: f32,
    /// The cycle (integer part of `cycle_pos`) the waveform grid was last reset for.
    wave_cycle: f64,
}

#[derive(Params)]
pub struct DuckyParams {
    #[persist = "editor-state"]
    pub editor_state: Arc<nih_plug_egui::EguiState>,

    /// Slope of the attack after the duck peak at the cycle start: 0% = sharp and
    /// early, 100% = a long, gradual slope reaching later in the cycle.
    /// (Param id stays "curve" for saved host sessions.)
    #[id = "curve"]
    pub curve: FloatParam,

    /// Dry/wet mix: 0% = fully dry, 100% = fully ducked.
    #[id = "mix"]
    pub mix: FloatParam,

    /// Cycle length in beats as 2^exp: -3 = 1/8 (every 8th note), 0 = 1 (every beat), 3 = 8.
    #[id = "rate"]
    pub rate: IntParam,

    /// Where in the cycle the recovery ramp sits, at the end of each cycle where the
    /// envelope climbs back to the duck peak. Independent of `delay` and `curve`.
    /// High = the ramp starts later (shortest, down to instantaneous at 100%),
    /// low = a long, gradual ramp starting earlier.
    #[id = "recovery"]
    pub recovery: FloatParam,

    /// Width of the flat duck peak at the very start of each cycle (the first curve
    /// point). High = the envelope dwells longer at full duck before the attack slope
    /// (capped so it never overlaps the attack slope or recovery ramp).
    #[id = "delay"]
    pub delay: FloatParam,
}

impl Default for Ducky {
    fn default() -> Self {
        Self {
            params: Arc::new(DuckyParams::default()),
            shared: Arc::new(SharedFx {
                points: Arc::new(Mutex::new(dsp::default_points(
                    DEFAULT_DELAY,
                    DEFAULT_ATTACK,
                    DEFAULT_RECOVERY,
                ))),
                gr_db: Arc::new(AtomicF32::new(0.0)),
                beat_phase: Arc::new(AtomicF32::new(0.0)),
                wave: Arc::new(Mutex::new(WaveRing::new())),
                playing: Arc::new(AtomicBool::new(false)),
            }),
            sample_rate: 44_100.0,
            phase: 0.0,
            cycle_pos: 0.0,
            gain_state: 1.0,
            gain_coeff: 0.01,
            last_delay: f32::NAN,
            last_attack: f32::NAN,
            last_recovery: f32::NAN,
            wave_next_x: 0.0,
            wave_cycle: 0.0,
        }
    }
}

impl Default for DuckyParams {
    fn default() -> Self {
        Self {
            // Sized to fit the content: 22 margin + 118 knob column + 26 gap + 352 panels + 22 margin
            // wide; header + knob column (big knobs + 2x2 small knobs) tall.
            editor_state: nih_plug_egui::EguiState::from_size(EDITOR_W, EDITOR_H),

            curve: FloatParam::new(
                "Attack",
                DEFAULT_ATTACK,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_smoother(SmoothingStyle::Linear(20.0))
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),

            mix: FloatParam::new("Mix", 1.0, FloatRange::Linear { min: 0.0, max: 1.0 })
                .with_smoother(SmoothingStyle::Linear(20.0))
                .with_unit("%")
                .with_value_to_string(formatters::v2s_f32_percentage(0))
                .with_string_to_value(formatters::s2v_f32_percentage()),

            rate: IntParam::new("Rate", 0, IntRange::Linear { min: -3, max: 3 })
                .with_value_to_string(Arc::new(dsp::rate_label)),

            recovery: FloatParam::new(
                "Recovery",
                DEFAULT_RECOVERY,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_smoother(SmoothingStyle::Linear(20.0))
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),

            delay: FloatParam::new(
                "Delay",
                DEFAULT_DELAY,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_smoother(SmoothingStyle::Linear(20.0))
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
        }
    }
}

impl Plugin for Ducky {
    const NAME: &'static str = "Ducky";
    const VENDOR: &'static str = "Ducky Audio";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: Some(new_nonzero_u32(2)),
            main_output_channels: Some(new_nonzero_u32(2)),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: Some(new_nonzero_u32(1)),
            main_output_channels: Some(new_nonzero_u32(1)),
            ..AudioIOLayout::const_default()
        },
    ];

    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::spawn(self.params.clone(), self.shared.clone())
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.sample_rate = buffer_config.sample_rate;
        // ~2 ms one-pole smoother on the applied gain.
        self.gain_coeff = 1.0 - (-1.0 / (0.002 * buffer_config.sample_rate as f64)).exp() as f32;
        true
    }

    fn reset(&mut self) {
        self.phase = 0.0;
        self.cycle_pos = 0.0;
        self.gain_state = 1.0;
        self.wave_next_x = 0.0;
        self.wave_cycle = 0.0;
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let transport = context.transport();
        let playing = transport.playing;
        let bpm = transport.tempo.unwrap_or(dsp::DEFAULT_BPM).clamp(20.0, 999.0);
        let cycle_beats = f32::exp2(self.params.rate.value() as f32);
        let samples_per_cycle = self.sample_rate as f64 * 60.0 / bpm * cycle_beats as f64;

        // Lock the duck to the host's beat grid when the position is available. The
        // unwrapped position is kept in f64 (the host's beat position is f64-exact), so
        // the per-buffer resync can never lose precision the way an f32 phase would.
        if playing {
            if let Some(pos_beats) = transport.pos_beats() {
                self.cycle_pos = pos_beats / cycle_beats as f64;
                self.phase = self.cycle_pos.fract() as f32;
            }
        }

        // A change to the delay, attack or recovery parameters regenerates the default
        // point set. (Editing points directly in the editor's pro mode does not touch
        // the parameters.)
        let delay_plain = self.params.delay.value();
        let attack_plain = self.params.curve.value();
        let recovery_plain = self.params.recovery.value();
        if delay_plain != self.last_delay
            || attack_plain != self.last_attack
            || recovery_plain != self.last_recovery
        {
            self.last_delay = delay_plain;
            self.last_attack = attack_plain;
            self.last_recovery = recovery_plain;
            *self.shared.points.lock().unwrap() =
                dsp::default_points(delay_plain, attack_plain, recovery_plain);
        }

        // Copy the points to a stack array so the audio loop never locks.
        let mut pts_buf = [(0.0f32, 0.0f32); dsp::MAX_POINTS];
        let n_pts = {
            let guard = self.shared.points.lock().unwrap();
            let n = guard.len().min(dsp::MAX_POINTS);
            pts_buf[..n].copy_from_slice(&guard[..n]);
            n
        };

        let editor_open = self.params.editor_state.is_open();
        if editor_open {
            self.shared.playing.store(playing, Ordering::Relaxed);
        }
        // The visualization (playhead, GR meter, waveform) freezes while the DAW is paused.
        let visuals = editor_open && playing;

        for channel_samples in buffer.iter_samples() {
            let mix = self.params.mix.smoothed.next();
            let t = self.phase;
            let env = dsp::envelope_from_points(t, &pts_buf[..n_pts]);
            let target = dsp::mix_gain(mix, dsp::gain_from_envelope(env));
            self.gain_state += self.gain_coeff * (target - self.gain_state);
            let g = self.gain_state;

            if visuals {
                self.shared
                    .gr_db
                    .store(-dsp::MAX_DEPTH_DB * env, Ordering::Relaxed);
                self.shared.beat_phase.store(t, Ordering::Relaxed);
            }

            let n_ch = channel_samples.len() as f32;
            let mut in_sum = 0.0f32;
            for sample in channel_samples {
                let v = *sample;
                in_sum += v;
                *sample = v * g;
            }

            if visuals {
                // Record the waveform on a fixed phase grid (one sample per 1/WAVE_CAP of
                // the cycle), so one envelope cycle spans the full panel width and the
                // first sample of each cycle sits exactly at phase 0 (the left edge).
                // The wrap is detected from the unwrapped cycle position, not from a
                // backward step in the wrapped phase: the phase is resynced from the
                // host every buffer and can land slightly behind the accumulated value
                // without a cycle actually wrapping, which would restart the grid
                // mid-cycle and shift the displayed waveform. Each sample is stored
                // with its true phase, so the display stays beat-aligned regardless.
                let cycle = self.cycle_pos.floor();
                if cycle != self.wave_cycle {
                    self.wave_cycle = cycle;
                    self.wave_next_x = 0.0; // cycle wrapped
                }
                let mut guard = 0;
                while t >= self.wave_next_x && guard < WAVE_CAP {
                    let avg = in_sum / n_ch;
                    self.shared
                        .wave
                        .lock()
                        .unwrap()
                        .push((t, avg, avg * g));
                    self.wave_next_x += 1.0 / WAVE_CAP as f32;
                    guard += 1;
                }
                if self.wave_next_x >= 1.0 {
                    self.wave_next_x -= 1.0;
                }
            }

            if playing {
                self.cycle_pos += 1.0 / samples_per_cycle;
                self.phase = self.cycle_pos.fract() as f32;
            }
        }

        ProcessStatus::Normal
    }
}

impl ClapPlugin for Ducky {
    const CLAP_ID: &'static str = "com.ducky-audio.ducky";
    const CLAP_DESCRIPTION: Option<&'static str> = Some(
        "Tempo-synced ducking with an editable point curve, dry/wet mix and rate control. \
         No sidechain needed.",
    );
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Compressor,
        ClapFeature::Stereo,
        ClapFeature::Mono,
    ];
}

nih_export_clap!(Ducky);
