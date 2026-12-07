use crate::error::Span;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add, Sub, Mul, Div, Mod, Pow, Eq, Ne, Lt, Le, Gt, Ge, And, Or,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnOp {
    Neg, Not,
}

#[derive(Debug, Clone)]
pub struct Arg {
    pub name: Option<Rc<str>>,
    pub value: Expr,
}

#[derive(Debug, Clone)]
pub struct FnParam {
    pub name: Rc<str>,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Num(f64),
    Px(f64),
    Str(Rc<str>),
    Bool(bool),
    None,
    Ident(Rc<str>),
    List(Vec<Expr>),
    Rec(Vec<(Rc<str>, Expr)>),
    Comp { body: Box<Expr>, var: Rc<str>, iter: Box<Expr>, cond: Option<Box<Expr>> },
    Range(Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Call { callee: Box<Expr>, args: Vec<Arg>, block: Option<Rc<Block>> },
    Index(Box<Expr>, Box<Expr>),
    Field(Box<Expr>, Rc<str>),
    Lambda { params: Rc<Vec<FnParam>>, body: Rc<Block> },
    If { cond: Box<Expr>, then: Rc<Block>, els: Option<Rc<Block>> },
    Block(Rc<Block>),
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
    /// random-stream key (computed after parsing for top-level statements)
    pub key: u64,
    /// source text of the statement's first line (for profiling / keys)
    pub text: Rc<str>,
}

#[derive(Debug, Clone)]
pub enum Target {
    Name(Rc<str>),
    Index(Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone)]
pub struct ParamDecl {
    pub name: Rc<str>,
    pub ty: Rc<str>,
    pub default: Expr,
    pub range: Option<Expr>,
    pub fixed: bool,
    pub doc: Option<Rc<str>>,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Expr(Expr),
    Assign { target: Target, op: Option<BinOp>, value: Expr },
    Param(ParamDecl),
    Canvas(Vec<Arg>),
    Seed(Expr),
    Out { name: Rc<str>, value: Expr, opts: Vec<Arg> },
    Layer { name: Rc<str>, value: Option<Expr> },
    Fn { name: Rc<str>, params: Rc<Vec<FnParam>>, body: Rc<Block> },
    If { cond: Expr, then: Rc<Block>, els: Option<Rc<Block>> },
    For { var: Rc<str>, var2: Option<Rc<str>>, iter: Expr, body: Rc<Block> },
    Return(Option<Expr>),
    Break,
    Continue,
    Variant { name: Rc<str>, doc: Option<Rc<str>>, sets: Vec<(Rc<str>, Expr)> },
}
