//! Separable box blur: three passes approximate a gaussian, the
//! `backdrop-filter: blur()` primitive.
//!
//! Buffers are tight rows of `w` pixels (`0xAARRGGBB`). Each pass reads
//! `src` and writes `dst`; [`gaussian`] ping-pongs between them and
//! leaves the result in `src`.

use crate::parallel;

use super::IRect;

/// Half-width of the odd box kernel whose three passes approximate sigma.
pub(crate) fn box_radius(sigma: f32) -> Option<usize> {
    if !(sigma >= 0.5) {
        return None;
    }
    let width = ((4.0 * sigma * sigma + 1.0).sqrt().round() as usize).clamp(3, 255);
    Some(width / 2)
}

/// The support of the three box passes extends three radii beyond the write.
pub(crate) fn sample_rect(write: IRect, kernel: usize) -> IRect {
    let reach = (3 * kernel) as i32;
    IRect {
        x0: write.x0.saturating_sub(reach),
        y0: write.y0.saturating_sub(reach),
        x1: write.x1.saturating_add(reach),
        y1: write.y1.saturating_add(reach),
    }
}

/// `floor(s / n)` for the sums this module produces (`s < 2^24`):
/// `magic = ceil(2^32 / n)` makes `s * magic >> 32` exact — the
/// libdivide-style invariant holds since `s < 2^32 / n` keeps the
/// remainder term below one unit in the last place.
#[inline]
fn quotient(s: u32, magic: u64) -> u32 {
    ((s as u64 * magic) >> 32) as u32
}

/// Magic multiplier for [`quotient`]. Callers add the half tap to the
/// sum first, giving round-to-nearest like `(sum + n / 2) / n`.
#[inline]
fn magic(n: u32) -> u64 {
    ((1u64 << 32) + n as u64 - 1) / n as u64
}

/// One horizontal box pass of radius `r`: `dst[y][x]` averages the
/// `2r+1` taps `src[y][clamp(x-r..=x+r)]`, edge pixels replicating.
pub(crate) fn horizontal(
    src: &[u32],
    dst: &mut [u32],
    w: usize,
    h: usize,
    r: usize,
    threads: usize,
) {
    let n = (2 * r + 1) as u32;
    let half = n / 2;
    let magic = magic(n);
    parallel::bands(dst, w, threads, w * h, |first, band| {
        for (i, line) in band.chunks_exact_mut(w).enumerate() {
            let s = &src[(first + i) * w..][..w];
            let (mut a, mut red, mut green, mut blue) = (0u32, 0u32, 0u32, 0u32);
            for k in -(r as i32)..=r as i32 {
                let p = s[k.clamp(0, w as i32 - 1) as usize];
                a += p >> 24;
                red += (p >> 16) & 0xff;
                green += (p >> 8) & 0xff;
                blue += p & 0xff;
            }
            for (x, out) in line.iter_mut().enumerate() {
                *out = quotient(a + half, magic) << 24
                    | (quotient(red + half, magic) << 16)
                    | (quotient(green + half, magic) << 8)
                    | quotient(blue + half, magic);
                if x + 1 == w {
                    break;
                }
                // Slide the window one step: drop tap `x-r`, add `x+r+1`.
                let leave = s[(x as i32 - r as i32).clamp(0, w as i32 - 1) as usize];
                let enter = s[((x + r + 1) as i32).min(w as i32 - 1) as usize];
                a = a.wrapping_add((enter >> 24).wrapping_sub(leave >> 24));
                red = red.wrapping_add(((enter >> 16) & 0xff).wrapping_sub((leave >> 16) & 0xff));
                green = green.wrapping_add(((enter >> 8) & 0xff).wrapping_sub((leave >> 8) & 0xff));
                blue = blue.wrapping_add((enter & 0xff).wrapping_sub(leave & 0xff));
            }
        }
    });
}

/// One vertical box pass of radius `r`: `dst[y][x]` averages the
/// `2r+1` taps `src[clamp(y-r..=y+r)][x]`, edge rows replicating.
///
/// Each band carries its column sums down its rows, so a band only
/// re-seeds the window once at its first row.
pub(crate) fn vertical(src: &[u32], dst: &mut [u32], w: usize, h: usize, r: usize, threads: usize) {
    let n = (2 * r + 1) as u32;
    let half = n / 2;
    let magic = magic(n);
    parallel::bands(dst, w, threads, w * h, |first, band| {
        let rows = band.len() / w;
        // Running per-column sums for the window centered on `first`.
        let mut sums = vec![[0u32; 4]; w];
        for x in 0..w {
            let mut acc = [0u32; 4];
            for k in -(r as i32)..=r as i32 {
                let p = src[((first as i32 + k).clamp(0, h as i32 - 1) as usize) * w + x];
                acc[0] += p >> 24;
                acc[1] += (p >> 16) & 0xff;
                acc[2] += (p >> 8) & 0xff;
                acc[3] += p & 0xff;
            }
            sums[x] = acc;
        }
        for j in 0..rows {
            let y = first + j;
            let line = &mut band[j * w..][..w];
            for (x, out) in line.iter_mut().enumerate() {
                let s = sums[x];
                *out = quotient(s[0] + half, magic) << 24
                    | (quotient(s[1] + half, magic) << 16)
                    | (quotient(s[2] + half, magic) << 8)
                    | quotient(s[3] + half, magic);
            }
            if j + 1 == rows {
                break;
            }
            // Slide every column's window down one row.
            let leave = ((y as i32 - r as i32).clamp(0, h as i32 - 1) as usize) * w;
            let enter = ((y as i32 + r as i32 + 1).clamp(0, h as i32 - 1) as usize) * w;
            for (x, sum) in sums.iter_mut().enumerate() {
                let (out, inn) = (src[leave + x], src[enter + x]);
                sum[0] = sum[0].wrapping_add((inn >> 24).wrapping_sub(out >> 24));
                sum[1] = sum[1].wrapping_add(((inn >> 16) & 0xff).wrapping_sub((out >> 16) & 0xff));
                sum[2] = sum[2].wrapping_add(((inn >> 8) & 0xff).wrapping_sub((out >> 8) & 0xff));
                sum[3] = sum[3].wrapping_add((inn & 0xff).wrapping_sub(out & 0xff));
            }
        }
    });
}

/// Areas above this many pixels blur at reduced resolution instead:
/// the passes are `O(pixels)` each, so a full-window backdrop would
/// otherwise cost hundreds of milliseconds per damaged frame.
const FULL_RES_PIXELS: usize = 1 << 20;

/// Largest downsample factor for the reduced-resolution path.
const MAX_FACTOR: usize = 8;

/// Three box iterations — a close gaussian — over the `w`×`h` pixels
/// of `src`, using `tmp` (same size) as the second buffer and `small`
/// as reduced-resolution scratch. The blurred result is left in `src`.
///
/// Large areas downsample by a power of two, blur at that resolution
/// (radius scaled likewise), and bilinearly upsample — the same
/// approximation browsers use for large `backdrop-filter`s. Small
/// areas always take the exact path.
pub(crate) fn gaussian(
    src: &mut [u32],
    tmp: &mut [u32],
    small: &mut Vec<u32>,
    w: usize,
    h: usize,
    r: usize,
    threads: usize,
) {
    debug_assert_eq!(src.len(), w * h);
    debug_assert_eq!(tmp.len(), w * h);
    // Smallest power-of-two factor bringing the area under the budget.
    let mut factor = 1usize;
    while factor < MAX_FACTOR && w / factor * (h / factor) > FULL_RES_PIXELS {
        factor *= 2;
    }
    if factor > 1 {
        let (w2, h2) = (w.div_ceil(factor), h.div_ceil(factor));
        small.clear();
        small.resize(w2 * h2, 0);
        downsample(src, small, w, h, w2, h2, factor, threads);
        // `tmp` is at least `w2 * h2`; its prefix is the second small
        // buffer. Three ping-pong iterations leave the result in
        // `small`, matching [`gaussian`]'s contract on `src`.
        let r2 = (r / factor).max(1);
        for _ in 0..3 {
            horizontal(small, &mut tmp[..w2 * h2], w2, h2, r2, threads);
            vertical(&tmp[..w2 * h2], small, w2, h2, r2, threads);
        }
        upsample(small, src, w2, h2, w, h, factor, threads);
        return;
    }
    for _ in 0..3 {
        horizontal(src, tmp, w, h, r, threads);
        vertical(tmp, src, w, h, r, threads);
    }
}

/// Averages each `factor`×`factor` block of the `w`×`h` image `src`
/// into the `w2`×`h2` image `dst` (`w2 = ceil(w / factor)`), clamping
/// at the edges. Each source pixel is read once.
fn downsample(
    src: &[u32],
    dst: &mut [u32],
    w: usize,
    h: usize,
    w2: usize,
    h2: usize,
    factor: usize,
    threads: usize,
) {
    parallel::bands(dst, w2, threads, w2 * h2, |first, band| {
        for (i, line) in band.chunks_exact_mut(w2).enumerate() {
            let sy = first + i;
            let y0 = sy * factor;
            for (sx, out) in line.iter_mut().enumerate() {
                let x0 = sx * factor;
                let (mut a, mut red, mut green, mut blue, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
                for dy in 0..factor {
                    let y = (y0 + dy).min(h - 1);
                    for dx in 0..factor {
                        let p = src[y * w + (x0 + dx).min(w - 1)];
                        a += u64::from(p >> 24);
                        red += u64::from((p >> 16) & 0xff);
                        green += u64::from((p >> 8) & 0xff);
                        blue += u64::from(p & 0xff);
                        n += 1;
                    }
                }
                let q = |s: u64| ((s + n / 2) / n) as u32;
                *out = (q(a) << 24) | (q(red) << 16) | (q(green) << 8) | q(blue);
            }
        }
    });
}

/// Writes the `w2`×`h2` image `src` into the `w`×`h` image `dst`
/// (`w = w2 * factor` nominally) with bilinear filtering, clamping at
/// the edges.
///
/// The column mapping is fixed for the whole image, so it is tabulated
/// once; rows reuse the same fixed-point lerp with 8 fractional bits.
fn upsample(
    src: &[u32],
    dst: &mut [u32],
    w2: usize,
    h2: usize,
    w: usize,
    h: usize,
    factor: usize,
    threads: usize,
) {
    let f = factor as f32;
    let max_x = w2.saturating_sub(1) as f32;
    let max_y = h2.saturating_sub(1) as f32;
    // (x0, x1, fx) per output column, fx in 1/256 units.
    let cols: Vec<(usize, usize, u32)> = (0..w)
        .map(|x| {
            let gx = ((x as f32 + 0.5) / f - 0.5).clamp(0.0, max_x);
            let x0 = gx.floor() as usize;
            let fx = ((gx - x0 as f32) * 256.0).round() as u32;
            (x0, (x0 + 1).min(w2 - 1), fx)
        })
        .collect();
    parallel::bands(dst, w, threads, w * h, |first, band| {
        for (i, line) in band.chunks_exact_mut(w).enumerate() {
            let y = first + i;
            let gy = ((y as f32 + 0.5) / f - 0.5).clamp(0.0, max_y);
            let y0 = gy.floor() as usize;
            let y1 = (y0 + 1).min(h2 - 1);
            let fy = ((gy - y0 as f32) * 256.0).round() as u32;
            let (top, bot) = (&src[y0 * w2..][..w2], &src[y1 * w2..][..w2]);
            for (x, out) in line.iter_mut().enumerate() {
                let (x0, x1, fx) = cols[x];
                let mut px = 0u32;
                for shift in [24u32, 16, 8, 0] {
                    let chan = |p: u32| (p >> shift) & 0xff;
                    let a = (chan(top[x0]) * (256 - fx) + chan(top[x1]) * fx) >> 8;
                    let b = (chan(bot[x0]) * (256 - fx) + chan(bot[x1]) * fx) >> 8;
                    px |= ((a * (256 - fy) + b * fy) >> 8) << shift;
                }
                *out = px;
            }
        }
    });
}
