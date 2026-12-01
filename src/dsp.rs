//! Pure DSP math for Ducky's automated ducking envelope.
//!
//! There is no sidechain input: the ducking is driven by an internal envelope that
//! repeats once per cycle (one quarter note by default, halvable/doublable via the
//! rate parameter). The envelope is defined by a set of control points across one
//! cycle and interpolated periodically with a smoothstep curve, so it is always
//! continuous — no pops at the cycle boundary.
//!
//! The default envelope is asymmetric: a duck peak at the cycle start, a hold whose
//! width is set by `curve`, then a recovery fall whose steepness is set by `recovery`
//! (sharp by default, independent of the duck curve), then silence until a short
//! smooth attack ramp at the very end of the cycle (keeps the envelope periodic).

/// Maximum gain reduction applied at the peak of the duck, in dB.
pub const MAX_DEPTH_DB: f32 = 24.0;

/// Fallback tempo when the host does not provide one.
pub const DEFAULT_BPM: f64 = 120.0;

/// Maximum number of editable curve points.
pub const MAX_POINTS: usize = 128;

/// Number of points the default curve is sampled into. Dense enough that the sharp
/// default recovery/attack edges are represented within a few percent.
const DEFAULT_POINT_SAMPLES: usize = 96;

/// Length of the fixed smooth attack ramp at the end of each cycle, as a fraction of the
/// cycle. Keeps the envelope periodic: env(1-) == env(0) == 1, so no pop at the boundary.
const ATTACK_SPAN: f32 = 0.05;

fn smoothstep(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// The default envelope at cycle position `t` (in `[0, 1)`).
///
/// - `curve` (0..1): width of the duck hold — high values give a narrow, sharp duck.
/// - `recovery` (0..1): steepness of the recovery fall after the duck — high values are
///   sharp (the gain snaps back quickly), low values are gradual. Independent of `curve`.
///
/// Returns a value in `[0, 1]`: `1.0` is a full duck.
pub fn envelope(t: f32, curve: f32, recovery: f32) -> f32 {
    let c = curve.clamp(0.0, 1.0);
    let r = recovery.clamp(0.0, 1.0);
    let t = t - t.floor();

    let duck_w = 0.30 - 0.24 * c; // hold width: 0.30 .. 0.06
    let rec_span = 0.50 - 0.42 * r; // recovery span: 0.50 .. 0.08

    if t < duck_w {
        1.0 // duck hold
    } else if t < duck_w + rec_span {
        // recovery fall: sharp when rec_span is small
        1.0 - smoothstep((t - duck_w) / rec_span)
    } else if t < 1.0 - ATTACK_SPAN {
        0.0 // fully recovered
    } else {
        // smooth attack ramp back to the peak, ending exactly at t = 1
        smoothstep((t - (1.0 - ATTACK_SPAN)) / ATTACK_SPAN)
    }
}

/// Sample the default envelope into `DEFAULT_POINT_SAMPLES` control points.
pub fn default_points(curve: f32, recovery: f32) -> Vec<(f32, f32)> {
    (0..DEFAULT_POINT_SAMPLES)
        .map(|i| {
            let t = i as f32 / DEFAULT_POINT_SAMPLES as f32;
            (t, envelope(t, curve, recovery))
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
        for c in [0.0, 0.65, 1.0] {
            for r in [0.0, 0.8, 1.0] {
                assert!((envelope(0.0, c, r) - 1.0).abs() < 1e-6, "curve {c} recovery {r}");
            }
        }
    }

    #[test]
    fn envelope_is_periodic_and_smooth() {
        // No discontinuity at the cycle boundary: the attack ramp ends exactly at t = 1.
        for c in [0.0, 0.65, 1.0] {
            for r in [0.0, 0.8, 1.0] {
                assert!((envelope(1.0, c, r) - envelope(0.0, c, r)).abs() < 1e-6);
                let just_before = envelope(1.0 - 1e-4, c, r);
                let just_after = envelope(1e-4, c, r);
                assert!(
                    (just_before - just_after).abs() < 0.01,
                    "curve {c} recovery {r}: {just_before} vs {just_after}"
                );
            }
        }
    }

    #[test]
    fn envelope_is_asymmetric() {
        // The hold is flat at 1.0 right after the cycle start, but the cycle end only
        // reaches 1.0 via the smooth attack ramp — the curve is not a symmetric bump.
        let c = 0.65;
        let r = 0.8;
        assert_eq!(envelope(0.05, c, r), 1.0); // still in the hold
        assert!(envelope(0.95, c, r) < 1.0); // mid attack ramp
        assert!(envelope(0.5, c, r) < envelope(0.05, c, r));
    }

    #[test]
    fn recovery_is_independent_of_curve_and_sharper_by_default() {
        // At a fixed position inside the recovery region (t = 0.4 is past the hold for
        // every curve value), a higher recovery value means the envelope has fallen
        // further (sharper recovery), for any curve value.
        for c in [0.0, 0.65, 1.0] {
            assert!(
                envelope(0.4, c, 0.9) < envelope(0.4, c, 0.1),
                "curve {c}: {} vs {}",
                envelope(0.4, c, 0.9),
                envelope(0.4, c, 0.1)
            );
        }
    }

    #[test]
    fn curve_controls_duck_width() {
        // t = 0.1 is inside the hold for a low curve, but already recovering for a high one.
        assert_eq!(envelope(0.1, 0.0, 0.8), 1.0);
        assert!(envelope(0.1, 0.9, 0.8) < 1.0);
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
        let pts = default_points(0.9, 0.9);
        let a = envelope_from_points(1.0 - 1e-4, &pts);
        let b = envelope_from_points(1e-4, &pts);
        assert!((a - b).abs() < 0.02, "{a} vs {b}");
    }

    #[test]
    fn default_points_approximate_the_analytic_envelope() {
        for (c, r) in [(0.0, 0.0), (0.65, 0.8), (1.0, 1.0)] {
            let pts = default_points(c, r);
            for i in 0..=100 {
                let t = i as f32 / 100.0;
                let approx = envelope_from_points(t, &pts);
                let exact = envelope(t, c, r);
                assert!(
                    (approx - exact).abs() < 0.03,
                    "curve {c} recovery {r} t {t}: {approx} vs {exact}"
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
