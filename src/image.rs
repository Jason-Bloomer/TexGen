// Image: w x h x c float32, interleaved channels. Parallel helpers.

use rayon::prelude::*;

pub const PAR_MIN: usize = 1 << 14;

#[derive(Clone, Debug)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub c: usize,
    pub data: Vec<f32>,
}

impl Image {
    pub fn new(w: usize, h: usize, c: usize) -> Image {
        Image { w, h, c, data: vec![0.0; w * h * c] }
    }
    pub fn filled(w: usize, h: usize, c: usize, v: &[f32]) -> Image {
        let mut im = Image::new(w, h, c);
        for p in im.data.chunks_mut(c) {
            for k in 0..c {
                p[k] = v[k.min(v.len() - 1)];
            }
        }
        im
    }
    pub fn len(&self) -> usize {
        self.w * self.h
    }
    #[inline]
    pub fn at(&self, x: usize, y: usize, k: usize) -> f32 {
        self.data[(y * self.w + x) * self.c + k]
    }
    /// Build from a per-pixel function f(x, y) -> value (single channel), in parallel.
    pub fn from_fn<F: Fn(usize, usize) -> f32 + Sync>(w: usize, h: usize, f: F) -> Image {
        let mut data = vec![0.0f32; w * h];
        if w * h >= PAR_MIN {
            data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for x in 0..w {
                    row[x] = f(x, y);
                }
            });
        } else {
            for y in 0..h {
                for x in 0..w {
                    data[y * w + x] = f(x, y);
                }
            }
        }
        Image { w, h, c: 1, data }
    }
    /// Per-pixel function writing c channels.
    pub fn from_fn_c<F: Fn(usize, usize, &mut [f32]) + Sync>(w: usize, h: usize, c: usize, f: F) -> Image {
        let mut data = vec![0.0f32; w * h * c];
        if w * h >= PAR_MIN {
            data.par_chunks_mut(w * c).enumerate().for_each(|(y, row)| {
                for x in 0..w {
                    f(x, y, &mut row[x * c..x * c + c]);
                }
            });
        } else {
            for y in 0..h {
                for x in 0..w {
                    let o = (y * w + x) * c;
                    f(x, y, &mut data[o..o + c]);
                }
            }
        }
        Image { w, h, c, data }
    }
    pub fn map<F: Fn(f32) -> f32 + Sync + Send>(&self, f: F) -> Image {
        let mut out = self.clone();
        if out.data.len() >= PAR_MIN {
            out.data.par_iter_mut().for_each(|v| *v = f(*v));
        } else {
            out.data.iter_mut().for_each(|v| *v = f(*v));
        }
        out
    }
    pub fn map_inplace<F: Fn(f32) -> f32 + Sync + Send>(&mut self, f: F) {
        if self.data.len() >= PAR_MIN {
            self.data.par_iter_mut().for_each(|v| *v = f(*v));
        } else {
            self.data.iter_mut().for_each(|v| *v = f(*v));
        }
    }
    pub fn channel(&self, k: usize) -> Image {
        let c = self.c;
        let mut out = Image::new(self.w, self.h, 1);
        for (i, v) in out.data.iter_mut().enumerate() {
            *v = self.data[i * c + k];
        }
        out
    }
    pub fn min_max(&self) -> (f32, f32) {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for &v in &self.data {
            if v < lo {
                lo = v;
            }
            if v > hi {
                hi = v;
            }
        }
        (lo, hi)
    }
    pub fn mean(&self) -> f64 {
        let s: f64 = if self.data.len() >= PAR_MIN {
            self.data.par_iter().map(|&v| v as f64).sum()
        } else {
            self.data.iter().map(|&v| v as f64).sum()
        };
        s / self.data.len().max(1) as f64
    }
    pub fn std(&self) -> f64 {
        let m = self.mean();
        let s: f64 = self.data.iter().map(|&v| (v as f64 - m).powi(2)).sum();
        (s / self.data.len().max(1) as f64).sqrt()
    }
    /// Quantile (q in 0..1) over all values, using a strided sample for big images.
    pub fn quantile(&self, q: f64) -> f32 {
        quantile_of(&self.data, q)
    }
    pub fn has_nan(&self) -> bool {
        self.data.iter().any(|v| !v.is_finite())
    }
}

pub fn quantile_of(data: &[f32], q: f64) -> f32 {
    if data.is_empty() {
        return 0.0;
    }
    let stride = (data.len() / 400_000).max(1);
    let mut s: Vec<f32> = data.iter().step_by(stride).copied().filter(|v| v.is_finite()).collect();
    if s.is_empty() {
        return 0.0;
    }
    let q = q.clamp(0.0, 1.0);
    let pos = q * (s.len() - 1) as f64;
    let i = pos.floor() as usize;
    let fr = (pos - i as f64) as f32;
    let (_, a, rest) = s.select_nth_unstable_by(i, |a, b| a.partial_cmp(b).unwrap());
    let a = *a;
    if fr > 0.0 && !rest.is_empty() {
        let b = rest.iter().cloned().fold(f32::INFINITY, f32::min);
        a + (b - a) * fr
    } else {
        a
    }
}

#[inline]
pub fn wrapi(i: isize, n: usize) -> usize {
    i.rem_euclid(n as isize) as usize
}

/// Separable gaussian blur, sigma in pixels. wrap = periodic boundary.
pub fn blur(img: &Image, sigma: f32, wrap: bool) -> Image {
    if sigma <= 0.05 {
        return img.clone();
    }
    if sigma > 24.0 {
        // three box passes approximate a gaussian (fast for big radii)
        let mut cur = img.clone();
        let n = 3.0f32;
        let wideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
        let mut wl = wideal.floor() as i32;
        if wl % 2 == 0 {
            wl -= 1;
        }
        let wu = wl + 2;
        let mideal = (12.0 * sigma * sigma - n * (wl * wl) as f32 - 4.0 * n * wl as f32 - 3.0 * n) / (-4.0 * wl as f32 - 4.0);
        let m = mideal.round() as i32;
        for i in 0..3 {
            let r = (if i < m { wl } else { wu } - 1) / 2;
            cur = box_pass(&cur, r as usize, true, wrap);
            cur = box_pass(&cur, r as usize, false, wrap);
        }
        return cur;
    }
    let r = (sigma * 3.0).ceil() as isize;
    let mut k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let s: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= s);
    let tmp = conv1d(img, &k, r, true, wrap);
    conv1d(&tmp, &k, r, false, wrap)
}

fn conv1d(img: &Image, k: &[f32], r: isize, horiz: bool, wrap: bool) -> Image {
    let (w, h, c) = (img.w, img.h, img.c);
    let mut out = Image::new(w, h, c);
    let src = &img.data;
    out.data.par_chunks_mut(w * c).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            for ch in 0..c {
                let mut acc = 0.0f32;
                for (j, kv) in k.iter().enumerate() {
                    let o = j as isize - r;
                    let (sx, sy) = if horiz { (x as isize + o, y as isize) } else { (x as isize, y as isize + o) };
                    let (sx, sy) = if wrap {
                        (wrapi(sx, w), wrapi(sy, h))
                    } else {
                        (sx.clamp(0, w as isize - 1) as usize, sy.clamp(0, h as isize - 1) as usize)
                    };
                    acc += kv * src[(sy * w + sx) * c + ch];
                }
                row[x * c + ch] = acc;
            }
        }
    });
    out
}

fn box_pass(img: &Image, r: usize, horiz: bool, wrap: bool) -> Image {
    let (w, h, c) = (img.w, img.h, img.c);
    let n = if horiz { w } else { h };
    let lines = if horiz { h } else { w };
    let mut out = Image::new(w, h, c);
    let src = &img.data;
    let norm = 1.0 / (2 * r + 1) as f32;
    let get = |line: usize, i: isize, ch: usize| -> f32 {
        let i = if wrap { wrapi(i, n) } else { i.clamp(0, n as isize - 1) as usize };
        let (x, y) = if horiz { (i, line) } else { (line, i) };
        src[(y * w + x) * c + ch]
    };
    let results: Vec<Vec<f32>> = (0..lines)
        .into_par_iter()
        .map(|line| {
            let mut res = vec![0.0f32; n * c];
            for ch in 0..c {
                let mut acc = 0.0f64;
                for i in -(r as isize)..=(r as isize) {
                    acc += get(line, i, ch) as f64;
                }
                for i in 0..n {
                    res[i * c + ch] = (acc as f32) * norm;
                    acc += get(line, i as isize + r as isize + 1, ch) as f64;
                    acc -= get(line, i as isize - r as isize, ch) as f64;
                }
            }
            res
        })
        .collect();
    for (line, res) in results.into_iter().enumerate() {
        for i in 0..n {
            let (x, y) = if horiz { (i, line) } else { (line, i) };
            for ch in 0..c {
                out.data[(y * w + x) * c + ch] = res[i * c + ch];
            }
        }
    }
    out
}

/// Bilinear sample at continuous pixel coords (px, py), channel k.
#[inline]
pub fn bilinear(img: &Image, px: f32, py: f32, k: usize, wrap: bool) -> f32 {
    let fx = px - 0.5;
    let fy = py - 0.5;
    let x0 = fx.floor();
    let y0 = fy.floor();
    let tx = fx - x0;
    let ty = fy - y0;
    let (x0, y0) = (x0 as isize, y0 as isize);
    let (w, h) = (img.w, img.h);
    let ix = |x: isize| if wrap { wrapi(x, w) } else { x.clamp(0, w as isize - 1) as usize };
    let iy = |y: isize| if wrap { wrapi(y, h) } else { y.clamp(0, h as isize - 1) as usize };
    let (a, b) = (ix(x0), ix(x0 + 1));
    let (cc, d) = (iy(y0), iy(y0 + 1));
    let v00 = img.at(a, cc, k);
    let v10 = img.at(b, cc, k);
    let v01 = img.at(a, d, k);
    let v11 = img.at(b, d, k);
    let top = v00 + (v10 - v00) * tx;
    let bot = v01 + (v11 - v01) * tx;
    top + (bot - top) * ty
}

/// Exact euclidean distance transform (Felzenszwalb). Input: boolean seeds.
/// Returns distance in pixels to the nearest seed. wrap = periodic.
pub fn edt(seed: &[bool], w: usize, h: usize, wrap: bool) -> Vec<f32> {
    const INF: f32 = 1e20;
    let mut f: Vec<f32> = seed.iter().map(|&s| if s { 0.0 } else { INF }).collect();
    // rows
    let rows: Vec<Vec<f32>> = (0..h)
        .into_par_iter()
        .map(|y| dt1d_line(&f[y * w..(y + 1) * w], wrap))
        .collect();
    for (y, r) in rows.into_iter().enumerate() {
        f[y * w..(y + 1) * w].copy_from_slice(&r);
    }
    // cols
    let cols: Vec<Vec<f32>> = (0..w)
        .into_par_iter()
        .map(|x| {
            let col: Vec<f32> = (0..h).map(|y| f[y * w + x]).collect();
            dt1d_line(&col, wrap)
        })
        .collect();
    for (x, col) in cols.into_iter().enumerate() {
        for y in 0..h {
            f[y * w + x] = col[y];
        }
    }
    f.iter().map(|v| v.sqrt()).collect()
}

fn dt1d_line(line: &[f32], wrap: bool) -> Vec<f32> {
    let n = line.len();
    if wrap {
        let mut ext = Vec::with_capacity(n * 3);
        for _ in 0..3 {
            ext.extend_from_slice(line);
        }
        let d = dt1d(&ext);
        d[n..2 * n].to_vec()
    } else {
        dt1d(line)
    }
}

fn dt1d(f32in: &[f32]) -> Vec<f32> {
    let n = f32in.len();
    let f: Vec<f64> = f32in.iter().map(|&v| v as f64).collect();
    let mut d = vec![0.0f32; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut k = 0usize;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    let isect = |q: usize, p: usize| -> f64 {
        ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2.0 * q as f64 - 2.0 * p as f64)
    };
    for q in 1..n {
        let mut s = isect(q, v[k]);
        while s <= z[k] {
            k -= 1;
            s = isect(q, v[k]);
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }
    k = 0;
    for q in 0..n {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let p = v[k];
        let dq = q as f64 - p as f64;
        d[q] = (dq * dq + f[p]).min(1e20) as f32;
    }
    d
}

/// Downscale with box filter to fit within max_side (keeps aspect).
pub fn downscale(img: &Image, nw: usize, nh: usize) -> Image {
    if nw == img.w && nh == img.h {
        return img.clone();
    }
    let c = img.c;
    let sx = img.w as f32 / nw as f32;
    let sy = img.h as f32 / nh as f32;
    Image::from_fn_c(nw, nh, c, |x, y, out| {
        let x0 = (x as f32 * sx) as usize;
        let x1 = (((x + 1) as f32 * sx).ceil() as usize).min(img.w).max(x0 + 1);
        let y0 = (y as f32 * sy) as usize;
        let y1 = (((y + 1) as f32 * sy).ceil() as usize).min(img.h).max(y0 + 1);
        let n = ((x1 - x0) * (y1 - y0)) as f32;
        for k in 0..c {
            let mut acc = 0.0;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    acc += img.at(xx, yy, k);
                }
            }
            out[k] = acc / n;
        }
    })
}
