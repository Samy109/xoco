//! Text -> tokens. Newlines are kept as a flag on the following token.
use crate::diag::{Diag, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Kw(&'static str),
    Sym(&'static str),
    Int(i64),
    Float(f64),
    Str(Vec<StrPart>),
    Char(char),
    /// `@Deprecated`
    Note(String),
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StrPart {
    Lit(String),
    Code(Vec<Token>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
    pub nl: bool,
}

const KEYWORDS: &[&str] = &[
    "fun", "val", "var", "class", "enum", "interface", "if", "else", "when", "for", "while", "in", "return", "break",
    "continue", "true", "false", "null", "this", "throw", "throws", "try", "catch", "mut", "own", "static", "private",
    "import", "is",
];

/// Two words have a short form from the first days of Xoco, which still works. Inside the compiler there is only that one.
const LONG: [(&str, &str); 2] = [("function", "fun"), ("mutate", "mut")];

pub fn short(w: &str) -> &str {
    LONG.iter().find(|x| x.0 == w).map_or(w, |x| x.1)
}

/// How a word is written today.
pub fn spelled(w: &str) -> &str {
    LONG.iter().find(|x| x.1 == w).map_or(w, |x| x.0)
}

const SYMBOLS: &[&str] = &[
    "..<", "<<=", "?.", "?:", "!!", "..", "->", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<", "++", "--", "::", "(",
    ")", "[", "]", "{", "}", ",", ":", ";", ".", "+", "-", "*", "/", "%", "=", "<", ">", "!", "?", "&", "|", "^", "~",
];

pub struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    file: u16,
    /// Compiler-made source may use names starting with `$`.
    internal: bool,
}

type Res<T> = Result<T, Diag>;

pub fn lex(src: &str, file: u16) -> Res<Vec<Token>> {
    let mut lx = Lexer { src, pos: 0, file, internal: false };
    if src.starts_with('\u{feff}') {
        lx.pos = 3;
    }
    lx.run(false)
}

/// Lex the built-in declarations.
pub fn lex_prelude(src: &str) -> Vec<Token> {
    Lexer { src, pos: 0, file: 0, internal: true }.run(false).expect("prelude lexes")
}

/// Lex a module that comes with Xoco, which may use what is hidden from others.
pub fn lex_own(src: &str, file: u16) -> Vec<Token> {
    Lexer { src, pos: 0, file, internal: true }.run(false).expect("own modules lex")
}

/// Lex compiler-made source, pinning every token to one place in the user's file.
pub fn lex_internal(src: &str, at: Span) -> Vec<Token> {
    let mut toks = Lexer { src, pos: 0, file: at.file, internal: true }.run(false).expect("internal template");
    for t in &mut toks {
        t.span = at;
    }
    toks
}

impl Lexer<'_> {
    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }
    fn at(&self, s: &str) -> bool {
        self.src[self.pos..].starts_with(s)
    }
    fn span(&self, lo: usize) -> Span {
        Span { file: self.file, lo: lo as u32, hi: self.pos as u32 }
    }
    fn take_while(&mut self, f: impl Fn(char) -> bool) -> &str {
        let lo = self.pos;
        while self.peek().is_some_and(&f) {
            self.pos += self.peek().unwrap().len_utf8();
        }
        &self.src[lo..self.pos]
    }

    /// Lex to the end, or (inside `${`) to the matching `}`.
    fn run(&mut self, nested: bool) -> Res<Vec<Token>> {
        let mut out: Vec<Token> = vec![];
        let mut nl = false;
        let mut depth = 0;
        loop {
            let lo = self.pos;
            let Some(c) = self.peek() else {
                if nested {
                    return Err(Diag::error("syntax", self.span(lo), "`${` is never closed"));
                }
                out.push(Token { tok: Tok::Eof, span: self.span(lo), nl: true });
                return Ok(out);
            };
            if c == '\n' {
                nl = true;
                self.pos += 1;
                continue;
            }
            if c.is_whitespace() {
                self.pos += c.len_utf8();
                continue;
            }
            if self.at("//") {
                self.take_while(|c| c != '\n');
                continue;
            }
            if self.at("/*") {
                match self.src[self.pos..].find("*/") {
                    Some(n) => {
                        nl |= self.src[self.pos..self.pos + n].contains('\n');
                        self.pos += n + 2;
                    }
                    None => {
                        self.pos += 2;
                        return Err(Diag::error("syntax", self.span(lo), "this comment is never closed").help("add `*/`"));
                    }
                }
                continue;
            }
            let tok = if c.is_ascii_digit() {
                let after_dot = matches!(out.last(), Some(Token { tok: Tok::Sym("." | "?."), .. }));
                // `-9223372036854775808` is fine, although the number alone is too big.
                let value = |t: &Token| matches!(t.tok, Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Char(_) | Tok::Str(_) | Tok::Kw("this" | "true" | "false" | "null") | Tok::Sym(")" | "]" | "}" | "++" | "--" | "!!"));
                let negative = matches!(out.last(), Some(Token { tok: Tok::Sym("-"), .. })) && !out.len().checked_sub(2).is_some_and(|i| value(&out[i]));
                self.number(after_dot, negative)?
            } else if c.is_alphabetic() || c == '_' || (self.internal && c == '$') {
                let w = self.take_while(|c| c.is_alphanumeric() || c == '_' || c == '$');
                match KEYWORDS.iter().find(|k| **k == short(w)) {
                    Some(k) => Tok::Kw(k),
                    None => Tok::Ident(w.to_string()),
                }
            } else if c == '"' {
                self.string()?
            } else if c == '\'' {
                self.pos += 1;
                let ch = match self.peek() {
                    Some('\\') => self.escape()?,
                    Some(ch) if ch != '\'' && ch != '\n' => {
                        self.pos += ch.len_utf8();
                        ch
                    }
                    _ => return Err(Diag::error("syntax", self.span(lo), "empty character literal")),
                };
                if self.peek() != Some('\'') {
                    return Err(Diag::error("syntax", self.span(lo), "a character literal holds exactly one character")
                        .help("use double quotes for a String"));
                }
                self.pos += 1;
                Tok::Char(ch)
            } else {
                let Some(s) = SYMBOLS.iter().find(|s| self.at(s)) else {
                    self.pos += c.len_utf8();
                    if c == '@' && self.peek().is_some_and(|c| c.is_alphabetic()) {
                        while let Some(c) = self.peek().filter(|c| c.is_alphanumeric() || *c == '_') {
                            self.pos += c.len_utf8();
                        }
                        let word = &self.src[lo + 1..self.pos];
                        let tok = if word == "Override" { Tok::Ident("override".into()) } else { Tok::Note(word.to_string()) };
                        out.push(Token { tok, span: self.span(lo), nl });
                        nl = false;
                        continue;
                    }
                    let d = Diag::error("syntax", self.span(lo), format!("unexpected character `{c}`"));
                    return Err(match c {
                        '@' => d.help("to leave an outer loop, name it as in Java: `rows: for (...) { ... }` and `break rows`"),
                        '#' => d.help("comments start with `//`"),
                        ';' | '`' | '\\' => d.help("leave it out"),
                        _ => d,
                    });
                };
                if nested && *s == "}" && depth == 0 {
                    out.push(Token { tok: Tok::Eof, span: self.span(lo), nl: true });
                    self.pos += 1;
                    return Ok(out);
                }
                match *s {
                    "{" => depth += 1,
                    "}" => depth -= 1,
                    _ => {}
                }
                self.pos += s.len();
                Tok::Sym(s)
            };
            out.push(Token { tok, span: self.span(lo), nl });
            nl = false;
        }
    }

    fn number(&mut self, digits_only: bool, negative: bool) -> Res<Tok> {
        let lo = self.pos;
        if digits_only {
            let t = self.take_while(|c| c.is_ascii_digit()).to_string();
            return Ok(Tok::Int(t.parse().unwrap_or(i64::MAX)));
        }
        for (prefix, radix) in [("0x", 16), ("0b", 2)] {
            if self.at(prefix) {
                self.pos += 2;
                let t = self.take_while(|c| c.is_ascii_alphanumeric() || c == '_').replace('_', "");
                let t = t.trim_end_matches(['L', 'l']);
                return i64::from_str_radix(t, radix)
                    .map(Tok::Int)
                    .map_err(|_| Diag::error("syntax", self.span(lo), "this is not a valid Int literal"));
            }
        }
        let digits = |c: char| c.is_ascii_digit() || c == '_';
        self.take_while(digits);
        let mut float = false;
        let rest = &self.src.as_bytes()[self.pos..];
        if rest.first() == Some(&b'.') && rest.get(1).is_some_and(|b| b.is_ascii_digit()) {
            float = true;
            self.pos += 1;
            self.take_while(digits);
        }
        let rest = &self.src.as_bytes()[self.pos..];
        if matches!(rest.first(), Some(b'e' | b'E')) {
            let skip = if matches!(rest.get(1), Some(b'+' | b'-')) { 2 } else { 1 };
            if rest.get(skip).is_some_and(|b| b.is_ascii_digit()) {
                float = true;
                self.pos += skip;
                self.take_while(digits);
            }
        }
        let t = self.src[lo..self.pos].replace('_', "");
        // `5L`, `2.5f` and `3d`, as in Java
        let mut rest = self.src[self.pos..].chars();
        if let (Some(c), false) = (rest.next(), rest.next().is_some_and(|c| c.is_alphanumeric() || c == '_')) {
            let real = matches!(c, 'f' | 'F' | 'd' | 'D');
            if real || !float && matches!(c, 'l' | 'L') {
                self.pos += 1;
                float |= real;
            }
        }
        if negative && !float && t == "9223372036854775808" {
            return Ok(Tok::Int(i64::MIN));
        }
        if float {
            Ok(Tok::Float(t.parse().unwrap()))
        } else {
            t.parse().map(Tok::Int).map_err(|_| {
                Diag::error("syntax", self.span(lo), "this number does not fit in an Int")
                    .help("Int holds -9223372036854775808 to 9223372036854775807; write `.0` for a Float")
            })
        }
    }

    fn escape(&mut self) -> Res<char> {
        let lo = self.pos;
        self.pos += 1;
        let c = self.peek().unwrap_or(' ');
        self.pos += c.len_utf8().min(self.src.len() - self.pos);
        Ok(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            '\\' | '"' | '\'' | '$' => c,
            'u' if self.at("{") => {
                self.pos += 1;
                let hex = self.take_while(|c| c.is_ascii_hexdigit()).to_string();
                let ch = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32);
                match ch {
                    Some(ch) if self.at("}") => {
                        self.pos += 1;
                        ch
                    }
                    _ => return Err(Diag::error("syntax", self.span(lo), "invalid unicode escape").help("write it like `\\u{1F600}`")),
                }
            }
            // `\u0041`, as in Java
            'u' if self.src[self.pos..].len() >= 4 && self.src.as_bytes()[self.pos..self.pos + 4].iter().all(u8::is_ascii_hexdigit) => {
                let n = u32::from_str_radix(&self.src[self.pos..self.pos + 4], 16).unwrap();
                self.pos += 4;
                match char::from_u32(n) {
                    Some(c) => c,
                    None => return Err(Diag::error("syntax", self.span(lo), "this is only half a character").help("write the whole one, like `\\u{1F600}`")),
                }
            }
            _ => {
                return Err(Diag::error("syntax", self.span(lo), format!("unknown escape `\\{c}`"))
                    .help("valid escapes: \\n \\t \\r \\0 \\\\ \\\" \\' \\$ \\u{...}"));
            }
        })
    }

    fn string(&mut self) -> Res<Tok> {
        let lo = self.pos;
        if self.at("\"\"\"") {
            self.pos += 3;
            let Some(n) = self.src[self.pos..].find("\"\"\"") else {
                return Err(Diag::error("syntax", self.span(lo), "this text block is never closed"));
            };
            return self.text_block(lo, self.pos + n);
        }
        self.pos += 1;
        let mut parts = vec![];
        let mut lit = String::new();
        loop {
            match self.peek() {
                None | Some('\n') => {
                    return Err(Diag::error("syntax", self.span(lo), "this string is never closed")
                        .help("add a closing `\"`, or use \"\"\" for text that spans lines"));
                }
                Some('"') => {
                    self.pos += 1;
                    break;
                }
                Some('\\') => lit.push(self.escape()?),
                Some('$') => self.value(&mut lit, &mut parts)?,
                Some(c) => {
                    lit.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        if !lit.is_empty() || parts.is_empty() {
            parts.push(StrPart::Lit(lit));
        }
        Ok(Tok::Str(parts))
    }

    /// `$name` or `${1 + 1}` inside text; a `$` in front of anything else is just that.
    fn value(&mut self, lit: &mut String, parts: &mut Vec<StrPart>) -> Res<()> {
        let start = self.pos;
        self.pos += 1;
        let code = if self.at("{") {
            self.pos += 1;
            self.run(true)?
        } else if self.peek().is_some_and(|c| c.is_alphabetic() || c == '_') {
            let w = self.take_while(|c| c.is_alphanumeric() || c == '_').to_string();
            let span = self.span(start + 1);
            let tok = if w == "this" { Tok::Kw("this") } else { Tok::Ident(w) };
            vec![Token { tok, span, nl: false }, Token { tok: Tok::Eof, span, nl: true }]
        } else {
            lit.push('$');
            return Ok(());
        };
        if !lit.is_empty() {
            parts.push(StrPart::Lit(std::mem::take(lit)));
        }
        parts.push(StrPart::Code(code));
        Ok(())
    }

    /// The rest of a `"""` text, up to `end`. As in Java, a blank first line and the
    /// indentation that all lines share are left out.
    fn text_block(&mut self, lo: usize, end: usize) -> Res<Tok> {
        let raw = &self.src[self.pos..end];
        let mut indent = None;
        if let Some((first, rest)) = raw.split_once('\n').filter(|x| x.0.trim().is_empty()) {
            self.pos += first.len() + 1;
            let last = rest.split('\n').count() - 1;
            let shared = rest.split('\n').enumerate().filter(|(i, l)| !l.trim().is_empty() || *i == last).map(|(_, l)| l.len() - l.trim_start().len()).min();
            indent = shared;
        }
        let (mut parts, mut lit, mut fresh) = (vec![], String::new(), true);
        while self.pos < end {
            if let (Some(n), true) = (indent, fresh) {
                fresh = false;
                let line = self.src[self.pos..end].split('\n').next().unwrap();
                self.pos += line.get(..n).unwrap_or(line).len();
                continue;
            }
            match self.peek().unwrap() {
                '$' => self.value(&mut lit, &mut parts)?,
                '\\' if self.at("\\$") => {
                    lit.push('$');
                    self.pos += 2;
                }
                '\r' if self.at("\r\n") => self.pos += 1,
                c => {
                    fresh = c == '\n';
                    lit.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        if self.pos != end {
            return Err(Diag::error("syntax", self.span(lo), "`${` is never closed in this text block"));
        }
        self.pos += 3;
        if !lit.is_empty() || parts.is_empty() {
            parts.push(StrPart::Lit(lit));
        }
        Ok(Tok::Str(parts))
    }
}
