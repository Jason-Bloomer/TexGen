// Lexer: turns source text into tokens. Newlines are statement separators except
// inside () and [] or after a token that obviously continues the expression.

use crate::error::{Error, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Num(f64),
    NumPx(f64),
    Str(String),
    Ident(String),
    Kw(&'static str),
    P(&'static str), // punctuation / operator
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

const KEYWORDS: &[&str] = &[
    "param", "canvas", "seed", "out", "fn", "if", "else", "for", "in", "return", "and", "or",
    "not", "true", "false", "none", "variant", "layer", "break", "continue", "fixed",
];

// longest first
const PUNCT: &[&str] = &[
    "|>", "..", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "(", ")", "[", "]", "{", "}",
    ",", ".", ":", ";", "=", "+", "-", "*", "/", "%", "^", "<", ">", "|",
];

fn continues(t: &Tok) -> bool {
    match t {
        Tok::P(p) => matches!(
            *p,
            "|>" | ".." | "==" | "!=" | "<=" | ">=" | "+=" | "-=" | "*=" | "/=" | "(" | "["
                | "{" | "," | "." | ":" | "=" | "+" | "-" | "*" | "/" | "%" | "^" | "<" | ">"
        ),
        Tok::Kw(k) => matches!(*k, "and" | "or" | "not" | "in"),
        Tok::Newline => true,
        _ => false,
    }
}

pub fn lex(src: &str) -> Result<Vec<Token>, Error> {
    let chars: Vec<char> = src.chars().collect();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;
    // bracket stack: newlines are significant only at top level or directly inside {}
    let mut stack: Vec<char> = Vec::new();

    macro_rules! push {
        ($t:expr, $l:expr, $c:expr) => {
            out.push(Token { tok: $t, span: Span { line: $l, col: $c } })
        };
    }

    while i < chars.len() {
        let c = chars[i];
        let (sl, sc) = (line, col);
        if c == '\n' {
            i += 1;
            line += 1;
            col = 1;
            if matches!(stack.last(), None | Some('{')) {
                let skip = out.last().map(|t| continues(&t.tok)).unwrap_or(true);
                if !skip {
                    push!(Tok::Newline, sl, sc);
                }
            }
            continue;
        }
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            col += 1;
            continue;
        }
        if c == '\\' && i + 1 < chars.len() && chars[i + 1] == '\n' {
            // explicit line continuation
            i += 2;
            line += 1;
            col = 1;
            continue;
        }
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()
            && !matches!(out.last().map(|t| &t.tok), Some(Tok::P(".."))))
        {
            let st = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            // fraction: '.' followed by digit (and not '..')
            if i < chars.len() && chars[i] == '.' && !(i + 1 < chars.len() && chars[i + 1] == '.') {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let save = i;
                i += 1;
                if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                    i += 1;
                }
                if i < chars.len() && chars[i].is_ascii_digit() {
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    i = save;
                }
            }
            let s: String = chars[st..i].iter().collect();
            let v: f64 = s.parse().map_err(|_| Error::at(format!("bad number '{s}'"), Span { line: sl, col: sc }))?;
            // unit suffix
            let us = i;
            while i < chars.len() && (chars[i].is_ascii_alphabetic() || chars[i] == '_') {
                i += 1;
            }
            let unit: String = chars[us..i].iter().collect();
            let tok = match unit.as_str() {
                "" => Tok::Num(v),
                "px" => Tok::NumPx(v),
                "deg" => Tok::Num(v.to_radians()),
                "pct" => Tok::Num(v / 100.0),
                _ => {
                    return Err(Error::at(
                        format!("unknown unit suffix '{unit}' (units: px, deg, pct)"),
                        Span { line: sl, col: sc },
                    ))
                }
            };
            col += (i - st) as u32;
            push!(tok, sl, sc);
            continue;
        }
        if c == '°' {
            // allow 45° as degrees
            if let Some(Token { tok: Tok::Num(v), .. }) = out.last_mut() {
                let nv = v.to_radians();
                *v = nv;
                i += 1;
                col += 1;
                continue;
            }
        }
        if c.is_alphabetic() || c == '_' {
            let st = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let s: String = chars[st..i].iter().collect();
            col += (i - st) as u32;
            if let Some(k) = KEYWORDS.iter().find(|k| **k == s) {
                push!(Tok::Kw(k), sl, sc);
            } else {
                push!(Tok::Ident(s), sl, sc);
            }
            continue;
        }
        if c == '"' || c == '\'' {
            let q = c;
            i += 1;
            col += 1;
            let mut s = String::new();
            loop {
                if i >= chars.len() || chars[i] == '\n' {
                    return Err(Error::at("unterminated string", Span { line: sl, col: sc }));
                }
                let ch = chars[i];
                i += 1;
                col += 1;
                if ch == q {
                    break;
                }
                if ch == '\\' && i < chars.len() {
                    let e = chars[i];
                    i += 1;
                    col += 1;
                    s.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                } else {
                    s.push(ch);
                }
            }
            push!(Tok::Str(s), sl, sc);
            continue;
        }
        let mut matched = None;
        for p in PUNCT {
            let pc: Vec<char> = p.chars().collect();
            if i + pc.len() <= chars.len() && chars[i..i + pc.len()] == pc[..] {
                matched = Some(*p);
                break;
            }
        }
        match matched {
            Some(p) => {
                match p {
                    "(" => stack.push('('),
                    "[" => stack.push('['),
                    "{" => stack.push('{'),
                    ")" | "]" | "}" => {
                        stack.pop();
                    }
                    _ => {}
                }
                let n = p.chars().count();
                i += n;
                col += n as u32;
                push!(Tok::P(p), sl, sc);
            }
            None => {
                return Err(Error::at(format!("unexpected character '{c}'"), Span { line: sl, col: sc }));
            }
        }
    }
    push!(Tok::Newline, line, col);
    push!(Tok::Eof, line, col);
    Ok(out)
}
