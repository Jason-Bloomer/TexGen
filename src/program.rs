// Program loading, parameter setup, time-dependency analysis and the frame loop.

use crate::ast::*;
use crate::builtins;
use crate::error::{err, suggest, Error, R};
use crate::interp::{Canvas, Interp, Rng};
use crate::noise::{hash_str, mix64};
use crate::parser::parse;
use crate::presets;
use crate::value::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct Program {
    pub name: String,
    pub file: String,
    pub src: String,
    pub stmts: Vec<Stmt>,
    pub base_dir: Option<PathBuf>,
}

pub fn load(name: &str, base: Option<&Path>) -> R<Program> {
    // file path?
    let mut candidates: Vec<PathBuf> = Vec::new();
    if name.ends_with(".tex") || name.contains('/') || name.contains('\\') {
        let p = PathBuf::from(name);
        if p.is_absolute() {
            candidates.push(p);
        } else {
            if let Some(b) = base {
                candidates.push(b.join(&p));
            }
            candidates.push(p);
        }
    } else if let Some(b) = base {
        candidates.push(b.join(format!("{name}.tex")));
    }
    for c in &candidates {
        if c.is_file() {
            if c.extension().and_then(|e| e.to_str()) != Some("tex") {
                return err(format!("only .tex files can be loaded: {}", c.display()));
            }
            let src = std::fs::read_to_string(c).map_err(|e| Error::new(format!("can't read {}: {e}", c.display())))?;
            let stmts = parse(&src).map_err(|mut e| {
                e.file = Some(c.display().to_string());
                e
            })?;
            let stem = c.file_stem().and_then(|s| s.to_str()).unwrap_or("texture").to_string();
            return Ok(Program { name: stem, file: c.display().to_string(), src, stmts, base_dir: c.parent().map(|p| p.to_path_buf()) });
        }
    }
    let pname = name.trim_end_matches(".tex");
    if let Some(src) = presets::get(pname) {
        let stmts = parse(src).map_err(|mut e| {
            e.file = Some(format!("preset:{pname}"));
            e
        })?;
        return Ok(Program { name: pname.to_string(), file: format!("preset:{pname}"), src: src.to_string(), stmts, base_dir: base.map(|b| b.to_path_buf()) });
    }
    let mut e = Error::new(format!("no file or preset named '{name}'"));
    if let Some(s) = suggest(pname, presets::names()) {
        e = e.hint(format!("did you mean preset {s}? (`texgen list` shows all presets)"));
    } else {
        e = e.hint("`texgen list` shows the built-in presets");
    }
    Err(e)
}

#[derive(Clone)]
pub enum Override {
    Text(String),
    Val(Value),
}

#[derive(Clone, Default)]
pub struct RunConfig {
    pub size: Option<usize>,
    pub width: Option<usize>,
    pub height: Option<usize>,
    pub seed: Option<u64>,
    pub params: Vec<(String, Override)>,
    pub variant: Option<String>,
    pub vary: f64,
    pub frames: Option<usize>,
    pub timeout: u64,
    pub quiet: bool,
    pub profile: bool,
}

pub struct ParamInfo {
    pub name: Rc<str>,
    pub ty: Rc<str>,
    pub default: Value,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    pub choices: Option<Vec<Value>>,
    pub fixed: bool,
    pub doc: Option<Rc<str>>,
    pub value: Value,
}

pub struct Prepared {
    pub canvas: Canvas,
    pub seed: u64,
    pub params: Vec<ParamInfo>,
    pub variant: Option<String>,
    pub variants: Vec<(Rc<str>, Option<Rc<str>>)>,
    pub warnings: Vec<String>,
}

fn eval_const(it: &mut Interp, e: &Expr) -> R<Value> {
    it.eval(e)
}

pub fn prepare(prog: &Program, cfg: &RunConfig) -> R<Prepared> {
    let mut warnings = Vec::new();
    // ---- canvas
    let mut canvas = Canvas { w: 1024, h: 1024, wrap: true, frames: 1 };
    let mut seed: u64 = 1;
    {
        let mut it = Interp::new(canvas.clone(), 0);
        for s in &prog.stmts {
            match &s.kind {
                StmtKind::Canvas(args) => {
                    for (i, a) in args.iter().enumerate() {
                        let v = eval_const(&mut it, &a.value).map_err(|e| e.with_span(s.span))?;
                        let key = a.name.as_deref().unwrap_or(if i == 0 { "size" } else { "?" });
                        match key {
                            "size" => {
                                let n = v.num()? as usize;
                                canvas.w = n;
                                canvas.h = n;
                            }
                            "width" => canvas.w = v.num()? as usize,
                            "height" => canvas.h = v.num()? as usize,
                            "wrap" | "tile" | "tileable" => canvas.wrap = v.truthy()?,
                            "frames" => canvas.frames = v.num()?.max(1.0) as usize,
                            other => {
                                return Err(Error::at(format!("unknown canvas option '{other}'"), s.span)
                                    .hint("canvas options: size, width, height, wrap, frames"))
                            }
                        }
                    }
                }
                StmtKind::Seed(e) => {
                    seed = eval_const(&mut it, e).map_err(|er| er.with_span(s.span))?.num()? as u64;
                }
                _ => {}
            }
        }
    }
    if let Some(n) = cfg.size {
        canvas.w = n;
        canvas.h = n;
    }
    if let Some(w) = cfg.width {
        canvas.w = w;
    }
    if let Some(h) = cfg.height {
        canvas.h = h;
    }
    if let Some(f) = cfg.frames {
        canvas.frames = f.max(1);
    }
    if canvas.w < 8 || canvas.h < 8 || canvas.w > 16384 || canvas.h > 16384 {
        return err(format!("canvas size {}x{} out of range (8..16384)", canvas.w, canvas.h));
    }
    if canvas.frames > 1024 {
        return err("too many frames (max 1024)");
    }
    if let Some(s) = cfg.seed {
        seed = s;
    }

    // ---- params
    let mut it = Interp::new(canvas.clone(), seed);
    let mut params: Vec<ParamInfo> = Vec::new();
    let mut variants: Vec<(Rc<str>, Option<Rc<str>>, &Vec<(Rc<str>, Expr)>)> = Vec::new();
    for s in &prog.stmts {
        match &s.kind {
            StmtKind::Param(p) => {
                if params.iter().any(|q| q.name == p.name) {
                    return Err(Error::at(format!("param '{}' declared twice", p.name), s.span));
                }
                let v = it.eval(&p.default).map_err(|e| e.with_span(s.span))?;
                let (mut lo, mut hi, mut choices) = (None, None, None);
                if let Some(r) = &p.range {
                    match &r.kind {
                        ExprKind::Range(a, b) => {
                            lo = Some(it.eval(a)?.num()?);
                            hi = Some(it.eval(b)?.num()?);
                        }
                        _ => {
                            let rv = it.eval(r)?;
                            choices = Some(rv.to_list().map_err(|e| e.with_span(r.span))?);
                        }
                    }
                }
                it.globals.insert(p.name.clone(), v.clone());
                params.push(ParamInfo { name: p.name.clone(), ty: p.ty.clone(), default: v.clone(), lo, hi, choices, fixed: p.fixed, doc: p.doc.clone(), value: v });
            }
            StmtKind::Variant { name, doc, sets } => variants.push((name.clone(), doc.clone(), sets)),
            _ => {}
        }
    }
    let pindex = |params: &Vec<ParamInfo>, n: &str| params.iter().position(|p| &*p.name == n);

    // ---- variant
    let mut chosen = None;
    if let Some(vn) = &cfg.variant {
        if variants.is_empty() {
            return err(format!("{} has no variants", prog.name));
        }
        let idx = if vn == "random" {
            (Rng::new(mix64(seed ^ 0xa11a)).f64() * variants.len() as f64) as usize % variants.len()
        } else {
            match variants.iter().position(|v| &*v.0 == vn) {
                Some(i) => i,
                None => {
                    let names: Vec<&str> = variants.iter().map(|v| &*v.0).collect();
                    return Err(Error::new(format!("unknown variant '{vn}'")).hint(format!("variants: {}", names.join(", "))));
                }
            }
        };
        let (vname, _, sets) = &variants[idx];
        for (n, e) in sets.iter() {
            let i = pindex(&params, n).ok_or_else(|| {
                Error::at(format!("variant '{vname}' sets unknown param '{n}'"), e.span)
            })?;
            let v = it.eval(e)?;
            params[i].value = v.clone();
            it.globals.insert(n.clone(), v);
        }
        chosen = Some(vname.to_string());
    }

    // ---- jitter
    if cfg.vary > 0.0 {
        let mut rng = Rng::new(mix64(seed ^ 0x7a1e));
        for p in params.iter_mut() {
            if p.fixed {
                continue;
            }
            if let Value::Num(n) = p.value {
                let f = (rng.normal() * cfg.vary).exp();
                if n != 0.0 && (&*p.ty == "num" || &*p.ty == "int") {
                    p.value = Value::Num(n * f);
                }
            }
        }
    }

    // ---- CLI overrides
    for (n, ov) in &cfg.params {
        let Some(i) = pindex(&params, n) else {
            let mut e = Error::new(format!("unknown param '{n}'"));
            let names: Vec<&str> = params.iter().map(|p| &*p.name).collect();
            if let Some(s) = suggest(n, names.iter().copied()) {
                e = e.hint(format!("did you mean {s}?"));
            } else {
                e = e.hint(format!("params: {}", names.join(", ")));
            }
            return Err(e);
        };
        let v = match ov {
            Override::Val(v) => v.clone(),
            Override::Text(t) => parse_value(&mut it, t)?,
        };
        params[i].value = v;
    }

    // ---- type coercion and ranges
    for p in params.iter_mut() {
        let v = p.value.clone();
        p.value = match &*p.ty {
            "int" => Value::Num(v.num().map_err(|e| Error::new(format!("param '{}': {}", p.name, e.msg)))?.round()),
            "num" | "float" | "number" => Value::Num(v.num().map_err(|e| Error::new(format!("param '{}': {}", p.name, e.msg)))?),
            "bool" => Value::Bool(v.truthy()?),
            "str" | "string" => match v {
                Value::Str(_) => v,
                other => Value::Str(Rc::from(format!("{other}").as_str())),
            },
            "color" => {
                let a = v.to_arr().map_err(|e| Error::new(format!("param '{}': {}", p.name, e.msg)))?;
                if a.len() != 3 && a.len() != 4 {
                    return err(format!("param '{}' must be a color [r, g, b]", p.name));
                }
                Value::arr(a)
            }
            "any" => v,
            other => return err(format!("param '{}': unknown type '{other}' (num, int, bool, str, color, any)", p.name)),
        };
        if let Value::Num(n) = p.value {
            let mut m = n;
            if let Some(lo) = p.lo {
                m = m.max(lo);
            }
            if let Some(hi) = p.hi {
                m = m.min(hi);
            }
            if m != n {
                if cfg.params.iter().any(|(k, _)| **k == *p.name) {
                    warnings.push(format!("param {} = {} clamped to {} (range {}..{})", p.name, fmt_num(n), fmt_num(m), fmt_num(p.lo.unwrap_or(f64::NAN)), fmt_num(p.hi.unwrap_or(f64::NAN))));
                }
                p.value = Value::Num(if &*p.ty == "int" { m.round() } else { m });
            }
        }
        if let Some(ch) = &p.choices {
            let ok = ch.iter().any(|c| match (c, &p.value) {
                (Value::Str(a), Value::Str(b)) => a == b,
                (Value::Num(a), Value::Num(b)) => a == b,
                _ => false,
            });
            if !ok {
                let opts: Vec<String> = ch.iter().map(|c| format!("{c}")).collect();
                return err(format!("param '{}' = {} is not one of: {}", p.name, p.value, opts.join(", ")));
            }
        }
    }
    let variants = variants.into_iter().map(|(n, d, _)| (n, d)).collect();
    Ok(Prepared { canvas, seed, params, variant: chosen, variants, warnings })
}

/// Parse a CLI value: an expression, or a bare word as a string.
fn parse_value(it: &mut Interp, t: &str) -> R<Value> {
    let src = format!("__v = {t}\n");
    if let Ok(stmts) = parse(&src) {
        if let Some(Stmt { kind: StmtKind::Assign { value, .. }, .. }) = stmts.first() {
            if let Ok(v) = it.eval(value) {
                return Ok(v);
            }
        }
    }
    if t.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
        return Ok(Value::Str(Rc::from(t)));
    }
    err(format!("can't understand value '{t}' (use numbers, true/false, [r,g,b], or \"text\")"))
}

// ----------------------------------------------------------------------------- analysis

#[derive(Default, Clone)]
struct Info {
    reads: HashSet<Rc<str>>,
    writes: HashSet<Rc<str>>,
    /// names assigned in a non-top-level (closure-local) context
    locals: HashSet<Rc<str>>,
    include: bool,
}

/// Names a trailing block / lambda / function sees as its own locals.
const PRESET_LOCALS: &[&str] = &["dx", "dy", "d", "wx", "wy", "i", "col", "row"];

/// Info for a closure body: its own locals and params are not outside reads.
fn closure_info(b: &Block, params: &[Rc<str>], inf: &mut Info) {
    let mut sub = Info::default();
    block_info(b, &mut sub);
    for r in sub.reads {
        if sub.locals.contains(&r) || params.contains(&r) || PRESET_LOCALS.contains(&&*r) {
            continue;
        }
        inf.reads.insert(r);
    }
    inf.writes.extend(sub.writes);
    inf.include |= sub.include;
}

fn expr_info(e: &Expr, inf: &mut Info) {
    match &e.kind {
        ExprKind::Ident(n) => {
            inf.reads.insert(n.clone());
        }
        ExprKind::List(xs) => xs.iter().for_each(|x| expr_info(x, inf)),
        ExprKind::Rec(fs) => fs.iter().for_each(|(_, x)| expr_info(x, inf)),
        ExprKind::Comp { body, iter, cond, .. } => {
            expr_info(body, inf);
            expr_info(iter, inf);
            if let Some(c) = cond {
                expr_info(c, inf);
            }
        }
        ExprKind::Range(a, b) | ExprKind::Bin(_, a, b) | ExprKind::Index(a, b) => {
            expr_info(a, inf);
            expr_info(b, inf);
        }
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) => expr_info(a, inf),
        ExprKind::Call { callee, args, block } => {
            expr_info(callee, inf);
            if let ExprKind::Ident(n) = &callee.kind {
                if &**n == "include" {
                    inf.include = true;
                }
                // builtins that read the animation time implicitly
                if &**n == "waves" || (&**n == "voronoi" && args.iter().any(|a| a.name.as_deref() == Some("move"))) {
                    inf.reads.insert(Rc::from("t"));
                }
                if let Some(def) = builtins::get(n) {
                    let mut pos = 0;
                    for a in args {
                        let idx = match &a.name {
                            Some(nm) => def.params.iter().position(|p| builtins::spec_name(p) == &**nm),
                            None => {
                                pos += 1;
                                Some(pos - 1)
                            }
                        };
                        if let Some(i) = idx {
                            if def.params.get(i).map(|p| p.starts_with('@')).unwrap_or(false) {
                                if let ExprKind::Ident(l) | ExprKind::Str(l) = &a.value.kind {
                                    inf.writes.insert(l.clone());
                                }
                            }
                        }
                    }
                }
            }
            for a in args {
                expr_info(&a.value, inf);
            }
            if let Some(b) = block {
                closure_info(b, &[], inf);
            }
        }
        ExprKind::Lambda { body, params } => {
            let names: Vec<Rc<str>> = params.iter().map(|p| p.name.clone()).collect();
            closure_info(body, &names, inf);
            for p in params.iter() {
                if let Some(d) = &p.default {
                    expr_info(d, inf);
                }
            }
        }
        ExprKind::If { cond, then, els } => {
            expr_info(cond, inf);
            block_info(then, inf);
            if let Some(b) = els {
                block_info(b, inf);
            }
        }
        ExprKind::Block(b) => block_info(b, inf),
        _ => {}
    }
}

fn block_info(b: &Block, inf: &mut Info) {
    for s in &b.stmts {
        stmt_info(s, inf, false);
    }
}

fn stmt_info(s: &Stmt, inf: &mut Info, top: bool) {
    match &s.kind {
        StmtKind::Expr(e) => expr_info(e, inf),
        StmtKind::Assign { target, value, op } => {
            expr_info(value, inf);
            match target {
                Target::Name(n) => {
                    if top {
                        inf.writes.insert(n.clone());
                    } else {
                        inf.locals.insert(n.clone());
                    }
                    if op.is_some() {
                        inf.reads.insert(n.clone());
                    }
                }
                Target::Index(b, i) => {
                    expr_info(b, inf);
                    expr_info(i, inf);
                    if let ExprKind::Ident(n) = &b.kind {
                        if top {
                            inf.writes.insert(n.clone());
                        } else {
                            inf.locals.insert(n.clone());
                        }
                    }
                }
            }
        }
        StmtKind::Layer { name, value } => {
            inf.writes.insert(name.clone());
            if let Some(v) = value {
                expr_info(v, inf);
            }
        }
        StmtKind::Out { value, opts, .. } => {
            expr_info(value, inf);
            opts.iter().for_each(|a| expr_info(&a.value, inf));
        }
        StmtKind::Fn { body, params, name } => {
            let names: Vec<Rc<str>> = params.iter().map(|p| p.name.clone()).collect();
            closure_info(body, &names, inf);
            if !top {
                inf.locals.insert(name.clone());
            }
        }
        StmtKind::If { cond, then, els } => {
            expr_info(cond, inf);
            for st in &then.stmts {
                stmt_info(st, inf, top);
            }
            if let Some(b) = els {
                for st in &b.stmts {
                    stmt_info(st, inf, top);
                }
            }
        }
        StmtKind::For { var, var2, iter, body } => {
            expr_info(iter, inf);
            if top {
                inf.writes.insert(var.clone());
                if let Some(v2) = var2 {
                    inf.writes.insert(v2.clone());
                }
            } else {
                inf.locals.insert(var.clone());
                if let Some(v2) = var2 {
                    inf.locals.insert(v2.clone());
                }
            }
            for st in &body.stmts {
                stmt_info(st, inf, top);
            }
        }
        StmtKind::Return(Some(e)) => expr_info(e, inf),
        _ => {}
    }
}

/// Which top-level statements must re-run on every frame.
fn time_dependent(stmts: &[Stmt], animated: bool) -> Vec<bool> {
    // function summaries
    let mut fns: HashMap<Rc<str>, Info> = HashMap::new();
    for s in stmts {
        if let StmtKind::Fn { name, body, params } = &s.kind {
            let mut inf = Info::default();
            let names: Vec<Rc<str>> = params.iter().map(|p| p.name.clone()).collect();
            closure_info(body, &names, &mut inf);
            fns.insert(name.clone(), inf);
        }
    }
    // transitive closure over function calls
    loop {
        let mut changed = false;
        let names: Vec<Rc<str>> = fns.keys().cloned().collect();
        for n in &names {
            let reads: Vec<Rc<str>> = fns[n].reads.iter().cloned().collect();
            for r in reads {
                if &r != n {
                    if let Some(other) = fns.get(&r).cloned() {
                        let me = fns.get_mut(n).unwrap();
                        for x in other.reads {
                            changed |= me.reads.insert(x);
                        }
                        for x in other.writes {
                            changed |= me.writes.insert(x);
                        }
                        if other.include && !me.include {
                            me.include = true;
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    let infos: Vec<Info> = stmts
        .iter()
        .map(|s| {
            let mut inf = Info::default();
            stmt_info(s, &mut inf, true);
            let reads: Vec<Rc<str>> = inf.reads.iter().cloned().collect();
            for r in reads {
                if let Some(f) = fns.get(&r) {
                    inf.reads.extend(f.reads.iter().cloned());
                    inf.writes.extend(f.writes.iter().cloned());
                    inf.include |= f.include;
                }
            }
            inf
        })
        .collect();
    let mut td = vec![false; stmts.len()];
    let mut names: HashSet<Rc<str>> = ["t", "frame"].iter().map(|s| Rc::from(*s)).collect();
    loop {
        let mut changed = false;
        for (i, inf) in infos.iter().enumerate() {
            if matches!(stmts[i].kind, StmtKind::Fn { .. } | StmtKind::Param(_) | StmtKind::Canvas(_) | StmtKind::Seed(_) | StmtKind::Variant { .. }) {
                continue;
            }
            if !td[i] && ((inf.include && animated) || inf.reads.iter().any(|r| names.contains(r)) || inf.writes.iter().any(|w| names.contains(w))) {
                td[i] = true;
                changed = true;
            }
            if td[i] {
                for w in &inf.writes {
                    changed |= names.insert(w.clone());
                }
            }
        }
        if !changed {
            break;
        }
    }
    td
}

fn stmt_key(s: &Stmt, counts: &mut HashMap<String, usize>) -> u64 {
    let base = match &s.kind {
        StmtKind::Assign { target: Target::Name(n), .. } => format!("a:{n}"),
        StmtKind::Layer { name, .. } => format!("l:{name}"),
        StmtKind::Out { name, .. } => format!("o:{name}"),
        _ => format!("s:{}", s.text),
    };
    let c = counts.entry(base.clone()).or_insert(0);
    let k = format!("{base}#{c}");
    *c += 1;
    hash_str(&k)
}

// ----------------------------------------------------------------------------- run

pub struct OutSeries {
    pub name: Rc<str>,
    pub frames: Vec<Value>,
    pub opts: Vec<(Rc<str>, Value)>,
}

pub struct RunResult {
    pub outs: Vec<OutSeries>,
    pub canvas: Canvas,
    pub elapsed: Duration,
    pub profile: Vec<(String, Duration, usize)>,
    pub td_count: usize,
}

pub fn bind_params(it: &mut Interp, prep: &Prepared) {
    for p in &prep.params {
        it.globals.insert(p.name.clone(), p.value.clone());
    }
}

pub fn run(prog: &Program, prep: &Prepared, cfg: &RunConfig) -> R<RunResult> {
    let start = Instant::now();
    let canvas = prep.canvas.clone();
    let mut it = Interp::new(canvas.clone(), prep.seed);
    it.timeout = Duration::from_secs(if cfg.timeout == 0 { 600 } else { cfg.timeout });
    it.base_dir = prog.base_dir.clone();
    it.quiet = cfg.quiet;
    bind_params(&mut it, prep);
    let stmts = &prog.stmts;
    let mut counts = HashMap::new();
    let keys: Vec<u64> = stmts.iter().map(|s| stmt_key(s, &mut counts)).collect();
    // hoist function definitions
    for s in stmts {
        if let StmtKind::Fn { .. } = s.kind {
            it.exec(s)?;
        }
    }
    let animated = canvas.frames > 1;
    let td = if animated { time_dependent(stmts, true) } else { vec![false; stmts.len()] };
    let mut prof: Vec<(Duration, usize)> = vec![(Duration::ZERO, 0); stmts.len()];
    let mut series: Vec<OutSeries> = Vec::new();
    for f in 0..canvas.frames {
        it.frame = f;
        it.t = f as f64 / canvas.frames as f64;
        for (i, s) in stmts.iter().enumerate() {
            if matches!(s.kind, StmtKind::Fn { .. } | StmtKind::Param(_) | StmtKind::Canvas(_) | StmtKind::Seed(_) | StmtKind::Variant { .. }) {
                continue;
            }
            if f > 0 && !td[i] {
                continue;
            }
            it.rng = Rng::new(mix64(prep.seed ^ keys[i]));
            let t0 = Instant::now();
            match it.exec(s)? {
                crate::interp::Flow::Normal(_) => {}
                _ => return Err(Error::at("return/break/continue outside of a function or loop", s.span)),
            }
            if cfg.profile {
                prof[i].0 += t0.elapsed();
                prof[i].1 += 1;
            }
        }
        for (name, ov) in &it.outs {
            match series.iter_mut().find(|s| &s.name == name) {
                Some(sr) => {
                    sr.frames.push(ov.value.clone());
                    sr.opts = ov.opts.clone();
                }
                None => {
                    if f > 0 {
                        return err(format!("out '{name}' appeared only after frame 0; declare outs unconditionally"));
                    }
                    series.push(OutSeries { name: name.clone(), frames: vec![ov.value.clone()], opts: ov.opts.clone() });
                }
            }
        }
        if !cfg.quiet && animated && canvas.frames >= 8 && std::io::IsTerminal::is_terminal(&std::io::stderr()) {
            eprint!("\rframe {}/{}", f + 1, canvas.frames);
        }
    }
    if !cfg.quiet && animated && canvas.frames >= 8 && std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        eprintln!();
    }
    if series.is_empty() {
        return err("the program produced no outputs").map_err(|e: Error| e.hint("add a line like: out height = h"));
    }
    let mut profile: Vec<(String, Duration, usize)> = stmts
        .iter()
        .enumerate()
        .filter(|(i, _)| prof[*i].1 > 0)
        .map(|(i, s)| (format!("line {}: {}", s.span.line, truncate(&s.text, 60)), prof[i].0, prof[i].1))
        .collect();
    profile.sort_by(|a, b| b.1.cmp(&a.1));
    Ok(RunResult { outs: series, canvas, elapsed: start.elapsed(), profile, td_count: td.iter().filter(|x| **x).count() })
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>())
    }
}

/// include("name", {params}) from inside a program.
pub fn include(it: &mut Interp, name: &str, overrides: Vec<(String, Value)>, variant: Option<String>, seed: Option<u64>) -> R<Value> {
    if it.include_depth >= 4 {
        return err("include nesting too deep (max 4)");
    }
    let prog = load(name, it.base_dir.as_deref())?;
    let cfg = RunConfig {
        size: None,
        width: Some(it.canvas.w),
        height: Some(it.canvas.h),
        seed: Some(seed.unwrap_or_else(|| mix64(it.seed ^ hash_str(name)))),
        params: overrides.into_iter().map(|(k, v)| (k, Override::Val(v))).collect(),
        variant,
        vary: 0.0,
        frames: Some(it.canvas.frames),
        timeout: 0,
        quiet: true,
        profile: false,
    };
    let mut prep = prepare(&prog, &cfg).map_err(|e| Error::new(format!("in include(\"{name}\"): {}", e)))?;
    prep.canvas.wrap = it.canvas.wrap;
    let mut sub = Interp::new(prep.canvas.clone(), prep.seed);
    sub.t = it.t;
    sub.frame = it.frame;
    sub.timeout = it.timeout.saturating_sub(it.start.elapsed());
    sub.include_depth = it.include_depth + 1;
    sub.base_dir = prog.base_dir.clone();
    sub.quiet = true;
    bind_params(&mut sub, &prep);
    let mut counts = HashMap::new();
    for s in &prog.stmts {
        if let StmtKind::Fn { .. } = s.kind {
            sub.exec(s).map_err(|e| Error::new(format!("in include(\"{name}\"): {}", e)))?;
        }
    }
    for s in &prog.stmts {
        let k = stmt_key(s, &mut counts);
        if matches!(s.kind, StmtKind::Fn { .. } | StmtKind::Param(_) | StmtKind::Canvas(_) | StmtKind::Seed(_) | StmtKind::Variant { .. }) {
            continue;
        }
        sub.rng = Rng::new(mix64(prep.seed ^ k));
        sub.exec(s).map_err(|e| Error::new(format!("in include(\"{name}\"): {}", e)))?;
    }
    let mut r = Rec::default();
    for (n, ov) in sub.outs {
        r.set(&n, ov.value);
    }
    Ok(Value::Rec(Rc::new(r)))
}
