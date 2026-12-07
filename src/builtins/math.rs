use super::{def, Args, BuiltinDef};
use crate::error::{err, R};
use crate::interp::Interp;
use crate::value::*;
use std::rc::Rc;

macro_rules! unary {
    ($fname:ident, $name:expr, $f:expr) => {
        fn $fname(_: &mut Interp, a: &mut Args) -> R<Value> {
            let v = a.req(0)?;
            map1f(v, $name, |x: f32| $f(x as f64) as f32, |x: f64| $f(x))
        }
    };
}

unary!(f_abs, "abs", |x: f64| x.abs());
unary!(f_floor, "floor", |x: f64| x.floor());
unary!(f_ceil, "ceil", |x: f64| x.ceil());
unary!(f_round, "round", |x: f64| x.round());
unary!(f_fract, "fract", |x: f64| x - x.floor());
unary!(f_sqrt, "sqrt", |x: f64| x.max(0.0).sqrt());
unary!(f_exp, "exp", |x: f64| x.exp());
unary!(f_log, "log", |x: f64| x.ln());
unary!(f_sin, "sin", |x: f64| x.sin());
unary!(f_cos, "cos", |x: f64| x.cos());
unary!(f_tan, "tan", |x: f64| x.tan());
unary!(f_asin, "asin", |x: f64| x.clamp(-1.0, 1.0).asin());
unary!(f_acos, "acos", |x: f64| x.clamp(-1.0, 1.0).acos());
unary!(f_atan, "atan", |x: f64| x.atan());
unary!(f_sign, "sign", |x: f64| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 });
unary!(f_saturate, "saturate", |x: f64| x.clamp(0.0, 1.0));
unary!(f_tri, "tri", |x: f64| 1.0 - (2.0 * (x - x.floor()) - 1.0).abs());

fn f_atan2(_: &mut Interp, a: &mut Args) -> R<Value> {
    map2(a.req(0)?, a.req(1)?, "atan2", |y, x| y.atan2(x), |y, x| y.atan2(x))
}
fn f_pow(_: &mut Interp, a: &mut Args) -> R<Value> {
    map2(a.req(0)?, a.req(1)?, "pow", |x, y| x.powf(y), |x, y| x.powf(y))
}
fn f_mod(_: &mut Interp, a: &mut Args) -> R<Value> {
    map2(a.req(0)?, a.req(1)?, "mod", |x, y| x.rem_euclid(y), |x, y| x.rem_euclid(y))
}
fn f_hypot(_: &mut Interp, a: &mut Args) -> R<Value> {
    map2(a.req(0)?, a.req(1)?, "hypot", |x, y| x.hypot(y), |x, y| x.hypot(y))
}
fn f_step(_: &mut Interp, a: &mut Args) -> R<Value> {
    map2(a.req(0)?, a.req(1)?, "step", |e, x| (x >= e) as i32 as f32, |e, x| (x >= e) as i32 as f64)
}

fn minmax(a: &mut Args, is_max: bool) -> R<Value> {
    let name = if is_max { "max" } else { "min" };
    let mut items: Vec<Value> = Vec::new();
    if let Some(v) = a.v(0) {
        items.push(v.clone());
    }
    if let Some(v) = a.v(1) {
        items.push(v.clone());
    }
    items.extend(a.rest.iter().cloned());
    if items.len() == 1 {
        // reduction
        return Ok(match &items[0] {
            Value::Img(i) => {
                let (lo, hi) = i.min_max();
                Value::Num(if is_max { hi } else { lo } as f64)
            }
            Value::Arr(x) => {
                if x.is_empty() {
                    return err(format!("{name}() of an empty array"));
                }
                Value::Num(if is_max { x.iter().cloned().fold(f64::MIN, f64::max) } else { x.iter().cloned().fold(f64::MAX, f64::min) })
            }
            Value::List(l) => {
                let x: Vec<f64> = l.iter().map(|v| v.num()).collect::<R<_>>()?;
                Value::Num(if is_max { x.iter().cloned().fold(f64::MIN, f64::max) } else { x.iter().cloned().fold(f64::MAX, f64::min) })
            }
            v => v.clone(),
        });
    }
    if items.is_empty() {
        return err(format!("{name}() needs arguments"));
    }
    let mut acc = items[0].clone();
    for it in &items[1..] {
        acc = if is_max {
            map2(&acc, it, name, f32::max, f64::max)?
        } else {
            map2(&acc, it, name, f32::min, f64::min)?
        };
    }
    Ok(acc)
}
fn f_min(_: &mut Interp, a: &mut Args) -> R<Value> {
    minmax(a, false)
}
fn f_max(_: &mut Interp, a: &mut Args) -> R<Value> {
    minmax(a, true)
}

fn f_clamp(_: &mut Interp, a: &mut Args) -> R<Value> {
    let lo = a.v(1).cloned().unwrap_or(Value::Num(0.0));
    let hi = a.v(2).cloned().unwrap_or(Value::Num(1.0));
    map3(a.req(0)?, &lo, &hi, "clamp", |x, l, h| x.max(l).min(h), |x, l, h| x.max(l).min(h))
}
fn f_lerp(_: &mut Interp, a: &mut Args) -> R<Value> {
    map3(a.req(0)?, a.req(1)?, a.req(2)?, "lerp", |p, q, t| p + (q - p) * t, |p, q, t| p + (q - p) * t)
}
fn ss32(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    if t.is_nan() {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    t * t * (3.0 - 2.0 * t)
}
fn ss64(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    if t.is_nan() {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    t * t * (3.0 - 2.0 * t)
}
fn f_smoothstep(_: &mut Interp, a: &mut Args) -> R<Value> {
    map3(a.req(0)?, a.req(1)?, a.req(2)?, "smoothstep", ss32, ss64)
}
fn f_linstep(_: &mut Interp, a: &mut Args) -> R<Value> {
    map3(a.req(0)?, a.req(1)?, a.req(2)?, "linstep", |e0, e1, x| ((x - e0) / (e1 - e0)).clamp(0.0, 1.0), |e0, e1, x| ((x - e0) / (e1 - e0)).clamp(0.0, 1.0))
}
fn f_remap(_: &mut Interp, a: &mut Args) -> R<Value> {
    let x = a.req(0)?.clone();
    let (lo, hi) = (a.num_req(1)?, a.num_req(2)?);
    let (c, d) = (a.num(3, 0.0)?, a.num(4, 1.0)?);
    let cl = a.flag(5, false)?;
    let f = move |v: f64| {
        let mut t = (v - lo) / (hi - lo);
        if cl {
            t = t.clamp(0.0, 1.0);
        }
        c + (d - c) * t
    };
    map1f(&x, "remap", move |v| f(v as f64) as f32, f)
}
fn f_select(_: &mut Interp, a: &mut Args) -> R<Value> {
    let c = a.req(0)?;
    if let Value::Bool(b) = c {
        return Ok(if *b { a.req(1)?.clone() } else { a.req(2)?.clone() });
    }
    map3(c, a.req(1)?, a.req(2)?, "select", |c, x, y| if c > 0.5 { x } else { y }, |c, x, y| if c > 0.5 { x } else { y })
}
fn f_ease_out(_: &mut Interp, a: &mut Args) -> R<Value> {
    let p = a.num(1, 2.0)?;
    map1(a.req(0)?, "ease_out", move |s| 1.0 - (1.0 - s.clamp(0.0, 1.0)).powf(p))
}
fn f_ease_in(_: &mut Interp, a: &mut Args) -> R<Value> {
    let p = a.num(1, 2.0)?;
    map1(a.req(0)?, "ease_in", move |s| s.clamp(0.0, 1.0).powf(p))
}
fn f_ease_inout(_: &mut Interp, a: &mut Args) -> R<Value> {
    let p = a.num(1, 2.0)?;
    map1(a.req(0)?, "ease_inout", move |s| {
        let s = s.clamp(0.0, 1.0);
        if s < 0.5 {
            0.5 * (2.0 * s).powf(p)
        } else {
            1.0 - 0.5 * (2.0 - 2.0 * s).powf(p)
        }
    })
}
fn f_bias(_: &mut Interp, a: &mut Args) -> R<Value> {
    // Schlick bias: pushes values toward 0 (b<0.5) or 1 (b>0.5)
    let b = a.num_req(1)?;
    map1(a.req(0)?, "bias", move |x| {
        let x = x.clamp(0.0, 1.0);
        x / ((1.0 / b - 2.0) * (1.0 - x) + 1.0)
    })
}

// ------------------------------------------------------------------- random

fn f_rand(it: &mut Interp, a: &mut Args) -> R<Value> {
    let (lo, hi) = match (a.v(0), a.v(1)) {
        (None, None) => (0.0, 1.0),
        (Some(_), None) => (0.0, a.num_req(0)?),
        _ => (a.num_req(0)?, a.num_req(1)?),
    };
    Ok(Value::Num(lo + (hi - lo) * it.rng.f64()))
}
fn f_randn(it: &mut Interp, a: &mut Args) -> R<Value> {
    let m = a.num(0, 0.0)?;
    let s = a.num(1, 1.0)?;
    Ok(Value::Num(m + s * it.rng.normal()))
}
fn f_randi(it: &mut Interp, a: &mut Args) -> R<Value> {
    let lo = a.int(0, 0)?;
    let hi = a.int(1, 2)?;
    if hi <= lo {
        return err("randi(a, b) needs b > a (b is exclusive)");
    }
    Ok(Value::Num((lo + (it.rng.f64() * (hi - lo) as f64).floor() as i64).min(hi - 1) as f64))
}
fn f_chance(it: &mut Interp, a: &mut Args) -> R<Value> {
    let p = a.num_req(0)?;
    Ok(Value::Bool(it.rng.f64() < p))
}
fn f_poisson(it: &mut Interp, a: &mut Args) -> R<Value> {
    let lam = a.num_req(0)?.max(0.0);
    if lam > 50.0 {
        return Ok(Value::Num((lam + lam.sqrt() * it.rng.normal()).round().max(0.0)));
    }
    let l = (-lam).exp();
    let mut k = 0.0;
    let mut p = 1.0;
    loop {
        p *= it.rng.f64();
        if p <= l {
            break;
        }
        k += 1.0;
    }
    Ok(Value::Num(k))
}
fn f_pick(it: &mut Interp, a: &mut Args) -> R<Value> {
    let l = a.req(0)?.to_list()?;
    if l.is_empty() {
        return err("pick() of an empty list");
    }
    let i = (it.rng.f64() * l.len() as f64) as usize;
    Ok(l[i.min(l.len() - 1)].clone())
}
fn f_shuffle(it: &mut Interp, a: &mut Args) -> R<Value> {
    let mut l = a.req(0)?.to_list()?;
    for i in (1..l.len()).rev() {
        let j = (it.rng.f64() * (i + 1) as f64) as usize;
        l.swap(i, j.min(i));
    }
    Ok(Value::normalize_list(l))
}

// ------------------------------------------------------------------- reductions

fn f_mean(_: &mut Interp, a: &mut Args) -> R<Value> {
    match a.req(0)? {
        Value::Img(i) => Ok(Value::Num(i.mean())),
        v => {
            let x = v.to_arr()?;
            Ok(Value::Num(x.iter().sum::<f64>() / x.len().max(1) as f64))
        }
    }
}
fn f_std(_: &mut Interp, a: &mut Args) -> R<Value> {
    match a.req(0)? {
        Value::Img(i) => Ok(Value::Num(i.std())),
        v => {
            let x = v.to_arr()?;
            let m = x.iter().sum::<f64>() / x.len().max(1) as f64;
            Ok(Value::Num((x.iter().map(|v| (v - m).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()))
        }
    }
}
fn f_quantile(_: &mut Interp, a: &mut Args) -> R<Value> {
    let q = a.num_req(1)?;
    match a.req(0)? {
        Value::Img(i) => Ok(Value::Num(i.quantile(q) as f64)),
        v => {
            let x: Vec<f32> = v.to_arr()?.iter().map(|&v| v as f32).collect();
            Ok(Value::Num(crate::image::quantile_of(&x, q) as f64))
        }
    }
}

// ------------------------------------------------------------------- misc

fn f_print(it: &mut Interp, a: &mut Args) -> R<Value> {
    let mut parts = Vec::new();
    if let Some(v) = a.v(0) {
        parts.push(format!("{v}"));
    }
    for v in &a.rest {
        parts.push(format!("{v}"));
    }
    it.log(&format!("[print line {}] {}", a.span.line, parts.join(" ")));
    Ok(Value::None)
}
fn f_type(_: &mut Interp, a: &mut Args) -> R<Value> {
    Ok(Value::Str(Rc::from(a.v(0).map(|v| v.type_name()).unwrap_or("none"))))
}
fn f_str(_: &mut Interp, a: &mut Args) -> R<Value> {
    Ok(Value::Str(Rc::from(format!("{}", a.v(0).cloned().unwrap_or(Value::None)).as_str())))
}
fn f_int(_: &mut Interp, a: &mut Args) -> R<Value> {
    map1(a.req(0)?, "int", |x| x.floor())
}
fn f_assert(_: &mut Interp, a: &mut Args) -> R<Value> {
    if !a.req(0)?.truthy()? {
        return err(format!("assertion failed: {}", a.str(1, "")?));
    }
    Ok(Value::None)
}

pub const DEFS: &[BuiltinDef] = &[
    def!("abs", ["x"], "math", "absolute value", f_abs),
    def!("floor", ["x"], "math", "round down", f_floor),
    def!("ceil", ["x"], "math", "round up", f_ceil),
    def!("round", ["x"], "math", "round to nearest", f_round),
    def!("fract", ["x"], "math", "x - floor(x)", f_fract),
    def!("int", ["x"], "math", "floor to integer", f_int),
    def!("sqrt", ["x"], "math", "square root (negative -> 0)", f_sqrt),
    def!("exp", ["x"], "math", "e^x", f_exp),
    def!("log", ["x"], "math", "natural log", f_log),
    def!("sin", ["x"], "math", "sine (radians)", f_sin),
    def!("cos", ["x"], "math", "cosine (radians)", f_cos),
    def!("tan", ["x"], "math", "tangent", f_tan),
    def!("asin", ["x"], "math", "arc sine", f_asin),
    def!("acos", ["x"], "math", "arc cosine", f_acos),
    def!("atan", ["x"], "math", "arc tangent", f_atan),
    def!("atan2", ["y", "x"], "math", "angle of (x, y)", f_atan2),
    def!("sign", ["x"], "math", "-1, 0 or 1", f_sign),
    def!("saturate", ["x"], "math", "clamp to 0..1", f_saturate),
    def!("tri", ["x"], "math", "triangle wave, period 1, range 0..1 (0 at integers)", f_tri),
    def!("pow", ["x", "p"], "math", "x^p (same as the ^ operator)", f_pow),
    def!("mod", ["x", "m"], "math", "wrapped modulo (always >= 0 for m > 0)", f_mod),
    def!("hypot", ["a", "b"], "math", "sqrt(a^2 + b^2)", f_hypot),
    def!("step", ["edge", "x"], "math", "1 where x >= edge else 0", f_step),
    def!("min", ["a", "b", "*more"], "math", "elementwise minimum; with ONE image/array argument: its smallest value", f_min),
    def!("max", ["a", "b", "*more"], "math", "elementwise maximum; with ONE image/array argument: its largest value", f_max),
    def!("clamp", ["x", "lo=0", "hi=1"], "math", "clamp into [lo, hi]", f_clamp),
    def!("lerp", ["a", "b", "t"], "math", "a + (b - a) * t (works on colors/images)", f_lerp),
    def!("mix", ["a", "b", "t"], "math", "alias of lerp", f_lerp),
    def!("smoothstep", ["e0", "e1", "x"], "math", "smooth 0->1 ramp between e0 and e1 (e0 > e1 gives a falling ramp)", f_smoothstep),
    def!("linstep", ["e0", "e1", "x"], "math", "linear clamped 0->1 ramp between e0 and e1", f_linstep),
    def!("remap", ["x", "lo", "hi", "to_lo=0", "to_hi=1", "clamp=false"], "math", "map [lo,hi] to [to_lo,to_hi]", f_remap),
    def!("select", ["cond", "a", "b"], "math", "per-pixel: a where cond > 0.5 else b (bool cond picks whole values)", f_select),
    def!("ease_out", ["x", "p=2"], "math", "1 - (1 - x)^p", f_ease_out),
    def!("ease_in", ["x", "p=2"], "math", "x^p", f_ease_in),
    def!("ease_inout", ["x", "p=2"], "math", "symmetric ease", f_ease_inout),
    def!("bias", ["x", "b"], "math", "Schlick bias of 0..1 values; b<0.5 darkens, b>0.5 brightens", f_bias),
    def!("rand", ["a", "b"], "random", "uniform random number: rand() 0..1, rand(b) 0..b, rand(a, b)", f_rand),
    def!("randn", ["mean=0", "sd=1"], "random", "gaussian random number", f_randn),
    def!("randi", ["a", "b"], "random", "random integer a <= n < b", f_randi),
    def!("chance", ["p"], "random", "true with probability p", f_chance),
    def!("poisson", ["mean"], "random", "random count with the given mean (Poisson)", f_poisson),
    def!("pick", ["list"], "random", "random element", f_pick),
    def!("shuffle", ["list"], "random", "shuffled copy", f_shuffle),
    def!("mean", ["v"], "stats", "mean of an image or array", f_mean),
    def!("std", ["v"], "stats", "standard deviation of an image or array", f_std),
    def!("quantile", ["v", "q"], "stats", "value below which fraction q (0..1) of the image/array lies", f_quantile),
    def!("print", ["v", "*more"], "misc", "print values (images print size and stats) to stderr", f_print),
    def!("type", ["v"], "misc", "type name as a string", f_type),
    def!("str", ["v"], "misc", "convert to string", f_str),
    def!("assert", ["cond", "msg=''"], "misc", "stop with an error if cond is false", f_assert),
];
