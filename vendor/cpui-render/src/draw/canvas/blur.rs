//! Separable box blur: three passes approximate a gaussian, the
//! `backdrop-filter: blur()` primitive.
//!
//! Buffers are tight rows of `w` pixels (`0xAARRGGBB`). Each pass reads
//! `src` and writes `dst`; [`gaussian`] ping-pongs between them and
//! leaves the result in `src`.

use crate::parallel;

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
                *out = ((a + half) / n) << 24
                    | (((red + half) / n) << 16)
                    | (((green + half) / n) << 8)
                    | ((blue + half) / n);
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
                *out = ((s[0] + half) / n) << 24
                    | (((s[1] + half) / n) << 16)
                    | (((s[2] + half) / n) << 8)
                    | ((s[3] + half) / n);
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

/// Three box iterations — a close gaussian — over the `w`×`h` pixels
/// of `src`, using `tmp` (same size) as the second buffer. The blurred
/// result is left in `src`.
pub(crate) fn gaussian(
    src: &mut [u32],
    tmp: &mut [u32],
    w: usize,
    h: usize,
    r: usize,
    threads: usize,
) {
    debug_assert_eq!(src.len(), w * h);
    debug_assert_eq!(tmp.len(), w * h);
    for _ in 0..3 {
        horizontal(src, tmp, w, h, r, threads);
        vertical(tmp, src, w, h, r, threads);
    }
}
