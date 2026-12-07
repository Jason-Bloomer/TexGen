use super::{def, Args, BuiltinDef};
use crate::error::{err, R};
use crate::image::{Image, PAR_MIN};
use crate::interp::{Interp, Rng};
use crate::noise::*;
use crate::value::*;
use rayon::prelude::*;
use std::rc::Rc;

/// Evaluate f(u, v, z) over the broadcast shape of three operands.
pub fn field3<F: Fn(f32, f32, f32) -> f32 + Sync>(u: &Value, v: &Value, z: &Value, what: &str, f: F) -> R<Value> {
    let ou = Opnd::from(u, what)?;
    let ov = Opnd::from(v, what)?;
    let oz = Opnd::from(z, what)?;
    let mut wh: Option<(usize, usize)> = None;
    for o in [&ou, &ov, &oz] {
        match o {
            Opnd::I(i) => {
                if i.c != 1 {
                    return err(format!("{what}: coordinate images must be single-channel"));
                }
                match wh {
                    None => wh = Some((i.w, i.h)),
                    Some((w, h)) if w != i.w || h != i.h => return err(format!("{what}: coordinate image sizes differ")),
                    _ => {}
                }
            }
            Opnd::A(_) => return err(format!("{what}: coordinates must be numbers or images, not arrays")),
            _ => {}
        }
    }
    let g = |o: &Opnd, p: usize| -> f32 {
        match o {
            Opnd::S(s) => *s,
            Opnd::I(i) => i.data[p],
            Opnd::A(_) => 0.0,
        }
    };
    match wh {
        None => Ok(Value::Num(f(g(&ou, 0), g(&ov, 0), g(&oz, 0)) as f64)),
        Some((w, h)) => {
            let mut out = Image::new(w, h, 1);
            if w * h >= PAR_MIN {
                out.data.par_iter_mut().enumerate().for_each(|(p, o)| *o = f(g(&ou, p), g(&ov, p), g(&oz, p)));
            } else {
                out.data.iter_mut().enumerate().for_each(|(p, o)| *o = f(g(&ou, p), g(&ov, p), g(&oz, p)));
            }
            Ok(Value::img(out))
        }
    }
}

fn uv(it: &mut Interp, a: &Args) -> (Value, Value) {
    let (cx, cy) = it.coords();
    let u = a.v(0).cloned().unwrap_or(Value::Img(cx));
    let v = a.v(1).cloned().unwrap_or(Value::Img(cy));
    (u, v)
}

fn parse_kind(s: &str) -> R<Kind> {
    Ok(match s {
        "perlin" | "gradient" => Kind::Perlin,
        "ridged" => Kind::Ridged,
        "billow" => Kind::Billow,
        "value" => Kind::Value,
        "turb" | "turbulence" => Kind::Turb,
        _ => return err(format!("unknown noise kind '{s}' (perlin, ridged, billow, turb, value)")),
    })
}

// fbm(u, v, freq, octaves, gain, lac, kind, z, zfreq, seed)
fn f_fbm(it: &mut Interp, a: &mut Args) -> R<Value> {
    fbm_impl(it, a, 5)
}
fn f_perlin(it: &mut Interp, a: &mut Args) -> R<Value> {
    fbm_impl(it, a, 1)
}
fn fbm_impl(it: &mut Interp, a: &mut Args, default_oct: i64) -> R<Value> {
    let (u, v) = uv(it, a);
    let (fx, fy) = a.pair(2, 4.0)?;
    let octaves = a.int(3, default_oct)?.clamp(1, 16) as usize;
    let gain = a.num(4, 0.5)? as f32;
    let lac = a.num(5, 2.0)?;
    let kind = parse_kind(&a.str(6, "perlin")?)?;
    let z = a.v(7).cloned();
    let zfreq = a.num(8, 1.0)?;
    let seed = it.noise_seed(a.v(9))?;
    let fb = Fbm {
        fx,
        fy,
        octaves,
        gain,
        lac,
        kind,
        zfreq,
        seed,
        max_fx: it.canvas.w as f64 / 2.5,
        max_fy: it.canvas.h as f64 / 2.5,
        has_z: z.is_some() && kind != Kind::Value,
    };
    let oct = fb.octaves();
    let zv = z.unwrap_or(Value::Num(0.0));
    field3(&u, &v, &zv, "fbm", |x, y, zz| fb.eval(&oct, x, y, zz))
}

fn f_voronoi(it: &mut Interp, a: &mut Args) -> R<Value> {
    let (u, v) = uv(it, a);
    let (fx, fy) = a.pair(2, 8.0)?;
    let jitter = a.num(3, 1.0)? as f32;
    let metric = match a.str(4, "euclid")?.as_str() {
        "euclid" | "euclidean" => 0,
        "manhattan" => 1,
        "chebyshev" | "cheb" => 2,
        m => return err(format!("unknown metric '{m}' (euclid, manhattan, chebyshev)")),
    };
    let stagger = a.flag(5, false)?;
    let move_amt = a.num(6, 0.0)? as f32;
    let seed = it.noise_seed(a.v(7))?;
    let mut vp = VorParams {
        table: Vec::new(),
        fx: fx.round().max(1.0) as i64,
        fy: fy.round().max(1.0) as i64,
        jitter: jitter.clamp(0.0, 2.0),
        seed,
        stagger,
        metric,
        aspect: it.canvas.h as f32 / it.canvas.w as f32,
        move_amt,
        t: it.t as f32,
    };
    if stagger && vp.fy % 2 == 1 {
        return err("stagger=true needs an even row count (freq y) to tile");
    }
    if vp.fx * vp.fy <= 16_000_000 {
        vp.build();
    }
    let ou = Opnd::from(&u, "voronoi")?;
    let ov = Opnd::from(&v, "voronoi")?;
    let (w, h) = match (&ou, &ov) {
        (Opnd::I(i), _) | (_, Opnd::I(i)) => (i.w, i.h),
        _ => {
            let (us, vs) = (u.num()? as f32, v.num()? as f32);
            let r = vp.eval(us, vs);
            return Ok(vor_rec(vec![r.f1, r.f2, r.edge, r.id, r.id2, r.cx, r.cy, r.dx, r.dy].into_iter().map(|x| Value::Num(x as f64)).collect()));
        }
    };
    let g = |o: &Opnd, p: usize| match o {
        Opnd::S(s) => *s,
        Opnd::I(i) => i.data[p],
        Opnd::A(_) => 0.0,
    };
    let n = w * h;
    let res: Vec<Vor> = (0..n).into_par_iter().map(|p| vp.eval(g(&ou, p), g(&ov, p))).collect();
    let mk = |f: &dyn Fn(&Vor) -> f32| Value::img(Image { w, h, c: 1, data: res.iter().map(f).collect() });
    let fields = vec![
        mk(&|r| r.f1),
        mk(&|r| r.f2),
        mk(&|r| r.edge),
        mk(&|r| r.id),
        mk(&|r| r.id2),
        mk(&|r| r.cx),
        mk(&|r| r.cy),
        mk(&|r| r.dx),
        mk(&|r| r.dy),
    ];
    Ok(vor_rec(fields))
}

fn vor_rec(vals: Vec<Value>) -> Value {
    let keys = ["f1", "f2", "edge", "id", "id2", "cx", "cy", "dx", "dy"];
    Value::Rec(Rc::new(Rec { keys: keys.iter().map(|k| Rc::from(*k)).collect(), vals }))
}

// waves(u, v, n, kmin, kmax, falloff, speed, dir, spread, norm, seed)
fn f_waves(it: &mut Interp, a: &mut Args) -> R<Value> {
    let default_grid = a.v(0).is_none() && a.v(1).is_none() && it.stamp.is_empty();
    let (u, v) = uv(it, a);
    let n = a.int(2, 32)?.clamp(1, 4096) as usize;
    let kmin = a.num(3, 1.0)?;
    let kmax = a.num(4, 8.0)?.max(kmin);
    let falloff = a.num(5, 1.3)?;
    let speed = a.int(6, 2)?.max(0);
    let dir = a.v(7).map(|v| v.num()).transpose()?;
    let spread = a.num(8, 0.6)?;
    let norm = a.flag(9, true)?;
    let seed = it.noise_seed(a.v(10))?;
    let mut rng = Rng::new(seed);
    let mut waves: Vec<(f32, f32, f32, f32, f32)> = Vec::new();
    let ki = kmax.ceil() as i64;
    let mut guard = 0;
    while waves.len() < n {
        guard += 1;
        if guard > 200_000 {
            return err("waves(): could not find wave vectors; widen kmin..kmax or spread");
        }
        let kx = (rng.f64() * (2 * ki + 1) as f64).floor() as i64 - ki;
        let ky = (rng.f64() * (2 * ki + 1) as f64).floor() as i64 - ki;
        let k = ((kx * kx + ky * ky) as f64).sqrt();
        if k < kmin || k > kmax || k == 0.0 {
            continue;
        }
        let mut wsign = if rng.f64() < 0.5 { -1.0 } else { 1.0 };
        if let Some(d) = dir {
            let ang = (ky as f64).atan2(kx as f64);
            let mut da = (ang - d).rem_euclid(std::f64::consts::TAU);
            if da > std::f64::consts::PI {
                da -= std::f64::consts::TAU;
            }
            if da.abs() > spread {
                continue;
            }
            wsign = -1.0; // travel along +dir
        }
        let w = if speed == 0 { 0.0 } else { wsign * (1 + (rng.f64() * speed as f64).floor() as i64).min(speed) as f64 };
        let ph = rng.f64() * std::f64::consts::TAU;
        let amp = 1.0 / k.powf(falloff);
        waves.push((kx as f32, ky as f32, w as f32, ph as f32, amp as f32));
    }
    let scale = if norm {
        let s: f32 = waves.iter().map(|w| w.4 * w.4).sum::<f32>() * 0.5;
        1.0 / s.sqrt().max(1e-9)
    } else {
        1.0
    };
    let t = it.t as f32;
    let tau = std::f32::consts::TAU;
    if default_grid {
        // separable evaluation: cos(a + b) = cos a cos b - sin a sin b
        let (w, h) = (it.canvas.w, it.canvas.h);
        let nw = waves.len();
        let mut cx = vec![0f32; nw * w];
        let mut sx = vec![0f32; nw * w];
        let mut cy = vec![0f32; nw * h];
        let mut sy = vec![0f32; nw * h];
        for (k, (kx, ky, wt, ph, amp)) in waves.iter().enumerate() {
            for i in 0..w {
                let u = (i as f64 + 0.5) / w as f64;
                let ang = std::f64::consts::TAU * (*kx as f64 * u + *wt as f64 * t as f64) + *ph as f64;
                cx[k * w + i] = ang.cos() as f32 * amp * scale;
                sx[k * w + i] = ang.sin() as f32 * amp * scale;
            }
            for j in 0..h {
                let v = (j as f64 + 0.5) / h as f64;
                let ang = std::f64::consts::TAU * (*ky as f64 * v);
                cy[k * h + j] = ang.cos() as f32;
                sy[k * h + j] = ang.sin() as f32;
            }
        }
        let mut out = Image::new(w, h, 1);
        out.data.par_chunks_mut(w).enumerate().for_each(|(j, row)| {
            for k in 0..nw {
                let (c2, s2) = (cy[k * h + j], sy[k * h + j]);
                let (ca, sa) = (&cx[k * w..(k + 1) * w], &sx[k * w..(k + 1) * w]);
                for i in 0..w {
                    row[i] += ca[i] * c2 - sa[i] * s2;
                }
            }
        });
        return Ok(Value::img(out));
    }
    field3(&u, &v, &Value::Num(0.0), "waves", move |x, y, _| {
        let mut s = 0.0f32;
        for (kx, ky, w, ph, amp) in &waves {
            s += amp * (tau * (kx * x + ky * y + w * t) + ph).cos();
        }
        s * scale
    })
}

// tiles(u, v, cols, rows, offset, jitter, seed)
fn f_tiles(it: &mut Interp, a: &mut Args) -> R<Value> {
    let (u, v) = uv(it, a);
    let cols = a.num(2, 4.0)?.round().max(1.0);
    let rows = a.num(3, 8.0)?.round().max(1.0);
    let offset = a.num(4, 0.5)?;
    let jitter = a.num(5, 0.0)?;
    let seed = it.noise_seed(a.v(6))?;
    let aspect = it.canvas.h as f64 / it.canvas.w as f64;
    let ou = Opnd::from(&u, "tiles")?;
    let ov = Opnd::from(&v, "tiles")?;
    let (w, h) = match (&ou, &ov) {
        (Opnd::I(i), _) | (_, Opnd::I(i)) => (i.w, i.h),
        _ => return err("tiles(): u/v must be images (default x, y)"),
    };
    let g = |o: &Opnd, p: usize| match o {
        Opnd::S(s) => *s as f64,
        Opnd::I(i) => i.data[p] as f64,
        Opnd::A(_) => 0.0,
    };
    let nf = 8;
    let res: Vec<[f32; 8]> = (0..w * h)
        .into_par_iter()
        .map(|p| {
            let uu = g(&ou, p);
            let vv = g(&ov, p);
            let ry = vv * rows;
            let row = ry.floor();
            let ly = ry - row;
            let rowi = (row as i64).rem_euclid(rows as i64);
            let shift = (rowi as f64 * offset).rem_euclid(1.0) + jitter * (hash_f(rowi, 0, 9, seed) as f64 - 0.5);
            let rx = uu * cols - shift;
            let col = rx.floor();
            let lx = rx - col;
            let coli = (col as i64).rem_euclid(cols as i64);
            let ex = lx.min(1.0 - lx) / cols;
            let ey = ly.min(1.0 - ly) * aspect / rows;
            let id = hash_f(coli, rowi, 11, seed);
            let cx = ((col + 0.5 + shift) / cols).rem_euclid(1.0);
            let cy = ((row + 0.5) / rows).rem_euclid(1.0);
            [id, coli as f32, rowi as f32, lx as f32, ly as f32, ex.min(ey) as f32, cx as f32, cy as f32]
        })
        .collect();
    let keys = ["id", "col", "row", "lx", "ly", "edge", "cx", "cy"];
    let mut vals = Vec::new();
    for k in 0..nf {
        vals.push(Value::img(Image { w, h, c: 1, data: res.iter().map(|r| r[k]).collect() }));
    }
    Ok(Value::Rec(Rc::new(Rec { keys: keys.iter().map(|k| Rc::from(*k)).collect(), vals })))
}

// scales(u, v, cols, rows, radius, jitter, order, seed): overlapping discs on a staggered lattice
fn f_scales(it: &mut Interp, a: &mut Args) -> R<Value> {
    let (u, v) = uv(it, a);
    let cols = a.num(2, 12.0)?.round().max(1.0) as i64;
    let rows = a.num(3, 16.0)?.round().max(2.0) as i64;
    if rows % 2 == 1 {
        return err("scales(): rows must be even to tile (rows are staggered)");
    }
    let radius = a.num(4, 0.75)?;
    let jitter = a.num(5, 0.0)?;
    let order = a.str(6, "down")?;
    let down = match order.as_str() {
        "down" => true,
        "up" => false,
        o => return err(format!("order must be \"down\" (upper rows on top, scale edges point down) or \"up\", got \"{o}\"")),
    };
    let seed = it.noise_seed(a.v(7))?;
    let aspect = it.canvas.h as f64 / it.canvas.w as f64;
    let ou = Opnd::from(&u, "scales")?;
    let ov = Opnd::from(&v, "scales")?;
    let (w, h) = match (&ou, &ov) {
        (Opnd::I(i), _) | (_, Opnd::I(i)) => (i.w, i.h),
        _ => return err("scales(): u/v must be images (default x, y)"),
    };
    let g = |o: &Opnd, p: usize| match o {
        Opnd::S(s) => *s as f64,
        Opnd::I(i) => i.data[p] as f64,
        Opnd::A(_) => 0.0,
    };
    let rad = radius / cols as f64; // width units
    let res: Vec<[f32; 9]> = (0..w * h)
        .into_par_iter()
        .map(|p| {
            let (px, py) = (g(&ou, p), g(&ov, p));
            let j0 = (py * rows as f64).floor() as i64;
            let mut best: Option<(f64, f64, f64, f64, i64, i64)> = None; // (prio, q, dxw, dyw, i, j)
            let mut nearest: Option<(f64, f64, f64, i64, i64)> = None;
            let rr = (radius.ceil() as i64 + 1).max(2);
            for j in j0 - rr..=j0 + rr {
                let shift = if j.rem_euclid(2) == 1 { 0.5 } else { 0.0 };
                let i0 = (px * cols as f64 - shift).floor() as i64;
                for i in i0 - rr..=i0 + rr {
                    let (wi, wj) = (i.rem_euclid(cols), j.rem_euclid(rows));
                    let jx = (hash_f(wi, wj, 21, seed) as f64 - 0.5) * jitter;
                    let jy = (hash_f(wi, wj, 22, seed) as f64 - 0.5) * jitter;
                    let cx = (i as f64 + 0.5 + shift + jx) / cols as f64;
                    let cy = (j as f64 + 0.5 + jy) / rows as f64;
                    let dxw = px - cx;
                    let dyw = (py - cy) * aspect;
                    let q = (dxw * dxw + dyw * dyw).sqrt() / rad;
                    if nearest.map(|n| q < n.0).unwrap_or(true) {
                        nearest = Some((q, dxw, dyw, i, j));
                    }
                    if q < 1.0 {
                        let prio = if down { -cy } else { cy };
                        if best.map(|b| prio > b.0).unwrap_or(true) {
                            best = Some((prio, q, dxw, dyw, i, j));
                        }
                    }
                }
            }
            let (q, dxw, dyw, i, j) = match best {
                Some(b) => (b.1, b.2, b.3, b.4, b.5),
                None => nearest.unwrap(),
            };
            let (wi, wj) = (i.rem_euclid(cols), j.rem_euclid(rows));
            let shift = if j.rem_euclid(2) == 1 { 0.5 } else { 0.0 };
            [
                hash_f(wi, wj, 23, seed),
                (dxw / rad) as f32,
                (dyw / rad) as f32,
                q as f32,
                ((1.0 - q) * rad).max(0.0) as f32,
                wi as f32,
                wj as f32,
                (((i as f64 + 0.5 + shift) / cols as f64).rem_euclid(1.0)) as f32,
                (((j as f64 + 0.5) / rows as f64).rem_euclid(1.0)) as f32,
            ]
        })
        .collect();
    let keys = ["id", "lx", "ly", "d", "edge", "col", "row", "cx", "cy"];
    let mut vals = Vec::new();
    for k in 0..keys.len() {
        vals.push(Value::img(Image { w, h, c: 1, data: res.iter().map(|r| r[k]).collect() }));
    }
    Ok(Value::Rec(Rc::new(Rec { keys: keys.iter().map(|k| Rc::from(*k)).collect(), vals })))
}

fn f_white(it: &mut Interp, a: &mut Args) -> R<Value> {
    let (u, v) = uv(it, a);
    let seed = it.noise_seed(a.v(2))?;
    let (w, h) = (it.canvas.w as f32, it.canvas.h as f32);
    field3(&u, &v, &Value::Num(0.0), "white", move |x, y, _| {
        let ix = (x * w).floor() as i64;
        let iy = (y * h).floor() as i64;
        hash_f(ix.rem_euclid(w as i64), iy.rem_euclid(h as i64), 3, seed)
    })
}

pub const DEFS: &[BuiltinDef] = &[
    def!("fbm", ["u=x", "v=y", "freq=4", "octaves=5", "gain=0.5", "lac=2", "kind='perlin'", "z", "zfreq=1", "seed"], "noise",
        "tileable fractal noise, ~-1..1. freq = cycles per tile (number or [fx, fy], integers). kind: perlin|ridged|billow|turb|value. Pass z=t (zfreq integer) for looping animation. Octaves finer than ~2.5px are skipped automatically", f_fbm),
    def!("perlin", ["u=x", "v=y", "freq=4", "octaves=1", "gain=0.5", "lac=2", "kind='perlin'", "z", "zfreq=1", "seed"], "noise",
        "single-octave gradient noise (same arguments as fbm)", f_perlin),
    def!("voronoi", ["u=x", "v=y", "freq=8", "jitter=1", "metric='euclid'", "stagger=false", "move=0", "seed"], "noise",
        "tileable cellular noise. Returns a record: f1 (dist to nearest point), f2, edge (dist to cell border), id, id2 (random 0..1 per cell), cx, cy (cell point position), dx, dy (offset to it). Distances in width units. jitter=0 gives a regular grid; stagger=true (even rows) gives hexagons; move>0 makes points orbit over t", f_voronoi),
    def!("waves", ["u=x", "v=y", "n=32", "kmin=1", "kmax=8", "falloff=1.3", "speed=2", "dir", "spread=0.6", "norm=true", "seed"], "noise",
        "sum of n tileable cosine waves with integer wave numbers kmin..kmax (amplitude k^-falloff); each moves an integer number of cycles per loop (up to speed; 0 = static). dir (radians) + spread restrict to directional waves. norm=true scales to ~unit std", f_waves),
    def!("tiles", ["u=x", "v=y", "cols=4", "rows=8", "offset=0.5", "jitter=0", "seed"], "noise",
        "brick/tile grid. Returns record: id (random per tile), col, row, lx, ly (0..1 inside tile), edge (dist to tile border, width units), cx, cy (tile center). offset shifts each row (rows*offset should be an integer to tile)", f_tiles),
    def!("scales", ["u=x", "v=y", "cols=12", "rows=16", "radius=0.75", "jitter=0", "order='down'", "seed"], "noise",
        "overlapping discs on a staggered lattice (fish/reptile scales, roof shingles, feathers). radius in column spacings. order='down': upper rows lie on top (free edges point down). Returns record: id, lx, ly (-1..1 inside the scale, ly > 0 toward its free edge for 'down'), d (0 center .. 1 rim), edge (dist to rim, width units), col, row, cx, cy", f_scales),
    def!("white", ["u=x", "v=y", "seed"], "noise", "per-pixel white noise 0..1 (resolution dependent)", f_white),
];
