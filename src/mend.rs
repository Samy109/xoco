//! Making sense of half-written code: blank out what cannot be read, so that the
//! rest can still be understood. Positions in the text stay where they are.
use crate::ast::Module;
use crate::check::HOLE;
use crate::diag::Diag;
use crate::lexer::{self, Token};
use crate::parser;
use std::collections::HashSet;
use std::rc::Rc;

type Infix = Rc<HashSet<String>>;

/// The line around `at`, without its end.
fn line(text: &str, at: usize) -> (usize, usize) {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let lo = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let hi = text[at..].find('\n').map_or(text.len(), |i| at + i);
    (lo, hi)
}

/// Turn everything on a line into spaces, except the braces that hold blocks together.
fn blank(text: &mut String, lo: usize, hi: usize) {
    let old = &text[lo..hi];
    let (start, end) = (old.trim_start(), old.trim_end());
    let first = old.len() - start.len();
    let mut new: Vec<u8> = vec![b' '; old.len()];
    if start.starts_with('}') {
        new[first] = b'}';
    }
    if end.ends_with('{') && !(start.starts_with("//")) {
        new[end.len() - 1] = b'{';
    }
    text.replace_range(lo..hi, std::str::from_utf8(&new).unwrap());
}

fn is_blank(text: &str, lo: usize, hi: usize) -> bool {
    text[lo..hi].chars().all(|c| c.is_whitespace() || c == '{' || c == '}')
}

/// Tokens of a text that has, for example, a string without an end.
pub fn lexed(text: &mut String, file: u16) -> Option<Vec<Token>> {
    for _ in 0..40 {
        match lexer::lex(text, file) {
            Ok(t) => return Some(t),
            Err(d) => {
                let (lo, hi) = line(text, d.span.lo as usize);
                if is_blank(text, lo, hi) {
                    return None;
                }
                // A string that is not closed yet: close it, if the cursor is behind it.
                let mut closed = text.clone();
                if text[lo..hi].contains(HOLE) && d.msg.contains("never closed") {
                    closed.insert(hi, '"');
                    if lexer::lex(&closed, file).is_ok() {
                        *text = closed;
                        continue;
                    }
                }
                blank(text, lo, hi);
            }
        }
    }
    None
}

/// How deep in blocks the text ends.
fn depth(text: &str, file: u16) -> i32 {
    let Ok(toks) = lexer::lex(text, file) else { return 0 };
    toks.iter().fold(0, |d, t| match t.tok {
        lexer::Tok::Sym("{") => d + 1,
        lexer::Tok::Sym("}") => d - 1,
        _ => d,
    })
}

/// `foo.bar(1).na` : the part right before the cursor that belongs together.
fn chain(text: &str, hole: usize) -> usize {
    let s: Vec<(usize, char)> = text[..hole].char_indices().collect();
    let (mut i, mut deep, mut word) = (s.len(), 0, false);
    while i > 0 {
        let c = s[i - 1].1;
        match c {
            ')' | ']' => {
                if deep == 0 && word {
                    break;
                }
                deep += 1;
            }
            '(' | '[' => {
                if deep == 0 {
                    break;
                }
                deep -= 1;
                word = false;
            }
            '\n' => break,
            '.' | '?' | '!' => word = false,
            c if c.is_alphanumeric() || c == '_' => word = true,
            _ if deep == 0 => break,
            _ => {}
        }
        i -= 1;
    }
    s.get(i).map_or(hole, |x| x.0)
}

/// What the line with the cursor could become, best first.
fn tries(l: &str) -> Vec<String> {
    let at = l.find(HOLE).unwrap();
    let end = at + HOLE.len_utf8();
    let mut out = vec![];
    let mut close = |upto: &str| {
        // Close what was opened, in the right order.
        let mut open = vec![];
        let mut text = false;
        for c in upto.chars() {
            match c {
                '"' => text = !text,
                _ if text => {}
                '(' => open.push(')'),
                '[' => open.push(']'),
                '{' => open.push('}'),
                ')' | ']' | '}' => drop(open.pop()),
                _ => {}
            }
        }
        let opens_block = upto.trim_end().ends_with('{');
        if opens_block && !open.is_empty() {
            open.remove(0);
        }
        let done = format!("{upto}{}", open.iter().rev().collect::<String>());
        out.extend(["", " -> {}", " {}", " = 0", ") {}", " in []) {}"].iter().map(|s| format!("{done}{s}")));
    };
    close(l);
    let tail = if l.trim_end().ends_with('{') { " {" } else { "" };
    close(&format!("{}{tail}", &l[..end]));
    let from = chain(l, at);
    let lead = if l.trim_start().starts_with('}') { "}" } else { "" };
    out.push(format!("{lead}{}{tail}", &l[from..end]));
    out
}

/// Parse, leaving out what is wrong. The first error was already reported.
pub fn parsed(mut text: String, file: u16, infix: &Infix, hole: Option<usize>) -> Result<Module, Diag> {
    let parse = |t: &str| lexer::lex(t, file).and_then(|toks| parser::parse(toks, infix.clone()));
    let mut last = None;
    if let Some(at) = hole {
        let (lo, hi) = line(&text, at);
        if text[lo..hi].contains(HOLE) {
            // First see whether something else is wrong as well.
            let l = text[lo..hi].to_string();
            let mut best: Option<(usize, String)> = None;
            for t in tries(&l) {
                let mut new = text.clone();
                new.replace_range(lo..hi, &t);
                let end = lo + t.len();
                match parse(&new) {
                    Ok(m) => return Ok(m),
                    // The later the next mistake, the better.
                    Err(d) if d.span.lo as usize > end || d.span.hi as usize <= lo => {
                        let score = d.span.lo as usize;
                        if best.as_ref().is_none_or(|b| b.0 < score) {
                            best = Some((score, new));
                        }
                    }
                    Err(_) => {}
                }
            }
            if let Some((_, t)) = best {
                text = t;
            }
        }
    }
    for _ in 0..60 {
        match parse(&text) {
            Ok(m) => return Ok(m),
            Err(d) => {
                let at = d.span.lo as usize;
                if at >= text.trim_end().len() {
                    let missing = depth(&text, file);
                    if missing > 0 {
                        text.push('\n');
                        text.push_str(&"}".repeat(missing as usize));
                        last = Some(d);
                        continue;
                    }
                }
                // This line, or the nearest one above that still has something on it.
                let (mut lo, mut hi) = line(&text, at.min(text.trim_end().len()));
                while is_blank(&text, lo, hi) || (text[lo..hi].contains(HOLE) && lo > 0) {
                    if lo == 0 {
                        // Braces that do not fit together: drop them one by one.
                        let (lo, hi) = line(&text, at);
                        match text[lo..hi].find(['{', '}']) {
                            Some(i) => text.replace_range(lo + i..lo + i + 1, " "),
                            None => return Err(d),
                        }
                        break;
                    }
                    (lo, hi) = line(&text, lo - 1);
                }
                if !is_blank(&text, lo, hi) {
                    blank(&mut text, lo, hi);
                }
                last = Some(d);
            }
        }
    }
    Err(last.unwrap())
}
