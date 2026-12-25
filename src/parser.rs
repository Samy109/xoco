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
    /// What stands behind `instanceof` with parentheses.
    shapes: Vec<Option<Pattern>>,
    /// Where the name is that has its type in front.
    name_at: usize,
    /// The other variables of `var a = 1, b = 2`.
    more: Vec<Stmt>,
    /// Variables that have to be there before the statement that is being read.
    ahead: Vec<Stmt>,
    /// Where the condition of an `if` starts.
    asked: Option<u32>,
    /// Fields marked with `late`.
    late: Vec<String>,
    /// In front of the `->` of a case, so `x -> 1` is not a lambda here.
    arm: bool,
    /// `d` in `pet instanceof Dog d` is another name for `pet`.
    alias: Vec<(String, Expr)>,
    /// What `break`, `yield` and `return` could leave.
    exits: Vec<Exit>,
    /// The places of those that need `settle`.
    marks: Vec<Span>,
    /// Does the function around this give a `Channel`?
    streams: Vec<bool>,
    /// The class or enum around this, whose constructors have its name.
    named: Vec<String>,
    /// Constructors written as in Java, read once all fields are known.
    ctors: Vec<Ctor>,
    /// The cursor of an editor is in this text.
    typing: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Exit {
    Loop,
    Switch,
    /// `x -> { return x + 1; }`
    Arrow,
    Fun,
}

/// `Dog(String name) { ... }` in a class: where it is.
struct Ctor {
    pos: usize,
    private: bool,
}

/// The same, after reading it.
struct Made {
    span: Span,
    params: Vec<Param>,
    throws: Option<Type>,
    private: bool,
    /// `super(...)` and `this(...)`
    up: Option<Vec<Arg>>,
    other: Option<Vec<Arg>>,
    /// Where one of them stands.
    first: Option<Span>,
    stmts: Vec<Stmt>,
    /// The tokens between the braces.
    body: std::ops::Range<usize>,
}

/// What `case 1:` or `case 1 ->` leads to.
struct Case {
    pats: Vec<Pattern>,
    guard: Option<Expr>,
    stmts: Vec<Stmt>,
    span: Span,
}

/// Java's own names for the simplest types.
pub const SIMPLE: &[(&str, &str)] = &[("void", "Unit"), ("boolean", "Bool"), ("int", "Int"), ("long", "Int"), ("double", "Float"), ("float", "Float"), ("char", "Char"), ("short", "Int"), ("byte", "Int")];

/// What a constructor takes but does not keep, and what it only keeps for its own code.
pub const GIVEN: &str = "$arg_";
pub const HELD: &str = "$held_";

/// The name of a parameter as it was written.
pub fn plain(n: &str) -> &str {
    n.strip_prefix(GIVEN).or(n.strip_prefix(HELD)).unwrap_or(n)
}

/// Words that stand in front of a name without being its type.
const NOT_TYPES: &[&str] = &[
    "def", "fn", "func", "let", "const", "new", "public", "open", "final", "yield", "async", "override", "abstract", "protected", "infix", "native", "test", "typealias", "not",
    "print", "println", "object", "companion", "data", "sealed", "inner", "constructor", "init", "do", "extends", "implements", "case", "default", "package", "auto",
];

/// Words that can stand between two values.
const BETWEEN: &[&str] = &["as", "by", "downTo", "until", "step", "instanceof", "and", "or", "xor", "to"];

const DECL: &[&str] = &["fun", "class", "enum", "interface", "private", "mut", "own", "static"];

fn parser(toks: Vec<Token>, infix: Rc<HashSet<String>>) -> Parser {
    let typing = toks.iter().any(|t| matches!(&t.tok, Tok::Ident(n) if n.ends_with(crate::check::HOLE)));
    Parser { shapes: vec![], typing, toks, pos: 0, depth: 0, level: 0, tall: 0, infix, kept: None, made: vec![], types: Module::default(), old: HashMap::new(), yields: vec![], nameless: 0, bare: false, outers: vec![], name_at: 0, more: vec![], ahead: vec![], asked: None, late: vec![], arm: false, alias: vec![], exits: vec![], marks: vec![], streams: vec![], named: vec![], ctors: vec![] }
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
        // Notes to Java's compiler, about things that Xoco checks by itself
        if ["FunctionalInterface", "SuppressWarnings", "SafeVarargs"].contains(&n.as_str()) {
            if it.next_if(|t| t.tok == Tok::Sym("(")).is_some() {
                let mut deep = 1;
                while deep > 0 {
                    match it.next().map(|t| t.tok) {
                        Some(Tok::Sym("(")) => deep += 1,
                        Some(Tok::Sym(")")) => deep -= 1,
                        None | Some(Tok::Eof) => return Err(Diag::error("syntax", t.span, "a `)` is missing after this")),
                        _ => {}
                    }
                }
            }
            if let Some(next) = it.peek_mut() {
                next.nl |= t.nl;
            }
            continue;
        }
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

/// `import java.util.List;` is about things that Xoco has built in.
fn java_import(rest: &[Token]) -> bool {
    let rest = if matches!(rest.first(), Some(t) if t.tok == Tok::Kw("static")) { &rest[1..] } else { rest };
    matches!(rest, [Token { tok: Tok::Ident(n), .. }, Token { tok: Tok::Sym("."), .. }, ..] if n == "java" || n == "javax")
}

/// Does the program say `import java.util...`?
pub fn uses_java_util(toks: &[Token]) -> bool {
    toks.windows(3).any(|w| matches!(&w[0].tok, Tok::Ident(n) if n == "java") && w[1].tok == Tok::Sym(".") && matches!(&w[2].tok, Tok::Ident(n) if n == "util"))
}

/// The paths of all `import`s.
pub fn imports(toks: &[Token]) -> Vec<Vec<Name>> {
    let mut out = vec![];
    for i in 0..toks.len() {
        if toks[i].tok == Tok::Kw("import") && !java_import(&toks[i + 1..]) {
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
    let (mut toks, old) = notes(toks)?;
    // `Greeter.super.greet()`
    while let Some(i) = toks.windows(4).position(|w| matches!((&w[0].tok, &w[1].tok, &w[2].tok, &w[3].tok), (Tok::Ident(t), Tok::Sym("."), Tok::Ident(s), Tok::Sym(".")) if s == "super" && upper(t))) {
        toks.drain(i..i + 2);
    }
    // `T val;` and `int when = 5;`: words of Xoco that Java has as names
    for word in ["val", "own", "when", "fun", "mut"] {
        let typed = |w: &[Token]| matches!(&w[0].tok, Tok::Ident(t) if SIMPLE.iter().any(|s| s.0 == t) || upper(t)) && w[1].tok == Tok::Kw(word) && matches!(w[2].tok, Tok::Sym(";" | "=" | "," | ")"));
        if toks.windows(3).any(typed) {
            for i in 0..toks.len() - 1 {
                if toks[i].tok == Tok::Kw(word) && !matches!(toks[i + 1].tok, Tok::Ident(_)) && (word != "val" || toks[i + 1].tok != Tok::Sym("(")) {
                    toks[i].tok = Tok::Ident(lexer::spelled(word).into());
                }
            }
        }
    }
    // `Scanner in = new Scanner(System.in);`
    if toks.windows(3).any(|w| matches!(w[0].tok, Tok::Ident(_) | Tok::Sym(">" | "]" | "?")) && w[1].tok == Tok::Kw("in") && w[2].tok == Tok::Sym("=")) {
        for i in 1..toks.len() {
            if toks[i - 1].tok == Tok::Kw("in") && matches!(toks[i].tok, Tok::Sym("." | "=" | ")" | "," | ";")) {
                toks[i - 1].tok = Tok::Ident("in".into());
            }
        }
    }
    let mut p = parser(toks, infix);
    p.old = old;
    let m = p.module()?;
    if let Some(p) = p.shapes.iter().flatten().next() {
        return Err(Diag::error("syntax", p.span, "a pattern with parentheses belongs directly in an `if`").help("write `if (x instanceof Square(double side)) { ... }`, or use a `switch`"));
    }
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

/// Where a constructor speaks about a parameter or about a field.
fn spoken(toks: &[Token], params: &[String], fields: &[String], out: &mut Vec<(String, bool, Span)>) {
    for i in 0..toks.len() {
        let back = |n: usize| i.checked_sub(n).map(|k| &toks[k].tok);
        let member = matches!(back(1), Some(Tok::Sym("." | "?.")));
        let mine = member && back(2) == Some(&Tok::Kw("this"));
        let named = matches!(back(1), Some(Tok::Sym("(" | ","))) && matches!(toks.get(i + 1), Some(t) if t.tok == Tok::Sym("="));
        match &toks[i].tok {
            Tok::Ident(s) if !member && !named && params.contains(s) => out.push((s.clone(), true, toks[i].span)),
            Tok::Ident(s) if (mine || !member && !named) && fields.contains(s) => out.push((s.clone(), false, toks[i].span)),
            Tok::Str(ps) => ps.iter().for_each(|p| {
                if let StrPart::Code(ts) = p {
                    spoken(ts, params, fields, out)
                }
            }),
            _ => {}
        }
    }
}

/// Give one name another one, also inside text.
/// `PLUS { int apply(int a, int b) { return a + b; } }`: one function asks which constant it is.
fn each_its_own(name: &Name, variants: &[Variant], own: Vec<(Name, Fun)>, methods: &mut Vec<Fun>) -> Res<()> {
    let mut names: Vec<String> = vec![];
    for n in methods.iter().filter(|m| m.is_abstract).chain(own.iter().map(|o| &o.1)).map(|m| &m.name.s) {
        if !names.contains(n) {
            names.push(n.clone());
        }
    }
    let mut own: Vec<(Name, Option<Fun>)> = own.into_iter().map(|o| (o.0, Some(o.1))).collect();
    for n in names {
        let base = methods.iter().position(|m| m.name.s == n).map(|i| methods.remove(i));
        let first = own.iter().find_map(|o| o.1.as_ref().filter(|f| f.name.s == n));
        let Some(mut whole) = base.clone().or(first.cloned()) else { unreachable!() };
        let span = whole.name.span;
        let ex = |kind| Expr { kind, span };
        let ask = |to: String, f: &Fun| {
            let args = f.params.iter().map(|p| Arg { name: None, mode: p.mode, span, expr: ex(EK::Name(p.name.s.clone())) }).collect();
            let call = ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(ex(EK::This)), name: Name { s: to, span }, safe: false })), targs: vec![], args });
            if f.throws.is_some() { ex(EK::Try(Box::new(call))) } else { call }
        };
        let mut arms = vec![];
        for v in variants {
            let hit = own.iter_mut().find(|o| o.0.s == v.name.s && o.1.as_ref().is_some_and(|f| f.name.s == n)).and_then(|o| o.1.take());
            let Some(mut f) = hit else {
                if base.as_ref().is_none_or(|b| b.is_abstract) {
                    return Err(Diag::error("missing-method", v.name.span, format!("`{}` has no `{n}`", v.name.s)).help(format!("give it one: `{} {{ ... }}`, or write one for all of `{}`", v.name.s, name.s)));
                }
                continue;
            };
            if f.params.len() != whole.params.len() {
                return Err(Diag::error("argument-count", f.name.span, format!("this `{n}` does not take the same as the others")));
            }
            f.name.s = format!("${}${n}", v.name.s);
            (f.private, f.is_override) = (true, false);
            f.throws = f.throws.or(whole.throws.clone());
            arms.push(Arm { pats: vec![Pattern { kind: PK::Name(vec![v.name.clone()], None), span }], guard: None, body: ask(f.name.s.clone(), &whole), span });
            methods.push(f);
        }
        if let Some(mut b) = base.filter(|b| !b.is_abstract) {
            if arms.len() < variants.len() {
                b.name.s = format!("$rest${n}");
                (b.private, b.is_override) = (true, false);
                arms.push(Arm { pats: vec![Pattern { kind: PK::Wild, span }], guard: None, body: ask(b.name.s.clone(), &whole), span });
                methods.push(b);
            }
        }
        let when = ex(EK::When { mode: Mode::Read, subject: Some(Box::new(ex(EK::This))), arms });
        whole.is_abstract = false;
        whole.body = match whole.ret {
            Some(_) => FnBody::Expr(when),
            None => FnBody::Block(Block { stmts: vec![Stmt { kind: SK::Expr(when), span }], span }),
        };
        methods.push(whole);
    }
    Ok(())
}
/// Collections that start empty.
const MADE: [&str; 9] = ["List", "Map", "Set", "ArrayList", "HashMap", "HashSet", "TreeMap", "TreeSet", "PriorityQueue"];
/// Nothing inside of these can change.
fn solid(t: &Type) -> bool {
    match &t.kind {
        TypeKind::Named(n, _) => ["Int", "Float", "Bool", "Char", "String"].contains(&n.as_str()),
        TypeKind::Nullable(t) => solid(t),
        _ => false,
    }
}
/// `Map<String, Integer> ages = new TreeMap<>()` is a `TreeMap`.
fn nearer(mut ty: Option<Type>, init: &Expr) -> Option<Type> {
    if let (Some(Type { kind: TypeKind::Named(n, _), .. }), EK::Call { callee, .. }) = (&mut ty, &init.kind) {
        if let EK::Name(made) = &callee.kind {
            let fits = match n.as_str() {
                "Map" | "SortedMap" | "NavigableMap" => made == "TreeMap",
                "Set" | "SortedSet" | "NavigableSet" => made == "TreeSet",
                "Queue" => made == "PriorityQueue",
                _ => false,
            };
            if fits {
                *n = made.clone();
            }
        }
    }
    ty
}
fn interrupted(t: &Type) -> bool {
    matches!(&t.kind, TypeKind::Named(n, a) if (n == "InterruptedException" || n == "ExecutionException") && a.is_empty())
}
/// `synchronized (key) { body }`
fn locked(key: &str, body: Expr) -> EK {
    let span = body.span;
    let ask = |f: &str| {
        let callee = Box::new(Expr { kind: EK::Name(f.into()), span });
        let key = Expr { kind: EK::Str(key.into()), span };
        Stmt { span, kind: SK::Expr(Expr { span, kind: EK::Call { callee, targs: vec![], args: vec![crate::java::arg(key, Mode::Read)] } }) }
    };
    let held = EK::Finally { body: Box::new(body), cleanup: Block { stmts: vec![ask("$leave")], span } };
    EK::Block(Block { stmts: vec![ask("$enter"), Stmt { span, kind: SK::Expr(Expr { kind: held, span }) }], span })
}
/// `(line = in.readLine())`, as `unary` makes it
fn gives_value(stmts: &[Stmt]) -> bool {
    matches!(stmts, [Stmt { kind: SK::Assign { target, op: None, .. }, .. }, Stmt { kind: SK::Expr(e), .. }] if matches!((&target.kind, &e.kind), (EK::Name(a), EK::Name(b)) if a == b) && target.span == e.span)
}
/// Does something in there give `n` another value?
fn sets(toks: &[Token], n: &str) -> bool {
    (0..toks.len()).any(|i| {
        let before = i.checked_sub(1).map(|k| &toks[k].tok);
        matches!(&toks[i].tok, Tok::Ident(s) if s == n)
            && !matches!(before, Some(Tok::Sym("." | "?.")))
            && (matches!(before, Some(Tok::Sym("++" | "--"))) || matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Sym("=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "++" | "--"))) && !matches!(before, Some(Tok::Sym("(" | ","))))
    })
}
fn renamed(toks: &mut [Token], from: &str, to: &str) {
    for i in 0..toks.len() {
        let member = i > 0 && matches!(toks[i - 1].tok, Tok::Sym("." | "?."));
        // `Dog(name = name)`
        let said = i > 0 && matches!(toks[i - 1].tok, Tok::Sym("(" | ",")) && matches!(toks.get(i + 1), Some(t) if t.tok == Tok::Sym("="));
        match &mut toks[i].tok {
            Tok::Ident(s) if s == from && !member && !said => *s = to.into(),
            Tok::Str(ps) => ps.iter_mut().for_each(|p| {
                if let StrPart::Code(ts) = p {
                    renamed(ts, from, to)
                }
            }),
            _ => {}
        }
    }
}

/// The stand-in for a `break`, `yield` or `return` that ends a piece of code and not a loop or function.
fn mark(kind: &str, value: Option<Expr>, span: Span) -> Expr {
    let args = value.into_iter().map(|expr| Arg { name: None, mode: Mode::Read, span: expr.span, expr }).collect();
    Expr { span, kind: EK::Call { callee: Box::new(Expr { kind: EK::Name(kind.into()), span }), targs: vec![], args } }
}
fn is_mark(e: &Expr, kinds: &[&str]) -> bool {
    matches!(&e.kind, EK::Call { callee, .. } if matches!(&callee.kind, EK::Name(n) if kinds.contains(&n.as_str())))
}
fn holds(e: &Expr, kinds: &[&str]) -> bool {
    let block = |b: &Block| b.stmts.iter().any(|s| matches!(&s.kind, SK::Expr(e) if holds(e, kinds)));
    is_mark(e, kinds)
        || match &e.kind {
            EK::Block(b) => block(b),
            EK::If { then, els, .. } => holds(then, kinds) || els.as_ref().is_some_and(|e| holds(e, kinds)),
            EK::When { arms, .. } => arms.iter().any(|a| holds(&a.body, kinds)),
            EK::TryCatch { body, catches } => block(body) || catches.iter().any(|c| block(&c.handler)),
            EK::Finally { body, .. } => holds(body, kinds),
            _ => false,
        }
}
/// Turn code that leaves early into code that simply ends: `if (a) break; b()` is `if (a) { } else { b() }`.
fn settle(stmts: Vec<Stmt>, kinds: &[&str], done: &mut HashSet<u32>) -> Vec<Stmt> {
    let mut out = vec![];
    let mut it = stmts.into_iter();
    while let Some(s) = it.next() {
        let SK::Expr(e) = s.kind else {
            out.push(s);
            continue;
        };
        if is_mark(&e, kinds) {
            done.insert(e.span.lo);
            if let EK::Call { args, .. } = e.kind {
                out.extend(args.into_iter().map(|a| Stmt { span: a.span, kind: SK::Expr(a.expr) }));
            }
            return out;
        }
        if !holds(&e, kinds) {
            out.push(Stmt { span: s.span, kind: SK::Expr(e) });
            continue;
        }
        let rest: Vec<Stmt> = it.collect();
        out.push(Stmt { span: s.span, kind: SK::Expr(settle_in(e, &rest, kinds, done)) });
        return out;
    }
    out
}
fn settle_in(e: Expr, rest: &[Stmt], kinds: &[&str], done: &mut HashSet<u32>) -> Expr {
    let span = e.span;
    let nested = |b: Block, rest: &[Stmt], done: &mut HashSet<u32>| {
        let mut stmts = b.stmts;
        // What follows must not see the variables of this block.
        let hides = |s: &Stmt| match &s.kind {
            SK::Let { pat: Pat::Name(n), .. } => vec![n.s.clone()],
            SK::Let { pat: Pat::Tuple(ns), .. } => ns.iter().map(|n| n.s.clone()).collect(),
            _ => vec![],
        };
        if !rest.is_empty() && stmts.iter().flat_map(hides).any(|n| format!("{rest:?}").contains(&format!("Name({n:?})"))) {
            stmts.extend(rest.iter().cloned());
            return Block { stmts, span: b.span };
        }
        stmts.extend(rest.iter().cloned());
        Block { stmts: settle(stmts, kinds, done), span: b.span }
    };
    let kind = match e.kind {
        EK::Block(b) => EK::Block(nested(b, rest, done)),
        EK::If { cond, then, els } => {
            let then = Box::new(settle_in(*then, rest, kinds, done));
            let els = match els {
                Some(e) => Some(Box::new(settle_in(*e, rest, kinds, done))),
                None if rest.is_empty() => None,
                None => Some(Box::new(Expr { span, kind: EK::Block(Block { stmts: settle(rest.to_vec(), kinds, done), span }) })),
            };
            EK::If { cond, then, els }
        }
        EK::When { mode, subject, arms } => {
            let arms = arms.into_iter().map(|a| Arm { body: settle_in(a.body, rest, kinds, done), ..a }).collect();
            EK::When { mode, subject, arms }
        }
        EK::TryCatch { body, catches } if rest.is_empty() => {
            let body = nested(body, rest, done);
            let catches = catches.into_iter().map(|c| Catch { handler: nested(c.handler, rest, done), ..c }).collect();
            EK::TryCatch { body, catches }
        }
        EK::Finally { body, cleanup } if rest.is_empty() => EK::Finally { body: Box::new(settle_in(*body, rest, kinds, done)), cleanup },
        kind => {
            let e = Expr { kind, span };
            let stuck = holds(&e, kinds) && !is_mark(&e, kinds);
            let stmts: Vec<Stmt> = std::iter::once(Stmt { span, kind: SK::Expr(e) }).chain(rest.iter().cloned()).collect();
            EK::Block(Block { stmts: if stuck { stmts } else { settle(stmts, kinds, done) }, span })
        }
    };
    Expr { kind, span }
}

/// A value made of nothing but `known` names, so it can be worked out before the object is there.
fn free(e: &Expr, known: &HashSet<String>) -> bool {
    let go = |e: &Expr| free(e, known);
    match &e.kind {
        EK::Int(_) | EK::Float(_) | EK::Str(_) | EK::Char(_) | EK::Bool(_) | EK::Null => true,
        EK::Name(n) => known.contains(n) || upper(n),
        EK::Template(ps) => ps.iter().all(|p| !matches!(p, TemplatePart::Code(e) if !go(e))),
        EK::List(es) | EK::Tuple(es) => es.iter().all(go),
        EK::Map(es) => es.iter().all(|(k, v)| go(k) && go(v)),
        EK::Unary(_, a) | EK::NotNull(a) | EK::As(a, ..) | EK::Field { obj: a, .. } => go(a),
        EK::Binary(_, a, b) | EK::Index(a, b) => go(a) && go(b),
        EK::If { cond, then, els } => go(cond) && go(then) && els.as_ref().is_some_and(|e| go(e)),
        EK::Call { callee, args, .. } => go(callee) && args.iter().all(|a| go(&a.expr)),
        EK::Lambda(l) => l.params.is_none() && matches!(&l.body.stmts[..], [Stmt { kind: SK::Expr(e), .. }] if go(e)),
        _ => false,
    }
}

/// The field that `this.name = ...` or `name = ...` gives a value.
fn gets(s: &Stmt) -> Option<(&str, &Expr)> {
    let SK::Assign { target, op: None, value } = &s.kind else { return None };
    match &target.kind {
        EK::Name(n) => Some((n, value)),
        EK::Field { obj, name, safe: false } if matches!(obj.kind, EK::This) => Some((&name.s, value)),
        _ => None,
    }
}

fn copy_of(e: Expr) -> Expr {
    let span = e.span;
    let copy = Expr { span, kind: EK::Field { obj: Box::new(e), name: Name { s: "clone".into(), span }, safe: false } };
    Expr { span, kind: EK::Call { callee: Box::new(copy), targs: vec![], args: vec![] } }
}

/// What a number, a Bool or something nullable is before it gets a value, as in Java.
fn zero(ty: &Type, span: Span) -> Option<Expr> {
    let kind = match &ty.kind {
        TypeKind::Named(n, _) => match n.as_str() {
            "Int" => EK::Int(0),
            "Float" => EK::Float(0.0),
            "Bool" => EK::Bool(false),
            _ => return None,
        },
        TypeKind::Nullable(_) => EK::Null,
        _ => return None,
    };
    Some(Expr { kind, span })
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
    /// `synchronized`
    locked: bool,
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
    let work = ex(EK::Lambda(Lambda { whole: true, open: false, params: Some(vec![]), body: Block { span, stmts: vec![Stmt { span, kind: SK::Expr(whole) }] } }));
    let make = ex(EK::Call { callee: Box::new(ex(EK::Name("Channel".into()))), targs: vec![of], args: vec![arg(ex(EK::Int(1)))] });
    b.stmts = vec![
        Stmt { span, kind: SK::Let { mutable: false, pat: Pat::Name(nm("$out")), ty: None, init: make } },
        Stmt { span, kind: SK::Expr(ex(EK::Call { callee: Box::new(ex(EK::Name("spawn".into()))), targs: vec![], args: vec![arg(work)] })) },
        Stmt { span, kind: SK::Expr(ex(EK::Return(Some(Box::new(out()))))) },
    ];
    Ok(())
}

/// `main(String[] args)`: what was written behind the name of the program.
fn takes_args(f: &mut Fun) {
    let [p] = &f.params[..] else { return };
    let TypeKind::Named(n, a) = &p.ty.kind else { return };
    if n != "List" || !matches!(&a[..], [Type { kind: TypeKind::Named(n, _), .. }] if n == "String") {
        return;
    }
    let (name, span) = (p.name.clone(), p.name.span);
    f.params.clear();
    let used = format!("{:?}", f.body).contains(&format!("Name({:?})", name.s));
    if let (FnBody::Block(b), true) = (&mut f.body, used) {
        let init = Expr { span, kind: EK::Call { callee: Box::new(Expr { kind: EK::Name("args".into()), span }), targs: vec![], args: vec![] } };
        b.stmts.insert(0, Stmt { span, kind: SK::Let { mutable: false, pat: Pat::Name(name), ty: None, init } });
    }
}

fn maybe_null(t: &Type) -> bool {
    matches!(t.kind, TypeKind::Nullable(_))
}

/// `List<Int>()`
fn empty(of: Type, span: Span) -> Expr {
    Expr { span, kind: EK::Call { callee: Box::new(Expr { kind: EK::Name("List".into()), span }), targs: vec![of], args: vec![] } }
}

/// `pet?.age = 5` only does something if there is a pet.
fn maybe_assign(target: Expr, op: Option<BinOp>, value: Expr) -> SK {
    let EK::Field { obj, name, safe: true } = target.kind else { return SK::Assign { target, op, value } };
    let span = target.span;
    let ex = |kind| Expr { kind, span };
    let there = "$there";
    let target = ex(EK::Field { obj: Box::new(ex(EK::Name(there.into()))), name, safe: false });
    let set = Stmt { span, kind: SK::Assign { target, op, value } };
    let arm = |kind, stmts| Arm { pats: vec![Pattern { kind, span }], guard: None, body: ex(EK::Block(Block { stmts, span })), span };
    let arms = vec![arm(PK::Null, vec![]), arm(PK::Name(vec![Name { s: there.into(), span }], None), vec![set])];
    SK::Expr(ex(EK::When { mode: Mode::Mut, subject: Some(obj), arms }))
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
            (_, Some("xor")) => return Some("write `!=` between two Bools, or `^` between two numbers".into()),
            (_, Some("to")) => return Some("a map is written `[\"a\": 1, \"b\": 2]`".into()),
            (_, Some("def" | "fn" | "func")) => return Some("functions start with `function`: `function add(a: Int, b: Int): Int`".into()),
            (_, Some("elif" | "elseif" | "elsif")) => return Some("write `else if`".into()),
            (Some("def" | "fn" | "func"), _) => return Some("functions start with `function`: `function add(a: Int, b: Int): Int`".into()),
            (Some("let" | "const" | "final"), Some(n)) => return Some(format!("write `val {n} = ...`, or `var {n} = ...` if it changes later")),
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
    /// `System.in`, and `Day.class`, which only an `EnumMap` wants to know
    fn after_dot(&mut self) -> Res<Name> {
        let system = self.pos > 1 && matches!(&self.toks[self.pos - 2].tok, Tok::Ident(s) if s == "System");
        if system && self.is("in") {
            return Ok(Name { s: "in".into(), span: self.bump().span });
        }
        if self.is("class") {
            return Ok(Name { s: "$class".into(), span: self.bump().span });
        }
        self.name("a field or method name")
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
        let arm = std::mem::take(&mut self.arm);
        let mut out = vec![];
        while !self.is(close) {
            out.push(f(self)?);
            if !self.eat(",") {
                break;
            }
        }
        self.arm = arm;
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
        let (pos, depth, arm, level) = (self.pos, self.depth, self.arm, self.level);
        match f(self) {
            Ok(v) => Some(v),
            Err(_) => {
                (self.pos, self.depth, self.arm, self.level) = (pos, depth, arm, level);
                None
            }
        }
    }
    fn end_of_stmt(&mut self) -> Res<()> {
        let after_comma = self.pos > 0 && self.toks[self.pos - 1].tok == Tok::Sym(",");
        if self.eat(";") || self.is("}") || self.nl() || after_comma || *self.tok() == Tok::Eof {
            return Ok(());
        }
        // `if (a) { ... } b()`
        let closed = self.pos > 0 && self.toks[self.pos - 1].tok == Tok::Sym("}");
        if closed && self.habit().is_none() && !matches!(self.tok(), Tok::Kw("else" | "catch" | "in" | "is" | "throws") | Tok::Sym(")" | "]" | "," | ":" | "." | "->" | "=")) {
            return Ok(());
        }
        Err(Diag::error("syntax", self.span(), format!("did not expect {} here", describe(self.tok())))
            .help(self.habit().unwrap_or("is something missing before it? Otherwise start a new line".into())))
    }

    fn word(&self, w: &str) -> bool {
        self.word_at(0, w)
    }
    fn word_at(&self, n: usize, w: &str) -> bool {
        matches!(&self.at(n).tok, Tok::Ident(s) if s == w)
    }
    fn eat_word(&mut self, w: &str) -> bool {
        let hit = self.word(w);
        if hit {
            self.bump();
        }
        hit
    }
    /// Behind the `)` or `}` that closes the bracket `n` tokens on.
    fn behind(&self, mut n: usize) -> usize {
        let mut deep = 0;
        loop {
            match self.at(n).tok {
                Tok::Sym("(" | "[" | "{") => deep += 1,
                Tok::Sym(")" | "]" | "}") => deep -= 1,
                Tok::Eof => return n,
                _ => {}
            }
            n += 1;
            if deep == 0 {
                return n;
            }
        }
    }
    /// `Dog(String name) {` inside of `class Dog`
    fn ctor_at(&self, n: usize) -> bool {
        matches!((&self.at(n).tok, self.named.last()), (Tok::Ident(s), Some(c)) if s == c) && self.is_at(n + 1, "(") && {
            let k = self.behind(n + 1);
            self.is_at(k, "{") && !self.at(k).nl || self.is_at(k, "throws") || self.is_at(k, "{") && self.at(k).nl && !upper(self.named.last().unwrap())
        }
    }
    fn exit(&self) -> Option<Exit> {
        self.exits.last().copied()
    }
    /// Read something that can be left on its own.
    fn within<T>(&mut self, x: Exit, f: impl FnOnce(&mut Self) -> Res<T>) -> Res<T> {
        self.exits.push(x);
        let r = f(self);
        self.exits.pop();
        r
    }
    /// All places where code leaves early have to be dealt with by now.
    fn settled(&mut self, from: usize, done: &HashSet<u32>, what: &str, help: &str) -> Res<()> {
        let left = self.marks[from..].iter().find(|m| !done.contains(&m.lo)).copied();
        self.marks.truncate(from);
        match left {
            Some(at) => Err(Diag::error("syntax", at, format!("this cannot leave the {what} from in here")).help(help)),
            None => Ok(()),
        }
    }

    // ---- a type in front of a name, as in Java ----
    /// Behind the bracket that closes the one at `n`, if only types are in between.
    fn closed_at(&self, mut n: usize) -> Option<usize> {
        let mut deep = 0;
        loop {
            match &self.at(n).tok {
                Tok::Sym("<" | "(") => deep += 1,
                Tok::Sym(">" | ")") => deep -= 1,
                Tok::Ident(_) | Tok::Sym("," | "?" | "." | "->" | ":" | "&" | "[" | "]") => {}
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
        loop {
            if self.is_at(n, "?") {
                n += 1;
            } else if self.is_at(n, "[") && self.is_at(n + 1, "]") {
                n += 2;
            } else {
                return Some(n);
            }
        }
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
            let java = self.is("import") && java_import(&self.toks[self.pos + 1..]);
            if java || self.word("package") && matches!(self.at(1).tok, Tok::Ident(_)) && !self.at(1).nl {
                // Lists, maps and the rest are built in.
                self.bump();
                while !self.toks[self.pos].nl && !self.is(";") && *self.tok() != Tok::Eof {
                    self.bump();
                }
            } else if self.eat("import") {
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
        m.said = std::mem::take(&mut self.types.said);
        m.finals = std::mem::take(&mut self.types.finals);
        m.autos = std::mem::take(&mut self.types.autos);
        m.nulls = std::mem::take(&mut self.types.nulls);
        if let Some(f) = m.funs.iter_mut().find(|f| f.name.s == "main" && f.recv.is_none()) {
            takes_args(f);
        } else if script.is_empty() || only_vals {
            // `class Main { static void main(String[] args) { ... } }`
            for c in &mut m.classes {
                let Some(f) = c.methods.iter_mut().find(|f| f.name.s == "main" && f.is_static) else { continue };
                takes_args(f);
                let span = f.name.span;
                let ex = |kind| Expr { kind, span };
                let main = ex(EK::Field { obj: Box::new(ex(EK::Name(c.name.s.clone()))), name: f.name.clone(), safe: false });
                let mut call = ex(EK::Call { callee: Box::new(main), targs: vec![], args: vec![] });
                if f.throws.is_some() {
                    call = ex(EK::Try(Box::new(call)));
                }
                f.private = false;
                let body = FnBody::Block(Block { span, stmts: vec![Stmt { span, kind: SK::Expr(call) }] });
                let throws = f.throws.clone();
                m.funs.push(Fun { throws, ..Fun::new(Name { s: "main".into(), span }, body) });
                break;
            }
        }
        let has_main = m.funs.iter().any(|f| f.name.s == "main" && f.recv.is_none());
        if only_vals {
            for s in script {
                if matches!(s.kind, SK::Let { init: Expr { kind: EK::Later, .. }, .. }) {
                    return Err(Diag::error("syntax", s.span, "a constant needs its value right away").help("add `= ...`"));
                }
                if let SK::Let { pat: Pat::Name(name), ty, init, .. } = s.kind {
                    m.globals.push(Global { changes: false, name, ty, init });
                }
            }
        } else if has_main {
            let bad = script.iter().find(|s| !matches!(s.kind, SK::Let { mutable: false, pat: Pat::Name(_), .. })).unwrap_or(&script[0]);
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
                    m.globals.push(Global { changes: false, name, ty, init });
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
            if p.eat(":") || p.eat_word("extends") {
                bounds.push(p.ty()?);
                while p.eat("&") {
                    bounds.push(p.ty()?);
                }
            }
            Ok(TParam { name, bounds })
        })
        .map(|ts| self.keys_of(ts))
    }

    /// `class Repo<K, V>` with a `Map<K, V>` in it: a `K` has to be able to be a key.
    fn keys_of(&self, mut ts: Vec<TParam>) -> Vec<TParam> {
        let (mut deep, mut n) = (0, 0);
        loop {
            match &self.at(n).tok {
                Tok::Eof => break,
                t if deep == 0 && n > 0 && self.at(n).nl && !matches!(t, Tok::Sym("{" | ":")) && !self.word_at(n, "extends") && !self.word_at(n, "implements") => break,
                Tok::Sym("{" | "(" | "[") => deep += 1,
                Tok::Sym("}") if deep == 1 => break,
                Tok::Sym("}" | ")" | "]") if deep == 0 => break,
                Tok::Sym("}" | ")" | "]") => deep -= 1,
                Tok::Sym(";") if deep == 0 => break,
                Tok::Ident(s) if self.is_at(n + 1, "<") => {
                    let need = match s.as_str() {
                        "Map" | "HashMap" | "LinkedHashMap" | "ConcurrentHashMap" | "Set" | "HashSet" | "LinkedHashSet" => Some("Hashable"),
                        "TreeMap" | "TreeSet" | "SortedMap" | "SortedSet" | "PriorityQueue" => Some("Comparable"),
                        _ => None,
                    };
                    if let (Some(need), Tok::Ident(k)) = (need, &self.at(n + 2).tok) {
                        let span = self.at(n + 2).span;
                        if let Some(t) = ts.iter_mut().find(|t| t.name.s == *k) {
                            if !t.bounds.iter().any(|b| matches!(&b.kind, TypeKind::Named(n, _) if n == need)) {
                                t.bounds.push(Type { kind: TypeKind::Named(need.into(), vec![]), span });
                            }
                        }
                    }
                }
                _ => {}
            }
            n += 1;
        }
        ts
    }

    /// Does a class, enum, interface or object start `n` tokens on? Where its name is.
    fn type_at(&self, mut n: usize) -> Option<usize> {
        while matches!(&self.at(n).tok, Tok::Kw("private" | "static")) || matches!(&self.at(n).tok, Tok::Ident(s) if ["data", "abstract", "sealed", "final", "protected", "native", "inner", "public", "open"].contains(&s.as_str())) {
            n += 1;
        }
        if self.is_at(n, "enum") && self.is_at(n + 1, "class") {
            return Some(n + 2);
        }
        let record = self.word_at(n, "record") && matches!(&self.at(n + 1).tok, Tok::Ident(s) if upper(s)) && ["(", "<"].iter().any(|s| self.is_at(n + 2, s));
        if record {
            return Some(n + 1);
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
                    "protected" | "public" | "open" => {}
                    // `record Point(int x, int y)` is a data class.
                    "record" => {
                        data = Some(at);
                        break;
                    }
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
                c.statics.push((Global { changes: false, name: Name { s: "$it".into(), span }, ty: None, init }, false, false));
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
            if depth == 0 && t.nl && end > start && open.is_none() && t.tok != Tok::Sym("{") && !matches!(&t.tok, Tok::Ident(s) if s == "extends" || s == "implements") {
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
                Tok::Ident(s) if ["override", "abstract", "protected", "final", "infix", "native", "async", "public", "default", "open", "synchronized", "volatile", "transient"].contains(&s.as_str()) => n += 1,
                Tok::Ident(s) if s == "late" && (self.is_at(n + 1, "val") || self.is_at(n + 1, "var") || self.front_value(n + 1)) => n += 1,
                _ => return self.ctor_at(n) || self.front_at(n).is_some_and(|k| self.is_at(k + 1, "(")) || self.front_value(n) || self.front_list(n),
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
                // An object is only ever used by one thread at a time; only what is static needs a lock.
                Tok::Ident(s) if s == "synchronized" && self.is_member() => m.locked = true,
                Tok::Ident(s) if (s == "volatile" || s == "transient") && in_type && self.is_member() => {}
                Tok::Ident(s) if (s == "infix" || s == "public" || in_type && (s == "default" || s == "open")) && self.is_member() => {}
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
        Ok((Expr { span: block.span, kind: EK::Lambda(Lambda { whole: true, open: false, params: Some(ps), body: block }) }, given))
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
        // `{ total = 0; }` runs when an object is made.
        if self.is("{") && self.named.last().is_some_and(|n| !n.is_empty()) {
            return Ok(Member::Init(self.within(Exit::Fun, |p| p.block())?, None));
        }
        // `static { ... }` runs before `main` does.
        if self.is("static") && self.is_at(1, "{") {
            let span = self.bump().span;
            let b = self.within(Exit::Fun, |p| p.block())?;
            return Ok(Member::Fun(Fun { is_static: true, ..Fun::new(Name { s: format!("$start{}", self.pos), span }, FnBody::Block(b)) }));
        }
        let lo = self.span();
        let m = self.mods(true)?;
        if self.word("constructor") && self.is_at(1, "(") {
            return Ok(Member::Fun(self.constructor(m.private, m.native)?));
        }
        if self.ctor_at(0) {
            self.ctors.push(Ctor { pos: self.pos, private: m.private });
            self.pos += self.behind(1);
            while !self.is("{") && *self.tok() != Tok::Eof {
                self.bump();
            }
            self.pos += self.behind(0);
            return Ok(Member::Type);
        }
        // `Point { ... }` in `record Point(int x)` checks what it is given.
        if matches!((self.tok(), self.named.last()), (Tok::Ident(s), Some(c)) if s == c) && self.is_at(1, "{") {
            self.bump();
            return Ok(Member::Init(self.within(Exit::Fun, |p| p.block())?, None));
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
        let mutable = if front { !m.is_final && !m.is_abstract } else { self.bump().tok == Tok::Kw("var") && !m.is_final };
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
        let init = if self.eat("=") { Some(self.value(&ty)?) } else { None };
        if let Some(init) = &init {
            ty = nearer(ty, init);
        }
        if m.late {
            if !mutable {
                return Err(Diag::error("syntax", lo.to(name.span), "a `val` cannot be `late`, because it never changes").help(format!("write `late var {}`, or leave out `late` and give it its value in `init`", name.s)));
            }
            if m.is_static || init.is_some() || ty.is_none() {
                return Err(Diag::error("syntax", lo.to(name.span), "`late` is for a field that gets its value later").help(format!("write `late var {}: String`, for example", name.s)));
            }
            self.late.push(name.s.clone());
        }
        // `final List<Integer> xs` always is the same list, but things can be added to it.
        let empty = init.as_ref().is_some_and(|e| match &e.kind {
            EK::List(es) => es.is_empty(),
            EK::Map(es) => es.is_empty(),
            EK::Call { callee, args, .. } => args.is_empty() && matches!(&callee.kind, EK::Name(n) if MADE.contains(&n.as_str())),
            EK::As(e, ..) => matches!(&e.kind, EK::List(es) if es.is_empty()),
            _ => false,
        });
        let inside = front && m.is_final && !m.is_abstract && (!m.is_static || empty) && ty.as_ref().is_some_and(|t| !solid(t));
        let mutable = mutable || inside;
        if inside {
            self.types.finals.push(name.span);
        }
        if m.is_static {
            // `static int made;` starts as in Java.
            let zero = |t: &Type| match &t.kind {
                TypeKind::Named(n, a) if a.is_empty() => match n.as_str() {
                    "Int" => Some(EK::Int(0)),
                    "Float" => Some(EK::Float(0.0)),
                    "Bool" => Some(EK::Bool(false)),
                    _ => None,
                },
                TypeKind::Nullable(_) => Some(EK::Null),
                _ => None,
            };
            let span = name.span;
            let Some(mut init) = init.or_else(|| ty.as_ref().filter(|_| mutable).and_then(zero).map(|kind| Expr { kind, span })) else {
                return Err(Diag::error("syntax", span, format!("`{}` needs a value", name.s)).help("add `= ...`"));
            };
            if mutable {
                let made = Expr { kind: EK::Name("Shared".into()), span: init.span };
                init = Expr { span: init.span, kind: EK::Call { callee: Box::new(made), targs: ty.into_iter().collect(), args: vec![crate::java::arg(init, Mode::Read)] } };
                return Ok(Member::Static(Global { changes: true, name, ty: None, init }, m.private, m.protected));
            }
            return Ok(Member::Static(Global { changes: false, name, ty, init }, m.private, m.protected));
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
        let body = if self.eat("=") { FnBody::Expr(self.body_expr()?) } else { FnBody::Block(self.block()?) };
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
        let mut block = None;
        if self.is("{") && !self.nl() {
            let from = self.pos;
            let b = self.within(Exit::Fun, |p| p.block())?;
            let mut said = HashSet::new();
            words(&self.toks[from..self.pos], &mut said);
            block = Some((b, said));
        }
        Ok(self.another(Made { span, params, throws, private, up: None, other: Some(args), first: None, stmts: vec![], body: self.pos..self.pos }, block))
    }

    /// A constructor that uses the main one, and does what is in `block` afterwards.
    fn another(&mut self, c: Made, block: Option<(Block, HashSet<String>)>) -> Fun {
        let Made { span, params, throws, private, other, body: at, .. } = c;
        let ex = |kind| Expr { kind, span };
        let mut body = ex(EK::Call { callee: Box::new(ex(EK::Name("$new".into()))), targs: vec![], args: other.unwrap_or_default() });
        if throws.is_some() {
            body = ex(EK::Try(Box::new(body)));
        }
        if let Some((block, said)) = block {
            // What it does afterwards is a hidden function of the new object.
            let used: Vec<Param> = params.iter().filter(|p| said.contains(&p.name.s)).cloned().collect();
            let nm = |s: String| Name { s, span };
            let after = nm(format!("$after{}", at.start));
            let made = || ex(EK::Name("$object".into()));
            let args = used.iter().map(|p| Arg { name: None, mode: Mode::Own, span, expr: ex(EK::Name(p.name.s.clone())) }).collect();
            let mut call = ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(made()), name: after.clone(), safe: false })), targs: vec![], args });
            if throws.is_some() {
                call = ex(EK::Try(Box::new(call)));
            }
            self.made.push(Fun { self_mode: Mode::Mut, private: true, throws: throws.clone(), params: used, ..Fun::new(after, FnBody::Block(block)) });
            let stmts = vec![
                Stmt { span, kind: SK::Let { mutable: true, pat: Pat::Name(nm("$object".into())), ty: None, init: body } },
                Stmt { span, kind: SK::Expr(call) },
                Stmt { span, kind: SK::Expr(ex(EK::Return(Some(Box::new(made()))))) },
            ];
            return Fun { params, is_static: true, private, throws, ..Fun::new(Name { s: "$new".into(), span }, FnBody::Block(Block { stmts, span })) };
        }
        Fun { params, is_static: true, private, throws, ..Fun::new(Name { s: "$new".into(), span }, FnBody::Expr(body)) }
    }

    /// `class Node { T value; }` inside of `class Line<T>` is a `Node<T>`.
    fn share(&mut self, ts: &[TParam]) {
        let end = self.pos + self.behind(0);
        let mut deep = 0;
        let mut found: Vec<(String, Vec<String>)> = vec![];
        for i in self.pos..end {
            match &self.toks[i].tok {
                Tok::Sym("{") => deep += 1,
                Tok::Sym("}") => deep -= 1,
                Tok::Kw("class") if deep == 1 => {
                    let Tok::Ident(n) = &self.toks[i + 1].tok else { continue };
                    let mut k = i;
                    while matches!(&self.toks[k - 1].tok, Tok::Kw("private" | "static")) || matches!(&self.toks[k - 1].tok, Tok::Ident(w) if ["public", "protected", "final", "inner", "abstract"].contains(&w.as_str())) {
                        k -= 1;
                    }
                    let kept = self.toks[k..i].iter().any(|t| t.tok == Tok::Kw("static") || matches!(&t.tok, Tok::Ident(w) if w == "inner"));
                    if kept || self.toks[i + 2].tok == Tok::Sym("<") {
                        continue;
                    }
                    let Some(open) = (i + 2..end).find(|k| self.toks[*k].tok == Tok::Sym("{")) else { continue };
                    let close = open + self.behind(open - self.pos).saturating_sub(open - self.pos);
                    let says = |t: &TParam| self.toks[i + 2..close].iter().any(|x| matches!(&x.tok, Tok::Ident(w) if *w == t.name.s));
                    let used: Vec<String> = ts.iter().filter(|t| says(t)).map(|t| t.name.s.clone()).collect();
                    if !used.is_empty() {
                        found.push((n.clone(), used));
                    }
                }
                _ => {}
            }
        }
        if found.is_empty() {
            return;
        }
        for i in (self.pos..end).rev() {
            let Tok::Ident(n) = &self.toks[i].tok else { continue };
            let Some((_, ts)) = found.iter().find(|f| f.0 == *n) else { continue };
            let made = matches!(&self.toks[i - 1].tok, Tok::Ident(w) if w == "new");
            if self.toks[i - 1].tok == Tok::Sym(".") || matches!(self.toks[i + 1].tok, Tok::Sym("<" | "." | "::")) || self.toks[i + 1].tok == Tok::Sym("(") && !made {
                continue;
            }
            let at = Span { lo: self.toks[i].span.hi, ..self.toks[i].span };
            let token = |tok| Token { tok, span: at, nl: false };
            let mut all = vec![token(Tok::Sym("<"))];
            for (k, t) in ts.iter().enumerate() {
                if k > 0 {
                    all.push(token(Tok::Sym(",")));
                }
                all.push(token(Tok::Ident(t.clone())));
            }
            all.push(token(Tok::Sym(">")));
            self.toks.splice(i + 1..i + 1, all);
        }
    }

    /// Read `Dog(String name) { ... }`, which starts at `c.pos`.
    fn read_ctor(&mut self, c: &Ctor) -> Res<Made> {
        let (pos, depth) = (std::mem::replace(&mut self.pos, c.pos), std::mem::replace(&mut self.depth, 0));
        let span = self.bump().span;
        self.expect("(")?;
        let params = self.list(")", |p| p.param())?;
        if let Some(p) = params.iter().find(|p| p.mode == Mode::Mut) {
            return Err(Diag::error("syntax", p.name.span, "a constructor keeps what it is given, so it cannot change something of others").help("remove `mutate`"));
        }
        let throws = self.throws(false)?;
        self.expect("{")?;
        let from = self.pos;
        let held = self.alias.len();
        let (mut stmts, mut up, mut other, mut at) = (vec![], None, None, None);
        self.exits.push(Exit::Fun);
        while !self.is("}") {
            if self.eat(";") {
                continue;
            }
            if *self.tok() == Tok::Eof {
                return self.fail("`}`");
            }
            let s = self.stmt()?;
            let first = stmts.is_empty() && up.is_none() && other.is_none();
            match s.kind {
                SK::Expr(Expr { kind: EK::Call { callee, args, .. }, .. }) if first && matches!(&callee.kind, EK::Name(n) if n == "super") => (up, at) = (Some(args), Some(callee.span)),
                SK::Expr(Expr { kind: EK::Call { callee, args, .. }, .. }) if first && matches!(callee.kind, EK::This) => (other, at) = (Some(args), Some(callee.span)),
                _ => stmts.push(s),
            }
            stmts.append(&mut self.more);
            self.end_of_stmt()?;
        }
        self.exits.pop();
        self.alias.truncate(held);
        let body = from..self.pos;
        (self.pos, self.depth) = (pos, depth);
        Ok(Made { span, params, throws, private: c.private, up, other, first: at, stmts, body })
    }

    /// Remember the names in a constructor for the editor.
    fn note(&mut self, class: Span, m: &Made, fields: &[Field]) {
        let params: Vec<String> = m.params.iter().map(|p| p.name.s.clone()).collect();
        let fields: Vec<String> = fields.iter().map(|f| f.name.s.clone()).collect();
        let mut out = vec![];
        spoken(&self.toks[m.body.clone()], &params, &fields, &mut out);
        let said = &mut self.types.said;
        said.push(Said { class, at: m.span, what: What::Class });
        said.extend(m.first.map(|at| Said { class, at, what: if m.up.is_some() { What::Super } else { What::This } }));
        for p in &m.params {
            let uses = out.iter().filter(|x| x.1 && x.0 == p.name.s).map(|x| x.2).collect();
            said.push(Said { class, at: p.name.span, what: What::Param(p.name.s.clone(), uses) });
        }
        said.extend(out.into_iter().filter(|x| !x.1).map(|x| Said { class, at: x.2, what: What::Field(x.0) }));
    }

    /// Turn constructors as in Java into what the class takes and does.
    fn use_ctors(&mut self, ctors: Vec<Ctor>, c: &mut Class, header: bool, setup: &mut Option<Block>, fails: &mut Option<Type>) -> Res<()> {
        let mut all = vec![];
        for x in &ctors {
            let m = self.read_ctor(x)?;
            self.note(c.name.span, &m, &c.props);
            all.push((x, m));
        }
        let (full, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|x| x.1.other.is_none());
        if let (Some((_, m)), true) = (full.first(), header) {
            return Err(Diag::error("syntax", m.span, "another constructor has to use the main one").help(format!("start it with `this(...)`, as in `{}() {{ this(...); }}`", c.name.s)));
        }
        let Some(main) = (0..full.len()).rev().max_by_key(|i| full[*i].1.params.len()) else {
            if !header {
                return Err(Diag::error("syntax", others[0].1.span, "these constructors only call each other").help("one of them has to give the fields their values"));
            }
            return self.use_others(others.into_iter().map(|x| x.1).collect());
        };
        // Which parameters go straight into a field?
        let direct = |m: &Made, c: &Class| -> Vec<(String, String)> {
            let mut out: Vec<(String, String)> = vec![];
            for s in &m.stmts {
                let Some((f, v)) = gets(s) else { break };
                let EK::Name(p) = &v.kind else { continue };
                if sets(&self.toks[m.body.clone()], p) {
                    continue;
                }
                let (Some(ty), Some(f)) = (m.params.iter().find(|x| x.name.s == *p).map(|p| &p.ty), c.props.iter().find(|x| x.name.s == f)) else { continue };
                let plain = f.init.as_ref().is_none_or(|e| matches!(e.kind, EK::Int(_) | EK::Float(_) | EK::Str(_) | EK::Bool(_) | EK::Char(_) | EK::Null) || matches!(&e.kind, EK::List(es) if es.is_empty()));
                if plain && f.ty.as_ref().is_some_and(|t| t.same(ty)) && !out.iter().any(|x| x.0 == *p || x.1 == f.name.s) {
                    out.push((p.clone(), f.name.s.clone()));
                }
            }
            out
        };
        let map = direct(&full[main].1, c);
        let body = full[main].1.body.clone();
        let changing: Vec<bool> = full[main].1.params.iter().map(|p| sets(&self.toks[body.clone()], &p.name.s)).collect();
        let mut names: HashMap<String, String> = HashMap::new();
        for p in &full[main].1.params {
            let to = map.iter().find(|x| x.0 == p.name.s).map(|x| x.1.clone()).unwrap_or(format!("{GIVEN}{}", p.name.s));
            if to != p.name.s {
                renamed(&mut self.toks[body.clone()], &p.name.s, &to);
            }
            names.insert(p.name.s.clone(), to);
        }
        let mut m = self.read_ctor(full[main].0)?;
        let was = c.props.clone();
        let kept: Vec<String> = map.iter().map(|x| x.1.clone()).collect();
        let mut begun: Vec<String> = vec![];
        m.stmts.retain(|s| match gets(s) {
            Some((f, Expr { kind: EK::Name(v), .. })) if f == v && kept.contains(v) && !begun.contains(v) => {
                begun.push(v.clone());
                false
            }
            _ => true,
        });
        c.props.retain(|f| !kept.contains(&f.name.s));
        let mut known: HashSet<String> = names.values().cloned().collect();
        let (mut rest, mut early, mut firsts) = (vec![], true, vec![]);
        for s in std::mem::take(&mut m.stmts) {
            if let (Some((f, v)), true) = (gets(&s), early) {
                if let Some(at) = c.props.iter().position(|p| p.name.s == f && p.init.is_none()).filter(|_| free(v, &known)) {
                    c.props[at].init = Some(v.clone());
                    firsts.push(f.to_string());
                    known.insert(f.to_string());
                    continue;
                }
            }
            early = false;
            rest.push(s);
        }
        // What the rest still needs is kept in a hidden field.
        let text = format!("{rest:?}");
        for (p, changing) in full[main].1.params.iter().zip(changing) {
            let n = &names[&p.name.s];
            let needed = text.contains(&format!("Name({n:?})"));
            let at = was.iter().find(|f| f.name.s == *n && kept.contains(n));
            let mut name = Name { s: n.clone(), span: at.map_or(p.name.span, |f| f.name.span) };
            if at.is_none() && needed {
                name.s = format!("{HELD}{}", p.name.s);
                renamed(&mut self.toks[body.clone()], n, &name.s);
            }
            // The parent gets a copy of what is needed here too.
            if at.is_some() || needed {
                for a in m.up.iter_mut().flatten() {
                    if matches!(&a.expr.kind, EK::Name(x) if x == n) {
                        a.expr = copy_of(Expr { kind: EK::Name(name.s.clone()), span: a.expr.span });
                    }
                }
            }
            let hidden = Field { name: name.clone(), ty: None, mutable: changing, private: true, protected: false, is_override: false, init: None, many: false };
            c.ctor.push(Field { name, ty: Some(p.ty.clone()), init: p.default.clone(), many: p.many, ..at.cloned().unwrap_or(hidden) });
        }
        if text.contains(&format!("Name(\"{GIVEN}")) {
            let n = rest.len();
            let again = self.read_ctor(full[main].0)?.stmts;
            rest = again[again.len() - n..].to_vec();
            for (f, v) in again.iter().filter_map(gets) {
                if let Some(at) = firsts.iter().position(|x| x == f) {
                    firsts.remove(at);
                    c.props.iter_mut().find(|p| p.name.s == f).unwrap().init = Some(v.clone());
                }
            }
        }
        if let Some(args) = m.up.clone() {
            match &mut c.parent {
                Some((_, old)) if old.is_empty() => *old = args,
                Some(_) => return Err(Diag::error("inheritance", m.span, "the parent already gets its values behind the name of the class").help("leave out one of the two")),
                None if args.is_empty() => {}
                None => return Err(Diag::error("inheritance", m.span, format!("`{}` has no parent class for `super(...)`", c.name.s)).help(format!("write `class {} extends Parent`", c.name.s))),
            }
        }
        c.private_ctor |= m.private;
        let extra = !rest.is_empty();
        if extra || m.throws.is_some() {
            if let (Some(a), Some(b)) = (&*fails, &m.throws) {
                if !a.same(b) {
                    return Err(Diag::error("syntax", b.span, "the `init` of this class fails with something else").help("put both after `throws` in both places"));
                }
            }
            *fails = fails.take().or(m.throws);
            match setup {
                Some(b) => b.stmts.extend(rest),
                None => *setup = Some(Block { stmts: rest, span: m.span }),
            }
        }
        let mut later = vec![];
        for (i, (_, o)) in full.into_iter().enumerate() {
            if i == main {
                continue;
            }
            let both = |o: &Made, at: Span, what: String| Err(Diag::error("syntax", o.span, what).note(at, "the one with the most parameters").help("let it start with `this(...)`, which calls the other one"));
            if extra {
                return both(&o, m.span, "two constructors of a class cannot both do all the work".into());
            }
            let mut args = vec![];
            let mut stmts = o.stmts.clone();
            for f in &c.ctor {
                let up = m.up.iter().flatten().position(|a| matches!(&a.expr.kind, EK::Name(n) if *n == f.name.s));
                let value = if f.name.s.starts_with(GIVEN) {
                    match up.and_then(|i| o.up.as_ref()?.get(i)) {
                        Some(a) => a.expr.clone(),
                        None => return both(&o, m.span, format!("this constructor does not say what `{}` is", plain(&f.name.s))),
                    }
                } else if let Some(at) = stmts.iter().position(|s| gets(s).is_some_and(|g| g.0 == f.name.s)) {
                    let SK::Assign { value, .. } = stmts.remove(at).kind else { unreachable!() };
                    value
                } else {
                    let first = was.iter().find(|p| p.name.s == f.name.s).and_then(|p| p.init.clone());
                    match first.or_else(|| zero(f.ty.as_ref().unwrap(), o.span)) {
                        Some(e) => e,
                        None => return both(&o, m.span, format!("this constructor gives `{}` no value", f.name.s)),
                    }
                };
                args.push(Arg { name: None, mode: Mode::Own, span: value.span, expr: value });
            }
            if let Some(f) = stmts.iter().filter_map(gets).find_map(|g| c.props.iter().find(|p| !p.mutable && p.name.s == g.0)) {
                return both(&o, m.span, format!("`{}` never changes, so only the main constructor can give it a value", f.name.s));
            }
            later.push(Made { other: Some(args), stmts, ..o });
        }
        later.extend(others.into_iter().map(|x| x.1));
        self.use_others(later)
    }
    fn use_others(&mut self, cs: Vec<Made>) -> Res<()> {
        for mut c in cs {
            c.params.iter_mut().for_each(|p| p.mode = Mode::Own);
            let mut block = None;
            if !c.stmts.is_empty() {
                let mut said = HashSet::new();
                words(&self.toks[c.body.clone()], &mut said);
                let text = format!("{:?}", c.stmts);
                said.retain(|w| text.contains(&format!("Name({w:?})")));
                for a in c.other.iter_mut().flatten() {
                    if matches!(&a.expr.kind, EK::Name(n) if said.contains(n)) {
                        a.expr = copy_of(a.expr.clone());
                    }
                }
                block = Some((Block { stmts: std::mem::take(&mut c.stmts), span: c.span }, said));
            }
            let f = self.another(c, block);
            self.made.push(f);
        }
        Ok(())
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
        let body = if self.eat("=") { FnBody::Expr(self.body_expr()?) } else { FnBody::Block(self.block()?) };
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
        // Waiting is never interrupted here.
        all.retain(|t| !interrupted(t));
        if all.len() <= 1 {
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
        let (mut parent, mut ifaces) = (None, vec![]);
        loop {
            let t = self.ty()?;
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
        self.nameless_rest(span, parent, ifaces)
    }
    fn nameless_rest(&mut self, span: Span, parent: Option<(Type, Vec<Arg>)>, ifaces: Vec<Type>) -> Res<Expr> {
        let called = match parent.iter().map(|p| &p.0).chain(&ifaces).next() {
            Some(Type { kind: TypeKind::Named(n, _), .. }) => n.rsplit('.').next().unwrap().to_string(),
            _ => String::new(),
        };
        self.named.push(String::new());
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
                Member::Fun(f) if f.is_static || !f.tparams.is_empty() || f.throws.is_some() || f.self_mode == Mode::Own || f.params.iter().any(|p| p.mode != Mode::Read || p.many || p.default.is_some()) => {
                    named(f.name.span, "can only have plain functions, without `throws`, `own` or type parameters")?;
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
                    let code = Expr { span: block.span, kind: EK::Lambda(Lambda { whole: true, open: false, params: Some(params), body: block }) };
                    args.push(Arg { name: None, mode: Mode::Read, span: at, expr: code });
                    ctor.push(Field { name: field.clone(), ty: Some(ty), mutable: false, private: true, protected: false, is_override: false, init: None, many: false });
                    let given = f.params.iter().map(|p| Arg { name: None, mode: Mode::Read, span: at, expr: ex(EK::Name(p.name.s.clone())) }).collect();
                    let callee = ex(EK::Field { obj: Box::new(ex(EK::This)), name: field, safe: false });
                    let call = ex(EK::Call { callee: Box::new(callee), targs: vec![], args: given });
                    let stmt = SK::Expr(if f.ret.is_some() { ex(EK::Return(Some(Box::new(call)))) } else { call });
                    methods.push(Fun { body: FnBody::Block(Block { span: at, stmts: vec![Stmt { span: at, kind: stmt }] }), ..f });
                }
                Member::Field(Field { name, ty, init: Some(init), mutable: true, .. }) => {
                    let at = name.span;
                    p.types.autos.push(at);
                    let made = Expr { kind: EK::Name("Shared".into()), span: at };
                    let init = Expr { span: at, kind: EK::Call { callee: Box::new(made), targs: ty.into_iter().collect(), args: vec![crate::java::arg(init, Mode::Read)] } };
                    stmts.push(Stmt { span: at, kind: SK::Let { mutable: false, pat: Pat::Name(name), ty: None, init } });
                }
                Member::Field(f) if f.mutable => {
                    let n = f.name.s;
                    return Err(Diag::error("syntax", f.name.span, "this value needs something to start with").help(format!("give `{n}` a value to start with")));
                }
                Member::Field(Field { name, ty, init: Some(init), .. }) => stmts.push(Stmt { span: name.span, kind: SK::Let { mutable: false, pat: Pat::Name(name), ty, init } }),
                Member::Field(f) => return Err(Diag::error("syntax", f.name.span, format!("`{}` needs a value", f.name.s)).help("add `= ...`")),
                Member::Static(g, ..) => return named(g.name.span, "cannot have `static` values"),
                Member::Init(b, _) => stmts.extend(b.stmts),
                Member::Type => {}
            }
            Ok(())
        })?;
        self.named.pop();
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
        // `function first<T>(items: List<T>)`
        let tparams = if tparams.is_empty() && self.is("<") { self.tparams()? } else { tparams };
        self.expect("(")?;
        let mut params = self.list(")", |p| p.param())?;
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
        if let ([p], "equals", Some((c, ts))) = (&mut params[..], name.s.as_str(), self.outers.last().cloned().flatten()) {
            if m.in_type && matches!(&p.ty.kind, TypeKind::Named(n, _) if n == "Object" || *n == c.s) {
                let ts = ts.iter().map(|t| Type { kind: TypeKind::Named(t.name.s.clone(), vec![]), span: p.ty.span }).collect();
                p.ty.kind = TypeKind::Named(c.s.clone(), ts);
                self.same_class(&p.name.s.clone(), &c.s);
            }
        }
        // `House add(Door d) { ...; return this; }` goes on with the same house.
        let own = matches!((&ret, self.outers.last()), (Some(Type { kind: TypeKind::Named(n, _), .. }), Some(Some((c, _)))) if *n == c.s);
        let fluent = own && m.in_type && !m.is_static && m.changes == Mode::Mut && self.is("{") && {
            let body = self.pos..self.pos + self.behind(0);
            let backs: Vec<usize> = body.filter(|i| self.toks[*i].tok == Tok::Kw("return")).collect();
            let all = !backs.is_empty() && backs.iter().all(|i| self.toks[i + 1].tok == Tok::Kw("this") && (matches!(self.toks[i + 2].tok, Tok::Sym(";" | "}")) || self.toks[i + 2].nl));
            if all {
                backs.into_iter().rev().for_each(|i| drop(self.toks.remove(i + 1)));
            }
            all
        };
        let ret = if fluent { None } else { ret };
        self.yields.push(None);
        self.streams.push(matches!(&ret, Some(Type { kind: TypeKind::Named(n, _), .. }) if n == "Channel"));
        let held = self.alias.len();
        let mut body = self.within(Exit::Fun, |p| {
            Ok(if p.eat("=") {
                FnBody::Expr(p.body_expr()?)
            } else if p.is("{") {
                FnBody::Block(p.block()?)
            } else {
                FnBody::None
            })
        })?;
        self.alias.truncate(held);
        self.streams.pop();
        if let (Some(Some(at)), FnBody::Block(b)) = (self.yields.pop(), &mut body) {
            generator(b, ret.as_ref(), at)?;
        }
        let mut ret = ret;
        let span = name.span;
        let ex = |kind| Expr { kind, span };
        if m.locked && m.is_static {
            let key = self.named.last().cloned().unwrap_or_default();
            body = match body {
                FnBody::Expr(e) => FnBody::Expr(ex(locked(&key, e))),
                FnBody::Block(b) => FnBody::Block(Block { span: b.span, stmts: vec![Stmt { span: b.span, kind: SK::Expr(Expr { span: b.span, kind: locked(&key, Expr { span: b.span, kind: EK::Block(b) }) }) }] }),
                b => b,
            };
        }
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
            fluent,
            native: m.native,
            old: m.old,
            params,
            ret,
            throws,
            body,
        })
    }

    /// `equals(Object o)` gets an object of its own class here, so the questions about that have their answers:
    /// `this == o`, `o == null`, `getClass() != o.getClass()`, `o instanceof Dog d`, `(Dog) o`.
    fn same_class(&mut self, o: &str, class: &str) {
        let (from, to) = (self.pos, self.pos + self.behind(0));
        let class = class.rsplit('.').next().unwrap().to_string();
        let id = |t: &Tok, n: &str| matches!(t, Tok::Ident(s) if s == n);
        let mut out: Vec<Token> = vec![];
        let mut other = vec![];
        let body = self.toks[from..to].to_vec();
        let mut i = 0;
        while i < body.len() {
            let t = |k: usize| body.get(i + k).map_or(&Tok::Eof, |t| &t.tok);
            let sym = |k: usize, s: &str| *t(k) == Tok::Sym(match s { "==" => "==", "!=" => "!=", "(" => "(", ")" => ")", "." => ".", "<" => "<", ">" => ">", _ => "" });
            let equal = |k: usize| if sym(k, "==") { Some(true) } else if sym(k, "!=") { Some(false) } else { None };
            let this = |k: usize| *t(k) == Tok::Kw("this");
            let null = |k: usize| *t(k) == Tok::Kw("null");
            // `getClass()`, `this.getClass()` and `o.getClass()`: how long are they?
            let class_of = |k: usize| {
                let k0 = if (this(k) || id(t(k), o)) && sym(k + 1, ".") { k + 2 } else { k };
                (id(t(k0), "getClass") && sym(k0 + 1, "(") && sym(k0 + 2, ")")).then_some(k0 + 3)
            };
            let after_dot = i > 0 && body[i - 1].tok == Tok::Sym(".");
            let (answer, len) = if after_dot {
                (None, 1)
            } else if let (true, Some(e), true) = (this(0), equal(1), id(t(2), o)) {
                // Two objects are the same one, or their fields say the same.
                (Some(!e), 3)
            } else if let (true, Some(e), true) = (id(t(0), o), equal(1), this(2) || null(2)) {
                (Some(!e), 3)
            } else if let (true, Some(e), true) = (null(0), equal(1), id(t(2), o)) {
                (Some(!e), 3)
            } else if let Some((e, end)) = class_of(0).and_then(|k| Some((equal(k)?, class_of(k + 1)?))) {
                (Some(e), end)
            } else if id(t(0), o) && (id(t(1), "instanceof") || *t(1) == Tok::Kw("is")) && id(t(2), &class) {
                let mut k = 3;
                if sym(3, "<") {
                    while !sym(k, ">") && k < 12 {
                        k += 1;
                    }
                    k += 1;
                }
                if let Tok::Ident(n) = t(k) {
                    if !matches!(n.as_str(), "and" | "or") {
                        other.push(n.clone());
                        k += 1;
                    }
                }
                (Some(true), k)
            } else if sym(0, "(") && id(t(1), &class) {
                let mut k = 2;
                if sym(2, "<") {
                    while !sym(k, ">") && k < 12 {
                        k += 1;
                    }
                    k += 1;
                }
                if sym(k, ")") && id(t(k + 1), o) && *t(k + 2) == Tok::Sym(";") {
                    // `Dog d = (Dog) o;` is one more name.
                    let from = out.iter().rposition(|t| matches!(t.tok, Tok::Sym("{" | "}" | ";"))).map_or(0, |p| p + 1);
                    if let [.., Token { tok: Tok::Ident(n), .. }, Token { tok: Tok::Sym("="), .. }] = &out[from..] {
                        other.push(n.clone());
                        out.truncate(from);
                        i += k + 3;
                        continue;
                    }
                }
                if sym(k, ")") && id(t(k + 1), o) { (None, k + 1) } else { (None, 0) }
            } else {
                (None, 0)
            };
            match (answer, len) {
                (Some(b), n) => {
                    out.push(Token { tok: Tok::Kw(if b { "true" } else { "false" }), ..body[i].clone() });
                    i += n;
                }
                (None, n) if n > 1 => i += n,
                _ => {
                    out.push(body[i].clone());
                    i += 1;
                }
            }
        }
        for n in other {
            renamed(&mut out, &n, o);
        }
        self.toks.splice(from..to, out);
    }

    fn param(&mut self) -> Res<Param> {
        if self.word("final") && matches!(self.at(1).tok, Tok::Ident(_)) {
            self.bump();
        }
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
        let mut default = if self.eat("=") { Some(self.value(&Some(ty.clone()))?) } else { None };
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
        let mut init = if self.eat("=") { Some(self.value(&ty)?) } else { None };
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
        if self.eat(":") || self.eat_word("implements") || self.eat_word("extends") {
            out.push(self.ty()?);
            while self.eat(",") {
                out.push(self.ty()?);
            }
        }
        self.permits()?;
        Ok(out)
    }
    /// `sealed interface Shape permits Circle, Square`: the file already says that.
    fn permits(&mut self) -> Res<()> {
        if self.eat_word("permits") {
            self.ty()?;
            while self.eat(",") {
                self.ty()?;
            }
        }
        Ok(())
    }

    fn class(&mut self, data: bool, inner: Option<Span>) -> Res<Class> {
        if !self.word("object") && !self.word("record") {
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
        let mut private_ctor = self.is("private") && (self.is_at(1, "(") || self.is_at(2, "("));
        if private_ctor {
            self.bump();
        }
        if self.word("constructor") && self.is_at(1, "(") {
            self.bump();
        }
        let header = self.is("(");
        let mut ctor = if self.eat("(") { self.list(")", |p| p.field())? } else { vec![] };
        if let Some((n, t)) = &around {
            ctor.insert(0, Field { name: n.clone(), ty: Some(t.clone()), mutable: false, private: false, protected: false, is_override: false, init: None, many: false });
        }
        let mut parent = None;
        let mut ifaces = vec![];
        let mut helpers = vec![];
        // `: Animal(name), Speaker` or `extends Animal implements Speaker`
        while self.is(":") || self.word("extends") || self.word("implements") {
            let up = self.word("extends");
            self.bump();
            loop {
                if self.word("public") {
                    self.bump();
                }
                let t = self.ty()?;
                let given = self.is("(") && !self.nl();
                if given || up {
                    let args = if given {
                        self.bump();
                        self.args()?
                    } else {
                        vec![]
                    };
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
        self.permits()?;
        if self.is("{") && !tparams.is_empty() {
            self.share(&tparams);
        }
        let (mut props, mut methods, mut statics) = (vec![], vec![], vec![]);
        let mut setup: Option<Block> = None;
        let mut fails: Option<Type> = None;
        let mut late = vec![];
        let outer = std::mem::take(&mut self.late);
        self.outers.push(Some((name.clone(), tparams.clone())));
        let written = std::mem::take(&mut self.ctors);
        self.named.push(name.s.clone());
        // The `{` may stand on a line of its own.
        if self.is("{") {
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
                            let init = if p.eat("=") { Some(p.value(&ty.clone().or(first.ty.clone()))?) } else { None };
                            let ty = ty.or_else(|| init.as_ref().filter(|_| first.ty.is_none()).and_then(plain_type)).or(first.ty.clone());
                            if p.types.finals.contains(&first.name.span) {
                                p.types.finals.push(name.span);
                            }
                            props.push(Field { name, ty, init, ..first });
                        }
                    }
                    Member::Type => {}
                }
                methods.append(&mut p.made);
                Ok(())
            })?;
        }
        let ctors = std::mem::replace(&mut self.ctors, written);
        if !ctors.is_empty() {
            let mut c = Class { name: name.clone(), data, tparams: vec![], ctor, props, parent, is_abstract: false, is_final: false, sealed: false, private_ctor, object: false, native: false, ifaces: vec![], helpers: vec![], methods: vec![], late: vec![], statics: vec![] };
            self.use_ctors(ctors, &mut c, header, &mut setup, &mut fails)?;
            methods.append(&mut self.made);
            (ctor, props, parent, private_ctor) = (c.ctor, c.props, c.parent, c.private_ctor);
        }
        self.named.pop();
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
            if given || self.typing {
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
                _ if given || self.typing => None,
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
            // The next one may follow on the same line.
            if self.toks[self.pos - 1].tok != Tok::Sym("}") || !self.is_member() {
                self.end_of_stmt()?;
            }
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
        self.named.push(name.s.clone());
        let written = std::mem::take(&mut self.ctors);
        // `EARTH(5.97); final double mass; Planet(double mass) { this.mass = mass; }`
        let java = shared.is_empty() && self.is("{") && (1..self.behind(0)).any(|n| self.ctor_at(n));
        let (mut fields, mut shared): (Vec<Field>, _) = (vec![], shared);
        let (mut variants, mut methods) = (vec![], vec![]);
        let mut given: Vec<Vec<Arg>> = vec![];
        let mut own: Vec<(Name, Fun)> = vec![];
        self.members(|p| {
            if p.is_type() {
                return p.type_decl();
            }
            if DECL.iter().any(|d| p.is(d)) || p.is_member() {
                let at = p.span();
                match p.member()? {
                    Member::Fun(f) => methods.push(f),
                    Member::Type => {}
                    Member::Field(f) if java => {
                        fields.push(f);
                        // `final double mass, radius;`
                        while p.is(",") && matches!(p.at(1).tok, Tok::Ident(_)) {
                            p.bump();
                            let first = fields.last().unwrap().clone();
                            fields.push(Field { name: p.name("a field name")?, init: None, ..first });
                        }
                    }
                    _ => return Err(Diag::error("syntax", at, "an enum has no fields of its own; each variant holds its own values").help("write them after the variant: `Circle(radius: Float)`")),
                }
                return Ok(());
            }
            loop {
                let name = p.name("a variant name")?;
                if !shared.is_empty() || java {
                    given.push(if p.eat("(") { p.args()? } else { vec![] });
                }
                let fields = if p.eat("(") { p.list(")", |p| p.field())? } else { vec![] };
                if p.is("{") && !p.nl() {
                    p.members(|p| {
                        let at = p.span();
                        match p.member()? {
                            Member::Fun(f) if !f.is_static => own.push((name.clone(), f)),
                            _ => return Err(Diag::error("syntax", at, format!("`{}` can only have functions of its own here", name.s)).help("values belong in the constructor of the enum")),
                        }
                        Ok(())
                    })?;
                }
                variants.push(Variant { name, fields });
                if !p.eat(",") || !matches!(p.tok(), Tok::Ident(_)) {
                    return Ok(());
                }
            }
        })?;
        let ctors = std::mem::replace(&mut self.ctors, written);
        if let Some(c) = ctors.first() {
            if let Some(c) = ctors.get(1) {
                return Err(Diag::error("syntax", self.toks[c.pos].span, "an enum has only one constructor"));
            }
            self.enum_fields(name.span, c, &mut shared, fields, &mut methods)?;
        }
        self.named.pop();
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
        each_its_own(&name, &variants, own, &mut methods)?;
        Ok(Enum { name, tparams, variants, ifaces, methods })
    }
    /// What the constructor of an enum does with its values.
    fn enum_fields(&mut self, class: Span, c: &Ctor, shared: &mut Vec<Field>, fields: Vec<Field>, methods: &mut Vec<Fun>) -> Res<()> {
        let m = self.read_ctor(c)?;
        self.note(class, &m, &fields);
        let mut straight = vec![];
        for p in &m.params {
            let to = m.stmts.iter().filter_map(gets).find(|(f, v)| matches!(&v.kind, EK::Name(n) if *n == p.name.s) && fields.iter().any(|x| x.name.s == *f)).map(|g| g.0.to_string());
            let own = fields.iter().find(|f| Some(&f.name.s) == to.as_ref());
            straight.extend(to.clone());
            let n = to.unwrap_or(format!("{GIVEN}{}", p.name.s));
            if n != p.name.s {
                renamed(&mut self.toks[m.body.clone()], &p.name.s, &n);
            }
            let ty = own.and_then(|f| f.ty.clone()).unwrap_or(p.ty.clone());
            let private = own.is_none_or(|f| f.private);
            shared.push(Field { name: Name { s: n, span: p.name.span }, ty: Some(ty), mutable: false, private, protected: false, is_override: false, init: p.default.clone(), many: false });
        }
        let m = self.read_ctor(c)?;
        for f in fields {
            if straight.contains(&f.name.s) {
                continue;
            }
            let value = m.stmts.iter().filter_map(gets).find(|g| g.0 == f.name.s).map(|g| g.1.clone());
            let Some(value) = value.or(f.init) else {
                return Err(Diag::error("syntax", f.name.span, format!("`{}` gets no value in the constructor", f.name.s)));
            };
            straight.push(f.name.s.clone());
            methods.push(Fun { getter: true, ret: f.ty, private: f.private, ..Fun::new(f.name, FnBody::Expr(value)) });
        }
        match m.stmts.iter().find(|s| !gets(s).is_some_and(|g| straight.iter().any(|f| f == g.0))) {
            Some(s) => Err(Diag::error("syntax", s.span, "the constructor of an enum can only give its fields their values")),
            None => Ok(()),
        }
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
        if !self.is("{") {
            return Ok(Interface { name, sealed: false, tparams, parents, methods });
        }
        self.named.push(String::new());
        self.members(|p| {
            match p.member()? {
                Member::Fun(f) if f.is_static => shared.push(f),
                Member::Fun(f) => methods.push(f),
                Member::Field(Field { name, ty: ty @ Some(_), init: None, mutable: false, .. }) => {
                    methods.push(Fun { getter: true, ret: ty, ..Fun::new(name, FnBody::None) });
                }
                // `int MAX = 5;` belongs to the interface itself.
                Member::Field(Field { name, ty, init: Some(init), private, .. }) if name.s.chars().all(|c| !c.is_lowercase()) => statics.push((Global { changes: false, name, ty, init }, private, false)),
                Member::Field(f) => {
                    return Err(Diag::error("syntax", f.name.span, "an interface cannot hold a value, only ask for one").help(format!("write `val {}: Int`, and the classes provide it", f.name.s)));
                }
                Member::Static(g, private, protected) => statics.push((g, private, protected)),
                Member::Type => {}
                Member::Init(b, _) => return Err(Diag::error("syntax", b.span, "an interface has nothing to set up").help("only classes have `init`")),
            }
            Ok(())
        })?;
        self.named.pop();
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
            // `List<? extends Animal>` takes any list of animals anyway.
            let args = if self.eat("<") {
                self.list(">", |p| {
                    if p.is("?") && (p.word_at(1, "extends") || p.word_at(1, "super")) {
                        (0..2).for_each(|_| drop(p.bump()));
                    }
                    p.ty()
                })?
            } else {
                vec![]
            };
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
        loop {
            let inner = |p: &Self, kind| Type { kind, span: lo.to(p.prev()) };
            if self.is("?") && !asks(self) {
                kind = TypeKind::Nullable(Box::new(inner(self, kind)));
                self.bump();
            } else if self.is("[") && self.is_at(1, "]") && !self.nl() {
                // `int[]`
                kind = TypeKind::Named("List".into(), vec![inner(self, kind)]);
                (0..2).for_each(|_| drop(self.bump()));
            } else {
                break;
            }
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
        let (arm, held) = (std::mem::take(&mut self.arm), self.alias.len());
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
        self.arm = arm;
        self.alias.truncate(held);
        Ok(Block { stmts, span: lo.to(hi) })
    }

    fn pat(&mut self) -> Res<Pat> {
        if self.eat("(") {
            Ok(Pat::Tuple(self.list(")", |p| p.fresh())?))
        } else {
            Ok(Pat::Name(self.fresh()?))
        }
    }
    /// The name of something new, which no longer stands for anything else.
    fn fresh(&mut self) -> Res<Name> {
        let n = self.name("a name")?;
        self.alias.retain(|a| a.0 != n.s);
        Ok(n)
    }

    /// What comes after `=`: `int[] sizes = {1, 2, 3}` is a list.
    fn value(&mut self, ty: &Option<Type>) -> Res<Expr> {
        let mut t = ty.as_ref();
        if let Some(Type { kind: TypeKind::Nullable(x), .. }) = t {
            t = Some(x);
        }
        match t {
            Some(Type { kind: TypeKind::Named(n, a), .. }) if n == "List" && a.len() == 1 && self.is("{") => self.braces(&a[0]),
            _ => self.expr(),
        }
    }
    fn braces(&mut self, of: &Type) -> Res<Expr> {
        let lo = self.expect("{")?;
        let items = self.list("}", |p| match &of.kind {
            TypeKind::Named(n, a) if n == "List" && a.len() == 1 && p.is("{") => p.braces(&a[0]),
            _ => p.expr(),
        })?;
        Ok(Expr { kind: EK::List(items), span: lo.to(self.prev()) })
    }

    fn stmt(&mut self) -> Res<Stmt> {
        let switch = self.word("switch");
        let ahead = std::mem::take(&mut self.ahead);
        let mut s = self.deeper(Self::stmt_in)?;
        let mut own = std::mem::replace(&mut self.ahead, ahead);
        // Without a `default`, other numbers and texts do nothing.
        if let (true, SK::Expr(Expr { kind: EK::When { arms, .. }, .. })) = (switch, &mut s.kind) {
            if !arms.is_empty() && arms.iter().all(|a| a.pats.iter().all(|p| matches!(p.kind, PK::Lit(_) | PK::Range(..)))) {
                let span = s.span;
                let body = Expr { kind: EK::Block(Block { stmts: vec![], span }), span };
                arms.push(Arm { pats: vec![Pattern { kind: PK::Wild, span }], guard: None, body, span });
            }
        }
        if !own.is_empty() {
            own.push(s);
            s = own.remove(0);
            self.more.splice(0..0, own);
        }
        Ok(s)
    }
    /// What comes after `=` in `boolean big() = ...`
    fn body_expr(&mut self) -> Res<Expr> {
        let ahead = std::mem::take(&mut self.ahead);
        let e = self.expr()?;
        let mut stmts = std::mem::replace(&mut self.ahead, ahead);
        if stmts.is_empty() {
            return Ok(e);
        }
        let span = e.span;
        stmts.push(Stmt { span, kind: SK::Expr(e) });
        Ok(Expr { span, kind: EK::Block(Block { stmts, span }) })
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
        if self.word("synchronized") && self.is_at(1, "(") && self.is_at(self.behind(1), "{") {
            // `(this)`, `(Bank.class)` and `(lock)`
            let end = self.pos + self.behind(1);
            let names = self.toks[self.pos..end].iter().filter_map(|t| match &t.tok {
                Tok::Ident(s) if s != "class" => Some(s.clone()),
                _ => None,
            });
            let key = names.skip(1).last().or_else(|| self.named.last().cloned()).unwrap_or_default();
            self.pos = end;
            let b = self.block()?;
            let span = lo.to(self.prev());
            let kind = locked(&key, Expr { span: b.span, kind: EK::Block(b) });
            return Ok(Stmt { span, kind: SK::Expr(Expr { kind, span }) });
        }
        // `int age = 5`, or `final int age = 5` if it never changes.
        let fixed = (self.word("final") || self.word("const")) && self.front_at(1).is_some();
        // `final var age = 5`, and `auto age = 5` as in C++
        if self.word("final") && (self.is_at(1, "var") || self.is_at(1, "val")) {
            self.bump();
            self.toks[self.pos].tok = Tok::Kw("val");
        }
        if self.word("auto") && matches!(self.at(1).tok, Tok::Ident(_)) && self.is_at(2, "=") {
            self.toks[self.pos].tok = Tok::Kw("var");
        }
        if let Some(k) = self.front_at(fixed as usize) {
            let known = fixed || matches!(self.tok(), Tok::Ident(s) if simple(s));
            let known = known || matches!(self.tok(), Tok::Ident(s) if upper(s));
            let listed = known && self.depth == 0 && self.is_at(k + 1, ",");
            if self.is_at(k + 1, "=") || listed || (known || self.is_at(k + 1, ";")) && self.front_value(fixed as usize) {
                if fixed {
                    self.bump();
                }
                let ty = Some(self.front_ty()?);
                let pat = Pat::Name(self.fresh()?);
                let init = if self.eat("=") { self.value(&ty)? } else { Expr { kind: EK::Later, span: self.prev() } };
                let ty = nearer(ty, &init);
                self.others(!fixed, &ty)?;
                let inside = fixed && ty.as_ref().is_some_and(|t| !solid(t));
                if let (true, Pat::Name(n)) = (inside, &pat) {
                    self.types.finals.push(n.span);
                }
                let kind = SK::Let { mutable: !fixed || inside, pat, ty, init };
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
                let init = self.value(&ty)?;
                self.others(mutable, &None)?;
                SK::Let { mutable, pat, ty, init }
            }
            Tok::Kw("while") => {
                self.bump();
                let cond = self.paren_expr("while")?;
                SK::While { label, cond, body: self.round()?, step: None }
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
                if self.steps() {
                    let kind = self.for_steps(label, lo)?;
                    return Ok(Stmt { kind, span: lo.to(self.prev()) });
                }
                // `for (String name : names)`, `for (var x : xs)` and `for (x in xs)`
                self.eat_word("final");
                let mode = self.mode();
                if (self.is("var") || self.is("val") || self.word("auto")) && matches!(self.at(1).tok, Tok::Ident(_) | Tok::Sym("(")) {
                    self.bump();
                }
                let front = self.front_at(0).is_some_and(|k| self.is_at(k + 1, ":") || self.is_at(k + 1, "in"));
                let mut ty = if front { Some(self.front_ty()?) } else { None };
                let pat = self.pat()?;
                if self.is(":") {
                    let said = self.attempt(|p| {
                        p.bump();
                        let t = p.ty()?;
                        p.expect("in")?;
                        Ok(t)
                    });
                    if said.is_none() {
                        self.bump();
                    }
                    ty = ty.or(said);
                } else {
                    self.expect("in")?;
                }
                let iter = self.expr()?;
                self.depth -= 1;
                self.expect(")")?;
                SK::For { label, mode, pat, ty, iter, body: self.round()? }
            }
            Tok::Kw("fun") => SK::Fun(Box::new(self.fun(true)?)),
            Tok::Note(_) if self.is_member() => SK::Fun(Box::new(self.fun(true)?)),
            Tok::Ident(s) if s == "async" && self.is_at(1, "fun") => SK::Fun(Box::new(self.fun(true)?)),
            // The value of a `case`
            Tok::Ident(s) if s == "yield" && !self.streams.last().is_some_and(|s| *s) && self.exits.iter().rev().find(|x| **x != Exit::Loop) == Some(&Exit::Switch) && !self.at(1).nl => {
                let at = self.bump().span;
                let value = self.expr()?;
                self.marks.push(at);
                SK::Expr(mark("$yield", Some(value), at))
            }
            // `assert age > 0 : "too young"`
            Tok::Ident(s) if s == "assert" && !self.at(1).nl && if self.is_at(1, "(") { self.is_at(self.behind(1), ":") } else { !matches!(self.at(1).tok, Tok::Sym(x) if x != "!" && x != "-") } => {
                let at = self.bump().span;
                let mut args = vec![self.expr()?];
                if self.eat(":") {
                    args.push(self.expr()?);
                }
                let args = args.into_iter().map(|expr| Arg { name: None, mode: Mode::Read, span: expr.span, expr }).collect();
                SK::Expr(Expr { span: at.to(self.prev()), kind: EK::Call { callee: Box::new(Expr { kind: EK::Name("assert".into()), span: at }), targs: vec![], args } })
            }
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
                let body = Expr { kind: EK::Block(self.within(Exit::Loop, |p| p.block())?), span: lo.to(self.prev()) };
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
                        let mut value = self.expr()?;
                        // `a = b = 0`: the last one gets it first.
                        let mut all = vec![e];
                        while op.is_none() && self.is("=") && changes(&value) {
                            self.bump();
                            all.push(std::mem::replace(&mut value, self.expr()?));
                        }
                        let e = all.remove(0);
                        if all.is_empty() {
                            maybe_assign(e, op, value)
                        } else {
                            let span = lo.to(self.prev());
                            let mut stmts = vec![];
                            for t in all.into_iter().rev() {
                                let next = t.clone();
                                stmts.push(Stmt { span, kind: maybe_assign(t, None, std::mem::replace(&mut value, next)) });
                            }
                            stmts.push(Stmt { span, kind: maybe_assign(e, None, value) });
                            SK::Expr(Expr { span, kind: EK::Block(Block { stmts, span }) })
                        }
                    }
                    None => SK::Expr(e),
                }
            }
        };
        Ok(Stmt { kind, span: lo.to(self.prev()) })
    }

    /// The body of a loop.
    fn round(&mut self) -> Res<Expr> {
        self.within(Exit::Loop, |p| p.branch())
    }
    /// `for (int i = 0; ...`, and not `for (int i : numbers)`.
    fn steps(&self) -> bool {
        let mut n = 0;
        loop {
            match self.at(n).tok {
                Tok::Sym(";") => return true,
                Tok::Sym(")") | Tok::Eof => return false,
                Tok::Sym("(" | "[" | "{") => n = self.behind(n),
                _ => n += 1,
            }
        }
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
            let pat = Pat::Name(self.fresh()?);
            let own = if self.eat(":") { Some(self.ty()?) } else { ty.clone() };
            let init = if self.eat("=") {
                self.value(&own)?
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
        stmts.push(Stmt { kind: SK::While { label, cond, body: self.round()?, step }, span });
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
        let mut never = false;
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
            self.eat_word("final");
            let var = self.name("a name for the error")?;
            self.alias.retain(|a| a.0 != var.s);
            let ty = if front.is_some() { front } else if self.eat(":") { Some(self.ty()?) } else { None };
            while self.eat("|") {
                also.push(self.ty()?);
            }
            self.expect(")")?;
            let handler = self.block()?;
            also.retain(|t| !interrupted(t));
            let ty = if ty.as_ref().is_some_and(interrupted) {
                match also.pop() {
                    None => {
                        never = true;
                        continue;
                    }
                    t => t,
                }
            } else {
                ty
            };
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
        } else if bare && !never {
            EK::Try(whole(EK::Block(body)))
        } else {
            EK::Block(body)
        })
    }

    /// `if (shape instanceof Square(double side) && side > 1)` is a `when` with one case.
    fn shaped(&mut self, cond: Expr, then: Expr, els: Option<Box<Expr>>) -> EK {
        let shape = |e: &Expr| match &e.kind {
            EK::Is(_, Type { kind: TypeKind::Named(n, _), .. }) => n.strip_prefix("$shape").and_then(|n| n.parse::<usize>().ok()),
            _ => None,
        };
        let mut rest = vec![];
        let mut at = &cond;
        while let EK::Binary(BinOp::And, a, b) = &at.kind {
            rest.push((**b).clone());
            at = a;
        }
        let Some(pat) = shape(at).and_then(|i| self.shapes[i].take()) else { return EK::If { cond: Box::new(cond), then: Box::new(then), els } };
        let EK::Is(subject, _) = at.kind.clone() else { unreachable!() };
        let span = cond.span;
        let guard = rest.into_iter().rev().reduce(|a, b| Expr { span: a.span.to(b.span), kind: EK::Binary(BinOp::And, Box::new(a), Box::new(b)) });
        let other = els.map_or(Expr { kind: EK::Block(Block { stmts: vec![], span }), span }, |e| *e);
        let arms = vec![Arm { pats: vec![pat], guard, body: then, span }, Arm { pats: vec![Pattern { kind: PK::Wild, span }], guard: None, body: other, span }];
        EK::When { mode: Mode::Read, subject: Some(subject), arms }
    }

    fn paren_expr(&mut self, after: &str) -> Res<Expr> {
        if !self.is("(") {
            let d = Diag::error("syntax", self.span(), format!("expected `(` after `{after}`, found {}", describe(self.tok())));
            return Err(d.help(format!("write `{after} (...) {{ ... }}`")));
        }
        self.bump();
        self.depth += 1;
        let arm = std::mem::take(&mut self.arm);
        let e = self.expr()?;
        self.arm = arm;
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
        if self.arrow() {
            return self.arrow_lambda();
        }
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

    /// `x -> x + 1` or `(a, b) -> a + b`, as in Java
    fn arrow(&self) -> bool {
        if self.arm {
            return false;
        }
        match self.tok() {
            Tok::Ident(_) => self.is_at(1, "->"),
            Tok::Sym("(") => self.closed_at(0).is_some_and(|k| self.is_at(k, "->")),
            _ => false,
        }
    }
    fn arrow_lambda(&mut self) -> Res<Expr> {
        let lo = self.span();
        let params = if self.eat("(") {
            self.list(")", |p| {
                p.eat_word("final");
                let front = if p.front_at(0).is_some() { Some(p.front_ty()?) } else { None };
                let pat = Pat::Name(p.fresh()?);
                let ty = if front.is_some() { front } else if p.eat(":") { Some(p.ty()?) } else { None };
                Ok(LambdaParam { pat, ty })
            })?
        } else {
            vec![LambdaParam { pat: Pat::Name(self.fresh()?), ty: None }]
        };
        self.expect("->")?;
        let from = self.marks.len();
        let mut done = HashSet::new();
        let body = if self.is("{") {
            let pos = self.pos;
            let b = self.within(Exit::Arrow, |p| p.block())?;
            let b = Block { stmts: settle(b.stmts, &["$back"], &mut done), span: b.span };
            if self.marks[from..].iter().any(|m| !done.contains(&m.lo)) {
                // With a `return` in a loop it is like a function of its own.
                self.marks.truncate(from);
                self.pos = pos;
                let body = self.within(Exit::Fun, |p| p.block())?;
                return Ok(Expr { span: lo.to(self.prev()), kind: EK::Lambda(Lambda { whole: true, open: true, params: Some(params), body }) });
            }
            b
        } else {
            let s = self.within(Exit::Arrow, |p| p.stmt())?;
            let span = s.span;
            let mut stmts = vec![s];
            stmts.append(&mut self.more);
            Block { span, stmts }
        };
        self.settled(from, &done, "lambda", "make it a function of its own, and hand that over")?;
        Ok(Expr { span: lo.to(self.prev()), kind: EK::Lambda(Lambda { whole: false, open: false, params: Some(params), body }) })
    }

    /// `(int) 2.5` or `(Dog) pet`, and not just something in parentheses
    fn cast_ahead(&self) -> bool {
        if !self.is("(") {
            return false;
        }
        let Some(k) = self.past_type(1).filter(|k| self.is_at(*k, ")")) else { return false };
        let next = self.at(k + 1);
        if next.nl && self.depth == 0 {
            return false;
        }
        let Tok::Ident(n) = &self.at(1).tok else { return false };
        let easy = simple(n);
        match &next.tok {
            Tok::Ident(w) => (easy || upper(n)) && !BETWEEN.contains(&w.as_str()) && !self.infix.contains(w),
            Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Char(_) | Tok::Kw("this") => easy || upper(n),
            Tok::Sym("(" | "-" | "~") => easy,
            _ => false,
        }
    }

    /// `new Dog("Rex")`, `new int[5]`, `new Shape() { ... }`
    fn creation(&mut self) -> Res<Expr> {
        let lo = self.bump().span;
        let at = self.span();
        let mut n = self.name("a class")?;
        let mut callee = Expr { kind: EK::Name(n.s.clone()), span: at };
        while self.is(".") && matches!(&self.at(1).tok, Tok::Ident(s) if upper(s)) {
            self.bump();
            let name = self.name("a class")?;
            n.s = format!("{}.{}", n.s, name.s);
            callee = Expr { span: at.to(name.span), kind: EK::Field { obj: Box::new(callee), name, safe: false } };
        }
        let mut targs = vec![];
        if self.is("<") && self.is_at(1, ">") {
            (0..2).for_each(|_| drop(self.bump()));
        } else if self.eat("<") {
            targs = self.list(">", |p| p.ty())?;
        }
        let maybe = self.is("?") && self.is_at(1, "[");
        if maybe {
            self.bump();
        }
        if self.is("[") {
            if let Some((_, own)) = SIMPLE.iter().find(|s| s.0 == n.s) {
                n.s = own.to_string();
            }
            let mut of = Type { kind: TypeKind::Named(n.s.clone(), targs), span: at };
            if maybe {
                of = Type { kind: TypeKind::Nullable(Box::new(of)), span: at };
            }
            return self.array(of, lo);
        }
        self.expect("(")?;
        let args = self.args()?;
        if self.is("{") && !self.nl() {
            let is = |k: &'static str| self.toks.windows(2).any(|w| w[0].tok == Tok::Kw(k) && w[1].tok == Tok::Ident(n.s.clone()));
            let t = Type { kind: TypeKind::Named(n.s.clone(), targs), span: at };
            let parent = !args.is_empty() || is("class") && !is("interface");
            return if parent { self.nameless_rest(at, Some((t, args)), vec![]) } else { self.nameless_rest(at, None, vec![t]) };
        }
        Ok(Expr { span: lo.to(self.prev()), kind: EK::Call { callee: Box::new(callee), targs, args } })
    }
    /// The rest of `new int[3][4]` or `new int[]{1, 2}`.
    fn array(&mut self, of: Type, lo: Span) -> Res<Expr> {
        let mut sizes = vec![];
        while self.is("[") && !self.nl() {
            self.bump();
            self.depth += 1;
            sizes.push(if self.is("]") { None } else { Some(self.expr()?) });
            self.depth -= 1;
            self.expect("]")?;
        }
        let list = |t: Type| Type { span: t.span, kind: TypeKind::Named("List".into(), vec![t]) };
        if sizes[0].is_none() {
            let of = sizes[1..].iter().fold(of, |t, _| list(t));
            if !self.is("{") {
                return self.fail("`{` and the values");
            }
            let e = self.braces(&of)?;
            let span = lo.to(self.prev());
            return Ok(if matches!(&e.kind, EK::List(es) if es.is_empty()) { empty(of, span) } else { Expr { span, kind: EK::As(Box::new(e), list(of), false) } });
        }
        let span = lo.to(self.prev());
        let open = sizes.iter().filter(|s| s.is_none()).count();
        let mut whole = maybe_null(&of).then(|| sizes.iter().fold(of.clone(), |t, _| list(t)));
        let mut fill = if open > 0 {
            empty((1..open).fold(of, |t, _| list(t)), span)
        } else if let Some(e) = zero(&of, span) {
            e
        } else if matches!(&of.kind, TypeKind::Named(n, _) if n == "Char") {
            Expr { kind: EK::Char('\0'), span }
        } else {
            // Full of `null`, which is fine where the type says so: `Dog?[] room = new Dog[5];`
            self.types.nulls.push(span);
            let maybe = Type { kind: TypeKind::Nullable(Box::new(of.clone())), span: of.span };
            whole = Some(sizes.iter().fold(maybe, |t, _| list(t)));
            Expr { kind: EK::Null, span }
        };
        for size in sizes.into_iter().flatten().rev() {
            let arg = |expr: Expr| Arg { name: None, mode: Mode::Read, span, expr };
            let body = Block { span, stmts: vec![Stmt { span, kind: SK::Expr(fill) }] };
            let fills = Expr { span, kind: EK::Lambda(Lambda { whole: false, open: false, params: None, body }) };
            fill = Expr { span, kind: EK::Call { callee: Box::new(Expr { kind: EK::Name("List".into()), span }), targs: vec![], args: vec![arg(size), arg(fills)] } };
        }
        Ok(match whole {
            Some(t) => Expr { span, kind: EK::As(Box::new(fill), t, false) },
            None => fill,
        })
    }

    /// `switch (day) { case 1 -> ...; default -> ... }`, or the older form with `case 1:` and `break`
    fn switch(&mut self) -> Res<EK> {
        self.bump();
        self.expect("(")?;
        let mode = self.mode();
        self.depth += 1;
        let arm = std::mem::take(&mut self.arm);
        let subject = Some(Box::new(self.expr()?));
        self.arm = arm;
        self.depth -= 1;
        self.expect(")")?;
        let from = self.marks.len();
        let held = self.alias.len();
        self.expect("{")?;
        let depth = std::mem::replace(&mut self.depth, 0);
        let mut cases: Vec<Case> = vec![];
        let mut old = None;
        while !self.eat("}") {
            if self.eat(";") {
                continue;
            }
            let lo = self.span();
            let mut pats = vec![];
            let mut guard = None;
            let other = |p: &Self, n: usize| (p.word_at(n, "default") || p.is_at(n, "else")) && (p.is_at(n + 1, "->") || p.is_at(n + 1, ":"));
            if other(self, 0) {
                self.bump();
                pats.push(Pattern { kind: PK::Wild, span: lo });
            } else if self.eat_word("case") {
                loop {
                    if other(self, 0) {
                        self.bump();
                        pats.push(Pattern { kind: PK::Wild, span: lo });
                    } else {
                        pats.push(self.pattern()?);
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                if self.eat("when") || self.eat("if") {
                    let arm = std::mem::replace(&mut self.arm, true);
                    guard = Some(self.expr()?);
                    self.arm = arm;
                }
            } else {
                return self.fail("`case` or `default`");
            }
            let span = lo.to(self.prev());
            let colon = self.is(":");
            if !colon && !self.is("->") {
                return self.fail("`->` or `:`");
            }
            if *old.get_or_insert(colon) != colon {
                return Err(Diag::error("syntax", self.span(), "a `switch` is written with `->` or with `:`, not with both"));
            }
            self.bump();
            let mut stmts = vec![];
            if colon {
                while !self.is("}") && !self.word("case") && !other(self, 0) {
                    if self.eat(";") {
                        continue;
                    }
                    if *self.tok() == Tok::Eof {
                        return self.fail("`}`");
                    }
                    stmts.push(self.within(Exit::Switch, |p| p.stmt())?);
                    stmts.append(&mut self.more);
                    self.end_of_stmt()?;
                }
            } else {
                let e = self.within(Exit::Switch, |p| p.branch())?;
                stmts.push(Stmt { span: e.span, kind: SK::Expr(e) });
                self.eat(",");
                self.end_of_stmt()?;
            }
            cases.push(Case { pats, guard, stmts, span });
        }
        self.depth = depth;
        self.alias.truncate(held);
        let kinds = ["$leave", "$yield"];
        let mut done = HashSet::new();
        let mut arms: Vec<Arm> = vec![];
        let mut before: Vec<Pattern> = vec![];
        for i in 0..cases.len() {
            let c = &cases[i];
            // `case 1: case 2: ...`
            if old == Some(true) && c.stmts.is_empty() && c.guard.is_none() && i + 1 < cases.len() && cases[i + 1].guard.is_none() {
                before.extend(c.pats.iter().cloned());
                continue;
            }
            let mut stmts = c.stmts.clone();
            if old == Some(true) {
                // Without a `break` it goes on with the next one.
                for next in &cases[i + 1..] {
                    fn ends(s: &Stmt) -> bool {
                        matches!(&s.kind, SK::Expr(Expr { kind: EK::Block(b), .. }) if b.stmts.last().is_some_and(ends)) || matches!(&s.kind, SK::Expr(e) if is_mark(e, &["$leave", "$yield", "$back"]) || matches!(e.kind, EK::Return(_) | EK::Throw(_) | EK::Continue(_) | EK::Break(_)))
                    }
                    if stmts.last().is_some_and(ends) {
                        break;
                    }
                    stmts.extend(next.stmts.iter().cloned());
                }
            }
            let mut stmts = settle(stmts, &kinds, &mut done);
            let body = match (&mut stmts[..], old) {
                ([Stmt { kind: SK::Expr(_), .. }], Some(false)) => {
                    let Some(Stmt { kind: SK::Expr(e), .. }) = stmts.pop() else { unreachable!() };
                    e
                }
                _ => Expr { span: c.span, kind: EK::Block(Block { stmts, span: c.span }) },
            };
            let mut pats = std::mem::take(&mut before);
            pats.extend(c.pats.iter().cloned());
            let (null, rest): (Vec<_>, Vec<_>) = pats.into_iter().partition(|p| matches!(p.kind, PK::Null));
            let pats = match rest.iter().position(|p| matches!(p.kind, PK::Wild)) {
                Some(i) => vec![rest[i].clone()],
                None => null.into_iter().chain(rest).collect(),
            };
            arms.push(Arm { pats, guard: c.guard.clone(), body, span: c.span });
        }
        self.settled(from, &done, "`switch`", "make it a function of its own that uses `return`")?;
        // `default` takes what the others leave, wherever it stands.
        arms.sort_by_key(|a| a.guard.is_none() && matches!(a.pats[..], [Pattern { kind: PK::Wild, .. }]));
        Ok(EK::When { mode, subject, arms })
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
            let mut t = self.ty()?;
            // `shape instanceof Square(double side)`
            if self.is("(") && !self.nl() && !not {
                let TypeKind::Named(n, _) = &t.kind else { return self.fail("a name") };
                let path = n.split('.').map(|s| Name { s: s.into(), span: t.span }).collect();
                self.bump();
                let parts = self.list(")", |p| p.pattern())?;
                let pat = Pattern { kind: PK::Name(path, Some(parts)), span: t.span.to(self.prev()) };
                t.kind = TypeKind::Named(format!("$shape{}", self.shapes.len()), vec![]);
                self.shapes.push(Some(pat));
            }
            let span = l.span.to(t.span);
            // `pet instanceof Dog d`
            let mut kept = false;
            let called = matches!(self.tok(), Tok::Ident(n) if !self.nl() && !BETWEEN.contains(&n.as_str()) && !self.infix.contains(n) && n != "when");
            if called && !not {
                let n = self.fresh()?;
                let first = self.asked == Some(l.span.lo) && matches!(self.tok(), Tok::Sym(")" | "&&"));
                if matches!(l.kind, EK::Name(_)) {
                    self.alias.push((n.s, l.clone()));
                } else if first {
                    // `if (pets.get(0) instanceof Dog d)` is a `when` with one case.
                    let pat = Pattern { kind: PK::Typed(t.clone(), n), span };
                    t.kind = TypeKind::Named(format!("$shape{}", self.shapes.len()), vec![]);
                    self.shapes.push(Some(pat));
                } else {
                    // Anywhere else it is kept in a variable of its own.
                    let ex = |kind| Expr { kind, span };
                    let own = Name { s: format!("$is{}", l.span.lo), span: n.span };
                    let me = || ex(EK::Name(own.s.clone()));
                    let maybe = Type { kind: TypeKind::Nullable(Box::new(t.clone())), span: t.span };
                    self.ahead.push(Stmt { span, kind: SK::Let { mutable: true, pat: Pat::Name(own.clone()), ty: Some(maybe), init: ex(EK::Null) } });
                    let from = copy_of(l);
                    let set = SK::Assign { target: me(), op: None, value: ex(EK::As(Box::new(from), t.clone(), true)) };
                    let there = ex(EK::Binary(BinOp::Ne, Box::new(me()), Box::new(ex(EK::Null))));
                    self.alias.push((n.s, me()));
                    let stmts = vec![Stmt { span, kind: set }, Stmt { span, kind: SK::Expr(there) }];
                    l = ex(EK::Block(Block { stmts, span }));
                    kept = true;
                }
            }
            if !kept {
                l = Expr { span, kind: EK::Is(Box::new(l), t.clone()) };
            }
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
            let span = l.span.to(r.span);
            // `(line = in.readLine()) != null`: first the new value, then the question about `line`.
            l = match l.kind {
                EK::Block(Block { mut stmts, .. }) if gives_value(&stmts) => {
                    let Some(Stmt { kind: SK::Expr(me), .. }) = stmts.pop() else { unreachable!() };
                    stmts.push(Stmt { span, kind: SK::Expr(Expr { span, kind: EK::Binary(op, Box::new(me), Box::new(r)) }) });
                    Expr { span, kind: EK::Block(Block { stmts, span }) }
                }
                kind => Expr { span, kind: EK::Binary(op, Box::new(Expr { kind, span: l.span }), Box::new(r)) },
            };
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
            // `(line = in.readLine())`
            Tok::Sym("(") if matches!(self.at(1).tok, Tok::Ident(_)) && self.is_at(2, "=") => {
                self.bump();
                let target = self.postfix()?;
                self.bump();
                let value = self.expr()?;
                self.expect(")")?;
                let span = lo.to(self.prev());
                let stmts = vec![Stmt { span, kind: SK::Assign { target: target.clone(), op: None, value } }, Stmt { span, kind: SK::Expr(target) }];
                return Ok(Expr { span, kind: EK::Block(Block { stmts, span }) });
            }
            _ if self.cast_ahead() => {
                self.bump();
                let small = [("byte", 128), ("short", 32768)].into_iter().find(|s| self.word(s.0) && self.is_at(1, ")"));
                let t = self.ty()?;
                self.expect(")")?;
                let e = self.unary()?;
                let span = lo.to(e.span);
                let whole = Expr { span, kind: EK::As(Box::new(e), t, false) };
                // `(byte) 200` is -56: only the last 8 bits stay.
                let Some((_, half)) = small else { return Ok(whole) };
                let two = |op, a, n| Expr { span, kind: EK::Binary(op, Box::new(a), Box::new(Expr { span, kind: EK::Int(n) })) };
                return Ok(two(BinOp::Sub, two(BinOp::BitXor, two(BinOp::BitAnd, whole, 2 * half - 1), half), half));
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
            (UnOp::Neg, EK::Int(n)) => Expr { kind: EK::Int(n.wrapping_neg()), span },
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
                    _ => self.after_dot()?,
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
                } else if self.is(",") {
                    // `grid[2, 3]`
                    let mut all = vec![i];
                    while self.eat(",") {
                        all.push(self.expr()?);
                    }
                    let args = all.into_iter().map(|expr| Arg { name: None, mode: Mode::Read, span: expr.span, expr }).collect();
                    Expr { span: at.to(self.prev()), kind: EK::Call { callee: Box::new(Expr { kind: EK::Name("$many".into()), span: at }), targs: vec![], args } }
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
        let body = self.within(Exit::Fun, |p| p.block_rest(lo))?;
        self.depth = depth;
        let span = body.span;
        Ok(Expr { kind: EK::Lambda(Lambda { whole: false, open: false, params, body }), span })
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
            Tok::Ident(s) if s == "switch" && self.is_at(1, "(") && self.block_after(1) => self.switch()?,
            Tok::Ident(s) if s == "new" && matches!(self.at(1).tok, Tok::Ident(_)) && !self.at(1).nl => return self.creation(),
            // `System.out.println(...)`
            Tok::Ident(s) if s == "System" && self.is_at(1, ".") && self.word_at(2, "out") && self.is_at(3, ".") && (self.word_at(4, "println") || self.word_at(4, "print") || self.word_at(4, "printf")) => {
                (0..4).for_each(|_| drop(self.bump()));
                EK::Name(format!("$std_{}", self.name("a function name")?.s))
            }
            Tok::Ident(s) if s == "match" && self.is_at(1, "(") && self.block_after(1) => {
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
                match self.alias.iter().rev().find(|a| a.0 == s) {
                    Some((_, e)) => e.kind.clone(),
                    None => EK::Name(s),
                }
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
                    match self.jump_label()? {
                        None if self.exit() == Some(Exit::Switch) => {
                            self.marks.push(lo);
                            mark("$leave", None, lo).kind
                        }
                        l => EK::Break(l),
                    }
                }
                "continue" => {
                    self.bump();
                    EK::Continue(self.jump_label()?)
                }
                "return" => {
                    self.bump();
                    let bare = self.toks[self.pos].nl || [")", "]", "}", ",", ";"].iter().any(|s| self.is(s));
                    let value = if bare { None } else { Some(self.expr()?) };
                    // In `x -> { return x + 1; }` it only ends the lambda.
                    if self.exits.iter().rev().find(|x| matches!(x, Exit::Arrow | Exit::Fun)) == Some(&Exit::Arrow) {
                        self.marks.push(lo);
                        return Ok(mark("$back", value, lo));
                    }
                    EK::Return(value.map(Box::new))
                }
                "throw" => {
                    self.bump();
                    EK::Throw(Box::new(self.expr()?))
                }
                "if" => {
                    self.bump();
                    self.asked = self.is("(").then(|| self.at(1).span.lo);
                    let cond = Box::new(self.paren_expr("if")?);
                    let then = Box::new(self.branch()?);
                    if self.is(";") && self.is_at(1, "else") {
                        self.bump();
                    }
                    let els = if self.eat("else") { Some(Box::new(self.branch()?)) } else { None };
                    self.shaped(*cond, *then, els)
                }
                "when" => self.when()?,
                "try" => {
                    self.bump();
                    if self.is("{") || (self.is("(") && (self.is_at(1, "val") || self.is_at(1, "var") || self.front_at(1).is_some_and(|k| self.is_at(k + 1, "=")))) {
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
                    let mut sub = Parser { depth: 1, kept: self.kept.clone(), alias: self.alias.clone(), ..parser(toks, self.infix.clone()) };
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
                        let e = p.case_expr()?;
                        Pattern { span: e.span, kind: PK::Cond(Box::new(e)) }
                    });
                    if !p.eat(",") {
                        break;
                    }
                }
            }
            let guard = if p.eat("if") { Some(p.case_expr()?) } else { None };
            let span = lo.to(p.prev());
            p.expect("->")?;
            arms.push(Arm { pats, guard, body: p.branch()?, span });
            // Arms may also be separated by commas.
            p.eat(",");
            Ok(())
        })?;
        Ok(EK::When { mode, subject, arms })
    }

    /// A condition that ends at the `->`.
    fn case_expr(&mut self) -> Res<Expr> {
        let arm = std::mem::replace(&mut self.arm, true);
        let e = self.expr();
        self.arm = arm;
        e
    }

    fn pattern(&mut self) -> Res<Pattern> {
        // `Circle(var radius)`
        if (self.is("var") || self.is("val")) && matches!(self.at(1).tok, Tok::Ident(_)) {
            self.bump();
        }
        let lo = self.span();
        let kind = match self.tok().clone() {
            Tok::Ident(s) if s == "_" => {
                self.bump();
                PK::Wild
            }
            Tok::Ident(_) if self.past_type(0).is_some_and(|k| matches!(self.at(k).tok, Tok::Ident(_))) && !self.word_at(1, "when") => {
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
