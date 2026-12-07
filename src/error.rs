use std::fmt;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Span {
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct Error {
    pub msg: String,
    pub span: Option<Span>,
    pub hint: Option<String>,
    pub trace: Vec<String>,
    pub file: Option<String>,
}

pub type R<T> = Result<T, Error>;

impl Error {
    pub fn new(msg: impl Into<String>) -> Error {
        Error { msg: msg.into(), span: None, hint: None, trace: vec![], file: None }
    }
    pub fn at(msg: impl Into<String>, span: Span) -> Error {
        Error { msg: msg.into(), span: Some(span), hint: None, trace: vec![], file: None }
    }
    pub fn hint(mut self, h: impl Into<String>) -> Error {
        self.hint = Some(h.into());
        self
    }
    pub fn with_span(mut self, span: Span) -> Error {
        if self.span.is_none() {
            self.span = Some(span);
        }
        self
    }

    /// Render with the offending source line and a caret.
    pub fn render(&self, src: &str, file: &str) -> String {
        let mut s = String::new();
        let f = self.file.as_deref().unwrap_or(file);
        match self.span {
            Some(sp) => {
                s += &format!("error: {}\n --> {}:{}:{}\n", self.msg, f, sp.line, sp.col);
                if !src.is_empty() && (self.file.is_none() || self.file.as_deref() == Some(file)) {
                    if let Some(l) = src.lines().nth(sp.line.saturating_sub(1) as usize) {
                        s += &format!("  |\n{:>3} | {}\n  | {}^\n", sp.line, l, " ".repeat(sp.col.saturating_sub(1) as usize));
                    }
                }
            }
            None => s += &format!("error: {}\n --> {}\n", self.msg, f),
        }
        for t in &self.trace {
            s += &format!("  = {}\n", t);
        }
        if let Some(h) = &self.hint {
            s += &format!("  = hint: {}\n", h);
        }
        s
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.span {
            Some(sp) => write!(f, "{}:{}: {}", sp.line, sp.col, self.msg)?,
            None => write!(f, "{}", self.msg)?,
        }
        if let Some(h) = &self.hint {
            write!(f, " (hint: {h})")?;
        }
        Ok(())
    }
}

pub fn err<T>(msg: impl Into<String>) -> R<T> {
    Err(Error::new(msg))
}

/// Levenshtein-based "did you mean" suggestions.
pub fn suggest<'a, I: IntoIterator<Item = &'a str>>(name: &str, cands: I) -> Option<String> {
    let mut best: Vec<(usize, &str)> = cands
        .into_iter()
        .map(|c| (lev(name, c), c))
        .filter(|(d, c)| *d <= (name.len().max(c.len()) / 3).max(1) + 1 && *d < c.len().max(name.len()))
        .collect();
    best.sort();
    best.dedup_by(|a, b| a.1 == b.1);
    if best.is_empty() {
        None
    } else {
        Some(best.iter().take(3).map(|b| format!("'{}'", b.1)).collect::<Vec<_>>().join(", "))
    }
}

fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let c = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + c);
        }
        prev = cur;
    }
    prev[b.len()]
}
