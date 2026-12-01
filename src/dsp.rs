//! Pure DSP math for Ducky's automated ducking envelope.
//!
//! There is no sidechain input: the ducking is driven by an internal envelope that
//! repeats once per cycle (one quarter note by default, halvable/doublable via the
//! rate parameter). The envelope is defined by a set of control points across one
//! cycle and interpolated periodically with a smoothstep curve, so it is always
//! continuous — no pops at the cycle boundary.
//!
//! The default envelope is asymmetric: a flat duck peak at the cycle start whose width
//! is set by `delay` (the first point), an attack fall whose steepness is set by
//! `attack` (sharp by default), then silence until a smooth recovery ramp at the very
//! end of the cycle whose steepness is set by `recovery` (independent of the other
//! two). The end ramp climbs back to the peak so the envelope is periodic.

/// Maximum gain reduction applied at the peak of the duck, in dB.
pub const MAX_DEPTH_DB: f32 = 24.0;

/// Fallback tempo when the host does not provide one.
pub const DEFAULT_BPM: f64 = 120.0;

/// Maximum number of editable curve points.
pub const MAX_POINTS: usize = 128;

/// Number of points the default curve is sampled into. Dense enough that the sharp
/// default recovery/attack edges are represented within a few percent.
const DEFAULT_POINT_SAMPLES: usize = 96;

/// Maximum span of the smooth recovery ramp at the end of each cycle, as a fraction of
/// the cycle. The ramp climbs back to the peak so the envelope is periodic:
/// env(1-) == env(0) == 1, so no pop at the boundary.
const MAX_RECOVERY_SPAN: f32 = 0.40;
/// Minimum span of the recovery ramp: 0 (at `recovery` = 1 the ramp is instantaneous;
/// the point-sampled curve and the ~2 ms gain smoother keep it click-free).
const MIN_RECOVERY_SPAN: f32 = 0.0;
/// Minimum span of the attack slope: tiny but non-zero, so at `attack` = 0 the fall is
/// effectively instantaneous while env(0) stays exactly 1.0 (no discontinuity).
const MIN_ATTACK_SPAN: f32 = 0.001;
/// Maximum span of the attack slope, as a fraction of the cycle.
const MAX_ATTACK_SPAN: f32 = 0.30;

fn smoothstep(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// The default envelope at cycle position `t` (in `[0, 1)`).
///
/// - `delay` (0..1): width of the flat duck peak at the very start of the cycle (the
///   first point) — 0 means no flat peak, high values dwell longer at full duck before
///   the attack slope, up to ~0.9 of the cycle. The peak is capped so it never
///   overlaps the attack slope or recovery ramp.
/// - `attack` (0..1): how late the attack slope after the peak reaches — high values
///   give a long, gradual slope that ends later in the cycle, 0 is effectively
///   instantaneous (a tiny but non-zero span, so env(0) stays exactly 1.0).
/// - `recovery` (0..1): how late the recovery ramp at the very end of the cycle starts,
///   where the envelope climbs back to the duck peak — high values give a short ramp
///   (down to instantaneous at 1.0), low values a long, gradual one. Independent of
///   `delay` and `attack`.
///
/// Returns a value in `[0, 1]`: `1.0` is a full duck.
pub fn envelope(t: f32, delay: f32, attack: f32, recovery: f32) -> f32 {
    let d = delay.clamp(0.0, 1.0);
    let a = attack.clamp(0.0, 1.0);
    let r = recovery.clamp(0.0, 1.0);
    let t = t - t.floor();

    // Attack slope after the peak: ~0 .. 0.30 (later at high attack, tiny at attack = 0).
    let fall_span = MIN_ATTACK_SPAN + (MAX_ATTACK_SPAN - MIN_ATTACK_SPAN) * a;
    // Recovery ramp at the end of the cycle. At rec_span == 0 the `else` branch is
    // unreachable (t < 1 always), so no div-by-zero.
    let rec_span = MAX_RECOVERY_SPAN - (MAX_RECOVERY_SPAN - MIN_RECOVERY_SPAN) * r;
    // Flat peak at the cycle start: 0 .. 0.90 (delay = 0 means no flat peak at all),
    // capped so hold_w + fall_span + rec_span <= 1 always (the zero region may be empty
    // at the extremes, but the branches stay continuous).
    let hold_w = (0.90 * d).min(1.0 - fall_span - rec_span);

    if t < hold_w {
        1.0 // duck peak (the first point)
    } else if t < hold_w + fall_span {
        // attack slope: sharp when fall_span is small
        1.0 - smoothstep((t - hold_w) / fall_span)
    } else if t < 1.0 - rec_span {
        0.0 // fully recovered
    } else {
        // smooth recovery ramp back to the peak, ending exactly at t = 1
        smoothstep((t - (1.0 - rec_span)) / rec_span)
    }
}

/// Sample the default envelope into `DEFAULT_POINT_SAMPLES` control points.
pub fn default_points(delay: f32, attack: f32, recovery: f32) -> Vec<(f32, f32)> {
    (0..DEFAULT_POINT_SAMPLES)
        .map(|i| {
            let t = i as f32 / DEFAULT_POINT_SAMPLES as f32;
            (t, envelope(t, delay, attack, recovery))
        })
        .collect()
}

/// Evaluate the envelope at cycle position `t` from a sorted set of control points
/// `(x, y)`, where `x` is the position in `[0, 1)` and `y` the duck amount in `[0, 1]`.
/// The curve wraps periodically from the last point back to the first, and segments
/// are interpolated with a smoothstep for click-free transitions.
pub fn envelope_from_points(t: f32, pts: &[(f32, f32)]) -> f32 {
    match pts.len() {
        0 => 0.0,
        1 => pts[0].1,
        _ => {
            let t = t - t.floor();
            let n = pts.len();
            // Last point with x <= t; if t is before the first point, wrap around.
            let mut i = n - 1;
            for (j, p) in pts.iter().enumerate() {
                if p.0 <= t {
                    i = j;
                } else {
                    break;
                }
            }
            let (x0, y0) = pts[i];
            let (x1, y1) = if i + 1 < n {
                pts[i + 1]
            } else {
                (pts[0].0 + 1.0, pts[0].1)
            };
            let span = x1 - x0;
            if span <= 1e-6 {
                return y0;
            }
            let u = ((t - x0) / span).clamp(0.0, 1.0);
            y0 + (y1 - y0) * smoothstep(u)
        }
    }
}

/// Linear gain for a duck amount in `[0, 1]` (`1.0` = full `MAX_DEPTH_DB` reduction).
pub fn gain_from_envelope(env: f32) -> f32 {
    10.0f32.powf(-MAX_DEPTH_DB * env.clamp(0.0, 1.0) / 20.0)
}

/// Dry/wet mix: `mix = 0` is fully dry, `mix = 1` is fully ducked.
pub fn mix_gain(mix: f32, gain: f32) -> f32 {
    1.0 - mix.clamp(0.0, 1.0) * (1.0 - gain)
}

/// Display label for the rate parameter (an exponent: the cycle length in beats is 2^exp).
pub fn rate_label(exp: i32) -> String {
    if exp >= 0 {
        (1i64 << exp).to_string()
    } else {
        format!("1/{}", 1i64 << -exp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_duck_at_cycle_start() {
        for d in [0.0, 0.35, 1.0] {
            for a in [0.0, 0.65, 1.0] {
                for r in [0.0, 0.8, 1.0] {
                    assert!(
                        (envelope(0.0, d, a, r) - 1.0).abs() < 1e-6,
                        "delay {d} attack {a} recovery {r}"
                    );
                }
            }
        }
    }

    #[test]
    fn envelope_is_periodic_and_smooth() {
        // No discontinuity at the cycle boundary: the recovery ramp ends exactly at t = 1.
        // At recovery = 1 the ramp span is 0 (instantaneous by design), so only the
        // periodicity holds there; the point-sampled curve + gain smoother cover it.
        for d in [0.0, 0.35, 1.0] {
            for a in [0.0, 0.65, 1.0] {
                for r in [0.0, 0.8, 1.0] {
                    assert!((envelope(1.0, d, a, r) - envelope(0.0, d, a, r)).abs() < 1e-6);
                    // At attack = 0 the fall is near-instantaneous (span 0.001), so the
                    // envelope legitimately moves fast right after t = 0; only check the
                    // fine-grained continuity when the attack span is wider than the probe.
                    if r < 1.0 && a > 0.0 {
                        let just_before = envelope(1.0 - 1e-4, d, a, r);
                        let just_after = envelope(1e-4, d, a, r);
                        assert!(
                            (just_before - just_after).abs() < 0.01,
                            "delay {d} attack {a} recovery {r}: {just_before} vs {just_after}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn envelope_is_asymmetric() {
        // The peak is flat at 1.0 right after the cycle start, but the cycle end only
        // reaches 1.0 via the smooth recovery ramp — the curve is not a symmetric bump.
        let d = 0.35;
        let a = 0.65;
        let r = 0.8;
        assert_eq!(envelope(0.05, d, a, r), 1.0); // still at the peak
        assert!(envelope(0.95, d, a, r) < 1.0); // mid recovery ramp
        assert!(envelope(0.5, d, a, r) < envelope(0.05, d, a, r));
    }

    #[test]
    fn recovery_controls_the_end_ramp_and_is_independent_of_delay_and_attack() {
        // t = 0.9 sits inside the end-of-cycle recovery ramp for these delay/attack
        // combinations: a higher recovery value starts the ramp later (shorter span), so
        // the envelope is still low there, while a low value has a long ramp that has
        // already climbed back up. At recovery = 1 the span is 0 (instantaneous).
        for d in [0.0, 0.35] {
            for a in [0.0, 0.65, 1.0] {
                assert!(
                    envelope(0.9, d, a, 0.9) < envelope(0.9, d, a, 0.1),
                    "delay {d} attack {a}: {} vs {}",
                    envelope(0.9, d, a, 0.9),
                    envelope(0.9, d, a, 0.1)
                );
                assert_eq!(envelope(0.97, d, a, 1.0), 0.0);
            }
        }
    }

    #[test]
    fn recovery_does_not_change_the_beginning() {
        // The duck peak and attack slope at the cycle start ignore `recovery`.
        for d in [0.0, 0.35, 1.0] {
            for a in [0.0, 0.65, 1.0] {
                assert_eq!(
                    envelope(0.1, d, a, 0.0),
                    envelope(0.1, d, a, 1.0),
                    "delay {d} attack {a}"
                );
            }
        }
    }

    #[test]
    fn attack_and_delay_do_not_change_the_end() {
        // The recovery ramp at the cycle end is shaped by `recovery` alone: at a fixed
        // very-late position, delay/attack make no difference.
        for r in [0.0, 0.8, 1.0] {
            let a = envelope(0.9995, 0.0, 0.0, r);
            let b = envelope(0.9995, 1.0, 1.0, r);
            assert!((a - b).abs() < 1e-3, "recovery {r}: {a} vs {b}");
        }
    }

    #[test]
    fn delay_controls_peak_width() {
        // t = 0.1 is still on the flat peak for a high delay, but already on the attack
        // slope for a low one.
        assert_eq!(envelope(0.1, 1.0, 0.8, 0.8), 1.0);
        assert!(envelope(0.1, 0.0, 0.8, 0.8) < 1.0);
    }

    #[test]
    fn delay_allows_higher_values_and_stays_continuous() {
        // Delay = 1 moves the start of the attack slope to ~0.9 of the cycle when the
        // attack/recovery spans allow it...
        assert_eq!(envelope(0.5, 1.0, 0.0, 1.0), 1.0);
        assert_eq!(envelope(0.8, 1.0, 0.0, 1.0), 1.0);
        // ...and delay = 0 goes all the way down: no flat peak, the slope starts at t = 0
        // (the envelope is still exactly 1.0 at t = 0 itself).
        assert!(envelope(0.05, 0.0, 0.0, 1.0) < 1.0);
        assert_eq!(envelope(0.0, 0.0, 0.0, 1.0), 1.0);
        // ...but the peak is capped so it never overlaps the attack slope / recovery
        // ramp: at the extreme corner the envelope stays periodic and continuous.
        for r in [0.0, 0.8, 1.0] {
            assert_eq!(envelope(1.0, 1.0, 1.0, r), envelope(0.0, 1.0, 1.0, r));
        }
        let before = envelope(1.0 - 1e-4, 1.0, 1.0, 0.5);
        let after = envelope(1e-4, 1.0, 1.0, 0.5);
        assert!((before - after).abs() < 0.01, "{before} vs {after}");
    }

    #[test]
    fn attack_controls_how_late_the_slope_reaches() {
        // At a fixed position inside the attack slope (t = 0.25 with delay 0.1), a
        // higher attack value (longer, later slope) has fallen less far.
        assert!(envelope(0.25, 0.1, 1.0, 0.8) > envelope(0.25, 0.1, 0.0, 0.8));
        // ...and the attack value never changes the flat peak before the slope.
        assert_eq!(envelope(0.05, 0.1, 1.0, 0.8), envelope(0.05, 0.1, 0.0, 0.8));
    }

    #[test]
    fn points_empty_and_single() {
        assert_eq!(envelope_from_points(0.3, &[]), 0.0);
        assert_eq!(envelope_from_points(0.3, &[(0.2, 0.7)]), 0.7);
    }

    #[test]
    fn points_hit_their_own_coordinates() {
        let pts = [(0.0, 1.0), (0.5, 0.0)];
        assert!((envelope_from_points(0.0, &pts) - 1.0).abs() < 1e-6);
        assert!((envelope_from_points(0.5, &pts) - 0.0).abs() < 1e-6);
        // smoothstep midpoint between the two points
        assert!((envelope_from_points(0.25, &pts) - 0.5).abs() < 1e-6);
        // periodic wrap: the second half mirrors the first
        assert!((envelope_from_points(0.75, &pts) - 0.5).abs() < 1e-6);
        assert!((envelope_from_points(1.0, &pts) - envelope_from_points(0.0, &pts)).abs() < 1e-6);
    }

    #[test]
    fn points_are_continuous_across_the_wrap() {
        let pts = default_points(0.9, 0.9, 0.9);
        let a = envelope_from_points(1.0 - 1e-4, &pts);
        let b = envelope_from_points(1e-4, &pts);
        assert!((a - b).abs() < 0.02, "{a} vs {b}");
    }

    #[test]
    fn default_points_approximate_the_analytic_envelope() {
        for (d, a, r) in [(0.0, 0.0, 0.0), (0.35, 0.65, 0.8), (1.0, 1.0, 1.0)] {
            let pts = default_points(d, a, r);
            for i in 0..=100 {
                let t = i as f32 / 100.0;
                let approx = envelope_from_points(t, &pts);
                let exact = envelope(t, d, a, r);
                assert!(
                    (approx - exact).abs() < 0.03,
                    "delay {d} attack {a} recovery {r} t {t}: {approx} vs {exact}"
                );
            }
        }
    }

    #[test]
    fn gain_and_mix_math() {
        assert!((gain_from_envelope(1.0) - 10f32.powf(-24.0 / 20.0)).abs() < 1e-6);
        assert!((gain_from_envelope(0.0) - 1.0).abs() < 1e-6);
        assert!((mix_gain(1.0, 0.25) - 0.25).abs() < 1e-6);
        assert!((mix_gain(0.0, 0.25) - 1.0).abs() < 1e-6);
        assert!((mix_gain(0.5, 0.5) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn rate_labels() {
        assert_eq!(rate_label(-3), "1/8");
        assert_eq!(rate_label(-1), "1/2");
        assert_eq!(rate_label(0), "1");
        assert_eq!(rate_label(1), "2");
        assert_eq!(rate_label(3), "8");
    }
}
