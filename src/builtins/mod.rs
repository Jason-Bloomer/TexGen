pub mod color;
pub mod image_ops;
pub mod list;
pub mod math;
pub mod noise_fns;
pub mod paint;

use crate::error::{err, Error, Span, R};
use crate::image::Image;
use crate::interp::Interp;
use crate::value::{Closure, Value};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

pub type BFn = fn(&mut Interp, &mut Args) -> R<Value>;

pub struct BuiltinDef {
    pub name: &'static str,
    /// parameter specs: "name", "name=default" (default shown in docs), "@layer", "*rest"
    pub params: &'static [&'static str],
    pub cat: &'static str,
    pub doc: &'static str,
    pub f: BFn,
    /// 0 = no block, 1 = optional, 2 = required
    pub block: u8,
}

macro_rules! def {
    ($name:expr, [$($p:expr),*], $cat:expr, $doc:expr, $f:expr) => {
        crate::builtins::BuiltinDef { name: $name, params: &[$($p),*], cat: $cat, doc: $doc, f: $f, block: 0 }
    };
    ($name:expr, [$($p:expr),*], $cat:expr, $doc:expr, $f:expr, block=$b:expr) => {
        crate::builtins::BuiltinDef { name: $name, params: &[$($p),*], cat: $cat, doc: $doc, f: $f, block: $b }
    };
}
pub(crate) use def;

fn registry() -> &'static HashMap<&'static str, &'static BuiltinDef> {
    static REG: OnceLock<HashMap<&'static str, &'static BuiltinDef>> = OnceLock::new();
    REG.get_or_init(|| {
        let mut m = HashMap::new();
        for d in all() {
            m.insert(d.name, d);
        }
        m
    })
}

pub fn all() -> Vec<&'static BuiltinDef> {
    let mut v: Vec<&'static BuiltinDef> = Vec::new();
    for group in [math::DEFS, noise_fns::DEFS, image_ops::DEFS, color::DEFS, paint::DEFS, list::DEFS] {
        v.extend(group.iter());
    }
    v
}

pub fn get(name: &str) -> Option<&'static BuiltinDef> {
    registry().get(name).copied()
}

pub fn names() -> Vec<&'static str> {
    registry().keys().copied().collect()
}

pub fn spec_name(s: &str) -> &str {
    let s = s.trim_start_matches(['@', '*']);
    s.split('=').next().unwrap()
}

pub fn signature(d: &BuiltinDef) -> String {
    let ps: Vec<String> = d.params.iter().map(|p| p.trim_start_matches('@').to_string()).collect();
    let blk = match d.block {
        1 => " { ... }?",
        2 => " { ... }",
        _ => "",
    };
    format!("{}({}){}", d.name, ps.join(", "), blk)
}

pub struct Args {
    pub def: &'static BuiltinDef,
    pub vals: Vec<Option<Value>>,
    pub layers: Vec<Option<Rc<str>>>,
    pub rest: Vec<Value>,
    pub block: Option<Rc<Closure>>,
    pub span: Span,
}

impl Args {
    pub fn new(def: &'static BuiltinDef, span: Span) -> Args {
        let n = def.params.len();
        Args { def, vals: vec![None; n], layers: vec![None; n], rest: vec![], block: None, span }
    }
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.def.params.iter().position(|p| spec_name(p) == name && !p.starts_with('*'))
    }
    pub fn is_layer_param(&self, i: usize) -> bool {
        self.def.params.get(i).map(|p| p.starts_with('@')).unwrap_or(false)
    }
    pub fn param_name(&self, i: usize) -> &str {
        self.def.params.get(i).map(|p| spec_name(p)).unwrap_or("?")
    }
    fn is_rest(&self, i: usize) -> bool {
        self.def.params.get(i).map(|p| p.starts_with('*')).unwrap_or(false)
    }
    pub fn set_pos(&mut self, i: usize, v: Value) -> R<()> {
        let n = self.def.params.len();
        if i >= n || self.is_rest(i) {
            if n > 0 && self.is_rest(n - 1) {
                self.rest.push(v);
                return Ok(());
            }
            return Err(Error::new(format!("{}() takes at most {} positional argument(s)", self.def.name, n))
                .hint(format!("signature: {}", signature(self.def))));
        }
        if self.vals[i].is_some() {
            return err(format!("argument '{}' given twice", self.param_name(i)));
        }
        self.vals[i] = Some(v);
        Ok(())
    }
    pub fn set_named(&mut self, i: usize, v: Value) -> R<()> {
        if self.vals[i].is_some() || self.layers[i].is_some() {
            return err(format!("argument '{}' given twice", self.param_name(i)));
        }
        self.vals[i] = Some(v);
        Ok(())
    }
    pub fn set_layer(&mut self, i: usize, name: Rc<str>) -> R<()> {
        if i >= self.def.params.len() {
            return err(format!("{}() takes at most {} argument(s)", self.def.name, self.def.params.len()));
        }
        self.layers[i] = Some(name);
        Ok(())
    }

    // ------------------------------------------------------------ accessors
    pub fn v(&self, i: usize) -> Option<&Value> {
        match self.vals.get(i) {
            Some(Some(Value::None)) | Some(None) | None => None,
            Some(Some(v)) => Some(v),
        }
    }
    fn missing(&self, i: usize) -> Error {
        Error::new(format!("missing argument '{}'", self.param_name(i))).hint(format!("signature: {}", signature(self.def)))
    }
    pub fn req(&self, i: usize) -> R<&Value> {
        self.v(i).ok_or_else(|| self.missing(i))
    }
    pub fn take(&mut self, i: usize) -> Option<Value> {
        match self.vals.get_mut(i).and_then(|v| v.take()) {
            Some(Value::None) | None => None,
            Some(v) => Some(v),
        }
    }
    pub fn num(&self, i: usize, d: f64) -> R<f64> {
        match self.v(i) {
            None => Ok(d),
            Some(v) => self.as_num(i, v),
        }
    }
    pub fn num_req(&self, i: usize) -> R<f64> {
        let v = self.req(i)?;
        self.as_num(i, v)
    }
    fn as_num(&self, i: usize, v: &Value) -> R<f64> {
        match v {
            Value::Num(n) => Ok(*n),
            Value::Bool(b) => Ok(*b as i32 as f64),
            v => err(format!("argument '{}' must be a number, got {}", self.param_name(i), v.describe())),
        }
    }
    pub fn int(&self, i: usize, d: i64) -> R<i64> {
        Ok(self.num(i, d as f64)?.round() as i64)
    }
    pub fn flag(&self, i: usize, d: bool) -> R<bool> {
        match self.v(i) {
            None => Ok(d),
            Some(Value::Bool(b)) => Ok(*b),
            Some(Value::Num(n)) => Ok(*n != 0.0),
            Some(v) => err(format!("argument '{}' must be true/false, got {}", self.param_name(i), v.describe())),
        }
    }
    pub fn str(&self, i: usize, d: &str) -> R<String> {
        match self.v(i) {
            None => Ok(d.to_string()),
            Some(Value::Str(s)) => Ok(s.to_string()),
            Some(v) => err(format!("argument '{}' must be a string, got {}", self.param_name(i), v.describe())),
        }
    }
    /// scalar or [a, b] pair
    pub fn pair(&self, i: usize, d: f64) -> R<(f64, f64)> {
        match self.v(i) {
            None => Ok((d, d)),
            Some(Value::Num(n)) => Ok((*n, *n)),
            Some(Value::Arr(a)) if a.len() == 2 => Ok((a[0], a[1])),
            Some(v) => err(format!("argument '{}' must be a number or [x, y], got {}", self.param_name(i), v.describe())),
        }
    }
    pub fn img(&self, i: usize) -> R<Rc<Image>> {
        match self.req(i)? {
            Value::Img(im) => Ok(im.clone()),
            v => err(format!("argument '{}' must be an image, got {}", self.param_name(i), v.describe())),
        }
    }
    pub fn layer(&self, i: usize) -> Option<Rc<str>> {
        self.layers.get(i).cloned().flatten()
    }
    pub fn func(&self, i: usize) -> R<Option<Value>> {
        match self.v(i) {
            None => Ok(None),
            Some(v @ (Value::Func(_) | Value::Builtin(_))) => Ok(Some(v.clone())),
            Some(v) => err(format!("argument '{}' must be a function (e.g. |a, b| ...), got {}", self.param_name(i), v.describe())),
        }
    }
}

/// Convert a value to an image of the current field size (scalar/array broadcast).
pub fn to_field(it: &mut Interp, v: &Value, what: &str) -> R<Rc<Image>> {
    let (w, h) = it.field_size();
    match v {
        Value::Img(i) => Ok(i.clone()),
        Value::Num(n) => Ok(Rc::new(Image::filled(w, h, 1, &[*n as f32]))),
        Value::Arr(a) if !a.is_empty() && a.len() <= 4 => {
            let vals: Vec<f32> = a.iter().map(|&x| x as f32).collect();
            Ok(Rc::new(Image::filled(w, h, a.len(), &vals)))
        }
        v => err(format!("{what}: expected an image, got {}", v.describe())),
    }
}
