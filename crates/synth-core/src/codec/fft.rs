// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A complex FFT for any length made of 2s, 3s, 4s and 5s, and the type IV cosine transform by it: what the
//! decoders' filter banks are made of. The tables are the caller's (made once, by [`roots`] and [`half_steps`]).

/// A complex number: real, imaginary.
pub type C = [f32; 2];

#[inline(always)]
fn mul(a: C, b: C) -> C {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}

#[inline(always)]
fn add(a: C, b: C) -> C {
    [a[0] + b[0], a[1] + b[1]]
}

#[inline(always)]
fn sub(a: C, b: C) -> C {
    [a[0] - b[0], a[1] - b[1]]
}

/// `a` times −i.
#[inline(always)]
fn turn(a: C) -> C {
    [a[1], -a[0]]
}

/// cos and sin of 2π·`k`/`n` to `f32`'s precision (the angle is folded in whole numbers first).
pub fn cos_sin(k: usize, n: usize) -> C {
    // In eighths of a turn: the nearest one, and the rest.
    let n = n.max(1);
    let k = k % n;
    let eighth = (8 * k + n / 2) / n;
    let rest = (8 * k) as i32 - (eighth * n) as i32;
    let x = core::f32::consts::FRAC_PI_4 * rest as f32 / n as f32;
    let z = x * x;
    let s = x * (1.0 - z * (1.0 / 6.0 - z * (1.0 / 120.0 - z * (1.0 / 5040.0))));
    let c = 1.0 - z * (0.5 - z * (1.0 / 24.0 - z * (1.0 / 720.0 - z * (1.0 / 40_320.0))));
    let h = core::f32::consts::FRAC_1_SQRT_2;
    match eighth % 8 {
        0 => [c, s],
        1 => [h * (c - s), h * (c + s)],
        2 => [-s, c],
        3 => [-h * (c + s), h * (c - s)],
        4 => [-c, -s],
        5 => [-h * (c - s), -h * (c + s)],
        6 => [s, -c],
        _ => [h * (c + s), -h * (c - s)],
    }
}

/// The FFT's table for length `t.len()` (and its divisors): e^(−2πi·k/n).
pub fn roots(t: &mut [C]) {
    let n = t.len();
    for (k, v) in t.iter_mut().enumerate() {
        let [c, s] = cos_sin(k, n);
        *v = [c, -s];
    }
}

/// The cosine transform's table for 2·`t.len()` values: e^(−πi·(8k + 1)/(16·`t.len()`)).
pub fn half_steps(t: &mut [C]) {
    let n = t.len();
    for (k, v) in t.iter_mut().enumerate() {
        let [c, s] = cos_sin(8 * k + 1, 32 * n);
        *v = [c, -s];
    }
}

/// X\[k\] = Σ x\[n\]·e^(−2πi·nk/N) in place, N = `x.len()` a product of 2, 3, 4 and 5. `tmp` is as long; `roots` is
/// [`roots`]' table for a multiple of N.
pub fn fft(x: &mut [C], tmp: &mut [C], roots: &[C]) {
    let n = x.len();
    let Some(tmp) = tmp.get_mut(..n) else { return };
    // `x` and `tmp` take turns (Stockham's order: no reordering pass).
    let (mut from, mut to) = (x, tmp);
    let (mut len, mut stride, mut swapped) = (n, 1, false);
    while len > 1 {
        let r = [4, 2, 3, 5].into_iter().find(|r| len.is_multiple_of(*r)).unwrap_or(len);
        if r > 5 {
            return;
        }
        let m = len / r;
        let step = roots.len() / len;
        let w = |k: usize| roots.get(k * step).copied().unwrap_or([1.0, 0.0]);
        let part = |i: usize| from.get(i * n / r..(i + 1) * n / r).unwrap_or(&[]);
        let outs = to.chunks_exact_mut(r * stride);
        match r {
            2 => {
                let ins = part(0).chunks_exact(stride).zip(part(1).chunks_exact(stride));
                for (p, (out, (a, b))) in outs.zip(ins).enumerate() {
                    let w1 = w(p);
                    let (y0, y1) = out.split_at_mut(stride);
                    for ((&a, &b), (y0, y1)) in a.iter().zip(b).zip(y0.iter_mut().zip(y1)) {
                        *y0 = add(a, b);
                        *y1 = mul(sub(a, b), w1);
                    }
                }
            }
            4 => {
                let ab = part(0).chunks_exact(stride).zip(part(1).chunks_exact(stride));
                let cd = part(2).chunks_exact(stride).zip(part(3).chunks_exact(stride));
                for (p, (out, ((a, b), (c, d)))) in outs.zip(ab.zip(cd)).enumerate() {
                    let (w1, w2, w3) = (w(p), w(2 * p), w(3 * p));
                    let (y0, rest) = out.split_at_mut(stride);
                    let (y1, rest) = rest.split_at_mut(stride);
                    let (y2, y3) = rest.split_at_mut(stride);
                    let ins = a.iter().zip(b).zip(c.iter().zip(d));
                    let outs = y0.iter_mut().zip(y1).zip(y2.iter_mut().zip(y3));
                    for (((&a, &b), (&c, &d)), ((y0, y1), (y2, y3))) in ins.zip(outs) {
                        let (s, t) = (add(a, c), sub(a, c));
                        let (u, v) = (add(b, d), turn(sub(b, d)));
                        *y0 = add(s, u);
                        *y1 = mul(add(t, v), w1);
                        *y2 = mul(sub(s, u), w2);
                        *y3 = mul(sub(t, v), w3);
                    }
                }
            }
            _ => {
                // 3 and 5, seldom used: the sum written out.
                for (p, out) in outs.enumerate() {
                    for q in 0..stride {
                        for j in 0..r {
                            let mut sum = [0.0; 2];
                            for i in 0..r {
                                let v = part(i).get(p * stride + q).copied().unwrap_or([0.0; 2]);
                                sum = add(sum, mul(v, w((i * j % r) * m)));
                            }
                            if let Some(y) = out.get_mut(j * stride + q) {
                                *y = mul(sum, w(p * j));
                            }
                        }
                    }
                }
            }
        }
        core::mem::swap(&mut from, &mut to);
        swapped = !swapped;
        len = m;
        stride *= r;
    }
    if swapped {
        to.copy_from_slice(from);
    }
}

/// y\[n\] = Σ x\[k\]·cos(π/M·(n + ½)(k + ½)) in place, M = `x.len()` even. `buf` holds M/2 values or more;
/// `steps` is [`half_steps`]' table of M/2, `roots` [`roots`]' for a multiple of M/2.
///
/// It works in `x` and `buf` only: with both in fast memory, the tables are all it reads from elsewhere.
#[inline(never)]
pub fn cosine_4(x: &mut [f32], buf: &mut [C], steps: &[C], roots: &[C]) {
    let half = x.len() / 2;
    let Some(buf) = buf.get_mut(..half) else { return };
    let (pairs, _) = x.as_chunks_mut::<2>();
    for (((b, p), q), &w) in buf.iter_mut().zip(pairs.iter()).zip(pairs.iter().rev()).zip(steps) {
        *b = mul([p[0], q[1]], w);
    }
    fft(buf, pairs, roots);
    for (b, &w) in buf.iter_mut().zip(steps) {
        *b = mul(*b, w);
    }
    for ((p, a), b) in pairs.iter_mut().zip(buf.iter()).zip(buf.iter().rev()) {
        *p = [a[0], -b[1]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn noise(n: usize) -> Vec<f32> {
        let mut s = 1u32;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                s as i32 as f32 / i32::MAX as f32
            })
            .collect()
    }

    /// cos and sin of 2π·`k`/`n`.
    fn turn_of(k: usize, n: usize) -> (f32, f32) {
        let (s, c) = (TAU * (k % n) as f32 / n as f32).sin_cos();
        (c, s)
    }

    // REQ: ENG-12
    #[test]
    fn the_transforms_match_their_definitions() {
        for n in [1, 2, 4, 8, 32, 64, 60, 120, 240, 512] {
            let v = noise(2 * n);
            let x: Vec<C> = v.chunks(2).map(|c| [c[0], c[1]]).collect();
            // The table of a longer transform works too.
            let mut t = vec![[0.0; 2]; if n == 64 { 512 } else { n }];
            roots(&mut t);
            let (mut y, mut tmp) = (x.clone(), vec![[0.0; 2]; n]);
            fft(&mut y, &mut tmp, &t);
            for (k, y) in y.iter().enumerate() {
                let mut sum = [0.0_f32; 2];
                for (i, x) in x.iter().enumerate() {
                    let (c, s) = turn_of(i * k, n);
                    sum[0] += x[0] * c + x[1] * s;
                    sum[1] += x[1] * c - x[0] * s;
                }
                assert!((y[0] - sum[0]).abs() < 1e-4, "{n} {k}: {y:?} {sum:?}");
                assert!((y[1] - sum[1]).abs() < 1e-4, "{n} {k}: {y:?} {sum:?}");
            }
            let x = noise(2 * n);
            let mut steps = vec![[0.0; 2]; n];
            half_steps(&mut steps);
            let (mut y, mut buf) = (x.clone(), vec![[0.0; 2]; n]);
            cosine_4(&mut y, &mut buf, &steps, &t);
            for (k, y) in y.iter().enumerate() {
                let sum: f32 = (x.iter().enumerate())
                    .map(|(i, &x)| x * turn_of((2 * i + 1) * (2 * k + 1), 16 * n).0)
                    .sum();
                assert!((y - sum).abs() < 1e-4, "{n} {k}: {y} {sum}");
            }
        }
    }
}
