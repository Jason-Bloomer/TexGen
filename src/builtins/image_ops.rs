use super::{def, to_field, Args, BuiltinDef};
use crate::error::{err, R};
use crate::image::{bilinear, blur, edt, wrapi, Image, PAR_MIN};
use crate::interp::Interp;
use crate::value::*;
use rayon::prelude::*;
use std::rc::Rc;

fn wrap_mode(it: &Interp) -> bool {
    it.canvas.wrap && it.stamp.is_empty()
}

fn f_blur(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let r = a.num_req(1)?;
    let sigma = (r * it.canvas.w as f64) as f32;
    Ok(Value::img(blur(&im, sigma, wrap_mode(it))))
}

fn f_sample(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let u = a.req(1)?.clone();
    let v = a.req(2)?.clone();
    let wrap = it.canvas.wrap;
    sample_impl(&im, &u, &v, wrap)
}

pub fn sample_impl(im: &Image, u: &Value, v: &Value, wrap: bool) -> R<Value> {
    let (w, h, c) = (im.w as f32, im.h as f32, im.c);
    match (u, v) {
        (Value::Num(uu), Value::Num(vv)) => {
            let vals: Vec<f64> = (0..c).map(|k| bilinear(im, *uu as f32 * w, *vv as f32 * h, k, wrap) as f64).collect();
            Ok(if c == 1 { Value::Num(vals[0]) } else { Value::arr(vals) })
        }
        _ => {
            let ou = Opnd::from(u, "sample")?;
            let ov = Opnd::from(v, "sample")?;
            let (ow, oh) = match (&ou, &ov) {
                (Opnd::I(i), _) | (_, Opnd::I(i)) => (i.w, i.h),
                _ => unreachable!(),
            };
            let g = |o: &Opnd, p: usize| match o {
                Opnd::S(s) => *s,
                Opnd::I(i) => i.data[p * i.c],
                Opnd::A(a) => a[0] as f32,
            };
            Ok(Value::img(Image::from_fn_c(ow, oh, c, |x, y, out| {
                let p = y * ow + x;
                let (uu, vv) = (g(&ou, p) * w, g(&ov, p) * h);
                for k in 0..c {
                    out[k] = bilinear(im, uu, vv, k, wrap);
                }
            })))
        }
    }
}

fn f_warp(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let du = a.req(1)?.clone();
    let dv = a.req(2)?.clone();
    let (cx, cy) = it.coords();
    let u = map2(&Value::Img(cx), &du, "warp", |p, q| p + q, |p, q| p + q)?;
    let v = map2(&Value::Img(cy), &dv, "warp", |p, q| p + q, |p, q| p + q)?;
    sample_impl(&im, &u, &v, it.canvas.wrap)
}

fn f_roll(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let im: &Image = &im;
    let dx = a.int(1, 0)? as isize;
    let dy = a.int(2, 0)? as isize;
    let wrap = wrap_mode(it);
    let (w, h, c) = (im.w, im.h, im.c);
    Ok(Value::img(Image::from_fn_c(w, h, c, |x, y, out| {
        let sx = x as isize - dx;
        let sy = y as isize - dy;
        let (sx, sy) = if wrap { (wrapi(sx, w), wrapi(sy, h)) } else { (sx.clamp(0, w as isize - 1) as usize, sy.clamp(0, h as isize - 1) as usize) };
        for k in 0..c {
            out[k] = im.at(sx, sy, k);
        }
    })))
}

fn diff(im: &Image, horiz: bool, wrap: bool, central: bool) -> Image {
    let (w, h, c) = (im.w, im.h, im.c);
    Image::from_fn_c(w, h, c, |x, y, out| {
        let idx = |xx: isize, yy: isize| -> (usize, usize) {
            if wrap {
                (wrapi(xx, w), wrapi(yy, h))
            } else {
                (xx.clamp(0, w as isize - 1) as usize, yy.clamp(0, h as isize - 1) as usize)
            }
        };
        let (x, y) = (x as isize, y as isize);
        let (a, b) = if horiz {
            if central { (idx(x + 1, y), idx(x - 1, y)) } else { (idx(x + 1, y), idx(x, y)) }
        } else if central {
            (idx(x, y + 1), idx(x, y - 1))
        } else {
            (idx(x, y + 1), idx(x, y))
        };
        for k in 0..c {
            let d = im.at(a.0, a.1, k) - im.at(b.0, b.1, k);
            out[k] = if central { d * 0.5 } else { d };
        }
    })
}

fn f_ddx(it: &mut Interp, a: &mut Args) -> R<Value> {
    Ok(Value::img(diff(&*a.img(0)?, true, wrap_mode(it), false)))
}
fn f_ddy(it: &mut Interp, a: &mut Args) -> R<Value> {
    Ok(Value::img(diff(&*a.img(0)?, false, wrap_mode(it), false)))
}
fn f_slope(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let wrap = wrap_mode(it);
    let gx = diff(&im, true, wrap, true);
    let gy = diff(&im, false, wrap, true);
    let s = it.canvas.w as f32;
    let mut out = gx;
    out.data.iter_mut().zip(gy.data.iter()).for_each(|(p, q)| *p = (*p * *p + *q * *q).sqrt() * s);
    Ok(Value::img(out))
}

pub fn normal_map(h: &Image, strength: f32, gl: bool, wrap: bool, w_canvas: usize) -> Image {
    let gx = diff(h, true, wrap, true);
    let gy = diff(h, false, wrap, true);
    let s = strength * 0.02 * w_canvas as f32;
    Image::from_fn_c(h.w, h.h, 3, |x, y, out| {
        let p = y * h.w + x;
        let nx = -gx.data[p * h.c] * s;
        let mut ny = -gy.data[p * h.c] * s;
        if gl {
            ny = -ny;
        }
        let l = (nx * nx + ny * ny + 1.0).sqrt();
        out[0] = nx / l * 0.5 + 0.5;
        out[1] = ny / l * 0.5 + 0.5;
        out[2] = 1.0 / l * 0.5 + 0.5;
    })
}

fn f_normalmap(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let s = a.num(1, 1.0)? as f32;
    let conv = a.str(2, "dx")?;
    let gl = match conv.as_str() {
        "dx" | "directx" => false,
        "gl" | "opengl" => true,
        _ => return err("convention must be \"dx\" (Unreal, green down) or \"gl\" (Unity/Blender, green up)"),
    };
    Ok(Value::img(normal_map(&im, s, gl, wrap_mode(it), it.canvas.w)))
}

fn f_shade(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let im: &Image = &im;
    let s = a.num(1, 1.0)? as f32;
    let az = a.num(2, 135f64.to_radians())? as f32;
    let el = a.num(3, 45f64.to_radians())? as f32;
    let n = normal_map(&im, s, false, wrap_mode(it), it.canvas.w);
    // light direction in image space (x right, y down, z up)
    let (lx, ly, lz) = (el.cos() * az.cos(), -el.cos() * az.sin(), el.sin());
    Ok(Value::img(Image::from_fn(im.w, im.h, |x, y| {
        let p = (y * im.w + x) * 3;
        let nx = n.data[p] * 2.0 - 1.0;
        let ny = -(n.data[p + 1] * 2.0 - 1.0);
        let nz = n.data[p + 2] * 2.0 - 1.0;
        (nx * lx + ny * ly + nz * lz).max(0.0)
    })))
}

fn f_curvature(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let r = a.num(1, 3.0 / it.canvas.w as f64)?;
    let b = blur(&im, (r * it.canvas.w as f64) as f32, wrap_mode(it));
    let mut out = b;
    out.data.iter_mut().zip(im.data.iter()).for_each(|(p, q)| *p -= *q);
    Ok(Value::img(out))
}

fn f_normalize(_: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let qlo = a.num(1, 0.0)?;
    let qhi = a.num(2, 1.0)?;
    let (lo, hi) = if qlo <= 0.0 && qhi >= 1.0 { im.min_max() } else { (im.quantile(qlo), im.quantile(qhi)) };
    let d = (hi - lo).max(1e-9);
    Ok(Value::img(im.map(|v| ((v - lo) / d).clamp(0.0, 1.0))))
}

fn f_levels(_: &mut Interp, a: &mut Args) -> R<Value> {
    let lo = a.num(1, 0.0)? as f32;
    let hi = a.num(2, 1.0)? as f32;
    let g = a.num(3, 1.0)? as f32;
    let d = (hi - lo).max(1e-9);
    map1f(a.req(0)?, "levels", move |v| ((v - lo) / d).clamp(0.0, 1.0).powf(1.0 / g), move |v| ((v - lo as f64) / d as f64).clamp(0.0, 1.0).powf(1.0 / g as f64))
}

fn f_contrast(_: &mut Interp, a: &mut Args) -> R<Value> {
    let amt = a.num_req(1)? as f32;
    let piv = a.num(2, 0.5)? as f32;
    map1f(a.req(0)?, "contrast", move |v| (v - piv) * amt + piv, move |v| (v - piv as f64) * amt as f64 + piv as f64)
}

fn f_posterize(_: &mut Interp, a: &mut Args) -> R<Value> {
    let n = a.num_req(1)?.max(1.0) as f32;
    map1f(a.req(0)?, "posterize", move |v| (v * n).floor().min(n - 1.0) / (n - 1.0).max(1.0), move |v| (v * n as f64).floor().min(n as f64 - 1.0) / (n as f64 - 1.0).max(1.0))
}

fn f_distance(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let thr = a.num(1, 0.5)? as f32;
    let seeds: Vec<bool> = (0..im.w * im.h).map(|p| im.data[p * im.c] > thr).collect();
    let d = edt(&seeds, im.w, im.h, wrap_mode(it));
    let s = 1.0 / it.canvas.w as f32;
    Ok(Value::img(Image { w: im.w, h: im.h, c: 1, data: d.into_iter().map(|v| (v * s).min(10.0)).collect() }))
}

fn rank_filter(im: &Image, r: usize, is_max: bool, wrap: bool) -> Image {
    let pass = |src: &Image, horiz: bool| -> Image {
        let (w, h, c) = (src.w, src.h, src.c);
        Image::from_fn_c(w, h, c, |x, y, out| {
            for k in 0..c {
                let mut acc = if is_max { f32::NEG_INFINITY } else { f32::INFINITY };
                for o in -(r as isize)..=(r as isize) {
                    let (sx, sy) = if horiz { (x as isize + o, y as isize) } else { (x as isize, y as isize + o) };
                    let (sx, sy) = if wrap { (wrapi(sx, w), wrapi(sy, h)) } else { (sx.clamp(0, w as isize - 1) as usize, sy.clamp(0, h as isize - 1) as usize) };
                    let v = src.at(sx, sy, k);
                    acc = if is_max { acc.max(v) } else { acc.min(v) };
                }
                out[k] = acc;
            }
        })
    };
    let t = pass(im, true);
    pass(&t, false)
}

fn f_maxf(it: &mut Interp, a: &mut Args) -> R<Value> {
    let r = (a.num_req(1)? * it.canvas.w as f64).round().clamp(0.0, 256.0) as usize;
    Ok(Value::img(rank_filter(&*a.img(0)?, r, true, wrap_mode(it))))
}
fn f_minf(it: &mut Interp, a: &mut Args) -> R<Value> {
    let r = (a.num_req(1)? * it.canvas.w as f64).round().clamp(0.0, 256.0) as usize;
    Ok(Value::img(rank_filter(&*a.img(0)?, r, false, wrap_mode(it))))
}

fn f_sharpen(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let r = a.num(1, 0.002)?;
    let amt = a.num(2, 1.0)? as f32;
    let b = blur(&im, (r * it.canvas.w as f64) as f32, wrap_mode(it));
    let mut out = (*im).clone();
    out.data.iter_mut().zip(b.data.iter()).for_each(|(p, q)| *p += (*p - *q) * amt);
    Ok(Value::img(out))
}

fn f_tile(it: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let nx = a.num(1, 2.0)?.round().max(1.0);
    let ny = a.num(2, nx)?.round().max(1.0);
    let (cx, cy) = it.coords();
    let u = map1f(&Value::Img(cx), "tile", move |v| (v * nx as f32).fract(), |v| v)?;
    let v = map1f(&Value::Img(cy), "tile", move |v| (v * ny as f32).fract(), |v| v)?;
    sample_impl(&im, &u, &v, true)
}

fn f_rot90(_: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let im: &Image = &im;
    let k = a.int(1, 1)?.rem_euclid(4);
    if im.w != im.h && k % 2 == 1 {
        return err("rot90 by an odd count needs a square image");
    }
    let (w, h, c) = (im.w, im.h, im.c);
    Ok(Value::img(Image::from_fn_c(w, h, c, |x, y, out| {
        let (sx, sy) = match k {
            1 => (y, w - 1 - x),
            2 => (w - 1 - x, h - 1 - y),
            3 => (h - 1 - y, x),
            _ => (x, y),
        };
        for ch in 0..c {
            out[ch] = im.at(sx, sy, ch);
        }
    })))
}

fn f_flip(_: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let im: &Image = &im;
    let axis = a.str(1, "x")?;
    let (w, h, c) = (im.w, im.h, im.c);
    let fx = axis.contains('x');
    let fy = axis.contains('y');
    Ok(Value::img(Image::from_fn_c(w, h, c, |x, y, out| {
        let sx = if fx { w - 1 - x } else { x };
        let sy = if fy { h - 1 - y } else { y };
        for ch in 0..c {
            out[ch] = im.at(sx, sy, ch);
        }
    })))
}

fn f_full(it: &mut Interp, a: &mut Args) -> R<Value> {
    let v = a.v(0).cloned().unwrap_or(Value::Num(0.0));
    Ok(Value::Img(to_field(it, &v, "full")?))
}

fn f_stats(_: &mut Interp, a: &mut Args) -> R<Value> {
    let im = a.img(0)?;
    let (lo, hi) = im.min_max();
    let mut r = Rec::default();
    r.set("min", Value::Num(lo as f64));
    r.set("max", Value::Num(hi as f64));
    r.set("mean", Value::Num(im.mean()));
    r.set("std", Value::Num(im.std()));
    r.set("w", Value::Num(im.w as f64));
    r.set("h", Value::Num(im.h as f64));
    r.set("c", Value::Num(im.c as f64));
    Ok(Value::Rec(Rc::new(r)))
}

fn f_cavity(it: &mut Interp, a: &mut Args) -> R<Value> {
    // ambient-occlusion-like term: 1 on peaks/flats, darker in pits
    let im = a.img(0)?;
    let r = a.num(1, 0.01)?;
    let s = a.num(2, 1.0)? as f32;
    let b = blur(&im, (r * it.canvas.w as f64) as f32, wrap_mode(it));
    let mut out = (*im).clone();
    if out.data.len() >= PAR_MIN {
        out.data.par_iter_mut().zip(b.data.par_iter()).for_each(|(p, q)| *p = (1.0 - (*q - *p).max(0.0) * s * 4.0).clamp(0.0, 1.0));
    } else {
        out.data.iter_mut().zip(b.data.iter()).for_each(|(p, q)| *p = (1.0 - (*q - *p).max(0.0) * s * 4.0).clamp(0.0, 1.0));
    }
    Ok(Value::img(out))
}

pub const DEFS: &[BuiltinDef] = &[
    def!("blur", ["img", "r"], "image", "gaussian blur, r = sigma in width units (use px: blur(h, 3px)); wraps on tileable canvases", f_blur),
    def!("sample", ["img", "u", "v"], "image", "bilinear lookup of img at tile coords u, v (numbers -> value, images -> image)", f_sample),
    def!("warp", ["img", "du", "dv"], "image", "displace: sample img at (x + du, y + dv)", f_warp),
    def!("roll", ["img", "dx=0", "dy=0"], "image", "shift by whole pixels like numpy.roll (out[x] = img[x - dx])", f_roll),
    def!("ddx", ["img"], "image", "forward difference per pixel: img[x+1] - img[x]", f_ddx),
    def!("ddy", ["img"], "image", "forward difference per pixel: img[y+1] - img[y]", f_ddy),
    def!("slope", ["h"], "image", "gradient magnitude of a height field (per width unit)", f_slope),
    def!("normalmap", ["h", "strength=1", "convention='dx'"], "image", "tangent-space normal map (3 channels, 0..1) from height; 'dx' = DirectX/Unreal (green down), 'gl' = OpenGL", f_normalmap),
    def!("shade", ["h", "strength=1", "az=135deg", "el=45deg"], "image", "lambert lighting of a height field (handy for albedo shading / previews)", f_shade),
    def!("curvature", ["h", "r=3px"], "image", "blur(h, r) - h: positive in pits/creases, negative on ridges", f_curvature),
    def!("cavity", ["h", "r=0.01", "strength=1"], "image", "AO-like 0..1 term, dark in pits", f_cavity),
    def!("normalize", ["img", "lo=0", "hi=1"], "image", "stretch so quantile lo -> 0 and quantile hi -> 1 (clamped). normalize(h, 0.01, 0.99) ignores outliers", f_normalize),
    def!("levels", ["img", "lo=0", "hi=1", "gamma=1"], "image", "map value range lo..hi to 0..1 (clamped) then apply gamma", f_levels),
    def!("contrast", ["img", "amount", "pivot=0.5"], "image", "(img - pivot) * amount + pivot", f_contrast),
    def!("posterize", ["img", "n"], "image", "quantize 0..1 into n levels", f_posterize),
    def!("distance", ["mask", "thresh=0.5"], "image", "exact distance (width units) from every pixel to the nearest pixel where mask > thresh", f_distance),
    def!("maxf", ["img", "r"], "image", "dilate: max over a square of radius r (width units)", f_maxf),
    def!("minf", ["img", "r"], "image", "erode: min over a square of radius r (width units)", f_minf),
    def!("sharpen", ["img", "r=0.002", "amount=1"], "image", "unsharp mask", f_sharpen),
    def!("tile", ["img", "nx=2", "ny=nx"], "image", "repeat img nx by ny times inside the canvas", f_tile),
    def!("rot90", ["img", "k=1"], "image", "rotate by k quarter turns", f_rot90),
    def!("flip", ["img", "axis='x'"], "image", "mirror: 'x', 'y' or 'xy'", f_flip),
    def!("full", ["value=0"], "image", "image of the current size filled with a number or color", f_full),
    def!("stats", ["img"], "stats", "record {min, max, mean, std, w, h, c}", f_stats),
];
