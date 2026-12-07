use super::{def, Args, BuiltinDef};
use crate::error::{err, R};
use crate::image::Image;
use crate::interp::Interp;
use crate::value::*;

fn combine(vals: &[&Value], what: &str) -> R<Value> {
    // all scalars -> array; otherwise an image with one channel per input
    if vals.iter().all(|v| matches!(v, Value::Num(_))) {
        return Ok(Value::arr(vals.iter().map(|v| v.num().unwrap()).collect()));
    }
    let mut wh = None;
    for v in vals {
        match v {
            Value::Img(i) => {
                if i.c != 1 {
                    return err(format!("{what}: each channel must be a single-channel image or number"));
                }
                if let Some((w, h)) = wh {
                    if (w, h) != (i.w, i.h) {
                        return err(format!("{what}: image sizes differ"));
                    }
                }
                wh = Some((i.w, i.h));
            }
            Value::Num(_) => {}
            v => return err(format!("{what}: expected numbers or images, got {}", v.describe())),
        }
    }
    let (w, h) = wh.unwrap();
    let c = vals.len();
    enum Ch<'a> { I(&'a Image), N(f32) }
    let chans: Vec<Ch> = vals.iter().map(|v| match v { Value::Img(i) => Ch::I(&**i), Value::Num(n) => Ch::N(*n as f32), _ => Ch::N(0.0) }).collect();
    Ok(Value::img(Image::from_fn_c(w, h, c, |x, y, out| {
        let p = y * w + x;
        for (k, v) in chans.iter().enumerate() {
            out[k] = match v {
                Ch::I(i) => i.data[p],
                Ch::N(n) => *n,
            };
        }
    })))
}

fn f_rgb(_: &mut Interp, a: &mut Args) -> R<Value> {
    // rgb(gray) or rgb(r, g, b)
    if a.v(1).is_none() && a.v(2).is_none() {
        let g = a.req(0)?;
        return combine(&[g, g, g], "rgb");
    }
    combine(&[a.req(0)?, a.req(1)?, a.req(2)?], "rgb")
}
fn f_rgba(_: &mut Interp, a: &mut Args) -> R<Value> {
    let alpha = a.v(3).cloned().unwrap_or(Value::Num(1.0));
    combine(&[a.req(0)?, a.req(1)?, a.req(2)?, &alpha], "rgba")
}

fn f_hex(_: &mut Interp, a: &mut Args) -> R<Value> {
    let s = a.str(0, "")?;
    let h = s.trim_start_matches('#');
    if h.len() != 6 && h.len() != 8 {
        return err(format!("hex color must look like \"#a0522d\", got \"{s}\""));
    }
    let mut out = Vec::new();
    for i in (0..h.len()).step_by(2) {
        let v = u8::from_str_radix(&h[i..i + 2], 16).map_err(|_| crate::error::Error::new(format!("bad hex color \"{s}\"")))?;
        out.push(v as f64 / 255.0);
    }
    Ok(Value::arr(out))
}

fn hsv2rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = (h.rem_euclid(1.0)) * 6.0;
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i as i32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn f_hsv(_: &mut Interp, a: &mut Args) -> R<Value> {
    let (h, s, v) = (a.req(0)?.clone(), a.req(1)?.clone(), a.req(2)?.clone());
    let comps: Vec<Value> = (0..3)
        .map(|k| map3(&h, &s, &v, "hsv", move |h, s, v| hsv2rgb(h, s, v)[k], move |h, s, v| hsv2rgb(h as f32, s as f32, v as f32)[k] as f64))
        .collect::<R<_>>()?;
    combine(&[&comps[0], &comps[1], &comps[2]], "hsv")
}

/// Parse ramp stops: list of colors (evenly spaced) or list of [pos, color...].
fn parse_stops(v: &Value) -> R<(Vec<f32>, Vec<Vec<f32>>)> {
    let items = v.to_list()?;
    if items.len() < 2 {
        return err("ramp needs at least 2 stops");
    }
    let mut pos = Vec::new();
    let mut cols: Vec<Vec<f32>> = Vec::new();
    // form A: [[pos, [r,g,b]], ...] / [[pos, r, g, b], ...] / [[pos, gray]]
    let as_stop = |it: &Value| -> Option<(f32, Vec<f32>)> {
        match it {
            Value::List(l) if l.len() == 2 => {
                let p = l[0].num().ok()? as f32;
                let c = l[1].to_arr().ok()?.iter().map(|&x| x as f32).collect();
                Some((p, c))
            }
            _ => None,
        }
    };
    if items.iter().all(|it| as_stop(it).is_some()) {
        for it in &items {
            let (p, c) = as_stop(it).unwrap();
            pos.push(p);
            cols.push(c);
        }
    } else if items.iter().all(|it| matches!(it, Value::Arr(a) if a.len() == 2 || a.len() == 4 || a.len() == 5)) && items.iter().any(|it| matches!(it, Value::Arr(a) if a.len() != 3)) {
        for it in &items {
            let a = it.to_arr()?;
            pos.push(a[0] as f32);
            cols.push(a[1..].iter().map(|&x| x as f32).collect());
        }
    } else {
        let n = items.len();
        for (i, it) in items.iter().enumerate() {
            pos.push(i as f32 / (n - 1) as f32);
            cols.push(it.to_arr()?.iter().map(|&x| x as f32).collect());
        }
    }
    let c = cols[0].len();
    if cols.iter().any(|x| x.len() != c) || c == 0 || c > 4 {
        return err("ramp stops must all have the same number of channels (1-4)");
    }
    for i in 1..pos.len() {
        if pos[i] < pos[i - 1] {
            return err("ramp stop positions must be increasing");
        }
    }
    Ok((pos, cols))
}

fn ramp_eval(pos: &[f32], cols: &[Vec<f32>], t: f32, out: &mut [f32]) {
    let n = pos.len();
    if t <= pos[0] {
        out.copy_from_slice(&cols[0]);
        return;
    }
    if t >= pos[n - 1] {
        out.copy_from_slice(&cols[n - 1]);
        return;
    }
    let mut i = 0;
    while i + 1 < n && pos[i + 1] < t {
        i += 1;
    }
    let d = (pos[i + 1] - pos[i]).max(1e-9);
    let f = (t - pos[i]) / d;
    for k in 0..out.len() {
        out[k] = cols[i][k] + (cols[i + 1][k] - cols[i][k]) * f;
    }
}

fn f_ramp(_: &mut Interp, a: &mut Args) -> R<Value> {
    let (pos, cols) = parse_stops(a.req(1)?)?;
    let c = cols[0].len();
    match a.req(0)? {
        Value::Num(t) => {
            let mut out = vec![0f32; c];
            ramp_eval(&pos, &cols, *t as f32, &mut out);
            Ok(if c == 1 { Value::Num(out[0] as f64) } else { Value::arr(out.iter().map(|&x| x as f64).collect()) })
        }
        Value::Img(im) => {
            let im: &Image = im;
            if im.c != 1 {
                return err("ramp input must be a single-channel image");
            }
            Ok(Value::img(Image::from_fn_c(im.w, im.h, c, |x, y, out| ramp_eval(&pos, &cols, im.data[y * im.w + x], out))))
        }
        v => err(format!("ramp input must be a number or image, got {}", v.describe())),
    }
}

fn f_luma(_: &mut Interp, a: &mut Args) -> R<Value> {
    match a.req(0)? {
        Value::Img(im) if im.c >= 3 => { let im: &Image = im; Ok(Value::img(Image::from_fn(im.w, im.h, |x, y| {
            let p = (y * im.w + x) * im.c;
            0.2126 * im.data[p] + 0.7152 * im.data[p + 1] + 0.0722 * im.data[p + 2]
        }))) }
        Value::Arr(c) if c.len() >= 3 => Ok(Value::Num(0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2])),
        v => Ok(v.clone()),
    }
}

fn f_overlay(_: &mut Interp, a: &mut Args) -> R<Value> {
    map2(a.req(0)?, a.req(1)?, "overlay",
        |b, s| if b < 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) },
        |b, s| if b < 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) })
}
fn f_screen(_: &mut Interp, a: &mut Args) -> R<Value> {
    map2(a.req(0)?, a.req(1)?, "screen", |b, s| 1.0 - (1.0 - b) * (1.0 - s), |b, s| 1.0 - (1.0 - b) * (1.0 - s))
}
fn f_softlight(_: &mut Interp, a: &mut Args) -> R<Value> {
    map2(a.req(0)?, a.req(1)?, "softlight",
        |b, s| (1.0 - 2.0 * s) * b * b + 2.0 * s * b,
        |b, s| (1.0 - 2.0 * s) * b * b + 2.0 * s * b)
}

fn f_saturation(_: &mut Interp, a: &mut Args) -> R<Value> {
    let amt = a.num_req(1)? as f32;
    match a.req(0)? {
        Value::Img(im) if im.c >= 3 => {
            let im: &Image = im;
            let c = im.c;
            Ok(Value::img(Image::from_fn_c(im.w, im.h, c, |x, y, out| {
                let p = (y * im.w + x) * c;
                let l = 0.2126 * im.data[p] + 0.7152 * im.data[p + 1] + 0.0722 * im.data[p + 2];
                for k in 0..3 {
                    out[k] = l + (im.data[p + k] - l) * amt;
                }
                if c == 4 {
                    out[3] = im.data[p + 3];
                }
            })))
        }
        Value::Arr(col) if col.len() >= 3 => {
            let l = 0.2126 * col[0] + 0.7152 * col[1] + 0.0722 * col[2];
            Ok(Value::arr(col.iter().enumerate().map(|(k, &v)| if k < 3 { l + (v - l) * amt as f64 } else { v }).collect()))
        }
        v => err(format!("saturation needs a color image or color, got {}", v.describe())),
    }
}

pub const DEFS: &[BuiltinDef] = &[
    def!("rgb", ["r", "g", "b"], "color", "color: numbers -> [r, g, b]; images -> 3-channel image. rgb(gray) repeats one value", f_rgb),
    def!("rgba", ["r", "g", "b", "a=1"], "color", "4-channel color / image", f_rgba),
    def!("hex", ["code"], "color", "color from \"#rrggbb\" (0..1 floats)", f_hex),
    def!("hsv", ["h", "s", "v"], "color", "color from hue (0..1 wraps), saturation, value", f_hsv),
    def!("ramp", ["t", "stops"], "color", "gradient map. stops: [c0, c1, ...] evenly spaced, or [[pos, c], ...]. Colors may be numbers or [r,g,b]", f_ramp),
    def!("luma", ["img"], "color", "luminance of a color image -> single channel", f_luma),
    def!("saturation", ["img", "amount"], "color", "scale color saturation (0 = gray, 1 = unchanged)", f_saturation),
    def!("overlay", ["base", "blend"], "color", "overlay blend mode", f_overlay),
    def!("screen", ["base", "blend"], "color", "screen blend mode", f_screen),
    def!("softlight", ["base", "blend"], "color", "soft light blend mode", f_softlight),
];
