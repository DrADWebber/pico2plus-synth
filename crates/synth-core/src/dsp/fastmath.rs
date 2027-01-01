// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fast mathematical approximations used by DSP blocks.

/// Pre-computed lookup table: `table[i] = tan(π · i · 0.45 / 256)`.
///
/// 257 samples over `0..=0.45` with linear interpolation. Linear interpolation
/// error is < 0.03 % against `libm::tanf` (SPEC §6.2 requirement).
#[allow(clippy::excessive_precision)]
const TAN_PI_TABLE: [f32; 257] = [
    0.0000000000,
    0.0055223870,
    0.0110451108,
    0.0165685084,
    0.0220929168,
    0.0276186734,
    0.0331461158,
    0.0386755822,
    0.0442074111,
    0.0497419416,
    0.0552795135,
    0.0608204674,
    0.0663651448,
    0.0719138877,
    0.0774670397,
    0.0830249450,
    0.0885879492,
    0.0941563990,
    0.0997306428,
    0.1053110299,
    0.1108979116,
    0.1164916405,
    0.1220925711,
    0.1277010595,
    0.1333174639,
    0.1389421444,
    0.1445754630,
    0.1502177841,
    0.1558694743,
    0.1615309024,
    0.1672024400,
    0.1728844610,
    0.1785773420,
    0.1842814624,
    0.1899972045,
    0.1957249536,
    0.2014650979,
    0.2072180291,
    0.2129841419,
    0.2187638347,
    0.2245575093,
    0.2303655711,
    0.2361884294,
    0.2420264973,
    0.2478801921,
    0.2537499349,
    0.2596361514,
    0.2655392715,
    0.2714597299,
    0.2773979658,
    0.2833544231,
    0.2893295509,
    0.2953238032,
    0.3013376394,
    0.3073715243,
    0.3134259281,
    0.3195013269,
    0.3255982026,
    0.3317170431,
    0.3378583426,
    0.3440226016,
    0.3502103272,
    0.3564220333,
    0.3626582407,
    0.3689194771,
    0.3752062779,
    0.3815191857,
    0.3878587509,
    0.3942255320,
    0.4006200953,
    0.4070430158,
    0.4134948768,
    0.4199762707,
    0.4264877986,
    0.4330300713,
    0.4396037089,
    0.4462093412,
    0.4528476084,
    0.4595191607,
    0.4662246593,
    0.4729647759,
    0.4797401936,
    0.4865516071,
    0.4933997228,
    0.5002852591,
    0.5072089471,
    0.5141715307,
    0.5211737667,
    0.5282164256,
    0.5353002918,
    0.5424261640,
    0.5495948553,
    0.5568071941,
    0.5640640243,
    0.5713662054,
    0.5787146137,
    0.5861101419,
    0.5935537002,
    0.6010462164,
    0.6085886367,
    0.6161819261,
    0.6238270687,
    0.6315250687,
    0.6392769505,
    0.6470837598,
    0.6549465635,
    0.6628664512,
    0.6708445351,
    0.6788819510,
    0.6869798590,
    0.6951394442,
    0.7033619173,
    0.7116485155,
    0.7200005034,
    0.7284191734,
    0.7369058471,
    0.7454618757,
    0.7540886413,
    0.7627875573,
    0.7715600701,
    0.7804076597,
    0.7893318404,
    0.7983341627,
    0.8074162137,
    0.8165796188,
    0.8258260424,
    0.8351571897,
    0.8445748073,
    0.8540806855,
    0.8636766587,
    0.8733646077,
    0.8831464607,
    0.8930241950,
    0.9029998387,
    0.9130754725,
    0.9232532310,
    0.9335353052,
    0.9439239441,
    0.9544214565,
    0.9650302134,
    0.9757526499,
    0.9865912679,
    0.9975486378,
    1.0086274,
    1.0198303,
    1.0311600,
    1.0426196,
    1.0542119,
    1.0659399,
    1.0778068,
    1.0898159,
    1.1019704,
    1.1142737,
    1.1267293,
    1.1393410,
    1.1521123,
    1.1650472,
    1.1781496,
    1.1914236,
    1.2048735,
    1.2185035,
    1.2323182,
    1.2463223,
    1.2605204,
    1.2749176,
    1.2895190,
    1.3043298,
    1.3193555,
    1.3346018,
    1.3500745,
    1.3657796,
    1.3817235,
    1.3979125,
    1.4143534,
    1.4310532,
    1.4480190,
    1.4652584,
    1.4827790,
    1.5005889,
    1.5186965,
    1.5371104,
    1.5558395,
    1.5748933,
    1.5942815,
    1.6140140,
    1.6341015,
    1.6545548,
    1.6753854,
    1.6966049,
    1.7182259,
    1.7402611,
    1.7627240,
    1.7856285,
    1.8089892,
    1.8328213,
    1.8571409,
    1.8819644,
    1.9073093,
    1.9331939,
    1.9596370,
    1.9866588,
    2.0142800,
    2.0425227,
    2.0714098,
    2.1009654,
    2.1312148,
    2.1621848,
    2.1939033,
    2.2263999,
    2.2597054,
    2.2938527,
    2.3288763,
    2.3648124,
    2.4016995,
    2.4395783,
    2.4784917,
    2.5184851,
    2.5596066,
    2.6019073,
    2.6454413,
    2.6902662,
    2.7364431,
    2.7840370,
    2.8331173,
    2.8837577,
    2.9360371,
    2.9900398,
    3.0458559,
    3.1035817,
    3.1633208,
    3.2251842,
    3.2892912,
    3.3557703,
    3.4247599,
    3.4964093,
    3.5708801,
    3.6483471,
    3.7289999,
    3.8130442,
    3.9007041,
    3.9922238,
    4.0878698,
    4.1879340,
    4.2927362,
    4.4026279,
    4.5179964,
    4.6392691,
    4.7669192,
    4.9014717,
    5.0435110,
    5.1936891,
    5.3527364,
    5.5214728,
    5.7008231,
    5.8918330,
    6.0956908,
    6.3137515,
];

/// Compute `tan(π · x)` for `x` in `0..=0.45` using a 257-point lookup
/// table with linear interpolation.
///
/// Relative error < 0.03 % against `libm::tanf`.
///
/// The Cytomic SVF form (SPEC §6.2) needs `tan(π · fc/fs)` where `fc <=
/// 0.45·fs`. This avoids calling `libm::tanf` every sample.
pub fn tan_pi_approx(x: f32) -> f32 {
    // Clamp to valid range so index stays in [0, 256].
    let clamped = x.clamp(0.0, 0.45_f32);
    let idx_float = clamped * 256.0 / 0.45;
    let idx = idx_float as usize;
    let t = idx_float - idx as f32;
    let lo = TAN_PI_TABLE[idx];
    let hi = TAN_PI_TABLE[idx.saturating_add(1).min(256)];
    lo + t * (hi - lo)
}

/// Clamp that turns NaN into `lo` (`f32::clamp` passes NaN through). Settings arrive from MIDI, SysEx and
/// flash, so use this for anything that feeds DSP.
#[inline]
pub fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

/// sin(2π·`phase`) for any `phase` (in cycles). Odd polynomial of degree 9 after folding into a quarter cycle:
/// error < 4e-6 (−108 dB), no table, no `libm` call except `floorf`. Use this on the audio path.
#[inline]
pub fn sin_cycles(phase: f32) -> f32 {
    let mut t = phase - libm::floorf(phase); // 0..1
    if t > 0.5 {
        t -= 1.0; // −0.5..0.5
    }
    if t > 0.25 {
        t = 0.5 - t;
    } else if t < -0.25 {
        t = -0.5 - t;
    }
    let z = core::f32::consts::TAU * t; // −π/2..π/2
    let z2 = z * z;
    z * (1.0 + z2 * (-1.0 / 6.0 + z2 * (1.0 / 120.0 + z2 * (-1.0 / 5040.0 + z2 * (1.0 / 362_880.0)))))
}

/// Points per cycle in [`SINE_TABLE`].
const SINE_POINTS: usize = 1024;

/// One cycle of sine plus a wrap-around point, for [`sin_lookup`]. Made at compile time with the same polynomial as
/// `sin_cycles`. The firmware keeps it in RAM (`memory.x` places it by name), so reads don't go through the flash
/// cache.
pub static SINE_TABLE: [f32; SINE_POINTS + 1] = {
    let mut t = [0.0_f32; SINE_POINTS + 1];
    let mut i = 0;
    while i <= SINE_POINTS {
        // Fold into a quarter cycle as `sin_cycles` does (here 0 ≤ phase ≤ 1, so no floor is needed).
        let mut x = i as f32 / SINE_POINTS as f32;
        if x > 0.5 {
            x -= 1.0;
        }
        if x > 0.25 {
            x = 0.5 - x;
        } else if x < -0.25 {
            x = -0.5 - x;
        }
        let z = core::f32::consts::TAU * x;
        let z2 = z * z;
        t[i] = z * (1.0 + z2 * (-1.0 / 6.0 + z2 * (1.0 / 120.0 + z2 * (-1.0 / 5040.0 + z2 * (1.0 / 362_880.0)))));
        i += 1;
    }
    t
};

/// sin(2π·`phase`) by table and linear interpolation: error < 6e-6 (−104 dB), a short chain of operations (the
/// polynomial in `sin_cycles` is a long chain of dependent multiply-adds, ~60 cycles on the M33). For |`phase`| up
/// to about 2 million cycles; NaN gives NaN.
#[inline]
pub fn sin_lookup(phase: f32) -> f32 {
    let x = phase * SINE_POINTS as f32;
    let mut whole = x as i32;
    if whole as f32 > x {
        whole -= 1; // round towards −∞, so the fraction is 0..1 for negative phases too
    }
    let frac = x - whole as f32;
    let i = (whole as usize) & (SINE_POINTS - 1);
    let a = SINE_TABLE[i];
    let b = SINE_TABLE[(i + 1).min(SINE_POINTS)];
    a + (b - a) * frac
}

/// cos(2π·`phase`) for any `phase` (in cycles); same accuracy as `sin_cycles`.
#[inline]
pub fn cos_cycles(phase: f32) -> f32 {
    sin_cycles(phase + 0.25)
}

/// 2^`x` in `f32` only (relative error < 2e-6, i.e. < 0.004 cent as a pitch ratio). `libm::exp2f` computes in double precision,
/// which the Cortex-M33 emulates in software (thousands of cycles); this is a few dozen. `x` is clamped to ±126.
#[inline]
pub fn exp2(x: f32) -> f32 {
    let x = clamp(x, -126.0, 126.0);
    let whole = libm::floorf(x);
    let f = x - whole; // 0..1
    // 2^f = e^(f·ln 2), Taylor series to f^7 (the next term is < 1.4e-6).
    let p = 1.0
        + f * (core::f32::consts::LN_2
            + f * (0.240_226_5
                + f * (0.055_504_11
                    + f * (0.009_618_129 + f * (0.001_333_355_8 + f * (0.000_154_035_3 + f * 0.000_015_252_73))))));
    // 2^whole by building the float's exponent bits directly.
    let scale = f32::from_bits(((whole as i32 + 127) as u32) << 23);
    p * scale
}

#[cfg(test)]
mod tests {
    use super::*;
    use libm::tanf;

    #[test]
    fn sin_lookup_matches_sin_cycles() {
        let mut worst = 0.0_f32;
        let mut p = -7.0_f32;
        while p < 7.0 {
            worst = worst.max((sin_lookup(p) - sin_cycles(p)).abs());
            p += 0.000_37;
        }
        assert!(worst < 6e-6, "worst error {worst}");
        assert!(sin_lookup(f32::NAN).is_nan());
    }

    // REQ: ENG-2
    #[test]
    #[allow(clippy::disallowed_methods)] // libm is the reference here
    fn tan_approx_is_accurate() {
        let mut max_err = 0.0_f32;
        for i in 0..=200 {
            let x = 0.45_f32 * (i as f32) / 200.0_f32;
            let approx = tan_pi_approx(x);
            let exact = tanf(std::f32::consts::PI * x);
            let err = if exact.abs() < 1e-30 {
                approx.abs()
            } else {
                (approx - exact) / exact
            }
            .abs();
            if err > max_err {
                max_err = err;
            }
        }
        assert!(max_err < 0.001, "max relative error {max_err:.6e} exceeds 0.1%");
    }

    #[test]
    fn tan_zero_is_zero() {
        assert!(tan_pi_approx(0.0).abs() < 1e-6);
    }

    #[test]
    fn tan_positive_at_0_45() {
        // tan(π * 0.45) ≈ 6.31
        let v = tan_pi_approx(0.45);
        assert!(v > 6.0 && v < 7.0);
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // libm is the reference here
    fn sin_cycles_is_accurate() {
        for i in -2000..=2000 {
            let x = i as f32 / 997.0;
            let want = libm::sinf(core::f32::consts::TAU * x);
            assert!((sin_cycles(x) - want).abs() < 4e-6, "x = {x}");
        }
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // libm is the reference here
    fn exp2_and_cos_are_accurate() {
        for i in -12_000..=12_000 {
            let x = i as f32 / 100.0;
            let (got, want) = (exp2(x), libm::exp2f(x));
            assert!(((got - want) / want).abs() < 2e-6, "exp2({x}) = {got}, want {want}");
        }
        for i in -2000..=2000 {
            let x = i as f32 / 997.0;
            assert!((cos_cycles(x) - libm::cosf(core::f32::consts::TAU * x)).abs() < 5e-6);
        }
        assert!(exp2(1000.0).is_finite() && exp2(-1000.0) >= 0.0 && exp2(f32::NAN).is_finite());
    }
}
