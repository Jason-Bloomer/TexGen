use crate::ast::{Block, FnParam};
use crate::builtins::BuiltinDef;
use crate::error::{err, Error, R};
use crate::image::{Image, PAR_MIN};
use rayon::prelude::*;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone)]
pub enum Value {
    None,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    /// numeric array (points, colors, per-ring tables ...)
    Arr(Rc<Vec<f64>>),
    List(Rc<Vec<Value>>),
    Rec(Rc<Rec>),
    Img(Rc<Image>),
    Func(Rc<Closure>),
    Builtin(&'static BuiltinDef),
    Range(i64, i64),
}

#[derive(Clone, Default)]
pub struct Rec {
    pub keys: Vec<Rc<str>>,
    pub vals: Vec<Value>,
}

impl Rec {
    pub fn get(&self, k: &str) -> Option<&Value> {
        self.keys.iter().position(|x| &**x == k).map(|i| &self.vals[i])
    }
    pub fn set(&mut self, k: &str, v: Value) {
        match self.keys.iter().position(|x| &**x == k) {
            Some(i) => self.vals[i] = v,
            None => {
                self.keys.push(Rc::from(k));
                self.vals.push(v);
            }
        }
    }
}

pub struct Closure {
    pub name: Rc<str>,
    pub params: Rc<Vec<FnParam>>,
    pub body: Rc<Block>,
    pub env: Option<Rc<HashMap<Rc<str>, Value>>>,
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::None => "none",
            Value::Bool(_) => "bool",
            Value::Num(_) => "number",
            Value::Str(_) => "string",
            Value::Arr(_) => "array",
            Value::List(_) => "list",
            Value::Rec(_) => "record",
            Value::Img(_) => "image",
            Value::Func(_) => "function",
            Value::Builtin(_) => "builtin",
            Value::Range(..) => "range",
        }
    }
    pub fn img(i: Image) -> Value {
        Value::Img(Rc::new(i))
    }
    pub fn arr(v: Vec<f64>) -> Value {
        Value::Arr(Rc::new(v))
    }
    pub fn truthy(&self) -> R<bool> {
        Ok(match self {
            Value::None => false,
            Value::Bool(b) => *b,
            Value::Num(n) => *n != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::Arr(a) => !a.is_empty(),
            Value::List(l) => !l.is_empty(),
            Value::Img(_) => {
                return err("an image can't be used as a true/false condition")
                    .map_err(|e: Error| e.hint("use select(cond, a, b) for per-pixel choices, or compare a scalar like mean(img) > 0.5"))
            }
            _ => true,
        })
    }
    pub fn num(&self) -> R<f64> {
        match self {
            Value::Num(n) => Ok(*n),
            Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            v => err(format!("expected a number, got {}", v.describe())),
        }
    }
    pub fn describe(&self) -> String {
        match self {
            Value::Num(n) => format!("number {}", fmt_num(*n)),
            Value::Img(i) => format!("image {}x{}x{}", i.w, i.h, i.c),
            Value::Arr(a) => format!("array[{}]", a.len()),
            Value::List(l) => format!("list[{}]", l.len()),
            Value::Str(s) => format!("string \"{s}\""),
            v => v.type_name().to_string(),
        }
    }
    /// Convert list of numbers to Arr when possible.
    pub fn normalize_list(items: Vec<Value>) -> Value {
        if !items.is_empty() && items.iter().all(|v| matches!(v, Value::Num(_))) {
            Value::arr(items.iter().map(|v| if let Value::Num(n) = v { *n } else { 0.0 }).collect())
        } else {
            Value::List(Rc::new(items))
        }
    }
    pub fn to_list(&self) -> R<Vec<Value>> {
        match self {
            Value::Arr(a) => Ok(a.iter().map(|&x| Value::Num(x)).collect()),
            Value::List(l) => Ok((**l).clone()),
            Value::Range(a, b) => Ok((*a..*b).map(|i| Value::Num(i as f64)).collect()),
            v => err(format!("expected a list, got {}", v.describe())),
        }
    }
    pub fn to_arr(&self) -> R<Vec<f64>> {
        match self {
            Value::Arr(a) => Ok((**a).clone()),
            Value::Num(n) => Ok(vec![*n]),
            Value::List(l) => l.iter().map(|v| v.num()).collect(),
            Value::Range(a, b) => Ok((*a..*b).map(|i| i as f64).collect()),
            v => err(format!("expected a list of numbers, got {}", v.describe())),
        }
    }
}

pub fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let s = format!("{:.5}", n);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::None => write!(f, "none"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Num(n) => write!(f, "{}", fmt_num(*n)),
            Value::Str(s) => write!(f, "{s}"),
            Value::Arr(a) => {
                let parts: Vec<String> = a.iter().take(16).map(|v| fmt_num(*v)).collect();
                write!(f, "[{}{}]", parts.join(", "), if a.len() > 16 { ", ..." } else { "" })
            }
            Value::List(l) => {
                let parts: Vec<String> = l.iter().take(8).map(|v| format!("{v}")).collect();
                write!(f, "[{}{}]", parts.join(", "), if l.len() > 8 { format!(", ... ({} items)", l.len()) } else { String::new() })
            }
            Value::Rec(r) => {
                let parts: Vec<String> = r.keys.iter().zip(r.vals.iter()).map(|(k, v)| format!("{k}: {v}")).collect();
                write!(f, "{{{}}}", parts.join(", "))
            }
            Value::Img(i) => {
                let (lo, hi) = i.min_max();
                write!(f, "image {}x{}x{} min={:.4} max={:.4} mean={:.4}", i.w, i.h, i.c, lo, hi, i.mean())
            }
            Value::Func(c) => write!(f, "fn {}", c.name),
            Value::Builtin(b) => write!(f, "builtin {}", b.name),
            Value::Range(a, b) => write!(f, "{a}..{b}"),
        }
    }
}

// ----------------------------------------------------------------------------- broadcasting

/// A numeric operand: scalar, per-channel array, or image.
pub enum Opnd<'a> {
    S(f32),
    A(&'a [f64]),
    I(&'a Image),
}

impl<'a> Opnd<'a> {
    pub fn from(v: &'a Value, what: &str) -> R<Opnd<'a>> {
        match v {
            Value::Num(n) => Ok(Opnd::S(*n as f32)),
            Value::Bool(b) => Ok(Opnd::S(if *b { 1.0 } else { 0.0 })),
            Value::Arr(a) => Ok(Opnd::A(a)),
            Value::Img(i) => Ok(Opnd::I(i)),
            v => err(format!("{what}: expected number, array or image, got {}", v.describe())),
        }
    }
    #[inline]
    fn get(&self, p: usize, k: usize) -> f32 {
        match self {
            Opnd::S(s) => *s,
            Opnd::A(a) => {
                if a.len() == 1 {
                    a[0] as f32
                } else {
                    a[k] as f32
                }
            }
            Opnd::I(i) => {
                if i.c == 1 {
                    i.data[p]
                } else {
                    i.data[p * i.c + k]
                }
            }
        }
    }
    fn chans(&self) -> usize {
        match self {
            Opnd::S(_) => 1,
            Opnd::A(a) => a.len(),
            Opnd::I(i) => i.c,
        }
    }
}

/// Determine output (w, h, c) for a set of operands containing at least one image.
fn shape(ops: &[&Opnd], what: &str) -> R<(usize, usize, usize)> {
    let mut wh: Option<(usize, usize)> = None;
    let mut c = 1usize;
    for o in ops {
        if let Opnd::I(i) = o {
            match wh {
                None => wh = Some((i.w, i.h)),
                Some((w, h)) if w != i.w || h != i.h => {
                    return err(format!("{what}: image sizes differ ({}x{} vs {}x{})", w, h, i.w, i.h))
                        .map_err(|e: Error| e.hint("images from a stamp() window can't be mixed with full-canvas images; use get(layer) inside the stamp"));
                }
                _ => {}
            }
        }
        let oc = o.chans();
        if oc != 1 {
            if c != 1 && c != oc {
                return err(format!("{what}: channel counts differ ({c} vs {oc})"));
            }
            c = oc;
        }
    }
    let (w, h) = wh.unwrap();
    if c > 4 {
        return err(format!("{what}: array of length {c} can't combine with an image (max 4 channels)"));
    }
    Ok((w, h, c))
}

pub fn map1(v: &Value, what: &str, f: impl Fn(f64) -> f64 + Sync + Send) -> R<Value> {
    match v {
        Value::Num(n) => Ok(Value::Num(f(*n))),
        Value::Bool(b) => Ok(Value::Num(f(if *b { 1.0 } else { 0.0 }))),
        Value::Arr(a) => Ok(Value::arr(a.iter().map(|&x| f(x)).collect())),
        Value::Img(i) => Ok(Value::img(i.map(|x| f(x as f64) as f32))),
        v => err(format!("{what}: expected number, array or image, got {}", v.describe())),
    }
}

/// Float32 fast version for images (used for hot math).
pub fn map1f(v: &Value, what: &str, f: impl Fn(f32) -> f32 + Sync + Send, fd: impl Fn(f64) -> f64) -> R<Value> {
    match v {
        Value::Num(n) => Ok(Value::Num(fd(*n))),
        Value::Bool(b) => Ok(Value::Num(fd(if *b { 1.0 } else { 0.0 }))),
        Value::Arr(a) => Ok(Value::arr(a.iter().map(|&x| fd(x)).collect())),
        Value::Img(i) => Ok(Value::img(i.map(f))),
        v => err(format!("{what}: expected number, array or image, got {}", v.describe())),
    }
}

pub fn map2(a: &Value, b: &Value, what: &str, f: impl Fn(f32, f32) -> f32 + Sync + Send, fd: impl Fn(f64, f64) -> f64) -> R<Value> {
    // scalar / array fast paths in f64
    match (a, b) {
        (Value::Num(x), Value::Num(y)) => return Ok(Value::Num(fd(*x, *y))),
        (Value::Arr(x), Value::Num(y)) => return Ok(Value::arr(x.iter().map(|&v| fd(v, *y)).collect())),
        (Value::Num(x), Value::Arr(y)) => return Ok(Value::arr(y.iter().map(|&v| fd(*x, v)).collect())),
        (Value::Arr(x), Value::Arr(y)) => {
            if x.len() == y.len() {
                return Ok(Value::arr(x.iter().zip(y.iter()).map(|(&p, &q)| fd(p, q)).collect()));
            } else if x.len() == 1 || y.len() == 1 {
                let n = x.len().max(y.len());
                return Ok(Value::arr((0..n).map(|i| fd(x[i.min(x.len() - 1)], y[i.min(y.len() - 1)])).collect()));
            }
            return err(format!("{what}: array lengths differ ({} vs {})", x.len(), y.len()));
        }
        _ => {}
    }
    let (Some(_), Some(_)) = (bool_num(a), bool_num(b)) else {
        let oa = Opnd::from(a, what)?;
        let ob = Opnd::from(b, what)?;
        return zip2(&oa, &ob, what, f);
    };
    let (x, y) = (bool_num(a).unwrap(), bool_num(b).unwrap());
    Ok(Value::Num(fd(x, y)))
}

fn bool_num(v: &Value) -> Option<f64> {
    match v {
        Value::Num(n) => Some(*n),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

pub fn zip2(a: &Opnd, b: &Opnd, what: &str, f: impl Fn(f32, f32) -> f32 + Sync + Send) -> R<Value> {
    let (w, h, c) = shape(&[a, b], what)?;
    // fast paths
    if let (Opnd::I(x), Opnd::I(y)) = (a, b) {
        if x.c == y.c {
            let mut out = Image::new(w, h, c);
            if out.data.len() >= PAR_MIN {
                out.data.par_iter_mut().zip(x.data.par_iter().zip(y.data.par_iter())).for_each(|(o, (p, q))| *o = f(*p, *q));
            } else {
                for i in 0..out.data.len() {
                    out.data[i] = f(x.data[i], y.data[i]);
                }
            }
            return Ok(Value::img(out));
        }
    }
    if let (Opnd::I(x), Opnd::S(s)) = (a, b) {
        let s = *s;
        return Ok(Value::img(x.map(|p| f(p, s))));
    }
    if let (Opnd::S(s), Opnd::I(y)) = (a, b) {
        let s = *s;
        return Ok(Value::img(y.map(|q| f(s, q))));
    }
    let mut out = Image::new(w, h, c);
    let fill = |(p, px): (usize, &mut [f32])| {
        for k in 0..c {
            px[k] = f(a.get(p, k), b.get(p, k));
        }
    };
    if w * h >= PAR_MIN {
        out.data.par_chunks_mut(c).enumerate().for_each(fill);
    } else {
        out.data.chunks_mut(c).enumerate().for_each(fill);
    }
    Ok(Value::img(out))
}

pub fn map3(a: &Value, b: &Value, c: &Value, what: &str, f: impl Fn(f32, f32, f32) -> f32 + Sync + Send, fd: impl Fn(f64, f64, f64) -> f64) -> R<Value> {
    let is_img = |v: &Value| matches!(v, Value::Img(_));
    if !is_img(a) && !is_img(b) && !is_img(c) {
        // scalar / array path
        let la = alen(a);
        let lb = alen(b);
        let lc = alen(c);
        if la == 0 && lb == 0 && lc == 0 {
            return Ok(Value::Num(fd(a.num()?, b.num()?, c.num()?)));
        }
        let n = la.max(lb).max(lc);
        let g = |v: &Value, i: usize| -> R<f64> {
            match v {
                Value::Arr(x) => {
                    if x.len() == n || x.len() == 1 {
                        Ok(x[i.min(x.len() - 1)])
                    } else {
                        err(format!("{what}: array lengths differ"))
                    }
                }
                v => v.num(),
            }
        };
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(fd(g(a, i)?, g(b, i)?, g(c, i)?));
        }
        return Ok(Value::arr(out));
    }
    let oa = Opnd::from(a, what)?;
    let ob = Opnd::from(b, what)?;
    let oc = Opnd::from(c, what)?;
    let (w, h, ch) = shape(&[&oa, &ob, &oc], what)?;
    let mut out = Image::new(w, h, ch);
    let fill = |(p, px): (usize, &mut [f32])| {
        for k in 0..ch {
            px[k] = f(oa.get(p, k), ob.get(p, k), oc.get(p, k));
        }
    };
    if w * h >= PAR_MIN {
        out.data.par_chunks_mut(ch).enumerate().for_each(fill);
    } else {
        out.data.chunks_mut(ch).enumerate().for_each(fill);
    }
    Ok(Value::img(out))
}

fn alen(v: &Value) -> usize {
    match v {
        Value::Arr(a) => a.len(),
        _ => 0,
    }
}

/// Generic n-ary broadcast for images (slower; used by less hot builtins).
pub fn mapn(args: &[&Value], what: &str, f: impl Fn(&[f32]) -> f32 + Sync + Send) -> R<Value> {
    let ops: Vec<Opnd> = args.iter().map(|v| Opnd::from(v, what)).collect::<R<_>>()?;
    if !ops.iter().any(|o| matches!(o, Opnd::I(_))) {
        let n = ops.iter().map(|o| if let Opnd::A(a) = o { a.len() } else { 0 }).max().unwrap_or(0);
        if n == 0 {
            let xs: Vec<f32> = ops.iter().map(|o| o.get(0, 0)).collect();
            return Ok(Value::Num(f(&xs) as f64));
        }
        let mut out = Vec::new();
        for k in 0..n {
            let xs: Vec<f32> = ops.iter().map(|o| o.get(0, k)).collect();
            out.push(f(&xs) as f64);
        }
        return Ok(Value::arr(out));
    }
    let refs: Vec<&Opnd> = ops.iter().collect();
    let (w, h, c) = shape(&refs, what)?;
    let mut out = Image::new(w, h, c);
    let n = ops.len();
    let fill = |(p, px): (usize, &mut [f32])| {
        let mut xs = [0f32; 8];
        for k in 0..c {
            for (j, o) in ops.iter().enumerate().take(8) {
                xs[j] = o.get(p, k);
            }
            px[k] = f(&xs[..n]);
        }
    };
    if w * h >= PAR_MIN {
        out.data.par_chunks_mut(c).enumerate().for_each(fill);
    } else {
        out.data.chunks_mut(c).enumerate().for_each(fill);
    }
    Ok(Value::img(out))
}
