//! Tokens -> syntax tree. Recursive descent; stops at the first syntax error.
use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::lexer::{self, StrPart, Tok, Token};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

type Res<T> = Result<T, Diag>;

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    /// Above zero inside `(` or `[`, where newlines do not end anything.
    depth: usize,
    /// How many statements, values and types we are inside of.
    level: usize,
    /// How many steps the last value has inside each other: 3 for `1 + 1 + 1 + 1`.
    tall: usize,
    /// Functions that go between two values: `a plus b`.
    infix: Rc<HashSet<String>>,
    /// Inside `get` and `set` of a property: where its value is kept.
    kept: Option<Name>,
    /// Functions that a property turned into.
    made: Vec<Fun>,
    /// Classes, enums and interfaces found so far, also inside other ones.
    types: Module,
    /// `@Deprecated`, by the place of what comes after it.
    old: HashMap<usize, (String, Span)>,
    /// Is there a `yield` in the functions around this?
    yields: Vec<Option<Span>>,
    /// Classes made for `object : Shape { }`.
    nameless: usize,
    /// Directly in an `object : Shape { }`, where values need no type.
    bare: bool,
    /// The classes around this one, with their type parameters.
    outers: Vec<Option<(Name, Vec<TParam>)>>,
    /// Where the name is that has its type in front.
    name_at: usize,
    /// The other variables of `var a = 1, b = 2`.
    more: Vec<Stmt>,
    /// Fields marked with `late`.
    late: Vec<String>,
}

/// Java's own names for the simplest types.
pub const SIMPLE: &[(&str, &str)] = &[("void", "Unit"), ("boolean", "Bool"), ("int", "Int"), ("long", "Int"), ("double", "Float"), ("float", "Float"), ("char", "Char")];

/// Words that stand in front of a name without being its type.
const NOT_TYPES: &[&str] = &[
    "def", "fn", "func", "let", "const", "new", "public", "open", "final", "yield", "async", "override", "abstract", "protected", "infix", "native", "test", "typealias", "not",
    "print", "println", "object", "companion", "data", "sealed", "inner", "constructor", "init", "do", "extends", "implements",
];

const DECL: &[&str] = &["fun", "class", "enum", "interface", "private", "mut", "own", "static"];

fn parser(toks: Vec<Token>, infix: Rc<HashSet<String>>) -> Parser {
    Parser { toks, pos: 0, depth: 0, level: 0, tall: 0, infix, kept: None, made: vec![], types: Module::default(), old: HashMap::new(), yields: vec![], nameless: 0, bare: false, outers: vec![], name_at: 0, more: vec![], late: vec![] }
}

/// Take out the annotations, and remember what they belong to.
fn notes(toks: Vec<Token>) -> Res<(Vec<Token>, HashMap<usize, (String, Span)>)> {
    let (mut out, mut old): (Vec<Token>, _) = (vec![], HashMap::new());
    let mut it = toks.into_iter().peekable();
    while let Some(t) = it.next() {
        let Tok::Note(n) = &t.tok else {
            out.push(t);
            continue;
        };
        if n != "Deprecated" {
            out.push(t);
            continue;
        }
        let mut why = String::new();
        if it.next_if(|t| t.tok == Tok::Sym("(")).is_some() {
            match it.next().map(|t| t.tok) {
                Some(Tok::Str(p)) if matches!(&p[..], [StrPart::Lit(_)]) => {
                    if let StrPart::Lit(s) = &p[0] {
                        why = s.clone();
                    }
                }
                _ => return Err(Diag::error("syntax", t.span, "`@Deprecated` takes a plain text").help("write `@Deprecated(\"use that instead\")`")),
            }
            if it.next_if(|t| t.tok == Tok::Sym(")")).is_none() {
                return Err(Diag::error("syntax", t.span, "a `)` is missing after this"));
            }
        }
        old.insert(out.len(), (why, t.span));
        if let Some(next) = it.peek_mut() {
            next.nl |= t.nl;
        }
    }
    Ok((out, old))
}

/// The names of `infix function`s, which change how other files are read.
pub fn infix_names(toks: &[Token], out: &mut HashSet<String>) {
    let word = |t: &Token, w: &str| matches!(&t.tok, Tok::Ident(s) if s == w);
    for i in 1..toks.len() {
        if word(&toks[i - 1], "infix") && matches!(toks[i].tok, Tok::Kw("fun") | Tok::Ident(_)) {
            let end = toks[i..].iter().position(|t| t.tok == Tok::Sym("("));
            if let Some(Tok::Ident(n)) = end.map(|e| &toks[i + e - 1].tok) {
                out.insert(n.clone());
            }
        }
    }
}

/// The paths of all `import`s.
pub fn imports(toks: &[Token]) -> Vec<Vec<Name>> {
    let mut out = vec![];
    for i in 0..toks.len() {
        if toks[i].tok == Tok::Kw("import") {
            let names = toks[i + 1..].iter().step_by(2).zip(toks[i + 2..].iter().step_by(2).map(|t| t.tok == Tok::Sym(".")).chain([false]));
            let mut path = vec![];
            for (t, more) in names {
                let Tok::Ident(s) = &t.tok else { break };
                path.push(Name { s: s.clone(), span: t.span });
                if !more {
                    break;
                }
            }
            if !path.is_empty() {
                out.push(path);
            }
        }
    }
    out
}

pub fn parse(toks: Vec<Token>, infix: Rc<HashSet<String>>) -> Res<Module> {
    let (toks, old) = notes(toks)?;
    let mut p = parser(toks, infix);
    p.old = old;
    let m = p.module()?;
    match p.old.values().next() {
        Some((_, at)) => Err(Diag::error("syntax", *at, "`@Deprecated` belongs in front of a function")),
        None => Ok(m),
    }
}

/// Parse compiler-made source (see `templates.rs`): a single block.
pub fn parse_template(toks: Vec<Token>) -> Res<Expr> {
    let mut p = parser(toks, Rc::default());
    let b = p.block()?;
    Ok(Expr { span: b.span, kind: EK::Block(b) })
}

/// The type of a field, when its starting value makes that obvious.
fn plain_type(e: &Expr) -> Option<Type> {
    let named = |n: &str, args| Some(Type { kind: TypeKind::Named(n.into(), args), span: e.span });
    let same = |es: &mut dyn Iterator<Item = &Expr>| {
        let first = plain_type(es.next()?)?;
        for e in es {
            plain_type(e).filter(|t| t.same(&first))?;
        }
        Some(first)
    };
    match &e.kind {
        EK::Int(_) => named("Int", vec![]),
        EK::Float(_) => named("Float", vec![]),
        EK::Str(_) | EK::Template(_) => named("String", vec![]),
        EK::Bool(_) | EK::Unary(UnOp::Not, _) => named("Bool", vec![]),
        EK::Char(_) => named("Char", vec![]),
        EK::Unary(UnOp::Neg, x) => plain_type(x),
        EK::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem, a, b) => {
            let (a, b) = (plain_type(a)?, plain_type(b)?);
            a.same(&b).then_some(a)
        }
        EK::Binary(BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge | BinOp::And | BinOp::Or, ..) => named("Bool", vec![]),
        EK::List(es) => named("List", vec![same(&mut es.iter())?]),
        EK::Comp { body, .. } => named("List", vec![plain_type(body)?]),
        EK::Map(es) => named("Map", vec![same(&mut es.iter().map(|e| &e.0))?, same(&mut es.iter().map(|e| &e.1))?]),
        // `Engine()` and `List<Int>()`
        EK::Call { callee, targs, args } => match &callee.kind {
            EK::Name(n) if n == "Shared" && targs.is_empty() && args.len() == 1 => named(n, vec![plain_type(&args[0].expr)?]),
            EK::Name(n) if upper(n) => named(n, targs.clone()),
            EK::Field { obj, name, .. } if upper(&name.s) => match &obj.kind {
                EK::Name(n) if upper(n) => named(&format!("{n}.{}", name.s), targs.clone()),
                _ => None,
            },
            _ => None,
        },
        // `Color.Red`
        EK::Field { obj, name, .. } if upper(&name.s) && name.s.chars().any(|c| c.is_lowercase()) => match &obj.kind {
            EK::Name(n) if upper(n) => named(&format!("{n}.{}", name.s), vec![]),
            _ => None,
        },
        _ => None,
    }
}

/// Every name in a piece of source, also inside text like `"$name"`.
fn words(toks: &[Token], out: &mut HashSet<String>) {
    for t in toks {
        match &t.tok {
            Tok::Ident(s) => drop(out.insert(s.clone())),
            Tok::Str(ps) => ps.iter().for_each(|p| {
                if let StrPart::Code(ts) = p {
                    words(ts, out)
                }
            }),
            _ => {}
        }
    }
}

/// Put `outer.` in front of some names, also inside text like `"${Node(1)}"`.
fn rename(toks: &mut [Token], names: &[String], outer: &str) {
    for i in 0..toks.len() {
        if i > 0 && matches!(toks[i - 1].tok, Tok::Sym("." | "?.")) {
            continue;
        }
        match &mut toks[i].tok {
            Tok::Ident(s) if names.contains(s) => *s = format!("{outer}.{s}"),
            Tok::Str(ps) => ps.iter_mut().for_each(|p| {
                if let StrPart::Code(ts) = p {
                    rename(ts, names, outer)
                }
            }),
            _ => {}
        }
    }
}

fn upper(n: &str) -> bool {
    n.starts_with(|c: char| c.is_uppercase())
}

fn simple(n: &str) -> bool {
    SIMPLE.iter().any(|s| s.0 == n)
}

/// The words in front of `function`, `val` or `var`.
#[derive(Default)]
struct Mods {
    changes: Mode,
    is_static: bool,
    is_override: bool,
    is_abstract: bool,
    is_final: bool,
    private: bool,
    protected: bool,
    native: bool,
    in_type: bool,
    old: Option<String>,
    is_async: bool,
    late: bool,
    /// `@timed` in front of a function: what it goes through.
    around: Vec<Expr>,
}

enum Member {
    Fun(Fun),
    Field(Field),
    Static(Global, bool, bool),
    /// With what it `throws`.
    Init(Block, Option<Type>),
    /// A class inside a class, which is kept elsewhere.
    Type,
}

/// Can `++` change this?
fn changes(e: &Expr) -> bool {
    matches!(e.kind, EK::Name(_) | EK::Field { safe: false, .. } | EK::Index(..))
}

/// Does this block give the field `n` a value, whichever way it goes?
fn gives(b: &Block, n: &str) -> bool {
    fn ex(e: &Expr, n: &str) -> bool {
        match &e.kind {
            EK::Block(b) => gives(b, n),
            EK::If { then, els: Some(els), .. } => ex(then, n) && ex(els, n),
            EK::When { arms, .. } => arms.iter().all(|a| ex(&a.body, n)),
            EK::Throw(_) => true,
            _ => false,
        }
    }
    b.stmts.iter().any(|s| match &s.kind {
        SK::Assign { target, op: None, .. } => match &target.kind {
            EK::Name(x) => x == n,
            EK::Field { obj, name, .. } => matches!(obj.kind, EK::This) && name.s == n,
            _ => false,
        },
        SK::Expr(e) => ex(e, n),
        _ => false,
    })
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Kw(s) | Tok::Sym(s) => format!("`{}`", lexer::spelled(s)),
        Tok::Int(_) | Tok::Float(_) => "a number".into(),
        Tok::Str(_) => "a string".into(),
        Tok::Char(_) => "a character".into(),
        Tok::Note(s) => format!("`@{s}`"),
        Tok::Eof => "the end of the file".into(),
    }
}

/// The hidden class with the `static` parts of an interface.
pub fn beside(iface: &str) -> String {
    match iface.rsplit_once('.') {
        Some((a, b)) => format!("{a}.$static_{b}"),
        None => format!("$static_{iface}"),
    }
}

/// A function with `yield` gives a channel, and a task fills it one by one.
fn generator(b: &mut Block, ret: Option<&Type>, at: Span) -> Res<()> {
    let of = match ret.map(|t| &t.kind) {
        Some(TypeKind::Named(n, a)) if n == "Channel" && a.len() == 1 => a[0].clone(),
        _ => return Err(Diag::error("syntax", at, "a function with `yield` gives its values one by one through a `Channel`").help("write `function numbers(): Channel<Int> { ... }`, and `for (n in numbers()) { ... }`")),
    };
    let span = at;
    let ex = |kind| Expr { kind, span };
    let nm = |s: &str| Name { s: s.into(), span };
    let arg = |expr| Arg { name: None, mode: Mode::Read, span, expr };
    let out = || ex(EK::Name("$out".into()));
    let body = Block { stmts: std::mem::take(&mut b.stmts), span: b.span };
    let close = ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(out()), name: nm("close"), safe: false })), targs: vec![], args: vec![] });
    let cleanup = Block { span, stmts: vec![Stmt { span, kind: SK::Expr(close) }] };
    let whole = Expr { span: b.span, kind: EK::Finally { body: Box::new(Expr { span: b.span, kind: EK::Block(body) }), cleanup } };
    let work = ex(EK::Lambda(Lambda { whole: true, params: Some(vec![]), body: Block { span, stmts: vec![Stmt { span, kind: SK::Expr(whole) }] } }));
    let make = ex(EK::Call { callee: Box::new(ex(EK::Name("Channel".into()))), targs: vec![of], args: vec![arg(ex(EK::Int(1)))] });
    b.stmts = vec![
        Stmt { span, kind: SK::Let { mutable: false, pat: Pat::Name(nm("$out")), ty: None, init: make } },
        Stmt { span, kind: SK::Expr(ex(EK::Call { callee: Box::new(ex(EK::Name("spawn".into()))), targs: vec![], args: vec![arg(work)] })) },
        Stmt { span, kind: SK::Expr(ex(EK::Return(Some(Box::new(out()))))) },
    ];
    Ok(())
}

impl Parser {
    // ---- token helpers ----
    fn tok(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn at(&self, n: usize) -> &Token {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)]
    }
    fn span(&self) -> Span {
        self.toks[self.pos].span
    }
    fn prev(&self) -> Span {
        self.toks[self.pos.saturating_sub(1)].span
    }
    fn nl(&self) -> bool {
        self.toks[self.pos].nl && self.depth == 0
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    fn is(&self, s: &str) -> bool {
        matches!(self.tok(), Tok::Sym(x) | Tok::Kw(x) if *x == s)
    }
    fn is_at(&self, n: usize, s: &str) -> bool {
        matches!(self.at(n).tok, Tok::Sym(x) | Tok::Kw(x) if x == s)
    }
    fn eat(&mut self, s: &str) -> bool {
        let hit = self.is(s);
        if hit {
            self.bump();
        }
        hit
    }
    /// Goes one level deeper. Every later step walks through the same levels, so there is a limit.
    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Res<T>) -> Res<T> {
        if self.level >= 1000 {
            return Err(self.too_deep());
        }
        self.level += 1;
        let r = f(self);
        self.level -= 1;
        self.tall += 1;
        r
    }
    fn too_deep(&self) -> Diag {
        Diag::error("syntax", self.span(), "there is too much inside each other here").help("give parts of it a name with `val`, or move them to a function")
    }
    /// The value that was just read goes around one with `inside` steps.
    fn taller(&mut self, inside: usize) -> Res<()> {
        self.tall = self.tall.max(inside) + 1;
        if self.tall > 1000 { Err(self.too_deep()) } else { Ok(()) }
    }
    fn fail<T>(&self, what: &str) -> Res<T> {
        let d = Diag::error("syntax", self.span(), format!("expected {what}, found {}", describe(self.tok())));
        Err(match self.habit() {
            Some(h) => d.help(h),
            None => d,
        })
    }
    /// Hints for things that are written differently in other languages.
    fn habit(&self) -> Option<String> {
        let word = |i: usize| match self.toks.get(i).map(|t| &t.tok) {
            Some(Tok::Ident(s)) => Some(s.as_str()),
            _ => None,
        };
        let here = word(self.pos);
        let before = self.pos.checked_sub(1).and_then(word);
        match (before, here) {
            (_, Some("and")) => return Some("write `&&` for \"and\"".into()),
            (_, Some("or")) => return Some("write `||` for \"or\"".into()),
            (Some("not"), _) => return Some("write `!` for \"not\"".into()),
            (_, Some("extends")) => return Some("write `class Dog : Animal()`, with what an `Animal` needs between the parentheses".into()),
            (_, Some("xor")) => return Some("write `!=` between two Bools, or `^` between two numbers".into()),
            (_, Some("to")) => return Some("a map is written `[\"a\": 1, \"b\": 2]`".into()),
            (_, Some("def" | "fn" | "func")) => return Some("functions start with `function`: `function add(a: Int, b: Int): Int`".into()),
            (_, Some("implements")) => return Some("write `class Dog : Speaker`".into()),
            (_, Some("elif" | "elseif" | "elsif")) => return Some("write `else if`".into()),
            (Some("def" | "fn" | "func"), _) => return Some("functions start with `function`: `function add(a: Int, b: Int): Int`".into()),
            (Some("let" | "const" | "final"), Some(n)) => return Some(format!("write `val {n} = ...`, or `var {n} = ...` if it changes later")),
            (Some("new"), Some(n)) => return Some(format!("there is no `new`: write `{n}(...)`")),
            (Some("public" | "open"), _) | (_, Some("public" | "open")) => return Some("leave that word out: everything is open and public unless it says `private`".into()),
            (_, Some("set")) if before.is_none() => return Some("to keep others from changing it, make it `private` and add a function or a `get()` for reading".into()),
            (Some("print" | "println"), _) => return Some("put parentheses around it: `println(...)`".into()),
            (Some(_), Some(n)) if matches!(self.at(1).tok, Tok::Sym(":") | Tok::Kw("in")) => return Some(format!("write `for ({n} in items)`; the type is worked out for you")),
            (Some(t), Some(n)) if matches!(self.at(1).tok, Tok::Sym("=" | ";")) => {
                let t = match t {
                    "int" | "long" => "Int",
                    "double" | "float" => "Float",
                    "boolean" | "bool" => "Bool",
                    "char" => "Char",
                    "string" => "String",
                    t => t,
                };
                return Some(format!("write `val {n}: {t} = ...`, or `var` if it changes later"));
            }
            _ => {}
        }
        if self.is("|") {
            return Some("several cases share one answer with a comma: `A, B -> ...`".into());
        }
        if self.is("->") {
            return Some("a lambda goes between `{` and `}`: `{ x -> x + 1 }`".into());
        }
        if before == Some("f") && matches!(self.tok(), Tok::Str(_)) {
            return Some("leave out the `f`: any text can hold values, as in `\"hello $name\"`".into());
        }
        // `if x > 3:`
        (self.is(":") && self.at(1).nl).then(|| "blocks go between `{` and `}`".into())
    }
    fn expect(&mut self, s: &str) -> Res<Span> {
        if self.is(s) { Ok(self.bump().span) } else { self.fail(&format!("`{}`", lexer::spelled(s))) }
    }
    fn name(&mut self, what: &str) -> Res<Name> {
        match self.tok().clone() {
            Tok::Ident(s) => Ok(Name { s, span: self.bump().span }),
            Tok::Kw(k) => Err(Diag::error("syntax", self.span(), format!("expected {what}, but `{}` is a reserved word", lexer::spelled(k)))),
            _ => self.fail(what),
        }
    }
    /// Run `f` between brackets, with newlines ignored.
    fn list<T>(&mut self, close: &str, mut f: impl FnMut(&mut Self) -> Res<T>) -> Res<Vec<T>> {
        self.depth += 1;
        let mut out = vec![];
        while !self.is(close) {
            out.push(f(self)?);
            if !self.eat(",") {
                break;
            }
        }
        self.depth -= 1;
        if matches!(self.tok(), Tok::Eof) {
            return Err(Diag::error("syntax", self.prev(), format!("something before this is never closed: a `{close}` is missing")));
        }
        if !self.is(close) {
            return self.fail(&format!("`,` or `{close}`"));
        }
        self.bump();
        Ok(out)
    }
    /// Try `f`; on failure rewind and return None.
    fn attempt<T>(&mut self, f: impl FnOnce(&mut Self) -> Res<T>) -> Option<T> {
        let (pos, depth) = (self.pos, self.depth);
        match f(self) {
            Ok(v) => Some(v),
            Err(_) => {
                (self.pos, self.depth) = (pos, depth);
                None
            }
        }
    }
    fn end_of_stmt(&mut self) -> Res<()> {
        let after_comma = self.pos > 0 && self.toks[self.pos - 1].tok == Tok::Sym(",");
        if self.eat(";") || self.is("}") || self.nl() || after_comma || *self.tok() == Tok::Eof {
            return Ok(());
        }
        Err(Diag::error("syntax", self.span(), format!("did not expect {} here", describe(self.tok())))
            .help(self.habit().unwrap_or("is something missing before it? Otherwise start a new line".into())))
    }

    fn word(&self, w: &str) -> bool {
        matches!(self.tok(), Tok::Ident(s) if s == w)
    }

    // ---- a type in front of a name, as in Java ----
    /// Behind the bracket that closes the one at `n`, if only types are in between.
    fn closed_at(&self, mut n: usize) -> Option<usize> {
        let mut deep = 0;
        loop {
            match &self.at(n).tok {
                Tok::Sym("<" | "(") => deep += 1,
                Tok::Sym(">" | ")") => deep -= 1,
                Tok::Ident(_) | Tok::Sym("," | "?" | "." | "->" | ":" | "&") => {}
                _ => return None,
            }
            n += 1;
            if deep == 0 {
                return Some(n);
            }
        }
    }
    /// Behind the type that starts at `n`, without reading it.
    fn past_type(&self, mut n: usize) -> Option<usize> {
        if self.is_at(n, "(") {
            n = self.closed_at(n)?;
            if self.is_at(n, "->") {
                return self.past_type(n + 1);
            }
        } else {
            let Tok::Ident(_) = &self.at(n).tok else { return None };
            n += 1;
            while self.is_at(n, ".") && matches!(&self.at(n + 1).tok, Tok::Ident(s) if upper(s)) {
                n += 2;
            }
            if self.is_at(n, "<") {
                n = self.closed_at(n)?;
            }
        }
        while self.is_at(n, "?") {
            n += 1;
        }
        Some(n)
    }
    /// `int age` or `List<String> names`, `n` tokens on: where the name is.
    fn front_at(&self, first: usize) -> Option<usize> {
        let start = if self.is_at(first, "<") { self.closed_at(first)? } else { first };
        if matches!(&self.at(start).tok, Tok::Ident(s) if NOT_TYPES.contains(&s.as_str())) {
            return None;
        }
        let mut n = self.past_type(start)?;
        if self.is_at(n, "..") && self.is_at(n + 1, ".") {
            n += 2;
        }
        let Tok::Ident(name) = &self.at(n).tok else { return None };
        // `count Int` is the wrong way around.
        let swapped = matches!(&self.at(start).tok, Tok::Ident(s) if !upper(s) && !simple(s)) && upper(name);
        let one_line = self.depth > 0 || (first + 1..=n).all(|i| !self.at(i).nl);
        (one_line && !swapped).then_some(n)
    }
    /// The type of `int? age`, and stop at the name.
    fn front_ty(&mut self) -> Res<Type> {
        self.name_at = self.pos + self.front_at(0).unwrap_or(0);
        self.ty()
    }
    /// `int age = 5`, and not a function.
    fn front_value(&self, n: usize) -> bool {
        self.front_at(n).is_some_and(|k| ["=", ";", "}"].iter().any(|s| self.is_at(k + 1, s)) || self.at(k + 1).nl || self.at(k + 1).tok == Tok::Eof)
    }
    /// `int width, height`
    fn front_list(&self, n: usize) -> bool {
        self.front_at(n).is_some_and(|k| self.is_at(k + 1, ","))
    }
    /// `int twice(int n) {`, and not `a plus (b)`.
    fn front_fun(&self) -> bool {
        let Some(mut k) = self.front_at(0).map(|k| k + 1).filter(|k| self.is_at(*k, "(")) else { return false };
        if matches!(self.tok(), Tok::Ident(s) if simple(s)) {
            return true;
        }
        let mut deep = 0;
        loop {
            match self.at(k).tok {
                Tok::Sym("(") => deep += 1,
                Tok::Sym(")") => deep -= 1,
                Tok::Eof => return false,
                _ => {}
            }
            k += 1;
            if deep == 0 {
                return ["{", "=", "throws"].iter().any(|s| self.is_at(k, s)) && !self.at(k).nl;
            }
        }
    }

    // ---- declarations ----
    fn module(&mut self) -> Res<Module> {
        let mut m = Module::default();
        let mut script: Vec<Stmt> = vec![];
        // The names used by each statement of `script`, and by everything else.
        let mut uses: Vec<HashSet<String>> = vec![];
        let mut used = HashSet::new();
        let mut only_vals = true;
        let start = self.span();
        while *self.tok() != Tok::Eof {
            if self.eat(";") {
                continue;
            }
            let from = self.pos;
            let front = self.front_at(1 + matches!(&self.at(1).tok, Tok::Ident(s) if s == "final") as usize).filter(|k| self.is_at(k + 1, "="));
            let hide = self.is("private") && (self.is_at(1, "val") || self.type_at(1).is_some() || front.is_some());
            if hide {
                self.bump();
                let n = self.type_at(0).or(front.map(|k| k - 1)).unwrap_or(1);
                if let Tok::Ident(s) = &self.at(n).tok {
                    m.hidden.push(s.clone());
                }
            }
            if self.eat("import") {
                let mut path = vec![self.name("a file name")?];
                while self.eat(".") {
                    path.push(self.name("a file name")?);
                }
                m.imports.push(path);
            } else if self.is_type() {
                self.type_decl()?;
            } else if self.word("native") && self.is_at(1, "val") {
                return Err(Diag::error("native", self.span(), "a value cannot be `native`").help("make it a function: `native function name(): String`"));
            } else if self.word("test") && matches!(self.at(1).tok, Tok::Str(_)) && self.is_at(2, "{") {
                self.bump();
                let span = self.span();
                let Tok::Str(ps) = self.tok().clone() else { unreachable!() };
                let name = match &ps[..] {
                    [StrPart::Lit(s)] if !s.trim().is_empty() => s.trim().replace(['\n', '\t'], " "),
                    _ => return Err(Diag::error("syntax", span, "a test needs a plain name in quotes").help("for example `test \"adding works\" { assert(1 + 1 == 2) }`")),
                };
                self.bump();
                let body = self.block()?;
                m.funs.push(Fun::new(Name { s: format!("test {name}"), span }, FnBody::Block(body)));
            } else if self.word("typealias") && matches!(self.at(1).tok, Tok::Ident(_)) {
                self.bump();
                let name = self.name("a name")?;
                self.expect("=")?;
                m.aliases.push((name, self.ty()?));
            } else if self.is("val") && let Some(f) = self.attempt(|p| p.ext_val()) {
                m.funs.push(f);
            } else if DECL.iter().any(|d| self.is(d)) || ((self.word("infix") || self.word("native") || self.word("async") || self.word("public") || matches!(self.tok(), Tok::Note(_))) && self.is_member()) || self.front_fun() {
                let f = self.fun(false)?;
                if f.private && f.recv.is_none() {
                    m.hidden.push(f.name.s.clone());
                }
                m.funs.push(f);
            } else {
                if matches!(self.tok(), Tok::Ident(n) if n == "main") && self.is_at(1, "(") && self.is_at(2, ")") && self.is_at(3, "{") {
                    return Err(Diag::error("syntax", self.span(), "a function starts with `function`").help("write `function main() {`"));
                }
                let s = self.stmt()?;
                for s in std::iter::once(s).chain(std::mem::take(&mut self.more)) {
                    only_vals &= matches!(s.kind, SK::Let { mutable: false, pat: Pat::Name(_), .. });
                    script.push(s);
                    uses.push(HashSet::new());
                    words(&self.toks[from..self.pos], uses.last_mut().unwrap());
                }
                self.end_of_stmt()?;
                continue;
            }
            words(&self.toks[from..self.pos], &mut used);
            self.end_of_stmt()?;
        }
        m.classes = std::mem::take(&mut self.types.classes);
        m.enums = std::mem::take(&mut self.types.enums);
        m.interfaces = std::mem::take(&mut self.types.interfaces);
        let has_main = m.funs.iter().any(|f| f.name.s == "main" && f.recv.is_none());
        if only_vals {
            for s in script {
                if matches!(s.kind, SK::Let { init: Expr { kind: EK::Later, .. }, .. }) {
                    return Err(Diag::error("syntax", s.span, "a constant needs its value right away").help("add `= ...`"));
                }
                if let SK::Let { pat: Pat::Name(name), ty, init, .. } = s.kind {
                    m.globals.push(Global { name, ty, init });
                }
            }
        } else if has_main {
            let bad = script.iter().find(|s| !matches!(s.kind, SK::Let { mutable: false, .. })).unwrap();
            return Err(Diag::error("syntax", bad.span, "this statement is outside of any function")
                .help("a file that has a `function main()` can only have declarations and `val` constants at the top level"));
        } else {
            let span = start.to(self.prev());
            // `val MAX = 10` can be used in functions, so it becomes a constant.
            let name = |s: &Stmt| match &s.kind {
                SK::Let { pat: Pat::Name(n), .. } => vec![n.s.clone()],
                SK::Let { pat: Pat::Tuple(ns), .. } => ns.iter().map(|n| n.s.clone()).collect(),
                _ => vec![],
            };
            let names: Vec<Vec<String>> = script.iter().map(name).collect();
            let count = |n: &String| names.iter().flatten().filter(|x| *x == n).count();
            let mut fixed: Vec<bool> = script
                .iter()
                .map(|s| matches!(&s.kind, SK::Let { mutable: false, pat: Pat::Name(n), init, .. } if count(&n.s) == 1 && crate::check::is_const(init)))
                .collect();
            loop {
                let lost: HashSet<&String> = names.iter().zip(&fixed).filter(|x| !x.1).flat_map(|x| x.0).collect();
                let Some(i) = (0..script.len()).find(|i| fixed[*i] && uses[*i].iter().any(|u| lost.contains(u))) else { break };
                fixed[i] = false;
            }
            let mut rest = vec![];
            let mut all: Vec<Option<Stmt>> = script.into_iter().map(Some).collect();
            // Later ones can use earlier ones, so look from the end.
            let mut taken = vec![];
            for i in (0..all.len()).rev() {
                if fixed[i] && used.contains(&names[i][0]) {
                    used.extend(uses[i].iter().cloned());
                    taken.push(i);
                }
            }
            for i in taken.into_iter().rev() {
                if let Some(Stmt { kind: SK::Let { pat: Pat::Name(name), ty, init, .. }, .. }) = all[i].take() {
                    m.globals.push(Global { name, ty, init });
                }
            }
            rest.extend(all.into_iter().flatten());
            let script = rest;
            m.script = script.iter().flat_map(name).collect();
            m.funs.push(Fun::new(Name { s: "main".into(), span }, FnBody::Block(Block { stmts: script, span })));
        }
        Ok(m)
    }

    fn tparams(&mut self) -> Res<Vec<TParam>> {
        if !self.eat("<") {
            return Ok(vec![]);
        }
        self.list(">", |p| {
            let name = p.name("a type parameter")?;
            let mut bounds = vec![];
            if p.eat(":") {
                bounds.push(p.ty()?);
                while p.eat("&") {
                    bounds.push(p.ty()?);
                }
            }
            Ok(TParam { name, bounds })
        })
    }

    /// Does a class, enum, interface or object start `n` tokens on? Where its name is.
    fn type_at(&self, mut n: usize) -> Option<usize> {
        while matches!(&self.at(n).tok, Tok::Kw("private" | "static")) || matches!(&self.at(n).tok, Tok::Ident(s) if ["data", "abstract", "sealed", "final", "protected", "native", "inner", "public"].contains(&s.as_str())) {
            n += 1;
        }
        if self.is_at(n, "enum") && self.is_at(n + 1, "class") {
            return Some(n + 2);
        }
        let object = matches!(&self.at(n).tok, Tok::Ident(s) if s == "object") && matches!(self.at(n + 1).tok, Tok::Ident(_)) && ["{", ":", "("].iter().any(|s| self.is_at(n + 2, s));
        (object || ["class", "enum", "interface"].iter().any(|k| self.is_at(n, k))).then_some(n + 1)
    }
    fn is_type(&self) -> bool {
        self.type_at(0).is_some()
    }

    /// `class`, `enum`, `interface` or `object`, with the words in front of it.
    fn type_decl(&mut self) -> Res<()> {
        let (mut data, mut is_abstract, mut sealed, mut is_final, mut native, mut inner) = (None, None, None, None, None, None);
        loop {
            let at = self.span();
            match self.tok() {
                Tok::Kw("private" | "static") => {}
                Tok::Ident(s) => match s.as_str() {
                    "data" => data = Some(at),
                    "abstract" => is_abstract = Some(at),
                    "sealed" => sealed = Some(at),
                    "final" => is_final = Some(at),
                    "native" => native = Some(at),
                    "inner" => inner = Some(at),
                    "protected" | "public" => {}
                    _ => break,
                },
                _ => break,
            }
            self.bump();
        }
        self.nest();
        let odd = |at: Option<Span>, word: &str, help: &str| match at {
            Some(at) => Err(Diag::error("syntax", at, format!("`{word}` does not belong here")).help(help)),
            None => Ok(()),
        };
        if !self.is("class") {
            odd(native, "native", "only functions and classes can be made in another language")?;
        }
        if self.is("enum") || self.is("interface") || self.word("object") {
            odd(inner, "inner", "only a class can see the object around it")?;
        }
        odd(inner.filter(|_| data.or(native).is_some()), "inner", "a `data` or `native` class stands on its own")?;
        if self.is("enum") {
            odd(data.or(is_abstract).or(sealed).or(is_final), "this word", "an enum always has a fixed set of cases, and values that never change")?;
            let e = self.enum_()?;
            self.types.enums.push(e);
        } else if self.is("interface") {
            odd(data.or(is_abstract).or(is_final), "this word", "an interface only says which functions there are; `sealed` is the one word that goes with it")?;
            let mut i = self.interface()?;
            i.sealed = sealed.is_some();
            self.types.interfaces.push(i);
        } else {
            let object = self.word("object");
            if object {
                odd(is_abstract.or(sealed).or(data), "this word", "an `object` is one finished thing")?;
            }
            if native.is_some() {
                odd(is_abstract.or(sealed), "this word", "a native class is one finished thing")?;
                is_final = native;
            }
            odd(is_final.filter(|_| is_abstract.is_some() || sealed.is_some()), "final", "an abstract class is there to have child classes")?;
            let mut c = self.class(data.is_some(), inner)?;
            c.native = native.is_some();
            if c.native {
                let own = c.ctor.iter().chain(&c.props).map(|f| f.name.span).next();
                if let Some(at) = own.or(c.parent.as_ref().map(|p| p.0.span)).or(c.tparams.first().map(|t| t.name.span)) {
                    return Err(Diag::error("native", at, "what is inside a `native class` is known only to the library").help("write what it needs as `native constructor(name: String)`, and what it tells as `native function name(): String`"));
                }
            } else if let Some(f) = c.methods.iter().find(|f| f.native) {
                return Err(Diag::error("native", f.name.span, "only a `native class` can have native functions").help("move it out of the class, and hand it what it needs"));
            }
            (c.is_abstract, c.sealed, c.is_final) = (is_abstract.is_some() || sealed.is_some(), sealed.is_some(), is_final.is_some() || object);
            if object {
                if let Some(f) = c.props.iter().find(|f| f.mutable) {
                    return Err(Diag::error("static-var", f.name.span, "the whole program shares an `object`, so its values cannot change")
                        .help(format!("keep the changing part in a `Shared`: `val {0} = Shared(0)`, and then `{0}.update {{ it + 1 }}`", f.name.s)));
                }
                if !c.ctor.is_empty() {
                    return Err(Diag::error("syntax", c.ctor[0].name.span, "an `object` is made only once, so it takes nothing").help("write its values inside: `val name = ...`"));
                }
                let span = c.name.span;
                let ex = |kind| Expr { kind, span };
                let init = ex(EK::Call { callee: Box::new(ex(EK::Name(c.name.s.clone()))), targs: vec![], args: vec![] });
                c.statics.push((Global { name: Name { s: "$it".into(), span }, ty: None, init }, false, false));
                (c.object, c.private_ctor) = (true, true);
            }
            self.types.classes.push(c);
        }
        Ok(())
    }

    /// Types inside this one get its name in front: `Map` in `Game` is `Game.Map`.
    fn nest(&mut self) {
        let Some(n) = self.type_at(0) else { return };
        let Tok::Ident(outer) = self.at(n).tok.clone() else { return };
        let start = self.pos + n + 1;
        let (mut depth, mut open, mut end) = (0, None, start);
        while let Some(t) = self.toks.get(end) {
            if depth == 0 && t.nl && end > start && open.is_none() && t.tok != Tok::Sym("{") {
                break;
            }
            match t.tok {
                Tok::Sym("{") if depth == 0 => {
                    open = Some(end);
                    depth = 1;
                }
                Tok::Sym("(" | "[" | "{") => depth += 1,
                Tok::Sym(")" | "]") => depth -= 1,
                Tok::Sym("}") => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Eof => break,
                _ => {}
            }
            end += 1;
        }
        let Some(open) = open else { return };
        let mut names = vec![];
        let (pos, mut depth) = (self.pos, 0);
        for i in open..end {
            match self.toks[i].tok {
                Tok::Sym("(" | "[" | "{") => depth += 1,
                Tok::Sym(")" | "]" | "}") => depth -= 1,
                _ if depth == 1 => {
                    self.pos = i;
                    if let Some(Tok::Ident(s)) = self.type_at(0).map(|n| &self.at(n).tok) {
                        names.push(s.clone());
                    }
                }
                _ => {}
            }
        }
        self.pos = pos;
        if !names.is_empty() {
            rename(&mut self.toks[start..end], &names, &outer);
        }
    }

    /// Skip over words like `private` and `override`: is this a function or a value?
    fn is_member(&self) -> bool {
        let mut n = 0;
        loop {
            match &self.at(n).tok {
                Tok::Note(_) => {
                    n += 1;
                    if self.is_at(n, "(") {
                        let mut deep = 0;
                        loop {
                            match self.at(n).tok {
                                Tok::Sym("(") => deep += 1,
                                Tok::Sym(")") => deep -= 1,
                                Tok::Eof => return false,
                                _ => {}
                            }
                            n += 1;
                            if deep == 0 {
                                break;
                            }
                        }
                    }
                }
                Tok::Kw("fun" | "val" | "var") => return true,
                Tok::Kw("private" | "static" | "mut" | "own") => n += 1,
                Tok::Ident(s) if ["override", "abstract", "protected", "final", "infix", "native", "async", "public"].contains(&s.as_str()) => n += 1,
                Tok::Ident(s) if s == "late" && (self.is_at(n + 1, "val") || self.is_at(n + 1, "var") || self.front_value(n + 1)) => n += 1,
                _ => return self.front_at(n).is_some_and(|k| self.is_at(k + 1, "(")) || self.front_value(n) || self.front_list(n),
            }
        }
    }

    fn mods(&mut self, in_type: bool) -> Res<Mods> {
        let mut m = Mods { in_type, old: self.old.remove(&self.pos).map(|o| o.0), ..Mods::default() };
        loop {
            if let Some(o) = self.old.remove(&self.pos) {
                m.old = Some(o.0);
            }
            match self.tok() {
                Tok::Note(n) => {
                    let (s, span) = (n.clone(), self.span());
                    self.bump();
                    let mut e = Expr { kind: EK::Name(s), span };
                    if self.is("(") && !self.nl() {
                        self.bump();
                        let args = self.args()?;
                        e = Expr { span, kind: EK::Call { callee: Box::new(e), targs: vec![], args } };
                    }
                    m.around.push(e);
                    continue;
                }
                Tok::Ident(s) if s == "async" && self.is_member() => m.is_async = true,
                Tok::Kw("mut") => m.changes = Mode::Mut,
                Tok::Kw("own") => m.changes = Mode::Own,
                Tok::Kw("static") => m.is_static = true,
                Tok::Kw("private") => m.private = true,
                Tok::Ident(s) if s == "override" && in_type => m.is_override = true,
                Tok::Ident(s) if s == "abstract" && in_type => m.is_abstract = true,
                Tok::Ident(s) if s == "protected" && in_type => m.protected = true,
                Tok::Ident(s) if s == "final" && in_type && (self.is_member() || self.front_at(1).is_some()) => m.is_final = true,
                Tok::Ident(s) if s == "late" && in_type && self.is_member() && (self.is_at(1, "val") || self.is_at(1, "var") || self.front_value(1)) => m.late = true,
                Tok::Ident(s) if (s == "infix" || s == "public") && self.is_member() => {}
                Tok::Ident(s) if s == "native" && (self.is_member() || matches!(&self.at(1).tok, Tok::Ident(c) if c == "constructor")) => m.native = true,
                _ => break,
            }
            self.bump();
        }
        let fun = self.is("fun") || self.front_at(0).is_some_and(|k| self.is_at(k + 1, "("));
        if let (Some(e), false) = (m.around.first(), fun) {
            let n = self.said(e);
            return Err(Diag::error("syntax", e.span, format!("`@{n}` belongs in front of a function")).help(format!("it hands the function to `{n}`, and uses what comes back")));
        }
        if m.is_async && !fun {
            return Err(Diag::error("syntax", self.span(), "only a function can be `async`"));
        }
        Ok(m)
    }

    fn said(&self, e: &Expr) -> String {
        match &e.kind {
            EK::Name(n) => n.clone(),
            EK::Call { callee, .. } => self.said(callee),
            _ => String::new(),
        }
    }

    /// Put a function's own block into a lambda, for `async` and `@name`.
    fn wrapped(&self, name: &Name, params: &[Param], ret: &Option<Type>, throws: &Option<Type>, m: &Mods, body: FnBody) -> Res<(Expr, Vec<Arg>)> {
        let what = if m.is_async { "an `async` function".to_string() } else { format!("a function with `@{}`", self.said(&m.around[0])) };
        let no = |at: Span, why: &str, help: &str| Err(Diag::error("syntax", at, format!("{what} {why}")).help(help));
        if let Some(t) = throws {
            return no(t.span, "cannot have `throws`", "handle errors inside with `try { ... } catch (e) { ... }`, and give back `null` or a value that says what went wrong");
        }
        if let Some(p) = params.iter().find(|p| p.mode == Mode::Mut) {
            return no(p.name.span, "cannot change what it is given", "use a `Shared`, or give back a new value");
        }
        if m.changes != Mode::Read {
            return no(name.span, "cannot change its object", "keep the changing part in a `Shared`");
        }
        let block = match body {
            FnBody::Expr(e) if ret.is_none() => return no(e.span, "has to say what it gives", "write `function name(): Int = ...`, for example"),
            FnBody::Expr(e) => Block { span: e.span, stmts: vec![Stmt { span: e.span, kind: SK::Expr(e) }] },
            FnBody::Block(b) => b,
            FnBody::None => return no(name.span, "needs a body", "add `{ ... }`"),
        };
        let given = params.iter().map(|p| Arg { name: None, mode: Mode::Read, span: name.span, expr: Expr { kind: EK::Name(p.name.s.clone()), span: name.span } }).collect();
        let ps = params.iter().map(|p| LambdaParam { pat: Pat::Name(p.name.clone()), ty: Some(p.ty.clone()) }).collect();
        let ps = if m.is_async { vec![] } else { ps };
        Ok((Expr { span: block.span, kind: EK::Lambda(Lambda { whole: true, params: Some(ps), body: block }) }, given))
    }

    /// One function, field, `static val` or `init { }` inside a class.
    fn member(&mut self) -> Res<Member> {
        self.deeper(Self::member_in)
    }
    fn member_in(&mut self) -> Res<Member> {
        let bare = std::mem::take(&mut self.bare);
        if self.word("init") && (self.is_at(1, "{") || self.is_at(1, "throws")) {
            self.bump();
            let throws = self.throws(false)?;
            return Ok(Member::Init(self.block()?, throws));
        }
        if self.is_type() {
            self.type_decl()?;
            return Ok(Member::Type);
        }
        let lo = self.span();
        let m = self.mods(true)?;
        if self.word("constructor") && self.is_at(1, "(") {
            return Ok(Member::Fun(self.constructor(m.private, m.native)?));
        }
        // `int age = 5` can change, as in Java, unless it is `final`.
        let front = !self.is("val") && !self.is("var") && (self.front_value(0) || self.front_list(0));
        if !self.is("val") && !self.is("var") && !front {
            let odd = match self.tok() {
                Tok::Ident(n) if self.is_at(1, ":") || self.is_at(1, "=") => {
                    return Err(Diag::error("syntax", self.span(), format!("`{n}` needs `val` or `var` in front"))
                        .help(format!("write `var {n}: String = \"\"`, for example, or put it in the constructor: `class Name({n}: String)`")));
                }
                Tok::Ident(s) if s == "companion" || s == "object" => Some("put `static` in front of the function or value instead"),
                _ => None,
            };
            if let Some(h) = odd {
                return Err(Diag::error("syntax", self.span(), format!("did not expect {} here", describe(self.tok()))).help(h));
            }
            return Ok(Member::Fun(self.fun_rest(m)?));
        }
        let before = if front { Some(self.front_ty()?) } else { None };
        let mutable = if front { !m.is_final && !m.is_abstract } else { self.bump().tok == Tok::Kw("var") };
        let name = self.name("a field name")?;
        let mut ty = if front { before } else if self.eat(":") { Some(self.ty()?) } else { None };
        let mut getter = Fun { getter: true, is_override: m.is_override, is_abstract: m.is_abstract, private: m.private, protected: m.protected, ..Fun::new(name.clone(), FnBody::None) };
        if self.accessor("get") {
            self.bump();
            (0..2).for_each(|_| drop(self.bump()));
            if m.is_static {
                return Err(Diag::error("syntax", name.span, format!("`{}` is worked out every time, so it cannot be `static`", name.s)).help("write a `static function`"));
            }
            getter.body = if self.eat("=") { FnBody::Expr(self.expr()?) } else { FnBody::Block(self.block()?) };
            if mutable {
                let (Some(t), true) = (&ty, self.accessor("set")) else {
                    return Err(Diag::error("syntax", name.span, format!("`{}` has a `get()` but no `set(value)`", name.s)).help("make it a `val`, or say what happens when it gets a new value: `set(value) { ... }`"));
                };
                let set = self.setter(&name, t.clone(), &m)?;
                self.made.push(set);
            }
            if ty.is_none() && matches!(getter.body, FnBody::Block(_)) {
                return Err(Diag::error("syntax", name.span, format!("`{}` needs a type", name.s)).help(format!("write `val {}: Int get() {{ ... }}`, for example", name.s)));
            }
            getter.ret = ty;
            return Ok(Member::Fun(getter));
        }
        if m.is_abstract {
            if ty.is_none() || mutable {
                return Err(Diag::error("syntax", name.span, "an abstract value is written `abstract val name: String`"));
            }
            getter.ret = ty;
            return Ok(Member::Fun(getter));
        }
        let init = if self.eat("=") { Some(self.expr()?) } else { None };
        if m.late {
            if !mutable {
                return Err(Diag::error("syntax", lo.to(name.span), "a `val` cannot be `late`, because it never changes").help(format!("write `late var {}`, or leave out `late` and give it its value in `init`", name.s)));
            }
            if m.is_static || init.is_some() || ty.is_none() {
                return Err(Diag::error("syntax", lo.to(name.span), "`late` is for a field that gets its value later").help(format!("write `late var {}: String`, for example", name.s)));
            }
            self.late.push(name.s.clone());
        }
        if m.is_static {
            if mutable {
                return Err(Diag::error("static-var", lo.to(name.span), "a static value cannot change: every part of the program shares it")
                    .help(format!("keep the changing part in a `Shared`: `static val {0} = Shared(0)`, and then `{0}.update {{ it + 1 }}`", name.s)));
            }
            let Some(init) = init else {
                return Err(Diag::error("syntax", name.span, format!("`{}` needs a value", name.s)).help("add `= ...`"));
            };
            return Ok(Member::Static(Global { name, ty, init }, m.private, m.protected));
        }
        if init.is_none() && self.word("by") && matches!(&self.at(1).tok, Tok::Ident(s) if s == "lazy") {
            let at = self.span();
            (0..2).for_each(|_| drop(self.bump()));
            if mutable {
                return Err(Diag::error("syntax", at, "a value that is worked out once cannot change").help("use `val`"));
            }
            let Some(t) = ty.filter(|t| !matches!(t.kind, TypeKind::Nullable(_))) else {
                return Err(Diag::error("syntax", name.span, format!("`{}` needs a type that is not nullable", name.s)).help(format!("write `val {}: Int by lazy {{ ... }}`, for example", name.s)));
            };
            // Kept in a hidden `Shared`, and worked out by the first one who asks.
            let body = self.block()?;
            let nm = |s: &str| Name { s: s.into(), span: at };
            let ex = |kind| Expr { kind, span: at };
            let inner = nm(&format!("${}", name.s));
            let maybe = Type { kind: TypeKind::Nullable(Box::new(t.clone())), span: t.span };
            let kept = || ex(EK::Field { obj: Box::new(ex(EK::This)), name: inner.clone(), safe: false });
            let ask = |obj: Expr, f: &str, args: Vec<Expr>| ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(obj), name: nm(f), safe: false })), targs: vec![], args: args.into_iter().map(|expr| Arg { name: None, mode: Mode::Read, span: at, expr }).collect() });
            let made = || ex(EK::Name("$made".into()));
            let whole = Expr { span: body.span, kind: EK::Block(body) };
            let first = Block {
                span: at,
                stmts: vec![
                    Stmt { span: at, kind: SK::Let { mutable: false, pat: Pat::Name(nm("$made")), ty: Some(t.clone()), init: whole } },
                    Stmt { span: at, kind: SK::Expr(ask(kept(), "set", vec![ask(made(), "clone", vec![])])) },
                    Stmt { span: at, kind: SK::Expr(made()) },
                ],
            };
            getter.body = FnBody::Expr(ex(EK::Binary(BinOp::Elvis, Box::new(ask(kept(), "get", vec![])), Box::new(ex(EK::Block(first))))));
            getter.ret = Some(t);
            self.made.push(getter);
            let shared = Type { kind: TypeKind::Named("Shared".into(), vec![maybe]), span: at };
            let empty = ex(EK::Call { callee: Box::new(ex(EK::Name("Shared".into()))), targs: vec![], args: vec![Arg { name: None, mode: Mode::Read, span: at, expr: ex(EK::Null) }] });
            return Ok(Member::Field(Field { name: inner, ty: Some(shared), mutable: false, private: true, protected: false, is_override: false, init: Some(empty), many: false }));
        }
        if ty.is_none() {
            ty = init.as_ref().and_then(plain_type);
        }
        if let (true, Some(t)) = (init.is_some() && (self.accessor("get") || self.accessor("set")), ty.clone()) {
            // The value itself lives in a hidden field, called `field` in here.
            let inner = Name { s: format!("${}", name.s), span: name.span };
            let old = self.kept.replace(inner.clone());
            let ex = |kind| Expr { kind, span: name.span };
            let field = ex(EK::Field { obj: Box::new(ex(EK::This)), name: inner.clone(), safe: false });
            let copy = ex(EK::Field { obj: Box::new(field), name: Name { s: "clone".into(), span: name.span }, safe: false });
            getter.body = FnBody::Expr(ex(EK::Call { callee: Box::new(copy), targs: vec![], args: vec![] }));
            getter.ret = Some(t.clone());
            let mut set = None;
            while self.accessor("get") || self.accessor("set") {
                if self.accessor("set") {
                    set = Some(self.setter(&name, t.clone(), &m)?);
                } else {
                    (0..3).for_each(|_| drop(self.bump()));
                    getter.body = if self.eat("=") { FnBody::Expr(self.expr()?) } else { FnBody::Block(self.block()?) };
                }
            }
            self.kept = old;
            if set.is_none() && mutable {
                return Err(Diag::error("syntax", name.span, format!("`{}` has a `get()` but no `set(value)`", name.s)).help("add `set(value) { field = value }`"));
            }
            self.made.push(getter);
            self.made.extend(set);
            return Ok(Member::Field(Field { name: inner, ty, mutable: true, private: true, protected: false, is_override: false, init, many: false }));
        }
        if ty.is_none() && init.is_some() && !bare {
            return Err(Diag::error("syntax", name.span, format!("field `{}` needs a type", name.s)).help(format!("write `{}: Int = ...`, for example", name.s)));
        }
        Ok(Member::Field(Field { name, ty, mutable, private: m.private, protected: m.protected, is_override: m.is_override, init, many: false }))
    }

    /// `get()` or `set(value)` of a property.
    fn accessor(&self, w: &str) -> bool {
        self.word(w) && self.is_at(1, "(") && (w == "set" || self.is_at(2, ")"))
    }
    fn setter(&mut self, prop: &Name, ty: Type, m: &Mods) -> Res<Fun> {
        let lo = self.bump().span;
        self.expect("(")?;
        let name = self.name("a name for the new value")?;
        if self.eat(":") {
            self.ty()?;
        }
        self.expect(")")?;
        let body = if self.eat("=") { FnBody::Expr(self.expr()?) } else { FnBody::Block(self.block()?) };
        if matches!(body, FnBody::Expr(_)) {
            return Err(Diag::error("syntax", lo, "`set` does something, so it needs a block").help("write `set(value) { ... }`"));
        }
        let f = Fun::new(Name { s: format!("$set_{}", prop.s), span: prop.span }, body);
        let params = vec![Param { name, mode: Mode::Own, ty, default: None, many: false }];
        Ok(Fun { self_mode: Mode::Mut, params, is_override: m.is_override, private: m.private, protected: m.protected, ..f })
    }

    /// `constructor(name: String) : this(name, 0)`, another way to make an object.
    fn constructor(&mut self, private: bool, native: bool) -> Res<Fun> {
        let span = self.bump().span;
        self.expect("(")?;
        let mut params = self.list(")", |p| p.param())?;
        if native {
            let throws = self.throws(true)?;
            return Ok(Fun { params, is_static: true, private, native, throws, ..Fun::new(Name { s: "$new".into(), span }, FnBody::None) });
        }
        params.iter_mut().for_each(|p| p.mode = Mode::Own);
        let throws = self.throws(false)?;
        if !self.is(":") || !self.is_at(1, "this") {
            return Err(Diag::error("syntax", span, "another constructor has to use the main one").help("write `constructor(name: String) : this(name, 0)`"));
        }
        self.bump();
        self.bump();
        self.expect("(")?;
        let args = self.args()?;
        let ex = |kind| Expr { kind, span };
        let mut body = ex(EK::Call { callee: Box::new(ex(EK::Name("$new".into()))), targs: vec![], args });
        if throws.is_some() {
            body = ex(EK::Try(Box::new(body)));
        }
        if self.is("{") && !self.nl() {
            // What it does afterwards is a hidden function of the new object.
            let from = self.pos;
            let block = self.block()?;
            let mut said = HashSet::new();
            words(&self.toks[from..self.pos], &mut said);
            let used: Vec<Param> = params.iter().filter(|p| said.contains(&p.name.s)).cloned().collect();
            let nm = |s: String| Name { s, span };
            let after = nm(format!("$after{}", from));
            let made = || ex(EK::Name("$object".into()));
            let args = used.iter().map(|p| Arg { name: None, mode: Mode::Own, span, expr: ex(EK::Name(p.name.s.clone())) }).collect();
            let call = ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(made()), name: after.clone(), safe: false })), targs: vec![], args });
            self.made.push(Fun { self_mode: Mode::Mut, private: true, params: used, ..Fun::new(after, FnBody::Block(block)) });
            let stmts = vec![
                Stmt { span, kind: SK::Let { mutable: true, pat: Pat::Name(nm("$object".into())), ty: None, init: body } },
                Stmt { span, kind: SK::Expr(call) },
                Stmt { span, kind: SK::Expr(ex(EK::Return(Some(Box::new(made()))))) },
            ];
            return Ok(Fun { params, is_static: true, private, throws, ..Fun::new(Name { s: "$new".into(), span }, FnBody::Block(Block { stmts, span })) });
        }
        Ok(Fun { params, is_static: true, private, throws, ..Fun::new(Name { s: "$new".into(), span }, FnBody::Expr(body)) })
    }

    /// `val String.half: Int get() = size / 2`
    fn ext_val(&mut self) -> Res<Fun> {
        self.expect("val")?;
        let tparams = self.tparams()?;
        let recv = self.ty()?;
        self.expect(".")?;
        let name = self.name("a name")?;
        self.expect(":")?;
        let ret = self.ty()?;
        if !self.word("get") {
            return self.fail("`get()`");
        }
        self.bump();
        self.expect("(")?;
        self.expect(")")?;
        let body = if self.eat("=") { FnBody::Expr(self.expr()?) } else { FnBody::Block(self.block()?) };
        Ok(Fun { tparams, recv: Some(recv), getter: true, ret: Some(ret), ..Fun::new(name, body) })
    }

    /// `throws NotFound, String`: several become one type that can be each of them.
    fn throws(&mut self, native: bool) -> Res<Option<Type>> {
        if !self.eat("throws") {
            return Ok(None);
        }
        let first = self.ty()?;
        let mut all = vec![first];
        while self.eat(",") {
            all.push(self.ty()?);
        }
        if all.len() == 1 {
            return Ok(all.pop());
        }
        let span = all[0].span.to(all.last().unwrap().span);
        let mut names = vec![];
        for t in &all {
            let TypeKind::Named(n, _) = &t.kind else {
                return Err(Diag::error("syntax", t.span, "only classes, enums and `String` can be in a list after `throws`"));
            };
            let n = n.rsplit('.').next().unwrap().to_string();
            if names.contains(&n) {
                return Err(Diag::error("duplicate", t.span, format!("`{n}` is in this list twice")));
            }
            names.push(n);
        }
        if native {
            return Err(Diag::error("native", span, "a native function can only fail with one type").help("make an `enum` with a case for each"));
        }
        names.sort();
        all.sort_by_key(|t| if let TypeKind::Named(n, _) = &t.kind { n.rsplit('.').next().unwrap().to_string() } else { String::new() });
        let name = Name { s: names.join(" or "), span };
        if !self.types.enums.iter().any(|e| e.name.s == name.s) {
            let field = |t: Type| Field { name: Name { s: "error".into(), span }, ty: Some(t), mutable: false, private: false, protected: false, is_override: false, init: None, many: false };
            let variants = all.into_iter().enumerate().map(|(i, t)| Variant { name: Name { s: format!("E{i}"), span: t.span }, fields: vec![field(t)] }).collect();
            self.types.enums.push(Enum { name: name.clone(), tparams: vec![], variants, ifaces: vec![], methods: vec![] });
        }
        Ok(Some(Type { kind: TypeKind::Named(name.s, vec![]), span }))
    }

    /// `object : Shape { ... }`: a class that is used once. Its functions are lambdas,
    /// so they can use what is around them.
    fn nameless(&mut self) -> Res<Expr> {
        let span = self.bump().span;
        self.bump();
        let (mut parent, mut ifaces, mut called) = (None, vec![], String::new());
        loop {
            let t = self.ty()?;
            if let (TypeKind::Named(n, _), true) = (&t.kind, called.is_empty()) {
                called = n.rsplit('.').next().unwrap().to_string();
            }
            if self.is("(") && !self.nl() {
                self.bump();
                parent = Some((t, self.args()?));
            } else {
                ifaces.push(t);
            }
            if !self.eat(",") {
                break;
            }
        }
        self.nameless += 1;
        let ex = |kind| Expr { kind, span };
        let nm = |s: String| Name { s, span };
        let name = nm(format!("{called}${}", self.nameless));
        let (mut stmts, mut ctor, mut methods, mut args) = (vec![], vec![], vec![], vec![]);
        let made = std::mem::take(&mut self.made);
        self.members(|p| {
            let named = |at: Span, why: &str| Err(Diag::error("syntax", at, format!("an object without a class {why}")).help("give the class a name: `class Name : Shape { ... }`"));
            p.bare = true;
            match p.member()? {
                Member::Fun(f) if f.is_static || !f.tparams.is_empty() || f.throws.is_some() || f.self_mode != Mode::Read || f.params.iter().any(|p| p.mode != Mode::Read || p.many || p.default.is_some()) => {
                    named(f.name.span, "can only have plain functions, without `throws`, `mutate`, `own` or type parameters")?;
                }
                Member::Fun(f) => {
                    let block = match f.body.clone() {
                        FnBody::Expr(e) if f.ret.is_none() => {
                            return Err(Diag::error("syntax", e.span, format!("`{}` has to say here what it gives", f.name.s)).help(format!("write `function {}(...): Int = ...`, for example", f.name.s)));
                        }
                        FnBody::Expr(e) => Block { span: e.span, stmts: vec![Stmt { span: e.span, kind: SK::Expr(e) }] },
                        FnBody::Block(b) => b,
                        FnBody::None => return named(f.name.span, "has to say what its functions do"),
                    };
                    let at = f.name.span;
                    let ex = |kind| Expr { kind, span: at };
                    let field = Name { s: format!("$code{}", ctor.len()), span: at };
                    let ret = f.ret.clone().unwrap_or(Type { kind: TypeKind::Named("Unit".into(), vec![]), span: at });
                    let ty = Type { kind: TypeKind::Fn(f.params.iter().map(|p| p.ty.clone()).collect(), Box::new(ret)), span: at };
                    let params = f.params.iter().map(|p| LambdaParam { pat: Pat::Name(p.name.clone()), ty: Some(p.ty.clone()) }).collect();
                    let code = Expr { span: block.span, kind: EK::Lambda(Lambda { whole: true, params: Some(params), body: block }) };
                    args.push(Arg { name: None, mode: Mode::Read, span: at, expr: code });
                    ctor.push(Field { name: field.clone(), ty: Some(ty), mutable: false, private: true, protected: false, is_override: false, init: None, many: false });
                    let given = f.params.iter().map(|p| Arg { name: None, mode: Mode::Read, span: at, expr: ex(EK::Name(p.name.s.clone())) }).collect();
                    let callee = ex(EK::Field { obj: Box::new(ex(EK::This)), name: field, safe: false });
                    let call = ex(EK::Call { callee: Box::new(callee), targs: vec![], args: given });
                    let stmt = SK::Expr(if f.ret.is_some() { ex(EK::Return(Some(Box::new(call)))) } else { call });
                    methods.push(Fun { body: FnBody::Block(Block { span: at, stmts: vec![Stmt { span: at, kind: stmt }] }), ..f });
                }
                Member::Field(f) if f.mutable => {
                    let n = f.name.s;
                    return Err(Diag::error("syntax", f.name.span, "an object without a class cannot have a `var`").help(format!("use `val {n} = Shared(...)`, and `{n}.update {{ ... }}`, or give the class a name")));
                }
                Member::Field(Field { name, ty, init: Some(init), .. }) => stmts.push(Stmt { span: name.span, kind: SK::Let { mutable: false, pat: Pat::Name(name), ty, init } }),
                Member::Field(f) => return Err(Diag::error("syntax", f.name.span, format!("`{}` needs a value", f.name.s)).help("add `= ...`")),
                Member::Static(g, ..) => return named(g.name.span, "cannot have `static` values"),
                Member::Init(b, _) => stmts.extend(b.stmts),
                Member::Type => {}
            }
            Ok(())
        })?;
        let extra = std::mem::replace(&mut self.made, made);
        if let Some(f) = extra.first() {
            return Err(Diag::error("syntax", f.name.span, "an object without a class can only have plain functions and values").help("give the class a name: `class Name : Shape { ... }`"));
        }
        stmts.push(Stmt { span, kind: SK::Expr(ex(EK::Call { callee: Box::new(ex(EK::Name(name.s.clone()))), targs: vec![], args })) });
        self.types.classes.push(Class { name, data: false, tparams: vec![], ctor, props: vec![], parent, is_abstract: false, is_final: true, sealed: false, private_ctor: false, object: false, native: false, ifaces, helpers: vec![], methods, late: vec![], statics: vec![] });
        Ok(ex(EK::Block(Block { stmts, span })))
    }

    fn fun(&mut self, in_type: bool) -> Res<Fun> {
        let m = self.mods(in_type)?;
        self.fun_rest(m)
    }

    fn fun_rest(&mut self, mut m: Mods) -> Res<Fun> {
        // `function size(): Int` or `int size()`
        let front = self.front_at(0).is_some_and(|k| self.is_at(k + 1, "("));
        if !front {
            self.expect("fun")?;
        }
        let tparams = self.tparams()?;
        let before = if front { Some(self.front_ty()?) } else { None };
        // `function Type.name(` is an extension; `function name(` is not.
        let mut recv = None;
        if !m.in_type && !front {
            recv = self.attempt(|p| {
                let t = p.ty()?;
                // `function String?.orEmpty()`
                if p.eat("?.") {
                    let span = t.span;
                    return Ok(Type { kind: TypeKind::Nullable(Box::new(t)), span });
                }
                p.expect(".")?;
                Ok(t)
            });
        }
        let name = self.name("a function name")?;
        self.expect("(")?;
        let params = self.list(")", |p| p.param())?;
        if let Some(p) = params.iter().rev().skip(1).find(|p| p.many) {
            return Err(Diag::error("syntax", p.name.span, format!("`{}` takes the rest of the values, so it has to come last", p.name.s)));
        }
        if self.is(":") && self.at(1).nl {
            return Err(Diag::error("syntax", self.span(), "expected a type or `{` here").help("the lines of a function go between `{` and `}`"));
        }
        if front && self.is(":") {
            return Err(Diag::error("syntax", self.span(), format!("`{}` already says what it gives, in front of its name", name.s)).help(format!("write `int {0}()` or `function {0}(): Int`, not both", name.s)));
        }
        let ret = match before {
            Some(Type { kind: TypeKind::Named(n, _), .. }) if n == "Unit" => None,
            Some(t) => Some(t),
            None => if self.eat(":") || self.eat("->") { Some(self.ty()?) } else { None },
        };
        let throws = self.throws(m.native)?;
        self.yields.push(None);
        let mut body = if self.eat("=") {
            FnBody::Expr(self.expr()?)
        } else if self.is("{") {
            FnBody::Block(self.block()?)
        } else {
            FnBody::None
        };
        if let (Some(Some(at)), FnBody::Block(b)) = (self.yields.pop(), &mut body) {
            generator(b, ret.as_ref(), at)?;
        }
        let mut ret = ret;
        let span = name.span;
        let ex = |kind| Expr { kind, span };
        let give = |e: Expr| FnBody::Block(Block { span, stmts: vec![Stmt { span, kind: SK::Expr(ex(EK::Return(Some(Box::new(e))))) }] });
        let unit = Type { kind: TypeKind::Named("Unit".into(), vec![]), span };
        let arg = |expr| Arg { name: None, mode: Mode::Read, span, expr };
        if !m.around.is_empty() {
            let is_async = std::mem::take(&mut m.is_async);
            let (mut f, given) = self.wrapped(&name, &params, &ret, &throws, &m, body)?;
            // The lambda has to say what it takes and gives.
            let ty = Type { kind: TypeKind::Fn(params.iter().map(|p| p.ty.clone()).collect(), Box::new(ret.clone().unwrap_or(unit.clone()))), span };
            for e in m.around.iter().rev() {
                let own = Stmt { span, kind: SK::Let { mutable: false, pat: Pat::Name(Name { s: "$own".into(), span }), ty: Some(ty.clone()), init: f } };
                let own_it = arg(ex(EK::Name("$own".into())));
                let (callee, args) = match &e.kind {
                    EK::Call { callee, args, .. } => ((**callee).clone(), args.iter().cloned().chain([own_it]).collect()),
                    _ => (e.clone(), vec![own_it]),
                };
                let made = Expr { span: e.span, kind: EK::Call { callee: Box::new(callee), targs: vec![], args } };
                f = ex(EK::Block(Block { span, stmts: vec![own, Stmt { span, kind: SK::Expr(made) }] }));
            }
            let hold = Stmt { span, kind: SK::Let { mutable: false, pat: Pat::Name(Name { s: "$all".into(), span }), ty: Some(ty), init: f } };
            let call = ex(EK::Call { callee: Box::new(ex(EK::Name("$all".into()))), targs: vec![], args: given });
            let last = if ret.is_some() { ex(EK::Return(Some(Box::new(call)))) } else { call };
            body = FnBody::Block(Block { span, stmts: vec![hold, Stmt { span, kind: SK::Expr(last) }] });
            m.around.clear();
            m.is_async = is_async;
        }
        if m.is_async {
            let (f, _) = self.wrapped(&name, &params, &ret, &throws, &m, body)?;
            let of = ret.take().unwrap_or(unit);
            body = give(ex(EK::Call { callee: Box::new(ex(EK::Name("spawn".into()))), targs: vec![of.clone()], args: vec![arg(f)] }));
            ret = Some(Type { span: of.span, kind: TypeKind::Named("Task".into(), vec![of]) });
        }
        if m.native && !matches!(body, FnBody::None) {
            return Err(Diag::error("native", name.span, format!("the body of `{}` is in the other language, so it cannot have one here", name.s)).help("remove `native`, or the body"));
        }
        Ok(Fun {
            name,
            tparams,
            recv,
            self_mode: m.changes,
            is_static: m.is_static,
            is_override: m.is_override,
            is_abstract: m.is_abstract,
            is_final: m.is_final,
            private: m.private,
            protected: m.protected,
            getter: false,
            native: m.native,
            old: m.old,
            params,
            ret,
            throws,
            body,
        })
    }

    fn param(&mut self) -> Res<Param> {
        let mode = self.mode();
        if self.is("val") || self.is("var") {
            return Err(Diag::error("syntax", self.span(), "function parameters do not take `val` or `var`"));
        }
        // `int amount`
        let front = if self.front_at(0).is_some() {
            let mut t = self.front_ty()?;
            let many = self.many(&mut t);
            Some((t, many))
        } else {
            None
        };
        let name = self.name("a parameter name")?;
        if front.is_none() && !self.is(":") {
            return Err(Diag::error("syntax", name.span, format!("parameter `{}` needs a type", name.s))
                .help(format!("write `{}: Int`, for example", name.s)));
        }
        let (mode, ty, many) = if let Some((ty, many)) = front {
            (mode, ty, many)
        } else {
            self.bump();
            let mode = if mode == Mode::Read { self.mode() } else { mode };
            let mut ty = self.ty()?;
            let many = self.many(&mut ty);
            (mode, ty, many)
        };
        let mut default = if self.eat("=") { Some(self.expr()?) } else { None };
        if many && default.is_none() {
            default = Some(Expr { kind: EK::List(vec![]), span: name.span });
        }
        Ok(Param { name, mode, ty, default, many })
    }
    /// `String...`
    fn many(&mut self, ty: &mut Type) -> bool {
        let many = self.is("..") && self.is_at(1, ".");
        if many {
            self.bump();
            let span = ty.span.to(self.bump().span);
            *ty = Type { kind: TypeKind::Named("List".into(), vec![ty.clone()]), span };
        }
        many
    }

    fn mode(&mut self) -> Mode {
        if self.eat("mut") {
            Mode::Mut
        } else if self.eat("own") {
            Mode::Own
        } else {
            Mode::Read
        }
    }

    /// A constructor parameter, or a value that an enum variant holds.
    fn field(&mut self) -> Res<Field> {
        let m = self.mods(true)?;
        let mutable = self.eat("var");
        if !mutable {
            self.eat("val");
        }
        let mut ty = if self.front_at(0).is_some() { Some(self.front_ty()?) } else { None };
        let mut many = ty.as_mut().is_some_and(|t| self.many(t));
        let name = self.name("a field name")?;
        if ty.is_none() && self.eat(":") {
            let mut t = self.ty()?;
            many = self.many(&mut t);
            ty = Some(t);
        }
        let mut init = if self.eat("=") { Some(self.expr()?) } else { None };
        if many && init.is_none() {
            init = Some(Expr { kind: EK::List(vec![]), span: name.span });
        }
        // `var score = 0` is clear enough without a type.
        let ty = ty.or_else(|| init.as_ref().and_then(plain_type));
        if ty.is_none() {
            return Err(Diag::error("syntax", name.span, format!("field `{}` needs a type", name.s))
                .help(format!("write `{}: Int`, for example", name.s)));
        }
        Ok(Field { name, ty, mutable, private: m.private, protected: m.protected, is_override: m.is_override, init, many })
    }

    fn ifaces(&mut self) -> Res<Vec<Type>> {
        let mut out = vec![];
        if self.eat(":") {
            out.push(self.ty()?);
            while self.eat(",") {
                out.push(self.ty()?);
            }
        }
        Ok(out)
    }

    fn class(&mut self, data: bool, inner: Option<Span>) -> Res<Class> {
        if !self.word("object") {
            self.expect("class")?;
        } else {
            self.bump();
        }
        let name = self.name("a class name")?;
        let mut tparams = self.tparams()?;
        // An `inner` class keeps the object it was made in.
        let mut around = None;
        if let Some(at) = inner {
            let Some(Some((n, tps))) = self.outers.last().cloned() else {
                return Err(Diag::error("syntax", at, "an `inner` class has to be inside of another class").help("leave out `inner`"));
            };
            let args = tps.iter().map(|t: &TParam| Type { kind: TypeKind::Named(t.name.s.clone(), vec![]), span: at }).collect();
            let own = std::mem::replace(&mut tparams, tps);
            tparams.extend(own);
            around = Some((Name { s: "$outer".into(), span: name.span }, Type { kind: TypeKind::Named(n.s, args), span: at }));
        }
        let private_ctor = self.is("private") && (self.is_at(1, "(") || self.is_at(2, "("));
        if private_ctor {
            self.bump();
        }
        if self.word("constructor") && self.is_at(1, "(") {
            self.bump();
        }
        let mut ctor = if self.eat("(") { self.list(")", |p| p.field())? } else { vec![] };
        if let Some((n, t)) = &around {
            ctor.insert(0, Field { name: n.clone(), ty: Some(t.clone()), mutable: false, private: false, protected: false, is_override: false, init: None, many: false });
        }
        let mut parent = None;
        let mut ifaces = vec![];
        let mut helpers = vec![];
        if self.eat(":") {
            loop {
                let t = self.ty()?;
                if self.is("(") && !self.nl() {
                    self.bump();
                    let args = self.args()?;
                    if parent.is_some() {
                        return Err(Diag::error("inheritance", t.span, "a class can only have one parent class").help("use interfaces for the rest"));
                    }
                    parent = Some((t, args));
                } else {
                    if self.word("by") && !self.nl() {
                        self.bump();
                        let who = self.name("the name of a value of this class")?;
                        if !ctor.iter().any(|f| f.name.s == who.s) {
                            return Err(Diag::error("syntax", who.span, format!("`{}` has to be in the constructor", who.s)).help(format!("write `class {}(val {}: ...) : ... by {}`", name.s, who.s, who.s)));
                        }
                        helpers.push((t.clone(), who));
                    }
                    ifaces.push(t);
                }
                if !self.eat(",") {
                    break;
                }
            }
        }
        let (mut props, mut methods, mut statics) = (vec![], vec![], vec![]);
        let mut setup: Option<Block> = None;
        let mut fails: Option<Type> = None;
        let mut late = vec![];
        let outer = std::mem::take(&mut self.late);
        self.outers.push(Some((name.clone(), tparams.clone())));
        if !self.nl() && self.is("{") {
            self.members(|p| {
                match p.member()? {
                    Member::Fun(f) => methods.push(f),
                    Member::Static(g, private, protected) => statics.push((g, private, protected)),
                    Member::Init(b, throws) => {
                        if let (Some(a), Some(b)) = (&fails, &throws) {
                            if !matches!((&a.kind, &b.kind), (TypeKind::Named(x, _), TypeKind::Named(y, _)) if x == y) {
                                return Err(Diag::error("syntax", b.span, "all `init` blocks of a class have to fail with the same thing").help("put both after `throws` in one `init`: `init throws A, B { ... }`"));
                            }
                        }
                        fails = fails.take().or(throws);
                        match &mut setup {
                            Some(s) => s.stmts.extend(b.stmts),
                            None => setup = Some(b),
                        }
                    }
                    Member::Field(f) if f.init.is_none() && p.word("by") => {
                        return Err(Diag::error("syntax", p.span(), "did not expect `by` here")
                            .help(format!("give the value directly, or work it out once: `val {}: Int by lazy {{ ... }}`", f.name.s)));
                    }
                    Member::Field(f) => {
                        props.push(f);
                        // `int width, height`
                        while p.is(",") && matches!(p.at(1).tok, Tok::Ident(_)) {
                            p.bump();
                            let first = props.last().unwrap().clone();
                            let name = p.name("a field name")?;
                            let ty = if p.eat(":") { Some(p.ty()?) } else { None };
                            let init = if p.eat("=") { Some(p.expr()?) } else { None };
                            let ty = ty.or_else(|| init.as_ref().filter(|_| first.ty.is_none()).and_then(plain_type)).or(first.ty.clone());
                            props.push(Field { name, ty, init, ..first });
                        }
                    }
                    Member::Type => {}
                }
                methods.append(&mut p.made);
                Ok(())
            })?;
        }
        self.outers.pop();
        let said = std::mem::replace(&mut self.late, outer);
        for f in props.iter_mut().filter(|f| f.init.is_none()) {
            let given = setup.as_ref().is_some_and(|b| gives(b, &f.name.s));
            if said.contains(&f.name.s) {
                late.push(f.name.s.clone());
                continue;
            }
            let Some(ty) = &f.ty else {
                return Err(Diag::error("syntax", f.name.span, format!("`{}` needs a type or a starting value", f.name.s)).help("add `= ...`"));
            };
            if given {
                late.push(f.name.s.clone());
            } else if !f.mutable {
                return Err(Diag::error("syntax", f.name.span, format!("`{}` needs a value", f.name.s))
                    .help("add `= ...`, give it one in an `init { ... }` block, or move it into the constructor: `class Name(...)`"));
            }
            // Numbers start at zero, as in Java.
            let ex = |kind| Expr { kind, span: f.name.span };
            f.init = match &ty.kind {
                TypeKind::Named(n, _) if n == "Int" => Some(ex(EK::Int(0))),
                TypeKind::Named(n, _) if n == "Float" => Some(ex(EK::Float(0.0))),
                TypeKind::Named(n, _) if n == "Bool" => Some(ex(EK::Bool(false))),
                TypeKind::Nullable(_) => Some(ex(EK::Null)),
                _ if given => None,
                _ => {
                    return Err(Diag::error("syntax", f.name.span, format!("`{}` needs a starting value", f.name.s))
                        .help(format!("add `= ...`, move it into the constructor, or write `late` in front if it gets its value later: `late var {}`", f.name.s)));
                }
            };
        }
        if let (Some(b), Some(t)) = (&setup, &fails) {
            // Making an object can fail, so that is a function that does both steps.
            let span = b.span;
            if around.is_some() {
                return Err(Diag::error("syntax", span, "the `init` of an `inner` class cannot fail").help("check it in a function that makes the object"));
            }
            let ex = |kind| Expr { kind, span };
            let nm = |s: &str| Name { s: s.into(), span };
            let args = ctor.iter().map(|f| Arg { name: None, mode: Mode::Own, span, expr: ex(EK::Name(f.name.s.clone())) }).collect();
            let made = || ex(EK::Name("$object".into()));
            let main = ex(EK::Call { callee: Box::new(ex(EK::Name("$main".into()))), targs: vec![], args });
            let begin = ex(EK::Field { obj: Box::new(made()), name: nm("$begin"), safe: false });
            let begin = ex(EK::Try(Box::new(ex(EK::Call { callee: Box::new(begin), targs: vec![], args: vec![] }))));
            let stmts = vec![
                Stmt { span, kind: SK::Let { mutable: true, pat: Pat::Name(nm("$object")), ty: None, init: main } },
                Stmt { span, kind: SK::Expr(begin) },
                Stmt { span, kind: SK::Expr(ex(EK::Return(Some(Box::new(made()))))) },
            ];
            let params = ctor.iter().map(|f| Param { name: f.name.clone(), mode: Mode::Own, ty: f.ty.clone().unwrap(), default: f.init.clone(), many: f.many }).collect();
            methods.push(Fun { params, is_static: true, private: private_ctor, throws: Some(t.clone()), ..Fun::new(Name { s: "$new".into(), span: name.span }, FnBody::Block(Block { stmts, span })) });
        }
        if let Some(b) = setup {
            let name = Name { s: if fails.is_some() { "$begin" } else { "$init" }.into(), span: b.span };
            methods.push(Fun { self_mode: Mode::Mut, private: true, throws: fails, ..Fun::new(name, FnBody::Block(b)) });
        }
        let tps: Vec<Type> = tparams.iter().map(|t| Type { kind: TypeKind::Named(t.name.s.clone(), vec![]), span: t.name.span }).collect();
        for f in methods.iter_mut().filter(|f| f.name.s == "$new") {
            f.ret = Some(Type { kind: TypeKind::Named(name.s.clone(), tps.clone()), span: name.span });
            if let Some((name, ty)) = &around {
                f.params.insert(0, Param { name: name.clone(), ty: ty.clone(), ..self.plain_param(name.span) });
            }
        }
        Ok(Class { name, data, tparams, ctor, props, parent, is_abstract: false, is_final: false, sealed: false, private_ctor, object: false, native: false, ifaces, helpers, methods, late, statics })
    }

    fn plain_param(&self, span: Span) -> Param {
        Param { name: Name { s: String::new(), span }, ty: Type { kind: TypeKind::Named(String::new(), vec![]), span }, mode: Mode::Read, default: None, many: false }
    }

    fn members(&mut self, mut f: impl FnMut(&mut Self) -> Res<()>) -> Res<()> {
        self.expect("{")?;
        let depth = std::mem::replace(&mut self.depth, 0);
        while !self.is("}") {
            if self.eat(";") {
                continue;
            }
            if *self.tok() == Tok::Eof {
                return self.fail("`}`");
            }
            f(self)?;
            self.end_of_stmt()?;
        }
        self.bump();
        self.depth = depth;
        Ok(())
    }

    fn enum_(&mut self) -> Res<Enum> {
        self.outers.push(None);
        let r = self.enum_in();
        self.outers.pop();
        r
    }
    fn enum_in(&mut self) -> Res<Enum> {
        self.expect("enum")?;
        self.eat("class");
        let name = self.name("an enum name")?;
        let tparams = self.tparams()?;
        // `enum Planet(mass: Float) { Earth(5.97), Mars(0.64) }`
        let shared = if self.is("(") && !self.nl() {
            self.bump();
            self.list(")", |p| p.field())?
        } else {
            vec![]
        };
        let ifaces = self.ifaces()?;
        let (mut variants, mut methods) = (vec![], vec![]);
        let mut given: Vec<Vec<Arg>> = vec![];
        self.members(|p| {
            if p.is_type() {
                return p.type_decl();
            }
            if DECL.iter().any(|d| p.is(d)) || p.is_member() {
                let at = p.span();
                match p.member()? {
                    Member::Fun(f) => methods.push(f),
                    _ => return Err(Diag::error("syntax", at, "an enum has no fields of its own; each variant holds its own values").help("write them after the variant: `Circle(radius: Float)`")),
                }
                return Ok(());
            }
            loop {
                let name = p.name("a variant name")?;
                if !shared.is_empty() {
                    given.push(if p.eat("(") { p.args()? } else { vec![] });
                }
                let fields = if p.eat("(") { p.list(")", |p| p.field())? } else { vec![] };
                variants.push(Variant { name, fields });
                if !p.eat(",") || !matches!(p.tok(), Tok::Ident(_)) {
                    return Ok(());
                }
            }
        })?;
        for (i, f) in shared.iter().enumerate() {
            let mut arms = vec![];
            for (v, args) in variants.iter().zip(&given) {
                let hit = args.iter().find(|a| a.name.as_ref().is_some_and(|n| n.s == f.name.s)).or(args.get(i).filter(|a| a.name.is_none()));
                let Some(body) = hit.map(|a| a.expr.clone()).or(f.init.clone()) else {
                    return Err(Diag::error("argument-count", v.name.span, format!("`{}` does not say what its `{}` is", v.name.s, f.name.s)));
                };
                if args.len() > shared.len() {
                    return Err(Diag::error("argument-count", v.name.span, format!("`{}` gives {} values, but there are only {}", v.name.s, args.len(), shared.len())));
                }
                let span = body.span;
                arms.push(Arm { pats: vec![Pattern { kind: PK::Name(vec![v.name.clone()], None), span }], guard: None, body, span });
            }
            let span = f.name.span;
            let ex = |kind| Expr { kind, span };
            let body = ex(EK::When { mode: Mode::Read, subject: Some(Box::new(ex(EK::This))), arms });
            methods.push(Fun { getter: true, ret: f.ty.clone(), private: f.private, ..Fun::new(f.name.clone(), FnBody::Expr(body)) });
        }
        Ok(Enum { name, tparams, variants, ifaces, methods })
    }

    fn interface(&mut self) -> Res<Interface> {
        self.outers.push(None);
        let r = self.interface_in();
        self.outers.pop();
        r
    }
    fn interface_in(&mut self) -> Res<Interface> {
        self.expect("interface")?;
        let name = self.name("an interface name")?;
        let tparams = self.tparams()?;
        let parents = self.ifaces()?;
        let (mut methods, mut shared, mut statics) = (vec![], vec![], vec![]);
        if self.nl() || !self.is("{") {
            return Ok(Interface { name, sealed: false, tparams, parents, methods });
        }
        self.members(|p| {
            match p.member()? {
                Member::Fun(f) if f.is_static => shared.push(f),
                Member::Fun(f) => methods.push(f),
                Member::Field(Field { name, ty: ty @ Some(_), init: None, mutable: false, .. }) => {
                    methods.push(Fun { getter: true, ret: ty, ..Fun::new(name, FnBody::None) });
                }
                Member::Field(f) => {
                    return Err(Diag::error("syntax", f.name.span, "an interface cannot hold a value, only ask for one").help(format!("write `val {}: Int`, and the classes provide it", f.name.s)));
                }
                Member::Static(g, private, protected) => statics.push((g, private, protected)),
                Member::Type => {}
                Member::Init(b, _) => return Err(Diag::error("syntax", b.span, "an interface has nothing to set up").help("only classes have `init`")),
            }
            Ok(())
        })?;
        if !shared.is_empty() || !statics.is_empty() {
            // They live in a hidden class next to it.
            let name = Name { s: beside(&name.s), span: name.span };
            self.types.classes.push(Class { name, data: false, tparams: vec![], ctor: vec![], props: vec![], parent: None, is_abstract: false, is_final: true, sealed: false, private_ctor: true, object: false, native: false, ifaces: vec![], helpers: vec![], methods: shared, late: vec![], statics });
        }
        Ok(Interface { name, sealed: false, tparams, parents, methods })
    }

    // ---- types ----
    fn ty(&mut self) -> Res<Type> {
        self.deeper(Self::ty_in)
    }
    fn ty_in(&mut self) -> Res<Type> {
        let lo = self.span();
        let mut kind = if self.eat("(") {
            let mut items = self.list(")", |p| p.ty())?;
            if self.eat("->") {
                TypeKind::Fn(items, Box::new(self.ty()?))
            } else if items.len() == 1 {
                items.pop().unwrap().kind
            } else if items.is_empty() {
                TypeKind::Named("Unit".into(), vec![])
            } else {
                TypeKind::Tuple(items)
            }
        } else {
            let mut n = self.name("a type")?;
            // `Game.Player` and `shapes.Circle`
            while self.is(".") && matches!(&self.at(1).tok, Tok::Ident(s) if upper(s)) {
                self.bump();
                n.s = format!("{}.{}", n.s, self.name("a type")?.s);
            }
            let args = if self.eat("<") { self.list(">", |p| p.ty())? } else { vec![] };
            if let Some((_, own)) = SIMPLE.iter().find(|s| s.0 == n.s) {
                n.s = own.to_string();
            }
            TypeKind::Named(n.s, args)
        };
        // `x is Dog ? 1 : 2` is a question, `Dog?` a type.
        let asks = |p: &Self| {
            let next = p.at(1);
            p.pos >= p.name_at && !next.nl && matches!(&next.tok, Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Char(_)) || p.pos >= p.name_at && matches!(&next.tok, Tok::Ident(s) if !next.nl && s != "get")
        };
        while self.is("?") && !asks(self) {
            let inner = Type { kind, span: lo.to(self.prev()) };
            self.bump();
            kind = TypeKind::Nullable(Box::new(inner));
        }
        Ok(Type { kind, span: lo.to(self.prev()) })
    }

    // ---- statements ----
    pub fn block(&mut self) -> Res<Block> {
        let lo = self.expect("{")?;
        self.block_rest(lo)
    }
    fn block_rest(&mut self, lo: Span) -> Res<Block> {
        let depth = std::mem::replace(&mut self.depth, 0);
        let mut stmts = vec![];
        while !self.is("}") {
            if self.eat(";") {
                continue;
            }
            if *self.tok() == Tok::Eof {
                return Err(Diag::error("syntax", lo, "this `{` is never closed"));
            }
            stmts.push(self.stmt()?);
            stmts.append(&mut self.more);
            self.end_of_stmt()?;
        }
        let hi = self.bump().span;
        self.depth = depth;
        Ok(Block { stmts, span: lo.to(hi) })
    }

    fn pat(&mut self) -> Res<Pat> {
        if self.eat("(") {
            Ok(Pat::Tuple(self.list(")", |p| p.name("a name"))?))
        } else {
            Ok(Pat::Name(self.name("a name")?))
        }
    }

    fn stmt(&mut self) -> Res<Stmt> {
        self.deeper(Self::stmt_in)
    }
    fn stmt_in(&mut self) -> Res<Stmt> {
        let lo = self.span();
        // `rows: for (...) { ... }`
        let mut label = None;
        let looping = ["for", "while"].iter().any(|k| self.is_at(2, k)) || matches!(&self.at(2).tok, Tok::Ident(s) if s == "do");
        if matches!(self.tok(), Tok::Ident(_)) && self.is_at(1, ":") && looping {
            label = Some(self.name("a name")?);
            self.bump();
        }
        // `int age = 5`, or `final int age = 5` if it never changes.
        let fixed = self.word("final") && self.front_at(1).is_some();
        if let Some(k) = self.front_at(fixed as usize) {
            let known = fixed || matches!(self.tok(), Tok::Ident(s) if simple(s));
            let known = known || matches!(self.tok(), Tok::Ident(s) if upper(s));
            let listed = known && self.depth == 0 && self.is_at(k + 1, ",");
            if self.is_at(k + 1, "=") || listed || (known || self.is_at(k + 1, ";")) && self.front_value(fixed as usize) {
                if fixed {
                    self.bump();
                }
                let ty = Some(self.front_ty()?);
                let pat = Pat::Name(self.name("a name")?);
                let init = if self.eat("=") { self.expr()? } else { Expr { kind: EK::Later, span: self.prev() } };
                self.others(!fixed, &ty)?;
                let kind = SK::Let { mutable: !fixed, pat, ty, init };
                return Ok(Stmt { kind, span: lo.to(self.prev()) });
            }
        }
        let kind = match self.tok() {
            Tok::Kw(k @ ("val" | "var")) => {
                let mutable = *k == "var";
                self.bump();
                let pat = self.pat()?;
                let ty = if self.eat(":") { Some(self.ty()?) } else { None };
                if !self.is("=") {
                    if self.word("by") {
                        return Err(Diag::error("syntax", self.span(), "did not expect `by` here").help("give the value directly: `val x = ...`"));
                    }
                    if !matches!((&pat, &ty), (Pat::Name(_), Some(_))) {
                        return Err(Diag::error("syntax", lo.to(self.prev()), "a variable needs a starting value")
                            .help("add `= ...`, or say its type if it gets its value later: `val x: Int`"));
                    }
                    let init = Expr { kind: EK::Later, span: self.prev() };
                    self.others(mutable, &ty)?;
                    return Ok(Stmt { kind: SK::Let { mutable, pat, ty, init }, span: lo.to(self.prev()) });
                }
                self.bump();
                let init = self.expr()?;
                self.others(mutable, &None)?;
                SK::Let { mutable, pat, ty, init }
            }
            Tok::Kw("while") => {
                self.bump();
                let cond = self.paren_expr("while")?;
                SK::While { label, cond, body: self.branch()?, step: None }
            }
            Tok::Kw("for") => {
                self.bump();
                if !self.is("(") {
                    let d = Diag::error("syntax", self.span(), format!("expected `(` after `for`, found {}", describe(self.tok())));
                    return Err(d.help("write `for (x in items) { ... }` or `for (i in 1..10) { ... }`"));
                }
                self.bump();
                self.depth += 1;
                // `for (var i = 0; i < 10; i++)`
                if self.is("var") || self.is("val") || self.is(";") || self.front_at(0).is_some_and(|k| self.is_at(k + 1, "=")) {
                    let kind = self.for_steps(label, lo)?;
                    return Ok(Stmt { kind, span: lo.to(self.prev()) });
                }
                let mode = self.mode();
                let pat = self.pat()?;
                self.expect("in")?;
                let iter = self.expr()?;
                self.depth -= 1;
                self.expect(")")?;
                SK::For { label, mode, pat, iter, body: self.branch()? }
            }
            Tok::Kw("fun") => SK::Fun(Box::new(self.fun(true)?)),
            Tok::Note(_) if self.is_member() => SK::Fun(Box::new(self.fun(true)?)),
            Tok::Ident(s) if s == "async" && self.is_at(1, "fun") => SK::Fun(Box::new(self.fun(true)?)),
            Tok::Ident(s) if s == "yield" && !self.yields.is_empty() && !self.at(1).nl && !matches!(self.at(1).tok, Tok::Sym(x) if x != "(" && x != "[" && x != "-" && x != "!") => {
                let at = self.bump().span;
                *self.yields.last_mut().unwrap() = Some(at);
                let mode = self.mode();
                let value = self.expr()?;
                let ex = |kind| Expr { kind, span: at };
                let send = ex(EK::Field { obj: Box::new(ex(EK::Name("$out".into()))), name: Name { s: "$offer".into(), span: at }, safe: false });
                let sent = ex(EK::Call { callee: Box::new(send), targs: vec![], args: vec![Arg { name: None, mode, span: value.span, expr: value }] });
                // Nobody asks for more: done.
                let done = Block { span: at, stmts: vec![Stmt { span: at, kind: SK::Expr(ex(EK::Return(None))) }] };
                SK::Expr(ex(EK::If { cond: Box::new(ex(EK::Unary(UnOp::Not, Box::new(sent)))), then: Box::new(ex(EK::Block(done))), els: None }))
            }
            Tok::Ident(s) if s == "do" && self.is_at(1, "{") => {
                self.bump();
                let body = Expr { kind: EK::Block(self.block()?), span: lo.to(self.prev()) };
                if !self.is("while") {
                    return self.fail("`while (...)` after the `do` block");
                }
                self.bump();
                let cond = self.paren_expr("while")?;
                self.do_while(label, body, cond)
            }
            Tok::Sym("{") => SK::Expr(Expr { kind: EK::Block(self.block()?), span: lo.to(self.prev()) }),
            _ => {
                let e = self.expr()?;
                if self.shift_set() {
                    let op = if self.is_at(1, ">=") { BinOp::Shr } else { BinOp::Ushr };
                    (0..if op == BinOp::Shr { 2 } else { 3 }).for_each(|_| drop(self.bump()));
                    let kind = SK::Assign { target: e, op: Some(op), value: self.expr()? };
                    return Ok(Stmt { kind, span: lo.to(self.prev()) });
                }
                let op = match self.tok() {
                    Tok::Sym("=") => Some(None),
                    Tok::Sym("+=") => Some(Some(BinOp::Add)),
                    Tok::Sym("-=") => Some(Some(BinOp::Sub)),
                    Tok::Sym("*=") => Some(Some(BinOp::Mul)),
                    Tok::Sym("/=") => Some(Some(BinOp::Div)),
                    Tok::Sym("%=") => Some(Some(BinOp::Rem)),
                    Tok::Sym("&=") => Some(Some(BinOp::BitAnd)),
                    Tok::Sym("|=") => Some(Some(BinOp::BitOr)),
                    Tok::Sym("^=") => Some(Some(BinOp::BitXor)),
                    Tok::Sym("<<=") => Some(Some(BinOp::Shl)),
                    _ => None,
                };
                match op {
                    Some(op) => {
                        self.bump();
                        SK::Assign { target: e, op, value: self.expr()? }
                    }
                    None => SK::Expr(e),
                }
            }
        };
        Ok(Stmt { kind, span: lo.to(self.prev()) })
    }

    /// `>>=` or `>>>=`, which could also end a type, so they come in parts.
    fn shift_set(&self) -> bool {
        let next = |n: usize| self.at(n).span.lo == self.at(n - 1).span.hi;
        self.is(">") && (self.is_at(1, ">=") && next(1) || self.is_at(1, ">") && self.is_at(2, ">=") && next(1) && next(2))
    }

    /// The rest of `var a = 1, b = 2`.
    fn others(&mut self, mutable: bool, ty: &Option<Type>) -> Res<()> {
        while self.is(",") && matches!(self.at(1).tok, Tok::Ident(_)) && (["=", ":"].iter().any(|s| self.is_at(2, s)) || ty.is_some() && ([",", ";", "}"].iter().any(|s| self.is_at(2, s)) || self.at(2).nl)) {
            self.bump();
            let lo = self.span();
            let pat = Pat::Name(self.name("a name")?);
            let own = if self.eat(":") { Some(self.ty()?) } else { ty.clone() };
            let init = if self.eat("=") {
                self.expr()?
            } else if own.is_some() {
                Expr { kind: EK::Later, span: self.prev() }
            } else {
                return self.fail("`=`");
            };
            let span = lo.to(self.prev());
            self.more.push(Stmt { kind: SK::Let { mutable, pat, ty: own, init }, span });
        }
        Ok(())
    }

    /// `i++` and `--i` as part of a longer line: change it, and give the old or the new value.
    fn step(&self, target: Expr, op: BinOp, before: bool, span: Span) -> Expr {
        let ex = |kind| Expr { kind, span };
        let nm = |s: &str| Name { s: s.into(), span };
        let hold = |n: &str, init: Expr| Stmt { span, kind: SK::Let { mutable: false, pat: Pat::Name(nm(n)), ty: None, init } };
        let does = Stmt { span, kind: SK::Assign { target: target.clone(), op: Some(op), value: ex(EK::Int(1)) } };
        let (mut stmts, mut target) = (vec![], target);
        if let EK::Index(_, i) = &mut target.kind {
            if !matches!(i.kind, EK::Int(_) | EK::Name(_)) {
                let at = std::mem::replace(&mut **i, ex(EK::Name("$at".into())));
                stmts.push(hold("$at", at));
            }
        }
        if !before {
            stmts.push(hold("$old", target.clone()));
        }
        stmts.push(Stmt { span, kind: SK::Assign { target: target.clone(), op: Some(op), value: ex(EK::Int(1)) } });
        stmts.push(Stmt { span, kind: SK::Expr(if before { target } else { ex(EK::Name("$old".into())) }) });
        ex(EK::Step(Box::new(does), Box::new(ex(EK::Block(Block { stmts, span })))))
    }

    /// `do { } while (c)` is a `while` whose first round does not ask.
    fn do_while(&self, label: Option<Name>, body: Expr, cond: Expr) -> SK {
        if matches!(cond.kind, EK::Bool(true)) {
            return SK::While { label, cond, body, step: None };
        }
        let span = cond.span;
        let ex = |kind| Expr { kind, span };
        let first = Name { s: "$first".into(), span };
        let st = |kind| Stmt { kind, span };
        let done = st(SK::Assign { target: ex(EK::Name(first.s.clone())), op: None, value: ex(EK::Bool(false)) });
        let round = Block { stmts: vec![done, Stmt { span: body.span, kind: SK::Expr(body) }], span };
        let ask = ex(EK::Binary(BinOp::Or, Box::new(ex(EK::Name(first.s.clone()))), Box::new(cond)));
        let stmts = vec![
            st(SK::Let { mutable: true, pat: Pat::Name(first), ty: None, init: ex(EK::Bool(true)) }),
            st(SK::While { label, cond: ask, body: ex(EK::Block(round)), step: None }),
        ];
        SK::Expr(ex(EK::Block(Block { stmts, span })))
    }

    /// The rest of `for (var i = 0; i < 10; i++) { }`: a `while` with a step.
    fn for_steps(&mut self, label: Option<Name>, lo: Span) -> Res<SK> {
        let mut stmts = vec![];
        if !self.is(";") {
            stmts.push(self.stmt()?);
            stmts.append(&mut self.more);
        }
        self.expect(";")?;
        let cond = if self.is(";") { Expr { kind: EK::Bool(true), span: self.span() } } else { self.expr()? };
        self.expect(";")?;
        let at = self.span();
        let mut steps = vec![];
        while !self.is(")") {
            steps.push(self.stmt()?);
            if !self.eat(",") {
                break;
            }
        }
        self.depth -= 1;
        self.expect(")")?;
        let step = Some(Block { stmts: steps, span: at });
        let span = lo.to(self.prev());
        stmts.push(Stmt { kind: SK::While { label, cond, body: self.branch()?, step }, span });
        Ok(SK::Expr(Expr { kind: EK::Block(Block { stmts, span }), span }))
    }

    /// The rest of a `try` that has its own block.
    fn try_rest(&mut self) -> Res<EK> {
        // `try (val file = open()) { ... }` closes it at the end.
        let mut held = vec![];
        if self.eat("(") {
            self.depth += 1;
            loop {
                let s = self.stmt()?;
                match &s.kind {
                    SK::Let { pat: Pat::Name(n), .. } => {
                        held.push((n.clone(), s));
                        held.extend(std::mem::take(&mut self.more).into_iter().filter_map(|s| if let SK::Let { pat: Pat::Name(n), .. } = &s.kind { Some((n.clone(), s)) } else { None }));
                    }
                    _ => return Err(Diag::error("syntax", s.span, "`try (...)` makes the thing that is closed at the end").help("write `try (val file = ...) { ... }`")),
                }
                if !self.eat(";") && !self.eat(",") {
                    break;
                }
            }
            self.depth -= 1;
            self.expect(")")?;
        }
        let mut body = self.block()?;
        let bare = held.is_empty();
        for (n, s) in held.into_iter().rev() {
            let span = n.span;
            let ex = |kind| Expr { kind, span };
            let close = ex(EK::Field { obj: Box::new(ex(EK::Name(n.s))), name: Name { s: "close".into(), span }, safe: false });
            let close = ex(EK::Call { callee: Box::new(close), targs: vec![], args: vec![] });
            let cleanup = Block { stmts: vec![Stmt { kind: SK::Expr(close), span }], span };
            let at = body.span;
            let inner = Expr { kind: EK::Finally { body: Box::new(Expr { kind: EK::Block(body), span: at }), cleanup }, span: at };
            body = Block { stmts: vec![s, Stmt { kind: SK::Expr(inner), span: at }], span: at };
        }
        let mut catches: Vec<Catch> = vec![];
        while self.is("catch") {
            let at = self.bump().span;
            if let Some(Catch { ty: None, .. }) = catches.last() {
                return Err(Diag::error("syntax", at, "the `catch` before this one already takes every error").help("say what each one takes: `catch (e: NotFound) { ... }`"));
            }
            self.expect("(")?;
            // `catch (NotFound | Broken e)`, or `catch (e: NotFound | Broken)`
            let mut also = vec![];
            while matches!(self.tok(), Tok::Ident(_)) && self.is_at(1, "|") {
                also.push(self.ty()?);
                self.bump();
            }
            let front = if self.front_at(0).is_some() { Some(self.front_ty()?) } else { None };
            let var = self.name("a name for the error")?;
            let ty = if front.is_some() { front } else if self.eat(":") { Some(self.ty()?) } else { None };
            while self.eat("|") {
                also.push(self.ty()?);
            }
            self.expect(")")?;
            if ty.is_none() && !catches.is_empty() {
                return Err(Diag::error("syntax", var.span, format!("`{}` needs a type, because there are several `catch` blocks", var.s)).help(format!("write `catch ({}: SomeError)`", var.s)));
            }
            let handler = self.block()?;
            catches.extend(also.into_iter().map(|t| Catch { var: var.clone(), ty: Some(t), handler: handler.clone() }));
            catches.push(Catch { var, ty, handler });
        }
        let at = body.span;
        let whole = |kind| Box::new(Expr { kind, span: at });
        if self.word("finally") && self.is_at(1, "{") {
            self.bump();
            let cleanup = self.block()?;
            let body = whole(if catches.is_empty() { EK::Block(body) } else { EK::TryCatch { body, catches } });
            return Ok(EK::Finally { body, cleanup });
        }
        Ok(if !catches.is_empty() {
            EK::TryCatch { body, catches }
        } else if bare {
            EK::Try(whole(EK::Block(body)))
        } else {
            EK::Block(body)
        })
    }

    fn paren_expr(&mut self, after: &str) -> Res<Expr> {
        if !self.is("(") {
            let d = Diag::error("syntax", self.span(), format!("expected `(` after `{after}`, found {}", describe(self.tok())));
            return Err(d.help(format!("write `{after} (...) {{ ... }}`")));
        }
        self.bump();
        self.depth += 1;
        let e = self.expr()?;
        self.depth -= 1;
        if self.is("=") {
            return Err(Diag::error("syntax", self.span(), "`=` gives a variable a new value").help("to compare two things, write `==`"));
        }
        self.expect(")")?;
        Ok(e)
    }

    /// Body of `if`, `for`, `while` or a `when` arm: a block, or one statement.
    fn branch(&mut self) -> Res<Expr> {
        let depth = std::mem::replace(&mut self.depth, 0);
        let s = self.stmt()?;
        self.depth = depth;
        if !self.more.is_empty() {
            let mut stmts = vec![s];
            stmts.append(&mut self.more);
            let span = stmts[0].span;
            return Ok(Expr { span, kind: EK::Block(Block { stmts, span }) });
        }
        Ok(match s.kind {
            SK::Expr(e) => e,
            _ => Expr { span: s.span, kind: EK::Block(Block { span: s.span, stmts: vec![s] }) },
        })
    }

    // ---- expressions ----
    pub fn expr(&mut self) -> Res<Expr> {
        self.deeper(Self::expr_in)
    }
    fn expr_in(&mut self) -> Res<Expr> {
        let e = self.binary(0)?;
        if !self.is("?") {
            return Ok(e);
        }
        // `x > 2 ? "yes" : "no"`
        self.bump();
        let then = Box::new(self.expr()?);
        self.expect(":")?;
        let els = self.expr()?;
        let span = e.span.to(els.span);
        Ok(Expr { kind: EK::If { cond: Box::new(e), then, els: Some(Box::new(els)) }, span })
    }

    /// The name after `break` or `continue`, on the same line.
    fn jump_label(&mut self) -> Res<Option<Name>> {
        if matches!(self.tok(), Tok::Ident(_)) && !self.toks[self.pos].nl { Ok(Some(self.name("a name")?)) } else { Ok(None) }
    }

    fn binop(&self) -> Option<(BinOp, u8, usize)> {
        use BinOp::*;
        Some(match self.tok() {
            Tok::Sym(s) => match *s {
                "||" => (Or, 1, 1),
                "&&" => (And, 2, 1),
                "==" => (Eq, 3, 1),
                "!=" => (Ne, 3, 1),
                "<" => (Lt, 4, 1),
                ">" if self.shift_set() => return None,
                ">" if self.is_at(1, ">") && self.is_at(2, ">") && self.at(1).span.lo == self.span().hi && self.at(2).span.lo == self.at(1).span.hi => (Ushr, 11, 3),
                ">" if self.is_at(1, ">") && self.at(1).span.lo == self.span().hi => (Shr, 11, 2),
                ">" => (Gt, 4, 1),
                "<=" => (Le, 4, 1),
                ">=" => (Ge, 4, 1),
                "!" if self.is_at(1, "in") => (NotIn, 5, 2),
                "?:" => (Elvis, 6, 1),
                ".." => (Range, 7, 1),
                "..<" => (RangeUntil, 7, 1),
                "|" => (BitOr, 8, 1),
                "^" => (BitXor, 9, 1),
                "&" => (BitAnd, 10, 1),
                "<<" => (Shl, 11, 1),
                "+" => (Add, 12, 1),
                "-" => (Sub, 12, 1),
                "*" => (Mul, 13, 1),
                "/" => (Div, 13, 1),
                "%" => (Rem, 13, 1),
                _ => return None,
            },
            Tok::Kw("in") => (In, 5, 1),
            Tok::Ident(s) if s == "downTo" => (DownTo, 7, 1),
            Tok::Ident(s) if s == "until" => (RangeUntil, 7, 1),
            Tok::Ident(s) if s == "step" => (Step, 7, 1),
            _ => return None,
        })
    }

    fn binary(&mut self, min: u8) -> Res<Expr> {
        let mut l = self.unary()?;
        let mut tall = self.tall;
        let not = self.is("!") && self.is_at(1, "is");
        if min <= 5 && (self.is("is") || self.word("instanceof") || not) && !self.nl() {
            if not {
                self.bump();
            }
            self.bump();
            let t = self.ty()?;
            let span = l.span.to(t.span);
            l = Expr { span, kind: EK::Is(Box::new(l), t) };
            if not {
                l = Expr { span, kind: EK::Unary(UnOp::Not, Box::new(l)) };
            }
        }
        // The last comparison, for `1 <= x < 10`.
        let mut last: Option<(BinOp, Expr)> = None;
        loop {
            // `a plus b`
            if let Tok::Ident(n) = self.tok() {
                if min <= 6 && !self.nl() && self.infix.contains(n) {
                    let name = self.name("a name")?;
                    let r = self.binary(7)?;
                    self.taller(tall)?;
                    tall = self.tall;
                    let span = l.span.to(r.span);
                    let callee = Expr { span: l.span.to(name.span), kind: EK::Field { obj: Box::new(l), name, safe: false } };
                    let arg = Arg { name: None, mode: Mode::Read, span: r.span, expr: r };
                    l = Expr { span, kind: EK::Call { callee: Box::new(callee), targs: vec![], args: vec![arg] } };
                    continue;
                }
            }
            let Some((op, prec, width)) = self.binop() else { break };
            if prec < min || (self.nl() && !matches!(op, BinOp::And | BinOp::Or | BinOp::Elvis)) {
                break;
            }
            // `items[2..]`
            if matches!(op, BinOp::Range) && self.is_at(1, "]") {
                break;
            }
            for _ in 0..width {
                self.bump();
            }
            let r = self.binary(prec + 1)?;
            self.taller(tall)?;
            tall = self.tall;
            let up = |o: BinOp| matches!(o, BinOp::Lt | BinOp::Le);
            if prec == 4 {
                let before = last.replace((op, r.clone()));
                if let Some((old, mid)) = before {
                    let mut x = &mid;
                    while let EK::Field { obj, safe: false, .. } = &x.kind {
                        x = obj;
                    }
                    let plain = matches!(x.kind, EK::Name(_) | EK::This | EK::Int(_) | EK::Float(_) | EK::Char(_));
                    if up(old) != up(op) || !plain {
                        return Err(Diag::error("syntax", l.span.to(r.span), "these comparisons cannot be chained").help("write `a < b && b < c`"));
                    }
                    let span = l.span.to(r.span);
                    let right = Expr { span: mid.span.to(r.span), kind: EK::Binary(op, Box::new(mid), Box::new(r)) };
                    l = Expr { span, kind: EK::Binary(BinOp::And, Box::new(l), Box::new(right)) };
                    continue;
                }
            }
            l = Expr { span: l.span.to(r.span), kind: EK::Binary(op, Box::new(l), Box::new(r)) };
        }
        Ok(l)
    }

    fn unary(&mut self) -> Res<Expr> {
        self.deeper(Self::unary_in)
    }
    fn unary_in(&mut self) -> Res<Expr> {
        let lo = self.span();
        let op = match self.tok() {
            Tok::Sym("-") => UnOp::Neg,
            Tok::Sym("!") => UnOp::Not,
            Tok::Sym("!!") => {
                self.bump();
                return self.unary();
            }
            Tok::Sym(s @ ("++" | "--")) => {
                let op = if *s == "++" { BinOp::Add } else { BinOp::Sub };
                self.bump();
                let e = self.unary()?;
                if !changes(&e) {
                    return if op == BinOp::Sub { Ok(e) } else { Err(Diag::error("syntax", lo.to(e.span), "`++` needs a variable that it can change")) };
                }
                let span = lo.to(e.span);
                return Ok(self.step(e, op, true, span));
            }
            // All bits the other way around
            Tok::Sym("~") => {
                self.bump();
                let e = self.unary()?;
                let span = lo.to(e.span);
                return Ok(Expr { kind: EK::Binary(BinOp::BitXor, Box::new(e), Box::new(Expr { kind: EK::Int(-1), span })), span });
            }
            _ => {
                let mut e = self.postfix()?;
                // `pet as Dog`
                while self.word("as") && !self.nl() && (matches!(self.at(1).tok, Tok::Ident(_)) || self.is_at(1, "?") || self.is_at(1, "(")) {
                    self.bump();
                    let maybe = self.eat("?");
                    let t = self.ty()?;
                    e = Expr { span: lo.to(t.span), kind: EK::As(Box::new(e), t, maybe) };
                }
                return Ok(e);
            }
        };
        self.bump();
        let e = self.unary()?;
        let span = lo.to(e.span);
        Ok(match (op, &e.kind) {
            (UnOp::Neg, EK::Int(n)) => Expr { kind: EK::Int(-n), span },
            (UnOp::Neg, EK::Float(n)) => Expr { kind: EK::Float(-n), span },
            _ => Expr { kind: EK::Unary(op, Box::new(e)), span },
        })
    }

    fn args(&mut self) -> Res<Vec<Arg>> {
        self.list(")", |p| {
            let lo = p.span();
            let name = match p.tok() {
                Tok::Ident(_) if p.is_at(1, "=") => {
                    let n = p.name("a name")?;
                    p.bump();
                    Some(n)
                }
                _ => None,
            };
            let mode = p.mode();
            let expr = p.expr()?;
            if let (EK::Name(n), true) = (&expr.kind, p.is(":")) {
                return Err(Diag::error("syntax", p.span(), "did not expect `:` here").help(format!("name an argument with `=`: `{n} = ...`")));
            }
            Ok(Arg { name, mode, span: lo.to(expr.span), expr })
        })
    }

    fn postfix(&mut self) -> Res<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.nl() && !self.is(".") && !self.is("?.") {
                break;
            }
            let (lo, tall) = (e.span, self.tall);
            if (self.is("++") || self.is("--")) && changes(&e) {
                let op = if self.is("++") { BinOp::Add } else { BinOp::Sub };
                let span = lo.to(self.bump().span);
                return Ok(self.step(e, op, false, span));
            }
            if self.is("::") {
                self.bump();
                let name = self.name("a function name")?;
                e = Expr { span: lo.to(name.span), kind: EK::Refer(Box::new(e), name) };
                continue;
            }
            // `super<Walker>.move()`
            if self.is("<") && matches!(&e.kind, EK::Name(n) if n == "super") {
                self.bump();
                let t = self.name("an interface")?;
                self.expect(">")?;
                e = Expr { span: lo.to(self.prev()), kind: EK::Name(format!("super<{}>", t.s)) };
                continue;
            }
            if self.is(".") || self.is("?.") {
                let safe = self.is("?.");
                self.bump();
                let name = match self.tok().clone() {
                    Tok::Int(n) => Name { s: n.to_string(), span: self.bump().span },
                    // `Outer.this` in an inner class
                    Tok::Kw("this") => Name { s: "this".into(), span: self.bump().span },
                    _ => self.name("a field or method name")?,
                };
                e = Expr { span: lo.to(name.span), kind: EK::Field { obj: Box::new(e), name, safe } };
            } else if self.is("(") || self.is("<") || self.is("{") {
                let callable = matches!(e.kind, EK::Name(_) | EK::Field { .. });
                let mut targs = vec![];
                if self.is("<") {
                    let found = if callable {
                        self.attempt(|p| {
                            p.bump();
                            let t = p.list(">", |p| p.ty())?;
                            if p.is("(") || p.is("{") { Ok(t) } else { p.fail("`(`") }
                        })
                    } else {
                        None
                    };
                    match found {
                        Some(t) => targs = t,
                        None => break,
                    }
                }
                let mut args = vec![];
                if self.eat("(") {
                    args = self.args()?;
                } else if !callable {
                    break;
                }
                if self.is("{") && !self.nl() {
                    let l = self.lambda()?;
                    args.push(Arg { name: None, mode: Mode::Read, span: l.span, expr: l });
                }
                e = Expr { span: lo.to(self.prev()), kind: EK::Call { callee: Box::new(e), targs, args } };
            } else if self.eat("[") {
                self.depth += 1;
                let at = self.span();
                let end = |n, span| Box::new(Expr { kind: EK::Int(n), span });
                let i = if self.is("..") || self.is("..<") { *end(0, at) } else { self.expr()? };
                let i = if self.is("..") || self.is("..<") {
                    let op = if self.is("..") { BinOp::Range } else { BinOp::RangeUntil };
                    self.bump();
                    let hi = if self.is("]") { end(-1, self.span()) } else { Box::new(self.expr()?) };
                    Expr { span: at.to(self.prev()), kind: EK::Binary(op, Box::new(i), hi) }
                } else {
                    i
                };
                self.depth -= 1;
                let hi = self.expect("]")?;
                e = Expr { span: lo.to(hi), kind: EK::Index(Box::new(e), Box::new(i)) };
            } else if self.is("!!") {
                let hi = self.bump().span;
                e = Expr { span: lo.to(hi), kind: EK::NotNull(Box::new(e)) };
            } else {
                break;
            }
            self.taller(tall)?;
        }
        Ok(e)
    }

    /// Does a `{` come after the parentheses that open `n` tokens on?
    fn block_after(&self, n: usize) -> bool {
        let mut depth = 0;
        for i in self.pos + n..self.toks.len() {
            match self.toks[i].tok {
                Tok::Sym("(") => depth += 1,
                Tok::Sym(")") => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return self.toks.get(i + 1).is_some_and(|t| t.tok == Tok::Sym("{"));
            }
        }
        false
    }

    fn lambda(&mut self) -> Res<Expr> {
        // `{1, 2}` and `{"a": 1}`
        if matches!(self.at(1).tok, Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Char(_)) && !self.is_at(3, "->") {
            if self.is_at(2, ",") {
                return Err(Diag::error("syntax", self.span(), "a set is not written with `{` and `}`").help("make it from a list: `[1, 2, 3].toSet()`"));
            }
            if self.is_at(2, ":") {
                return Err(Diag::error("syntax", self.span(), "a map is not written with `{` and `}`").help("use square brackets: `[\"a\": 1, \"b\": 2]`"));
            }
        }
        let lo = self.expect("{")?;
        let depth = std::mem::replace(&mut self.depth, 0);
        let params = self.attempt(|p| {
            let mut ps = vec![];
            while !p.is("->") {
                let pat = p.pat()?;
                let ty = if p.eat(":") { Some(p.ty()?) } else { None };
                ps.push(LambdaParam { pat, ty });
                if !p.eat(",") {
                    break;
                }
            }
            p.expect("->")?;
            Ok(ps)
        });
        let body = self.block_rest(lo)?;
        self.depth = depth;
        let span = body.span;
        Ok(Expr { kind: EK::Lambda(Lambda { whole: false, params, body }), span })
    }

    fn primary(&mut self) -> Res<Expr> {
        self.tall = 0;
        let lo = self.span();
        let kind = match self.tok().clone() {
            Tok::Int(n) => {
                self.bump();
                EK::Int(n)
            }
            Tok::Float(n) => {
                self.bump();
                EK::Float(n)
            }
            Tok::Char(c) => {
                self.bump();
                EK::Char(c)
            }
            Tok::Str(parts) => {
                self.bump();
                self.template(parts)?
            }
            Tok::Ident(s) if s == "field" && self.kept.is_some() => {
                self.bump();
                EK::Field { obj: Box::new(Expr { kind: EK::This, span: lo }), name: self.kept.clone().unwrap(), safe: false }
            }
            Tok::Ident(s) if (s == "switch" || s == "match") && self.is_at(1, "(") && self.block_after(1) => {
                return Err(Diag::error("syntax", lo, format!("there is no `{s}`")).help("write `when (value) { 1 -> ...  2, 3 -> ...  else -> ... }`"));
            }
            Tok::Ident(s) if s == "object" && self.is_at(1, ":") => {
                return self.nameless();
            }
            Tok::Note(n) => {
                return Err(Diag::error("syntax", lo, format!("`@{n}` belongs in front of a function")).help(format!("it hands the function to `{n}`, and uses what comes back")));
            }
            Tok::Ident(s) if s == "await" && !self.at(1).nl && matches!(&self.at(1).tok, Tok::Ident(_) | Tok::Kw("this") | Tok::Sym("(")) => {
                self.bump();
                let task = self.postfix()?;
                let (span, name) = (lo.to(task.span), Name { s: "wait".into(), span: lo });
                let wait = Expr { span, kind: EK::Field { obj: Box::new(task), name, safe: false } };
                return Ok(Expr { span, kind: EK::Call { callee: Box::new(wait), targs: vec![], args: vec![] } });
            }
            Tok::Ident(s) => {
                self.bump();
                EK::Name(s)
            }
            Tok::Kw(k) => match k {
                "true" | "false" => {
                    self.bump();
                    EK::Bool(k == "true")
                }
                "null" => {
                    self.bump();
                    EK::Null
                }
                "this" => {
                    self.bump();
                    EK::This
                }
                "break" => {
                    self.bump();
                    EK::Break(self.jump_label()?)
                }
                "continue" => {
                    self.bump();
                    EK::Continue(self.jump_label()?)
                }
                "return" => {
                    self.bump();
                    let bare = self.toks[self.pos].nl || [")", "]", "}", ",", ";"].iter().any(|s| self.is(s));
                    EK::Return(if bare { None } else { Some(Box::new(self.expr()?)) })
                }
                "throw" => {
                    self.bump();
                    EK::Throw(Box::new(self.expr()?))
                }
                "if" => {
                    self.bump();
                    let cond = Box::new(self.paren_expr("if")?);
                    let then = Box::new(self.branch()?);
                    if self.is(";") && self.is_at(1, "else") {
                        self.bump();
                    }
                    let els = if self.eat("else") { Some(Box::new(self.branch()?)) } else { None };
                    EK::If { cond, then, els }
                }
                "when" => self.when()?,
                "try" => {
                    self.bump();
                    if self.is("{") || (self.is("(") && (self.is_at(1, "val") || self.is_at(1, "var"))) {
                        self.try_rest()?
                    } else {
                        EK::Try(Box::new(self.expr()?))
                    }
                }
                _ => return self.fail("an expression"),
            },
            Tok::Sym("(") => {
                self.bump();
                let mut items = self.list(")", |p| p.expr())?;
                match items.len() {
                    0 => return Err(Diag::error("syntax", lo.to(self.prev()), "empty parentheses are not a value")),
                    1 => return Ok(Expr { span: lo.to(self.prev()), ..items.pop().unwrap() }),
                    _ => EK::Tuple(items),
                }
            }
            // `::half`, as in Kotlin
            Tok::Sym("::") => {
                self.bump();
                EK::Name(self.name("a function name")?.s)
            }
            Tok::Sym("[") => self.bracket()?,
            Tok::Sym("{") => return self.lambda(),
            Tok::Sym("*") if self.pos > 0 && self.toks[self.pos - 1].tok == Tok::Sym("*") => {
                return Err(Diag::error("syntax", self.span(), "there is no `**`").help("write `2.pow(3)`"));
            }
            _ => return self.fail("an expression"),
        };
        Ok(Expr { kind, span: lo.to(self.prev()) })
    }

    /// `[1, 2]`, `["a": 1]`, `[:]`, or `[x * x for x in xs if x > 1]`.
    fn bracket(&mut self) -> Res<EK> {
        self.expect("[")?;
        if self.is(":") && self.is_at(1, "]") {
            self.bump();
            self.bump();
            return Ok(EK::Map(vec![]));
        }
        if self.eat("]") {
            return Ok(EK::List(vec![]));
        }
        self.depth += 1;
        let first = self.expr()?;
        let value = if self.eat(":") { Some(self.expr()?) } else { None };
        let mut loops = vec![];
        while self.eat("for") {
            let pat = self.pat()?;
            self.expect("in")?;
            let iter = self.expr()?;
            let cond = if self.eat("if") { Some(self.expr()?) } else { None };
            loops.push(CompLoop { pat, iter, cond });
        }
        if !loops.is_empty() {
            self.depth -= 1;
            self.expect("]")?;
            return Ok(match value {
                Some(v) => EK::MapComp { key: Box::new(first), value: Box::new(v), loops },
                None => EK::Comp { body: Box::new(first), loops },
            });
        }
        self.depth -= 1;
        if let Some(v) = value {
            let mut items = vec![(first, v)];
            if self.eat(",") {
                items.extend(self.list("]", |p| {
                    let k = p.expr()?;
                    p.expect(":")?;
                    Ok((k, p.expr()?))
                })?);
            } else {
                self.expect("]")?;
            }
            return Ok(EK::Map(items));
        }
        let mut items = vec![first];
        if self.eat(",") {
            items.extend(self.list("]", |p| p.expr())?);
        } else if !self.eat("]") {
            return self.fail("`,` or `]`");
        }
        Ok(EK::List(items))
    }

    fn template(&mut self, parts: Vec<StrPart>) -> Res<EK> {
        if let [StrPart::Lit(s)] = &parts[..] {
            return Ok(EK::Str(s.clone()));
        }
        let mut out = vec![];
        for p in parts {
            out.push(match p {
                StrPart::Lit(s) => TemplatePart::Lit(s),
                StrPart::Code(toks) => {
                    let mut sub = Parser { depth: 1, kept: self.kept.clone(), ..parser(toks, self.infix.clone()) };
                    let e = sub.expr()?;
                    if *sub.tok() != Tok::Eof {
                        return sub.fail("`}`");
                    }
                    TemplatePart::Code(e)
                }
            });
        }
        Ok(EK::Template(out))
    }

    fn when(&mut self) -> Res<EK> {
        self.expect("when")?;
        let mut mode = Mode::Read;
        let mut subject = None;
        if self.eat("(") {
            mode = self.mode();
            self.depth += 1;
            subject = Some(Box::new(self.expr()?));
            self.depth -= 1;
            self.expect(")")?;
        }
        let has_subject = subject.is_some();
        let mut arms = vec![];
        self.members(|p| {
            let lo = p.span();
            let mut pats = vec![];
            if p.eat("else") {
                pats.push(Pattern { kind: PK::Wild, span: lo });
            } else {
                loop {
                    pats.push(if has_subject {
                        p.pattern()?
                    } else {
                        let e = p.expr()?;
                        Pattern { span: e.span, kind: PK::Cond(Box::new(e)) }
                    });
                    if !p.eat(",") {
                        break;
                    }
                }
            }
            let guard = if p.eat("if") { Some(p.expr()?) } else { None };
            let span = lo.to(p.prev());
            p.expect("->")?;
            arms.push(Arm { pats, guard, body: p.branch()?, span });
            // Arms may also be separated by commas.
            p.eat(",");
            Ok(())
        })?;
        Ok(EK::When { mode, subject, arms })
    }

    fn pattern(&mut self) -> Res<Pattern> {
        let lo = self.span();
        let kind = match self.tok().clone() {
            Tok::Ident(s) if s == "_" => {
                self.bump();
                PK::Wild
            }
            Tok::Ident(_) if matches!(self.at(1).tok, Tok::Ident(_)) => {
                let t = self.ty()?;
                PK::Typed(t, self.name("a name")?)
            }
            Tok::Kw("is") => {
                self.bump();
                PK::Typed(self.ty()?, Name { s: "_".into(), span: lo })
            }
            Tok::Ident(_) => {
                let mut path = vec![self.name("a pattern")?];
                while self.eat(".") {
                    path.push(self.name("a variant name")?);
                }
                let args = if self.eat("(") { Some(self.list(")", |p| p.pattern())?) } else { None };
                PK::Name(path, args)
            }
            Tok::Kw("null") => {
                self.bump();
                PK::Null
            }
            Tok::Sym("(") => {
                self.bump();
                PK::Tuple(self.list(")", |p| p.pattern())?)
            }
            _ => {
                self.eat("in");
                let a = self.binary(8)?;
                if self.is("..") || self.is("..<") {
                    let incl = self.is("..");
                    self.bump();
                    PK::Range(Box::new(a), Box::new(self.binary(8)?), incl)
                } else {
                    PK::Lit(Box::new(a))
                }
            }
        };
        Ok(Pattern { kind, span: lo.to(self.prev()) })
    }
}
