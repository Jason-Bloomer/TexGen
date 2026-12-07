// Painting: stamps, strokes, scatter/grid placement. All painting wraps around the
// canvas edges when the canvas is tileable (canvas wrap=true, the default).

use super::{def, Args, BuiltinDef};
use crate::error::{err, Error, R};
use crate::image::{wrapi, Image};
use crate::interp::{Interp, Rng, StampCtx};
use crate::noise::{hash3, mix64};
use crate::value::*;
use std::rc::Rc;

#[derive(Clone, Copy)]
pub enum Mode {
    Add,
    Sub,
    Mul,
    Max,
    Min,
    Set,
    Screen,
    Diff,
}

pub fn parse_mode(s: &str) -> R<Mode> {
    Ok(match s {
        "add" => Mode::Add,
        "sub" | "subtract" => Mode::Sub,
        "mul" | "multiply" => Mode::Mul,
        "max" | "lighten" => Mode::Max,
        "min" | "darken" => Mode::Min,
        "set" | "over" | "replace" => Mode::Set,
        "screen" => Mode::Screen,
        "diff" | "difference" => Mode::Diff,
        _ => return err(format!("unknown blend mode '{s}' (add, sub, mul, max, min, set, screen, diff)")),
    })
}

#[inline]
fn blend(m: Mode, d: f32, s: f32) -> f32 {
    match m {
        Mode::Add => d + s,
        Mode::Sub => d - s,
        Mode::Mul => d * s,
        Mode::Max => d.max(s),
        Mode::Min => d.min(s),
        Mode::Set => s,
        Mode::Screen => 1.0 - (1.0 - d) * (1.0 - s),
        Mode::Diff => (d - s).abs(),
    }
}

/// Source of composited values: scalar/color or an image of the window size.
enum Src<'a> {
    S(Vec<f32>),
    I(&'a Image),
}
impl Src<'_> {
    #[inline]
    fn get(&self, p: usize, k: usize) -> f32 {
        match self {
            Src::S(v) => v[k.min(v.len() - 1)],
            Src::I(i) => i.data[p * i.c + k.min(i.c - 1)],
        }
    }
}

fn src_of<'a>(v: &'a Value, ww: usize, wh: usize, lc: usize) -> R<Src<'a>> {
    match v {
        Value::Num(n) => Ok(Src::S(vec![*n as f32])),
        Value::Bool(b) => Ok(Src::S(vec![*b as i32 as f32])),
        Value::Arr(a) => {
            if a.len() != lc && a.len() != 1 {
                return err(format!("color has {} channels but the layer has {lc}", a.len()));
            }
            Ok(Src::S(a.iter().map(|&x| x as f32).collect()))
        }
        Value::Img(i) => {
            if i.w != ww || i.h != wh {
                return err(format!("image is {}x{} but the paint area is {}x{}", i.w, i.h, ww, wh)
                    .to_string())
                    .map_err(|e: Error| e.hint("inside stamp(), build values from dx, dy, d, x, y or get(layer)"));
            }
            if i.c != lc && i.c != 1 {
                return err(format!("image has {} channels but the layer has {lc}", i.c));
            }
            Ok(Src::I(i))
        }
        v => err(format!("can't paint {}", v.describe())),
    }
}

/// Composite `val` into layer at window (x0, y0, ww, wh) with optional alpha (scalar or window image).
pub fn composite(it: &mut Interp, layer: &str, x0: isize, y0: isize, ww: usize, wh: usize, val: &Value, mode: Mode, alpha: &Value) -> R<()> {
    let wrap = it.canvas.wrap;
    let lay = it.layers.get_mut(layer).ok_or_else(|| Error::new(format!("'{layer}' is not a layer")))?;
    let img = Rc::make_mut(lay);
    let (w, h, c) = (img.w, img.h, img.c);
    let src = src_of(val, ww, wh, c)?;
    let al = src_of(alpha, ww, wh, 1).map_err(|e| Error::new(format!("alpha: {}", e.msg)))?;
    let simple_alpha = matches!(&al, Src::S(v) if v[0] == 1.0);
    for j in 0..wh {
        let yy = y0 + j as isize;
        let ly = if wrap {
            wrapi(yy, h)
        } else {
            if yy < 0 || yy >= h as isize {
                continue;
            }
            yy as usize
        };
        for i in 0..ww {
            let xx = x0 + i as isize;
            let lx = if wrap {
                wrapi(xx, w)
            } else {
                if xx < 0 || xx >= w as isize {
                    continue;
                }
                xx as usize
            };
            let p = j * ww + i;
            let o = (ly * w + lx) * c;
            if simple_alpha {
                for k in 0..c {
                    img.data[o + k] = blend(mode, img.data[o + k], src.get(p, k));
                }
            } else {
                let a = al.get(p, 0);
                if a == 0.0 {
                    continue;
                }
                for k in 0..c {
                    let d = img.data[o + k];
                    img.data[o + k] = d + (blend(mode, d, src.get(p, k)) - d) * a;
                }
            }
        }
    }
    Ok(())
}

fn extract(it: &Interp, layer: &str, x0: isize, y0: isize, ww: usize, wh: usize) -> R<Image> {
    let wrap = it.canvas.wrap;
    let img: &Image = it.layers.get(layer).ok_or_else(|| Error::new(format!("'{layer}' is not a layer")))?;
    let (w, h, c) = (img.w, img.h, img.c);
    Ok(Image::from_fn_c(ww, wh, c, |i, j, out| {
        let (xx, yy) = (x0 + i as isize, y0 + j as isize);
        let (lx, ly) = if wrap { (wrapi(xx, w), wrapi(yy, h)) } else { (xx.clamp(0, w as isize - 1) as usize, yy.clamp(0, h as isize - 1) as usize) };
        for k in 0..c {
            out[k] = img.at(lx, ly, k);
        }
    }))
}

/// Compute the pixel window for a center + half size (width units).
fn window(it: &Interp, cx: f64, cy: f64, hx: f64, hy: f64) -> Option<(isize, isize, usize, usize)> {
    let (w, h) = (it.canvas.w as f64, it.canvas.h as f64);
    let (cxp, cyp) = (cx * w, cy * h);
    let (hxp, hyp) = (hx.abs() * w, hy.abs() * w);
    let mut x0 = (cxp - hxp).floor() as isize;
    let mut x1 = (cxp + hxp).ceil() as isize + 1;
    let mut y0 = (cyp - hyp).floor() as isize;
    let mut y1 = (cyp + hyp).ceil() as isize + 1;
    if it.canvas.wrap {
        if x1 - x0 > w as isize {
            x0 = 0;
            x1 = w as isize;
        }
        if y1 - y0 > h as isize {
            y0 = 0;
            y1 = h as isize;
        }
    } else {
        x0 = x0.max(0);
        y0 = y0.max(0);
        x1 = x1.min(w as isize);
        y1 = y1.min(h as isize);
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0, y0, (x1 - x0) as usize, (y1 - y0) as usize))
}

// stamp(x, y, size, @layer, mode, alpha) { body }
fn f_stamp(it: &mut Interp, a: &mut Args) -> R<Value> {
    let cx = a.num_req(0)?;
    let cy = a.num_req(1)?;
    let (hx, hy) = match a.req(2)? {
        Value::Num(n) => (*n, *n),
        Value::Arr(v) if v.len() == 2 => (v[0], v[1]),
        v => return err(format!("size must be a number or [half_w, half_h], got {}", v.describe())),
    };
    let layer = a.layer(3);
    let mode = parse_mode(&a.str(4, "add")?)?;
    let alpha = a.v(5).cloned().unwrap_or(Value::Num(1.0));
    let block = a.block.clone().unwrap();
    let Some((x0, y0, ww, wh)) = window(it, cx, cy, hx, hy) else { return Ok(Value::None) };
    let (w, h) = (it.canvas.w as f64, it.canvas.h as f64);
    let (cxp, cyp) = (cx * w, cy * h);
    let wrap = it.canvas.wrap;
    let n = ww * wh;
    let mut dx = Image::new(ww, wh, 1);
    let mut dy = Image::new(ww, wh, 1);
    let mut xs = Image::new(ww, wh, 1);
    let mut ys = Image::new(ww, wh, 1);
    for j in 0..wh {
        for i in 0..ww {
            let p = j * ww + i;
            let px = (x0 + i as isize) as f64 + 0.5;
            let py = (y0 + j as isize) as f64 + 0.5;
            dx.data[p] = ((px - cxp) / w) as f32;
            dy.data[p] = ((py - cyp) / w) as f32;
            let (mut u, mut v) = (px / w, py / h);
            if wrap {
                u = u.rem_euclid(1.0);
                v = v.rem_euclid(1.0);
            }
            xs.data[p] = u as f32;
            ys.data[p] = v as f32;
        }
    }
    let mut d = Image::new(ww, wh, 1);
    let mut wx = Image::new(ww, wh, 1);
    let mut wy = Image::new(ww, wh, 1);
    let (ihx, ihy) = (1.0 / hx.abs().max(1e-9) as f32, 1.0 / hy.abs().max(1e-9) as f32);
    for p in 0..n {
        d.data[p] = dx.data[p].hypot(dy.data[p]);
        wx.data[p] = dx.data[p] * ihx;
        wy.data[p] = dy.data[p] * ihy;
    }
    it.stamp.push(StampCtx { x0, y0, ww, wh, xs: Rc::new(xs), ys: Rc::new(ys) });
    let r = it.run_block(
        &block,
        vec![("dx", Value::img(dx)), ("dy", Value::img(dy)), ("d", Value::img(d)), ("wx", Value::img(wx)), ("wy", Value::img(wy))],
    );
    it.stamp.pop();
    let (val, _) = r?;
    if let Some(l) = layer {
        if !matches!(val, Value::None) {
            composite(it, &l, x0, y0, ww, wh, &val, mode, &alpha)?;
        }
    }
    Ok(Value::None)
}

// put(@layer, value, mode, alpha)
fn f_put(it: &mut Interp, a: &mut Args) -> R<Value> {
    let l = a.layer(0).ok_or_else(|| Error::new("missing layer"))?;
    let v = a.req(1)?.clone();
    let mode = parse_mode(&a.str(2, "add")?)?;
    let alpha = a.v(3).cloned().unwrap_or(Value::Num(1.0));
    let (x0, y0, ww, wh) = match it.stamp.last() {
        Some(s) => (s.x0, s.y0, s.ww, s.wh),
        None => (0, 0, it.canvas.w, it.canvas.h),
    };
    composite(it, &l, x0, y0, ww, wh, &v, mode, &alpha)?;
    Ok(Value::None)
}

fn f_get(it: &mut Interp, a: &mut Args) -> R<Value> {
    let l = a.layer(0).ok_or_else(|| Error::new("missing layer"))?;
    match it.stamp.last() {
        Some(s) => {
            let (x0, y0, ww, wh) = (s.x0, s.y0, s.ww, s.wh);
            Ok(Value::img(extract(it, &l, x0, y0, ww, wh)?))
        }
        None => Ok(Value::Img(it.layers[&l].clone())),
    }
}

fn points(v: &Value) -> R<Vec<(f64, f64)>> {
    let items = v.to_list()?;
    let mut out = Vec::with_capacity(items.len());
    for p in items {
        let a = p.to_arr()?;
        if a.len() != 2 {
            return err("points must be [x, y] pairs");
        }
        out.push((a[0], a[1]));
    }
    if out.is_empty() {
        return err("need at least one point");
    }
    Ok(out)
}

fn widths(a: &Args, wi: usize, wei: usize, n: usize) -> R<Vec<f64>> {
    match a.req(wi)? {
        Value::Arr(v) if v.len() == n => Ok((**v).clone()),
        Value::Num(w0) => {
            let w1 = a.num(wei, *w0)?;
            Ok((0..n).map(|i| if n == 1 { *w0 } else { w0 + (w1 - w0) * i as f64 / (n - 1) as f64 }).collect())
        }
        v => err(format!("width must be a number or one width per point, got {}", v.describe())),
    }
}

/// Rasterize a tapered polyline into a coverage window. Points in pixel coords, radii in px.
fn coverage(pts: &[(f64, f64)], rad: &[f64], soft: f64) -> (isize, isize, usize, usize, Vec<f32>) {
    let rmax = rad.iter().cloned().fold(0.0, f64::max) + soft + 1.0;
    let (mut minx, mut miny, mut maxx, mut maxy) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in pts {
        minx = minx.min(p.0);
        miny = miny.min(p.1);
        maxx = maxx.max(p.0);
        maxy = maxy.max(p.1);
    }
    let x0 = (minx - rmax).floor() as isize;
    let y0 = (miny - rmax).floor() as isize;
    let x1 = (maxx + rmax).ceil() as isize + 1;
    let y1 = (maxy + rmax).ceil() as isize + 1;
    let (ww, wh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut cov = vec![0f32; ww * wh];
    let segs: Vec<usize> = if pts.len() == 1 { vec![0] } else { (0..pts.len() - 1).collect() };
    for s in segs {
        let (a, b) = (pts[s], pts[(s + 1).min(pts.len() - 1)]);
        let (ra, rb) = (rad[s], rad[(s + 1).min(pts.len() - 1)]);
        let r = ra.max(rb) + soft + 1.0;
        let sx0 = ((a.0.min(b.0) - r).floor() as isize - x0).max(0) as usize;
        let sy0 = ((a.1.min(b.1) - r).floor() as isize - y0).max(0) as usize;
        let sx1 = (((a.0.max(b.0) + r).ceil() as isize - x0) as usize).min(ww);
        let sy1 = (((a.1.max(b.1) + r).ceil() as isize - y0) as usize).min(wh);
        let (bax, bay) = (b.0 - a.0, b.1 - a.1);
        let l2 = bax * bax + bay * bay;
        for j in sy0..sy1 {
            for i in sx0..sx1 {
                let px = (x0 + i as isize) as f64 + 0.5;
                let py = (y0 + j as isize) as f64 + 0.5;
                let (pax, pay) = (px - a.0, py - a.1);
                let hh = if l2 > 0.0 { ((pax * bax + pay * bay) / l2).clamp(0.0, 1.0) } else { 0.0 };
                let (ddx, ddy) = (pax - bax * hh, pay - bay * hh);
                let dist = (ddx * ddx + ddy * ddy).sqrt();
                let rr = ra + (rb - ra) * hh;
                let c = if soft > 0.0 { ((rr - dist) / soft + 0.5).clamp(0.0, 1.0) } else { (dist <= rr) as i32 as f64 };
                let o = j * ww + i;
                if c as f32 > cov[o] {
                    cov[o] = c as f32;
                }
            }
        }
    }
    (x0, y0, ww, wh, cov)
}

// stroke(@layer, pts, width, width_end, value, mode, soft)
fn f_stroke(it: &mut Interp, a: &mut Args) -> R<Value> {
    let l = a.layer(0).ok_or_else(|| Error::new("missing layer"))?;
    let pts = points(a.req(1)?)?;
    let ws = widths(a, 2, 3, pts.len())?;
    let value = a.v(4).cloned().unwrap_or(Value::Num(1.0));
    let mode = parse_mode(&a.str(5, "max")?)?;
    let soft = a.num(6, it.px())? * it.canvas.w as f64;
    let (w, h) = (it.canvas.w as f64, it.canvas.h as f64);
    let pp: Vec<(f64, f64)> = pts.iter().map(|p| (p.0 * w, p.1 * h)).collect();
    let rad: Vec<f64> = ws.iter().map(|x| x * w * 0.5).collect();
    let (x0, y0, ww, wh, cov) = coverage(&pp, &rad, soft);
    let alpha = Value::img(Image { w: ww, h: wh, c: 1, data: cov });
    composite(it, &l, x0, y0, ww, wh, &value, mode, &alpha)?;
    Ok(Value::None)
}

fn f_dot(it: &mut Interp, a: &mut Args) -> R<Value> {
    let l = a.layer(0).ok_or_else(|| Error::new("missing layer"))?;
    let (cx, cy, r) = (a.num_req(1)?, a.num_req(2)?, a.num_req(3)?);
    let value = a.v(4).cloned().unwrap_or(Value::Num(1.0));
    let mode = parse_mode(&a.str(5, "max")?)?;
    let soft = a.num(6, it.px())? * it.canvas.w as f64;
    let (w, h) = (it.canvas.w as f64, it.canvas.h as f64);
    let (x0, y0, ww, wh, cov) = coverage(&[(cx * w, cy * h)], &[r * w], soft);
    let alpha = Value::img(Image { w: ww, h: wh, c: 1, data: cov });
    composite(it, &l, x0, y0, ww, wh, &value, mode, &alpha)?;
    Ok(Value::None)
}

// hits(@layer, pts, width, width_end, pad, skip, thresh)
fn f_hits(it: &mut Interp, a: &mut Args) -> R<Value> {
    let l = a.layer(0).ok_or_else(|| Error::new("missing layer"))?;
    let pts = points(a.req(1)?)?;
    let ws = widths(a, 2, 3, pts.len())?;
    let pad = a.num(4, 0.0)?;
    let skip = a.num(5, 0.0)?;
    let thr = a.num(6, 0.5)? as f32;
    let wrap = it.canvas.wrap;
    let img = it.layers.get(&l).unwrap().clone();
    let (w, h) = (img.w, img.h);
    let (wf, hf) = (w as f64, h as f64);
    let mut along = 0.0f64;
    for s in 0..pts.len().max(2) - 1 {
        let (p, q) = (pts[s], pts[(s + 1).min(pts.len() - 1)]);
        let (pa, pb) = ((p.0 * wf, p.1 * hf), (q.0 * wf, q.1 * hf));
        let seglen = ((pb.0 - pa.0).powi(2) + (pb.1 - pa.1).powi(2)).sqrt();
        let steps = (seglen.ceil() as usize).max(1);
        for k in 0..=steps {
            let f = k as f64 / steps as f64;
            let dist_along = along + seglen * f;
            if dist_along < skip * wf {
                continue;
            }
            let cx = pa.0 + (pb.0 - pa.0) * f;
            let cy = pa.1 + (pb.1 - pa.1) * f;
            let wi = ws[s] + (ws[(s + 1).min(ws.len() - 1)] - ws[s]) * f;
            let r = wi * wf * 0.5 + pad * wf;
            let ri = r.ceil() as isize;
            for j in -ri..=ri {
                for i in -ri..=ri {
                    if (i * i + j * j) as f64 > r * r {
                        continue;
                    }
                    let (xx, yy) = (cx.floor() as isize + i, cy.floor() as isize + j);
                    let (lx, ly) = if wrap {
                        (wrapi(xx, w), wrapi(yy, h))
                    } else {
                        if xx < 0 || yy < 0 || xx >= w as isize || yy >= h as isize {
                            continue;
                        }
                        (xx as usize, yy as usize)
                    };
                    if img.data[(ly * w + lx) * img.c] > thr {
                        return Ok(Value::Bool(true));
                    }
                }
            }
        }
        along += seglen;
    }
    Ok(Value::Bool(false))
}

fn f_bezier(_: &mut Interp, a: &mut Args) -> R<Value> {
    let p: Vec<Vec<f64>> = (0..4).map(|i| a.req(i).and_then(|v| v.to_arr())).collect::<R<_>>()?;
    if p.iter().any(|x| x.len() != 2) {
        return err("bezier points must be [x, y]");
    }
    let n = a.int(4, 24)?.clamp(1, 10000) as usize;
    let mut out = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f64 / n as f64;
        let u = 1.0 - t;
        let b = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        let x = b[0] * p[0][0] + b[1] * p[1][0] + b[2] * p[2][0] + b[3] * p[3][0];
        let y = b[0] * p[0][1] + b[1] * p[1][1] + b[2] * p[2][1] + b[3] * p[3][1];
        out.push(Value::arr(vec![x, y]));
    }
    Ok(Value::List(Rc::new(out)))
}

fn wrapped_delta(d: f64, wrap: bool) -> f64 {
    if wrap {
        d - d.round()
    } else {
        d
    }
}

fn f_dist(it: &mut Interp, a: &mut Args) -> R<Value> {
    let p = a.req(0)?.to_arr()?;
    let q = a.req(1)?.to_arr()?;
    if p.len() != 2 || q.len() != 2 {
        return err("dist() takes two [x, y] points");
    }
    let wrap = it.canvas.wrap;
    let aspect = it.canvas.h as f64 / it.canvas.w as f64;
    let dx = wrapped_delta(q[0] - p[0], wrap);
    let dy = wrapped_delta(q[1] - p[1], wrap) * aspect;
    Ok(Value::Num((dx * dx + dy * dy).sqrt()))
}

fn rec_from_vars(vars: std::collections::HashMap<Rc<str>, Value>) -> Rec {
    let mut keys: Vec<Rc<str>> = vars.keys().filter(|k| !k.starts_with('_')).cloned().collect();
    keys.sort();
    let vals = keys.iter().map(|k| vars[k].clone()).collect();
    Rec { keys, vals }
}

// scatter(n, tries, collide) { body }
fn f_scatter(it: &mut Interp, a: &mut Args) -> R<Value> {
    let n = a.int(0, 0)?;
    if !(0..=200_000).contains(&n) {
        return err("scatter count must be 0..200000");
    }
    let tries = a.int(1, 30)?.clamp(1, 10_000) as u64;
    let collide = a.func(2)?;
    let block = a.block.clone().unwrap();
    let wrap = it.canvas.wrap;
    let aspect = it.canvas.h as f64 / it.canvas.w as f64;
    let base = it.rng.next_u64();
    let saved = std::mem::replace(&mut it.rng, Rng::new(0));
    let mut out: Vec<Value> = Vec::new();
    let mut placed: Vec<(f64, f64, f64, usize)> = Vec::new(); // x, y, r, index into out
    let span = a.span;
    let res: R<()> = (|| {
        for i in 0..n as u64 {
            for tr in 0..tries {
                it.tick()?;
                it.rng = Rng::new(hash3(i as i64, tr as i64, 77, base));
                let x = it.rng.f64();
                let y = it.rng.f64();
                let (_, vars) = it.run_block(&block, vec![("x", Value::Num(x)), ("y", Value::Num(y)), ("i", Value::Num(i as f64))])?;
                let mut rec = rec_from_vars(vars);
                if let Some(rj) = rec.get("reject") {
                    if rj.truthy()? {
                        continue;
                    }
                }
                let mut rx = rec.get("x").map(|v| v.num()).transpose()?.unwrap_or(x);
                let mut ry = rec.get("y").map(|v| v.num()).transpose()?.unwrap_or(y);
                if wrap {
                    rx = rx.rem_euclid(1.0);
                    ry = ry.rem_euclid(1.0);
                }
                rec.set("x", Value::Num(rx));
                rec.set("y", Value::Num(ry));
                rec.set("i", Value::Num(out.len() as f64));
                let r = rec.get("r").map(|v| v.num()).transpose()?;
                let mut ok = true;
                if let Some(r) = r {
                    for &(px, py, pr, idx) in &placed {
                        let dx = wrapped_delta(rx - px, wrap);
                        let dy = wrapped_delta(ry - py, wrap) * aspect;
                        let lim = r + pr;
                        if dx * dx + dy * dy < lim * lim {
                            let conflict = match &collide {
                                None => true,
                                Some(f) => {
                                    let other = out[idx].clone();
                                    let me = Value::Rec(Rc::new(rec.clone()));
                                    it.call_value(f, vec![me, other], span)?.truthy()?
                                }
                            };
                            if conflict {
                                ok = false;
                                break;
                            }
                        }
                    }
                }
                if ok {
                    if let Some(r) = r {
                        placed.push((rx, ry, r, out.len()));
                    }
                    out.push(Value::Rec(Rc::new(rec)));
                    break;
                }
            }
        }
        Ok(())
    })();
    it.rng = saved;
    res?;
    Ok(Value::List(Rc::new(out)))
}

// grid(cols, rows, jitter, stagger) { body }?
fn f_grid(it: &mut Interp, a: &mut Args) -> R<Value> {
    let cols = a.int(0, 4)?.max(1);
    let rows = a.int(1, cols)?.max(1);
    if cols * rows > 1_000_000 {
        return err("grid too large");
    }
    let jitter = a.num(2, 0.0)?;
    let stagger = a.num(3, 0.0)?;
    let block = a.block.clone();
    let base = it.rng.next_u64();
    let saved = std::mem::replace(&mut it.rng, Rng::new(0));
    let mut out = Vec::new();
    let res: R<()> = (|| {
        for row in 0..rows {
            for col in 0..cols {
                it.tick()?;
                it.rng = Rng::new(mix64(base ^ hash3(col, row, 5, base)));
                let sh = (row as f64 * stagger).rem_euclid(1.0);
                let mut x = (col as f64 + 0.5 + sh) / cols as f64;
                let mut y = (row as f64 + 0.5) / rows as f64;
                x += (it.rng.f64() - 0.5) * jitter / cols as f64;
                y += (it.rng.f64() - 0.5) * jitter / rows as f64;
                let mut rec = match &block {
                    Some(b) => {
                        let (_, vars) = it.run_block(
                            b,
                            vec![("x", Value::Num(x)), ("y", Value::Num(y)), ("col", Value::Num(col as f64)), ("row", Value::Num(row as f64)), ("i", Value::Num(out.len() as f64))],
                        )?;
                        rec_from_vars(vars)
                    }
                    None => Rec::default(),
                };
                if let Some(rj) = rec.get("reject") {
                    if rj.truthy()? {
                        continue;
                    }
                }
                if rec.get("x").is_none() {
                    rec.set("x", Value::Num(x));
                }
                if rec.get("y").is_none() {
                    rec.set("y", Value::Num(y));
                }
                rec.set("col", Value::Num(col as f64));
                rec.set("row", Value::Num(row as f64));
                rec.set("i", Value::Num(out.len() as f64));
                out.push(Value::Rec(Rc::new(rec)));
            }
        }
        Ok(())
    })();
    it.rng = saved;
    res?;
    Ok(Value::List(Rc::new(out)))
}

pub const DEFS: &[BuiltinDef] = &[
    def!("stamp", ["x", "y", "size", "@layer", "mode='add'", "alpha=1"], "paint",
        "evaluate the block on a small window around (x, y) (tile coords). size = half-width in width units, or [hx, hy]. Inside the block: dx, dy (offset from center, width units), d (distance), wx, wy (-1..1 across the window), x, y (tile coords) and get()/put(). The block's last value is blended into layer (if given) with mode", f_stamp, block = 2),
    def!("put", ["@layer", "value", "mode='add'", "alpha=1"], "paint",
        "blend value into layer (inside stamp: into the stamp window; outside: whole layer). mode: add sub mul max min set screen diff. alpha (number or image) fades the result", f_put),
    def!("get", ["@layer"], "paint", "read a layer (inside stamp: just the stamp window)", f_get),
    def!("stroke", ["@layer", "pts", "width", "width_end", "value=1", "mode='max'", "soft=1px"], "paint",
        "draw an antialiased tapered polyline through pts ([[x,y], ...] tile coords). width = full width (width units), tapering to width_end; or one width per point", f_stroke),
    def!("dot", ["@layer", "x", "y", "r", "value=1", "mode='max'", "soft=1px"], "paint", "antialiased filled circle of radius r", f_dot),
    def!("hits", ["@layer", "pts", "width", "width_end", "pad=0", "skip=0", "thresh=0.5"], "paint",
        "true if a stroke along pts (radius width/2 + pad) would touch pixels > thresh in layer; ignores the first `skip` length of the path", f_hits),
    def!("bezier", ["p0", "p1", "p2", "p3", "n=24"], "paint", "n+1 points along a cubic bezier curve", f_bezier),
    def!("dist", ["p", "q"], "paint", "distance between [x,y] points in width units (wraps on tileable canvases)", f_dist),
    def!("scatter", ["n", "tries=30", "collide"], "paint",
        "place up to n items. The block runs per attempt with random x, y preset (and i); every variable it sets becomes a field of the item record. Set r for a collision radius (no overlap with other items that have r); collide=|a, b| bool refines when two overlapping items really conflict; set reject=true to retry. Returns a list of records", f_scatter, block = 2),
    def!("grid", ["cols", "rows=cols", "jitter=0", "stagger=0"], "paint",
        "regular placement: records with x, y (cell centers, + random jitter in cells), col, row, i. stagger shifts each row by that fraction of a cell. Optional block adds fields (like scatter; reject=true skips)", f_grid, block = 1),
];
