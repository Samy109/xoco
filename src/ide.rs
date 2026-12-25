//! What an editor asks about a program: what a name means, where it is used,
//! and what could be written at the cursor.
use crate::ast::{self, Mode, TypeKind};
use crate::calls::{PROPS, TEMPLATES, template};
use crate::check::{Cx, Decl, HOLE, Sym, base};
use crate::diag::{SourceFile, Span};
use crate::driver::Front;
use crate::hir::*;
use crate::lexer::{self, StrPart, Tok, Token};
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------- outline

/// One declaration, with what is inside it.
#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub kind: &'static str,
    /// What follows the name: `(x: Int): String`.
    pub detail: String,
    pub at: Span,
    pub private: bool,
    pub kids: Vec<Node>,
}

#[derive(Clone, Debug, Default)]
pub struct Outline {
    pub items: Vec<Node>,
    pub imports: Vec<(String, Span)>,
    /// Statements outside of any function.
    pub script: bool,
}

pub fn type_text(t: &ast::Type) -> String {
    let list = |ts: &[ast::Type]| ts.iter().map(type_text).collect::<Vec<_>>().join(", ");
    match &t.kind {
        TypeKind::Named(n, ts) if ts.is_empty() => n.clone(),
        TypeKind::Named(n, ts) => format!("{n}<{}>", list(ts)),
        TypeKind::Nullable(t) => format!("{}?", type_text(t)),
        TypeKind::Tuple(ts) => format!("({})", list(ts)),
        TypeKind::Fn(ps, r) => format!("({}) -> {}", list(ps), type_text(r)),
    }
}

fn word(m: Mode) -> &'static str {
    match m {
        Mode::Read => "",
        Mode::Mut => "mutate ",
        Mode::Own => "own ",
    }
}

pub fn outline(m: &ast::Module) -> Outline {
    let fun = |f: &ast::Fun, inside: bool| -> Option<Node> {
        if f.name.s.starts_with('$') {
            return None;
        }
        let ps: Vec<String> = f.params.iter().map(|p| format!("{}{}: {}{}", word(p.mode), p.name.s, type_text(&p.ty), if p.many { "..." } else { "" })).collect();
        let ret = f.ret.as_ref().map_or(String::new(), |t| format!(": {}", type_text(t)));
        let recv = f.recv.as_ref().map_or(String::new(), |t| format!("{}.", type_text(t)));
        Some(Node {
            name: format!("{recv}{}", f.name.s),
            kind: if f.getter { "property" } else if inside { "method" } else { "function" },
            detail: if f.getter { ret } else { format!("({}){ret}", ps.join(", ")) },
            at: f.name.span,
            private: f.private,
            kids: vec![],
        })
    };
    let field = |f: &ast::Field| Node {
        name: f.name.s.clone(),
        kind: "field",
        detail: f.ty.as_ref().map_or(String::new(), |t| format!(": {}", type_text(t))),
        at: f.name.span,
        private: f.private,
        kids: vec![],
    };
    let short = |n: &ast::Name| n.s.rsplit('.').next().unwrap().to_string();
    let hidden = |n: &str| m.hidden.iter().any(|h| h == n);
    let node = |n: &ast::Name, kind, kids: Vec<Node>| Node { name: short(n), kind, detail: String::new(), at: n.span, private: hidden(&n.s), kids };
    // With the whole name, to put classes inside classes afterwards.
    let mut all: Vec<(String, Node)> = vec![];
    for c in &m.classes {
        if c.name.s.starts_with('$') {
            continue;
        }
        let mut kids: Vec<Node> = c.ctor.iter().chain(&c.props).filter(|f| !f.name.s.contains('$')).map(field).collect();
        kids.extend(c.statics.iter().map(|(g, private, _)| Node { private: *private, ..global(g) }));
        kids.extend(c.methods.iter().filter_map(|f| fun(f, true)));
        let mut n = node(&c.name, if c.object { "object" } else { "class" }, kids);
        if !c.object {
            n.detail = format!("({})", c.ctor.iter().map(|f| format!("{}: {}", crate::parser::plain(&f.name.s), f.ty.as_ref().map_or("_".into(), type_text))).collect::<Vec<_>>().join(", "));
        }
        all.push((c.name.s.clone(), n));
    }
    for e in &m.enums {
        let mut kids: Vec<Node> = e
            .variants
            .iter()
            .map(|v| {
                let fs: Vec<String> = v.fields.iter().map(|f| format!("{}: {}", f.name.s, f.ty.as_ref().map_or("_".into(), type_text))).collect();
                Node { name: v.name.s.clone(), kind: "case", detail: if fs.is_empty() { String::new() } else { format!("({})", fs.join(", ")) }, at: v.name.span, private: false, kids: vec![] }
            })
            .collect();
        kids.extend(e.methods.iter().filter_map(|f| fun(f, true)));
        all.push((e.name.s.clone(), node(&e.name, "enum", kids)));
    }
    for i in &m.interfaces {
        all.push((i.name.s.clone(), node(&i.name, "interface", i.methods.iter().filter_map(|f| fun(f, true)).collect())));
    }
    for (n, t) in &m.aliases {
        all.push((n.s.clone(), Node { detail: format!(" = {}", type_text(t)), ..node(n, "type", vec![]) }));
    }
    // The innermost first, so that everything is complete when it moves in.
    all.sort_by_key(|(n, _)| std::cmp::Reverse(n.matches('.').count()));
    let mut items: Vec<Node> = vec![];
    while !all.is_empty() {
        let (name, n) = all.remove(0);
        let outer = name.rsplit_once('.').and_then(|(o, _)| all.iter_mut().find(|x| x.0 == o));
        match outer {
            Some((_, o)) => o.kids.push(n),
            None => items.push(n),
        }
    }
    fn global(g: &ast::Global) -> Node {
        Node { name: g.name.s.clone(), kind: "constant", detail: g.ty.as_ref().map_or(String::new(), |t| format!(": {}", type_text(t))), at: g.name.span, private: false, kids: vec![] }
    }
    items.extend(m.globals.iter().map(|g| Node { private: hidden(&g.name.s), ..global(g) }));
    let script = m.funs.iter().any(|f| f.name.s == "main" && f.name.span.hi - f.name.span.lo != 4);
    items.extend(m.funs.iter().filter(|f| !(script && f.name.s == "main")).filter_map(|f| Some(Node { private: f.private || hidden(&f.name.s), ..fun(f, false)? })));
    fn sort(v: &mut [Node]) {
        v.sort_by_key(|n| n.at.lo);
        v.iter_mut().for_each(|n| sort(&mut n.kids));
    }
    sort(&mut items);
    let imports = m.imports.iter().map(|p| (p.iter().map(|n| n.s.as_str()).collect::<Vec<_>>().join("."), p[0].span.to(p[p.len() - 1].span))).collect();
    Outline { items, imports, script }
}

/// From the first word of a declaration to its last character.
pub fn extent(text: &str, toks: &[Token], name: Span) -> (usize, usize) {
    let Some(i) = toks.iter().position(|t| t.span.lo == name.lo) else { return (name.lo as usize, name.hi as usize) };
    let first = (0..=i).rev().find(|j| *j == 0 || toks[*j].nl || matches!(toks[*j - 1].tok, Tok::Sym("{" | "}" | ";"))).unwrap_or(i);
    let (mut deep, mut end) = (0i32, toks[i].span.hi);
    let mut k = i + 1;
    let continues = |t: &Tok| matches!(t, Tok::Sym("=" | ":" | "," | "->" | "+" | "-" | "*" | "/" | "&&" | "||" | "?:" | "." | "?." | "==" | "!=" | "<=" | ">=" | "(") | Tok::Kw("else" | "throws"));
    while k < toks.len() {
        let t = &toks[k];
        if t.tok == Tok::Eof || (deep == 0 && (matches!(t.tok, Tok::Sym(")" | "}" | "," | ";")) || (t.nl && !continues(&t.tok) && !continues(&toks[k - 1].tok)))) {
            break;
        }
        match t.tok {
            Tok::Sym("(" | "[" | "{") => deep += 1,
            Tok::Sym(")" | "]" | "}") => deep -= 1,
            _ => {}
        }
        end = t.span.hi;
        // A block body ends the declaration, except in front of `get()` and `set()`.
        if deep == 0 && t.tok == Tok::Sym("}") && !matches!(toks.get(k + 1).map(|t| &t.tok), Some(Tok::Kw("else" | "catch"))) {
            break;
        }
        k += 1;
    }
    let _ = text;
    (toks[first].span.lo as usize, end as usize)
}

/// The `//` lines right above a declaration.
pub fn doc_above(text: &str, at: usize) -> String {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let mut out = vec![];
    for l in text[..start].lines().rev() {
        let l = l.trim();
        if let Some(c) = l.strip_prefix("//") {
            out.push(c.trim_start_matches('/').trim());
        } else if let (true, true) = (l.ends_with("*/"), l.starts_with("/*")) {
            out.push(l.trim_start_matches(['/', '*']).trim_end_matches(['/', '*']).trim());
        } else {
            break;
        }
    }
    out.reverse();
    out.join("\n")
}

/// Tokens in order, also those inside `"${...}"`.
pub fn flat<'a>(toks: &'a [Token], out: &mut Vec<&'a Token>) {
    for t in toks {
        out.push(t);
        if let Tok::Str(ps) = &t.tok {
            for p in ps {
                if let StrPart::Code(ts) = p {
                    flat(ts, out);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- what a name means

/// A type written into the source as a hint.
pub struct Hint {
    pub at: u32,
    pub text: String,
    pub kind: &'static str,
}

impl Front {
    pub fn p(&self) -> &Program {
        &self.cx.p
    }
    pub fn file(&self, i: u16) -> &SourceFile {
        &self.files[i as usize]
    }
    fn same(&self, mut l: LocalId) -> LocalId {
        while let Some(o) = self.cx.marks.as_ref().and_then(|m| m.same.get(&l)) {
            l = *o;
        }
        l
    }
    pub fn name(&self, s: &Sym) -> String {
        let p = self.p();
        match s {
            Sym::Local(l) => p.locals[*l].name.clone(),
            Sym::Fn(f) => base(p.fns[*f].name.strip_prefix("$set_").unwrap_or(&p.fns[*f].name)).into(),
            Sym::Field(a, v, i) => p.adts[*a].variants[*v].fields[*i].name.clone(),
            Sym::Variant(a, v) => p.adts[*a].variants[*v].name.clone(),
            Sym::Adt(a) => p.adts[*a].name.clone(),
            Sym::Iface(i) => p.ifaces[*i].name.clone(),
            Sym::Global(g) => self.cx.globals[*g].name.s.clone(),
            Sym::Alias(a) => self.cx.aliases[*a].0.s.clone(),
            Sym::Module(f) => self.file(*f).name.rsplit('/').next().unwrap().trim_end_matches(".xoco").into(),
            Sym::Param(f, i) => p.fns[*f].params.get(*i).map_or(String::new(), |x| x.name.clone()),
            Sym::TParam(n) | Sym::Basic(n) | Sym::Op(n) => n.clone(),
        }
    }
    /// Where the name is declared. Two uses mean the same thing when this is the same.
    pub fn def(&self, s: &Sym) -> Option<Span> {
        let p = self.p();
        let at = match s {
            Sym::Local(l) => {
                let l = &p.locals[self.same(*l)];
                if l.kind == LocalKind::This {
                    return None;
                }
                l.span
            }
            Sym::Fn(f) => p.fns[*f].span,
            Sym::Field(a, v, i) => p.adts[*a].variants[*v].fields[*i].span,
            Sym::Variant(a, v) => self.variant_at(*a, *v)?,
            Sym::Adt(a) => p.adts[*a].span,
            Sym::Iface(i) => p.ifaces[*i].span,
            Sym::Global(g) => self.cx.globals[*g].name.span,
            Sym::Alias(a) => self.cx.aliases[*a].0.span,
            Sym::Module(f) => return Some(Span { file: *f, lo: 0, hi: 0 }),
            Sym::Param(f, i) => p.fns[*f].params.get(*i)?.span,
            Sym::TParam(_) | Sym::Basic(_) | Sym::Op(_) => return None,
        };
        // File 0 holds what is built in.
        (at.file != 0).then_some(at)
    }
    fn variant_at(&self, a: AdtId, v: usize) -> Option<Span> {
        let (d, n) = (&self.p().adts[a], &self.p().adts[a].variants[v].name);
        if !d.is_enum {
            return Some(d.span);
        }
        fn find(ns: &[Node], at: Span) -> Option<&Node> {
            ns.iter().find_map(|n| if n.at == at { Some(n) } else { find(&n.kids, at) })
        }
        let o = &self.modules.iter().find(|m| m.0 == d.span.file)?.1;
        find(&o.items, d.span)?.kids.iter().find(|k| k.kind == "case" && k.name == *n).map(|k| k.at)
    }

    pub fn show(&self, t: &Ty) -> String {
        self.cx.show(t)
    }
    pub fn signature(&self, f: FnId) -> String {
        let p = self.p();
        let d = &p.fns[f];
        let bounds = |t: &usize| {
            let t = &p.tparams[*t];
            let mut b: Vec<String> = t.ifaces.iter().map(|i| p.show(&Ty::Iface(i.0, i.1.clone()))).collect();
            b.extend(t.comparable.then(|| "Comparable".into()));
            b.extend(t.hashable.then(|| "Hashable".into()));
            if b.is_empty() { t.name.clone() } else { format!("{}: {}", t.name, b.join(" + ")) }
        };
        let outer = match d.owner {
            Owner::Adt(a) => p.adts[a].tparams.len(),
            Owner::Iface(i) => p.ifaces[i].tparams.len(),
            _ => 0,
        };
        let own: Vec<String> = if d.runtime.is_some() { vec![] } else { d.tparams.iter().skip(outer).map(bounds).collect() };
        let ps: Vec<String> = d.params.iter().map(|x| self.param(x)).map(|x| if d.runtime.is_some() { x.trim_start_matches("own ").to_string() } else { x }).collect();
        let ret = d.ret.as_ref().map(|t| self.show(t)).filter(|t| t != "Unit").map_or(String::new(), |t| format!(": {t}"));
        let recv = match (d.owner, &d.recv) {
            (Owner::Adt(a), _) => format!("{}.", p.adts[a].name),
            (Owner::Iface(i), _) => format!("{}.", p.ifaces[i].name),
            (_, Some(t)) => format!("{}.", self.show(t)),
            _ => String::new(),
        };
        let name = base(&d.name);
        if d.getter || (d.runtime.is_some() && PROPS.contains(&name)) {
            return format!("val {recv}{name}{ret}");
        }
        let throws = d.throws.as_ref().map(|t| self.show(t)).filter(|t| t != "_").map_or(String::new(), |t| format!(" throws {t}"));
        let ast = d.ast.as_ref();
        let words = [(d.private, "private "), (d.protected, "protected "), (d.is_static, "static "), (ast.is_some_and(|a| a.is_abstract), "abstract "), (ast.is_some_and(|a| a.is_override), "override ")];
        let words: String = words.iter().filter(|w| w.0).map(|w| w.1).collect();
        let tps = if own.is_empty() { String::new() } else { format!("<{}> ", own.join(", ")) };
        format!("{words}{}function {tps}{recv}{name}({}){ret}{throws}", word(d.self_mode), ps.join(", "))
    }
    pub fn param(&self, x: &ParamDef) -> String {
        let t = match &x.ty {
            Ty::List(t) if x.many => format!("{}...", self.show(t)),
            t => self.show(t),
        };
        let d = match &x.default {
            Some(e) => format!(" = {}", literal(e).unwrap_or_else(|| "...".into())),
            None => String::new(),
        };
        format!("{}{}: {t}{d}", word(x.mode), crate::parser::plain(&x.name))
    }
    /// The first line of an explanation: how the thing was declared.
    pub fn describe(&self, s: &Sym) -> String {
        let p = self.p();
        match s {
            Sym::Local(l) => {
                let l = &p.locals[*l];
                let t = self.show(&l.ty);
                match l.kind {
                    LocalKind::This => format!("this: {t}"),
                    LocalKind::Param => format!("{}{}: {t}", word(l.mode).trim_start_matches("own "), l.name),
                    _ => format!("{} {}: {t}", if l.mutable && l.kind == LocalKind::Let { "var" } else { "val" }, l.name),
                }
            }
            Sym::Fn(f) => self.signature(*f),
            Sym::Field(a, v, i) => {
                let (d, f) = (&p.adts[*a], &p.adts[*a].variants[*v].fields[*i]);
                let owner = if d.is_enum { format!("{}.{}", d.name, d.variants[*v].name) } else { p.adts[f.from].name.clone() };
                let vis = if f.private { "private " } else if f.protected { "protected " } else { "" };
                format!("{vis}{} {owner}.{}: {}", if f.mutable { "var" } else { "val" }, f.name, self.show(&f.ty))
            }
            Sym::Variant(a, v) if p.adts[*a].is_enum => {
                let (d, v) = (&p.adts[*a], &p.adts[*a].variants[*v]);
                let fs: Vec<String> = v.fields.iter().map(|f| format!("{}: {}", f.name, self.show(&f.ty))).collect();
                format!("{}.{}{}", d.name, v.name, if fs.is_empty() { String::new() } else { format!("({})", fs.join(", ")) })
            }
            Sym::Adt(a) | Sym::Variant(a, _) => {
                let d = &p.adts[*a];
                let words = [(d.is_abstract && !d.sealed, "abstract "), (d.sealed, "sealed "), (d.is_final, "final "), (d.data && !d.is_enum, "data ")];
                let words: String = words.iter().filter(|w| w.0).map(|w| w.1).collect();
                let tps = if d.tparams.is_empty() { String::new() } else { format!("<{}>", d.tparams.iter().map(|t| p.tparams[*t].name.clone()).collect::<Vec<_>>().join(", ")) };
                let mut up: Vec<String> = d.parent.iter().map(|x| p.show(&Ty::Adt(*x, d.parent_args.clone()))).collect();
                up.extend(d.ifaces.iter().map(|x| p.show(&Ty::Iface(x.0, x.1.clone()))));
                let up = if up.is_empty() { String::new() } else { format!(" : {}", up.join(", ")) };
                let kind = if d.is_enum { "enum" } else if d.object { "object" } else { "class" };
                let ps = if d.is_enum || d.object { String::new() } else { format!("({})", d.params.iter().map(|x| self.param(x).trim_start_matches("own ").to_string()).collect::<Vec<_>>().join(", ")) };
                format!("{words}{kind} {}{tps}{ps}{up}", d.name)
            }
            Sym::Iface(i) => {
                let d = &p.ifaces[*i];
                let up: Vec<String> = d.parents.iter().map(|x| p.show(&Ty::Iface(x.0, x.1.clone()))).collect();
                format!("{}interface {}{}", if d.sealed { "sealed " } else { "" }, d.name, if up.is_empty() { String::new() } else { format!(" : {}", up.join(", ")) })
            }
            Sym::Global(g) => {
                let g = &self.cx.globals[*g];
                let t = g.ty.as_ref().map(type_text).or_else(|| self.uses_ty(s)).map_or(String::new(), |t| format!(": {t}"));
                format!("val {}{t}{}", g.name.s, literal(&g.init).map_or(String::new(), |l| format!(" = {l}")))
            }
            Sym::Alias(a) => format!("typealias {} = {}", self.cx.aliases[*a].0.s, type_text(&self.cx.aliases[*a].1)),
            Sym::Module(f) => format!("import {}", self.file(*f).name),
            Sym::Param(f, i) => p.fns[*f].params.get(*i).map_or(String::new(), |x| self.param(x)),
            Sym::TParam(n) => format!("type parameter {n}"),
            Sym::Basic(n) => format!("type {n}"),
            Sym::Op(n) => format!("function {n} {{ ... }}"),
        }
    }
    /// The type a constant turned out to have, from a place where it is used.
    fn uses_ty(&self, s: &Sym) -> Option<String> {
        let m = self.cx.marks.as_ref()?;
        let at = m.refs.iter().find(|r| r.1 == *s)?.0;
        m.types.iter().rev().find(|t| t.0 == at || (t.0.file == at.file && t.0.hi == at.hi)).map(|t| self.show(&t.1))
    }
    pub fn kind(&self, s: &Sym) -> &'static str {
        let p = self.p();
        match s {
            Sym::Local(l) => match p.locals[*l].kind {
                LocalKind::Param | LocalKind::LambdaParam => "parameter",
                _ => "variable",
            },
            Sym::Param(..) => "parameter",
            Sym::Fn(f) => match &p.fns[*f] {
                d if d.getter || (d.runtime.is_some() && PROPS.contains(&base(&d.name))) => "property",
                d if d.recv.is_some() || d.owner != Owner::None => "method",
                _ => "function",
            },
            Sym::Field(..) => "property",
            Sym::Variant(a, _) if p.adts[*a].is_enum => "enumMember",
            Sym::Adt(a) | Sym::Variant(a, _) if p.adts[*a].is_enum => "enum",
            Sym::Adt(_) | Sym::Variant(..) | Sym::Alias(_) => "class",
            Sym::Iface(_) => "interface",
            Sym::Global(_) => "constant",
            Sym::Module(_) => "namespace",
            Sym::TParam(_) => "typeParameter",
            Sym::Basic(_) => "builtin",
            Sym::Op(_) => "method",
        }
    }
    pub fn mutable(&self, s: &Sym) -> bool {
        match s {
            Sym::Local(l) => {
                let l = &self.p().locals[self.same(*l)];
                l.mutable && l.kind != LocalKind::This
            }
            Sym::Field(a, v, i) => self.p().adts[*a].variants[*v].fields[*i].mutable,
            _ => false,
        }
    }

    /// Every name in a file with what it stands for, in order; also where names are declared.
    pub fn names(&self, file: u16) -> Vec<(Span, Sym)> {
        let p = self.p();
        let text = &self.file(file).text;
        let mut found: HashMap<Span, Sym> = HashMap::new();
        let mut put = |at: Span, s: Sym| {
            let (here, name) = (text.get(at.lo as usize..at.hi as usize), self.name(&s));
            // `boolean` is another name for `Bool`.
            let other = matches!(s, Sym::Basic(_)) && crate::parser::SIMPLE.iter().any(|x| Some(x.0) == here && x.1 == name);
            if at.file == file && (here == Some(&name) || other) {
                found.insert(at, s);
            }
        };
        for (i, l) in p.locals.iter().enumerate() {
            put(l.span, Sym::Local(self.same(i)));
        }
        for (i, d) in p.fns.iter().enumerate() {
            d.params.iter().enumerate().for_each(|(j, x)| if d.body.is_none() { put(x.span, Sym::Param(i, j)) });
            d.tparams.iter().for_each(|t| put(p.tparams[*t].span, Sym::TParam(p.tparams[*t].name.clone())));
            put(d.span, Sym::Fn(i));
        }
        for (i, d) in p.adts.iter().enumerate() {
            put(d.span, Sym::Adt(i));
            d.tparams.iter().for_each(|t| put(p.tparams[*t].span, Sym::TParam(p.tparams[*t].name.clone())));
            for v in 0..d.variants.len() {
                if d.is_enum && d.span.file == file {
                    if let Some(at) = self.variant_at(i, v) {
                        put(at, Sym::Variant(i, v));
                    }
                }
                for f in 0..d.variants[v].fields.len() {
                    put(d.variants[v].fields[f].span, Sym::Field(i, v, f));
                }
            }
        }
        (0..p.ifaces.len()).for_each(|i| put(p.ifaces[i].span, Sym::Iface(i)));
        (0..self.cx.globals.len()).for_each(|i| put(self.cx.globals[i].name.span, Sym::Global(i)));
        (0..self.cx.aliases.len()).for_each(|i| put(self.cx.aliases[i].0.span, Sym::Alias(i)));
        if let Some(m) = &self.cx.marks {
            for (at, s) in &m.refs {
                put(*at, if let Sym::Local(l) = s { Sym::Local(self.same(*l)) } else { s.clone() });
            }
        }
        let mut v: Vec<_> = found.into_iter().collect();
        v.sort_by_key(|x| (x.0.lo, x.0.hi));
        v
    }
    pub fn at(&self, file: u16, pos: u32) -> Option<(Span, Sym)> {
        self.names(file).into_iter().filter(|(s, _)| s.lo <= pos && pos <= s.hi).min_by_key(|(s, _)| (s.hi == pos, s.hi - s.lo))
    }

    /// Everything that has to keep the same name: a function, what it overrides and what overrides it.
    pub fn family(&self, s: &Sym) -> Vec<Span> {
        let p = self.p();
        let mut out: Vec<Span> = self.def(s).into_iter().collect();
        let related = |a: &FnDef, b: &FnDef| match (a.owner, b.owner) {
            (Owner::Adt(x), Owner::Adt(y)) => p.top(x) == p.top(y),
            (Owner::Adt(x), Owner::Iface(i)) | (Owner::Iface(i), Owner::Adt(x)) => p.below(x).into_iter().chain([x]).any(|c| p.adts[c].ifaces.iter().any(|j| p.iface_all(j.0, &j.1).iter().any(|k| k.0 == i))),
            (Owner::Iface(i), Owner::Iface(j)) => p.iface_all(i, &vec![Ty::Error; p.ifaces[i].tparams.len()]).iter().any(|k| k.0 == j) || p.iface_all(j, &vec![Ty::Error; p.ifaces[j].tparams.len()]).iter().any(|k| k.0 == i),
            _ => false,
        };
        match s {
            Sym::Fn(f) if !matches!(p.fns[*f].owner, Owner::None | Owner::Ext) && !p.fns[*f].is_static => {
                let mut ids = vec![*f];
                let mut i = 0;
                while i < ids.len() {
                    let d = &p.fns[ids[i]];
                    for (j, o) in p.fns.iter().enumerate() {
                        if o.name == d.name && !o.is_static && !ids.contains(&j) && !matches!(o.owner, Owner::None | Owner::Ext) && related(d, o) {
                            ids.push(j);
                        }
                    }
                    i += 1;
                }
                out = ids.into_iter().map(|i| p.fns[i].span).filter(|s| s.file != 0).collect();
                // A field can fill in a `val` of an interface.
                for a in &p.adts {
                    for f in a.variants.iter().filter(|_| !a.is_enum).flat_map(|v| &v.fields) {
                        if f.name == p.fns[*f_id(s)].name && p.fns[*f_id(s)].getter && a.ifaces.iter().any(|i| Owner::Iface(i.0) == p.fns[*f_id(s)].owner) {
                            out.push(f.span);
                        }
                    }
                }
            }
            // The parameters of a function and of its overrides may differ.
            _ => {}
        }
        out.sort_by_key(|s| (s.file, s.lo));
        out.dedup();
        out
    }
    /// The functions that replace this one, or the classes below this one.
    pub fn below(&self, s: &Sym) -> Vec<Sym> {
        let p = self.p();
        let real = |a: &AdtId| !p.adts[*a].name.starts_with('$');
        match s {
            Sym::Adt(a) => p.below(*a).into_iter().filter(|b| b != a && real(b)).map(Sym::Adt).collect(),
            Sym::Iface(i) => {
                let mut v: Vec<Sym> = (0..p.adts.len()).filter(real).filter(|a| p.adts[*a].ifaces.iter().any(|j| p.iface_all(j.0, &j.1).iter().any(|k| k.0 == *i))).map(Sym::Adt).collect();
                v.extend((0..p.ifaces.len()).filter(|j| j != i && p.iface_all(*j, &vec![Ty::Error; p.ifaces[*j].tparams.len()]).iter().any(|k| k.0 == *i)).map(Sym::Iface));
                v
            }
            Sym::Fn(f) => {
                let d = &p.fns[*f];
                let ids: Vec<Sym> = match d.owner {
                    Owner::Adt(a) => self.below(&Sym::Adt(a)),
                    Owner::Iface(i) => self.below(&Sym::Iface(i)),
                    _ => return vec![],
                };
                let mut out: Vec<Sym> = p
                    .fns
                    .iter()
                    .enumerate()
                    .filter(|(j, o)| j != f && o.name == d.name && !o.is_static && matches!(o.owner, Owner::Adt(a) if ids.contains(&Sym::Adt(a))) | matches!(o.owner, Owner::Iface(i) if ids.contains(&Sym::Iface(i))))
                    .map(|x| Sym::Fn(x.0))
                    .collect();
                out.dedup();
                out
            }
            _ => vec![],
        }
    }
    /// What this function replaces, or what this class builds on.
    pub fn above(&self, s: &Sym) -> Vec<Sym> {
        let p = self.p();
        match s {
            Sym::Adt(a) => p.adts[*a].parent.map(Sym::Adt).into_iter().chain(p.adts[*a].ifaces.iter().map(|i| Sym::Iface(i.0))).collect(),
            Sym::Iface(i) => p.ifaces[*i].parents.iter().map(|x| Sym::Iface(x.0)).collect(),
            Sym::Fn(f) => (0..p.fns.len()).filter(|o| o != f && p.fns[*o].name == p.fns[*f].name).map(Sym::Fn).filter(|o| self.below(o).contains(s)).collect(),
            _ => vec![],
        }
    }

    /// The type of the smallest expression that covers this piece of text exactly, or around it.
    pub fn type_at(&self, file: u16, lo: u32, hi: u32) -> Option<(Span, &Ty)> {
        let m = self.cx.marks.as_ref()?;
        m.types.iter().rev().filter(|(s, _)| s.file == file && s.lo <= lo && s.hi >= hi).min_by_key(|(s, _)| s.hi - s.lo).map(|(s, t)| (*s, t))
    }

    /// Types and parameter names that are worth showing next to the code.
    pub fn hints(&self, file: u16) -> Vec<Hint> {
        let p = self.p();
        let text = &self.file(file).text;
        let mut out = vec![];
        let after = |at: u32| text[at as usize..].trim_start_matches([' ', '\t']).chars().next().unwrap_or(' ');
        // `List<Dog> dogs`: the type stands in front.
        let typed = |at: u32| {
            let front = text[..at as usize].trim_end_matches([' ', '\t']);
            let word = front.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
            front.ends_with(['>', ']', '?']) || !word.is_empty() && !matches!(word, "val" | "var" | "final" | "auto" | "const" | "let")
        };
        for l in &p.locals {
            if l.span.file != file || l.name.starts_with(['$', '_']) || text.get(l.span.lo as usize..l.span.hi as usize) != Some(&l.name) {
                // `it` is not written anywhere: say what it is behind the `{`.
                if l.name == "it" && l.span.file == file && l.kind == LocalKind::LambdaParam && text[l.span.lo as usize..].starts_with('{') {
                    let t = self.show(&l.ty);
                    if !t.contains('_') {
                        out.push(Hint { at: l.span.lo + 1, text: format!("it: {t}"), kind: "it" });
                    }
                }
                continue;
            }
            let wanted = match l.kind {
                LocalKind::Let | LocalKind::Loop => after(l.span.hi) != ':' && !typed(l.span.lo),
                LocalKind::LambdaParam => l.name != "it" && after(l.span.hi) != ':',
                _ => false,
            };
            let t = self.show(&l.ty);
            if wanted && !t.contains('_') && t.len() < 60 {
                out.push(Hint { at: l.span.hi, text: format!(": {t}"), kind: "type" });
            }
        }
        for d in &p.fns {
            let Some(ast) = d.ast.as_ref().filter(|a| a.ret.is_none() && d.span.file == file && !d.name.starts_with('$') && !a.getter) else { continue };
            let (ast::FnBody::Expr(e), Some(t)) = (&ast.body, &d.ret) else { continue };
            if let Some(i) = text.get(d.span.hi as usize..e.span.lo as usize).and_then(|s| s.rfind(')')) {
                out.push(Hint { at: d.span.hi + i as u32 + 1, text: format!(": {}", self.show(t)), kind: "type" });
            }
        }
        for (at, name) in self.cx.marks.iter().flat_map(|m| &m.args) {
            let Some(s) = text.get(at.lo as usize..at.hi as usize).filter(|_| at.file == file) else { continue };
            // Only where the value itself does not say what it is.
            let bare = s.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '"' | '\'' | '-' | '[')) || matches!(s, "true" | "false" | "null");
            let name = crate::parser::plain(name);
            if bare && name.len() > 1 && !name.starts_with('$') && !matches!(name, "value" | "item" | "message" | "question" | "other" | "part" | "separator" | "text") {
                out.push(Hint { at: at.lo, text: format!("{name}:"), kind: "name" });
            }
        }
        out.sort_by_key(|h| h.at);
        out.dedup_by(|a, b| a.at == b.at && a.text == b.text);
        out
    }
}

fn f_id(s: &Sym) -> &FnId {
    if let Sym::Fn(f) = s { f } else { unreachable!() }
}

/// A fixed value as it was written.
fn literal(e: &ast::Expr) -> Option<String> {
    use ast::EK;
    Some(match &e.kind {
        EK::Int(n) => n.to_string(),
        EK::Float(n) => format!("{n:?}"),
        EK::Str(s) => format!("{s:?}"),
        EK::Bool(b) => b.to_string(),
        EK::Char(c) => format!("{c:?}"),
        EK::Null => "null".into(),
        EK::Unary(ast::UnOp::Neg, x) => format!("-{}", literal(x)?),
        EK::List(v) if v.is_empty() => "[]".into(),
        EK::Map(v) if v.is_empty() => "[:]".into(),
        _ => return None,
    })
}

// ---------------------------------------------------------------- what could be written here

#[derive(Clone, Debug)]
pub struct Offer {
    pub label: String,
    pub kind: &'static str,
    /// Right behind the name: the parameters.
    pub detail: String,
    pub ty: String,
    /// What to write; `$1` and `$0` are places for the cursor.
    pub insert: String,
    /// For looking up help and what was used before: `List.map`.
    pub key: String,
    /// Higher comes first.
    pub score: i32,
    /// Has the type that is needed here.
    pub fits: bool,
    pub def: Option<Span>,
    /// The value may be `null`, so this needs `?.`.
    pub safe: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Offers {
    /// `names`, `members`, `types` or `cases`
    pub kind: &'static str,
    pub want: Option<String>,
    pub items: Vec<Offer>,
    /// The type in front of the `.`
    pub of: Option<String>,
}

impl Offer {
    fn new(label: &str, kind: &'static str, score: i32) -> Offer {
        Offer { label: label.into(), kind, detail: String::new(), ty: String::new(), insert: label.into(), key: label.into(), score, fits: false, def: None, safe: false }
    }
}

/// The name in front, as help and memory know it: `List` for a `List<Int>`.
fn family_name(p: &Program, t: &Ty) -> String {
    let s = p.show(t);
    s.split(['<', '?']).next().unwrap().into()
}

impl Cx {
    fn file_now(&self) -> u16 {
        1
    }
    fn offers(&mut self, o: Offers) {
        let Some(m) = &mut self.marks else { return };
        match &mut m.offers {
            // Named arguments were noted before the names that fit there.
            Some(old) if old.kind == "params" => {
                let mut o = o;
                o.items.append(&mut old.items);
                *old = o;
            }
            Some(old) if old.want.is_some() || o.want.is_none() => {}
            slot => *slot = Some(o),
        }
    }
    /// Would a value of type `t` do where a `want` is needed?
    fn does(&mut self, t: &Ty, want: &Ty) -> bool {
        let (t, want) = (self.shallow(t), self.shallow(want));
        match (&t, &want) {
            (Ty::Error | Ty::Var(_) | Ty::Never | Ty::Param(_), _) | (_, Ty::Error | Ty::Var(_) | Ty::Unit) => false,
            (Ty::Nullable(_), Ty::Nullable(_)) => self.probe(&t, &want),
            (_, Ty::Nullable(w)) => self.does(&t, &w.clone()),
            (Ty::Adt(a, _), Ty::Adt(b, _)) if a != b => self.p.descends(*a, *b),
            (Ty::Adt(..), Ty::Iface(i, _)) => self.implements(&t, *i).is_some(),
            _ => self.probe(&t, &want),
        }
    }
    fn call_offer(&self, f: FnId, label: &str, score: i32) -> Offer {
        let d = &self.p.fns[f];
        let shown = |x: &ParamDef| {
            let t = match &x.ty {
                Ty::List(t) if x.many => format!("{}...", self.show(t)),
                t => self.show(t),
            };
            format!("{}{}: {t}", if d.runtime.is_some() { word(x.mode).trim_start_matches("own ") } else { word(x.mode) }, x.name)
        };
        let lambda = matches!(d.params.last(), Some(x) if matches!(x.ty, Ty::Fn(..)));
        let need = d.params.iter().filter(|x| x.default.is_none() && !x.many).count();
        let prop = d.getter || (d.runtime.is_some() && PROPS.contains(&base(&d.name)));
        let insert = if prop {
            label.to_string()
        } else if lambda && need == 1 {
            format!("{label} {{ $0 }}")
        } else if d.params.is_empty() {
            format!("{label}()")
        } else {
            format!("{label}($0)")
        };
        Offer {
            detail: if prop { String::new() } else { format!("({})", d.params.iter().map(shown).collect::<Vec<_>>().join(", ")) },
            ty: d.ret.as_ref().map_or(String::new(), |t| self.show(t)),
            insert,
            def: (d.span.file != 0 && d.runtime.is_none()).then_some(d.span),
            ..Offer::new(label, if prop { "property" } else if d.recv.is_some() || d.owner != Owner::None { "method" } else { "function" }, score)
        }
    }
    fn make_offer(&self, a: AdtId, label: &str, score: i32) -> Offer {
        let d = &self.p.adts[a];
        if d.is_enum || d.object || d.is_abstract {
            return Offer { def: Some(d.span), ..Offer::new(label, if d.is_enum { "enum" } else if d.object { "object" } else { "class" }, score) };
        }
        let ps: Vec<String> = d.params.iter().filter(|x| !x.name.starts_with('$')).map(|x| format!("{}: {}", x.name, self.show(&x.ty))).collect();
        Offer {
            detail: format!("({})", ps.join(", ")),
            insert: if ps.is_empty() { format!("{label}()") } else { format!("{label}($0)") },
            ty: d.name.clone(),
            def: Some(d.span),
            ..Offer::new(label, "class", score)
        }
    }
    /// Everything that can follow a `.` after a value of this type.
    fn members(&mut self, t: &Ty) -> Vec<(Offer, Option<Ty>)> {
        let t = self.shallow(t);
        let at = Span { file: self.file_now(), lo: 0, hi: 0 };
        let fam = family_name(&self.p, &t);
        let mut out: Vec<(Offer, Option<Ty>)> = vec![];
        let mut seen: HashSet<String> = HashSet::new();
        let method = |cx: &Cx, f: FnId, depth: i32, out: &mut Vec<(Offer, Option<Ty>)>, seen: &mut HashSet<String>| {
            let d = &cx.p.fns[f];
            let name = base(&d.name).to_string();
            if name.starts_with('$') || d.is_static || !seen.insert(format!("{name}/{}", d.params.len())) {
                return;
            }
            let mut o = cx.call_offer(f, &name, 80 - depth);
            o.key = format!("{fam}.{name}");
            out.push((o, d.ret.clone()));
        };
        match &t {
            Ty::Tuple(ts) => {
                for (i, x) in ts.iter().enumerate() {
                    out.push((Offer { ty: self.show(x), ..Offer::new(&i.to_string(), "field", 95 - i as i32) }, Some(x.clone())));
                }
            }
            Ty::Adt(a, args) => {
                let d = &self.p.adts[*a];
                if !d.is_enum {
                    for (i, f) in d.variants[0].fields.iter().enumerate() {
                        if f.name.starts_with('$') || !self.can_see(f.from, f.private, f.protected) {
                            continue;
                        }
                        seen.insert(format!("{}/0", f.name));
                        let ft = self.p.field_ty(*a, args, 0, i);
                        let o = Offer { ty: self.show(&ft), key: format!("{fam}.{}", f.name), def: Some(f.span), ..Offer::new(&f.name, "field", 92 - (f.from != *a) as i32 * 4) };
                        out.push((o, Some(ft)));
                    }
                    if d.data {
                        out.push((Offer { detail: "(...)".into(), ty: d.name.clone(), insert: "copy($0)".into(), ..Offer::new("copy", "method", 60) }, Some(t.clone())));
                    }
                }
                for f in self.p.adts[*a].methods.clone() {
                    let m = &self.p.fns[f];
                    let Owner::Adt(from) = m.owner else { continue };
                    if self.can_see(from, m.private, m.protected) {
                        method(self, f, (from != *a) as i32 * 4, &mut out, &mut seen);
                    }
                }
                // Classes that are made inside this object.
                let inside = format!("{}.", self.p.adts[*a].name);
                let file = self.p.adts[*a].span.file;
                let rooms: Vec<(String, AdtId)> = self.decls.iter().filter_map(|((f, n), d)| match d {
                    Decl::Adt(x) if *f == file && self.p.adts[*x].inner => n.strip_prefix(&inside).filter(|r| !r.contains('.')).map(|r| (r.to_string(), *x)),
                    _ => None,
                }).collect();
                for (n, x) in rooms {
                    out.push((self.make_offer(x, &n, 70), None));
                }
                let more: Vec<FnId> = self.p.adts[*a].ifaces.iter().flat_map(|i| self.p.iface_methods(i.0)).collect();
                more.into_iter().for_each(|f| method(self, f, 6, &mut out, &mut seen));
            }
            Ty::Iface(i, _) => self.p.iface_methods(*i).into_iter().for_each(|f| method(self, f, 0, &mut out, &mut seen)),
            Ty::Param(p) => {
                let more: Vec<FnId> = self.p.tparams[*p].ifaces.iter().flat_map(|i| self.p.iface_methods(i.0)).collect();
                more.into_iter().for_each(|f| method(self, f, 0, &mut out, &mut seen));
            }
            _ => {}
        }
        // Built-in and added functions, in the order they were written.
        let mut names: Vec<(FnId, String)> = self.exts.iter().filter(|(n, _)| !n.starts_with('$')).map(|(n, v)| (v[0], n.clone())).collect();
        names.sort();
        for (_, n) in names {
            if matches!(t, Ty::Var(_) | Ty::Error) {
                break;
            }
            let Some(f) = self.ext(&n, &t, at) else { continue };
            let d = &self.p.fns[f];
            // `toString` and such fit everything: last.
            let general = matches!(d.recv, Some(Ty::Param(_)));
            let (tps, recv, ret) = (d.tparams.clone(), d.recv.clone().unwrap(), d.ret.clone());
            let own = d.runtime.is_none();
            if !seen.insert(format!("{n}/{}", d.params.len())) || (n == "coerceIn" && !matches!(t, Ty::Int | Ty::Float | Ty::Char | Ty::Str)) {
                continue;
            }
            // `first(): T?` on a `List<Int>` is an `Int?`.
            let tys: Vec<Ty> = tps.iter().map(|_| self.fresh()).collect();
            let _ = !general && self.try_unify(&recv.subst(&tps, &tys), &t);
            let mut o = self.call_offer(f, &n, if general { 20 } else if own { 78 } else { 70 });
            let ret = ret.map(|r| self.zonk(&r.subst(&tps, &tys)));
            if !general {
                let real = |cx: &Cx, x: &Ty| cx.zonk(&x.subst(&tps, &tys));
                o.ty = ret.as_ref().map_or(String::new(), |r| self.show(r));
                if !o.detail.is_empty() {
                    let d = &self.p.fns[f];
                    o.detail = format!("({})", d.params.iter().map(|x| format!("{}{}: {}", if d.runtime.is_some() { word(x.mode).trim_start_matches("own ") } else { word(x.mode) }, x.name, self.show(&real(self, &x.ty)))).collect::<Vec<_>>().join(", "));
                }
            }
            o.key = format!("{}.{n}", if general { "Any" } else { &fam });
            if o.ty == "Unit" {
                o.ty.clear();
            }
            out.push((o, ret));
        }
        let item = match &t {
            Ty::List(t) | Ty::Set(t) => Some((**t).clone()),
            Ty::Range => Some(Ty::Int),
            Ty::Str => Some(Ty::Char),
            _ => None,
        };
        for n in TEMPLATES {
            let Some((_, params, extra)) = template(n, &t) else { continue };
            if *n == "toString" || !seen.insert(format!("{n}/1")) {
                continue;
            }
            let names = lambda_names(n, params);
            let ty = item.as_ref().map(|i| self.show(i)).unwrap_or_default();
            let ret = match *n {
                "filter" | "filterNot" | "filterIndexed" | "takeWhile" | "dropWhile" | "distinctBy" | "sortedBy" | "sortedByDescending" => match (&t, &item) {
                    (Ty::Map(k, v), _) if n.starts_with("sorted") => Some(Ty::List(Box::new(Ty::Tuple(vec![(**k).clone(), (**v).clone()])))),
                    (Ty::Set(_) | Ty::Range, Some(i)) => Some(Ty::List(Box::new(i.clone()))),
                    _ => Some(t.clone()),
                },
                "any" | "all" | "none" => Some(Ty::Bool),
                "count" => Some(Ty::Int),
                "indexOfFirst" => Some(Ty::Nullable(Box::new(Ty::Int))),
                "find" | "findLast" | "maxBy" | "minBy" | "reduce" => item.clone().map(|i| Ty::Nullable(Box::new(i))),
                _ => None,
            };
            let mut o = Offer::new(n, "method", 72);
            o.detail = match (extra, params) {
                (true, _) => "(start) { total, item -> ... }".into(),
                (_, 2) => format!(" {{ {} -> ... }}", names.join(", ")),
                _ if ty.is_empty() => " { ... }".into(),
                _ => format!(" {{ it: {ty} -> ... }}"),
            };
            o.insert = match (extra, params) {
                (true, _) => format!("{n}($1) {{ {} -> $0 }}", names.join(", ")),
                (_, 2) => format!("{n} {{ {} -> $0 }}", names.join(", ")),
                _ => format!("{n} {{ $0 }}"),
            };
            o.ty = ret.as_ref().map_or(String::new(), |r| self.show(r));
            o.key = format!("{fam}.{n}");
            out.push((o, ret));
        }
        let mut op = |n: &str, detail: &str, insert: &str, score| out.push((Offer { detail: detail.into(), insert: insert.into(), key: format!("Any.{n}"), ..Offer::new(n, "method", score) }, None));
        match &t {
            Ty::Map(..) => op("getOrPut", "(key) { ... }", "getOrPut($1) { $0 }", 70),
            Ty::Handle(Handle::Shared, _) => {
                op("with", " { value -> ... }", "with { value -> $0 }", 75);
                op("update", " { it -> ... }", "update { $0 }", 75);
            }
            _ => {}
        }
        if !matches!(t, Ty::Error | Ty::Var(_)) {
            op("let", " { it -> ... }", "let { $0 }", 18);
            op("also", " { it -> ... }", "also { $0 }", 17);
        }
        out
    }

    pub fn offer_members(&mut self, t: &Ty, safe: bool, more: Option<Ty>) {
        let t = self.shallow(t);
        let (inner, maybe) = match &t {
            Ty::Nullable(i) => (self.shallow(i), !safe),
            t => (t.clone(), false),
        };
        let mut all = self.members(&inner);
        if let Some(m) = more {
            let old = self.members(&m);
            let have: HashSet<String> = all.iter().map(|x| x.0.label.clone()).collect();
            all.extend(old.into_iter().filter(|x| !have.contains(&x.0.label)));
        }
        let items = all.into_iter().map(|(o, _)| Offer { safe: maybe && !matches!(o.label.as_str(), "let" | "toString"), ..o }).collect();
        self.offers(Offers { kind: "members", want: None, items, of: Some(self.show(&t)) });
    }

    /// After the name of a class or enum.
    pub fn offer_statics(&mut self, a: AdtId) {
        let d = &self.p.adts[a];
        let mut items = vec![];
        if d.is_enum {
            for (i, v) in d.variants.iter().enumerate() {
                items.push(self.case_offer(a, i, false, 95));
                let _ = v;
            }
        }
        for m in d.methods.iter().filter(|m| self.p.fns[**m].is_static) {
            let f = &self.p.fns[*m];
            let Owner::Adt(from) = f.owner else { continue };
            if self.can_see(from, f.private, f.protected) {
                items.push(self.call_offer(*m, base(&f.name), 85));
            }
        }
        for (n, g, private, protected) in &d.statics {
            if self.can_see(a, *private, *protected) {
                let g = &self.globals[*g];
                items.push(Offer { ty: g.ty.as_ref().map_or(String::new(), type_text), def: Some(g.name.span), ..Offer::new(n, "constant", 90) });
            }
        }
        // Classes inside this one.
        let inside = format!("{}.", d.name);
        let at = d.span.file;
        let mut nested: Vec<(String, AdtId)> = self.decls.iter().filter_map(|((f, n), d)| match d {
            Decl::Adt(x) if *f == at && n.strip_prefix(&inside).is_some_and(|r| !r.contains('.')) => Some((n[inside.len()..].to_string(), *x)),
            _ => None,
        }).collect();
        nested.sort();
        items.extend(nested.into_iter().map(|(n, x)| self.make_offer(x, &n, 80)));
        let object = self.p.adts[a].object;
        let of = Some(self.p.adts[a].name.clone());
        if object {
            let own = self.p.own_args(a);
            items.extend(self.members(&Ty::Adt(a, own)).into_iter().map(|x| x.0));
        }
        items.iter_mut().for_each(|i| i.key = format!("{}.{}", of.as_ref().unwrap(), i.label));
        self.offers(Offers { kind: "members", want: None, items, of });
    }
    fn case_offer(&self, a: AdtId, v: usize, whole: bool, score: i32) -> Offer {
        let (d, x) = (&self.p.adts[a], &self.p.adts[a].variants[v]);
        let label = if whole { format!("{}.{}", d.name, x.name) } else { x.name.clone() };
        let ps: Vec<String> = x.fields.iter().map(|f| format!("{}: {}", f.name, self.show(&f.ty))).collect();
        Offer {
            detail: if ps.is_empty() { String::new() } else { format!("({})", ps.join(", ")) },
            insert: if ps.is_empty() { label.clone() } else { format!("{label}($0)") },
            ty: d.name.clone(),
            key: format!("{}.{}", d.name, x.name),
            ..Offer::new(&label, "case", score)
        }
    }
    /// The names in constructors as in Java, which are not part of the program any more.
    pub fn said(&mut self, all: Vec<ast::Said>) {
        for x in all {
            let Some(a) = self.p.adts.iter().position(|d| d.span == x.class) else { continue };
            let field = |cx: &Cx, n: &str| cx.p.adts[a].variants.first().filter(|_| !cx.p.adts[a].is_enum).and_then(|v| v.fields.iter().position(|f| f.name == n));
            match x.what {
                ast::What::Class => self.refer(x.at, Sym::Adt(a)),
                ast::What::Super | ast::What::This => {
                    let to = if matches!(x.what, ast::What::This) { Some(a) } else { self.p.adts[a].parent };
                    if let (Some(m), Some(to)) = (&mut self.marks, to) {
                        m.ups.push((x.at, to));
                    }
                }
                ast::What::Field(n) => {
                    if let Some(i) = field(self, &n) {
                        self.refer(x.at, Sym::Field(a, 0, i));
                    }
                }
                ast::What::Param(name, uses) => {
                    let seen = self.marks.iter().flat_map(|m| &m.types).find(|t| uses.contains(&t.0)).map(|t| t.1.clone());
                    let ty = seen.or_else(|| field(self, &name).map(|i| self.p.adts[a].variants[0].fields[i].ty.clone())).unwrap_or(Ty::Error);
                    self.p.locals.push(Local { name, ty, span: x.at, kind: LocalKind::Param, mode: Mode::Read, mutable: false, used: true });
                    let l = self.p.locals.len() - 1;
                    [x.at].into_iter().chain(uses).for_each(|s| self.refer(s, Sym::Local(l)));
                }
            }
        }
    }
    /// What `Math.` and the like have, if the program does not know the name itself.
    pub fn offer_java(&mut self, n: &str) {
        let items: Vec<Offer> = crate::java::members(n)
            .into_iter()
            .map(|(x, args)| {
                let insert = match args {
                    None => x.to_string(),
                    Some(0) => format!("{x}()"),
                    _ => format!("{x}($0)"),
                };
                Offer { insert, key: format!("{n}.{x}"), ..Offer::new(x, if args.is_some() { "function" } else { "constant" }, 80) }
            })
            .collect();
        if !items.is_empty() {
            self.offers(Offers { kind: "members", want: None, items, of: Some(n.into()) });
        }
    }
    pub fn offer_limits(&mut self, n: &str) {
        let all: &[&str] = if n == "Int" { &["MAX", "MIN"] } else { &["PI", "E", "INFINITY"] };
        let items = all.iter().map(|x| Offer { ty: n.into(), key: format!("{n}.{x}"), ..Offer::new(x, "constant", 90) }).collect();
        self.offers(Offers { kind: "members", want: None, items, of: Some(n.into()) });
    }
    /// What another file offers, after its name.
    pub fn offer_module(&mut self, file: u16) {
        let mut names: Vec<String> = self.decls.keys().filter(|k| k.0 == file && !k.1.contains(['.', '$'])).map(|k| k.1.clone()).collect();
        names.sort();
        let mut items = vec![];
        for n in names {
            if let Some(d) = self.exported(file, &n) {
                items.push(self.decl_offer(d, &n, 80));
            }
        }
        self.offers(Offers { kind: "members", want: None, items, of: None });
    }
    fn decl_offer(&self, d: Decl, n: &str, score: i32) -> Offer {
        match d {
            Decl::Fn(f) => self.call_offer(f, n, score),
            Decl::Adt(a) => self.make_offer(a, n, score),
            Decl::Iface(i) => Offer { def: Some(self.p.ifaces[i].span), ..Offer::new(n, "interface", score) },
            Decl::Alias(a) => Offer { def: Some(self.aliases[a].0.span), detail: format!(" = {}", type_text(&self.aliases[a].1)), ..Offer::new(n, "type", score) },
            Decl::Global(g) => {
                let g = &self.globals[g];
                Offer { ty: g.ty.as_ref().map_or(String::new(), type_text), def: Some(g.name.span), ..Offer::new(n, "constant", score) }
            }
        }
    }

    /// Everything that can be called by its bare name here.
    pub fn offer_names(&mut self, want: Option<&Ty>) {
        let want = want.map(|w| self.shallow(w)).filter(|w| !matches!(w, Ty::Var(_) | Ty::Error | Ty::Unit));
        let mut all: Vec<(Offer, Option<Ty>)> = vec![];
        let mut seen: HashSet<String> = HashSet::new();
        let scopes: Vec<(String, LocalId)> = self.fc.scopes.iter().rev().flat_map(|s| s.iter().rev().cloned()).collect();
        for (i, (n, l)) in scopes.into_iter().enumerate() {
            let n = crate::parser::plain(&n).to_string();
            if n.starts_with('$') || !seen.insert(n.clone()) {
                continue;
            }
            let v = &self.p.locals[l];
            let mut t = self.shallow(&v.ty);
            if let (true, Ty::Nullable(x)) = (self.fc.narrowed.contains(&l), &t) {
                t = (**x).clone();
            }
            let kind = if n == "this" { "keyword" } else if matches!(v.kind, LocalKind::Param | LocalKind::LambdaParam) { "parameter" } else { "variable" };
            all.push((Offer { ty: self.show(&t), def: Some(v.span), key: format!("local.{n}"), ..Offer::new(&n, kind, 100 - (i as i32).min(12) - (n == "this") as i32 * 30) }, Some(t)));
        }
        if let Some(this) = self.fc.this {
            let t = self.p.locals[this].ty.clone();
            for (o, t) in self.members(&t) {
                // Without `this.` only what belongs to the class itself reads well.
                if o.score >= 60 && !o.label.starts_with(|c: char| c.is_ascii_digit()) && seen.insert(o.label.clone()) {
                    all.push((Offer { score: o.score - 4, ..o }, t));
                }
            }
        }
        if let Owner::Adt(a) = self.fc.owner {
            let fs: Vec<FnId> = self.p.adts[a].methods.iter().copied().filter(|m| self.p.fns[*m].is_static).collect();
            for f in fs {
                let n = base(&self.p.fns[f].name).to_string();
                if seen.insert(n.clone()) {
                    all.push((self.call_offer(f, &n, 74), self.p.fns[f].ret.clone()));
                }
            }
            for (n, g, ..) in self.p.adts[a].statics.clone() {
                if seen.insert(n.clone()) {
                    all.push((self.decl_offer(Decl::Global(g), &n, 76), None));
                }
            }
            if self.p.adts[a].is_enum {
                for v in 0..self.p.adts[a].variants.len() {
                    all.push((self.case_offer(a, v, false, 78), Some(Ty::Adt(a, self.p.own_args(a)))));
                }
            }
        }
        for (n, f) in self.fc.funs.clone().into_iter().rev() {
            if seen.insert(n.clone()) {
                all.push((self.call_offer(f, &n, 82), self.p.fns[f].ret.clone()));
            }
        }
        let me = self.file_now();
        let mut decls: Vec<(String, Decl)> = self.decls.iter().filter(|(k, _)| (k.0 == me || k.0 == 0) && !k.1.contains(['.', '$'])).map(|(k, d)| (k.1.clone(), *d)).collect();
        for f in self.imports.get(&me).into_iter().flatten().map(|x| x.1) {
            let names: Vec<&String> = self.decls.keys().filter(|k| k.0 == f && !k.1.contains(['.', '$'])).map(|k| &k.1).collect();
            decls.extend(names.into_iter().filter_map(|n| Some((n.clone(), self.exported(f, n)?))));
        }
        decls.sort_by(|a, b| a.0.cmp(&b.0));
        for (n, d) in decls {
            if !seen.insert(n.clone()) || n == "main" {
                continue;
            }
            let (score, t) = match d {
                Decl::Fn(f) if self.p.fns[f].runtime.is_some() => (52, self.p.fns[f].ret.clone()),
                Decl::Fn(f) => (68, self.p.fns[f].ret.clone()),
                Decl::Adt(a) if self.p.adts[a].is_abstract => (38, None),
                Decl::Adt(a) => (64, (!self.p.adts[a].is_enum).then(|| Ty::Adt(a, self.p.own_args(a)))),
                Decl::Global(g) => {
                    let ty = self.globals[g].ty.clone();
                    (72, ty.map(|t| self.ty(&t)).or_else(|| literal_ty(&self.globals[g].init)))
                }
                Decl::Iface(_) => (30, None),
                Decl::Alias(_) => (36, None),
            };
            all.push((self.decl_offer(d, &n, score), t));
        }
        for (n, _) in self.imports.get(&me).cloned().into_iter().flatten() {
            if seen.insert(n.clone()) {
                all.push((Offer::new(&n, "module", 34), None));
            }
        }
        for (n, detail, insert, t) in [
            ("List", "<T>()", "List<$1>()", Some(Ty::List(Box::new(Ty::Error)))),
            ("Set", "<T>()", "Set<$1>()", Some(Ty::Set(Box::new(Ty::Error)))),
            ("Map", "<K, V>()", "Map<$1, $2>()", Some(Ty::Map(Box::new(Ty::Error), Box::new(Ty::Error)))),
            ("Shared", "(value)", "Shared($0)", None),
            ("Channel", "<T>()", "Channel<$1>()", None),
            ("repeat", "(times) { ... }", "repeat($1) { $0 }", None),
        ] {
            all.push((Offer { detail: detail.into(), insert: insert.into(), ..Offer::new(n, if n == "repeat" { "function" } else { "class" }, 40) }, t));
        }
        for n in ["Int", "Float"] {
            all.push((Offer { insert: format!("{n}."), detail: if n == "Int" { ".MAX, .MIN" } else { ".PI, .E" }.into(), ..Offer::new(n, "type", 22) }, None));
        }
        let mut items = vec![];
        if let Some(w) = &want {
            let inner = if let Ty::Nullable(t) = w { self.shallow(t) } else { w.clone() };
            let mut add = |o: Offer| items.push(Offer { fits: true, ..o });
            match &inner {
                Ty::Bool => ["true", "false"].iter().for_each(|b| add(Offer { insert: b.to_string(), ..Offer::new(b, "keyword", 60) })),
                Ty::Adt(a, _) if self.p.adts[*a].is_enum => (0..self.p.adts[*a].variants.len()).for_each(|v| add(self.case_offer(*a, v, true, 96 - v as i32))),
                Ty::Fn(ps, _) => {
                    let names: Vec<String> = (0..ps.len()).map(|i| ["a", "b", "c", "d", "e", "f"].get(i).map_or(format!("p{i}"), |s| s.to_string())).collect();
                    let (label, insert) = match ps.len() {
                        0 | 1 => ("{ ... }".to_string(), "{ $0 }".to_string()),
                        _ => (format!("{{ {} -> ... }}", names.join(", ")), format!("{{ {} -> $0 }}", names.join(", "))),
                    };
                    add(Offer { insert, ty: self.show(&inner), ..Offer::new(&label, "lambda", 97) });
                }
                Ty::List(_) => add(Offer { insert: "[$0]".into(), ty: self.show(&inner), ..Offer::new("[]", "lambda", 58) }),
                Ty::Map(..) => add(Offer { insert: "[:]".into(), ty: self.show(&inner), ..Offer::new("[:]", "lambda", 58) }),
                Ty::Str => add(Offer { insert: "\"$0\"".into(), ty: "String".into(), ..Offer::new("\"\"", "lambda", 40) }),
                _ => {}
            }
            if matches!(w, Ty::Nullable(_)) {
                add(Offer::new("null", "keyword", 57));
            }
        }
        for (mut o, t) in all {
            if let (Some(w), Some(t)) = (&want, &t) {
                if self.does(t, w) {
                    o.score += 45;
                    o.fits = true;
                }
            }
            if o.ty == "Unit" {
                o.ty.clear();
            }
            items.push(o);
        }
        let want = want.map(|w| self.show(&w));
        self.offers(Offers { kind: "names", want, items, of: None });
    }

    /// `name = ` for the parameters that were not given yet.
    pub fn offer_params(&mut self, params: &[ParamDef], given: &[String], tps: &[usize], tys: &[Ty]) {
        let items: Vec<Offer> = params
            .iter()
            .filter(|p| !given.contains(&p.name) && !p.name.starts_with('$'))
            .map(|p| Offer { ty: self.show(&self.zonk(&p.ty.subst(tps, tys))), insert: format!("{} = ", p.name), key: format!("param.{}", p.name), ..Offer::new(&format!("{} =", p.name), "argument", 48) })
            .collect();
        if let Some(m) = &mut self.marks {
            if m.offers.is_none() && params.len() > 1 {
                m.offers = Some(Offers { kind: "params", items, ..Offers::default() });
            }
        }
    }

    pub fn offer_types(&mut self) {
        let mut items = vec![];
        for (i, n) in ["Int", "String", "Bool", "Float", "Char", "Unit", "Range", "Nothing"].iter().enumerate() {
            items.push(Offer::new(n, "type", 70 - i as i32));
        }
        for (n, insert) in [("List", "List<$1>"), ("Map", "Map<$1, $2>"), ("Set", "Set<$1>"), ("Shared", "Shared<$1>"), ("Task", "Task<$1>"), ("Channel", "Channel<$1>")] {
            items.push(Offer { insert: insert.into(), detail: if n == "Map" { "<K, V>" } else { "<T>" }.into(), ..Offer::new(n, "type", 62) });
        }
        items.extend(self.fc.tscope.iter().map(|(n, _)| Offer::new(n, "type", 90)));
        let me = self.file_now();
        let from: Vec<u16> = self.imports.get(&me).into_iter().flatten().map(|x| x.1).chain([me]).collect();
        let mut names: Vec<(String, Decl)> = self.decls.iter().filter(|(k, d)| from.contains(&k.0) && !k.1.contains('$') && matches!(d, Decl::Adt(_) | Decl::Iface(_) | Decl::Alias(_))).map(|(k, d)| (k.1.clone(), *d)).collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        for (n, d) in names {
            let o = self.decl_offer(d, &n, 80);
            items.push(Offer { insert: n.clone(), detail: String::new(), ty: String::new(), ..o });
        }
        self.offers(Offers { kind: "types", want: None, items, of: None });
    }

    /// Patterns for a `when` over this type.
    pub fn offer_cases(&mut self, t: &Ty) {
        let t = self.shallow(t);
        let mut items = vec![];
        let inner = if let Ty::Nullable(i) = &t { items.push(Offer::new("null", "keyword", 80)); self.shallow(i) } else { t.clone() };
        let pattern = |cx: &Cx, name: &str, fields: Vec<String>, score| Offer {
            detail: if fields.is_empty() { String::new() } else { format!("({})", fields.join(", ")) },
            insert: format!("{name}{} -> $0", if fields.is_empty() { String::new() } else { format!("({})", fields.join(", ")) }),
            ty: cx.show(&t),
            ..Offer::new(name, "case", score)
        };
        match &inner {
            Ty::Adt(a, _) if self.p.adts[*a].is_enum => {
                for (i, v) in self.p.adts[*a].variants.iter().enumerate() {
                    items.push(pattern(self, &v.name, v.fields.iter().map(|f| f.name.clone()).collect(), 95 - i as i32));
                }
            }
            Ty::Bool => ["true", "false"].iter().for_each(|b| items.push(Offer { insert: format!("{b} -> $0"), ..Offer::new(b, "keyword", 90) })),
            Ty::Adt(..) | Ty::Iface(..) => {
                let sym = match &inner {
                    Ty::Adt(a, _) => self.p.below(*a),
                    Ty::Iface(i, _) => (0..self.p.adts.len()).filter(|a| self.p.adts[*a].ifaces.iter().any(|j| self.p.iface_all(j.0, &j.1).iter().any(|k| k.0 == *i))).collect(),
                    _ => vec![],
                };
                for a in sym.into_iter().filter(|a| !self.p.adts[*a].is_abstract && !self.p.adts[*a].name.starts_with('$')) {
                    let n = self.p.adts[a].name.clone();
                    items.push(Offer { insert: format!("is {n} -> $0"), ty: "case".into(), ..Offer::new(&format!("is {n}"), "class", 90) });
                }
            }
            _ => {}
        }
        items.push(Offer { insert: "else -> $0".into(), ..Offer::new("else", "keyword", 50) });
        self.offers(Offers { kind: "cases", want: Some(self.show(&t)), items, of: None });
    }
}

fn literal_ty(e: &ast::Expr) -> Option<Ty> {
    Some(match &e.kind {
        ast::EK::Int(_) => Ty::Int,
        ast::EK::Float(_) => Ty::Float,
        ast::EK::Str(_) | ast::EK::Template(_) => Ty::Str,
        ast::EK::Bool(_) => Ty::Bool,
        ast::EK::Char(_) => Ty::Char,
        _ => return None,
    })
}

fn lambda_names(op: &str, params: usize) -> Vec<&'static str> {
    match (op, params) {
        ("mapIndexed" | "forEachIndexed" | "filterIndexed", _) => vec!["i", "item"],
        ("fold" | "reduce", _) => vec!["total", "item"],
        (_, 2) => vec!["key", "value"],
        _ => vec!["it"],
    }
}

// ---------------------------------------------------------------- where the cursor is

/// What surrounds a place in the text.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    /// Outside of everything.
    Top,
    /// Between the members of a class, enum or interface.
    Body(&'static str),
    /// Where a statement can start.
    Statement,
    /// Where a case of a `when` can start.
    Case,
    /// Where a `case` of a `switch` can start. Below a `case 1:` there can be a statement too.
    Switch(bool),
    /// In the middle of something.
    Inside,
    /// In text or in a comment.
    Text,
}

/// Look at the words before the cursor. `at` is where the current word starts.
pub fn place(text: &str, at: usize) -> Place {
    // A string or comment that is still open?
    let toks = match lexer::lex(&text[..at], 1) {
        Ok(t) => t,
        Err(d) => {
            let lo = d.span.lo as usize;
            // Inside `"${` it is code again.
            let open = text.get(lo..at).is_some_and(|s| s.rfind("${").is_some_and(|i| !s[i..].contains('}')) || s.rfind('$').is_some_and(|i| i + 1 == s.len()));
            return if open { Place::Inside } else { Place::Text };
        }
    };
    let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
    if text[line..at].contains("//") && toks.iter().all(|t| (t.span.lo as usize) < line + text[line..at].find("//").unwrap()) {
        return Place::Text;
    }
    let mut open: Vec<&'static str> = vec![];
    // The words since the last statement began, for each open bracket.
    let mut head: Vec<Vec<&Tok>> = vec![vec![]];
    // Below a `case 1:`, for each open `switch`.
    let mut below: Vec<bool> = vec![];
    for t in &toks {
        if t.nl && !matches!(open.last(), Some(&"(")) {
            let h = head.last_mut().unwrap();
            if !matches!(h.last(), Some(Tok::Sym("," | "=" | ":" | "->"))) {
                h.clear();
            }
        }
        match &t.tok {
            Tok::Sym("{") => {
                let h = head.last().unwrap();
                let word = |w: &str| h.iter().any(|t| matches!(t, Tok::Kw(k) if *k == w) || matches!(t, Tok::Ident(k) if k == w));
                let decl = h.iter().take_while(|t| !matches!(t, Tok::Sym("(" | "="))).count();
                let first = |w: &str| h[..decl].iter().any(|t| matches!(t, Tok::Kw(k) if *k == w) || matches!(t, Tok::Ident(k) if k == w));
                let kind = if first("fun") || first("get") || first("set") {
                    "{"
                } else if first("class") && !first("enum") {
                    "class"
                } else if first("object") {
                    "object"
                } else if first("enum") {
                    "enum"
                } else if first("interface") {
                    "interface"
                } else if word("when") && !matches!(h.last(), Some(Tok::Sym("->"))) {
                    "when"
                } else if word("switch") && !matches!(h.last(), Some(Tok::Sym("->"))) {
                    "switch"
                } else {
                    "{"
                };
                open.push(kind);
                head.push(vec![]);
                if kind == "switch" {
                    below.push(false);
                }
            }
            Tok::Sym("(" | "[") => {
                open.push("(");
                head.push(vec![]);
            }
            Tok::Sym("}" | ")" | "]") => {
                if open.pop() == Some("switch") {
                    below.pop();
                }
                if head.len() > 1 {
                    head.pop();
                }
                head.last_mut().unwrap().push(&t.tok);
            }
            Tok::Sym(";") => head.last_mut().unwrap().clear(),
            // `case 1:` is a head of its own
            Tok::Sym(":") if open.last() == Some(&"switch") => {
                let h = head.last_mut().unwrap();
                if matches!(h.first(), Some(Tok::Ident(w)) if w == "case" || w == "default") {
                    *below.last_mut().unwrap() = true;
                    h.clear();
                }
            }
            Tok::Eof => {}
            k => head.last_mut().unwrap().push(k),
        }
    }
    let fresh = text[..at].trim_end_matches([' ', '\t']).ends_with(['\n', '{', '}', ';']) || text[..at].trim().is_empty();
    let last = toks.iter().rev().find(|t| t.tok != Tok::Eof).map(|t| &t.tok);
    let modifiers = |t: &Tok| matches!(t, Tok::Kw("private" | "static" | "mut" | "own")) || matches!(t, Tok::Ident(s) if matches!(s.as_str(), "override" | "abstract" | "protected" | "sealed" | "data" | "final" | "open" | "public" | "infix"));
    let begins = fresh || matches!(last, Some(t) if modifiers(t)) && !matches!(open.last(), Some(&"("));
    match open.last().copied() {
        None if begins => Place::Top,
        Some(k @ ("class" | "enum" | "interface" | "object")) if begins => Place::Body(k),
        Some("when") if begins => Place::Case,
        Some("switch") if begins => Place::Switch(below.last() == Some(&true)),
        Some("switch") if below.last() == Some(&true) && matches!(last, Some(Tok::Sym(":"))) => Place::Statement,
        Some("{") if begins => Place::Statement,
        // `{ x -> |` and `-> |`
        Some("{") if matches!(last, Some(Tok::Sym("->"))) => Place::Statement,
        _ => Place::Inside,
    }
}

/// The call around the cursor: where its name is, and which argument the cursor is in.
pub fn call_around(text: &str, at: usize) -> Option<(usize, usize, usize)> {
    let start = text[..at].rfind("\nfunction ").max(text[..at].rfind("\nfun ")).map_or(0, |i| i + 1);
    let toks = lexer::lex(&text[start..at], 1).or_else(|d| lexer::lex(&text[start..start + d.span.lo as usize], 1)).ok()?;
    let mut open: Vec<(usize, &'static str, usize)> = vec![];
    for (i, t) in toks.iter().enumerate() {
        match t.tok {
            Tok::Sym(s @ ("(" | "[" | "{")) => open.push((i, s, 0)),
            Tok::Sym(")" | "]" | "}") => drop(open.pop()),
            Tok::Sym(",") => {
                if let Some(o) = open.last_mut() {
                    o.2 += 1;
                }
            }
            _ => {}
        }
    }
    for (i, s, n) in open.into_iter().rev() {
        if s == "{" {
            return None;
        }
        if s == "(" && i > 0 {
            // Skip `<Int>` between the name and the `(`.
            let mut j = i - 1;
            if toks[j].tok == Tok::Sym(">") {
                while j > 0 && toks[j].tok != Tok::Sym("<") {
                    j -= 1;
                }
                j = j.checked_sub(1)?;
            }
            if matches!(toks[j].tok, Tok::Ident(_) | Tok::Kw("this")) {
                if j > 0 && (toks[j - 1].tok == Tok::Kw("fun") || matches!(&toks[j - 1].tok, Tok::Ident(w) if !matches!(w.as_str(), "new" | "yield" | "case" | "assert")) && !toks[j].nl) {
                    return None;
                }
                return Some((start + toks[j].span.lo as usize, start + toks[j].span.hi as usize, n));
            }
        }
    }
    None
}

pub fn without_hole(s: &str) -> String {
    s.replace(HOLE, "")
}
