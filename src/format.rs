//! Tidying source text: the same program, evenly laid out.
//! Lines stay where the author broke them; only spaces and empty lines change.
use crate::lexer;

#[derive(Clone, Debug, PartialEq)]
enum Bit<'a> {
    Word(&'a str),
    Sym(&'a str),
    /// Text, a character or a number: never touched.
    Fixed(&'a str),
    Comment(&'a str),
    /// The end of a line.
    Line,
}

const SYMS: &[&str] = &["..<", "...", ">>>", "<<=", "?.", "?:", "!!", "..", "->", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<", "++", "--", "::"];

/// The end of a piece of text that starts at `i`, also with `${ "..." }` in it.
fn text_end(s: &str, i: usize) -> usize {
    let b = s.as_bytes();
    let long = b[i..].starts_with(b"\"\"\"");
    let mut k = i + if long { 3 } else { 1 };
    while k < b.len() {
        if !long && b[k] == b'\\' {
            k += 2;
        } else if long && b[k..].starts_with(b"\"\"\"") {
            return k + 3;
        } else if !long && (b[k] == b'"' || b[k] == b'\n') {
            return k + (b[k] == b'"') as usize;
        } else if b[k..].starts_with(b"${") {
            let mut deep = 1;
            k += 2;
            while k < b.len() && deep > 0 {
                match b[k] {
                    b'{' => deep += 1,
                    b'}' => deep -= 1,
                    b'"' => {
                        k = text_end(s, k);
                        continue;
                    }
                    _ => {}
                }
                k += 1;
            }
        } else {
            k += 1;
        }
    }
    b.len()
}

fn bits(s: &str) -> Vec<Bit<'_>> {
    let mut out = vec![];
    let mut i = 0;
    let end = |s: &str, i: usize, f: &dyn Fn(char) -> bool| s[i..].find(|c| !f(c)).map_or(s.len(), |n| i + n);
    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        let to = if c == '\n' {
            out.push(Bit::Line);
            i += 1;
            continue;
        } else if c.is_whitespace() || c == '\u{feff}' {
            i += c.len_utf8();
            continue;
        } else if s[i..].starts_with("//") {
            let e = s[i..].find('\n').map_or(s.len(), |n| i + n);
            out.push(Bit::Comment(s[i..e].trim_end()));
            e
        } else if s[i..].starts_with("/*") {
            let e = s[i..].find("*/").map_or(s.len(), |n| i + n + 2);
            out.push(Bit::Comment(&s[i..e]));
            e
        } else if c == '"' {
            let e = text_end(s, i);
            out.push(Bit::Fixed(&s[i..e]));
            e
        } else if c == '\'' {
            let mut k = i + 1;
            while k < s.len() && !s[k..].starts_with('\'') && !s[k..].starts_with('\n') {
                k += if s[k..].starts_with('\\') { 1 + s[k + 1..].chars().next().map_or(0, char::len_utf8) } else { s[k..].chars().next().unwrap().len_utf8() };
            }
            let e = (k + 1).min(s.len());
            out.push(Bit::Fixed(&s[i..e]));
            e
        } else if c.is_ascii_digit() {
            let mut e = end(s, i, &|c| c.is_alphanumeric() || c == '_');
            if s[e..].starts_with('.') && s[e + 1..].starts_with(|c: char| c.is_ascii_digit()) {
                e = end(s, e + 1, &|c| c.is_alphanumeric() || c == '_');
            }
            if s[..e].ends_with(['e', 'E']) && !s[i..].starts_with("0x") && s[e..].starts_with(['-', '+']) {
                e = end(s, e + 1, &|c| c.is_ascii_digit());
            }
            out.push(Bit::Fixed(&s[i..e]));
            e
        } else if c.is_alphabetic() || c == '_' {
            let e = end(s, i, &|c| c.is_alphanumeric() || c == '_');
            out.push(Bit::Word(lexer::short(&s[i..e])));
            e
        } else {
            let n = SYMS.iter().find(|x| s[i..].starts_with(**x)).map_or(c.len_utf8(), |x| x.len());
            out.push(Bit::Sym(&s[i..i + n]));
            i + n
        };
        i = to;
    }
    out
}

/// Words that stand in front of a function: `static <T> T first(...)`.
const FRONT: &[&str] = &["fun", "public", "private", "protected", "static", "final", "override", "abstract", "mut", "own", "val", "var"];

/// Which `<` and `>` belong to types, as in `List<Int>`.
fn angles(b: &[Bit]) -> Vec<bool> {
    let mut out = vec![false; b.len()];
    for i in 1..b.len() {
        if b[i] != Bit::Sym("<") || out[i] {
            continue;
        }
        let starts = b[i - 1] == Bit::Line && matches!(b.get(i + 1), Some(Bit::Word(w)) if w.starts_with(|c: char| c.is_uppercase()));
        let named = starts || matches!(&b[i - 1], Bit::Word(w) if FRONT.contains(w) || w.starts_with(|c: char| c.is_uppercase())) || matches!((&b[i - 1], i.checked_sub(2).map(|j| &b[j])), (Bit::Word(_), Some(Bit::Word("fun" | "class" | "interface" | "typealias"))));
        // `make<Int>()`
        let (mut deep, mut k, mut marks) = (0i32, i, vec![]);
        while k < b.len() {
            match &b[k] {
                Bit::Sym("<") => {
                    deep += 1;
                    marks.push(k);
                }
                Bit::Sym(">") => {
                    deep -= 1;
                    marks.push(k);
                }
                Bit::Word(w) if !matches!(*w, "val" | "var" | "if" | "else" | "in" | "is") => {}
                Bit::Sym("," | "?" | "." | "(" | ")" | "->" | ":" | "+" | "-") => {}
                _ => break,
            }
            k += 1;
            if deep == 0 {
                break;
            }
        }
        if deep == 0 && (named || matches!(b.get(k), Some(Bit::Sym("("))) && matches!(&b[i + 1], Bit::Word(w) if w.starts_with(|c: char| c.is_uppercase()))) {
            marks.iter().for_each(|m| out[*m] = true);
        }
    }
    out
}

/// What the brackets and colons around each bit mean.
#[derive(Default)]
struct Marks {
    /// The `:` of `for (Dog d : dogs)` and `a ? b : c`, and the `?` of that.
    apart: Vec<bool>,
    /// The braces of `int[] sizes = {1, 2}`.
    array: Vec<bool>,
    /// The `{` of a `switch` with `case 1:`.
    old: Vec<bool>,
    /// The `)` of `if (...)`, after which something new begins.
    test: Vec<bool>,
}

fn marks(b: &[Bit]) -> Marks {
    let none = || vec![false; b.len()];
    let mut m = Marks { apart: none(), array: none(), old: none(), test: none() };
    let is = |i: usize, s: &str| matches!(b.get(i), Some(Bit::Sym(x)) if *x == s);
    let word = |i: usize, s: &str| matches!(b.get(i), Some(Bit::Word(x)) if *x == s);
    // The next bit on the same level, from `i` on, for which `f` holds.
    let find = |i: usize, f: &dyn Fn(usize) -> bool| {
        let (mut deep, mut k) = (0, i);
        while k < b.len() {
            if deep == 0 && f(k) {
                return Some(k);
            }
            match &b[k] {
                Bit::Sym("(" | "[" | "{") => deep += 1,
                Bit::Sym(")" | "]" | "}") if deep == 0 => return None,
                Bit::Sym(")" | "]" | "}") => deep -= 1,
                _ => {}
            }
            k += 1;
        }
        None
    };
    let mut around: Vec<usize> = vec![];
    for i in 0..b.len() {
        match &b[i] {
            Bit::Sym("(") if i > 0 && word(i - 1, "for") => {
                if let (Some(c), None) = (find(i + 1, &|k| is(k, ":")), find(i + 1, &|k| word(k, "in") || is(k, ";"))) {
                    m.apart[c] = true;
                }
            }
            Bit::Sym("?") => {
                // Up to the `:`, or to something that cannot be inside of `a ? b : c`
                let mut inner = 0;
                let mut k = i + 1;
                while let Some(e) = find(k, &|k| is(k, ":") || is(k, "?") || is(k, ",") || is(k, ";") || is(k, "=") || b[k] == Bit::Line) {
                    match &b[e] {
                        Bit::Sym(":") if inner == 0 => {
                            (m.apart[i], m.apart[e]) = (true, true);
                            break;
                        }
                        Bit::Sym(":") => inner -= 1,
                        Bit::Sym("?") => inner += 1,
                        Bit::Line if is(e + 1, ":") || is(e + 1, "?") => {}
                        _ => break,
                    }
                    k = e + 1;
                }
            }
            Bit::Word("assert") if !is(i + 1, "(") || find(i + 1, &|k| is(k, ":") || b[k] == Bit::Line || is(k, ";")).is_some_and(|k| is(k, ":")) => {
                if let Some(c) = find(i + 1, &|k| is(k, ":") || b[k] == Bit::Line).filter(|k| is(*k, ":")) {
                    m.apart[c] = true;
                }
            }
            Bit::Sym("{") if i > 0 => {
                let list = is(i - 1, "=") && i > 2 && (is(i - 3, "]")) || is(i - 1, "]") && i > 1 && is(i - 2, "[") || around.last().is_some_and(|a| m.array[*a]) && (is(i - 1, "{") || is(i - 1, ","));
                m.array[i] = list;
                if is(i - 1, ")") {
                    // Back to the word in front of the `(`
                    let (mut deep, mut k) = (0, i - 1);
                    loop {
                        match &b[k] {
                            Bit::Sym(")") => deep += 1,
                            Bit::Sym("(") => deep -= 1,
                            _ => {}
                        }
                        if deep == 0 || k == 0 {
                            break;
                        }
                        k -= 1;
                    }
                    let first = find(i + 1, &|k| is(k, "->") || is(k, ":"));
                    m.old[i] = k > 0 && word(k - 1, "switch") && first.is_some_and(|k| is(k, ":"));
                }
            }
            _ => {}
        }
        match &b[i] {
            Bit::Sym("(" | "[" | "{") => around.push(i),
            Bit::Sym(")" | "]" | "}") => {
                if let Some(a) = around.pop() {
                    m.array[i] = m.array[a];
                    m.test[i] = b[i] == Bit::Sym(")") && a > 0 && matches!(b[a - 1], Bit::Word("if" | "for" | "while"));
                }
            }
            _ => {}
        }
    }
    m
}

pub fn format(src: &str) -> String {
    format_with(src, 4)
}

pub fn format_with(src: &str, width: usize) -> String {
    let nl = if src.contains("\r\n") { "\r\n" } else { "\n" };
    let clean = src.replace("\r\n", "\n");
    let b = bits(&clean);
    let angle = angles(&b);
    let marks = marks(&b);
    // The braces of old switches, and whether we are below a `case`.
    let mut cases: Vec<(usize, bool)> = vec![];
    let mut out = String::with_capacity(src.len());
    // For each open bracket: whether it added a level.
    let mut open: Vec<(bool, bool)> = vec![];
    let mut level = 0usize;
    let mut fresh = true;
    let mut empty = 0;
    // The line above ended in the middle of something.
    let mut hangs = false;
    let mut head: &str = "";
    let mut in_head = false;
    for i in 0..b.len() {
        let x = &b[i];
        if *x == Bit::Line {
            if fresh {
                empty += 1;
            } else {
                out.push('\n');
                // One level for each line, however many brackets it opened.
                let mut first = true;
                for o in open.iter_mut().rev() {
                    if o.0 {
                        break;
                    }
                    if first {
                        *o = (true, true);
                        level += 1;
                        first = false;
                    } else {
                        o.0 = true;
                    }
                }
                let prev = b[..i].iter().rev().find(|x| !matches!(x, Bit::Comment(_)));
                hangs = matches!(prev, Some(Bit::Sym("=" | "+" | "-" | "*" | "/" | "&&" | "||" | "?:" | "==" | "!=" | "<=" | ">=" | "+=" | "."))) || (matches!(prev, Some(Bit::Word("else"))));
            }
            fresh = true;
            continue;
        }
        let closes = matches!(x, Bit::Sym(")" | "]" | "}"));
        let mut depth_before = level;
        let label = matches!(x, Bit::Word("case")) || matches!(x, Bit::Word("default" | "else")) && matches!(b.get(i + 1), Some(Bit::Sym(":")));
        if let Some(c) = cases.last_mut().filter(|c| c.0 == open.len() && (*x == Bit::Sym("}") || label)) {
            if std::mem::take(&mut c.1) {
                level -= 1;
                depth_before = level;
            }
            if closes {
                cases.pop();
            }
        }
        if closes {
            if let Some((_, added)) = open.pop() {
                if added {
                    level -= 1;
                }
            }
            depth_before = level;
        }
        if fresh {
            // Not more than one empty line, and none right inside braces.
            let after_open = out.trim_end().ends_with('{');
            if empty > 0 && !out.is_empty() && !after_open && !closes {
                out.push('\n');
            }
            empty = 0;
            let chain = matches!(x, Bit::Sym("." | "?." | "?:" | "&&" | "||" | "+" | "->"));
            let extra = (hangs || chain) as usize;
            // The parts of `/* */` keep their own shape.
            out.push_str(&" ".repeat((depth_before + extra) * width));
            hangs = false;
            in_head = matches!(x, Bit::Word("class" | "interface" | "object" | "enum" | "data" | "abstract" | "sealed" | "private" | "public" | "final" | "fun"));
            head = if let Bit::Word(w) = x { w } else { "" };
        } else if gap(&b, &angle, &marks, i, &open, head) {
            out.push(' ');
        }
        if let (Bit::Word(w @ ("class" | "interface" | "object" | "fun" | "val" | "var")), true) = (x, in_head || fresh) {
            // `class Dog(var name: String) : Animal(name)` is still about the class.
            if !(matches!(head, "class" | "object") && matches!(*w, "val" | "var")) {
                head = w;
            }
        }
        fresh = false;
        match x {
            Bit::Word(s) => out.push_str(lexer::spelled(s)),
            Bit::Sym(s) | Bit::Fixed(s) | Bit::Comment(s) => out.push_str(s),
            Bit::Line => unreachable!(),
        }
        if let Some(c) = cases.last_mut().filter(|c| c.0 == open.len() && label && !c.1) {
            c.1 = true;
            level += 1;
        }
        if matches!(x, Bit::Sym("(" | "[" | "{")) {
            open.push((false, false));
            if marks.old[i] {
                cases.push((open.len(), false));
            }
        }
    }
    let mut out = out.trim_end().to_string();
    if !out.is_empty() {
        out.push('\n');
    }
    // Only ever change the looks.
    let same = |a: &str, b: &str| match (lexer::lex(a, 1), lexer::lex(b, 1)) {
        (Ok(a), Ok(b)) => a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| alike(x, y)),
        _ => false,
    };
    if !same(&clean, &out) {
        return src.into();
    }
    if nl == "\n" { out } else { out.replace('\n', "\r\n") }
}

fn alike(a: &lexer::Token, b: &lexer::Token) -> bool {
    use lexer::{StrPart, Tok};
    let tok = match (&a.tok, &b.tok) {
        (Tok::Str(x), Tok::Str(y)) => {
            x.len() == y.len()
                && x.iter().zip(y).all(|(p, q)| match (p, q) {
                    (StrPart::Lit(p), StrPart::Lit(q)) => p == q,
                    (StrPart::Code(p), StrPart::Code(q)) => p.len() == q.len() && p.iter().zip(q).all(|(x, y)| alike(x, y)),
                    _ => false,
                })
        }
        (x, y) => x == y,
    };
    tok && (a.nl == b.nl || a.tok == Tok::Eof)
}

/// Does a space belong before this bit?
fn gap(b: &[Bit], angle: &[bool], m: &Marks, i: usize, open: &[(bool, bool)], head: &str) -> bool {
    let (p, x) = (&b[i - 1], &b[i]);
    let value = |b: &Bit| matches!(b, Bit::Fixed(_) | Bit::Sym(")" | "]" | "}" | "!!")) || matches!(b, Bit::Word(w) if !matches!(*w, "return" | "in" | "if" | "else" | "when" | "while" | "throw" | "is" | "own" | "mut" | "try" | "case" | "yield" | "assert" | "new"));
    // A `-` that belongs to the number behind it.
    let sign = |j: usize| matches!(b[j], Bit::Sym("-" | "+" | "!" | "~")) && (matches!(b[j], Bit::Sym("!" | "~")) || j == 0 || m.test[j - 1] || !value(&b[j - 1]) && !matches!(b[j - 1], Bit::Sym("?" | ">")));
    let typed = |j: usize| angle[j];
    match (p, x) {
        (_, Bit::Comment(_)) | (Bit::Comment(_), _) => true,
        _ if m.apart[i] || m.apart[i - 1] || m.test[i - 1] && !matches!(x, Bit::Sym(";" | ")")) => true,
        // `object : Shape` and `constructor(...) : this(...)`
        (Bit::Word("object"), Bit::Sym(":")) => true,
        (Bit::Sym(")"), Bit::Sym(":")) if matches!(b.get(i + 1), Some(Bit::Word("this"))) => true,
        // `int[] sizes = {1, 2}` and `new int[]{1, 2}`
        (Bit::Sym("{"), _) if m.array[i - 1] => false,
        (_, Bit::Sym("}")) if m.array[i] => false,
        (Bit::Sym("]"), Bit::Sym("{")) if m.array[i] => false,
        (Bit::Sym("?"), Bit::Sym("[")) => false,
        // `(int) (a / b)`
        (Bit::Sym(")"), Bit::Sym("(")) if i >= 3 && matches!(&b[i - 2], Bit::Word("int" | "long" | "double" | "float" | "char" | "boolean")) && b[i - 3] == Bit::Sym("(") => true,
        _ if typed(i) && *x == Bit::Sym("<") => matches!(p, Bit::Word(w) if FRONT.contains(w)),
        _ if typed(i) => false,
        _ if typed(i - 1) && *p == Bit::Sym("<") => false,
        (Bit::Sym(">"), Bit::Word(_)) if typed(i - 1) => true,
        (Bit::Sym(">"), Bit::Sym("(" | ")" | "," | "?" | "." | ">" | "]" | "[" | "?.")) if typed(i - 1) => false,
        (_, Bit::Sym("," | ";" | ")" | "]" | "." | "?." | "!!" | "?" | "..." | "++" | "--")) => false,
        (Bit::Sym("(" | "[" | "." | "?."), _) => false,
        (_, Bit::Sym("::")) => !value(p) && !matches!(p, Bit::Sym(">")),
        (Bit::Sym("::"), _) => false,
        (_, Bit::Sym(".." | "..<")) | (Bit::Sym(".." | "..<"), _) => false,
        (Bit::Sym("++" | "--"), Bit::Word(_)) if i < 2 || !value(&b[i - 2]) => false,
        // `class Dog : Animal`, but `name: String`
        (_, Bit::Sym(":")) => {
            let in_class = matches!(head, "class" | "interface" | "object") && !open.iter().any(|_| true);
            let nested = matches!(head, "class" | "interface" | "object") && open.last().is_none_or(|o| o.0);
            in_class || nested && matches!(p, Bit::Word(_) | Bit::Sym(")" | ">"))
        }
        (Bit::Sym(":"), _) => !(i >= 2 && matches!(b[i - 2], Bit::Sym("["))),
        (Bit::Sym("-" | "+" | "!" | "~"), _) if sign(i - 1) => false,
        (Bit::Word(w), Bit::Sym("(")) => matches!(*w, "if" | "for" | "while" | "when" | "val" | "var" | "switch" | "case" | "synchronized" | "return" | "in" | "catch" | "else" | "throw" | "is" | "throws" | "own" | "mut" | "fun") || (*w == "private" && head == "class") || (*w == "try"),
        (Bit::Sym(")" | "]" | "}") | Bit::Fixed(_), Bit::Sym("(")) => false,
        (_, Bit::Sym("[")) => !value(p),
        (Bit::Sym("{"), Bit::Sym("}")) => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::format;
    #[test]
    fn looks() {
        let all = [
            ("fun main(){\nval x=1+2\n  println( x )\n}", "function main() {\n    val x = 1 + 2\n    println(x)\n}\n"),
            ("val a : List<Int> = [ 1,2 , -3 ]", "val a: List<Int> = [1, 2, -3]\n"),
            ("class Dog( name:String ):Animal(name){\n\n\n  fun bark( ) :Int=-1\n\n\n  val m=[\"a\":1]\n}", "class Dog(name: String) : Animal(name) {\n    function bark(): Int = -1\n\n    val m = [\"a\": 1]\n}\n"),
            ("if(a<b&&!c){ f( mut x ) }else{ y++ }", "if (a < b && !c) { f(mutate x) } else { y++ }\n"),
            ("for(i in 0 ..< 3)print(xs [i])", "for (i in 0..<3) print(xs[i])\n"),
            ("val s = \"a ${ x+1 }  b\" // hi", "val s = \"a ${ x+1 }  b\" // hi\n"),
            ("val f = xs\n.map{it*2}\n.filter{ x->x>2 }", "val f = xs\n    .map { it * 2 }\n    .filter { x -> x > 2 }\n"),
            ("when(x){\n1->a()\nelse->{\nb()\n}\n}", "when (x) {\n    1 -> a()\n    else -> {\n        b()\n    }\n}\n"),
            ("void add( int n,List<int>xs ){\nint? a=5;\n}", "void add(int n, List<int> xs) {\n    int? a = 5;\n}\n"),
            ("class Box<T>(T item){\n<R>R open((T)->R how){}\nstatic <A>A id(own A a)=a\n}", "class Box<T>(T item) {\n    <R> R open((T) -> R how) {}\n    static <A> A id(own A a) = a\n}\n"),
            ("class Dog(var name:String):Animal(name){\nval a :Int=1\n}", "class Dog(var name: String) : Animal(name) {\n    val a: Int = 1\n}\n"),
            ("public class Dog(String name):Animal(name){}", "public class Dog(String name) : Animal(name) {}\n"),
            ("fun <T:Comparable>top(xs:List<T>):T?=xs.max()", "function <T: Comparable> top(xs: List<T>): T? = xs.max()\n"),
            ("switch(x){\ncase 1:\ncase 2:\nif(a){\nb()\n}\nbreak;\ndefault:\nc()\n}\nd()", "switch (x) {\n    case 1:\n    case 2:\n        if (a) {\n            b()\n        }\n        break;\n    default:\n        c()\n}\nd()\n"),
            ("switch(x){\ncase 1->a()\ncase -2 ->{\nb()\n}\ndefault->c()\n}", "switch (x) {\n    case 1 -> a()\n    case -2 -> {\n        b()\n    }\n    default -> c()\n}\n"),
            ("val(a,b)=if(x)-1 else(2)\nval o=object:Shape{}", "val (a, b) = if (x) -1 else (2)\nval o = object : Shape {}\n"),
            ("for(String s:names)print(s)", "for (String s : names) print(s)\n"),
            ("int[]a={1,2};\nint[][] b = { {1},{2} };\nval c=new int[] {1}", "int[] a = {1, 2};\nint[][] b = {{1}, {2}};\nval c = new int[]{1}\n"),
            ("int? a=b>1?2:3\nval c=new String?[5]\nassert a>1:\"no\"\nint d=(int)(a*2)", "int? a = b > 1 ? 2 : 3\nval c = new String?[5]\nassert a > 1 : \"no\"\nint d = (int) (a * 2)\n"),
        ];
        for (a, b) in all {
            assert_eq!(format(a), b);
            assert_eq!(format(b), b);
        }
    }
}
