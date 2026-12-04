//! Integer timing and pixel arithmetic behind the ink spinners, kept pure so
//! it can be proved.
//!
//! - Verus (`verus/spin_math.rs`, every input): the frame index is in range;
//!   the scheduled wait is 1..=45 ms and lands exactly on the next frame, so
//!   the timer never spins (0 ms) and never skips or repeats a frame; tinting
//!   never exceeds the ink colour's alpha and keeps 0 and full coverage exact.
//! - Kani (`cargo kani --harness spin_`): the same, plus quantising any f32
//!   (NaN, infinities) to coverage without UB or out-of-range bytes.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// One turn of a spinner.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const PERIOD_MS: u64 = 1600;
/// Frames rendered per turn.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const FRAMES: u64 = 36;

/// Frame shown at wall-clock `ms`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    ensures
        r < 36,
        r == (ms % 1600) * 36 / 1600,
))]
pub fn frame_at(ms: u64) -> u64 {
    let p = ms % PERIOD_MS;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(p * 36 < 1600 * 36) by (nonlinear_arith) requires p < 1600;
        assert(p * 36 / 1600 < 36) by (nonlinear_arith) requires p * 36 < 57600;
    }
    p * FRAMES / PERIOD_MS
}

/// Milliseconds from `ms` until the next frame begins.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    ensures
        1 <= r <= 45,
        // Lands on the first millisecond of the next frame: no frame is
        // skipped, and the frame before the deadline is still the current one.
        ms % 1600 + r <= 1600,
        (ms % 1600 + r) % 1600 * 36 / 1600 == ((ms % 1600) * 36 / 1600 + 1) % 36,
        (ms % 1600 + r - 1) * 36 / 1600 == (ms % 1600) * 36 / 1600,
))]
pub fn wait_ms(ms: u64) -> u64 {
    let p = ms % PERIOD_MS;
    let f = p * FRAMES / PERIOD_MS;
    // First millisecond whose frame is f + 1: ceil((f + 1) * PERIOD / FRAMES).
    let next = ((f + 1) * PERIOD_MS + FRAMES - 1) / FRAMES;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(f * 1600 <= p * 36) by (nonlinear_arith) requires f == p * 36 / 1600, p < 1600;
        assert(p * 36 < (f + 1) * 1600) by (nonlinear_arith) requires f == p * 36 / 1600, p < 1600;
        assert(next * 36 >= (f + 1) * 1600) by (nonlinear_arith)
            requires next == ((f + 1) * 1600 + 35) / 36;
        assert(next * 36 < (f + 1) * 1600 + 36) by (nonlinear_arith)
            requires next == ((f + 1) * 1600 + 35) / 36;
        assert(f < 36) by (nonlinear_arith) requires f == p * 36 / 1600, p < 1600;
        assert(next <= 1600) by (nonlinear_arith) requires next * 36 < (f + 1) * 1600 + 36, f < 36;
        assert(next > p) by (nonlinear_arith) requires next * 36 >= (f + 1) * 1600, p * 36 < (f + 1) * 1600;
        assert(next - p <= 45) by (nonlinear_arith)
            requires next * 36 < (f + 1) * 1600 + 36, f * 1600 <= p * 36;
        // The deadline's frame is f + 1 (or wraps to 0 at the end of a turn).
        assert(next % 1600 * 36 / 1600 == (f + 1) % 36) by (nonlinear_arith)
            requires next * 36 >= (f + 1) * 1600, next * 36 < (f + 1) * 1600 + 36, f < 36, next <= 1600;
        assert((next - 1) * 36 / 1600 == f) by (nonlinear_arith)
            requires next * 36 >= (f + 1) * 1600, next * 36 < (f + 1) * 1600 + 36, f * 1600 <= p * 36, p < next;
    }
    next - p
}

/// Ink coverage `a` scaled by the colour's alpha `ca`, rounded.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    ensures
        r <= ca,
        // Nearest rounding: within half a step of the exact a * ca / 255.
        r * 255 <= a * ca + 127,
        a * ca <= r * 255 + 127,
        a == 0 ==> r == 0,
        a == 255 ==> r == ca,
))]
pub fn tint(a: u8, ca: u8) -> u8 {
    #[cfg(verus_keep_ghost)]
    proof! {
        assert((a as u32) * (ca as u32) <= 65025) by (nonlinear_arith) requires a <= 255, ca <= 255;
    }
    let prod = a as u32 * ca as u32;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(prod <= 255 * ca) by (nonlinear_arith) requires prod == a * ca, a <= 255;
        assert(a == 0 ==> (prod + 127) / 255 == 0) by (nonlinear_arith) requires prod == a * ca;
        assert((prod + 127) / 255 <= ca) by (nonlinear_arith) requires prod <= 255 * ca;
        assert(a == 255 ==> (prod + 127) / 255 == ca) by (nonlinear_arith) requires prod == a * ca, ca <= 255;
        assert(((prod + 127) / 255) * 255 <= prod + 127) by (nonlinear_arith);
        assert(prod <= ((prod + 127) / 255) * 255 + 127) by (nonlinear_arith);
    }
    ((prod + 127) / 255) as u8
}

/// Shader coverage (any f32) to a byte. NaN draws nothing.
#[inline]
pub fn quantize(v: f32) -> u8 {
    if v.is_nan() {
        return 0;
    }
    (v.clamp(0., 1.) * 255.).round() as u8
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    // 64-bit symbolic division is too slow for CBMC; Verus covers all u64.
    // Kani checks the concrete code over 0..=65535 ms (40+ full turns).
    fn spin_frame_in_range() {
        let ms = kani::any::<u16>() as u64;
        assert!(frame_at(ms) < FRAMES);
    }

    #[kani::proof]
    fn spin_wait_lands_on_next_frame() {
        let ms = kani::any::<u16>() as u64;
        let w = wait_ms(ms);
        assert!((1..=45).contains(&w));
        assert_eq!(frame_at(ms + w), (frame_at(ms) + 1) % FRAMES);
        assert_eq!(frame_at(ms + w - 1), frame_at(ms));
    }

    #[kani::proof]
    fn spin_tint_bounded() {
        let (a, ca): (u8, u8) = (kani::any(), kani::any());
        let r = tint(a, ca);
        assert!(r <= ca);
        if a == 255 {
            assert_eq!(r, ca);
        }
        if a == 0 {
            assert_eq!(r, 0);
        }
    }

    #[kani::proof]
    fn spin_quantize_total() {
        let v: f32 = kani::any();
        let q = quantize(v);
        if v.is_nan() || v <= 0. {
            assert_eq!(q, 0);
        }
        if v >= 1. {
            assert_eq!(q, 255);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exhaustive over one period: every wait lands on the very next frame.
    #[test]
    fn every_wait_lands_on_the_next_frame() {
        for ms in 0..PERIOD_MS * 2 {
            let w = wait_ms(ms);
            assert!((1..=45).contains(&w), "{ms}: {w}");
            assert_eq!(frame_at(ms + w), (frame_at(ms) + 1) % FRAMES, "{ms}");
            assert_eq!(frame_at(ms + w - 1), frame_at(ms), "{ms}");
        }
    }

    #[test]
    fn tint_is_exact_at_the_ends_and_bounded() {
        for a in 0..=255u8 {
            for ca in 0..=255u8 {
                let r = tint(a, ca);
                assert!(r <= ca);
                assert_eq!(r, ((a as f32 * ca as f32) / 255.).round() as u8);
            }
        }
    }
}
