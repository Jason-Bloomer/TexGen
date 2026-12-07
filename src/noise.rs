// Periodic (tileable) noise primitives. All lattices wrap with integer periods so
// every function tiles over the unit square (and over t in [0,1) when animated).

#[inline]
pub fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

#[inline]
pub fn hash3(x: i64, y: i64, z: i64, seed: u64) -> u64 {
    let mut h = seed ^ 0x9e3779b97f4a7c15;
    h = mix64(h ^ (x as u64).wrapping_mul(0x8cb92ba72f3d8dd7));
    h = mix64(h ^ (y as u64).wrapping_mul(0xa24baed4963ee407));
    h = mix64(h ^ (z as u64).wrapping_mul(0x9fb21c651e98df25));
    h
}

#[inline]
pub fn hash_f(x: i64, y: i64, z: i64, seed: u64) -> f32 {
    (hash3(x, y, z, seed) >> 40) as f32 / (1u64 << 24) as f32
}

pub fn hash_str(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    mix64(h)
}

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn pmod(a: i64, p: i64) -> i64 {
    a.rem_euclid(p)
}

/// 2D periodic gradient noise. Coordinates already scaled by period; px, py = integer periods.
/// Range approximately [-1, 1].
#[inline]
pub fn perlin2(x: f32, y: f32, px: i64, py: i64, seed: u64) -> f32 {
    let xf = x.floor();
    let yf = y.floor();
    let fx = x - xf;
    let fy = y - yf;
    let x0 = pmod(xf as i64, px);
    let y0 = pmod(yf as i64, py);
    let x1 = pmod(x0 + 1, px);
    let y1 = pmod(y0 + 1, py);
    let g = |ix: i64, iy: i64, dx: f32, dy: f32| -> f32 {
        let a = hash_f(ix, iy, 0, seed) * std::f32::consts::TAU;
        a.cos() * dx + a.sin() * dy
    };
    let n00 = g(x0, y0, fx, fy);
    let n10 = g(x1, y0, fx - 1.0, fy);
    let n01 = g(x0, y1, fx, fy - 1.0);
    let n11 = g(x1, y1, fx - 1.0, fy - 1.0);
    let u = fade(fx);
    let v = fade(fy);
    let a = n00 + u * (n10 - n00);
    let b = n01 + u * (n11 - n01);
    (a + v * (b - a)) * 1.4142
}

const G3: [[f32; 3]; 12] = [
    [1., 1., 0.], [-1., 1., 0.], [1., -1., 0.], [-1., -1., 0.],
    [1., 0., 1.], [-1., 0., 1.], [1., 0., -1.], [-1., 0., -1.],
    [0., 1., 1.], [0., -1., 1.], [0., 1., -1.], [0., -1., -1.],
];

/// 3D periodic gradient noise (third axis typically time).
#[inline]
pub fn perlin3(x: f32, y: f32, z: f32, px: i64, py: i64, pz: i64, seed: u64) -> f32 {
    let (xf, yf, zf) = (x.floor(), y.floor(), z.floor());
    let (fx, fy, fz) = (x - xf, y - yf, z - zf);
    let x0 = pmod(xf as i64, px);
    let y0 = pmod(yf as i64, py);
    let z0 = pmod(zf as i64, pz);
    let (x1, y1, z1) = (pmod(x0 + 1, px), pmod(y0 + 1, py), pmod(z0 + 1, pz));
    let g = |ix: i64, iy: i64, iz: i64, dx: f32, dy: f32, dz: f32| -> f32 {
        let gi = &G3[(hash3(ix, iy, iz, seed) % 12) as usize];
        gi[0] * dx + gi[1] * dy + gi[2] * dz
    };
    let (u, v, w) = (fade(fx), fade(fy), fade(fz));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c000 = g(x0, y0, z0, fx, fy, fz);
    let c100 = g(x1, y0, z0, fx - 1., fy, fz);
    let c010 = g(x0, y1, z0, fx, fy - 1., fz);
    let c110 = g(x1, y1, z0, fx - 1., fy - 1., fz);
    let c001 = g(x0, y0, z1, fx, fy, fz - 1.);
    let c101 = g(x1, y0, z1, fx - 1., fy, fz - 1.);
    let c011 = g(x0, y1, z1, fx, fy - 1., fz - 1.);
    let c111 = g(x1, y1, z1, fx - 1., fy - 1., fz - 1.);
    let a = lerp(lerp(c000, c100, u), lerp(c010, c110, u), v);
    let b = lerp(lerp(c001, c101, u), lerp(c011, c111, u), v);
    lerp(a, b, w)
}

/// Periodic value noise (smooth interpolated random lattice), range [-1, 1].
#[inline]
pub fn value2(x: f32, y: f32, px: i64, py: i64, seed: u64) -> f32 {
    let (xf, yf) = (x.floor(), y.floor());
    let (fx, fy) = (x - xf, y - yf);
    let x0 = pmod(xf as i64, px);
    let y0 = pmod(yf as i64, py);
    let (x1, y1) = (pmod(x0 + 1, px), pmod(y0 + 1, py));
    let h = |a: i64, b: i64| hash_f(a, b, 7, seed) * 2.0 - 1.0;
    let (u, v) = (fade(fx), fade(fy));
    let a = h(x0, y0) + u * (h(x1, y0) - h(x0, y0));
    let b = h(x0, y1) + u * (h(x1, y1) - h(x0, y1));
    a + v * (b - a)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Perlin,
    Ridged,
    Billow,
    Value,
    Turb,
}

pub struct Fbm {
    pub fx: f64,
    pub fy: f64,
    pub octaves: usize,
    pub gain: f32,
    pub lac: f64,
    pub kind: Kind,
    pub zfreq: f64,
    pub seed: u64,
    pub max_fx: f64,
    pub max_fy: f64,
    pub has_z: bool,
}

pub struct Octave {
    px: i64,
    py: i64,
    pz: i64,
    amp: f32,
    seed: u64,
    /// 2D: (cos, sin) gradient per lattice point; 3D: gradient index
    g2: Vec<(f32, f32)>,
    g3: Vec<u8>,
}

#[inline]
fn perlin2_tab(x: f32, y: f32, o: &Octave) -> f32 {
    let (px, py) = (o.px, o.py);
    let xf = x.floor();
    let yf = y.floor();
    let fx = x - xf;
    let fy = y - yf;
    let x0 = pmod(xf as i64, px);
    let y0 = pmod(yf as i64, py);
    let x1 = if x0 + 1 == px { 0 } else { x0 + 1 };
    let y1 = if y0 + 1 == py { 0 } else { y0 + 1 };
    let g = |ix: i64, iy: i64, dx: f32, dy: f32| -> f32 {
        let gg = o.g2[(iy * px + ix) as usize];
        gg.0 * dx + gg.1 * dy
    };
    let n00 = g(x0, y0, fx, fy);
    let n10 = g(x1, y0, fx - 1.0, fy);
    let n01 = g(x0, y1, fx, fy - 1.0);
    let n11 = g(x1, y1, fx - 1.0, fy - 1.0);
    let u = fade(fx);
    let v = fade(fy);
    let a = n00 + u * (n10 - n00);
    let b = n01 + u * (n11 - n01);
    (a + v * (b - a)) * 1.4142
}

#[inline]
fn perlin3_tab(x: f32, y: f32, z: f32, o: &Octave) -> f32 {
    let (px, py, pz) = (o.px, o.py, o.pz);
    let (xf, yf, zf) = (x.floor(), y.floor(), z.floor());
    let (fx, fy, fz) = (x - xf, y - yf, z - zf);
    let x0 = pmod(xf as i64, px);
    let y0 = pmod(yf as i64, py);
    let z0 = pmod(zf as i64, pz);
    let x1 = if x0 + 1 == px { 0 } else { x0 + 1 };
    let y1 = if y0 + 1 == py { 0 } else { y0 + 1 };
    let z1 = if z0 + 1 == pz { 0 } else { z0 + 1 };
    let g = |ix: i64, iy: i64, iz: i64, dx: f32, dy: f32, dz: f32| -> f32 {
        let gi = &G3[o.g3[((iz * py + iy) * px + ix) as usize] as usize];
        gi[0] * dx + gi[1] * dy + gi[2] * dz
    };
    let (u, v, w) = (fade(fx), fade(fy), fade(fz));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c000 = g(x0, y0, z0, fx, fy, fz);
    let c100 = g(x1, y0, z0, fx - 1., fy, fz);
    let c010 = g(x0, y1, z0, fx, fy - 1., fz);
    let c110 = g(x1, y1, z0, fx - 1., fy - 1., fz);
    let c001 = g(x0, y0, z1, fx, fy, fz - 1.);
    let c101 = g(x1, y0, z1, fx - 1., fy, fz - 1.);
    let c011 = g(x0, y1, z1, fx, fy - 1., fz - 1.);
    let c111 = g(x1, y1, z1, fx - 1., fy - 1., fz - 1.);
    let a = lerp(lerp(c000, c100, u), lerp(c010, c110, u), v);
    let b = lerp(lerp(c001, c101, u), lerp(c011, c111, u), v);
    lerp(a, b, w)
}

impl Fbm {
    pub fn octaves(&self) -> (Vec<Octave>, f32) {
        let mut v = Vec::new();
        let mut amp = 1.0f32;
        let mut norm = 0.0f32;
        for o in 0..self.octaves.max(1) {
            let m = self.lac.powi(o as i32);
            let px = (self.fx * m).round().max(1.0) as i64;
            let py = (self.fy * m).round().max(1.0) as i64;
            if o > 0 && (px as f64 > self.max_fx || py as f64 > self.max_fy) {
                break;
            }
            let pz = (self.zfreq * m).round().max(1.0) as i64;
            let seed = mix64(self.seed ^ (o as u64 + 1).wrapping_mul(0x51afd7ed558ccd));
            let mut g2 = Vec::new();
            let mut g3 = Vec::new();
            if self.kind != Kind::Value {
                if self.has_z {
                    if px * py * pz <= 8_000_000 {
                        for iz in 0..pz {
                            for iy in 0..py {
                                for ix in 0..px {
                                    g3.push((hash3(ix, iy, iz, seed) % 12) as u8);
                                }
                            }
                        }
                    }
                } else if px * py <= 8_000_000 {
                    for iy in 0..py {
                        for ix in 0..px {
                            let a = hash_f(ix, iy, 0, seed) * std::f32::consts::TAU;
                            g2.push((a.cos(), a.sin()));
                        }
                    }
                }
            }
            v.push(Octave { px, py, pz, amp, seed, g2, g3 });
            norm += amp;
            amp *= self.gain;
        }
        (v, norm.max(1e-6))
    }
    #[inline]
    pub fn eval(&self, oct: &(Vec<Octave>, f32), u: f32, v: f32, z: f32) -> f32 {
        let mut total = 0.0f32;
        for o in &oct.0 {
            let n = match (self.kind, self.has_z) {
                (Kind::Value, _) => value2(u * o.px as f32, v * o.py as f32, o.px, o.py, o.seed),
                (_, true) if !o.g3.is_empty() => perlin3_tab(u * o.px as f32, v * o.py as f32, z * o.pz as f32, o) * 1.2,
                (_, true) => perlin3(u * o.px as f32, v * o.py as f32, z * o.pz as f32, o.px, o.py, o.pz, o.seed) * 1.2,
                (_, false) if !o.g2.is_empty() => perlin2_tab(u * o.px as f32, v * o.py as f32, o),
                (_, false) => perlin2(u * o.px as f32, v * o.py as f32, o.px, o.py, o.seed),
            };
            let n = match self.kind {
                Kind::Ridged => 1.0 - 2.0 * n.abs(),
                Kind::Billow => 2.0 * n.abs() - 1.0,
                Kind::Turb => n.abs(),
                _ => n,
            };
            total += o.amp * n;
        }
        total / oct.1
    }
}

/// Voronoi result for one pixel.
#[derive(Default, Clone, Copy)]
pub struct Vor {
    pub f1: f32,
    pub f2: f32,
    pub edge: f32,
    pub id: f32,
    pub id2: f32,
    pub cx: f32,
    pub cy: f32,
    pub dx: f32,
    pub dy: f32,
}

pub struct VorParams {
    pub table: Vec<(f32, f32)>,
    pub fx: i64,
    pub fy: i64,
    pub jitter: f32,
    pub seed: u64,
    pub stagger: bool,
    pub metric: u8, // 0 euclid, 1 manhattan, 2 chebyshev
    pub aspect: f32, // height/width so distances are in width units
    pub move_amt: f32,
    pub t: f32,
}

impl VorParams {
    /// Precompute every cell's feature-point offset (call once before eval).
    pub fn build(&mut self) {
        let n = (self.fx * self.fy) as usize;
        let mut t = Vec::with_capacity(n);
        for wy in 0..self.fy {
            for wx in 0..self.fx {
                t.push(self.point_raw(wx, wy));
            }
        }
        self.table = t;
    }
    #[inline]
    fn point(&self, ix: i64, iy: i64) -> (f32, f32) {
        let wx = pmod(ix, self.fx);
        let wy = pmod(iy, self.fy);
        if !self.table.is_empty() {
            let o = self.table[(wy * self.fx + wx) as usize];
            let sh = if self.stagger && pmod(iy, 2) == 1 { 0.5 } else { 0.0 };
            return (ix as f32 + o.0 + sh, iy as f32 + o.1);
        }
        let o = self.point_raw(wx, wy);
        let sh = if self.stagger && pmod(iy, 2) == 1 { 0.5 } else { 0.0 };
        (ix as f32 + o.0 + sh, iy as f32 + o.1)
    }
    /// offset of the feature point inside wrapped cell (wx, wy), without stagger
    fn point_raw(&self, wx: i64, wy: i64) -> (f32, f32) {
        let mut ox = 0.5 + (hash_f(wx, wy, 1, self.seed) - 0.5) * self.jitter;
        let mut oy = 0.5 + (hash_f(wx, wy, 2, self.seed) - 0.5) * self.jitter;
        if self.move_amt > 0.0 {
            let ph = hash_f(wx, wy, 5, self.seed) * std::f32::consts::TAU;
            let ang = hash_f(wx, wy, 6, self.seed) * std::f32::consts::TAU;
            let s = (std::f32::consts::TAU * self.t + ph).sin() * self.move_amt * 0.5;
            ox += ang.cos() * s;
            oy += ang.sin() * s;
        }
        (ox, oy)
    }
    #[inline]
    fn dist(&self, dx: f32, dy: f32) -> f32 {
        match self.metric {
            1 => dx.abs() + dy.abs(),
            2 => dx.abs().max(dy.abs()),
            _ => (dx * dx + dy * dy).sqrt(),
        }
    }
    /// u, v in tile coords.
    pub fn eval(&self, u: f32, v: f32) -> Vor {
        let x = u * self.fx as f32;
        let y = v * self.fy as f32;
        let cx = x.floor() as i64;
        let cy = y.floor() as i64;
        // scale cell-space deltas to width units
        let sx = 1.0 / self.fx as f32;
        let sy = self.aspect / self.fy as f32;
        let mut f1 = f32::INFINITY;
        let mut f2 = f32::INFINITY;
        let mut best = (0i64, 0i64, 0f32, 0f32);
        let r = if self.stagger || self.move_amt > 0.5 || self.jitter > 1.0 { 2 } else { 1 };
        for j in -r..=r {
            for i in -r..=r {
                let (px, py) = self.point(cx + i, cy + j);
                let dx = (px - x) * sx;
                let dy = (py - y) * sy;
                let d = self.dist(dx, dy);
                if d < f1 {
                    f2 = f1;
                    f1 = d;
                    best = (cx + i, cy + j, px, py);
                } else if d < f2 {
                    f2 = d;
                }
            }
        }
        // distance to the nearest cell border (bisector distance), euclidean
        let (bx, by) = ((best.2 - x) * sx, (best.3 - y) * sy);
        let mut edge = f32::INFINITY;
        let r2 = if r == 1 { 2 } else { 3 };
        for j in -r2..=r2 {
            for i in -r2..=r2 {
                let (ix, iy) = (best.0 + i, best.1 + j);
                if ix == best.0 && iy == best.1 {
                    continue;
                }
                let (px, py) = self.point(ix, iy);
                let (ox, oy) = ((px - x) * sx, (py - y) * sy);
                let (ddx, ddy) = (ox - bx, oy - by);
                let len2 = ddx * ddx + ddy * ddy;
                if len2 < 1e-12 {
                    continue;
                }
                let len = len2.sqrt();
                let mx = 0.5 * (bx + ox);
                let my = 0.5 * (by + oy);
                let e = (mx * ddx + my * ddy) / len;
                if e < edge {
                    edge = e;
                }
            }
        }
        let wx = pmod(best.0, self.fx);
        let wy = pmod(best.1, self.fy);
        let cxw = (best.2 / self.fx as f32).rem_euclid(1.0);
        let cyw = (best.3 / self.fy as f32).rem_euclid(1.0);
        Vor {
            f1,
            f2,
            edge: edge.max(0.0),
            id: hash_f(wx, wy, 3, self.seed),
            id2: hash_f(wx, wy, 4, self.seed),
            cx: cxw,
            cy: cyw,
            dx: bx,
            dy: by,
        }
    }
}
