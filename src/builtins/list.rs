use super::{def, Args, BuiltinDef};
use crate::error::{err, R};
use crate::interp::Interp;
use crate::value::*;
use std::rc::Rc;

fn f_range(_: &mut Interp, a: &mut Args) -> R<Value> {
    let (lo, hi) = match a.v(1) {
        None => (0, a.int(0, 0)?),
        Some(_) => (a.int(0, 0)?, a.int(1, 0)?),
    };
    Ok(Value::Range(lo, hi.max(lo)))
}

fn f_len(_: &mut Interp, a: &mut Args) -> R<Value> {
    Ok(Value::Num(match a.req(0)? {
        Value::Arr(x) => x.len(),
        Value::List(x) => x.len(),
        Value::Str(s) => s.chars().count(),
        Value::Range(lo, hi) => (hi - lo).max(0) as usize,
        Value::Rec(r) => r.keys.len(),
        v => return err(format!("len() of {}", v.describe())),
    } as f64))
}

fn f_sum(_: &mut Interp, a: &mut Args) -> R<Value> {
    match a.req(0)? {
        Value::Img(i) => Ok(Value::Num(i.mean() * i.data.len() as f64)),
        v => Ok(Value::Num(v.to_arr()?.iter().sum())),
    }
}

fn f_cumsum(_: &mut Interp, a: &mut Args) -> R<Value> {
    let x = a.req(0)?.to_arr()?;
    let mut acc = 0.0;
    Ok(Value::arr(x.iter().map(|v| {
        acc += v;
        acc
    }).collect()))
}

fn f_sort(_: &mut Interp, a: &mut Args) -> R<Value> {
    let mut x = a.req(0)?.to_arr()?;
    x.sort_by(|p, q| p.partial_cmp(q).unwrap_or(std::cmp::Ordering::Equal));
    Ok(Value::arr(x))
}

fn f_reverse(_: &mut Interp, a: &mut Args) -> R<Value> {
    let mut l = a.req(0)?.to_list()?;
    l.reverse();
    Ok(Value::normalize_list(l))
}

fn f_push(_: &mut Interp, a: &mut Args) -> R<Value> {
    let mut l = a.req(0)?.to_list()?;
    l.push(a.req(1)?.clone());
    Ok(Value::normalize_list(l))
}

fn f_concat(_: &mut Interp, a: &mut Args) -> R<Value> {
    let mut l = a.req(0)?.to_list()?;
    l.extend(a.req(1)?.to_list()?);
    Ok(Value::normalize_list(l))
}

fn f_slice(_: &mut Interp, a: &mut Args) -> R<Value> {
    let l = a.req(0)?.to_list()?;
    let n = l.len() as i64;
    let fix = |i: i64| if i < 0 { (i + n).max(0) } else { i.min(n) } as usize;
    let lo = fix(a.int(1, 0)?);
    let hi = fix(a.int(2, n)?);
    Ok(Value::normalize_list(if lo < hi { l[lo..hi].to_vec() } else { vec![] }))
}

fn interp1(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    let n = xs.len();
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    // binary search
    let (mut lo, mut hi) = (0usize, n - 1);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if xs[mid] <= x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let d = xs[hi] - xs[lo];
    if d <= 0.0 {
        return ys[hi];
    }
    ys[lo] + (ys[hi] - ys[lo]) * (x - xs[lo]) / d
}

fn f_interp(_: &mut Interp, a: &mut Args) -> R<Value> {
    let xs = a.req(1)?.to_arr()?;
    let ys = a.req(2)?.to_arr()?;
    if xs.len() != ys.len() || xs.is_empty() {
        return err("interp(x, xs, ys): xs and ys need the same non-zero length");
    }
    let (xs2, ys2) = (xs.clone(), ys.clone());
    map1f(a.req(0)?, "interp", move |v| interp1(v as f64, &xs, &ys) as f32, move |v| interp1(v, &xs2, &ys2))
}

fn f_conv(_: &mut Interp, a: &mut Args) -> R<Value> {
    let x = a.req(0)?.to_arr()?;
    let k = a.req(1)?.to_arr()?;
    let wrap = a.flag(2, true)?;
    let n = x.len() as i64;
    let r = (k.len() / 2) as i64;
    let out = (0..n)
        .map(|i| {
            let mut s = 0.0;
            for (j, kv) in k.iter().enumerate() {
                let idx = i + j as i64 - r;
                let v = if wrap { x[idx.rem_euclid(n) as usize] } else if idx < 0 || idx >= n { 0.0 } else { x[idx as usize] };
                s += kv * v;
            }
            s
        })
        .collect();
    Ok(Value::arr(out))
}

fn f_keys(_: &mut Interp, a: &mut Args) -> R<Value> {
    match a.req(0)? {
        Value::Rec(r) => Ok(Value::List(Rc::new(r.keys.iter().map(|k| Value::Str(k.clone())).collect()))),
        v => err(format!("keys() needs a record, got {}", v.describe())),
    }
}

fn f_has(_: &mut Interp, a: &mut Args) -> R<Value> {
    match (a.req(0)?, a.req(1)?) {
        (Value::Rec(r), Value::Str(k)) => Ok(Value::Bool(r.get(k).is_some())),
        _ => err("has(record, \"field\")"),
    }
}

fn f_include(it: &mut Interp, a: &mut Args) -> R<Value> {
    let name = a.str(0, "")?;
    let mut overrides: Vec<(String, Value)> = Vec::new();
    if let Some(Value::Rec(r)) = a.v(1) {
        for (k, v) in r.keys.iter().zip(r.vals.iter()) {
            overrides.push((k.to_string(), v.clone()));
        }
    } else if let Some(v) = a.v(1) {
        return err(format!("include params must be a record like {{rings: 30}}, got {}", v.describe()));
    }
    let variant = a.v(2).map(|v| format!("{v}"));
    let seed = match a.v(3) {
        Some(v) => Some(v.num()? as u64),
        None => None,
    };
    crate::program::include(it, &name, overrides, variant, seed)
}

pub const DEFS: &[BuiltinDef] = &[
    def!("range", ["a", "b"], "list", "range(n) = 0..n, range(a, b) = a..b (b exclusive); same as a..b", f_range),
    def!("len", ["v"], "list", "length of a list/array/string/range", f_len),
    def!("sum", ["v"], "list", "sum of an array (or all pixels of an image)", f_sum),
    def!("cumsum", ["v"], "list", "running sum of an array", f_cumsum),
    def!("sort", ["v"], "list", "sorted copy of a numeric array", f_sort),
    def!("reverse", ["v"], "list", "reversed copy", f_reverse),
    def!("push", ["list", "item"], "list", "copy of list with item appended", f_push),
    def!("concat", ["a", "b"], "list", "join two lists", f_concat),
    def!("slice", ["list", "from=0", "to=len"], "list", "sub-list [from, to) (negative counts from the end)", f_slice),
    def!("interp", ["x", "xs", "ys"], "list", "piecewise-linear lookup of x (number/array/image) in the table xs -> ys (like numpy.interp)", f_interp),
    def!("conv", ["arr", "kernel", "wrap=true"], "list", "convolve an array with a kernel (e.g. moving average)", f_conv),
    def!("keys", ["rec"], "list", "field names of a record", f_keys),
    def!("has", ["rec", "field"], "list", "true if the record has the field", f_has),
    def!("include", ["name", "params", "variant", "seed"], "misc",
        "run another preset/file on this canvas and return a record of its outs (raw values), e.g. include(\"dirt\", {moisture: 0.8}).height", f_include),
];
