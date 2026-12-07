use crate::ast::*;
use crate::builtins::{self, Args, BuiltinDef};
use crate::error::{err, suggest, Error, Span, R};
use crate::image::Image;
use crate::noise::{hash_str, mix64};
use crate::value::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct Rng(pub u64);
impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(mix64(seed ^ 0x2545f4914f6cdd1d))
    }
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        mix64(self.0)
    }
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn normal(&mut self) -> f64 {
        let u1 = self.f64().max(1e-300);
        let u2 = self.f64();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

#[derive(Clone, Debug)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub wrap: bool,
    pub frames: usize,
}

pub struct StampCtx {
    pub x0: isize,
    pub y0: isize,
    pub ww: usize,
    pub wh: usize,
    pub xs: Rc<Image>,
    pub ys: Rc<Image>,
}

pub struct Frame {
    pub vars: HashMap<Rc<str>, Value>,
    pub env: Option<Rc<HashMap<Rc<str>, Value>>>,
}

pub enum Flow {
    Normal(Value),
    Return(Value),
    Break,
    Continue,
}

pub struct OutVal {
    pub value: Value,
    pub opts: Vec<(Rc<str>, Value)>,
    pub span: Span,
}

pub struct Interp {
    pub canvas: Canvas,
    pub globals: HashMap<Rc<str>, Value>,
    pub layers: HashMap<Rc<str>, Rc<Image>>,
    pub frames: Vec<Frame>,
    pub rng: Rng,
    pub seed: u64,
    pub t: f64,
    pub frame: usize,
    pub steps: u64,
    pub start: Instant,
    pub timeout: Duration,
    pub depth: usize,
    pub stamp: Vec<StampCtx>,
    pub outs: Vec<(Rc<str>, OutVal)>,
    pub base_dir: Option<PathBuf>,
    pub include_depth: usize,
    pub quiet: bool,
    coord: Option<(Rc<Image>, Rc<Image>)>,
}

const RESERVED: &[&str] = &["x", "y", "t", "frame", "frames", "W", "H", "px", "aspect", "wrap"];

impl Interp {
    pub fn new(canvas: Canvas, seed: u64) -> Interp {
        Interp {
            canvas,
            globals: HashMap::new(),
            layers: HashMap::new(),
            frames: Vec::new(),
            rng: Rng::new(seed),
            seed,
            t: 0.0,
            frame: 0,
            steps: 0,
            start: Instant::now(),
            timeout: Duration::from_secs(600),
            depth: 0,
            stamp: Vec::new(),
            outs: Vec::new(),
            base_dir: None,
            include_depth: 0,
            quiet: false,
            coord: None,
        }
    }

    pub fn px(&self) -> f64 {
        1.0 / self.canvas.w as f64
    }

    /// x, y coordinate images (tile coords, pixel centers) for the current context.
    pub fn coords(&mut self) -> (Rc<Image>, Rc<Image>) {
        if let Some(s) = self.stamp.last() {
            return (s.xs.clone(), s.ys.clone());
        }
        if self.coord.is_none() {
            let (w, h) = (self.canvas.w, self.canvas.h);
            let xs = Image::from_fn(w, h, |x, _| (x as f32 + 0.5) / w as f32);
            let ys = Image::from_fn(w, h, |_, y| (y as f32 + 0.5) / h as f32);
            self.coord = Some((Rc::new(xs), Rc::new(ys)));
        }
        let c = self.coord.as_ref().unwrap();
        (c.0.clone(), c.1.clone())
    }

    /// Current image size for "full field" creation (canvas or stamp window).
    pub fn field_size(&self) -> (usize, usize) {
        match self.stamp.last() {
            Some(s) => (s.ww, s.wh),
            None => (self.canvas.w, self.canvas.h),
        }
    }

    pub fn tick(&mut self) -> R<()> {
        self.steps += 1;
        if self.steps & 4095 == 0 && self.start.elapsed() > self.timeout {
            return err(format!("time limit of {}s exceeded", self.timeout.as_secs()))
                .map_err(|e: Error| e.hint("raise it with --timeout, lower --size, or reduce loop counts"));
        }
        Ok(())
    }

    // --------------------------------------------------------------------- names

    fn lookup_var(&self, name: &str) -> Option<Value> {
        if let Some(f) = self.frames.last() {
            if let Some(v) = f.vars.get(name) {
                return Some(v.clone());
            }
            if let Some(env) = &f.env {
                if let Some(v) = env.get(name) {
                    return Some(v.clone());
                }
            }
        }
        if let Some(v) = self.globals.get(name) {
            return Some(v.clone());
        }
        if let Some(l) = self.layers.get(name) {
            return Some(Value::Img(l.clone()));
        }
        None
    }

    pub fn lookup(&mut self, name: &str, span: Span) -> R<Value> {
        if let Some(v) = self.lookup_var(name) {
            return Ok(v);
        }
        let v = match name {
            "x" => Value::Img(self.coords().0),
            "y" => Value::Img(self.coords().1),
            "t" => Value::Num(self.t),
            "frame" => Value::Num(self.frame as f64),
            "frames" => Value::Num(self.canvas.frames as f64),
            "pi" => Value::Num(std::f64::consts::PI),
            "tau" => Value::Num(std::f64::consts::TAU),
            "W" => Value::Num(self.canvas.w as f64),
            "H" => Value::Num(self.canvas.h as f64),
            "px" => Value::Num(self.px()),
            "aspect" => Value::Num(self.canvas.h as f64 / self.canvas.w as f64),
            "wrap" => Value::Bool(self.canvas.wrap),
            _ => match builtins::get(name) {
                Some(b) => Value::Builtin(b),
                None => return Err(self.unknown(name, span)),
            },
        };
        Ok(v)
    }

    fn unknown(&self, name: &str, span: Span) -> Error {
        let mut cands: Vec<&str> = Vec::new();
        if let Some(f) = self.frames.last() {
            cands.extend(f.vars.keys().map(|k| &**k));
            if let Some(env) = &f.env {
                cands.extend(env.keys().map(|k| &**k));
            }
        }
        cands.extend(self.globals.keys().map(|k| &**k));
        cands.extend(self.layers.keys().map(|k| &**k));
        cands.extend(RESERVED.iter().copied());
        cands.extend(builtins::names());
        let mut e = Error::at(format!("unknown name '{name}'"), span);
        if let Some(s) = suggest(name, cands) {
            e = e.hint(format!("did you mean {s}?"));
        } else {
            e = e.hint("assign a variable before using it; `texgen doc` lists built-in functions and names");
        }
        e
    }

    pub fn assign(&mut self, name: &Rc<str>, v: Value, span: Span) -> R<()> {
        if RESERVED.contains(&&**name) {
            return Err(Error::at(format!("'{name}' is a built-in name and can't be assigned"), span));
        }
        if self.layers.contains_key(name) {
            let img = self.to_layer_image(&v, name).map_err(|e| e.with_span(span))?;
            self.layers.insert(name.clone(), Rc::new(img));
            return Ok(());
        }
        if let Some(f) = self.frames.last_mut() {
            f.vars.insert(name.clone(), v);
            return Ok(());
        }
        self.globals.insert(name.clone(), v);
        Ok(())
    }

    pub fn to_layer_image(&self, v: &Value, name: &str) -> R<Image> {
        let (w, h) = (self.canvas.w, self.canvas.h);
        match v {
            Value::Num(n) => Ok(Image::filled(w, h, 1, &[*n as f32])),
            Value::Bool(b) => Ok(Image::filled(w, h, 1, &[*b as i32 as f32])),
            Value::Arr(a) => {
                if a.is_empty() || a.len() > 4 {
                    return err(format!("layer '{name}': array must have 1-4 channels"));
                }
                let vals: Vec<f32> = a.iter().map(|&x| x as f32).collect();
                Ok(Image::filled(w, h, a.len(), &vals))
            }
            Value::Img(i) => {
                if i.w != w || i.h != h {
                    return err(format!("layer '{name}' must be canvas sized ({w}x{h}), got {}x{}", i.w, i.h));
                }
                Ok((**i).clone())
            }
            v => err(format!("layer '{name}' can't hold {}", v.describe())),
        }
    }

    /// Snapshot of the current local scope (for closures).
    fn capture(&self) -> Option<Rc<HashMap<Rc<str>, Value>>> {
        let f = self.frames.last()?;
        let mut m: HashMap<Rc<str>, Value> = match &f.env {
            Some(e) => (**e).clone(),
            None => HashMap::new(),
        };
        for (k, v) in &f.vars {
            m.insert(k.clone(), v.clone());
        }
        Some(Rc::new(m))
    }

    pub fn make_closure(&self, name: &str, params: Rc<Vec<FnParam>>, body: Rc<Block>) -> Rc<Closure> {
        Rc::new(Closure { name: Rc::from(name), params, body, env: self.capture() })
    }

    // --------------------------------------------------------------------- statements

    pub fn exec_block(&mut self, b: &Block) -> R<Flow> {
        let mut last = Value::None;
        for s in &b.stmts {
            match self.exec(s)? {
                Flow::Normal(v) => last = v,
                other => return Ok(other),
            }
        }
        Ok(Flow::Normal(last))
    }

    pub fn exec(&mut self, s: &Stmt) -> R<Flow> {
        self.tick()?;
        let r = self.exec_inner(s);
        r.map_err(|e| e.with_span(s.span))
    }

    fn exec_inner(&mut self, s: &Stmt) -> R<Flow> {
        match &s.kind {
            StmtKind::Expr(e) => Ok(Flow::Normal(self.eval(e)?)),
            StmtKind::Assign { target, op, value } => {
                let rhs = self.eval(value)?;
                match target {
                    Target::Name(n) => {
                        let v = match op {
                            Some(o) => {
                                let cur = self.lookup(n, s.span)?;
                                self.binop(*o, &cur, &rhs).map_err(|e| e.with_span(value.span))?
                            }
                            None => rhs,
                        };
                        self.assign(n, v, s.span)?;
                    }
                    Target::Index(base, idx) => {
                        let ExprKind::Ident(n) = &base.kind else {
                            return Err(Error::at("can only assign into a named list, e.g. a[i] = v", s.span));
                        };
                        let iv = self.eval(idx)?;
                        let cur = self.lookup(n, s.span)?;
                        let newv = match (cur, &iv) {
                            (Value::Arr(a), Value::Num(i)) => {
                                let mut a = (*a).clone();
                                let i = norm_index(*i, a.len())?;
                                let old = Value::Num(a[i]);
                                let v = match op { Some(o) => self.binop(*o, &old, &rhs)?, None => rhs };
                                match v {
                                    Value::Num(x) => {
                                        a[i] = x;
                                        Value::arr(a)
                                    }
                                    other => {
                                        let mut l: Vec<Value> = a.iter().map(|&x| Value::Num(x)).collect();
                                        l[i] = other;
                                        Value::List(Rc::new(l))
                                    }
                                }
                            }
                            (Value::List(l), Value::Num(i)) => {
                                let mut l = (*l).clone();
                                let i = norm_index(*i, l.len())?;
                                let v = match op { Some(o) => self.binop(*o, &l[i], &rhs)?, None => rhs };
                                l[i] = v;
                                Value::normalize_list(l)
                            }
                            (Value::Rec(r), Value::Str(k)) => {
                                let mut r = (*r).clone();
                                let v = match op {
                                    Some(o) => {
                                        let old = r.get(k).cloned().unwrap_or(Value::Num(0.0));
                                        self.binop(*o, &old, &rhs)?
                                    }
                                    None => rhs,
                                };
                                r.set(k, v);
                                Value::Rec(Rc::new(r))
                            }
                            (c, i) => return err(format!("can't index-assign {} with {}", c.describe(), i.describe())),
                        };
                        self.assign(n, newv, s.span)?;
                    }
                }
                Ok(Flow::Normal(Value::None))
            }
            StmtKind::Layer { name, value } => {
                if RESERVED.contains(&&**name) {
                    return err(format!("'{name}' is a built-in name and can't be a layer name"));
                }
                if self.globals.contains_key(name) {
                    return err(format!("'{name}' is already a variable; pick another layer name"));
                }
                let v = match value {
                    Some(e) => self.eval(e)?,
                    None => Value::Num(0.0),
                };
                let img = self.to_layer_image(&v, name)?;
                self.layers.insert(name.clone(), Rc::new(img));
                Ok(Flow::Normal(Value::None))
            }
            StmtKind::Out { name, value, opts } => {
                let v = self.eval(value)?;
                match &v {
                    Value::Img(i) if i.w == self.canvas.w && i.h == self.canvas.h => {}
                    Value::Num(_) | Value::Arr(_) => {}
                    other => return err(format!("out '{name}' must be a canvas-sized image, got {}", other.describe())),
                }
                let mut ov = Vec::new();
                for a in opts {
                    ov.push((a.name.clone().unwrap(), self.eval(&a.value)?));
                }
                let o = OutVal { value: v, opts: ov, span: s.span };
                if let Some(slot) = self.outs.iter_mut().find(|(n, _)| n == name) {
                    slot.1 = o;
                } else {
                    self.outs.push((name.clone(), o));
                }
                Ok(Flow::Normal(Value::None))
            }
            StmtKind::Fn { name, params, body } => {
                let c = self.make_closure(name, params.clone(), body.clone());
                if self.frames.is_empty() {
                    if RESERVED.contains(&&**name) {
                        return err(format!("'{name}' is a built-in name; pick another function name"));
                    }
                    self.globals.insert(name.clone(), Value::Func(c));
                } else {
                    self.frames.last_mut().unwrap().vars.insert(name.clone(), Value::Func(c));
                }
                Ok(Flow::Normal(Value::None))
            }
            StmtKind::If { cond, then, els } => {
                let c = self.eval(cond)?.truthy().map_err(|e| e.with_span(cond.span))?;
                if c {
                    self.exec_block(then)
                } else if let Some(b) = els {
                    self.exec_block(b)
                } else {
                    Ok(Flow::Normal(Value::None))
                }
            }
            StmtKind::For { var, var2, iter, body } => {
                let it = self.eval(iter)?;
                let items: Vec<Value> = match &it {
                    Value::Range(a, b) => {
                        if b - a > 10_000_000 {
                            return err("loop range too large (max 10,000,000)");
                        }
                        (*a..*b).map(|i| Value::Num(i as f64)).collect()
                    }
                    Value::Num(n) => (0..(*n as i64)).map(|i| Value::Num(i as f64)).collect(),
                    v => v.to_list().map_err(|e| e.with_span(iter.span))?,
                };
                for (i, item) in items.into_iter().enumerate() {
                    self.tick()?;
                    match var2 {
                        Some(v2) => {
                            self.assign(var, Value::Num(i as f64), s.span)?;
                            self.assign(v2, item, s.span)?;
                        }
                        None => self.assign(var, item, s.span)?,
                    }
                    match self.exec_block(body)? {
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        _ => {}
                    }
                }
                Ok(Flow::Normal(Value::None))
            }
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(e)?,
                    None => Value::None,
                };
                Ok(Flow::Return(v))
            }
            StmtKind::Break => Ok(Flow::Break),
            StmtKind::Continue => Ok(Flow::Continue),
            // handled during setup
            StmtKind::Param(_) | StmtKind::Canvas(_) | StmtKind::Seed(_) | StmtKind::Variant { .. } => Ok(Flow::Normal(Value::None)),
        }
    }

    // --------------------------------------------------------------------- expressions

    pub fn eval(&mut self, e: &Expr) -> R<Value> {
        self.tick()?;
        let r = self.eval_inner(e);
        r.map_err(|er| er.with_span(e.span))
    }

    fn eval_inner(&mut self, e: &Expr) -> R<Value> {
        Ok(match &e.kind {
            ExprKind::Num(n) => Value::Num(*n),
            ExprKind::Px(n) => Value::Num(*n * self.px()),
            ExprKind::Str(s) => Value::Str(s.clone()),
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::None => Value::None,
            ExprKind::Ident(n) => self.lookup(n, e.span)?,
            ExprKind::List(items) => {
                let mut v = Vec::with_capacity(items.len());
                for it in items {
                    v.push(self.eval(it)?);
                }
                Value::normalize_list(v)
            }
            ExprKind::Rec(fields) => {
                let mut r = Rec::default();
                for (k, ex) in fields {
                    let v = self.eval(ex)?;
                    r.set(k, v);
                }
                Value::Rec(Rc::new(r))
            }
            ExprKind::Comp { body, var, iter, cond } => {
                let it = self.eval(iter)?;
                let items = match &it {
                    Value::Num(n) => (0..(*n as i64)).map(|i| Value::Num(i as f64)).collect(),
                    v => v.to_list()?,
                };
                if items.len() > 10_000_000 {
                    return err("list too large");
                }
                let saved = self.lookup_var(var);
                let mut out = Vec::with_capacity(items.len());
                let mut res = Ok(());
                for item in items {
                    if let Err(er) = self.assign(var, item, e.span) {
                        res = Err(er);
                        break;
                    }
                    if let Some(c) = cond {
                        match self.eval(c).and_then(|v| v.truthy()) {
                            Ok(true) => {}
                            Ok(false) => continue,
                            Err(er) => {
                                res = Err(er);
                                break;
                            }
                        }
                    }
                    match self.eval(body) {
                        Ok(v) => out.push(v),
                        Err(er) => {
                            res = Err(er);
                            break;
                        }
                    }
                }
                // restore loop variable
                match saved {
                    Some(v) => {
                        let _ = self.assign(var, v, e.span);
                    }
                    None => {
                        if let Some(f) = self.frames.last_mut() {
                            f.vars.remove(var);
                        } else {
                            self.globals.remove(var);
                        }
                    }
                }
                res?;
                Value::normalize_list(out)
            }
            ExprKind::Range(a, b) => {
                let a = self.eval(a)?.num()?;
                let b = self.eval(b)?.num()?;
                Value::Range(a.round() as i64, b.round() as i64)
            }
            ExprKind::Unary(op, x) => {
                let v = self.eval(x)?;
                match op {
                    UnOp::Neg => map1f(&v, "negation", |a| -a, |a| -a)?,
                    UnOp::Not => match v {
                        Value::Img(_) | Value::Arr(_) => map1f(&v, "not", |a| 1.0 - a, |a| 1.0 - a)?,
                        other => Value::Bool(!other.truthy()?),
                    },
                }
            }
            ExprKind::Bin(op, a, b) => {
                if matches!(op, BinOp::And | BinOp::Or) {
                    let av = self.eval(a)?;
                    if !matches!(av, Value::Img(_) | Value::Arr(_)) {
                        let at = av.truthy()?;
                        if *op == BinOp::And && !at {
                            return Ok(Value::Bool(false));
                        }
                        if *op == BinOp::Or && at {
                            return Ok(Value::Bool(true));
                        }
                        let bv = self.eval(b)?;
                        if matches!(bv, Value::Img(_) | Value::Arr(_)) {
                            return self.binop(*op, &Value::Num(at as i32 as f64), &bv);
                        }
                        return Ok(Value::Bool(bv.truthy()?));
                    }
                    let bv = self.eval(b)?;
                    return self.binop(*op, &av, &bv);
                }
                let av = self.eval(a)?;
                let bv = self.eval(b)?;
                self.binop(*op, &av, &bv)?
            }
            ExprKind::Call { callee, args, block } => self.call_expr(callee, args, block.as_ref(), e.span)?,
            ExprKind::Index(base, idx) => {
                let b = self.eval(base)?;
                let i = self.eval(idx)?;
                index(&b, &i)?
            }
            ExprKind::Field(base, name) => {
                let b = self.eval(base)?;
                field(&b, name)?
            }
            ExprKind::Lambda { params, body } => Value::Func(self.make_closure("lambda", params.clone(), body.clone())),
            ExprKind::If { cond, then, els } => {
                let c = self.eval(cond)?.truthy().map_err(|er| er.with_span(cond.span))?;
                let flow = if c {
                    self.exec_block(then)?
                } else if let Some(b) = els {
                    self.exec_block(b)?
                } else {
                    Flow::Normal(Value::None)
                };
                match flow {
                    Flow::Normal(v) => v,
                    _ => return err("return/break inside an if-expression is not allowed"),
                }
            }
            ExprKind::Block(b) => match self.exec_block(b)? {
                Flow::Normal(v) => v,
                _ => return err("return/break inside a block expression is not allowed"),
            },
        })
    }

    pub fn binop(&mut self, op: BinOp, a: &Value, b: &Value) -> R<Value> {
        use BinOp::*;
        // string / list concatenation
        if op == Add {
            match (a, b) {
                (Value::Str(x), y) => return Ok(Value::Str(Rc::from(format!("{x}{y}").as_str()))),
                (x, Value::Str(y)) if !matches!(x, Value::Img(_)) => return Ok(Value::Str(Rc::from(format!("{x}{y}").as_str()))),
                (Value::List(x), Value::List(y)) => {
                    let mut v = (**x).clone();
                    v.extend(y.iter().cloned());
                    return Ok(Value::List(Rc::new(v)));
                }
                _ => {}
            }
        }
        if matches!(op, Eq | Ne) {
            let eq = match (a, b) {
                (Value::Str(x), Value::Str(y)) => Some(x == y),
                (Value::None, Value::None) => Some(true),
                (Value::None, _) | (_, Value::None) => Some(false),
                (Value::Bool(x), Value::Bool(y)) => Some(x == y),
                (Value::Str(_), _) | (_, Value::Str(_)) => Some(false),
                _ => None,
            };
            if let Some(r) = eq {
                return Ok(Value::Bool(if op == Eq { r } else { !r }));
            }
        }
        let name = match op {
            Add => "+", Sub => "-", Mul => "*", Div => "/", Mod => "%", Pow => "^",
            Eq => "==", Ne => "!=", Lt => "<", Le => "<=", Gt => ">", Ge => ">=", And => "and", Or => "or",
        };
        let what = format!("operator {name}");
        let scalar = |v: &Value| matches!(v, Value::Num(_) | Value::Bool(_));
        let cmp_scalar = scalar(a) && scalar(b);
        let r = match op {
            Add => map2(a, b, &what, |x, y| x + y, |x, y| x + y)?,
            Sub => map2(a, b, &what, |x, y| x - y, |x, y| x - y)?,
            Mul => map2(a, b, &what, |x, y| x * y, |x, y| x * y)?,
            Div => map2(a, b, &what, |x, y| x / y, |x, y| x / y)?,
            Mod => map2(a, b, &what, |x, y| x.rem_euclid(y), |x, y| x.rem_euclid(y))?,
            Pow => map2(a, b, &what, pow32, pow64)?,
            Lt => map2(a, b, &what, |x, y| (x < y) as i32 as f32, |x, y| (x < y) as i32 as f64)?,
            Le => map2(a, b, &what, |x, y| (x <= y) as i32 as f32, |x, y| (x <= y) as i32 as f64)?,
            Gt => map2(a, b, &what, |x, y| (x > y) as i32 as f32, |x, y| (x > y) as i32 as f64)?,
            Ge => map2(a, b, &what, |x, y| (x >= y) as i32 as f32, |x, y| (x >= y) as i32 as f64)?,
            Eq => map2(a, b, &what, |x, y| (x == y) as i32 as f32, |x, y| (x == y) as i32 as f64)?,
            Ne => map2(a, b, &what, |x, y| (x != y) as i32 as f32, |x, y| (x != y) as i32 as f64)?,
            And => map2(a, b, &what, |x, y| x.min(y), |x, y| x.min(y))?,
            Or => map2(a, b, &what, |x, y| x.max(y), |x, y| x.max(y))?,
        };
        if cmp_scalar && matches!(op, Lt | Le | Gt | Ge | Eq | Ne) {
            return Ok(Value::Bool(r.num()? != 0.0));
        }
        Ok(r)
    }

    // --------------------------------------------------------------------- calls

    fn call_expr(&mut self, callee: &Expr, args: &[Arg], block: Option<&Rc<Block>>, span: Span) -> R<Value> {
        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(v) = self.lookup_var(name) {
                // variables shadow built-ins only when they hold something callable
                if matches!(v, Value::Func(_) | Value::Builtin(_)) || builtins::get(name).is_none() {
                    return self.call_value_exprs(&v, args, block, span);
                }
            }
            if let Some(b) = builtins::get(name) {
                return self.call_builtin(b, args, block, span);
            }
            let mut cands: Vec<&str> = builtins::names();
            cands.extend(self.globals.iter().filter(|(_, v)| matches!(v, Value::Func(_))).map(|(k, _)| &**k));
            let mut er = Error::at(format!("unknown function '{name}'"), span);
            if let Some(s) = suggest(name, cands) {
                er = er.hint(format!("did you mean {s}? (run `texgen doc` for the function list)"));
            } else {
                er = er.hint("run `texgen doc` for the function list");
            }
            return Err(er);
        }
        let v = self.eval(callee)?;
        self.call_value_exprs(&v, args, block, span)
    }

    fn call_value_exprs(&mut self, f: &Value, args: &[Arg], block: Option<&Rc<Block>>, span: Span) -> R<Value> {
        match f {
            Value::Builtin(b) => self.call_builtin(b, args, block, span),
            Value::Func(c) => {
                let mut pos = Vec::new();
                let mut named = Vec::new();
                for a in args {
                    let v = self.eval(&a.value)?;
                    match &a.name {
                        Some(n) => named.push((n.clone(), v)),
                        None => pos.push(v),
                    }
                }
                if let Some(b) = block {
                    let cl = self.make_closure("block", Rc::new(vec![]), b.clone());
                    pos.push(Value::Func(cl));
                }
                self.call_closure(c, pos, named, span)
            }
            other => err(format!("{} is not callable", other.describe())),
        }
    }

    pub fn call_value(&mut self, f: &Value, pos: Vec<Value>, span: Span) -> R<Value> {
        match f {
            Value::Func(c) => self.call_closure(c, pos, vec![], span),
            Value::Builtin(b) => {
                let mut a = Args::new(b, span);
                for (i, v) in pos.into_iter().enumerate() {
                    a.set_pos(i, v)?;
                }
                (b.f)(self, &mut a)
            }
            other => err(format!("{} is not callable", other.describe())),
        }
    }

    pub fn call_closure(&mut self, c: &Rc<Closure>, pos: Vec<Value>, named: Vec<(Rc<str>, Value)>, span: Span) -> R<Value> {
        if self.depth > 256 {
            return err("recursion too deep (limit 256)").map_err(|e: Error| e.hint("add a depth limit to your recursive function"));
        }
        let mut vars: HashMap<Rc<str>, Value> = HashMap::new();
        if pos.len() > c.params.len() {
            return Err(Error::at(format!("{}() takes {} argument(s) but got {}", c.name, c.params.len(), pos.len()), span));
        }
        for (i, v) in pos.into_iter().enumerate() {
            vars.insert(c.params[i].name.clone(), v);
        }
        for (n, v) in named {
            if !c.params.iter().any(|p| p.name == n) {
                let names: Vec<&str> = c.params.iter().map(|p| &*p.name).collect();
                return Err(Error::at(format!("{}() has no parameter '{}'", c.name, n), span)
                    .hint(format!("parameters: {}", names.join(", "))));
            }
            vars.insert(n, v);
        }
        self.frames.push(Frame { vars, env: c.env.clone() });
        self.depth += 1;
        // defaults (evaluated inside the callee frame, so they can use earlier params)
        for p in c.params.iter() {
            if !self.frames.last().unwrap().vars.contains_key(&p.name) {
                match &p.default {
                    Some(d) => match self.eval(d) {
                        Ok(v) => {
                            self.frames.last_mut().unwrap().vars.insert(p.name.clone(), v);
                        }
                        Err(e) => {
                            self.frames.pop();
                            self.depth -= 1;
                            return Err(e);
                        }
                    },
                    None => {
                        self.frames.pop();
                        self.depth -= 1;
                        return Err(Error::at(format!("{}() missing argument '{}'", c.name, p.name), span));
                    }
                }
            }
        }
        let r = self.exec_block(&c.body);
        self.frames.pop();
        self.depth -= 1;
        match r {
            Ok(Flow::Normal(v)) | Ok(Flow::Return(v)) => Ok(v),
            Ok(_) => Ok(Value::None),
            Err(mut e) => {
                if c.name.as_ref() != "block" && c.name.as_ref() != "lambda" && e.trace.len() < 6 {
                    e.trace.push(format!("in {}() called at line {}", c.name, span.line));
                }
                Err(e)
            }
        }
    }

    /// Run a trailing block with preset variables; returns (value, frame vars).
    pub fn run_block(&mut self, c: &Rc<Closure>, preset: Vec<(&str, Value)>) -> R<(Value, HashMap<Rc<str>, Value>)> {
        let mut vars = HashMap::new();
        for (k, v) in preset {
            vars.insert(Rc::from(k), v);
        }
        self.frames.push(Frame { vars, env: c.env.clone() });
        self.depth += 1;
        let r = self.exec_block(&c.body);
        self.depth -= 1;
        let f = self.frames.pop().unwrap();
        match r? {
            Flow::Normal(v) | Flow::Return(v) => Ok((v, f.vars)),
            _ => Ok((Value::None, f.vars)),
        }
    }

    fn call_builtin(&mut self, b: &'static BuiltinDef, args: &[Arg], block: Option<&Rc<Block>>, span: Span) -> R<Value> {
        let mut a = Args::new(b, span);
        let mut pos = 0usize;
        for arg in args {
            let idx = match &arg.name {
                Some(n) => match a.index_of(n) {
                    Some(i) => i,
                    None => {
                        return Err(Error::at(format!("{}() has no parameter '{}'", b.name, n), arg.value.span)
                            .hint(format!("signature: {}", builtins::signature(b))));
                    }
                },
                None => {
                    let i = pos;
                    pos += 1;
                    i
                }
            };
            if a.is_layer_param(idx) {
                let name: Rc<str> = match &arg.value.kind {
                    ExprKind::Ident(n) => n.clone(),
                    ExprKind::Str(s) => s.clone(),
                    _ => return Err(Error::at(format!("{}(): '{}' must be a layer name", b.name, a.param_name(idx)), arg.value.span)),
                };
                if !self.layers.contains_key(&name) {
                    let mut er = Error::at(format!("'{name}' is not a layer"), arg.value.span)
                        .hint(format!("declare it first: layer {name} = 0"));
                    if let Some(s) = suggest(&name, self.layers.keys().map(|k| &**k)) {
                        er = er.hint(format!("did you mean {s}? (or declare: layer {name} = 0)"));
                    }
                    return Err(er);
                }
                a.set_layer(idx, name).map_err(|e| e.with_span(arg.value.span))?;
            } else {
                let v = self.eval(&arg.value)?;
                if arg.name.is_some() {
                    a.set_named(idx, v).map_err(|e| e.with_span(arg.value.span))?;
                } else {
                    a.set_pos(idx, v).map_err(|e| e.with_span(arg.value.span))?;
                }
            }
        }
        if let Some(bl) = block {
            if b.block == 0 {
                return Err(Error::at(format!("{}() does not take a {{ }} block", b.name), span));
            }
            a.block = Some(self.make_closure("block", Rc::new(vec![]), bl.clone()));
        } else if b.block == 2 {
            return Err(Error::at(format!("{}() needs a {{ ... }} block after the call", b.name), span)
                .hint(format!("signature: {}", builtins::signature(b))));
        }
        let r = (b.f)(self, &mut a);
        r.map_err(|e| {
            let mut e = e.with_span(span);
            if !e.msg.starts_with(b.name) && !e.msg.contains("time limit") {
                e.msg = format!("{}(): {}", b.name, e.msg);
            }
            e
        })
    }

    // --------------------------------------------------------------------- misc helpers

    /// Seed for a noise call: explicit seed arg mixes with global seed, else drawn from stream.
    pub fn noise_seed(&mut self, explicit: Option<&Value>) -> R<u64> {
        Ok(match explicit {
            None | Some(Value::None) => self.rng.next_u64(),
            Some(Value::Num(n)) => mix64(self.seed ^ mix64((*n as i64) as u64 ^ 0x5eed)),
            Some(Value::Str(s)) => mix64(self.seed ^ hash_str(s)),
            Some(v) => return err(format!("seed must be a number or string, got {}", v.describe())),
        })
    }

    pub fn log(&self, s: &str) {
        if !self.quiet {
            eprintln!("{s}");
        }
    }
}

fn pow32(x: f32, y: f32) -> f32 {
    if y == 2.0 {
        x * x
    } else if y == 0.5 {
        x.sqrt()
    } else {
        x.powf(y)
    }
}
fn pow64(x: f64, y: f64) -> f64 {
    x.powf(y)
}

pub fn norm_index(i: f64, len: usize) -> R<usize> {
    let i = i.floor() as i64;
    let j = if i < 0 { i + len as i64 } else { i };
    if j < 0 || j as usize >= len {
        return err(format!("index {i} out of range (length {len})"));
    }
    Ok(j as usize)
}

pub fn index(b: &Value, i: &Value) -> R<Value> {
    match (b, i) {
        (Value::Arr(a), Value::Num(n)) => Ok(Value::Num(a[norm_index(*n, a.len())?])),
        (Value::List(l), Value::Num(n)) => Ok(l[norm_index(*n, l.len())?].clone()),
        (Value::Range(a, bb), Value::Num(n)) => {
            let len = (bb - a).max(0) as usize;
            Ok(Value::Num((*a + norm_index(*n, len)? as i64) as f64))
        }
        (Value::Arr(a), Value::Img(im)) => {
            // gather: per-pixel table lookup with wrap-around index
            let n = a.len() as i64;
            if n == 0 {
                return err("can't index an empty array");
            }
            let tab: Vec<f32> = a.iter().map(|&v| v as f32).collect();
            Ok(Value::img(im.map(|v| tab[((v.floor() as i64).rem_euclid(n)) as usize])))
        }
        (Value::Img(im), Value::Num(n)) => {
            let k = norm_index(*n, im.c)?;
            Ok(Value::img(im.channel(k)))
        }
        (Value::Rec(r), Value::Str(k)) => r.get(k).cloned().ok_or_else(|| Error::new(format!("record has no field '{k}'"))),
        (Value::Str(s), Value::Num(n)) => {
            let ch: Vec<char> = s.chars().collect();
            let k = norm_index(*n, ch.len())?;
            Ok(Value::Str(Rc::from(ch[k].to_string().as_str())))
        }
        (b, i) => err(format!("can't index {} with {}", b.describe(), i.describe())),
    }
}

pub fn field(b: &Value, name: &str) -> R<Value> {
    match b {
        Value::Rec(r) => r.get(name).cloned().ok_or_else(|| {
            let mut e = Error::new(format!("record has no field '{name}'"));
            let keys: Vec<&str> = r.keys.iter().map(|k| &**k).collect();
            e = e.hint(format!("fields: {}", keys.join(", ")));
            e
        }),
        Value::Arr(a) => {
            let k = match name {
                "x" | "r" | "0" => 0,
                "y" | "g" | "1" => 1,
                "z" | "b" | "2" => 2,
                "w" | "a" | "3" => 3,
                _ => return err(format!("arrays have no field '{name}' (use .x .y .z .w / .r .g .b .a or [i])")),
            };
            if k >= a.len() {
                return err(format!("array of length {} has no component .{name}", a.len()));
            }
            Ok(Value::Num(a[k]))
        }
        Value::Img(im) => {
            let k = match name {
                "r" | "x" | "0" => 0,
                "g" | "y" | "1" => 1,
                "b" | "z" | "2" => 2,
                "a" | "w" | "3" => 3,
                _ => return err(format!("images have no field '{name}' (channels: .r .g .b .a)")),
            };
            if k >= im.c {
                return err(format!("image has {} channel(s), no .{name}", im.c));
            }
            Ok(Value::img(im.channel(k)))
        }
        other => err(format!("{} has no field '{name}'", other.describe())),
    }
}
