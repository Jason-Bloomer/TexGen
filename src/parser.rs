use crate::ast::*;
use crate::error::{Error, Span, R};
use crate::lexer::{lex, Tok, Token};
use std::rc::Rc;

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    no_block: bool,
}

pub fn parse(src: &str) -> R<Vec<Stmt>> {
    let toks = lex(src)?;
    let mut p = Parser { toks, pos: 0, no_block: false };
    let mut stmts = Vec::new();
    loop {
        p.skip_seps();
        if p.at_eof() {
            break;
        }
        stmts.push(p.stmt()?);
        p.end_stmt()?;
    }
    let lines: Vec<&str> = src.lines().collect();
    assign_text(&mut stmts, &lines);
    Ok(stmts)
}

fn assign_text(stmts: &mut [Stmt], lines: &[&str]) {
    for s in stmts.iter_mut() {
        let l = lines.get(s.span.line.saturating_sub(1) as usize).copied().unwrap_or("");
        s.text = Rc::from(l.trim());
    }
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        let i = (self.pos + n).min(self.toks.len() - 1);
        &self.toks[i].tok
    }
    fn span(&self) -> Span {
        self.toks[self.pos].span
    }
    fn at_eof(&self) -> bool {
        matches!(self.peek(), Tok::Eof)
    }
    fn next(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn is_p(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::P(x) if *x == p)
    }
    fn is_kw(&self, k: &str) -> bool {
        matches!(self.peek(), Tok::Kw(x) if *x == k)
    }
    fn eat_p(&mut self, p: &str) -> bool {
        if self.is_p(p) {
            self.next();
            true
        } else {
            false
        }
    }
    fn eat_kw(&mut self, k: &str) -> bool {
        if self.is_kw(k) {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect_p(&mut self, p: &str) -> R<()> {
        if self.eat_p(p) {
            Ok(())
        } else {
            Err(Error::at(format!("expected '{}' but found {}", p, desc(self.peek())), self.span()))
        }
    }
    fn ident(&mut self) -> R<Rc<str>> {
        match self.peek().clone() {
            Tok::Ident(s) => {
                self.next();
                Ok(Rc::from(s.as_str()))
            }
            t => Err(Error::at(format!("expected a name but found {}", desc(&t)), self.span())),
        }
    }
    fn skip_seps(&mut self) {
        while matches!(self.peek(), Tok::Newline | Tok::P(";")) {
            self.next();
        }
    }
    fn skip_nl(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.next();
        }
    }
    fn end_stmt(&mut self) -> R<()> {
        match self.peek() {
            Tok::Newline | Tok::P(";") | Tok::Eof | Tok::P("}") => Ok(()),
            t => Err(Error::at(format!("expected end of statement but found {}", desc(t)), self.span())
                .hint("put one statement per line, or separate with ';'")),
        }
    }

    fn mk(&self, kind: StmtKind, span: Span) -> Stmt {
        Stmt { kind, span, key: 0, text: Rc::from("") }
    }

    fn block(&mut self) -> R<Rc<Block>> {
        self.expect_p("{")?;
        let save = self.no_block;
        self.no_block = false;
        let mut stmts = Vec::new();
        loop {
            self.skip_seps();
            if self.eat_p("}") {
                break;
            }
            if self.at_eof() {
                return Err(Error::at("unclosed '{' block", self.span()));
            }
            stmts.push(self.stmt()?);
            self.end_stmt()?;
        }
        self.no_block = save;
        Ok(Rc::new(Block { stmts }))
    }

    pub fn stmt(&mut self) -> R<Stmt> {
        let sp = self.span();
        if let Tok::Kw(k) = self.peek().clone() {
            match k {
                "param" => {
                    self.next();
                    let name = self.ident()?;
                    let ty: Rc<str> = if self.eat_p(":") { self.ident()? } else { Rc::from("num") };
                    self.expect_p("=")?;
                    let default = self.expr()?;
                    let range = if self.eat_kw("in") { Some(self.expr()?) } else { None };
                    let fixed = self.eat_kw("fixed");
                    let doc = if let Tok::Str(s) = self.peek().clone() {
                        self.next();
                        Some(Rc::from(s.as_str()))
                    } else {
                        None
                    };
                    return Ok(self.mk(StmtKind::Param(ParamDecl { name, ty, default, range, fixed, doc }), sp));
                }
                "canvas" => {
                    self.next();
                    let args = self.arg_list_until_eol()?;
                    return Ok(self.mk(StmtKind::Canvas(args), sp));
                }
                "seed" => {
                    self.next();
                    let e = self.expr()?;
                    return Ok(self.mk(StmtKind::Seed(e), sp));
                }
                "out" => {
                    self.next();
                    let name = self.ident()?;
                    self.expect_p("=")?;
                    let value = self.expr()?;
                    let mut opts = Vec::new();
                    while self.eat_p(",") {
                        let n = self.ident()?;
                        self.expect_p("=")?;
                        let v = self.expr()?;
                        opts.push(Arg { name: Some(n), value: v });
                    }
                    return Ok(self.mk(StmtKind::Out { name, value, opts }, sp));
                }
                "layer" => {
                    self.next();
                    let name = self.ident()?;
                    let value = if self.eat_p("=") { Some(self.expr()?) } else { None };
                    return Ok(self.mk(StmtKind::Layer { name, value }, sp));
                }
                "fn" if matches!(self.peek_at(1), Tok::Ident(_)) => {
                    self.next();
                    let name = self.ident()?;
                    let params = self.fn_params("(", ")")?;
                    let body = self.block()?;
                    return Ok(self.mk(StmtKind::Fn { name, params: Rc::new(params), body }, sp));
                }
                "if" => {
                    self.next();
                    let (cond, then, els) = self.if_rest()?;
                    return Ok(self.mk(StmtKind::If { cond, then, els }, sp));
                }
                "for" => {
                    self.next();
                    let var = self.ident()?;
                    let var2 = if self.eat_p(",") { Some(self.ident()?) } else { None };
                    if !self.eat_kw("in") {
                        return Err(Error::at("expected 'in' in for loop", self.span()));
                    }
                    let save = self.no_block;
                    self.no_block = true;
                    let iter = self.expr()?;
                    self.no_block = save;
                    let body = self.block()?;
                    return Ok(self.mk(StmtKind::For { var, var2, iter, body }, sp));
                }
                "return" => {
                    self.next();
                    let e = if matches!(self.peek(), Tok::Newline | Tok::P(";") | Tok::P("}") | Tok::Eof) {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    return Ok(self.mk(StmtKind::Return(e), sp));
                }
                "break" => {
                    self.next();
                    return Ok(self.mk(StmtKind::Break, sp));
                }
                "continue" => {
                    self.next();
                    return Ok(self.mk(StmtKind::Continue, sp));
                }
                "variant" => {
                    self.next();
                    let name: Rc<str> = match self.peek().clone() {
                        Tok::Kw(k) => {
                            self.next();
                            Rc::from(k)
                        }
                        _ => self.ident()?,
                    };
                    let doc = if let Tok::Str(s) = self.peek().clone() {
                        self.next();
                        Some(Rc::from(s.as_str()))
                    } else {
                        None
                    };
                    self.expect_p("{")?;
                    let mut sets = Vec::new();
                    loop {
                        while matches!(self.peek(), Tok::Newline | Tok::P(";") | Tok::P(",")) {
                            self.next();
                        }
                        if self.eat_p("}") {
                            break;
                        }
                        let n = self.ident()?;
                        self.expect_p("=")?;
                        let v = self.expr()?;
                        sets.push((n, v));
                    }
                    return Ok(self.mk(StmtKind::Variant { name, doc, sets }, sp));
                }
                _ => {}
            }
        }
        // expression or assignment
        let e = self.expr()?;
        let op = match self.peek() {
            Tok::P("=") => Some(None),
            Tok::P("+=") => Some(Some(BinOp::Add)),
            Tok::P("-=") => Some(Some(BinOp::Sub)),
            Tok::P("*=") => Some(Some(BinOp::Mul)),
            Tok::P("/=") => Some(Some(BinOp::Div)),
            _ => None,
        };
        if let Some(op) = op {
            let asp = self.span();
            self.next();
            let target = match e.kind {
                ExprKind::Ident(n) => Target::Name(n),
                ExprKind::Index(a, b) => Target::Index(a, b),
                _ => return Err(Error::at("can only assign to a name or an index like a[i]", asp)),
            };
            let value = self.expr()?;
            return Ok(self.mk(StmtKind::Assign { target, op, value }, sp));
        }
        Ok(self.mk(StmtKind::Expr(e), sp))
    }

    fn if_rest(&mut self) -> R<(Expr, Rc<Block>, Option<Rc<Block>>)> {
        let save = self.no_block;
        self.no_block = true;
        let cond = self.expr()?;
        self.no_block = save;
        let then = self.block()?;
        // allow `else` on the next line
        let mark = self.pos;
        self.skip_nl();
        let els = if self.eat_kw("else") {
            if self.is_kw("if") {
                let sp = self.span();
                self.next();
                let (c2, t2, e2) = self.if_rest()?;
                let st = Stmt { kind: StmtKind::If { cond: c2, then: t2, els: e2 }, span: sp, key: 0, text: Rc::from("") };
                Some(Rc::new(Block { stmts: vec![st] }))
            } else {
                Some(self.block()?)
            }
        } else {
            self.pos = mark;
            None
        };
        Ok((cond, then, els))
    }

    fn fn_params(&mut self, open: &str, close: &str) -> R<Vec<FnParam>> {
        self.expect_p(open)?;
        let mut ps = Vec::new();
        loop {
            self.skip_nl();
            if self.eat_p(close) {
                break;
            }
            let name = self.ident()?;
            let default = if self.eat_p("=") { Some(self.expr()?) } else { None };
            ps.push(FnParam { name, default });
            self.skip_nl();
            if !self.eat_p(",") {
                self.skip_nl();
                self.expect_p(close)?;
                break;
            }
        }
        Ok(ps)
    }

    fn arg_list_until_eol(&mut self) -> R<Vec<Arg>> {
        let mut args = Vec::new();
        if matches!(self.peek(), Tok::Newline | Tok::Eof | Tok::P(";")) {
            return Ok(args);
        }
        loop {
            args.push(self.arg()?);
            if !self.eat_p(",") {
                break;
            }
        }
        Ok(args)
    }

    fn arg(&mut self) -> R<Arg> {
        // keywords may be used as argument names (e.g. layer=..., seed=...)
        if let Tok::Kw(k) = self.peek().clone() {
            if matches!(self.peek_at(1), Tok::P("=")) {
                self.next();
                self.next();
                let v = self.expr()?;
                return Ok(Arg { name: Some(Rc::from(k)), value: v });
            }
        }
        if let Tok::Ident(n) = self.peek().clone() {
            if matches!(self.peek_at(1), Tok::P("=")) {
                self.next();
                self.next();
                let v = self.expr()?;
                return Ok(Arg { name: Some(Rc::from(n.as_str())), value: v });
            }
        }
        Ok(Arg { name: None, value: self.expr()? })
    }

    pub fn expr(&mut self) -> R<Expr> {
        self.expr_bp(0)
    }

    fn infix(&self) -> Option<(u8, bool, &'static str)> {
        // (binding power, right-assoc, op)
        match self.peek() {
            Tok::P(p) => match *p {
                "|>" => Some((1, false, "|>")),
                "==" | "!=" | "<" | "<=" | ">" | ">=" => Some((5, false, p)),
                ".." => Some((6, false, "..")),
                "+" | "-" => Some((7, false, p)),
                "*" | "/" | "%" => Some((8, false, p)),
                "^" => Some((10, true, "^")),
                _ => None,
            },
            Tok::Kw("or") => Some((2, false, "or")),
            Tok::Kw("and") => Some((3, false, "and")),
            _ => None,
        }
    }

    fn expr_bp(&mut self, min_bp: u8) -> R<Expr> {
        let mut lhs = self.prefix()?;
        loop {
            let Some((bp, right, op)) = self.infix() else { break };
            if bp < min_bp {
                break;
            }
            let sp = self.span();
            self.next();
            let rhs = self.expr_bp(if right { bp } else { bp + 1 })?;
            lhs = match op {
                "|>" => match rhs.kind {
                    ExprKind::Call { callee, mut args, block } => {
                        args.insert(0, Arg { name: None, value: lhs });
                        Expr { kind: ExprKind::Call { callee, args, block }, span: rhs.span }
                    }
                    ExprKind::Ident(_) => Expr {
                        kind: ExprKind::Call { callee: Box::new(rhs), args: vec![Arg { name: None, value: lhs }], block: None },
                        span: sp,
                    },
                    _ => return Err(Error::at("right side of |> must be a function call", sp)),
                },
                ".." => Expr { kind: ExprKind::Range(Box::new(lhs), Box::new(rhs)), span: sp },
                _ => {
                    let bop = match op {
                        "+" => BinOp::Add, "-" => BinOp::Sub, "*" => BinOp::Mul, "/" => BinOp::Div,
                        "%" => BinOp::Mod, "^" => BinOp::Pow, "==" => BinOp::Eq, "!=" => BinOp::Ne,
                        "<" => BinOp::Lt, "<=" => BinOp::Le, ">" => BinOp::Gt, ">=" => BinOp::Ge,
                        "and" => BinOp::And, "or" => BinOp::Or,
                        _ => unreachable!(),
                    };
                    Expr { kind: ExprKind::Bin(bop, Box::new(lhs), Box::new(rhs)), span: sp }
                }
            };
        }
        Ok(lhs)
    }

    fn prefix(&mut self) -> R<Expr> {
        let sp = self.span();
        match self.peek().clone() {
            Tok::P("-") => {
                self.next();
                let e = self.expr_bp(9)?;
                // fold literal
                if let ExprKind::Num(v) = e.kind {
                    return self.postfix(Expr { kind: ExprKind::Num(-v), span: sp });
                }
                if let ExprKind::Px(v) = e.kind {
                    return self.postfix(Expr { kind: ExprKind::Px(-v), span: sp });
                }
                Ok(Expr { kind: ExprKind::Unary(UnOp::Neg, Box::new(e)), span: sp })
            }
            Tok::P("+") => {
                self.next();
                self.expr_bp(9)
            }
            Tok::Kw("not") => {
                self.next();
                let e = self.expr_bp(4)?;
                Ok(Expr { kind: ExprKind::Unary(UnOp::Not, Box::new(e)), span: sp })
            }
            _ => {
                let p = self.primary()?;
                self.postfix(p)
            }
        }
    }

    fn postfix(&mut self, mut e: Expr) -> R<Expr> {
        loop {
            let sp = self.span();
            if self.is_p("(") {
                self.next();
                let mut args = Vec::new();
                loop {
                    if self.eat_p(")") {
                        break;
                    }
                    args.push(self.arg()?);
                    if !self.eat_p(",") {
                        self.expect_p(")")?;
                        break;
                    }
                }
                let block = if !self.no_block && self.is_p("{") { Some(self.block()?) } else { None };
                e = Expr { kind: ExprKind::Call { callee: Box::new(e), args, block }, span: sp };
            } else if self.is_p("[") {
                self.next();
                let i = self.expr()?;
                self.expect_p("]")?;
                e = Expr { kind: ExprKind::Index(Box::new(e), Box::new(i)), span: sp };
            } else if self.is_p(".") {
                self.next();
                let n = match self.peek().clone() {
                    Tok::Ident(s) => {
                        self.next();
                        Rc::from(s.as_str())
                    }
                    Tok::Num(v) if v.fract() == 0.0 => {
                        self.next();
                        Rc::from(format!("{}", v as i64).as_str())
                    }
                    t => return Err(Error::at(format!("expected field name after '.', found {}", desc(&t)), self.span())),
                };
                e = Expr { kind: ExprKind::Field(Box::new(e), n), span: sp };
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn primary(&mut self) -> R<Expr> {
        let sp = self.span();
        let t = self.next();
        let kind = match t.tok {
            Tok::Num(v) => ExprKind::Num(v),
            Tok::NumPx(v) => ExprKind::Px(v),
            Tok::Str(s) => ExprKind::Str(Rc::from(s.as_str())),
            Tok::Kw("true") => ExprKind::Bool(true),
            Tok::Kw("false") => ExprKind::Bool(false),
            Tok::Kw("none") => ExprKind::None,
            Tok::Ident(s) => ExprKind::Ident(Rc::from(s.as_str())),
            Tok::P("(") => {
                let save = self.no_block;
                self.no_block = false;
                let e = self.expr()?;
                self.no_block = save;
                self.expect_p(")")?;
                return Ok(e);
            }
            Tok::P("[") => {
                let save = self.no_block;
                self.no_block = false;
                let mut items = Vec::new();
                if self.eat_p("]") {
                    self.no_block = save;
                    return Ok(Expr { kind: ExprKind::List(items), span: sp });
                }
                let first = self.expr()?;
                if self.eat_kw("for") {
                    let var = self.ident()?;
                    if !self.eat_kw("in") {
                        return Err(Error::at("expected 'in' in list comprehension", self.span()));
                    }
                    let iter = self.expr()?;
                    let cond = if self.eat_kw("if") { Some(Box::new(self.expr()?)) } else { None };
                    self.expect_p("]")?;
                    self.no_block = save;
                    return Ok(Expr {
                        kind: ExprKind::Comp { body: Box::new(first), var, iter: Box::new(iter), cond },
                        span: sp,
                    });
                }
                items.push(first);
                while self.eat_p(",") {
                    if self.is_p("]") {
                        break;
                    }
                    items.push(self.expr()?);
                }
                self.expect_p("]")?;
                self.no_block = save;
                ExprKind::List(items)
            }
            Tok::P("{") => {
                // record literal or block expression
                self.pos -= 1;
                let mut k = 1;
                while matches!(self.peek_at(k), Tok::Newline) {
                    k += 1;
                }
                let is_rec = matches!(self.peek_at(k), Tok::P("}"))
                    || (matches!(self.peek_at(k), Tok::Ident(_)) && matches!(self.peek_at(k + 1), Tok::P(":")));
                if is_rec {
                    self.next();
                    let mut fields = Vec::new();
                    loop {
                        self.skip_nl();
                        if self.eat_p("}") {
                            break;
                        }
                        let n = self.ident()?;
                        self.expect_p(":")?;
                        let v = self.expr()?;
                        fields.push((n, v));
                        self.skip_nl();
                        if !self.eat_p(",") {
                            self.skip_nl();
                            self.expect_p("}")?;
                            break;
                        }
                    }
                    ExprKind::Rec(fields)
                } else {
                    ExprKind::Block(self.block()?)
                }
            }
            Tok::P("|") => {
                // lambda |a, b| expr  or |a| { block }
                self.pos -= 1;
                let params = self.fn_params("|", "|")?;
                let body = self.lambda_body()?;
                ExprKind::Lambda { params: Rc::new(params), body }
            }
            Tok::Kw("fn") => {
                let params = self.fn_params("(", ")")?;
                let body = self.block()?;
                ExprKind::Lambda { params: Rc::new(params), body }
            }
            Tok::Kw("if") => {
                let (cond, then, els) = self.if_rest()?;
                ExprKind::If { cond: Box::new(cond), then, els }
            }
            other => {
                return Err(Error::at(format!("expected an expression but found {}", desc(&other)), sp));
            }
        };
        Ok(Expr { kind, span: sp })
    }

    fn lambda_body(&mut self) -> R<Rc<Block>> {
        if self.is_p("{") {
            // could be a record literal returned by the lambda; check
            let mut k = 1;
            while matches!(self.peek_at(k), Tok::Newline) {
                k += 1;
            }
            let is_rec = matches!(self.peek_at(k), Tok::Ident(_)) && matches!(self.peek_at(k + 1), Tok::P(":"));
            if !is_rec {
                return self.block();
            }
        }
        let sp = self.span();
        let e = self.expr()?;
        Ok(Rc::new(Block { stmts: vec![Stmt { kind: StmtKind::Expr(e), span: sp, key: 0, text: Rc::from("") }] }))
    }
}

pub fn desc(t: &Tok) -> String {
    match t {
        Tok::Num(v) => format!("number {v}"),
        Tok::NumPx(v) => format!("{v}px"),
        Tok::Str(s) => format!("string \"{s}\""),
        Tok::Ident(s) => format!("name '{s}'"),
        Tok::Kw(k) => format!("keyword '{k}'"),
        Tok::P(p) => format!("'{p}'"),
        Tok::Newline => "end of line".into(),
        Tok::Eof => "end of file".into(),
    }
}
