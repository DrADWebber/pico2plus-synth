//! Single-precision maths without `std` and without `f64` (fruitjam-synth): the board's FPU does
//! `f32` only, and `libm`'s `sinf`/`cosf` work in `f64` inside. `sin` and `cos` are the Cephes
//! single-precision polynomials (|x| up to a few thousand: about 1 ulp); `sqrt`, `exp`, `atan`
//! and `floor` are `libm`'s, which are pure `f32`.

/// 4 / π.
const FOUR_OVER_PI: f32 = 1.273_239_5;
/// π / 4 in three parts (Cody and Waite's reduction).
const DP1: f32 = 0.785_156_25;
const DP2: f32 = 2.418_756_5e-4;
const DP3: f32 = 3.774_895e-8;

/// The octant `x` falls in (rounded to even) and `x` reduced to −π/4 ..= π/4.
fn reduce(x: f32) -> (u32, f32) {
    let mut j = (FOUR_OVER_PI * x) as u32;
    if j & 1 == 1 {
        j += 1;
    }
    let y = j as f32;
    (j & 7, ((x - y * DP1) - y * DP2) - y * DP3)
}

fn sin_poly(x: f32) -> f32 {
    let z = x * x;
    ((-1.951_529_6e-4 * z + 8.332_161e-3) * z - 1.666_665_5e-1) * z * x + x
}

fn cos_poly(x: f32) -> f32 {
    let z = x * x;
    ((2.443_315_7e-5 * z - 1.388_731_6e-3) * z + 4.166_664_6e-2) * z * z - 0.5 * z + 1.0
}

/// sin(x).
pub(crate) fn sin(x: f32) -> f32 {
    let (neg, x) = if x < 0.0 { (true, -x) } else { (false, x) };
    let (mut j, r) = reduce(x);
    let mut neg = neg;
    if j > 3 {
        neg = !neg;
        j -= 4;
    }
    let y = if j == 1 || j == 2 {
        cos_poly(r)
    } else {
        sin_poly(r)
    };
    if neg { -y } else { y }
}

/// cos(x).
pub(crate) fn cos(x: f32) -> f32 {
    let (mut j, r) = reduce(x.abs());
    let mut neg = false;
    if j > 3 {
        neg = !neg;
        j -= 4;
    }
    if j > 1 {
        neg = !neg;
    }
    let y = if j == 1 || j == 2 {
        sin_poly(r)
    } else {
        cos_poly(r)
    };
    if neg { -y } else { y }
}

pub(crate) fn sqrt(x: f32) -> f32 {
    libm::sqrtf(x)
}

pub(crate) fn exp(x: f32) -> f32 {
    libm::expf(x)
}

pub(crate) fn atan(x: f32) -> f32 {
    libm::atanf(x)
}

pub(crate) fn floor(x: f32) -> f32 {
    libm::floorf(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_and_cos_match_f64_within_a_few_ulp() {
        let mut worst = 0.0f64;
        for i in 0..200_000 {
            let x = (i as f32 - 20_000.0) * 3.3e-4;
            let (s, c) = (f64::from(x).sin(), f64::from(x).cos());
            worst = worst.max((f64::from(sin(x)) - s).abs());
            worst = worst.max((f64::from(cos(x)) - c).abs());
        }
        assert!(worst < 3.0e-7, "worst error {worst}");
    }
}
