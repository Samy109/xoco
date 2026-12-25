//! Name resolution and type inference: syntax tree -> `hir`.
use crate::ast::{self, BinOp, EK, Mode, Pat, SK, TypeKind, UnOp};
use crate::diag::{Diag, Span, suggest};
use crate::hir::*;
use std::collections::{HashMap, HashSet};

/// What a top-level name stands for.
#[derive(Clone, Copy, PartialEq)]
pub enum Decl {
    Adt(AdtId),
    Iface(IfaceId),
    Fn(FnId),
    Global(usize),
    Alias(usize),
}

/// What the surrounding code wants from an expression.
#[derive(Clone)]
pub enum Exp {
    Any,
    Discard,
    Is(Ty),
}

pub enum Bound {
    Comparable,
    Hashable,
    Iface(IfaceId, Vec<Ty>),
}

#[derive(Default)]
struct LoopCtx {
    id: usize,
    label: Option<String>,
    has_break: bool,
    /// Runs before the next round.
    step: Option<ast::Block>,
    scopes: usize,
    finals: usize,
    /// An inlined lambda body: `break` must not escape it.
    barrier: bool,
}

#[derive(PartialEq)]
enum Catches {
    /// `catch (e)`
    All,
    /// `catch (e: Problem)`
    Named,
    /// `finally`: whatever comes by is passed on afterwards.
    Passing,
}

/// One `try`: where each kind of error goes, and whether it ever comes.
struct Handlers {
    kind: Catches,
    list: Vec<(usize, Ty, bool)>,
}

/// A `finally` block around the code being checked.
struct Final {
    cleanup: ast::Block,
    loops: usize,
    handlers: usize,
    scopes: usize,
    cover: usize,
}

/// What a name in the source stands for.
#[derive(Clone, Debug, PartialEq)]
pub enum Sym {
    Local(LocalId),
    Fn(FnId),
    /// Class or enum, which case, which field.
    Field(AdtId, usize, usize),
    Variant(AdtId, usize),
    Adt(AdtId),
    Iface(IfaceId),
    Global(usize),
    Alias(usize),
    Module(u16),
    /// A parameter named at a call: `greet(name = "Bo")`.
    Param(FnId, usize),
    TParam(String),
    /// `Int`, `List`, ...
    Basic(String),
    /// An operation with a lambda that the compiler writes out, such as `map`.
    Op(String),
}

/// What an editor wants to know; only filled when somebody asks.
#[derive(Default)]
pub struct Marks {
    pub refs: Vec<(Span, Sym)>,
    pub types: Vec<(Span, Ty)>,
    /// Unnamed arguments, with the name of the parameter they are for.
    pub args: Vec<(Span, String)>,
    /// A variable that is another one, seen as a more exact type.
    pub same: std::collections::HashMap<LocalId, LocalId>,
    /// What fits where the cursor is.
    pub offers: Option<crate::ide::Offers>,
    /// `super(...)` and `this(...)` in constructors, and the class that they make.
    pub ups: Vec<(Span, AdtId)>,
}

type Spots = HashMap<(LocalId, Vec<(AdtId, usize)>), LocalId>;

/// What is known not to be null at some point.
type Known = (HashSet<LocalId>, Spots);

/// Stands for what is still to be typed at the cursor.
pub const HOLE: char = 'ǂ';

/// Per-function state.
pub struct Fc {
    pub name: String,
    ret: Ty,
    pub throws: Option<Ty>,
    /// The lines of a script: they may fail, but have to say so with `try`.
    pub open: bool,
    handlers: Vec<Handlers>,
    finals: Vec<Final>,
    /// Depth of enclosing `try`.
    pub cover: usize,
    loops: Vec<LoopCtx>,
    pub scopes: Vec<Vec<(String, LocalId)>>,
    pub narrowed: HashSet<LocalId>,
    pub this: Option<LocalId>,
    pub owner: Owner,
    in_lambda: bool,
    /// In a lambda that is the body of a function: `return` ends it.
    whole: bool,
    pub tscope: Vec<(String, Ty)>,
    /// Functions declared inside this one that can be called here.
    pub funs: Vec<(String, FnId)>,
    /// For such a function: the variables around it, which it cannot use.
    outer: Vec<String>,
}

impl Fc {
    pub fn new(name: &str) -> Fc {
        Fc {
            name: name.into(),
            ret: Ty::Unit,
            throws: None,
            open: false,
            handlers: vec![],
            finals: vec![],
            cover: 0,
            loops: vec![],
            scopes: vec![vec![]],
            narrowed: HashSet::new(),
            this: None,
            owner: Owner::None,
            in_lambda: false,
            whole: false,
            tscope: vec![],
            funs: vec![],
            outer: vec![],
        }
    }
}

pub struct Cx {
    pub p: Program,
    pub diags: Vec<Diag>,
    subst: Vec<Option<Ty>>,
    /// Top-level names, by source file. File 0 is the prelude.
    pub decls: HashMap<(u16, String), Decl>,
    hidden: HashSet<(u16, String)>,
    /// For each file: the files it imports, under their short names.
    pub imports: HashMap<u16, Vec<(String, u16)>>,
    pub exts: HashMap<String, Vec<FnId>>,
    pub globals: Vec<ast::Global>,
    /// Classes that stand for a function: `implements Runnable`.
    pub stands: HashSet<AdtId>,
    /// Where the last call was whose result is the object itself.
    pub again: Option<Span>,
    /// The function being checked.
    pub at_fn: FnId,
    /// Names of static values that can change.
    pub loose_names: HashSet<String>,
    /// Where `Integer.parseInt(...)` stands.
    pub parsed: HashSet<Span>,
    /// Changing values of an object without a class: a hidden `Shared` each.
    pub autos: HashSet<LocalId>,
    /// Variables that belong to the statements of a file without `main`.
    script: HashSet<(u16, String)>,
    pub aliases: Vec<(ast::Name, ast::Type)>,
    alias_depth: usize,
    /// What a function inside a function can call, and what it cannot see.
    inner: HashMap<FnId, (Vec<(String, FnId)>, Vec<String>)>,
    /// For `static val`: the class it belongs to.
    pub global_owner: HashMap<usize, AdtId>,
    pub marks: Option<Box<Marks>>,
    /// Where the name of the thing now being called is written.
    pub name_at: Option<Span>,
    /// Whose parameters the next arguments are for.
    pub binding: Option<Sym>,
    /// Globals that are made once and shared, and the types they turned out to have.
    made: HashMap<usize, (usize, Ty)>,
    global_depth: usize,
    obligations: Vec<(Ty, Bound, Span)>,
    pub lowered: Vec<Option<HExpr>>,
    pub splices: Vec<Vec<(&'static str, ast::Expr)>>,
    pub fc: Fc,
    /// 0 = not checked, 1 = in progress, 2 = done.
    state: Vec<u8>,
    pub labels: usize,
    /// Functions that share a name, by the first of them.
    pub over: HashMap<FnId, Vec<FnId>>,
    /// A variable seen as an interface after `is`, and the variable it was.
    pub also: HashMap<LocalId, LocalId>,
    /// For interfaces that a lambda can fill in: the class that holds the lambda.
    pub wrappers: HashMap<IfaceId, AdtId>,
    /// `$set_name` for every property with a `set`.
    pub setters: HashSet<String>,
    /// What the last `throw` has to be turned into.
    sent: Ty,
    pub in_prelude: bool,
    /// Read nullable variables at their full type (for assignment and `mutate`).
    pub no_narrow: bool,
    /// Keep `'a'..'z'` as two ends, for `in` and loops.
    pub ends: bool,
    /// What has to happen before the call that is being read.
    pub pre: Vec<HStmt>,
    /// Stand-ins for fields in `narrowed`: `this.left` has a number like a variable has.
    /// The steps go from the variable down. When a field may have changed, its number is thrown
    /// away, so nothing that was known before can be about it any more.
    spots: Spots,
    last_spot: LocalId,
    /// Do not see a child class as its parent right now.
    pub exact: bool,
}

pub fn hx(kind: HK, ty: Ty, span: Span) -> HExpr {
    HExpr { kind, ty, span }
}
pub fn bx(e: HExpr) -> Box<HExpr> {
    Box::new(e)
}

impl Cx {
    pub fn new() -> Cx {
        Cx {
            p: Program { adts: vec![], ifaces: vec![], fns: vec![], tparams: vec![], locals: vec![], finals: Default::default(), steady: Default::default(), autos: Default::default(), nulls: Default::default(), statics: vec![] },
            diags: vec![],
            subst: vec![],
            decls: HashMap::new(),
            hidden: HashSet::new(),
            imports: HashMap::new(),
            exts: HashMap::new(),
            globals: vec![],
            stands: HashSet::new(),
            again: None,
            at_fn: usize::MAX,
            loose_names: HashSet::new(),
            parsed: HashSet::new(),
            autos: HashSet::new(),
            script: HashSet::new(),
            aliases: vec![],
            alias_depth: 0,
            inner: HashMap::new(),
            global_owner: HashMap::new(),
            marks: None,
            name_at: None,
            binding: None,
            made: HashMap::new(),
            global_depth: 0,
            obligations: vec![],
            lowered: vec![],
            splices: vec![],
            fc: Fc::new(""),
            state: vec![],
            labels: 0,
            sent: Ty::Error,
            over: HashMap::new(),
            setters: HashSet::new(),
            wrappers: HashMap::new(),
            also: HashMap::new(),
            in_prelude: false,
            no_narrow: false,
            ends: false,
            pre: vec![],
            spots: HashMap::new(),
            last_spot: LocalId::MAX,
            exact: false,
        }
    }

    pub fn err(&mut self, d: Diag) {
        // One mistake often shows up twice at the same place; keep the first.
        if !self.diags.iter().any(|o| o.span == d.span && o.sev == d.sev && (o.code == d.code || d.code == "type-mismatch")) {
            self.diags.push(d);
        }
    }
    pub fn bad(&self, span: Span) -> HExpr {
        hx(HK::Unit, Ty::Error, span)
    }

    pub fn refer(&mut self, at: Span, sym: Sym) {
        if let Some(m) = self.marks.as_mut().filter(|_| at.lo < at.hi) {
            m.refs.push((at, sym));
        }
    }
    /// Is this name still being typed?
    pub fn hole(&self, n: &str) -> bool {
        self.marks.is_some() && n.ends_with(HOLE)
    }

    // ---- types ----
    pub fn fresh(&mut self) -> Ty {
        self.subst.push(None);
        Ty::Var(self.subst.len() - 1)
    }
    pub fn shallow(&self, t: &Ty) -> Ty {
        let mut t = t;
        while let Ty::Var(v) = t {
            match &self.subst[*v] {
                Some(n) => t = n,
                None => break,
            }
        }
        t.clone()
    }
    pub fn zonk(&self, t: &Ty) -> Ty {
        t.map(&mut |t| match t {
            Ty::Var(v) => self.subst[*v].as_ref().map(|t| self.zonk(t)),
            _ => None,
        })
    }
    pub fn show(&self, t: &Ty) -> String {
        self.p.show(&self.zonk(t))
    }

    pub fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.shallow(a), self.shallow(b));
        match (&a, &b) {
            (Ty::Error, _) | (_, Ty::Error) => true,
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(x), t) | (t, Ty::Var(x)) => {
                self.subst[*x] = Some(t.clone());
                true
            }
            (Ty::List(x), Ty::List(y)) | (Ty::Set(x), Ty::Set(y)) | (Ty::Nullable(x), Ty::Nullable(y)) => self.unify(x, y),
            (Ty::Map(k, v), Ty::Map(k2, v2)) => self.unify(k, k2) && self.unify(v, v2),
            (Ty::Tuple(x), Ty::Tuple(y)) if x.len() == y.len() => x.iter().zip(y).all(|(x, y)| self.unify(x, y)),
            (Ty::Fn(p, r), Ty::Fn(p2, r2)) if p.len() == p2.len() => {
                p.iter().zip(p2).all(|(x, y)| self.unify(x, y)) && self.unify(r, r2)
            }
            (Ty::Adt(i, x), Ty::Adt(j, y)) | (Ty::Iface(i, x), Ty::Iface(j, y)) if i == j => {
                x.iter().zip(y).all(|(x, y)| self.unify(x, y))
            }
            (Ty::Handle(i, x), Ty::Handle(j, y)) if i == j => self.unify(x, y),
            _ => a == b,
        }
    }
    /// Could these types be the same? Learns nothing either way.
    pub fn probe(&mut self, a: &Ty, b: &Ty) -> bool {
        let saved = self.subst.clone();
        let ok = self.unify(a, b);
        self.subst = saved;
        ok
    }
    /// Unify, undoing everything if it fails.
    pub fn try_unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let saved = self.subst.clone();
        let ok = self.unify(a, b);
        if !ok {
            self.subst = saved;
        }
        ok
    }

    pub fn ty(&mut self, t: &ast::Type) -> Ty {
        let t_at = t.span;
        let t_span = |n: &str, at: Span| Span { hi: at.lo + n.len() as u32, ..at };
        match &t.kind {
            TypeKind::Nullable(t) => {
                let t = self.ty(t);
                if matches!(t, Ty::Nullable(_)) { t } else { Ty::Nullable(Box::new(t)) }
            }
            TypeKind::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.ty(t)).collect()),
            TypeKind::Fn(ps, r) => Ty::Fn(ps.iter().map(|t| self.ty(t)).collect(), Box::new(self.ty(r))),
            TypeKind::Named(n, args) => {
                let mut a: Vec<Ty> = args.iter().map(|t| self.ty(t)).collect();
                if self.hole(n) {
                    self.offer_types();
                    return Ty::Error;
                }
                if let Some((_, t)) = self.fc.tscope.iter().rev().find(|(s, _)| s == n) {
                    let t = t.clone();
                    self.refer(t_span(n, t_at), Sym::TParam(n.clone()));
                    return t;
                }
                if self.marks.is_some() && matches!(n.as_str(), "Int" | "Float" | "Bool" | "Char" | "String" | "Unit" | "Nothing" | "Range" | "List" | "Set" | "Map" | "Shared" | "Task" | "Channel") {
                    // `boolean` is longer than `Bool`.
                    self.refer(if args.is_empty() { t_at } else { t_span(n, t_at) }, Sym::Basic(n.clone()));
                }
                let (want, ty) = match n.as_str() {
                    "Int" => (0, Ty::Int),
                    "Float" => (0, Ty::Float),
                    "Bool" => (0, Ty::Bool),
                    "Char" => (0, Ty::Char),
                    "String" => (0, Ty::Str),
                    "Unit" => (0, Ty::Unit),
                    "Nothing" => (0, Ty::Never),
                    "Range" => (0, Ty::Range),
                    "List" | "Set" if a.len() == 1 => {
                        let e = a.pop().unwrap();
                        if n == "List" {
                            return Ty::List(Box::new(e));
                        }
                        self.obligations.push((e.clone(), Bound::Hashable, t.span));
                        return Ty::Set(Box::new(e));
                    }
                    "Shared" | "Task" | "Channel" if a.len() == 1 => {
                        let h = match n.as_str() {
                            "Shared" => Handle::Shared,
                            "Task" => Handle::Task,
                            _ => Handle::Channel,
                        };
                        return Ty::Handle(h, Box::new(a.pop().unwrap()));
                    }
                    "List" | "Set" | "Shared" | "Task" | "Channel" => (1, Ty::Error),
                    "Map" if a.len() == 2 => {
                        let v = a.pop().unwrap();
                        let k = a.pop().unwrap();
                        self.obligations.push((k.clone(), Bound::Hashable, t.span));
                        return Ty::Map(Box::new(k), Box::new(v));
                    }
                    "Map" => (2, Ty::Error),
                    _ => match self.dotted(n, t.span) {
                        Some(Decl::Adt(id)) => (self.p.adts[id].tparams.len(), Ty::Adt(id, a.clone())),
                        Some(Decl::Iface(id)) => (self.p.ifaces[id].tparams.len(), Ty::Iface(id, a.clone())),
                        Some(Decl::Alias(i)) => (0, self.alias(i)),
                        _ => {
                            if let ("OptionalInt" | "OptionalLong" | "OptionalDouble", []) = (n.as_str(), &a[..]) {
                                return Ty::Nullable(Box::new(if n == "OptionalDouble" { Ty::Float } else { Ty::Int }));
                            }
                            if let ("Optional", [t]) = (n.as_str(), &a[..]) {
                                return if matches!(t, Ty::Nullable(_)) { t.clone() } else { Ty::Nullable(Box::new(t.clone())) };
                            }
                            if let ("Map.Entry" | "Entry", [_, _]) = (n.as_str(), &a[..]) {
                                return Ty::Tuple(a);
                            }
                            if let Some(own) = crate::java::type_name(n) {
                                return self.ty(&ast::Type { kind: TypeKind::Named(own.into(), args.clone()), span: t.span });
                            }
                            if let Some(f) = crate::java::fn_type(n, &a) {
                                return f;
                            }
                            let mut d = Diag::error("unknown-type", t.span, format!("there is no type called `{n}`"));
                            let java = match n.as_str() {
                                "i32" | "i64" => Some("Int"),
                                "f64" => Some("Float"),
                                "bool" => Some("Bool"),
                                "str" | "string" => Some("String"),
                                "Array" | "Vec" | "list" | "Collection" | "Iterable" => Some("List"),
                                "Dictionary" | "dict" => Some("Map"),
                                _ => None,
                            };
                            let known = ["Int", "Float", "Bool", "Char", "String", "Unit", "List", "Map", "Set"];
                            let near = java.map(String::from).or_else(|| {
                                suggest(n, known.into_iter().chain(self.visible(t.span.file, true)))
                            });
                            if let Some(s) = near {
                                d = d.help(format!("did you mean `{s}`?"));
                            }
                            let instead = match n.as_str() {
                                "Number" => Some("write `Int` or `Float`"),
                                "CompletableFuture" => Some("start work with `spawn { ... }` or an `ExecutorService`: both give a `Task`, and `.get()` waits for it"),
                                "BigInteger" | "BigDecimal" => Some("`Int` goes up to 9,223,372,036,854,775,807; a Rust crate like `num-bigint` goes further: see `xoco add`"),
                                "Pattern" | "Matcher" => Some("the Rust crate `regex` does this: see `xoco add`"),
                                _ => None,
                            };
                            if let Some(h) = instead {
                                d.help = Some(h.into());
                            }
                            if let Some(h) = to_import(n) {
                                d.help = Some(h);
                            }
                            if n == "Object" {
                                d.help = Some("say which type it is; for several kinds of things write an `interface`, or `<T>` for any type".into());
                            }
                            self.err(d);
                            return Ty::Error;
                        }
                    },
                };
                // Inside `Tree<T>`, its inner class `Node` is a `Node<T>`.
                if let (Ty::Adt(id, _), true) = (&ty, want > a.len()) {
                    let d = &self.p.adts[*id];
                    let inner = d.inner;
                    let names: Vec<String> = d.tparams[..want - a.len()].iter().map(|t| self.p.tparams[*t].name.clone()).collect();
                    let front: Vec<Ty> = names.iter().filter_map(|n| self.fc.tscope.iter().rev().find(|x| x.0 == *n).map(|x| x.1.clone())).collect();
                    if inner && front.len() == want - a.len() {
                        return Ty::Adt(*id, front.into_iter().chain(a).collect());
                    }
                }
                if want != a.len() {
                    self.err(Diag::error("type-arguments", t.span, format!("`{n}` takes {}, but gets {}", some(want, "type"), a.len())));
                    return Ty::Error;
                }
                ty
            }
        }
    }

    pub fn alias(&mut self, i: usize) -> Ty {
        let (name, t) = self.aliases[i].clone();
        if self.alias_depth > 40 {
            self.err(Diag::error("unknown-type", name.span, format!("`{}` is defined in terms of itself", name.s)));
            return Ty::Error;
        }
        self.alias_depth += 1;
        let scope = std::mem::take(&mut self.fc.tscope);
        let t = self.ty(&t);
        self.fc.tscope = scope;
        self.alias_depth -= 1;
        t
    }

    // ---- declarations ----
    /// Resolve a top-level name as seen from the file that `at` is in.
    pub fn decl(&mut self, name: &str, at: Span) -> Option<Decl> {
        let d = self.find_decl(name, at)?;
        if self.marks.is_some() {
            let sym = match d {
                Decl::Adt(a) => Sym::Adt(a),
                Decl::Iface(i) => Sym::Iface(i),
                Decl::Fn(f) => Sym::Fn(f),
                Decl::Global(g) => Sym::Global(g),
                Decl::Alias(a) => Sym::Alias(a),
            };
            // The last part of `Game.Player`, when all of it is there.
            let last = name.rsplit('.').next().unwrap().len();
            self.refer(at, sym.clone());
            self.refer(Span { lo: at.lo + (name.len() - last) as u32, hi: at.lo + name.len() as u32, ..at }, sym);
        }
        Some(d)
    }
    fn find_decl(&mut self, name: &str, at: Span) -> Option<Decl> {
        if let Some(d) = self.decls.get(&(at.file, name.to_string())) {
            return Some(*d);
        }
        let mut found: Vec<(String, Decl)> = vec![];
        for (short, f) in self.imports.get(&at.file).cloned().unwrap_or_default() {
            if let Some(d) = self.exported(f, name) {
                if !found.iter().any(|x| x.1 == d) {
                    found.push((short, d));
                }
            }
        }
        if let [(a, _), (b, _), ..] = &found[..] {
            let d = Diag::error("ambiguous", at, format!("`{name}` exists in both `{a}` and `{b}`")).help(format!("say which one: `{a}.{name}`"));
            self.err(d);
        }
        found.first().map(|x| x.1).or_else(|| self.decls.get(&(0, name.to_string())).copied())
    }
    /// `Game.Player`, `shapes.Circle`, or `Color` for the value `Color.Red`.
    pub fn dotted(&mut self, name: &str, at: Span) -> Option<Decl> {
        if let Some(d) = self.decl(name, at) {
            return Some(d);
        }
        let (first, rest) = name.split_once('.')?;
        let file = self.imports.get(&at.file).into_iter().flatten().find(|x| x.0 == first).map(|x| x.1);
        if let Some(f) = file {
            self.refer(Span { hi: at.lo + first.len() as u32, ..at }, Sym::Module(f));
            return self.exported(f, rest);
        }
        let (front, _) = name.rsplit_once('.')?;
        self.decl(front, at).filter(|d| matches!(d, Decl::Adt(a) if self.p.adts[*a].is_enum))
    }
    /// The names in `a.b.c`.
    pub fn joined(e: &ast::Expr) -> Option<String> {
        match &e.kind {
            EK::Name(n) => Some(n.clone()),
            EK::Field { obj, name, safe: false } => Some(format!("{}.{}", Self::joined(obj)?, name.s)),
            _ => None,
        }
    }
    pub fn exported(&self, file: u16, name: &str) -> Option<Decl> {
        let key = (file, name.to_string());
        if self.hidden.contains(&key) { None } else { self.decls.get(&key).copied() }
    }
    /// `shapes.area` where `shapes` is an imported file.
    pub fn module(&self, e: &ast::Expr) -> Option<u16> {
        let EK::Name(n) = &e.kind else { return None };
        if self.lookup(n).is_some() {
            return None;
        }
        self.imports.get(&e.span.file)?.iter().find(|(s, _)| s == n).map(|x| x.1)
    }
    pub fn visible(&self, file: u16, types: bool) -> Vec<&str> {
        let from: Vec<u16> = self.imports.get(&file).into_iter().flatten().map(|x| x.1).chain([file, 0]).collect();
        self.decls
            .iter()
            .filter(|(k, d)| from.contains(&k.0) && matches!(d, Decl::Adt(_) | Decl::Iface(_) | Decl::Alias(_)) == types)
            .map(|(k, _)| k.1.as_str())
            .collect()
    }

    /// Declare every file at once; names are kept apart by the file in their span.
    pub fn declare_all(&mut self, modules: Vec<(u16, ast::Module)>) {
        let mut all = ast::Module::default();
        for (file, m) in modules {
            self.hidden.extend(m.hidden.into_iter().map(|h| (file, h)));
            self.script.extend(m.script.into_iter().map(|n| (file, n)));
            self.p.finals.extend(m.finals);
            self.p.autos.extend(m.autos);
            self.p.nulls.extend(m.nulls);
            all.funs.extend(m.funs);
            all.classes.extend(m.classes);
            all.enums.extend(m.enums);
            all.interfaces.extend(m.interfaces);
            all.globals.extend(m.globals);
            all.aliases.extend(m.aliases);
        }
        self.declare(all);
        self.p.settle_finals();
    }

    /// For an interface with one function to fill in: a class that fills it in
    /// with a lambda, so that `{ x -> x * 2 }` can be used as the interface.
    fn wrapper(i: &ast::Interface) -> Option<ast::Class> {
        let mut open = i.methods.iter().filter(|m| matches!(m.body, ast::FnBody::None));
        let (Some(f), None) = (open.next(), open.next()) else { return None };
        if i.sealed || !i.parents.is_empty() || f.getter || !f.tparams.is_empty() || f.throws.is_some() || f.self_mode != Mode::Read || f.params.iter().any(|p| p.mode != Mode::Read) {
            return None;
        }
        let span = i.name.span;
        let ty = |kind| ast::Type { kind, span };
        let named = |s: &str, args| ty(TypeKind::Named(s.into(), args));
        let name = |s: &str| ast::Name { s: s.into(), span };
        let ex = |kind| ast::Expr { kind, span };
        let ret = f.ret.clone().unwrap_or(named("Unit", vec![]));
        let code = ty(TypeKind::Fn(f.params.iter().map(|p| p.ty.clone()).collect(), Box::new(ret)));
        let code = ast::Field { name: name("code"), ty: Some(code), mutable: false, private: false, protected: false, is_override: false, init: None, many: false };
        let args = f.params.iter().map(|p| ast::Arg { name: None, mode: Mode::Read, span, expr: ex(EK::Name(p.name.s.clone())) }).collect();
        let callee = ex(EK::Field { obj: Box::new(ex(EK::This)), name: name("code"), safe: false });
        let call = ex(EK::Call { callee: Box::new(callee), targs: vec![], args });
        let body = ast::FnBody::Block(ast::Block { stmts: vec![ast::Stmt { kind: SK::Expr(if f.ret.is_some() { ex(EK::Return(Some(Box::new(call)))) } else { call }), span }], span });
        let method = ast::Fun { body, private: false, ..f.clone() };
        let iface = named(&i.name.s, i.tparams.iter().map(|t| named(&t.name.s, vec![])).collect());
        Some(ast::Class {
            name: name(&format!("$with_{}", i.name.s)),
            data: false,
            tparams: i.tparams.clone(),
            ctor: vec![code],
            props: vec![],
            parent: None,
            is_abstract: false,
            is_final: true,
            sealed: false,
            private_ctor: false,
            object: false,
            native: false,
            ifaces: vec![iface],
            helpers: vec![],
            methods: vec![method],
            late: vec![],
            statics: vec![],
        })
    }

    fn declare(&mut self, mut m: ast::Module) {
        // `: Shape by inner`: hand over what the class does not do itself.
        for i in 0..m.classes.len() {
            let mut from: Vec<(ast::Type, Option<ast::Name>)> = m.classes[i].helpers.iter().map(|(t, n)| (t.clone(), Some(n.clone()))).collect();
            if m.classes[i].is_abstract {
                // What an abstract class does not do is left to its children, as in Java.
                from.extend(m.classes[i].ifaces.iter().filter(|t| !m.classes[i].helpers.iter().any(|h| h.0.span == t.span)).map(|t| (t.clone(), None)));
            }
            // Everything the class and its parents have.
            let mut has: HashSet<String> = HashSet::new();
            let mut at = Some(i);
            let mut seen = vec![];
            while let Some(c) = at.filter(|c| !seen.contains(c)) {
                seen.push(c);
                let c = &m.classes[c];
                has.extend(c.methods.iter().map(|f| f.name.s.clone()).chain(c.ctor.iter().chain(&c.props).map(|f| f.name.s.clone())));
                at = c.parent.as_ref().and_then(|p| if let TypeKind::Named(n, _) = &p.0.kind { m.classes.iter().position(|c| c.name.s == *n) } else { None });
            }
            for (t, who) in from {
                let TypeKind::Named(n, given) = &t.kind else { continue };
                let mut todo = vec![(n.clone(), given.clone())];
                while let Some((n, given)) = todo.pop() {
                    let last = |s: &str| s.rsplit('.').next().unwrap().to_string();
                    let Some(d) = m.interfaces.iter().find(|d| d.name.s == n).or_else(|| m.interfaces.iter().find(|d| last(&d.name.s) == last(&n))) else { continue };
                    let known: HashMap<String, ast::Type> = d.tparams.iter().map(|t| t.name.s.clone()).zip(given).collect();
                    todo.extend(d.parents.iter().filter_map(|p| if let TypeKind::Named(n, a) = &p.kind { Some((n.clone(), a.iter().map(|a| a.with(&known)).collect())) } else { None }));
                    let made: Vec<ast::Fun> = d
                        .methods
                        .iter()
                        .filter(|f| !f.private && !m.classes[i].methods.iter().any(|g| g.name.s == f.name.s && g.params.len() == f.params.len()))
                        .filter(|f| who.is_some() || (matches!(f.body, ast::FnBody::None) && !has.contains(&f.name.s)))
                        .map(|f| {
                            let params: Vec<ast::Param> = f.params.iter().map(|p| ast::Param { ty: p.ty.with(&known), ..p.clone() }).collect();
                            let new = ast::Fun { is_override: true, params, ret: f.ret.as_ref().map(|t| t.with(&known)), throws: f.throws.as_ref().map(|t| t.with(&known)), ..f.clone() };
                            let Some(who) = &who else {
                                return ast::Fun { name: ast::Name { s: f.name.s.clone(), span: t.span }, is_abstract: true, body: ast::FnBody::None, ..new };
                            };
                            let span = who.span;
                            let ex = |kind| ast::Expr { kind, span };
                            let mine = ex(EK::Field { obj: Box::new(ex(EK::This)), name: who.clone(), safe: false });
                            let there = ex(EK::Field { obj: Box::new(mine), name: ast::Name { s: f.name.s.clone(), span }, safe: false });
                            let args = f.params.iter().map(|p| ast::Arg { name: None, mode: p.mode, span, expr: ex(EK::Name(p.name.s.clone())) }).collect();
                            let mut call = if f.getter { there } else { ex(EK::Call { callee: Box::new(there), targs: vec![], args }) };
                            if f.throws.is_some() {
                                call = ex(EK::Try(Box::new(call)));
                            }
                            let stmt = SK::Expr(if f.ret.is_some() { ex(EK::Return(Some(Box::new(call)))) } else { call });
                            let body = ast::FnBody::Block(ast::Block { span, stmts: vec![ast::Stmt { span, kind: stmt }] });
                            ast::Fun { name: ast::Name { s: f.name.s.clone(), span }, is_abstract: false, body, ..new }
                        })
                        .collect();
                    m.classes[i].methods.extend(made);
                }
            }
        }
        if !self.in_prelude {
            m.enums.iter_mut().filter(|e| !e.name.s.contains(" or ")).for_each(knows_itself);
        }
        let first_adt = self.p.adts.len();
        for (i, d) in m.interfaces.iter().enumerate() {
            if let Some(c) = Self::wrapper(d) {
                self.wrappers.insert(self.p.ifaces.len() + i, first_adt + m.classes.len());
                m.classes.push(c);
            }
        }
        for (name, is_enum, data) in m
            .classes
            .iter()
            .map(|c| (&c.name, false, c.data))
            .chain(m.enums.iter().map(|e| (&e.name, true, true)))
        {
            let id = self.p.adts.len();
            self.type_name(name, Decl::Adt(id));
            self.p.adts.push(AdtDef {
                name: name.s.rsplit('.').next().unwrap().to_string(),
                family: name.s.split('.').next().unwrap().to_string(),
                span: name.span,
                is_enum,
                data,
                inner: false,
                tparams: vec![],
                variants: vec![],
                methods: vec![],
                ifaces: vec![],
                is_abstract: false,
                is_final: false,
                sealed: false,
                private_ctor: false,
                object: false,
                native: false,
                parent: None,
                parent_args: vec![],
                up_ast: None,
                up: None,
                params: vec![],
                statics: vec![],
                init_locals: vec![],
            });
        }
        let first_iface = self.p.ifaces.len();
        for i in &m.interfaces {
            self.type_name(&i.name, Decl::Iface(self.p.ifaces.len()));
            self.p.ifaces.push(IfaceDef { name: i.name.s.rsplit('.').next().unwrap().to_string(), sealed: i.sealed, span: i.name.span, tparams: vec![], parents: vec![], methods: vec![] });
        }
        for (n, t) in m.aliases {
            self.type_name(&n, Decl::Alias(self.aliases.len()));
            self.aliases.push((n, t));
        }
        for g in m.globals {
            self.type_name(&g.name, Decl::Global(self.globals.len()));
            self.globals.push(g);
        }
        for (i, d) in m.interfaces.iter().enumerate() {
            self.p.ifaces[first_iface + i].tparams = self.declare_tparams(&d.tparams);
        }
        // All type parameters first: field types may mention any class.
        let heads: Vec<_> = m
            .classes
            .iter()
            .map(|c| c.tparams.clone())
            .chain(m.enums.iter().map(|e| e.tparams.clone()))
            .collect();
        for (i, c) in m.classes.iter().enumerate() {
            self.p.adts[first_adt + i].inner = c.ctor.first().is_some_and(|f| f.name.s == "$outer");
        }
        for (i, tps) in heads.iter().enumerate() {
            self.p.adts[first_adt + i].tparams = self.declare_tparams(tps);
        }
        for (i, d) in m.interfaces.iter().enumerate() {
            self.fc.tscope = self.scope_of(&self.p.ifaces[first_iface + i].tparams);
            for t in &d.parents {
                match self.ty(t) {
                    Ty::Iface(p, _) if self.p.iface_all(p, &[]).iter().any(|x| x.0 == first_iface + i) => {
                        self.err(Diag::error("inheritance", t.span, format!("`{}` would build on itself", d.name.s)).help("remove one of the parents"));
                    }
                    Ty::Iface(p, args) => self.p.ifaces[first_iface + i].parents.push((p, args)),
                    Ty::Error => {}
                    other => {
                        let d = Diag::error("not-an-interface", t.span, format!("`{}` is not an interface", self.show(&other))).help("an interface can only build on other interfaces");
                        self.err(d);
                    }
                }
            }
            self.fc.tscope.clear();
        }
        for (i, d) in m.interfaces.into_iter().enumerate() {
            let tps = self.p.ifaces[first_iface + i].tparams.clone();
            self.fc.tscope = self.scope_of(&tps);
            for f in d.methods {
                let id = self.declare_fn(f, Owner::Iface(first_iface + i), tps.clone());
                let others = self.p.ifaces[first_iface + i].methods.clone();
                self.tell_apart(id, &others);
                self.p.ifaces[first_iface + i].methods.push(id);
            }
            self.fc.tscope.clear();
        }
        for (i, c) in m.classes.iter().enumerate() {
            let a = &mut self.p.adts[first_adt + i];
            (a.is_abstract, a.is_final, a.sealed, a.private_ctor, a.object, a.native) = (c.is_abstract, c.is_final, c.sealed, c.private_ctor, c.object, c.native);
            for (g, private, protected) in &c.statics {
                let old = self.p.adts[first_adt + i].statics.iter().find(|s| s.0 == g.name.s).map(|s| self.globals[s.1].name.span);
                if let Some(old) = old {
                    self.duplicate(&g.name, old);
                }
                self.p.adts[first_adt + i].statics.push((g.name.s.clone(), self.globals.len(), *private, *protected));
                self.global_owner.insert(self.globals.len(), first_adt + i);
                if g.changes {
                    self.loose_names.insert(g.name.s.clone());
                }
                self.globals.push(g.clone());
            }
            self.declare_parent(first_adt + i, c);
        }
        let mut id = first_adt;
        let mut bodies = vec![];
        for c in m.classes {
            let ctor = c.ctor.len();
            let v = vec![(c.name.s.rsplit('.').next().unwrap().to_string(), c.ctor.into_iter().chain(c.props).collect::<Vec<_>>(), ctor)];
            bodies.push((id, v, c.ifaces, c.methods, c.late));
            id += 1;
        }
        for e in m.enums {
            let v = e.variants.into_iter().map(|v| (v.name.s, v.fields.clone(), v.fields.len())).collect();
            bodies.push((id, v, e.ifaces, e.methods, vec![]));
            id += 1;
        }
        // Parents before children, which start as a copy of them.
        bodies.sort_by_key(|b| std::iter::successors(Some(b.0), |a| self.p.adts[*a].parent).count());
        for (id, variants, ifaces, methods, late) in bodies {
            self.fc.tscope = self.scope_of(&self.p.adts[id].tparams);
            let mut vs: Vec<VariantDef> = vec![];
            // Fields that say `override`.
            let mut replaced: Vec<ast::Name> = vec![];
            for (name, fields, ctor) in variants {
                if vs.iter().any(|v| v.name == name) {
                    let span = self.p.adts[id].span;
                    self.err(Diag::error("duplicate", span, format!("variant `{name}` is declared twice")));
                }
                let mut fs: Vec<FieldDef> = vec![];
                if let Some(p) = self.p.adts[id].parent {
                    let own = self.p.adts[id].parent_args.clone();
                    let p = &self.p.adts[p];
                    fs.extend(p.variants[0].fields.iter().map(|f| FieldDef { ty: f.ty.subst(&p.tparams, &own), init: None, default: None, ..f.clone() }));
                }
                for (at, f) in fields.into_iter().enumerate() {
                    if !self.p.adts[id].is_enum && at < ctor {
                        let ty = self.ty(f.ty.as_ref().unwrap());
                        if let Some(old) = self.p.adts[id].params.iter().position(|p| p.name == f.name.s) {
                            let span = fs[old.min(fs.len() - 1)].span;
                            self.duplicate(&f.name, span);
                        }
                        self.p.adts[id].params.push(ParamDef { name: f.name.s.clone(), span: f.name.span, ty, mode: Mode::Own, default: f.init.clone(), many: f.many });
                        // Only needed to make the object
                        if f.name.s.starts_with(crate::parser::GIVEN) {
                            continue;
                        }
                        // `class Dog(name: String) : Animal(name)` has one `name`, the inherited one.
                        if fs.iter().any(|o| o.name == f.name.s && o.from != id) {
                            continue;
                        }
                    }
                    if let Some(old) = fs.iter().find(|o| o.name == f.name.s) {
                        let span = old.span;
                        self.duplicate(&f.name, span);
                    }
                    let mut ty = self.ty(f.ty.as_ref().unwrap());
                    let held = !self.p.adts[id].is_enum && at >= ctor && f.init.is_none();
                    if held {
                        ty = Ty::Nullable(Box::new(ty));
                    }
                    if f.is_override {
                        replaced.push(f.name.clone());
                    }
                    let fs_name = f.name.s.clone();
                    fs.push(FieldDef {
                        name: f.name.s,
                        span: f.name.span,
                        ty,
                        mutable: f.mutable,
                        private: f.private,
                        protected: f.protected,
                        boxed: false,
                        late: late.contains(&fs_name),
                        held,
                        default: if held { Some(ast::Expr { kind: EK::Null, span: f.name.span }) } else { f.init },
                        init: None,
                        from: id,
                        local: None,
                    });
                }
                vs.push(VariantDef { name, fields: fs });
            }
            self.p.adts[id].variants = vs;
            let mut ordered = None;
            for t in ifaces {
                if matches!(&t.kind, TypeKind::Named(n, _) if n == "Comparable") {
                    ordered = Some(t.span);
                    continue;
                }
                // Every class with a `close` can be used in `try (...)`.
                if matches!(&t.kind, TypeKind::Named(n, _) if matches!(n.as_str(), "Closeable" | "AutoCloseable") && self.decl(n, t.span).is_none()) {
                    continue;
                }
                match self.ty(&t) {
                    // `implements Runnable`: an object that can stand for a function
                    Ty::Fn(..) if matches!(&t.kind, TypeKind::Named(..)) => drop(self.stands.insert(id)),
                    Ty::Iface(i, args) => {
                        if self.p.ifaces[i].sealed && self.p.ifaces[i].span.file != t.span.file {
                            let d = Diag::error("inheritance", t.span, format!("`{}` is sealed, so only classes in its own file can use it", self.p.ifaces[i].name));
                            self.err(d);
                        }
                        for x in self.p.iface_all(i, &args) {
                            if !self.p.adts[id].ifaces.iter().any(|y| y.0 == x.0) {
                                self.p.adts[id].ifaces.push(x);
                            }
                        }
                    }
                    Ty::Error => {}
                    other => {
                        let mut d = Diag::error("not-an-interface", t.span, format!("`{}` is not an interface", self.show(&other)));
                        if let Ty::Adt(a, _) = other {
                            if !self.p.adts[a].is_enum {
                                let needs: Vec<&str> = self.p.adts[a].params.iter().map(|p| p.name.as_str()).collect();
                                d = d.help(format!("to make it the parent class, write `{}({})`", self.p.adts[a].name, needs.join(", ")));
                            }
                        }
                        self.err(d);
                    }
                }
            }
            let tparams = self.p.adts[id].tparams.clone();
            let mut fids = vec![];
            for f in methods {
                if f.name.s.starts_with("$set_") {
                    self.setters.insert(f.name.s.clone());
                }
                fids.push(self.declare_fn(f, Owner::Adt(id), tparams.clone()));
            }
            self.method_keys(id, &fids);
            for fid in fids {
                let name = self.p.fns[fid].name.clone();
                let old = self.p.adts[id].methods.iter().find(|m| self.p.fns[**m].name == name).copied();
                if let Some(old) = old {
                    let n = ast::Name { s: name, span: self.p.fns[fid].span };
                    self.duplicate(&n, self.p.fns[old].span);
                }
                self.p.adts[id].methods.push(fid);
                let (f, a) = (&self.p.fns[fid], &self.p.adts[id]);
                let clash = a.variants.iter().filter(|_| !a.is_enum).flat_map(|v| &v.fields).find(|x| x.name == f.name && f.getter);
                if let Some(x) = clash {
                    let n = ast::Name { s: f.name.clone(), span: f.span };
                    self.duplicate(&n, x.span);
                }
            }
            self.provide(id, &replaced);
            self.inherit(id);
            let has = self.p.adts[id].methods.iter().any(|m| self.p.fns[*m].name == "compareTo");
            if let (Some(span), false) = (ordered, has) {
                let d = Diag::error("missing-method", span, format!("`{}` does not say how to compare itself yet", self.p.adts[id].name))
                    .help(format!("add `function compareTo(other: {}): Int`, which is below zero when this one comes first", self.p.adts[id].name));
                self.err(d);
            }
            self.fc.tscope.clear();
        }
        for f in m.funs {
            let name = f.name.clone();
            let is_ext = f.recv.is_some();
            let id = self.declare_fn(f, if is_ext { Owner::Ext } else { Owner::None }, vec![]);
            if is_ext {
                self.exts.entry(name.s).or_default().push(id);
                continue;
            }
            // `function area(r: Float)` next to `function area(w: Float, h: Float)`
            let old = match self.decls.get(&(name.span.file, name.s.clone())) {
                Some(Decl::Fn(old)) if !self.in_prelude => Some(*old),
                _ => None,
            };
            if let Some(old) = old {
                let others = self.over.get(&old).cloned().unwrap_or(vec![old]);
                if self.tell_apart(id, &others) {
                    self.over.entry(old).or_insert(vec![old]).push(id);
                    continue;
                }
            }
            self.type_name(&name, Decl::Fn(id));
        }
    }

    /// `: Animal(name)` after a class name.
    fn declare_parent(&mut self, id: AdtId, c: &ast::Class) {
        let Some((t, args)) = &c.parent else { return };
        self.fc.tscope = self.scope_of(&self.p.adts[id].tparams);
        let ty = self.ty(t);
        self.fc.tscope.clear();
        let shown = self.show(&ty);
        if matches!(&t.kind, TypeKind::Named(n, _) if n == "Thread") && matches!(&ty, Ty::Adt(p, _) if own_file(self.p.adts[*p].span.file, self)) {
            self.err(Diag::error("inheritance", t.span, "a `Thread` runs a function; it is no parent class").help("write `new Thread(() -> { ... })`, or let the class `implements Runnable` and hand it over: `new Thread(new Worker())`"));
            return;
        }
        let bad = match &ty {
            Ty::Error => return,
            Ty::Iface(..) => Some((format!("`{shown}` is an interface, so there is nothing to construct"), "leave out the parentheses")),
            Ty::Adt(p, _) if self.p.adts[*p].is_enum => Some((format!("`{shown}` is an enum, so it cannot be a parent"), "make it a class")),
            Ty::Adt(p, _) if self.p.adts[*p].data || c.data => {
                Some(("a `data class` cannot have a parent or children".to_string(), "leave out `data`"))
            }
            Ty::Adt(p, _) if self.p.adts[*p].is_final => Some((format!("`{shown}` is `final`, so it cannot have child classes"), "remove `final` there, or hold one in a field instead")),
            Ty::Adt(p, _) if self.p.adts[*p].sealed && self.p.adts[*p].span.file != t.span.file => {
                Some((format!("`{shown}` is sealed, so all its child classes are in its own file"), "move this class there, or make the parent `abstract`"))
            }
            Ty::Adt(p, _) if self.p.descends(*p, id) => Some((format!("`{}` would be its own parent", c.name.s), "remove one of the parents")),
            Ty::Adt(p, targs) => {
                let bound = |t: usize| (self.p.tparams[t].comparable, self.p.tparams[t].hashable, self.p.tparams[t].ifaces.len());
                let from = &self.p.adts[*p].tparams;
                let passed = |t: &usize| targs.iter().position(|x| *x == Ty::Param(*t)).map(|i| bound(from[i]) == bound(*t));
                let all: Vec<_> = self.p.adts[id].tparams.iter().map(passed).collect();
                if all.contains(&None) {
                    Some(("a child class has to hand all its type parameters to its parent".to_string(), "for example `class SortedBox<T> : Box<T>()`, or fill in a type: `class Names : Box<String>()`"))
                } else if all.contains(&Some(false)) {
                    Some(("the type parameters of a child class need the same bounds as those of its parent".to_string(), "write the same `<T: ...>` in both classes"))
                } else {
                    None
                }
            }
            _ => Some((format!("`{shown}` cannot be a parent"), "only classes can")),
        };
        if let Some((what, help)) = bad {
            self.err(Diag::error("inheritance", t.span, what).help(help));
        } else if let Ty::Adt(p, targs) = ty {
            self.p.adts[id].parent = Some(p);
            self.p.adts[id].parent_args = targs;
            self.p.adts[id].up_ast = Some((t.span, args.clone()));
        }
    }

    /// Where an interface or parent class asks for `val name`, a field will do.
    fn provide(&mut self, id: AdtId, replaced: &[ast::Name]) {
        if self.p.adts[id].is_enum {
            return;
        }
        let asked = |cx: &Self, ms: &[FnId]| ms.iter().map(|m| &cx.p.fns[*m]).filter(|f| f.getter).map(|f| f.name.clone()).collect::<Vec<_>>();
        let a = &self.p.adts[id];
        let above = a.parent.map_or(vec![], |p| self.p.adts[p].methods.clone());
        let from_ifaces = asked(self, &a.ifaces.iter().flat_map(|i| self.p.ifaces[i.0].methods.clone()).collect::<Vec<_>>());
        // `record Dog(String name) implements Pet` has the `name()` that `Pet` asks for.
        let (mut from_ifaces, mut plain) = (from_ifaces, vec![]);
        if self.p.adts[id].data {
            for m in self.p.adts[id].ifaces.iter().flat_map(|i| &self.p.ifaces[i.0].methods) {
                let f = &self.p.fns[*m];
                if f.params.is_empty() && !f.is_static && f.ast.as_ref().is_some_and(|a| matches!(a.body, ast::FnBody::None)) && !from_ifaces.contains(&f.name) {
                    from_ifaces.push(f.name.clone());
                    plain.push(f.name.clone());
                }
            }
        }
        // What the interface or the parent marks with `mutate` needs no second `mutate`.
        let changing: Vec<String> = above.iter().chain(self.p.adts[id].ifaces.iter().flat_map(|i| &self.p.ifaces[i.0].methods)).filter(|m| self.p.fns[**m].self_mode == Mode::Mut).map(|m| self.p.fns[*m].name.clone()).collect();
        for m in self.p.adts[id].methods.clone() {
            let f = &mut self.p.fns[m];
            if f.owner == Owner::Adt(id) && f.self_mode == Mode::Read && !f.is_static && changing.contains(&f.name) {
                f.self_mode = Mode::Mut;
                if let Some(a) = &mut f.ast {
                    a.self_mode = Mode::Mut;
                }
            }
        }
        let from_parent = asked(self, &above);
        for n in from_parent.iter().chain(from_ifaces.iter().filter(|n| !from_parent.contains(n))) {
            let a = &self.p.adts[id];
            let Some(f) = a.variants[0].fields.iter().find(|f| f.name == *n && !f.private) else { continue };
            if a.methods.iter().any(|m| self.p.fns[*m].name == *n) || (from_parent.contains(n) && f.from != id) {
                continue;
            }
            let span = f.span;
            let name = ast::Name { s: n.clone(), span };
            let ex = |kind| ast::Expr { kind, span };
            let field = ex(EK::Field { obj: Box::new(ex(EK::This)), name: name.clone(), safe: false });
            let copy = ex(EK::Field { obj: Box::new(field), name: ast::Name { s: "clone".into(), span }, safe: false });
            let body = ast::FnBody::Expr(ex(EK::Call { callee: Box::new(copy), targs: vec![], args: vec![] }));
            let getter = !plain.contains(n);
            let f = ast::Fun { getter, is_override: true, ..ast::Fun::new(name, body) };
            let tps = self.p.adts[id].tparams.clone();
            let fid = self.declare_fn(f, Owner::Adt(id), tps);
            self.p.adts[id].methods.push(fid);
        }
        // `Greeter.super.greet()`: this class keeps a version of its own of what the interface does.
        let asks = |cx: &Self| cx.p.adts[id].methods.iter().any(|m| cx.p.fns[*m].ast.as_ref().is_some_and(|f| format!("{:?}", f.body).contains("Name(\"super\")")));
        if self.p.adts[id].parent.is_none() && !self.p.adts[id].ifaces.is_empty() && asks(self) {
            let ifaces = self.p.adts[id].ifaces.clone();
            for m in ifaces.iter().flat_map(|i| self.p.iface_methods(i.0)).collect::<Vec<_>>() {
                let old = &self.p.fns[m];
                let Some(f) = old.ast.clone().filter(|f| !matches!(f.body, ast::FnBody::None) && !f.is_static) else { continue };
                let name = ast::Name { s: format!("$up${}", base(&old.name)), span: f.name.span };
                if self.p.adts[id].methods.iter().any(|m| self.p.fns[*m].name == name.s) {
                    continue;
                }
                let tps = self.p.adts[id].tparams.clone();
                let fid = self.declare_fn(ast::Fun { name, private: true, is_override: false, ..f.clone() }, Owner::Adt(id), tps);
                self.p.adts[id].methods.push(fid);
            }
        }
        for n in replaced {
            if !from_parent.contains(&n.s) && !from_ifaces.contains(&n.s) {
                self.err(Diag::error("needless-override", n.span, format!("there is no `{}` to override", n.s)).help("remove `override`"));
            }
        }
    }

    /// Take over the methods and interfaces of the parent class.
    fn inherit(&mut self, id: AdtId) {
        let own = self.p.adts[id].methods.clone();
        for m in &own {
            let f = &self.p.fns[*m];
            if f.ast.as_ref().unwrap().is_abstract && !self.p.adts[id].is_abstract {
                let d = Diag::error("abstract", f.span, format!("`{}` is abstract, but its class is not", f.name))
                    .help(format!("write `abstract class {}`", self.p.adts[id].name));
                self.err(d);
            }
        }
        let Some(p) = self.p.adts[id].parent else { return };
        for m in self.p.adts[p].methods.clone() {
            let old = &self.p.fns[m];
            let (name, span, unfinished) = (old.name.clone(), old.span, old.ast.as_ref().unwrap().is_abstract);
            if old.is_static || name == "$init" {
                continue;
            }
            let Some(new) = own.iter().copied().find(|o| self.p.fns[*o].name == name) else {
                if unfinished && !self.p.adts[id].is_abstract {
                    let d = Diag::error("missing-method", self.p.adts[id].span, format!("`{}` does not have its own `{name}` yet", self.p.adts[id].name))
                        .note(span, "every child class needs one")
                        .help(format!("write `override function {name}(...)`"));
                    self.err(d);
                }
                self.p.adts[id].methods.push(m);
                continue;
            };
            let f = &self.p.fns[new];
            if self.p.fns[m].private {
                continue;
            }
            if self.p.fns[m].ast.as_ref().unwrap().is_final {
                let d = Diag::error("inheritance", f.span, format!("`{name}` is `final`, so a child class cannot replace it")).note(span, "declared here");
                self.err(d);
            } else if !f.ast.as_ref().unwrap().is_override && !self.p.fns[m].ast.as_ref().unwrap().is_abstract {
                let d = Diag::error("needs-override", f.span, format!("`{}` already has a function called `{name}`", self.p.adts[p].name))
                    .note(span, "this one")
                    .help("write `override` in front to replace it, or pick another name");
                self.err(d);
            } else if f.is_static || f.private {
                self.err(Diag::error("signature", f.span, format!("`{name}` replaces a public function, so it cannot be `private` or `static`")));
            }
        }
        let own = self.p.adts[id].parent_args.clone();
        let tps = self.p.adts[p].tparams.clone();
        for (i, args) in self.p.adts[p].ifaces.clone() {
            if !self.p.adts[id].ifaces.iter().any(|x| x.0 == i) {
                self.p.adts[id].ifaces.push((i, args.iter().map(|t| t.subst(&tps, &own)).collect()));
            }
        }
    }

    /// Overriding functions must look like the ones they replace.
    fn check_overrides(&mut self, id: AdtId) {
        let methods = self.p.adts[id].methods.clone();
        for m in methods {
            let f = &self.p.fns[m];
            if f.owner != Owner::Adt(id) || !f.ast.as_ref().unwrap().is_override {
                continue;
            }
            let (name, span) = (f.name.clone(), f.span);
            let above = |a: AdtId| self.p.adts[a].methods.iter().copied().find(|x| self.p.fns[*x].name == name && !self.p.fns[*x].private);
            let Some(old) = self.p.adts[id].parent.and_then(above) else {
                // What every class can say about itself.
                if matches!(name.as_str(), "toString" | "equals" | "hashCode" | "compareTo" | "close") || self.stands.contains(&id) && STANDS.contains(&name.as_str()) {
                    continue;
                }
                let known = self.p.adts[id].ifaces.iter().any(|(i, _)| self.p.ifaces[*i].methods.iter().any(|x| self.p.fns[*x].name == name));
                if !known {
                    let mut names: Vec<&str> = vec![];
                    if let Some(p) = self.p.adts[id].parent {
                        names.extend(self.p.adts[p].methods.iter().map(|x| self.p.fns[*x].name.as_str()));
                    }
                    let mut d = Diag::error("needless-override", span, format!("there is no `{name}` to override"));
                    d = match suggest(&name, names.into_iter()) {
                        Some(s) => d.help(format!("did you mean `{s}`?")),
                        None => {
                            let has: Vec<String> = self.p.adts[id].parent.iter().flat_map(|p| &self.p.adts[*p].methods).map(|m| format!("`{}`", self.p.fns[*m].name)).collect();
                            if has.is_empty() || has.len() > 6 { d.help("remove `override`") } else { d.help(format!("the parent class has: {}", has.join(", "))) }
                        }
                    };
                    self.err(d);
                }
                continue;
            };
            let new_ret = self.ensure_ret(m, span);
            let old_ret = self.ensure_ret(old, self.p.fns[old].span);
            let (a, b) = (&self.p.fns[m], &self.p.fns[old]);
            let Owner::Adt(from) = b.owner else { continue };
            let (mine, theirs) = (self.p.adts[id].tparams.len(), self.p.adts[from].tparams.len());
            let same_count = a.tparams.len() - mine == b.tparams.len() - theirs;
            let mut own = self.p.up_args(id, &self.p.own_args(id), from);
            own.extend(a.tparams[mine..].iter().map(|t| Ty::Param(*t)));
            let of = |t: &Ty| if same_count { self.zonk(t).subst(&b.tparams, &own) } else { Ty::Error };
            let (new_ret, old_ret) = (self.zonk(&new_ret), of(&old_ret));
            // A more precise class is a fine result.
            let ret_ok = new_ret == old_ret || matches!((&new_ret, &old_ret), (Ty::Adt(x, _), Ty::Adt(y, _)) if self.p.descends(*x, *y));
            let same = same_count
                && ret_ok
                && a.self_mode == b.self_mode
                && a.params.len() == b.params.len()
                && a.params.iter().zip(&b.params).all(|(x, y)| x.mode == y.mode && self.zonk(&x.ty) == of(&y.ty))
                && a.throws.as_ref().map(|t| self.zonk(t)) == b.throws.as_ref().map(of);
            if !same {
                let d = Diag::error("signature", span, format!("`{name}` does not match the function it overrides"))
                    .note(b.span, "parameters, result, `throws` and `mutate` must be the same as here");
                self.err(d);
            }
        }
    }

    /// Do two functions of one class, or of a class and one above it, take the same things?
    fn same_params(&self, id: AdtId, new: FnId, old: FnId) -> bool {
        let (a, b) = (&self.p.fns[new], &self.p.fns[old]);
        let (mut own, outer) = match b.owner {
            Owner::Adt(from) => (self.p.up_args(id, &self.p.own_args(id), from), self.p.adts[from].tparams.len()),
            Owner::Iface(i) => (self.p.adts[id].ifaces.iter().find(|x| x.0 == i).map_or(vec![], |x| x.1.clone()), self.p.ifaces[i].tparams.len()),
            _ => return false,
        };
        let mine = &a.tparams[self.p.adts[id].tparams.len()..];
        own.extend(mine.iter().map(|t| Ty::Param(*t)));
        b.tparams.len() - outer == mine.len() && a.params.len() == b.params.len() && a.params.iter().zip(&b.params).all(|(x, y)| x.ty == y.ty.subst(&b.tparams, &own))
    }

    /// `name(Int, String)`, for functions that share a name.
    fn long_name(&self, f: FnId) -> String {
        let f = &self.p.fns[f];
        let ps: Vec<String> = f.params.iter().map(|p| self.show(&p.ty)).collect();
        format!("{}({})", base(&f.name), ps.join(", "))
    }

    /// Give a function another name than the `others` with the same one. False
    /// if it takes the same things as one of them.
    fn tell_apart(&mut self, id: FnId, others: &[FnId]) -> bool {
        let f = &self.p.fns[id];
        let same: Vec<FnId> = others.iter().copied().filter(|o| base(&self.p.fns[*o].name) == f.name).collect();
        if same.is_empty() {
            return true;
        }
        let long = self.long_name(id);
        if f.getter || same.iter().any(|o| self.long_name(*o) == long || self.p.fns[*o].getter) {
            return false;
        }
        self.p.fns[id].name = long;
        true
    }

    /// Name the functions of a class so that each one matches what it replaces.
    fn method_keys(&mut self, id: AdtId, fids: &[FnId]) {
        let a = &self.p.adts[id];
        let above: Vec<FnId> = a.parent.map_or(vec![], |p| self.p.adts[p].methods.iter().copied().filter(|m| !self.p.fns[*m].private).collect());
        let asked: Vec<FnId> = a.ifaces.iter().flat_map(|i| self.p.ifaces[i.0].methods.clone()).filter(|m| !above.iter().any(|o| self.p.fns[*o].name == self.p.fns[*m].name)).collect();
        let mut taken: HashSet<FnId> = HashSet::new();
        let mut left = vec![];
        for f in fids {
            let hit = above.iter().chain(&asked).copied().find(|o| base(&self.p.fns[*o].name) == self.p.fns[*f].name && !taken.contains(o) && self.same_params(id, *f, *o));
            match hit {
                Some(o) => {
                    taken.insert(o);
                    self.p.fns[*f].name = self.p.fns[o].name.clone();
                }
                None => left.push(*f),
            }
        }
        for f in left {
            let name = self.p.fns[f].name.clone();
            let is_override = self.p.fns[f].ast.as_ref().unwrap().is_override;
            // A function that was probably meant to be this one.
            let meant = above.iter().chain(&asked).copied().find(|o| {
                let old = &self.p.fns[*o];
                base(&old.name) == name && !taken.contains(o) && (is_override || old.getter || old.ast.as_ref().unwrap().is_abstract || asked.contains(o))
            });
            if let Some(o) = meant {
                taken.insert(o);
                self.p.fns[f].name = self.p.fns[o].name.clone();
                continue;
            }
            let others: Vec<FnId> = fids.iter().copied().filter(|o| *o < f).chain(above.iter().copied()).collect();
            self.tell_apart(f, &others);
        }
    }

    fn duplicate(&mut self, n: &ast::Name, old: Span) {
        self.err(Diag::error("duplicate", n.span, format!("`{}` is declared twice", n.s)).note(old, "first declared here"));
    }

    fn type_name(&mut self, n: &ast::Name, t: Decl) {
        let file = if self.in_prelude { 0 } else { n.span.file };
        let old = match self.decls.insert((file, n.s.clone()), t) {
            Some(Decl::Adt(i)) => self.p.adts[i].span,
            Some(Decl::Iface(i)) => self.p.ifaces[i].span,
            Some(Decl::Fn(i)) => self.p.fns[i].span,
            Some(Decl::Global(i)) => self.globals[i].name.span,
            Some(Decl::Alias(i)) => self.aliases[i].0.span,
            None => return,
        };
        self.duplicate(n, old);
    }

    fn scope_of(&self, tparams: &[usize]) -> Vec<(String, Ty)> {
        tparams.iter().map(|t| (self.p.tparams[*t].name.clone(), Ty::Param(*t))).collect()
    }

    fn declare_tparams(&mut self, tps: &[ast::TParam]) -> Vec<usize> {
        let mut ids = vec![];
        for t in tps {
            let mut d = TParamDef { name: t.name.s.clone(), span: t.name.span, comparable: false, hashable: false, ifaces: vec![] };
            for b in &t.bounds {
                match &b.kind {
                    TypeKind::Named(n, _) if n == "Comparable" => d.comparable = true,
                    TypeKind::Named(n, _) if n == "Hashable" => d.hashable = true,
                    _ => match self.ty(b) {
                        Ty::Iface(i, args) => d.ifaces.push((i, args)),
                        Ty::Error => {}
                        _ => self.err(Diag::error("not-an-interface", b.span, "a bound must be an interface, `Comparable` or `Hashable`")),
                    },
                }
            }
            ids.push(self.p.tparams.len());
            self.p.tparams.push(d);
        }
        ids
    }

    fn declare_fn(&mut self, f: ast::Fun, owner: Owner, outer: Vec<usize>) -> FnId {
        let depth = self.fc.tscope.len();
        let mut tparams = outer;
        let own = self.declare_tparams(&f.tparams);
        self.fc.tscope.extend(self.scope_of(&own));
        tparams.extend(own);
        let recv = f.recv.as_ref().map(|t| self.ty(t));
        let mut params: Vec<ParamDef> = vec![];
        for p in &f.params {
            if params.iter().any(|o| o.name == p.name.s) {
                self.duplicate(&p.name, p.name.span);
            }
            let ty = self.ty(&p.ty);
            params.push(ParamDef { name: p.name.s.clone(), span: p.name.span, ty, mode: p.mode, default: p.default.clone(), many: p.many });
        }
        let ret = match (&f.ret, &f.body) {
            (Some(t), _) => Some(self.ty(t)),
            (None, ast::FnBody::Expr(_)) => None,
            _ => Some(Ty::Unit),
        };
        let mut throws = f.throws.as_ref().map(|t| self.ty(t));
        if f.name.s == "main" && f.name.span.hi - f.name.span.lo != 4 {
            // Script files: whatever fails, fails the program.
            throws = Some(self.fresh());
        }
        if f.name.s.starts_with("test ") {
            // An error that nobody catches: the test is not passed.
            throws = Some(self.fresh());
        }
        self.fc.tscope.truncate(depth);
        let runtime = self.in_prelude.then(|| {
            let prefix = match &recv {
                None => "fn",
                Some(Ty::List(_)) => "list",
                Some(Ty::Map(..)) => "map",
                Some(Ty::Set(_)) => "set",
                Some(Ty::Str) => "str",
                Some(Ty::Int) => "int",
                Some(Ty::Float) => "float",
                Some(Ty::Char) => "char",
                Some(Ty::Range) => "range",
                Some(Ty::Handle(Handle::Shared, _)) => "shared",
                Some(Ty::Handle(Handle::Task, _)) => "task",
                Some(Ty::Handle(Handle::Channel, _)) => "channel",
                _ => "any",
            };
            // In the prelude, `private` marks functions that need the caller's line.
            (format!("{prefix}_{}", f.name.s), f.private)
        });
        if f.is_abstract && !matches!(f.body, ast::FnBody::None) {
            self.err(Diag::error("abstract", f.name.span, format!("`{}` is abstract, so it cannot have a body", f.name.s)).help("remove `abstract`, or the body"));
        }
        if f.native && (!tparams.is_empty() || recv.is_some()) {
            self.err(Diag::error("native", f.name.span, "a `native` function cannot have type parameters or extend a type").help("make a plain native function, and call it from one written in Xoco"));
        }
        if runtime.is_none() && !f.native && !f.is_abstract && matches!(f.body, ast::FnBody::None) && !matches!(owner, Owner::Iface(_)) {
            self.err(Diag::error("missing-body", f.name.span, format!("`{}` has no body", f.name.s)).help("add `{ ... }` or `= ...`"));
        }
        if matches!(owner, Owner::Iface(_)) {
            let bad = if f.self_mode == Mode::Own || f.is_static {
                Some("interface methods cannot be `own` or `static`")
            } else {
                None
            };
            if let Some(b) = bad {
                self.err(Diag::error("interface-method", f.name.span, b));
            }
        }
        self.state.push(if runtime.is_some() { 2 } else { 0 });
        self.p.fns.push(FnDef {
            name: f.name.s.clone(),
            span: f.name.span,
            owner,
            is_static: f.is_static,
            private: f.private && runtime.is_none(),
            protected: f.protected,
            getter: f.getter,
            self_mode: f.self_mode,
            recv,
            tparams,
            params,
            ret,
            throws,
            runtime,
            ast: Some(f),
            this: None,
            locals: vec![],
            body: None,
        });
        self.p.fns.len() - 1
    }

    /// Check every body, then settle all inferred types.
    pub fn check_all(&mut self) {
        self.mark_boxed();
        for id in 0..self.p.adts.len() {
            self.check_ifaces(id);
            self.check_overrides(id);
            self.check_inits(id);
        }
        // Checking one function can add the functions inside it.
        let mut id = 0;
        while id < self.p.fns.len() {
            self.check_fn(id);
            id += 1;
        }
        for i in 0..self.aliases.len() {
            self.alias(i);
        }
        for i in 0..self.globals.len() {
            let span = self.globals[i].name.span;
            self.global(i, span);
        }
        let main = match self.decls.get(&(1, "main".to_string())) {
            Some(Decl::Fn(m)) => Some(m),
            _ => None,
        };
        match main {
            Some(m) if self.p.fns[*m].params.is_empty() && self.p.fns[*m].ret == Some(Ty::Unit) => {}
            Some(m) => {
                let span = self.p.fns[*m].span;
                self.err(Diag::error("main", span, "`main` takes no parameters and returns nothing").help("use `args()` to read the command line"));
            }
            None if self.diags.iter().any(|d| d.sev == crate::diag::Severity::Error) => {}
            None => self.err(Diag::error("main", Span { file: 1, lo: 0, hi: 1 }, "there is no `main` function").help("add `function main() { ... }`, or write statements at the top level")),
        }
        self.finish();
    }

    /// Fields that contain their own type need a heap box.
    fn mark_boxed(&mut self) {
        fn parts(t: &Ty, out: &mut Vec<AdtId>) {
            match t {
                Ty::Nullable(t) => parts(t, out),
                Ty::Tuple(ts) => ts.iter().for_each(|t| parts(t, out)),
                Ty::Adt(id, ts) => {
                    out.push(*id);
                    ts.iter().for_each(|t| parts(t, out));
                }
                _ => {}
            }
        }
        let n = self.p.adts.len();
        for id in 0..n {
            for v in 0..self.p.adts[id].variants.len() {
                for f in 0..self.p.adts[id].variants[v].fields.len() {
                    let mut todo = vec![];
                    parts(&self.p.adts[id].variants[v].fields[f].ty, &mut todo);
                    let mut seen = HashSet::new();
                    while let Some(a) = todo.pop() {
                        let a = self.p.top(a);
                        if seen.insert(a) {
                            for v in self.p.below(a).into_iter().flat_map(|a| &self.p.adts[a].variants) {
                                v.fields.iter().filter(|f| !f.boxed).for_each(|f| parts(&f.ty, &mut todo));
                            }
                        }
                    }
                    if seen.contains(&self.p.top(id)) {
                        let a = &self.p.adts[id];
                        let field = &a.variants[v].fields[f];
                        if !a.is_enum && field.from == id && matches!(field.ty, Ty::Adt(i, _) if self.p.descends(i, id)) {
                            let d = Diag::error("infinite-type", field.span, format!("every `{}` would contain another `{}`, forever", a.name, a.name))
                                .help(format!("make it nullable: `{}: {}?`", field.name, a.name));
                            self.err(d);
                        }
                        for a in self.p.below(id) {
                            self.p.adts[a].variants[v].fields[f].boxed = true;
                        }
                    }
                }
            }
        }
    }

    fn check_ifaces(&mut self, id: AdtId) {
        for (i, iargs) in self.p.adts[id].ifaces.clone() {
            let itps = self.p.ifaces[i].tparams.clone();
            for m in self.p.ifaces[i].methods.clone() {
                let want = &self.p.fns[m];
                let name = want.name.clone();
                let has_default = !matches!(want.ast.as_ref().unwrap().body, ast::FnBody::None);
                let found = self.p.adts[id].methods.iter().copied().find(|f| self.p.fns[*f].name == name);
                let Some(f) = found else {
                    if !has_default {
                        let d = Diag::error(
                            "missing-method",
                            self.p.adts[id].span,
                            format!("{} does not implement `{name}` from `{}`", if self.p.adts[id].name.contains('$') { "this object".into() } else { format!("`{}`", self.p.adts[id].name) }, self.p.ifaces[i].name),
                        )
                        .note(self.p.fns[m].span, "required here");
                        let f = &self.p.fns[m];
                        let d = match &f.ret {
                            Some(t) if f.getter => d.help(format!("add `val {name}: {}`", self.show(&t.subst(&itps, &iargs)))),
                            _ => d,
                        };
                        self.err(d);
                    }
                    continue;
                };
                self.ensure_ret(f, self.p.fns[f].span);
                self.ensure_ret(m, self.p.fns[m].span);
                let (a, b) = (&self.p.fns[f], &self.p.fns[m]);
                // An inherited function speaks of its own class's type parameters.
                let Owner::Adt(from) = a.owner else { continue };
                let up = self.p.up_args(id, &self.p.own_args(id), from);
                let sig = |f: &FnDef| {
                    let t = |t: &Ty| self.zonk(t).subst(&self.p.adts[from].tparams, &up);
                    let t = |x: &Ty| if std::ptr::eq(f, b) { self.zonk(x).subst(&itps, &iargs) } else { t(x) };
                    let ps: Vec<_> = f.params.iter().map(|p| (p.mode, t(&p.ty))).collect();
                    (ps, f.ret.as_ref().map(t), f.throws.as_ref().map(t), f.self_mode, f.is_static)
                };
                // Its own type parameters may have other names.
                let (own, asked) = (a.tparams[self.p.adts[from].tparams.len()..].to_vec(), b.tparams[itps.len()..].to_vec());
                let names: Vec<Ty> = (0..asked.len()).map(|i| own.get(i).map_or(Ty::Error, |t| Ty::Param(*t))).collect();
                let bounds = |t: &usize| {
                    let t = &self.p.tparams[*t];
                    (t.comparable, t.hashable, t.ifaces.iter().map(|(i, x)| (*i, x.iter().map(|x| x.subst(&itps, &iargs).subst(&asked, &names)).collect::<Vec<_>>())).collect::<Vec<_>>())
                };
                let mut wanted = sig(b);
                let fill = |t: &mut Ty| *t = t.subst(&asked, &names);
                wanted.0.iter_mut().for_each(|p| fill(&mut p.1));
                wanted.1.iter_mut().chain(&mut wanted.2).for_each(fill);
                let same = own.len() == asked.len() && own.iter().zip(&asked).all(|(x, y)| bounds(x) == bounds(y));
                if let (true, Some(t)) = (!asked.is_empty(), self.p.adts[id].tparams.iter().find(|t| !iargs.contains(&Ty::Param(**t)))) {
                    let d = Diag::error("interface-method", a.span, format!("`{name}` has type parameters of its own, so every type parameter of `{}` has to be handed to `{}`", self.p.adts[id].name, self.p.ifaces[i].name))
                        .help(format!("for example `interface {0}<{1}>` and `: {0}<{1}>`", self.p.ifaces[i].name, self.p.tparams[*t].name));
                    self.err(d);
                } else if sig(a) != wanted || !same {
                    let d = Diag::error("signature", a.span, format!("`{name}` does not match its declaration in `{}`", self.p.ifaces[i].name))
                        .note(b.span, "parameters, result, `throws` and `mutate` must be the same as here");
                    self.err(d);
                }
            }
        }
    }

    /// Initializers of properties declared in the class body.
    fn check_inits(&mut self, id: AdtId) {
        let a = &self.p.adts[id];
        if a.is_enum || (a.up_ast.is_none() && a.variants[0].fields.iter().all(|f| f.default.is_none()) && !self.p.in_family(id) && self.p.setup_fn(id).is_none()) {
            return;
        }
        let mut fc = Fc::new(&self.p.adts[id].name.clone());
        fc.tscope = self.scope_of(&self.p.adts[id].tparams);
        fc.owner = Owner::Adt(id);
        let old = std::mem::replace(&mut self.fc, fc);
        let mut locals = vec![];
        let span = self.p.adts[id].span;
        for p in self.p.adts[id].params.clone() {
            let l = self.local(&p.name, p.ty, p.span, LocalKind::Param, Mode::Own, false);
            self.p.locals[l].used = true;
            locals.push(l);
        }
        if let (Some((at, args)), Some(p)) = (self.p.adts[id].up_ast.clone(), self.p.adts[id].parent) {
            let own = self.p.adts[id].parent_args.clone();
            let h = self.construct(p, 0, &[], &args, &Exp::Is(Ty::Adt(p, own)), at, true);
            // `class B(x: Int) : A(5)` where `x` is also a field of `A`.
            let mut used = vec![];
            h.vars(&mut used);
            for (i, l) in locals.iter().enumerate() {
                let name = self.p.adts[id].params[i].name.clone();
                let clash = self.p.adts[id].variants[0].fields.iter().find(|f| f.name == name && f.from != id);
                if let (Some(f), false) = (clash, used.contains(l) || matches!(h.ty, Ty::Error)) {
                    let d = Diag::error("duplicate", span, format!("the parent class `{}` already has a field `{name}`", self.p.adts[f.from].name))
                        .note(f.span, "this one")
                        .help(format!("pass it up, as in `: {}({name})`, or pick another name", self.p.adts[p].name));
                    self.err(d);
                }
            }
            self.p.adts[id].up = Some(h);
        }
        for i in 0..self.p.adts[id].variants[0].fields.len() {
            let f = self.p.adts[id].variants[0].fields[i].clone();
            if f.from != id {
                continue;
            }
            let param = self.p.adts[id].params.iter().position(|p| p.name == f.name);
            let l = match param {
                Some(n) => locals[n],
                None => {
                    let e = self.check(&f.default.unwrap(), &f.ty);
                    self.p.adts[id].variants[0].fields[i].init = Some(e);
                    self.p.adts[id].variants[0].fields[i].default = None;
                    // Later initializers can use this property.
                    let l = self.local(&f.name, f.ty, f.span, LocalKind::Param, Mode::Own, false);
                    self.p.locals[l].used = true;
                    l
                }
            };
            self.p.adts[id].variants[0].fields[i].local = Some(l);
        }
        self.p.adts[id].init_locals = locals;
        self.fc = old;
    }

    /// Make sure the result type is known, checking the body now if needed.
    pub fn ensure_ret(&mut self, id: FnId, at: Span) -> Ty {
        if self.p.fns[id].ret.is_none() {
            if self.state[id] == 1 {
                let name = self.p.fns[id].name.clone();
                let d = Diag::error("recursive-result", at, format!("the result type of `{name}` depends on itself"))
                    .help(format!("write the result type: `function {name}(...): Int = ...`"));
                self.err(d);
                return Ty::Error;
            }
            self.check_fn(id);
        }
        self.p.fns[id].ret.clone().unwrap_or(Ty::Error)
    }

    fn check_fn(&mut self, id: FnId) {
        if self.state[id] != 0 {
            return;
        }
        self.state[id] = 1;
        let f = &self.p.fns[id];
        let decl = f.ast.clone().unwrap();
        let mut fc = Fc::new(&f.name);
        fc.tscope = self.scope_of(&f.tparams);
        fc.owner = f.owner;
        fc.throws = f.throws.clone();
        fc.open = decl.name.s == "main" && decl.name.span.hi - decl.name.span.lo != 4;
        if let Some((funs, outer)) = self.inner.get(&id).cloned() {
            (fc.funs, fc.outer) = (funs, outer);
        }
        let (declared, params, span) = (f.ret.clone(), f.params.clone(), f.span);
        let (self_mode, is_static) = (f.self_mode, f.is_static);
        let this_ty = match f.owner {
            Owner::Adt(a) if !is_static => {
                Some(Ty::Adt(a, self.p.adts[a].tparams.iter().map(|t| Ty::Param(*t)).collect()))
            }
            Owner::Iface(i) => Some(Ty::Iface(i, self.p.ifaces[i].tparams.iter().map(|t| Ty::Param(*t)).collect())),
            Owner::Ext => f.recv.clone(),
            _ => None,
        };
        fc.ret = match &declared {
            Some(t) => t.clone(),
            None => self.fresh(),
        };
        let (saved_fc, saved_sp) = (std::mem::replace(&mut self.fc, fc), std::mem::take(&mut self.splices));
        let saved_nn = std::mem::replace(&mut self.no_narrow, false);
        let saved_at = std::mem::replace(&mut self.at_fn, id);
        if let Some(t) = this_ty {
            let l = self.local("this", t, span, LocalKind::This, self_mode, self_mode != Mode::Read);
            self.p.locals[l].used = true;
            self.fc.this = Some(l);
        }
        let mut locals = vec![];
        for (p, a) in params.iter().zip(&decl.params) {
            locals.push(self.local(&p.name, p.ty.clone(), a.name.span, LocalKind::Param, p.mode, p.mode != Mode::Read));
        }
        // `n -= 5;` for an `int n` that was handed over: the function has a copy of its own, as in Java.
        let mut copies = vec![];
        if let (ast::FnBody::Block(b), true) = (&decl.body, span.file > 0) {
            let mut sets = HashSet::new();
            assigned_block(b, &self.splices, &mut sets);
            for (i, l) in locals.iter().copied().enumerate() {
                let n = params[i].name.clone();
                let t = self.shallow(&params[i].ty);
                if params[i].mode != Mode::Read || !sets.contains(&(n.clone(), Change::Set)) || !(self.p.copyable(&t) || t == Ty::Str) || matches!(t, Ty::Fn(..)) || format!("{b:?}").contains(&format!("pat: Name(Name {{ s: {n:?}")) {
                    continue;
                }
                let at = decl.params[i].name.span;
                let from = self.var(l, at);
                let own = self.local(&n, t, at, LocalKind::Let, Mode::Own, true);
                copies.push(HStmt::Let(own, from));
            }
        }
        let ret = self.fc.ret.clone();
        let body = match &decl.body {
            ast::FnBody::None => {
                locals.iter().for_each(|l| self.p.locals[*l].used = true);
                None
            }
            ast::FnBody::Expr(e) => Some(match { self.lent(e); &declared } {
                Some(Ty::Unit) => self.expr(e, &Exp::Discard),
                Some(t) => self.check(e, t),
                None => {
                    let h = self.expr(e, &Exp::Any);
                    if matches!(self.shallow(&ret), Ty::Var(_)) { h } else { self.coerce(h, &ret) }
                }
            }),
            ast::FnBody::Block(b) => {
                let mut h = self.block(b, &Exp::Discard);
                // `static { ... }` comes before everything else.
                if let (HK::Block(stmts, _), "main", Owner::None, 1) = (&mut h.kind, decl.name.s.as_str(), self.p.fns[id].owner, span.file) {
                    let first: Vec<FnId> = (0..self.p.fns.len()).filter(|f| self.p.fns[*f].name.starts_with("$start")).collect();
                    let first: Vec<HStmt> = first.into_iter().map(|f| HStmt::Expr(self.call_fn(f, None, &[], &[], span))).collect();
                    stmts.splice(0..0, first);
                }
                if let (HK::Block(stmts, _), false) = (&mut h.kind, copies.is_empty()) {
                    stmts.splice(0..0, copies);
                }
                if !matches!(h.ty, Ty::Never) && !matches!(self.shallow(&ret), Ty::Unit | Ty::Error) {
                    let d = Diag::error("missing-return", span, format!("`{}` can finish without returning {}", decl.name.s, an(&self.show(&ret))))
                        .help("end every path with `return ...`");
                    self.err(d);
                }
                Some(h)
            }
        };
        if declared.is_none() {
            let t = body.as_ref().unwrap().ty.clone();
            let t = if matches!(t, Ty::Never) { ret } else { self.unify(&ret, &t); t };
            self.p.fns[id].ret = Some(self.zonk(&t));
        }
        self.p.fns[id].this = self.fc.this;
        self.p.fns[id].locals = locals;
        self.p.fns[id].body = body;
        self.fc = saved_fc;
        self.at_fn = saved_at;
        self.splices = saved_sp;
        self.no_narrow = saved_nn;
        self.state[id] = 2;
    }

    fn finish(&mut self) {
        for (t, b, span) in std::mem::take(&mut self.obligations) {
            let t = self.zonk(&t);
            self.bound_ok(&t, &b, span);
        }
        for i in 0..self.p.locals.len() {
            let t = self.zonk(&self.p.locals[i].ty);
            if self.has_var(&t) {
                let l = self.p.locals[i].clone();
                let shown = self.p.show(&t);
                let name = if l.name.starts_with('$') { "this value".to_string() } else { format!("`{}`", l.name) };
                if !self.diags.iter().any(|d| d.sev == crate::diag::Severity::Error) || !l.name.starts_with('$') {
                    self.err(Diag::error("unknown-type", l.span, format!("cannot work out the type of {name}"))
                        .label(format!("so far: {shown}"))
                        .help(format!("write the type, for example `{}: {}`", if l.name.starts_with('$') { "val name" } else { &l.name }, shown.replace('_', "Int"))));
                }
            }
            self.p.locals[i].ty = self.settle(&t);
        }
        for i in 0..self.p.fns.len() {
            if let Some(mut b) = self.p.fns[i].body.take() {
                self.settle_expr(&mut b);
                self.p.fns[i].body = Some(b);
            }
            let ret = self.p.fns[i].ret.take();
            self.p.fns[i].ret = ret.map(|t| self.settle(&t));
            let throws = self.p.fns[i].throws.take().map(|t| self.zonk(&t));
            self.p.fns[i].throws = throws.filter(|t| !matches!(t, Ty::Var(_)));
        }
        let mut statics = std::mem::take(&mut self.p.statics);
        statics.iter_mut().for_each(|e| self.settle_expr(e));
        self.p.statics = statics;
        for a in 0..self.p.adts.len() {
            if let Some(mut e) = self.p.adts[a].up.take() {
                self.settle_expr(&mut e);
                self.p.adts[a].up = Some(e);
            }
            for v in 0..self.p.adts[a].variants.len() {
                for f in 0..self.p.adts[a].variants[v].fields.len() {
                    if let Some(mut e) = self.p.adts[a].variants[v].fields[f].init.take() {
                        self.settle_expr(&mut e);
                        self.p.adts[a].variants[v].fields[f].init = Some(e);
                    }
                }
            }
        }
    }

    fn has_var(&self, t: &Ty) -> bool {
        let mut found = false;
        t.map(&mut |t| {
            found |= matches!(t, Ty::Var(_));
            None
        });
        found
    }
    fn settle(&self, t: &Ty) -> Ty {
        self.zonk(t).map(&mut |t| matches!(t, Ty::Var(_)).then_some(Ty::Unit))
    }
    fn settle_expr(&self, e: &mut HExpr) {
        e.ty = self.settle(&e.ty);
        match &mut e.kind {
            HK::Call { targs, .. } | HK::New { targs, .. } => targs.iter_mut().for_each(|t| *t = self.settle(t)),
            HK::TryCatch { catches, .. } => catches.iter_mut().for_each(|c| c.err = self.settle(&c.err)),
            _ => {}
        }
        e.kids_mut(&mut |k| self.settle_expr(k));
    }

    pub fn require(&mut self, t: &Ty, b: Bound, span: Span) {
        self.obligations.push((t.clone(), b, span));
    }

    fn comparable(&self, t: &Ty) -> bool {
        match t {
            Ty::Adt(a, _) => self.p.plain_enum(*a) || self.p.compare_fn(*a).is_some(),
            Ty::Int | Ty::Float | Ty::Str | Ty::Char | Ty::Bool | Ty::Error | Ty::Var(_) | Ty::Never => true,
            Ty::Tuple(ts) => ts.iter().all(|t| self.comparable(t)),
            Ty::Param(i) => self.p.tparams[*i].comparable,
            _ => false,
        }
    }

    /// The type arguments with which `t` implements interface `i`.
    pub fn implements(&self, t: &Ty, i: IfaceId) -> Option<Vec<Ty>> {
        let find = |all: Vec<(IfaceId, Vec<Ty>)>| all.into_iter().find(|x| x.0 == i).map(|x| x.1);
        match t {
            Ty::Iface(j, args) => find(self.p.iface_all(*j, args)),
            Ty::Adt(a, targs) => {
                let a = &self.p.adts[*a];
                let args = &a.ifaces.iter().find(|x| x.0 == i)?.1;
                Some(args.iter().map(|t| t.subst(&a.tparams, targs)).collect())
            }
            Ty::Param(p) => self.p.tparams[*p].ifaces.iter().find_map(|(j, args)| find(self.p.iface_all(*j, args))),
            _ => None,
        }
    }
    fn fits(&mut self, t: &Ty, i: IfaceId, want: &[Ty]) -> bool {
        match self.implements(t, i) {
            Some(args) => args.iter().zip(want).all(|(a, b)| self.unify(a, b)),
            None => matches!(t, Ty::Error | Ty::Var(_)),
        }
    }

    fn bound_ok(&mut self, t: &Ty, b: &Bound, span: Span) {
        let shown = self.show(t);
        let d = match b {
            Bound::Comparable if matches!(t, Ty::Adt(..)) && !self.comparable(t) => Diag::error("not-comparable", span, format!("`{shown}` values have no order"))
                .help(format!("compare something inside it, as in `sortedBy {{ it.name }}`, or give `{shown}` a `function compareTo(other: {shown}): Int`")),
            Bound::Comparable if !self.comparable(t) => {
                Diag::error("not-comparable", span, format!("`{shown}` values have no order")).help("compare a number or a String inside it, for example with `sortedBy { it.name }`")
            }
            Bound::Hashable if !self.p.hashable(t) => {
                let own = matches!(self.shallow(t), Ty::Adt(a, _) if self.p.equals_fn(a).is_some() && !self.p.in_family(a));
                Diag::error("not-hashable", span, format!("`{shown}` cannot be a Map key or a Set item")).help(if own {
                    "it has its own `equals`, so it also needs a `function hashCode(): Int` that is the same for equal objects"
                } else {
                    "keys can be Int, String, Bool, Char, or classes and enums made only of those"
                })
            }
            Bound::Iface(i, args) if !self.fits(t, *i, args) => {
                let want = self.show(&Ty::Iface(*i, args.clone()));
                Diag::error("missing-interface", span, format!("`{shown}` does not implement `{want}`"))
            }
            _ => return,
        };
        self.err(d);
    }

    // ---- scopes ----
    /// The value of a variable by name.
    pub fn var_of(&mut self, id: LocalId, span: Span) -> HExpr {
        if self.autos.contains(&id) { self.read_static(AUTO + id, span) } else { self.var(id, span) }
    }
    /// `Node? n = head;` in a function that only reads: `n` just points at what is there.
    fn looks_only(&mut self, h: &HExpr) -> bool {
        let mut at = h;
        loop {
            match &at.kind {
                HK::Field(b, ..) | HK::TupleField(b, _) | HK::NotNull(b) | HK::Index(b, _) => at = b,
                HK::Var { id, .. } => {
                    let l = &self.p.locals[*id];
                    let kind = matches!(l.kind, LocalKind::Param | LocalKind::This | LocalKind::Loop | LocalKind::Let);
                    let t = self.shallow(&h.ty);
                    return kind && l.mode == Mode::Read && self.p.repr(*id) == Repr::Ref && !self.has_var(&t) && !t.dynamic() && !self.p.copyable(&t);
                }
                _ => return false,
            }
        }
    }
    /// Does this stay where it is as long as the function runs?
    pub fn steady(&self, id: LocalId) -> bool {
        let l = &self.p.locals[id];
        l.mode == Mode::Read && matches!(l.kind, LocalKind::Param | LocalKind::This) || self.p.steady.contains(&id)
    }
    pub fn local(&mut self, name: &str, ty: Ty, span: Span, kind: LocalKind, mode: Mode, mut mutable: bool) -> LocalId {
        if mutable && self.p.finals.contains(&span) {
            let t = self.shallow(&ty);
            mutable = self.p.moves_inside(&t);
        }
        let id = self.p.locals.len();
        self.p.locals.push(Local { name: name.into(), ty, span, kind, mode, mutable, used: false });
        if name != "_" {
            self.fc.scopes.last_mut().unwrap().push((name.into(), id));
        }
        id
    }
    pub fn lookup(&self, name: &str) -> Option<LocalId> {
        self.fc.scopes.iter().rev().flat_map(|s| s.iter().rev()).find(|(n, _)| n == name).map(|(_, id)| *id)
    }
    pub fn scoped<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.fc.scopes.push(vec![]);
        let r = f(self);
        self.fc.scopes.pop();
        r
    }
    pub fn var(&mut self, id: LocalId, span: Span) -> HExpr {
        self.refer(span, Sym::Local(id));
        self.p.locals[id].used = true;
        let ty = self.shallow(&self.p.locals[id].ty.clone());
        if self.fc.narrowed.contains(&id) && !self.no_narrow {
            if let Ty::Nullable(t) = ty {
                return hx(HK::Var { id, narrowed: true }, *t, span);
            }
        }
        hx(HK::Var { id, narrowed: false }, ty, span)
    }

    pub fn global(&mut self, i: usize, span: Span) -> HExpr {
        if self.globals[i].changes { self.read_static(i, span) } else { self.global_of(i, span) }
    }
    pub fn global_of(&mut self, i: usize, span: Span) -> HExpr {
        if i >= AUTO {
            return self.var(i - AUTO, span);
        }
        if let Some((s, ty)) = self.made.get(&i) {
            return hx(HK::Static(*s), ty.clone(), span);
        }
        let g = self.globals[i].clone();
        let name = &g.name.s;
        if !is_const(&g.init) {
            let d = Diag::error("not-constant", g.init.span, format!("`{name}` must be a constant, because it is made before the program runs"))
                .help("use fixed values, operators, new objects and other constants; put anything else inside a function");
            self.err(d);
            return self.bad(span);
        }
        self.global_depth += 1;
        if self.global_depth > 50 {
            self.global_depth -= 1;
            self.err(Diag::error("not-constant", g.name.span, format!("`{name}` is defined in terms of itself")));
            return self.bad(span);
        }
        let mut fc = Fc::new(name);
        if let Some(a) = self.global_owner.get(&i) {
            fc.owner = Owner::Adt(*a);
        }
        let old = std::mem::replace(&mut self.fc, fc);
        let mut e = match &g.ty {
            Some(t) => {
                let t = self.ty(t);
                self.check(&g.init, &t)
            }
            None => self.expr(&g.init, &Exp::Any),
        };
        self.fc = old;
        self.global_depth -= 1;
        let ty = self.zonk(&e.ty);
        if self.has_var(&ty) {
            let d = Diag::error("unknown-type", g.name.span, format!("cannot work out the type of `{name}`")).help(format!("write it: `val {name}: List<Int> = ...`, for example"));
            self.err(d);
            return self.bad(span);
        }
        // Small values are simply repeated; bigger ones are made once.
        let shares = matches!(&ty, Ty::Adt(a, _) if self.p.shares(*a, 0));
        let small = !shares && !matches!(ty, Ty::Fn(..) | Ty::Handle(..)) && self.p.copyable(&ty) || matches!(ty, Ty::Error);
        if !small {
            self.p.statics.push(e);
            let s = self.p.statics.len() - 1;
            self.made.insert(i, (s, ty.clone()));
            return hx(HK::Static(s), ty, span);
        }
        e.span = span;
        e
    }

    /// `static val` of a class or of one of its parents.
    pub fn static_val(&mut self, a: AdtId, name: &str, span: Span) -> Option<HExpr> {
        let mut at = a;
        loop {
            if let Some((_, g, private, protected)) = self.p.adts[at].statics.iter().find(|s| s.0 == name).cloned() {
                let written = self.name_at.take().unwrap_or(span);
                self.refer(written, Sym::Global(g));
                if !self.can_see(at, private, protected) {
                    let old = self.globals[g].name.span;
                    let d = self.hidden(name, at, private, span).note(old, "declared here");
                    self.err(d);
                }
                return Some(self.global(g, span));
            }
            at = self.p.adts[at].parent?;
        }
    }

    /// Can `have` turn out to be a `want`, which is an interface? Reports it if not.
    pub fn asks(&mut self, have: &Ty, want: &Ty, span: Span) -> bool {
        let (a, b) = (an(&self.show(have)), an(&self.show(want)));
        let d = match self.p.behind(&self.zonk(have), want) {
            Ok(found) if !found.is_empty() => return true,
            Ok(_) => Diag::error("type-mismatch", span, format!("{a} can never be {b}")).help("no class in this program is both"),
            Err(c) => Diag::error("type-mismatch", span, format!("`is` cannot ask whether {a} is {b}"))
                .help(format!("a `{}` could hold any type here; ask for the class instead", self.p.adts[c].name)),
        };
        self.err(d);
        false
    }

    /// The enum whose functions we are in, if `n` is one of its cases.
    pub fn own_case(&self, n: &str) -> Option<AdtId> {
        let Owner::Adt(a) = self.fc.owner else { return None };
        let d = &self.p.adts[a];
        (d.is_enum && d.variants.iter().any(|v| v.name == n)).then_some(a)
    }

    /// The one value of an `object`.
    pub fn the_object(&mut self, a: AdtId, span: Span) -> Option<HExpr> {
        if !self.p.adts[a].object {
            return None;
        }
        self.static_val(a, "$it", span)
    }

    /// May the current function use a private or protected member of class `a`?
    pub fn can_see(&self, a: AdtId, private: bool, protected: bool) -> bool {
        match self.fc.owner {
            // As in Java, `protected` is open to the code next to it.
            _ if protected && !private && self.p.fns.get(self.at_fn).is_some_and(|f| f.span.file == self.p.adts[a].span.file) => true,
            // `Car.Wheel` and `Car` see each other's private parts.
            Owner::Adt(me) if self.p.adts[me].span.file == self.p.adts[a].span.file && self.p.adts[me].family == self.p.adts[a].family => true,
            Owner::Adt(me) => me == a || (!private && (!protected || self.p.descends(me, a))),
            _ => !private && !protected,
        }
    }
    pub fn hidden(&self, name: &str, a: AdtId, private: bool, span: Span) -> Diag {
        let name = base(name.strip_prefix("$set_").unwrap_or(name));
        let class = &self.p.adts[a].name;
        if private {
            Diag::error("private", span, format!("`{name}` is private to `{class}`"))
        } else {
            Diag::error("private", span, format!("`{name}` is protected: only `{class}` and its child classes can use it"))
        }
    }

    // ---- coercion ----
    pub fn check(&mut self, e: &ast::Expr, want: &Ty) -> HExpr {
        let h = self.expr(e, &Exp::Is(want.clone()));
        self.coerce(h, want)
    }

    pub fn coerce(&mut self, mut h: HExpr, want: &Ty) -> HExpr {
        let (r, w) = (self.shallow(&h.ty), self.shallow(want));
        match (&r, &w) {
            (Ty::Never, _) => return h,
            // A whole number fits where a decimal one is wanted, as in Java.
            (Ty::Int, Ty::Float) if !self.exact => {
                return match h.kind {
                    HK::Int(n) => hx(HK::Float(n as f64), Ty::Float, h.span),
                    _ => {
                        let span = h.span;
                        self.runtime_call("toFloat", vec![h], Ty::Float, span)
                    }
                };
            }
            (Ty::Adt(a, xs), Ty::Adt(b, ys)) if a != b && !self.exact && self.p.descends(*a, *b) => {
                // One struct holds the whole family, so nothing has to happen.
                let xs = self.p.up_args(*a, xs, *b);
                if xs.iter().zip(ys).all(|(x, y)| self.unify(x, y)) {
                    h.ty = w;
                    return h;
                }
            }
            (Ty::Nullable(a), Ty::Nullable(b)) => {
                let (x, y) = (self.shallow(a), self.shallow(b));
                if let (Ty::Adt(c, xs), Ty::Adt(d, ys), false) = (&x, &y, self.exact) {
                    if c != d && self.p.descends(*c, *d) && self.p.up_args(*c, xs, *d).iter().zip(ys).all(|(x, y)| self.unify(x, y)) {
                        h.ty = w;
                        return h;
                    }
                }
                if self.unify(a, b) {
                    return h;
                }
            }
            (Ty::Var(_), Ty::Nullable(_)) => {
                self.unify(&r, &w);
                return h;
            }
            (Ty::Nullable(t), _) if matches!(self.shallow(t), Ty::Var(_)) == false && self.is_get(&h) && !(matches!(w, Ty::Var(_)) && self.may_be_empty(&h)) => {
                let h = self.sure(h);
                let h = if self.p.copyable(&h.ty) || !matches!(h.kind, HK::Index(..)) { h } else { let (t, at) = (h.ty.clone(), h.span); self.runtime_call("clone", vec![h], t, at) };
                return self.coerce(h, want);
            }
            (_, Ty::Nullable(inner)) => {
                // `left` is known not to be null, and here it may be: it is itself again.
                if let HK::NotNull(b) = &h.kind {
                    let same = self.shallow(&b.ty) == w && self.spot(b).is_some_and(|s| self.fc.narrowed.contains(&s));
                    if same {
                        let HK::NotNull(b) = h.kind else { unreachable!() };
                        return *b;
                    }
                }
                let h = self.coerce(h, inner);
                let span = h.span;
                return hx(HK::Wrap(bx(h)), w, span);
            }
            (Ty::Adt(a, _), Ty::Fn(ps, _)) if self.stands.contains(a) => {
                let (a, n, span) = (*a, ps.len(), h.span);
                let m = self.p.adts[a].methods.iter().copied().find(|m| STANDS.contains(&self.p.fns[*m].name.as_str()) && self.p.fns[*m].params.len() == n);
                if let Some(m) = m {
                    let name = self.p.fns[m].name.clone();
                    return self.scoped(|cx| {
                        let id = cx.local("$stands", r.clone(), span, LocalKind::Let, Mode::Own, false);
                        let ex = |kind| ast::Expr { kind, span };
                        let word = |s: String| ast::Name { s, span };
                        let names: Vec<String> = (0..n).map(|i| format!("$a{i}")).collect();
                        let f = ex(EK::Field { obj: Box::new(ex(EK::Name("$stands".into()))), name: word(name), safe: false });
                        let args = names.iter().map(|n| crate::java::arg(ex(EK::Name(n.clone())), Mode::Read)).collect();
                        let call = ex(EK::Call { callee: Box::new(f), targs: vec![], args });
                        let params = names.into_iter().map(|n| ast::LambdaParam { pat: Pat::Name(word(n)), ty: None }).collect();
                        let body = ast::Block { span, stmts: vec![ast::Stmt { span, kind: SK::Expr(call) }] };
                        let l = cx.check(&ex(EK::Lambda(ast::Lambda { whole: false, open: false, params: Some(params), body })), &w);
                        hx(HK::Block(vec![HStmt::Let(id, h)], Some(bx(l))), w.clone(), span)
                    });
                }
            }
            (Ty::Adt(..) | Ty::Param(_) | Ty::Iface(..), Ty::Iface(i, args)) if !matches!(&r, Ty::Iface(j, _) if i == j) && self.fits(&r, *i, args) => {
                let span = h.span;
                return hx(HK::Upcast(bx(h)), w, span);
            }
            _ => {
                if self.unify(&r, &w) || (!self.exact && self.wider(&r, &w)) {
                    h.ty = w;
                    return h;
                }
            }
        }
        let (rs, ws) = (self.show(&r), self.show(&w));
        let mut d = Diag::error("type-mismatch", h.span, format!("expected `{ws}`, found `{rs}`")).label(format!("this is `{rs}`"));
        let help = match (&r, &w) {
            (Ty::Nullable(t), w) if self.shallow(t) == *w => Some("it might be null: give a fallback with `?: ...`, or check `!= null` first".into()),
            (Ty::Float, Ty::Int) => Some("convert it with `.toInt()`, which drops the fraction".into()),
            (Ty::Str, Ty::Int) => Some("turn text into a number with `.toInt()`, which is `null` if it is not a number: `text.toInt() ?: 0`".into()),
            (Ty::Str, Ty::Float) => Some("turn text into a number with `.toFloat()`, which is `null` if it is not a number: `text.toFloat() ?: 0.0`".into()),
            (Ty::Nullable(t), w) if matches!(self.shallow(t), Ty::Var(_)) => Some(format!("only `{ws}?` can be `null`: write `{} x = null`, for example", self.show(&Ty::Nullable(Box::new(w.clone()))))),
            (_, Ty::Str) => Some("convert it with `.toString()`, or put it in a template: `\"${...}\"`".into()),
            (Ty::Adt(..), Ty::Iface(..)) => Some(format!("declare `{rs}` as `: {ws}` and implement its methods")),
            (r, Ty::List(w)) if self.shallow(w) == *r => Some("to add one item write `.add(...)`; a list of one item is `[...]`".into()),
            (Ty::Unit, _) => Some("the last line of this block does not produce a value".to_string()),
            _ => None,
        };
        if let Some(s) = help {
            d = d.help(s);
        }
        self.err(d);
        self.bad(h.span)
    }

    /// `list.get(0)`
    pub fn is_get(&mut self, h: &HExpr) -> bool {
        if let HK::Call { f, args, .. } = &h.kind {
            if self.p.fns[*f].name == "clone" && args.len() == 1 {
                return self.is_get(&args[0].e);
            }
        }
        self.is_top(h) || self.is_index(h) || self.is_kept(h) || self.parsed.contains(&h.span) && matches!(&h.kind, HK::Call { .. }) || matches!(&h.kind, HK::Call { f, args, .. } if self.p.fns[*f].name == "get" && self.p.fns[*f].runtime.is_some() && args.len() == 2 && matches!(self.shallow(&args[0].e.ty), Ty::List(_)))
    }
    /// `text.indexOf("a")` is -1 where a number is needed, as in Java.
    fn is_index(&self, h: &HExpr) -> bool {
        matches!(&h.kind, HK::Call { f, args, .. } if args.len() == 2 && self.p.fns[*f].runtime.is_some() && ["indexOf", "lastIndexOf"].contains(&self.p.fns[*f].name.as_str()))
    }
    /// Would a `catch` or `throws` of here take this?
    fn takes_error(&mut self, name: &str, span: Span) -> bool {
        let t = ast::Type { kind: TypeKind::Named(name.into(), vec![]), span };
        let (errors, known) = (self.diags.len(), self.find_decl(name, span).is_some());
        if !known {
            return false;
        }
        let Ty::Adt(a, _) = self.ty(&t) else { return false };
        self.diags.truncate(errors);
        let wants: Vec<Ty> = self.fc.handlers.iter().filter(|h| h.kind != Catches::Passing).flat_map(|h| h.list.iter().map(|x| x.1.clone())).chain(self.fc.throws.clone()).collect();
        wants.iter().any(|w| matches!(self.shallow(w), Ty::Adt(b, _) if a == b || self.p.descends(a, b)))
    }
    /// `stack.pop()` and `queue.peek()`
    fn is_top(&mut self, h: &HExpr) -> bool {
        let HK::Call { f, args, .. } = &h.kind else { return matches!(&h.kind, HK::Block(ss, Some(h)) if ss.is_empty() && self.is_top(h)) };
        let on = |cx: &mut Self| args.first().is_some_and(|a| matches!(cx.shallow(&a.e.ty), Ty::Adt(a, _) if cx.from_collections(a)));
        ["pop", "peek", "poll", "peekLast", "pollLast", "removeFirst", "removeLast", "first", "last"].contains(&self.p.fns[*f].name.as_str()) && args.len() == 1 && on(self)
    }
    /// `() -> items.get(0)` gives an item, as in Java.
    fn sure_item(&mut self, h: HExpr) -> HExpr {
        let item = |cx: &mut Self, h: &HExpr| matches!(&h.kind, HK::Call { f, args, .. } if cx.p.fns[*f].name == "get" && args.len() == 2 && matches!(cx.shallow(&args[0].e.ty), Ty::List(_))) && cx.is_get(h);
        if let HK::Block(ss, Some(last)) = h.kind {
            let last = self.sure_item(*last);
            let ty = if ss.is_empty() || matches!(h.ty, Ty::Nullable(_)) { last.ty.clone() } else { h.ty };
            return hx(HK::Block(ss, Some(bx(last))), ty, h.span);
        }
        if !item(self, &h) {
            return h;
        }
        let h = self.sure(h);
        if self.p.copyable(&h.ty) { h } else { let (t, at) = (h.ty.clone(), h.span); self.runtime_call("clone", vec![h], t, at) }
    }
    /// `println(line.poll())` shows `null` when there is nothing, as in Java.
    fn may_be_empty(&mut self, h: &HExpr) -> bool {
        match &h.kind {
            HK::Block(_, Some(h)) => self.may_be_empty(h),
            HK::Call { f, .. } => self.is_top(h) && ["peek", "poll", "peekLast", "pollLast", "first", "last"].contains(&self.p.fns[*f].name.as_str()),
            _ => false,
        }
    }
    /// Where `null` is no use, `list.get(0)` is `list[0]`, which stops the program when there is no such item.
    pub fn sure(&mut self, h: HExpr) -> HExpr {
        if !self.is_get(&h) {
            return h;
        }
        let span = h.span;
        if self.is_top(&h) {
            return self.spell("($recv ?: $std_panic(\"there is nothing in it\"))", Some(h), &[], &Exp::Any, span);
        }
        if self.is_kept(&h) {
            let Ty::Nullable(t) = self.shallow(&h.ty) else { return h };
            return hx(HK::NotNull(bx(h)), *t, span);
        }
        if self.is_index(&h) {
            return self.spell("($recv ?: -1)", Some(h), &[], &Exp::Any, span);
        }
        if self.parsed.contains(&span) && matches!(&h.kind, HK::Call { .. }) {
            // `int n = Integer.parseInt(text)`
            let HK::Call { args, .. } = &h.kind else { unreachable!() };
            let ex = |kind| ast::Expr { kind, span };
            let mut said = ex(EK::Str("this text is no number".into()));
            if args[0].e.is_place() {
                self.lowered.push(Some(args[0].e.clone()));
                let text = ex(EK::Lowered(self.lowered.len() - 1));
                let front = ex(EK::Binary(BinOp::Add, Box::new(ex(EK::Str("For input string: \"".into()))), Box::new(text)));
                said = ex(EK::Binary(BinOp::Add, Box::new(front), Box::new(ex(EK::Str("\"".into())))));
            }
            let said = crate::java::arg(said, Mode::Read);
            if !self.takes_error("NumberFormatException", span) {
                return self.spell("($recv ?: $std_panic($a))", Some(h), &[said], &Exp::Any, span);
            }
            self.lowered.push(Some(h));
            let h = ex(EK::Lowered(self.lowered.len() - 1));
            let made = ex(EK::Call { callee: Box::new(ex(EK::Name("NumberFormatException".into()))), targs: vec![], args: vec![said] });
            return self.expr(&ex(EK::Binary(BinOp::Elvis, Box::new(h), Box::new(ex(EK::Throw(Box::new(made)))))), &Exp::Any);
        }
        let HK::Call { mut args, .. } = h.kind else { unreachable!() };
        if args.len() == 1 {
            let h = self.sure(args.pop().unwrap().e);
            let t = h.ty.clone();
            return if self.p.copyable(&t) { h } else { self.runtime_call("clone", vec![h], t, span) };
        }
        let (at, list) = (args.pop().unwrap().e, args.pop().unwrap().e);
        let Ty::List(t) = self.shallow(&list.ty) else { unreachable!() };
        hx(HK::Index(bx(list), bx(at)), *t, span)
    }

    /// Is a list of dogs wanted as a list of animals? They look the same in memory.
    fn wider(&mut self, from: &Ty, to: &Ty) -> bool {
        match (self.shallow(from), self.shallow(to)) {
            (Ty::Adt(a, xs), Ty::Adt(b, ys)) if a != b => self.p.descends(a, b) && self.p.up_args(a, &xs, b).iter().zip(&ys).all(|(x, y)| self.unify(x, y)),
            (Ty::List(a), Ty::List(b)) | (Ty::Nullable(a), Ty::Nullable(b)) => self.wider(&a, &b),
            (Ty::Map(k, a), Ty::Map(l, b)) => self.unify(&k, &l) && self.wider(&a, &b),
            (Ty::Tuple(xs), Ty::Tuple(ys)) if xs.len() == ys.len() => xs.iter().zip(&ys).all(|(x, y)| self.wider(x, y)),
            (a, b) => self.unify(&a, &b),
        }
    }

    /// Give several branches one common type.
    fn join(&mut self, branches: Vec<&mut HExpr>, exp: &Exp) -> Ty {
        if let Exp::Is(t) = exp {
            let mut never = true;
            for b in branches {
                never &= matches!(b.ty, Ty::Never);
                let h = std::mem::replace(b, hx(HK::Unit, Ty::Unit, Span::default()));
                *b = self.coerce(h, t);
            }
            return if never { Ty::Never } else { t.clone() };
        }
        if matches!(exp, Exp::Discard) {
            let never = branches.iter().all(|b| matches!(b.ty, Ty::Never));
            return if never { Ty::Never } else { Ty::Unit };
        }
        let mut result = Ty::Never;
        for b in &branches {
            let t = self.shallow(&b.ty);
            result = match (&result, &t) {
                (Ty::Never, _) => t,
                (_, Ty::Never) => result,
                (Ty::Int, Ty::Float) => t,
                (Ty::Adt(a, xs), Ty::Adt(b, _)) if a != b => match self.p.common(*a, *b) {
                    Some(c) => Ty::Adt(c, self.p.up_args(*a, xs, c)),
                    None => result,
                },
                (Ty::Nullable(_), _) => result,
                (r, Ty::Nullable(x)) if self.try_unify(r, x) => t,
                _ => result,
            };
        }
        for b in branches {
            let h = std::mem::replace(b, hx(HK::Unit, Ty::Unit, Span::default()));
            *b = self.coerce(h, &result);
        }
        result
    }

    // ---- blocks and statements ----
    pub fn block(&mut self, b: &ast::Block, exp: &Exp) -> HExpr {
        // `if (x !is Dog) return` makes `x` a `Dog` from there on.
        for (i, s) in b.stmts.iter().enumerate() {
            let SK::Expr(ast::Expr { kind: EK::If { cond, then, els: None }, span }) = &s.kind else { continue };
            let EK::Unary(UnOp::Not, test) = &cond.kind else { continue };
            if matches!(test.kind, EK::Is(..)) && leaves(then) && i + 1 < b.stmts.len() {
                let rest = ast::Block { stmts: b.stmts[i + 1..].to_vec(), span: b.span };
                let rest = ast::Expr { kind: EK::Block(rest), span: b.span };
                if self.type_test_would(test, &rest) {
                    let kind = EK::If { cond: test.clone(), then: Box::new(rest), els: Some(then.clone()) };
                    let mut stmts = b.stmts[..i].to_vec();
                    stmts.push(ast::Stmt { kind: SK::Expr(ast::Expr { kind, span: *span }), span: s.span });
                    return self.block(&ast::Block { stmts, span: b.span }, exp);
                }
            }
        }
        let funs = self.fc.funs.len();
        self.declare_inner(b);
        let h = self.scoped(|cx| {
            let mut out = vec![];
            let mut tail = None;
            let mut never = false;
            for (i, s) in b.stmts.iter().enumerate() {
                if matches!(s.kind, SK::Fun(_)) {
                    continue;
                }
                if never {
                    cx.err(Diag::warning("unreachable", s.span, "this code can never run"));
                    break;
                }
                if let (SK::Expr(e), true, false) = (&s.kind, i + 1 == b.stmts.len(), matches!(exp, Exp::Discard)) {
                    let h = cx.expr(e, exp);
                    never = matches!(cx.shallow(&h.ty), Ty::Never);
                    tail = Some(bx(h));
                } else {
                    never = cx.stmt(s, &mut out);
                }
            }
            let ty = match &tail {
                _ if never => Ty::Never,
                Some(t) => t.ty.clone(),
                None => Ty::Unit,
            };
            let span = tail.as_ref().map_or(b.span, |t| t.span);
            hx(HK::Block(out, tail), ty, span)
        });
        self.fc.funs.truncate(funs);
        h
    }

    /// Declare the functions written directly inside a block. They become
    /// ordinary functions that only this block can call.
    fn declare_inner(&mut self, b: &ast::Block) {
        let funs: Vec<&ast::Fun> = b.stmts.iter().filter_map(|s| if let SK::Fun(f) = &s.kind { Some(&**f) } else { None }).collect();
        if funs.is_empty() {
            return;
        }
        let mut ids = vec![];
        for f in funs {
            if let Some((_, old)) = ids.iter().map(|i: &FnId| (&self.p.fns[*i].name, self.p.fns[*i].span)).find(|x| *x.0 == f.name.s) {
                self.duplicate(&f.name, old);
            }
            let scope = std::mem::take(&mut self.fc.tscope);
            let id = self.declare_fn(f.clone(), Owner::None, vec![]);
            self.fc.tscope = scope;
            self.fc.funs.push((f.name.s.clone(), id));
            ids.push(id);
        }
        let mut outer: Vec<String> = self.fc.scopes.iter().flatten().map(|x| x.0.clone()).chain(self.fc.outer.clone()).collect();
        outer.extend(b.stmts.iter().flat_map(|s| match &s.kind {
            SK::Let { pat: Pat::Name(n), .. } => vec![n.s.clone()],
            SK::Let { pat: Pat::Tuple(ns), .. } => ns.iter().map(|n| n.s.clone()).collect(),
            _ => vec![],
        }));
        if let Some(Ty::Adt(a, _)) = self.fc.this.map(|t| self.p.locals[t].ty.clone()) {
            outer.push("this".into());
            outer.extend(self.p.adts[a].variants.iter().filter(|_| !self.p.adts[a].is_enum).flat_map(|v| v.fields.iter().map(|f| f.name.clone())));
        }
        for id in ids {
            self.inner.insert(id, (self.fc.funs.clone(), outer.clone()));
        }
    }
    pub fn inner_fn(&self, n: &str) -> Option<FnId> {
        self.fc.funs.iter().rev().find(|x| x.0 == n).map(|x| x.1)
    }

    fn type_test_would(&self, test: &ast::Expr, rest: &ast::Expr) -> bool {
        self.type_test(test, rest, None, test.span).is_some()
    }

    /// Returns true if control never gets past the statement.
    fn stmt(&mut self, s: &ast::Stmt, out: &mut Vec<HStmt>) -> bool {
        match &s.kind {
            // Declared when the block started.
            SK::Fun(_) => false,
            SK::Expr(e) => {
                let h = self.expr(e, &Exp::Discard);
                if matches!(h.kind, HK::Int(_) | HK::Float(_) | HK::Str(_) | HK::Bin(..) | HK::Var { .. } | HK::Bool(_)) && !matches!(h.ty, Ty::Error) {
                    let mut d = Diag::warning("unused-value", h.span, "this value is computed but never used");
                    if matches!(h.kind, HK::Bin(BinOp::Eq, ..)) {
                        d = d.help("to assign, use a single `=`");
                    }
                    self.err(d);
                }
                let never = matches!(self.shallow(&h.ty), Ty::Never);
                out.push(HStmt::Expr(h));
                never
            }
            SK::Let { mutable, pat: Pat::Name(n), ty: Some(t), init: ast::Expr { kind: EK::Later, span } } => {
                let t = self.ty(t);
                let id = self.local(&n.s, t.clone(), n.span, LocalKind::Let, Mode::Own, *mutable);
                out.push(HStmt::Let(id, hx(HK::Later, t, *span)));
                false
            }
            SK::Let { mutable, pat, ty, init } => {
                self.lent(init);
                let h = match ty {
                    Some(t) => {
                        let t = self.ty(t);
                        let mut h = self.check(init, &t);
                        if !matches!(h.ty, Ty::Never | Ty::Error) {
                            h.ty = t;
                        }
                        h
                    }
                    None => {
                        let h = self.expr(init, &Exp::Any);
                        // `var cur = head` after a check of `head`: `cur` may still become null later.
                        let checked = *mutable && matches!(pat, Pat::Name(_)) && !matches!(init.kind, EK::NotNull(_));
                        let place = matches!(&h.kind, HK::NotNull(b) if self.path(b).is_some_and(|k| self.loose(k.0, &k.1)));
                        if checked && place {
                            let (t, at) = (Ty::Nullable(Box::new(h.ty.clone())), h.span);
                            hx(HK::Wrap(bx(h)), t, at)
                        } else {
                            h
                        }
                    }
                };
                let never = matches!(h.ty, Ty::Never);
                match pat {
                    Pat::Name(n) => {
                        let looks = self.looks_only(&h);
                        let id = self.local(&n.s, h.ty.clone(), n.span, LocalKind::Let, if looks { Mode::Read } else { Mode::Own }, *mutable);
                        if self.p.autos.contains(&n.span) {
                            // `int now = 0;` in an object without a class
                            self.loose_names.insert(n.s.clone());
                            self.autos.insert(id);
                        }
                        if looks && h.root().is_some_and(|r| self.steady(r)) {
                            self.p.steady.insert(id);
                        }
                        // `val x: Int? = 5` is known to hold a value.
                        let maybe = matches!(ty, Some(t) if matches!(&t.kind, TypeKind::Named(n, _) if n.starts_with("Optional")));
                        if matches!(h.kind, HK::Wrap(_)) && !maybe {
                            self.fc.narrowed.insert(id);
                        }
                        out.push(HStmt::Let(id, h));
                    }
                    Pat::Tuple(names) if self.record(&h.ty, names.len()).is_some() => {
                        let (a, ts) = self.record(&h.ty, names.len()).unwrap();
                        let whole = self.local("$whole", h.ty.clone(), s.span, LocalKind::Let, Mode::Own, false);
                        out.push(HStmt::Let(whole, h));
                        for (i, (n, t)) in names.iter().zip(ts).enumerate() {
                            if n.s != "_" {
                                let from = self.var(whole, n.span);
                                let id = self.local(&n.s, t.clone(), n.span, LocalKind::Let, Mode::Own, *mutable);
                                out.push(HStmt::Let(id, hx(HK::Field(bx(from), a, i), t, n.span)));
                            }
                        }
                    }
                    Pat::Tuple(names) => {
                        let ts = self.parts(&h.ty, names.len(), s.span);
                        let ids = names
                            .iter()
                            .zip(ts)
                            .map(|(n, t)| self.local(&n.s, t, n.span, LocalKind::Let, Mode::Own, *mutable))
                            .collect();
                        out.push(HStmt::LetTuple(ids, h));
                    }
                }
                never
            }
            SK::Assign { target, op, value } => {
                self.assign(target, *op, value, s.span, out);
                false
            }
            SK::While { label, cond, body, step } => {
                let after = ast::Expr { kind: EK::Block(step.clone().unwrap_or(ast::Block { stmts: vec![], span: s.span })), span: s.span };
                self.forget_assigned(&[cond, body, &after]);
                let before = self.fc.narrowed.clone();
                let c = self.check(cond, &Ty::Bool);
                let (yes, no) = self.facts(&c);
                self.fc.narrowed.extend(yes);
                self.enter_loop(label, step.clone());
                let mut b = self.discard(body);
                if let (Some(step), false) = (step, matches!(b.ty, Ty::Never)) {
                    let then = self.block(step, &Exp::Discard);
                    let span = b.span;
                    b = hx(HK::Block(vec![HStmt::Expr(b), HStmt::Expr(then)], None), Ty::Unit, span);
                }
                let ctx = self.fc.loops.pop().unwrap();
                self.fc.narrowed = before;
                let no = if no.iter().any(|x| *x > LocalId::MAX / 2) { self.facts(&c).1 } else { no };
                let forever = matches!(c.kind, HK::Bool(true)) && !ctx.has_break;
                if !ctx.has_break {
                    self.fc.narrowed.extend(no);
                }
                out.push(HStmt::While { id: ctx.id, cond: c, body: b });
                forever
            }
            SK::For { label, mode, pat, ty, iter, body } => {
                self.for_loop(*mode, pat, ty.as_ref(), iter, s.span, out, |cx| {
                    cx.forget_assigned(&[body]);
                    cx.enter_loop(label, None);
                    let b = cx.discard(body);
                    let id = cx.fc.loops.pop().unwrap().id;
                    (id, b)
                });
                false
            }
        }
    }

    fn enter_loop(&mut self, label: &Option<ast::Name>, step: Option<ast::Block>) {
        self.labels += 1;
        if let Some(l) = label {
            if self.fc.loops.iter().any(|x| x.label.as_ref() == Some(&l.s)) {
                self.err(Diag::error("duplicate", l.span, format!("a loop around this one is already called `{}`", l.s)));
            }
        }
        let (scopes, finals) = (self.fc.scopes.len(), self.fc.finals.len());
        self.fc.loops.push(LoopCtx { id: self.labels, label: label.as_ref().map(|l| l.s.clone()), step, scopes, finals, ..LoopCtx::default() });
    }

    /// `break` and `continue`, with everything that has to happen on the way out.
    fn jump(&mut self, brk: bool, label: &Option<ast::Name>, span: Span) -> HExpr {
        let mut found = None;
        for (i, l) in self.fc.loops.iter().enumerate().rev() {
            if l.barrier {
                self.err(Diag::error("not-in-loop", span, "cannot jump out of a lambda with `break` or `continue`"));
                return self.bad(span);
            }
            if label.as_ref().is_none_or(|n| l.label.as_ref() == Some(&n.s)) {
                found = Some(i);
                break;
            }
        }
        let Some(i) = found else {
            let d = match label {
                Some(l) if !self.fc.loops.is_empty() => Diag::error("not-in-loop", l.span, format!("no loop around this is called `{}`", l.s))
                    .help(format!("put the name in front of the loop: `{}: for (...) {{ ... }}`", l.s)),
                _ => Diag::error("not-in-loop", span, "this is not inside a loop"),
            };
            self.err(d);
            return self.bad(span);
        };
        let l = &mut self.fc.loops[i];
        l.has_break |= brk;
        let (id, step, scopes, finals) = (l.id, l.step.clone(), l.scopes, l.finals);
        let (mut out, mut left) = self.run_finals(finals);
        if let (Some(step), false, false) = (step, brk, left) {
            let cut = self.fc.loops.split_off(i);
            let inner = self.fc.scopes.split_off(scopes);
            let h = self.block(&step, &Exp::Discard);
            self.fc.loops.extend(cut);
            self.fc.scopes.extend(inner);
            left = matches!(h.ty, Ty::Never);
            out.push(HStmt::Expr(h));
        }
        let go = hx(if brk { HK::Break(id) } else { HK::Continue(id) }, Ty::Never, span);
        if out.is_empty() {
            return go;
        }
        hx(HK::Block(out, if left { None } else { Some(bx(go)) }), Ty::Never, span)
    }

    /// The `finally` blocks that run when control leaves them from here, and
    /// whether one of them itself goes elsewhere.
    fn run_finals(&mut self, keep: usize) -> (Vec<HStmt>, bool) {
        let mut out = vec![];
        for i in (keep..self.fc.finals.len()).rev() {
            let h = self.run_final(i);
            let never = matches!(h.ty, Ty::Never);
            out.push(HStmt::Expr(h));
            if never {
                return (out, true);
            }
        }
        (out, false)
    }
    /// Check a `finally` block as if it stood outside its `try`.
    fn run_final(&mut self, i: usize) -> HExpr {
        let finals = self.fc.finals.split_off(i);
        let f = &finals[0];
        let loops = self.fc.loops.split_off(f.loops);
        let handlers = self.fc.handlers.split_off(f.handlers);
        let scopes = self.fc.scopes.split_off(f.scopes);
        let cover = std::mem::replace(&mut self.fc.cover, f.cover);
        let h = self.block(&f.cleanup, &Exp::Discard);
        self.fc.cover = cover;
        self.fc.scopes.extend(scopes);
        self.fc.handlers.extend(handlers);
        self.fc.loops.extend(loops);
        self.fc.finals.extend(finals);
        h
    }

    /// `try { } finally { }`, where `body` may be a whole `try`/`catch`.
    fn finally(&mut self, body: &ast::Expr, cleanup: &ast::Block, exp: &Exp, span: Span) -> HExpr {
        let before = self.fc.narrowed.clone();
        let whole = ast::Expr { kind: EK::Block(cleanup.clone()), span };
        self.forget_assigned(&[body, &whole]);
        let at = self.fc.finals.len();
        self.fc.finals.push(Final {
            cleanup: cleanup.clone(),
            loops: self.fc.loops.len(),
            handlers: self.fc.handlers.len(),
            scopes: self.fc.scopes.len(),
            cover: self.fc.cover,
        });
        self.fc.handlers.push(Handlers { kind: Catches::Passing, list: vec![] });
        let plain = matches!(body.kind, EK::Block(_));
        self.fc.cover += plain as usize;
        let mut b = self.expr(body, exp);
        self.fc.cover -= plain as usize;
        let passing = self.fc.handlers.pop().unwrap().list;
        let ty = b.ty.clone();
        let mut catches = vec![];
        self.fc.narrowed.retain(|x| before.contains(x));
        for (label, err, _) in passing {
            let err = self.shallow(&err);
            let var = self.local("$error", err.clone(), span, LocalKind::Let, Mode::Own, false);
            let h = self.run_final(at);
            let handler = if matches!(h.ty, Ty::Never) {
                h
            } else {
                let e = self.var(var, span);
                // It goes on from outside of this `try`.
                let mine = self.fc.finals.split_off(at);
                let to = self.throw_to(&err, span, false);
                self.fc.finals.extend(mine);
                let again = match to {
                    Some(to) => hx(HK::Throw(bx(e), to), Ty::Never, span),
                    None => self.bad(span),
                };
                hx(HK::Block(vec![HStmt::Expr(h)], Some(bx(again))), Ty::Never, span)
            };
            catches.push(HCatch { label, err, var, handler });
        }
        if !catches.is_empty() {
            b = hx(HK::TryCatch { body: bx(b), catches }, ty.clone(), span);
        }
        if matches!(self.shallow(&ty), Ty::Never) {
            self.fc.finals.truncate(at);
            return b;
        }
        let done = self.run_final(at);
        self.fc.finals.truncate(at);
        let never = matches!(done.ty, Ty::Never);
        if matches!(self.shallow(&ty), Ty::Unit) || matches!(exp, Exp::Discard) {
            return hx(HK::Block(vec![HStmt::Expr(b), HStmt::Expr(done)], None), if never { Ty::Never } else { Ty::Unit }, span);
        }
        let id = self.local("$result", ty.clone(), span, LocalKind::Let, Mode::Own, false);
        let r = self.var(id, span);
        let tail = if never { None } else { Some(bx(r)) };
        hx(HK::Block(vec![HStmt::Let(id, b), HStmt::Expr(done)], tail), if never { Ty::Never } else { ty }, span)
    }

    /// The field types of a data class with `n` fields.
    fn record(&self, t: &Ty, n: usize) -> Option<(AdtId, Vec<Ty>)> {
        let Ty::Adt(a, args) = self.shallow(t) else { return None };
        let d = &self.p.adts[a];
        let ok = d.data && !d.is_enum && d.variants[0].fields.len() == n;
        ok.then(|| (a, (0..n).map(|i| self.p.field_ty(a, &args, 0, i)).collect()))
    }

    /// Split a tuple type for `val (a, b) = ...`.
    fn parts(&mut self, t: &Ty, n: usize, span: Span) -> Vec<Ty> {
        let shown = self.show(t);
        match self.shallow(t) {
            Ty::Tuple(ts) if ts.len() == n => return ts,
            Ty::Error => {}
            Ty::Adt(a, _) if !self.p.adts[a].is_enum && !self.p.adts[a].data => {
                let d = Diag::error("type-mismatch", span, format!("cannot take `{shown}` apart, because it is not a `data class`")).help(format!("declare it as `data class {shown}(...)`, or read its fields"));
                self.err(d);
            }
            _ => self.err(Diag::error("type-mismatch", span, format!("cannot take `{shown}` apart into {n} names"))),
        }
        vec![Ty::Error; n]
    }

    /// Does this class or interface have a function called `n`?
    pub fn can_do(&self, t: &Ty, n: &str) -> bool {
        let ms = match t {
            Ty::Adt(a, _) => self.p.adts[*a].methods.clone(),
            Ty::Iface(i, _) => self.p.iface_methods(*i),
            Ty::Param(p) => self.p.tparams[*p].ifaces.iter().flat_map(|x| self.p.iface_methods(x.0)).collect(),
            _ => vec![],
        };
        ms.iter().any(|m| base(&self.p.fns[*m].name) == n && !self.p.fns[*m].is_static)
    }

    /// `for (x in thing)`, where `thing.next()` gives the next one, and `null` at the end.
    fn next_loop(&mut self, h: HExpr, pat: &Pat, span: Span, out: &mut Vec<HStmt>, body: impl FnOnce(&mut Self) -> (usize, HExpr)) {
        self.scoped(|cx| {
            let at = h.span;
            let from = if h.is_place() {
                h
            } else {
                let id = cx.local("$it", h.ty.clone(), at, LocalKind::Let, Mode::Own, true);
                out.push(HStmt::Let(id, h));
                cx.var(id, at)
            };
            let asks = cx.can_do(&cx.shallow(&from.ty), "hasNext").then(|| from.clone());
            let next = cx.method(from, &ast::Name { s: "next".into(), span: at }, &[], &[], &Exp::Any, at);
            // `hasNext()` says when it ends.
            let more = asks.map(|h| cx.method(h, &ast::Name { s: "hasNext".into(), span: at }, &[], &[], &Exp::Any, at));
            let t = match cx.shallow(&next.ty) {
                Ty::Nullable(t) if more.is_none() => *t,
                t if more.is_some() => t,
                t => {
                    if !matches!(t, Ty::Error) {
                        let d = Diag::error("not-iterable", at, format!("`next` gives `{}`, so this loop could never end", cx.show(&t))).help("let it give a nullable value, and `null` when there is nothing left");
                        cx.err(d);
                    }
                    Ty::Error
                }
            };
            cx.scoped(|cx| {
                let mut first = vec![];
                let whole = match pat {
                    Pat::Name(n) => cx.local(&n.s, t.clone(), n.span, LocalKind::Let, Mode::Own, false),
                    Pat::Tuple(ns) => {
                        let whole = cx.local("$whole", t.clone(), span, LocalKind::Let, Mode::Own, false);
                        let from = |cx: &mut Self, n: &ast::Name| cx.var(whole, n.span);
                        if let Some((a, ts)) = cx.record(&t, ns.len()) {
                            for (i, (n, t)) in ns.iter().zip(ts).enumerate().filter(|x| x.1.0.s != "_") {
                                let part = hx(HK::Field(bx(from(cx, n)), a, i), t.clone(), n.span);
                                first.push(HStmt::Let(cx.local(&n.s, t, n.span, LocalKind::Let, Mode::Own, false), part));
                            }
                        } else {
                            let ts = cx.parts(&t, ns.len(), span);
                            let all = cx.var(whole, span);
                            let ids = ns.iter().zip(ts).map(|(n, t)| cx.local(&n.s, t, n.span, LocalKind::Let, Mode::Own, false)).collect();
                            first.push(HStmt::LetTuple(ids, all));
                        }
                        whole
                    }
                };
                let before = cx.fc.narrowed.clone();
                let (id, b) = body(cx);
                let after = std::mem::replace(&mut cx.fc.narrowed, before);
                cx.fc.narrowed.retain(|x| after.contains(x));
                let end = hx(HK::Break(id), Ty::Never, at);
                let ends = more.is_none();
                first.insert(0, HStmt::Let(whole, if ends { hx(HK::Elvis(bx(next), bx(end)), t, at) } else { next }));
                first.push(HStmt::Expr(b));
                let round = hx(HK::Block(first, None), Ty::Unit, span);
                out.push(HStmt::While { id, cond: more.unwrap_or_else(|| hx(HK::Bool(true), Ty::Bool, at)), body: round });
            })
        })
    }

    fn for_loop(&mut self, mode: Mode, pat: &Pat, said: Option<&ast::Type>, iter: &ast::Expr, span: Span, out: &mut Vec<HStmt>, body: impl FnOnce(&mut Self) -> (usize, HExpr)) {
        let mut kind = ForKind::Plain;
        let mut it = None;
        if let (EK::Call { callee, args, .. }, Pat::Tuple(ns)) = (&iter.kind, pat) {
            if let EK::Field { obj, name, safe: false } = &callee.kind {
                if name.s == "withIndex" && args.is_empty() && ns.len() == 2 {
                    let h = self.expr(obj, &Exp::Any);
                    if matches!(self.shallow(&h.ty), Ty::List(_)) {
                        kind = ForKind::Enumerate;
                    }
                    it = Some(h);
                }
            }
        }
        self.ends = it.is_none() && matches!(iter.kind, EK::Binary(..));
        let mut h = it.unwrap_or_else(|| self.expr(iter, &Exp::Any));
        if matches!(self.shallow(&h.ty), Ty::Nullable(_)) && self.is_get(&h) {
            h = self.sure(h);
        }
        // A class says itself what a loop over it gives.
        let named = |s: &str| ast::Name { s: s.into(), span: iter.span };
        let own = |t: &Ty| matches!(t, Ty::Adt(..) | Ty::Iface(..) | Ty::Param(_));
        let t = self.shallow(&h.ty);
        if own(&t) && self.can_do(&t, "iterator") {
            h = self.method(h, &named("iterator"), &[], &[], &Exp::Any, iter.span);
        }
        let t = self.shallow(&h.ty);
        if own(&t) && self.can_do(&t, "next") {
            return self.next_loop(h, pat, span, out, body);
        }
        if mode == Mode::Mut && matches!(self.shallow(&h.ty), Ty::Set(_) | Ty::Range | Ty::Str) {
            self.err(Diag::error("not-changeable", span, format!("the items of a `{}` cannot be changed in place", self.show(&h.ty))).help("remove `mutate`, and build a new collection instead"));
        }
        // What comes out of a channel belongs to the loop.
        let mode = if matches!(self.shallow(&h.ty), Ty::Handle(Handle::Channel, _)) { Mode::Own } else { mode };
        let elem = match self.shallow(&h.ty) {
            Ty::Handle(Handle::Channel, t) => *t,
            Ty::Range if matches!(&h.kind, HK::Range(lo, ..) if lo.ty == Ty::Char) => Ty::Char,
            Ty::List(t) if kind == ForKind::Enumerate => Ty::Tuple(vec![Ty::Int, *t]),
            Ty::List(t) | Ty::Set(t) => *t,
            Ty::Range => Ty::Int,
            Ty::Str => Ty::Char,
            Ty::Map(k, v) => {
                kind = ForKind::Pair;
                if matches!(pat, Pat::Name(_)) {
                    self.err(Diag::error("type-mismatch", span, "looping over a Map gives a key and a value").help("write `for ((key, value) in map)`"));
                }
                Ty::Tuple(vec![*k, *v])
            }
            Ty::Error => Ty::Error,
            t => {
                let mut d = Diag::error("not-iterable", h.span, format!("cannot loop over `{}`", self.show(&t)));
                if t == Ty::Int {
                    d = d.help("loop over a range: `for (i in 0..<n)`");
                } else if own(&t) {
                    d = d.help("give it a `function iterator()` that gives a list or a channel, or a `mutate function next()` that gives `null` at the end");
                } else if matches!(t, Ty::Nullable(_)) {
                    d = d.help("it might be null: add `?: []`, or check `!= null` first");
                }
                self.err(d);
                Ty::Error
            }
        };
        if let Some(t) = said {
            // `for (String name : names)`
            let want = self.ty(t);
            let up = match (self.shallow(&elem), self.shallow(&want)) {
                (Ty::Adt(a, _), Ty::Adt(b, _)) => a != b && self.p.descends(a, b),
                (e @ (Ty::Adt(..) | Ty::Iface(..)), Ty::Iface(i, _)) => self.implements(&e, i).is_some(),
                (Ty::Error, _) | (_, Ty::Error) => true,
                _ => false,
            };
            if !up && !self.try_unify(&elem, &want) {
                let (a, b) = (self.show(&elem), self.show(&want));
                self.err(Diag::error("type-mismatch", t.span, format!("the loop gives {}, not {}", an(&a), an(&b))).help(format!("write `{a}`, or leave the type out: `for (x in ...)`")));
            }
        }
        let steady = h.is_place() && h.root().is_some_and(|r| self.steady(r)) && mode == Mode::Read;
        self.scoped(|cx| {
            let mut taken = None;
            let ids = match pat {
                // `for ((x, y) in points)` over data classes
                Pat::Tuple(ns) if kind == ForKind::Plain && cx.record(&elem, ns.len()).is_some() => {
                    let (a, ts) = cx.record(&elem, ns.len()).unwrap();
                    let whole = cx.local("$whole", elem.clone(), span, LocalKind::Loop, mode, mode != Mode::Read);
                    let subs = ns
                        .iter()
                        .zip(ts)
                        .map(|(n, t)| if n.s == "_" { HPat::Wild } else { HPat::Bind(cx.local(&n.s, t, n.span, LocalKind::Pattern, mode, mode != Mode::Read)) })
                        .collect();
                    taken = Some((whole, HPat::Variant(a, 0, subs)));
                    vec![whole]
                }
                Pat::Name(n) => vec![cx.local(&n.s, elem, n.span, LocalKind::Loop, mode, mode != Mode::Read)],
                Pat::Tuple(ns) => {
                    if kind == ForKind::Plain {
                        kind = ForKind::Tuple;
                    }
                    let ts = cx.parts(&elem, ns.len(), span);
                    ns.iter()
                        .zip(ts)
                        .enumerate()
                        .map(|(i, (n, t))| {
                            // Map keys and list positions stay fixed even in `mutate` loops.
                            let fixed = i == 0 && mode == Mode::Mut && kind != ForKind::Tuple;
                            let m = if fixed { Mode::Read } else { mode };
                            cx.local(&n.s, t, n.span, LocalKind::Loop, m, m != Mode::Read)
                        })
                        .collect()
                }
            };
            if steady {
                cx.p.steady.extend(&ids);
            }
            let before = cx.fc.narrowed.clone();
            let (id, mut b) = body(cx);
            if let Some((whole, pat)) = taken {
                let subject = bx(cx.var(whole, span));
                let ty = b.ty.clone();
                b = hx(HK::When { mode, subject, arms: vec![HArm { pats: vec![pat], guard: None, body: b, span }] }, ty, span);
            }
            let after = std::mem::replace(&mut cx.fc.narrowed, before);
            cx.fc.narrowed.retain(|x| after.contains(x) || matches!(b.ty, Ty::Never));
            out.push(HStmt::For { id, mode, kind, ids, iter: h, body: b });
        })
    }

    fn assign(&mut self, target: &ast::Expr, op: Option<BinOp>, value: &ast::Expr, span: Span, out: &mut Vec<HStmt>) {
        let before = self.diags.len();
        self.assign_to(target, op, value, span, out);
        // `score = 5` without a `var score` before it
        if let (EK::Name(n), None, Some(d)) = (&target.kind, op, self.diags.get_mut(before)) {
            if d.code == "unknown-name" && d.span == target.span && d.help.is_none() {
                d.help = Some(format!("make it first: `var {n} = ...`"));
            }
        }
    }

    /// The class that the code is in.
    fn fc_class(&self) -> String {
        match self.fc.owner {
            Owner::Adt(a) => self.p.adts[a].name.clone(),
            _ => "this".into(),
        }
    }

    fn assign_to(&mut self, target: &ast::Expr, op: Option<BinOp>, value: &ast::Expr, span: Span, out: &mut Vec<HStmt>) {
        if let Some(h) = self.set_static(target, op, value, span) {
            out.push(HStmt::Expr(h));
            return;
        }
        // `(a, b) = (b, a)`
        if let (EK::Tuple(ts), None) = (&target.kind, op) {
            // `(a, b) = (b, a)` moves nothing out of its place.
            if let (EK::Tuple(vs), [a, b]) = (&value.kind, &ts[..]) {
                if let [x, y] = &vs[..] {
                    if crate::java::same_place(a, y) && crate::java::same_place(b, x) {
                        let before = self.diags.len();
                        // Afterwards each of them may be null again.
                        self.no_narrow = true;
                        let h = self.expr(a, &Exp::Any);
                        self.no_narrow = true;
                        let other = self.expr(b, &Exp::Any);
                        self.no_narrow = false;
                        for x in [&h, &other] {
                            self.changed(x);
                            if let HK::Var { id, .. } = x.kind {
                                self.fc.narrowed.remove(&id);
                            }
                        }
                        let ty = self.shallow(&h.ty);
                        if self.diags.len() > before {
                            return;
                        }
                        if !self.p.copyable(&ty) {
                            let ex = |kind| ast::Expr { kind, span };
                            let nm = |s: &str| ast::Name { s: s.into(), span };
                            let arg = crate::java::arg;
                            let call = match (&a.kind, &b.kind) {
                                (EK::Index(l, i), EK::Index(m, j)) if crate::java::same_place(l, m) => {
                                    let f = ex(EK::Field { obj: l.clone(), name: nm("swap"), safe: false });
                                    EK::Call { callee: Box::new(f), targs: vec![], args: vec![arg((**i).clone(), Mode::Read), arg((**j).clone(), Mode::Read)] }
                                }
                                _ => EK::Call { callee: Box::new(ex(EK::Name("$swap".into()))), targs: vec![], args: vec![arg(a.clone(), Mode::Mut), arg(b.clone(), Mode::Mut)] },
                            };
                            let h = self.expr(&ex(call), &Exp::Discard);
                            out.push(HStmt::Expr(h));
                            return;
                        }
                    }
                }
            }
            let h = self.expr(value, &Exp::Any);
            let tys = self.parts(&h.ty, ts.len(), span);
            let ids: Vec<LocalId> = tys.into_iter().map(|t| self.local("$new", t, span, LocalKind::Let, Mode::Own, false)).collect();
            out.push(HStmt::LetTuple(ids.clone(), h));
            for (t, id) in ts.iter().zip(ids) {
                let v = self.var(id, t.span);
                self.lowered.push(Some(v));
                let v = ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: t.span };
                self.assign(t, None, &v, span, out);
            }
            return;
        }
        // `board[x] = v` on a class that has a `set` function
        let mut again = None;
        if let EK::Index(b, i) = &target.kind {
            let nn = std::mem::replace(&mut self.no_narrow, false);
            let base = self.expr(b, &Exp::Any);
            self.no_narrow = nn;
            let ty = self.shallow(&base.ty);
            let low = |cx: &mut Self, h: HExpr| {
                let span = h.span;
                cx.lowered.push(Some(h));
                ast::Expr { kind: EK::Lowered(cx.lowered.len() - 1), span }
            };
            if matches!(ty, Ty::Adt(..) | Ty::Iface(..) | Ty::Param(_)) && self.has_method(&ty, "set", span) {
                let name = |s: &str| ast::Name { s: s.into(), span };
                let arg = |e: ast::Expr| ast::Arg { name: None, mode: Mode::Read, span: e.span, expr: e };
                let (mut at, mut value) = (crate::java::spread(i), value.clone());
                if let Some(op) = op {
                    // The index is worked out once.
                    let mut old_at = vec![];
                    for x in &mut at {
                        let h = self.expr(&x.expr, &Exp::Any);
                        let id = self.local("$at", h.ty.clone(), i.span, LocalKind::Let, Mode::Own, false);
                        out.push(HStmt::Let(id, h));
                        let (a, b) = (self.var(id, i.span), self.var(id, i.span));
                        x.expr = low(self, a);
                        old_at.push(arg(low(self, b)));
                    }
                    let old = self.method(base.clone(), &name("get"), &[], &old_at, &Exp::Any, target.span);
                    let r = self.expr(&value, &Exp::Any);
                    let new = self.arith(op, old, r, span);
                    value = low(self, new);
                }
                // `set` may keep the value, which needs no `own` in this short form.
                let mut args = at;
                args.push(arg(value));
                args.iter_mut().for_each(|a| a.mode = Mode::Read);
                let mut h = self.method(base, &name("set"), &[], &args, &Exp::Discard, span);
                if let HK::Call { args, .. } = &mut h.kind {
                    args.iter_mut().for_each(|a| a.needs_own = false);
                }
                out.push(HStmt::Expr(h));
                return;
            }
            let base = low(self, base);
            again = Some(ast::Expr { kind: EK::Index(Box::new(base), i.clone()), span: target.span });
        }
        // A property with a `set`
        let mut prop = None;
        match &target.kind {
            EK::Field { obj, name, safe: false } if self.setters.contains(&format!("$set_{}", name.s)) && self.type_ref(obj).is_none() && self.module(obj).is_none() => {
                let nn = std::mem::replace(&mut self.no_narrow, false);
                let base = self.expr(obj, &Exp::Any);
                self.no_narrow = nn;
                let ty = self.shallow(&base.ty);
                if self.has_method(&ty, &format!("$set_{}", name.s), span) {
                    prop = Some((base, name.clone()));
                } else {
                    let span = obj.span;
                    self.lowered.push(Some(base));
                    let obj = Box::new(ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span });
                    again = Some(ast::Expr { kind: EK::Field { obj, name: name.clone(), safe: false }, span: target.span });
                }
            }
            EK::Name(n) if self.setters.contains(&format!("$set_{n}")) && self.lookup(n).is_none() => {
                if let Some(this) = self.fc.this {
                    let ty = self.p.locals[this].ty.clone();
                    if self.has_method(&ty, &format!("$set_{n}"), span) {
                        prop = Some((self.var(this, target.span), ast::Name { s: n.clone(), span: target.span }));
                    }
                }
            }
            _ => {}
        }
        if let Some((base, name)) = prop {
            let mut value = value.clone();
            if let Some(op) = op {
                let old = self.field(base.clone(), &name, target.span);
                let want = old.ty.clone();
                let r = self.expr(&value, &Exp::Is(want));
                let new = self.arith(op, old, r, span);
                self.lowered.push(Some(new));
                value = ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: value.span };
            }
            let arg = ast::Arg { name: None, mode: Mode::Read, span: value.span, expr: value };
            let set = ast::Name { s: format!("$set_{}", name.s), span: name.span };
            let mut h = self.method(base, &set, &[], &[arg], &Exp::Discard, span);
            if let HK::Call { args, .. } = &mut h.kind {
                args.iter_mut().for_each(|a| a.needs_own = false);
            }
            out.push(HStmt::Expr(h));
            return;
        }
        let target = again.as_ref().unwrap_or(target);
        let was = target_local(self, target).map(|id| (id, self.p.locals[id].used));
        self.no_narrow = op.is_none();
        let t = self.expr(target, &Exp::Any);
        self.no_narrow = false;
        if let Some((id, used)) = was {
            // Writing to a variable is not using it.
            self.p.locals[id].used = used;
        }
        let ty = self.shallow(&t.ty);
        if let (HK::NotNull(b), None) = (&t.kind, op) {
            if matches!(&b.kind, HK::Field(_, a, i) if self.p.adts[*a].variants[0].fields[*i].held) {
                let v = self.check(value, &ty);
                let (b, at) = ((**b).clone(), v.span);
                let v = hx(HK::Wrap(bx(v)), b.ty.clone(), at);
                self.changed(&b);
                out.push(HStmt::Assign { target: b, op: None, value: v, span });
                return;
            }
        }
        if let HK::MapGet(m, k) = t.kind {
            let Ty::Nullable(vt) = ty else { return };
            let v = match op {
                None => self.check(value, &vt),
                Some(_) => {
                    let d = Diag::error("type-mismatch", t.span, "the key might be missing, so there may be nothing to update")
                        .help("write `map[key] = (map[key] ?: 0) + 1`");
                    self.err(d);
                    return;
                }
            };
            let call = self.runtime_call("$set", vec![*m, *k, v], Ty::Unit, span);
            out.push(HStmt::Expr(call));
            return;
        }
        if !t.is_place() {
            if !matches!(ty, Ty::Error) {
                let mut from = &t;
                while let HK::Field(b, ..) | HK::TupleField(b, _) | HK::Index(b, _) = &from.kind {
                    from = b;
                }
                let d = if matches!(from.kind, HK::Static(_)) {
                    Diag::error("bad-assignment", t.span, "this is a constant, so it can never change").help("work on a copy: `var mine = NAME.clone()`")
                } else if let (HK::Call { .. }, EK::Field { name, .. }) = (&t.kind, &target.kind) {
                    Diag::error("bad-assignment", t.span, format!("`{}` is worked out from other values, so it cannot be set", name.s)).help("change the values it is made from, or add a `mutate function` that does")
                } else {
                    Diag::error("bad-assignment", t.span, "this cannot be assigned to")
                };
                self.err(d);
            }
            return;
        }
        if let (Some(BinOp::Add), Ty::List(item) | Ty::Set(item)) = (op, &ty) {
            let v = self.expr(value, &Exp::Is(ty.clone()));
            let vt = self.shallow(&v.ty);
            let item = self.shallow(item);
            // `items += 3` adds one item, `items += [3, 4]` adds several.
            let one = !matches!(vt, Ty::List(_) | Ty::Set(_) | Ty::Error) || (matches!(item, Ty::List(_) | Ty::Set(_)) && self.probe(&vt, &item) && !self.probe(&vt, &ty));
            if one {
                let v = self.coerce(v, &item);
                let ret = if matches!(ty, Ty::Set(_)) { Ty::Bool } else { Ty::Unit };
                let call = self.runtime_call("add", vec![t, v], ret, span);
                out.push(HStmt::Expr(call));
                return;
            }
            let v = if matches!((&ty, &vt), (Ty::Set(_), Ty::List(_))) { self.runtime_call("toSet", vec![v], ty.clone(), span) } else { self.coerce(v, &ty) };
            let call = self.runtime_call("addAll", vec![t, v], Ty::Unit, span);
            out.push(HStmt::Expr(call));
            return;
        }
        // `head = head.next`: what is left of the old `head` goes away, so its `next` can be taken out.
        let mut taken = None;
        if op.is_none() && matches!(t.kind, HK::Field(..)) && matches!(ty, Ty::Nullable(_)) && !self.p.copyable(&ty) && crate::java::within(value, target) {
            let before = self.diags.len();
            self.no_narrow = true;
            let h = self.expr(value, &Exp::Any);
            self.no_narrow = false;
            if self.diags.len() > before {
                return;
            }
            if matches!(self.shallow(&h.ty), Ty::Nullable(_)) {
                let f = EK::Field { obj: Box::new(value.clone()), name: ast::Name { s: "take".into(), span: value.span }, safe: false };
                let f = ast::Expr { kind: f, span: value.span };
                taken = Some(ast::Expr { kind: EK::Call { callee: Box::new(f), targs: vec![], args: vec![] }, span: value.span });
            }
        }
        let value = taken.as_ref().unwrap_or(value);
        let v = match op {
            None => self.check(value, &ty),
            Some(op) => {
                let r = self.expr(value, &Exp::Any);
                let done = self.arith(op, t.clone(), r, span);
                match done.kind {
                    HK::Bin(op, _, r) if !matches!(ty, Ty::Nullable(_)) => {
                        let r = self.coerce(*r, &ty);
                        self.changed(&t);
                        out.push(HStmt::Assign { target: t, op: Some(op), value: r, span });
                        return;
                    }
                    _ => self.coerce(done, &ty),
                }
            }
        };
        if let HK::Var { id, .. } = t.kind {
            self.unknown_fields(id);
            if matches!(ty, Ty::Nullable(_)) {
                if matches!(v.kind, HK::Wrap(_)) {
                    self.fc.narrowed.insert(id);
                } else {
                    self.fc.narrowed.remove(&id);
                }
            }
        } else {
            self.changed(&t);
            if let (HK::Wrap(_), HK::Field(..)) = (&v.kind, &t.kind) {
                let id = self.spot(&t);
                self.fc.narrowed.extend(id);
            }
        }
        out.push(HStmt::Assign { target: t, op: None, value: v, span });
    }

    /// Before a loop, drop null-checks on variables the loop reassigns.
    fn forget_assigned(&mut self, es: &[&ast::Expr]) {
        self.forget_loose();
        let mut names = HashSet::new();
        for e in es {
            assigned(e, &self.splices, &mut names);
        }
        for n in names {
            if let Some(id) = self.lookup(&n.0).filter(|_| n.1 != Change::Part) {
                self.fc.narrowed.remove(&id);
                self.unknown_fields(id);
            }
        }
    }

    /// Check for effect only; the result is `Unit` or `Nothing`.
    fn discard(&mut self, e: &ast::Expr) -> HExpr {
        let h = self.expr(e, &Exp::Discard);
        if matches!(self.shallow(&h.ty), Ty::Never) || matches!(h.kind, HK::Block(_, None)) {
            return h;
        }
        let span = h.span;
        hx(HK::Block(vec![HStmt::Expr(h)], None), Ty::Unit, span)
    }
    fn branch(&mut self, e: &ast::Expr, exp: &Exp) -> HExpr {
        match (exp, &e.kind) {
            (Exp::Discard, _) => self.discard(e),
            // `{ }` after `if (...)` parses as a block already.
            _ => self.expr(e, exp),
        }
    }

    /// The nested loops of a comprehension, adding each result to `acc`.
    fn comp_loops(&mut self, loops: &[ast::CompLoop], body: &[(&ast::Expr, &Ty)], acc: LocalId, span: Span, out: &mut Vec<HStmt>) {
        let (l, rest) = loops.split_first().unwrap();
        self.for_loop(Mode::Read, &l.pat, None, &l.iter, span, out, |cx| {
            cx.forget_loose();
            let c = l.cond.as_ref().map(|c| cx.check(c, &Ty::Bool));
            if let Some(c) = &c {
                { let f = cx.facts(c).0; cx.fc.narrowed.extend(f); }
            }
            let mut inner = vec![];
            if rest.is_empty() {
                cx.fc.loops.push(LoopCtx { barrier: true, ..LoopCtx::default() });
                let mut args = vec![];
                for (e, t) in body {
                    let h = cx.check(e, t);
                    args.push(h);
                }
                cx.fc.loops.pop();
                args.insert(0, cx.var(acc, span));
                let f = if body.len() == 2 { "$set" } else { "add" };
                inner.push(HStmt::Expr(cx.runtime_call(f, args, Ty::Unit, span)));
            } else {
                cx.comp_loops(rest, body, acc, span, &mut inner);
            }
            let inner = hx(HK::Block(inner, None), Ty::Unit, span);
            cx.labels += 1;
            let whole = match c {
                Some(c) => hx(HK::If(bx(c), bx(inner), None), Ty::Unit, span),
                None => inner,
            };
            (cx.labels, whole)
        });
    }

    /// How to see a variable as a more precise type while `bodies` run: read-only,
    /// or changeable if they change it. None if they give it a new value.
    fn narrow_mode(&self, n: &str, bodies: &[&ast::Expr]) -> Option<Mode> {
        let l = &self.p.locals[self.lookup(n)?];
        let ty = match self.shallow(&l.ty) {
            Ty::Nullable(t) => self.shallow(&t),
            t => t,
        };
        if !matches!(ty, Ty::Iface(..)) && !matches!(ty, Ty::Adt(a, _) if self.p.extended(a)) {
            return None;
        }
        let mut names = HashSet::new();
        bodies.iter().for_each(|b| assigned(b, &self.splices, &mut names));
        let did = |c| names.contains(&(n.to_string(), c));
        if did(Change::Set) {
            return None;
        }
        Some(if l.mutable && (did(Change::Arg) || did(Change::Part)) { Mode::Mut } else { Mode::Read })
    }

    /// In `when (x) { is Dog -> ... }`, `x` is a `Dog` inside that case.
    fn narrow_arms(&self, mode: Mode, subject: &ast::Expr, arms: &[ast::Arm]) -> Option<(Mode, Vec<ast::Arm>)> {
        let EK::Name(n) = &subject.kind else { return None };
        if mode != Mode::Read || !arms.iter().any(|a| matches!(&a.pats[..], [ast::Pattern { kind: ast::PK::Typed(_, x), .. }] if x.s == "_")) {
            return None;
        }
        let bodies: Vec<&ast::Expr> = arms.iter().flat_map(|a| a.guard.iter().chain([&a.body])).collect();
        let mode = self.narrow_mode(n, &bodies)?;
        let mut arms = arms.to_vec();
        for a in &mut arms {
            if let [ast::Pattern { kind: ast::PK::Typed(_, x), .. }] = &mut a.pats[..] {
                if x.s == "_" {
                    *x = ast::Name { s: n.clone(), span: subject.span };
                }
            }
        }
        Some((mode, arms))
    }

    /// `if (x is Circle && ...) a else b` is `when (x) { Circle x if ... -> a  else -> b }`,
    /// so inside `a` the variable has the more precise type.
    fn type_test(&self, cond: &ast::Expr, then: &ast::Expr, els: Option<&ast::Expr>, span: Span) -> Option<ast::Expr> {
        let (test, guard) = match &cond.kind {
            EK::Binary(BinOp::And, a, b) if matches!(a.kind, EK::Is(..)) => (&**a, Some((**b).clone())),
            _ => (cond, None),
        };
        // `if (n > 0 && pet is Dog && ...)`: looking at a variable first makes no difference.
        let (test, guard) = if matches!(test.kind, EK::Is(..)) { (test.clone(), guard) } else {
            let mut all = vec![];
            conjuncts(cond, &mut all);
            let at = all.iter().position(|e| matches!(&e.kind, EK::Is(x, _) if matches!(x.kind, EK::Name(_))))?;
            let test = all.remove(at);
            let EK::Is(x, _) = &test.kind else { unreachable!() };
            let me = |e: &ast::Expr| matches!((&e.kind, &x.kind), (EK::Name(a), EK::Name(b)) if a == b);
            all.retain(|e| !matches!(&e.kind, EK::Binary(BinOp::Ne, a, b) if me(a) && matches!(b.kind, EK::Null)));
            let guard = all.into_iter().reduce(|a, b| ast::Expr { span: a.span.to(b.span), kind: EK::Binary(BinOp::And, Box::new(a), Box::new(b)) });
            (test, guard)
        };
        let EK::Is(x, t) = &test.kind else { return None };
        let EK::Name(n) = &x.kind else { return None };
        let bodies: Vec<&ast::Expr> = guard.iter().chain([then]).chain(els).collect();
        let mode = self.narrow_mode(n, &bodies)?;
        let name = ast::Name { s: n.clone(), span: x.span };
        let hit = ast::Pattern { kind: ast::PK::Typed(t.clone(), name), span: test.span };
        let nothing = ast::Expr { kind: EK::Block(ast::Block { stmts: vec![], span }), span };
        let other = ast::Pattern { kind: ast::PK::Wild, span };
        let arms = vec![
            ast::Arm { pats: vec![hit], guard, body: then.clone(), span: then.span },
            ast::Arm { pats: vec![other], guard: None, body: els.cloned().unwrap_or(nothing), span },
        ];
        Some(ast::Expr { kind: EK::When { mode, subject: Some(x.clone()), arms }, span })
    }

    /// `List<List<Dog>>`
    fn never_null(&mut self, t: &Ty) -> bool {
        match self.shallow(t) {
            Ty::List(t) => self.never_null(&t),
            Ty::Nullable(_) | Ty::Var(_) | Ty::Error => false,
            _ => true,
        }
    }

    // ---- expressions ----
    pub fn expr(&mut self, e: &ast::Expr, exp: &Exp) -> HExpr {
        let h = self.expr_of(e, exp);
        if let Some(m) = &mut self.marks {
            m.types.push((e.span, h.ty.clone()));
        }
        h
    }
    fn expr_of(&mut self, e: &ast::Expr, exp: &Exp) -> HExpr {
        if let Some(h) = self.use_static(e, exp) {
            return h;
        }
        let span = e.span;
        let want = match exp {
            Exp::Is(t) => Some(self.shallow(t)),
            _ => None,
        };
        // Look through `T?` for literals and lambdas.
        let want_in = match &want {
            Some(Ty::Nullable(t)) => Some(self.shallow(t)),
            w => w.clone(),
        };
        match &e.kind {
            EK::Int(n) => hx(HK::Int(*n), Ty::Int, span),
            EK::Float(n) => hx(HK::Float(*n), Ty::Float, span),
            EK::Bool(b) => hx(HK::Bool(*b), Ty::Bool, span),
            EK::Char(c) => hx(HK::Char(*c), Ty::Char, span),
            EK::Str(s) => hx(HK::Str(s.clone()), Ty::Str, span),
            EK::Null => {
                let t = self.fresh();
                hx(HK::Null, Ty::Nullable(Box::new(t)), span)
            }
            EK::Template(ps) => {
                let ps = ps
                    .iter()
                    .map(|p| match p {
                        ast::TemplatePart::Lit(s) => TPart::Lit(s.clone()),
                        ast::TemplatePart::Code(e) => TPart::Code(self.expr(e, &Exp::Any)),
                    })
                    .collect();
                hx(HK::Template(ps), Ty::Str, span)
            }
            EK::This => match self.fc.this {
                Some(id) => self.var(id, span),
                None => {
                    self.err(Diag::error("no-this", span, "`this` only exists inside methods"));
                    self.bad(span)
                }
            },
            EK::Name(n) if n.starts_with('$') && self.splice(n).is_some() => {
                let e = self.splice(n).unwrap();
                let frame = self.splices.pop().unwrap();
                let h = self.expr(&e, exp);
                self.splices.push(frame);
                h
            }
            EK::Step(does, gives) => {
                let plain = matches!(exp, Exp::Discard) || want_in.as_ref().is_some_and(|t| matches!(self.shallow(t), Ty::Unit));
                let mut out = vec![];
                let mut h = if plain {
                    self.stmt(does, &mut out);
                    hx(HK::Block(out, None), Ty::Unit, span)
                } else {
                    self.expr(gives, exp)
                };
                let text = match &h.kind {
                    HK::Block(ss, _) => ss.iter().find_map(|s| if let HStmt::Assign { target, .. } = s { Some(target.ty.clone()) } else { None }),
                    _ => None,
                };
                if let Some(t) = text.map(|t| self.shallow(&t)).filter(|t| !matches!(t, Ty::Int | Ty::Float | Ty::Char | Ty::Adt(..) | Ty::Param(_) | Ty::Error)) {
                    self.err(Diag::error("type-mismatch", span, format!("`++` and `--` count numbers, but this is {}", an(&self.show(&t)))).help("add to it with `+=`"));
                    h = self.bad(span);
                }
                h
            }
            EK::Lowered(i) => self.lowered[*i].take().expect("receiver used once"),
            EK::Later => {
                self.err(Diag::error("syntax", span, "this needs a starting value").help("add `= ...`"));
                self.bad(span)
            }
            EK::As(_, t, _) if self.p.nulls.contains(&span) && matches!(&want_in, Some(t) if self.never_null(t)) => {
                let mut of = self.ty(t);
                while let Ty::List(t) = of {
                    of = *t;
                }
                let n = self.show(&of).trim_end_matches('?').to_string();
                self.err(Diag::error("maybe-null", span, format!("this list would be full of `null`, but a `{n}` is never null"))
                    .help(format!("say that places may be empty: `{n}?[] items = new {n}[5]`; or start with an empty list and `add` to it: `List<{n}> items = []`")));
                self.bad(span)
            }
            EK::As(x, t, maybe) => self.cast(x, t, *maybe, span, Mode::Own, |e, _| e),
            EK::Refer(of, name) => {
                // `Calc c = Math::max;` for an interface with one function
                if let Some(Ty::Iface(i, _)) = &want_in {
                    let open: Vec<FnId> = self.p.iface_methods(*i).into_iter().filter(|m| self.p.fns[*m].ast.as_ref().is_some_and(|f| matches!(f.body, ast::FnBody::None))).collect();
                    if let [m] = open[..] {
                        let ex = |kind| ast::Expr { kind, span };
                        let names: Vec<String> = (0..self.p.fns[m].params.len()).map(|i| format!("$a{i}")).collect();
                        let args = names.iter().map(|n| crate::java::arg(ex(EK::Name(n.clone())), Mode::Read)).collect();
                        let call = ex(EK::Call { callee: Box::new(e.clone()), targs: vec![], args });
                        let params = names.into_iter().map(|s| ast::LambdaParam { pat: Pat::Name(ast::Name { s, span }), ty: None }).collect();
                        let body = ast::Block { span, stmts: vec![ast::Stmt { span, kind: SK::Expr(call) }] };
                        return self.expr(&ex(EK::Lambda(ast::Lambda { whole: false, open: false, params: Some(params), body })), exp);
                    }
                }
                self.refer_fn(of, name, want_in, span)
            }
            EK::Inlined(b) => {
                let nn = std::mem::replace(&mut self.no_narrow, false);
                self.fc.loops.push(LoopCtx { barrier: true, ..LoopCtx::default() });
                let h = self.expr(b, exp);
                self.fc.loops.pop();
                self.no_narrow = nn;
                h
            }
            EK::Name(n) if self.hole(n) => {
                self.offer_names(want.as_ref());
                self.bad(span)
            }
            EK::Name(n) => self.name(n, span),
            EK::Lambda(ast::Lambda { params: None, body, .. }) if body.stmts.is_empty() && matches!(want_in, Some(Ty::Set(_))) => {
                self.expr(&ast::Expr { kind: EK::List(vec![]), span }, exp)
            }
            EK::List(es) => {
                if let Some(Ty::Set(t)) = want_in {
                    let xs = self.check(e, &Ty::List(t.clone()));
                    return self.runtime_call("toSet", vec![xs], Ty::Set(t), span);
                }
                let t = match want_in {
                    Some(Ty::List(t)) => *t,
                    _ => self.fresh(),
                };
                if es.iter().any(|e| matches!(e.kind, EK::Null)) && matches!(self.shallow(&t), Ty::Var(_)) {
                    let inner = self.fresh();
                    self.unify(&t, &Ty::Nullable(Box::new(inner)));
                }
                // `[Dog(), Cat()]` is a list of what they have in common.
                let start = self.shallow(&t);
                let mut done = vec![];
                if let (Ty::Var(_), Some(first)) = (&start, es.first()) {
                    let h = self.expr(first, &Exp::Is(t.clone()));
                    if matches!(self.shallow(&h.ty), Ty::Adt(a, _) if self.p.in_family(a)) {
                        done.push(h);
                        for e in &es[1..] {
                            let h = self.expr(e, &Exp::Any);
                            done.push(h);
                        }
                        let ty = self.join(done.iter_mut().collect(), &Exp::Any);
                        return hx(HK::List(done), Ty::List(Box::new(ty)), span);
                    }
                    done.push(self.coerce(h, &t));
                }
                for e in &es[done.len()..] {
                    let before = self.diags.len();
                    let h = self.check(e, &t);
                    // The type came from the first item, not from something the user wrote.
                    if let (Ty::Var(_), Some(d)) = (&start, self.diags.get_mut(before)) {
                        if d.code == "type-mismatch" && d.span == e.span {
                            d.help = Some("all items of a list have the same type, which the first one decides; to mix them, use tuples `(1, \"a\")`, an enum or an interface".into());
                        }
                    }
                    done.push(h);
                }
                hx(HK::List(done), Ty::List(Box::new(t)), span)
            }
            EK::Map(es) => {
                let (k, v) = match want_in {
                    Some(Ty::Map(k, v)) => (*k, *v),
                    _ => (self.fresh(), self.fresh()),
                };
                self.require(&k, Bound::Hashable, span);
                let es = es.iter().map(|(a, b)| (self.check(a, &k), self.check(b, &v))).collect();
                hx(HK::MapLit(es), Ty::Map(Box::new(k), Box::new(v)), span)
            }
            EK::Comp { .. } if matches!(want_in, Some(Ty::Set(_))) => {
                let Some(Ty::Set(t)) = want_in else { unreachable!() };
                let xs = self.check(e, &Ty::List(t.clone()));
                self.runtime_call("toSet", vec![xs], Ty::Set(t), span)
            }
            EK::MapComp { key, value, loops } => {
                let (k, v) = match want_in {
                    Some(Ty::Map(k, v)) => (*k, *v),
                    _ => (self.fresh(), self.fresh()),
                };
                self.require(&k, Bound::Hashable, span);
                let map = Ty::Map(Box::new(k.clone()), Box::new(v.clone()));
                let mut out = vec![];
                self.scoped(|cx| {
                    let acc = cx.local("$out", map.clone(), span, LocalKind::Let, Mode::Own, true);
                    out.push(HStmt::Let(acc, hx(HK::MapLit(vec![]), map.clone(), span)));
                    cx.comp_loops(loops, &[(key, &k), (value, &v)], acc, span, &mut out);
                    let done = cx.var(acc, span);
                    hx(HK::Block(out, Some(bx(done))), map, span)
                })
            }
            EK::Comp { body, loops } => {
                let t = match want_in {
                    Some(Ty::List(t)) => *t,
                    _ => self.fresh(),
                };
                let list = Ty::List(Box::new(t.clone()));
                let mut out = vec![];
                self.scoped(|cx| {
                    let acc = cx.local("$out", list.clone(), span, LocalKind::Let, Mode::Own, true);
                    out.push(HStmt::Let(acc, hx(HK::List(vec![]), list.clone(), span)));
                    cx.comp_loops(loops, &[(body, &t)], acc, span, &mut out);
                    let done = cx.var(acc, span);
                    hx(HK::Block(out, Some(bx(done))), list, span)
                })
            }
            EK::Tuple(es) => {
                let want: Vec<Exp> = match want_in {
                    Some(Ty::Tuple(ts)) if ts.len() == es.len() => ts.into_iter().map(Exp::Is).collect(),
                    _ => vec![Exp::Any; es.len()],
                };
                let es: Vec<HExpr> = es
                    .iter()
                    .zip(want)
                    .map(|(e, w)| match w {
                        Exp::Is(t) => {
                            let mut h = self.check(e, &t);
                            h.ty = t;
                            h
                        }
                        w => self.expr(e, &w),
                    })
                    .collect();
                let ts = es.iter().map(|e| e.ty.clone()).collect();
                hx(HK::Tuple(es), Ty::Tuple(ts), span)
            }
            EK::Unary(UnOp::Not, x) => {
                let h = self.expr(x, &Exp::Is(Ty::Bool));
                let t = self.shallow(&h.ty);
                if self.can_do(&t, "not") {
                    return self.method(h, &ast::Name { s: "not".into(), span }, &[], &[], exp, span);
                }
                let h = self.coerce(h, &Ty::Bool);
                hx(HK::Not(bx(h)), Ty::Bool, span)
            }
            EK::Unary(UnOp::Neg, x) => {
                let h = self.expr(x, exp);
                match (self.shallow(&h.ty), &h.kind) {
                    (Ty::Int, HK::Int(n)) => hx(HK::Int(-n), Ty::Int, span),
                    (t @ (Ty::Int | Ty::Float), _) => hx(HK::Neg(bx(h)), t, span),
                    (Ty::Error, _) => h,
                    (t, _) if self.can_do(&t, "unaryMinus") => self.method(h, &ast::Name { s: "unaryMinus".into(), span }, &[], &[], exp, span),
                    (t, _) => {
                        let mut d = Diag::error("type-mismatch", span, format!("cannot negate `{}`", self.show(&t)));
                        if let Ty::Adt(..) = t {
                            d = d.help(format!("define `function unaryMinus(): {}` in the class", self.show(&t)));
                        }
                        self.err(d);
                        self.bad(span)
                    }
                }
            }
            EK::Binary(op, l, r) => self.binary(*op, l, r, exp, span),
            EK::Call { callee, targs, args } => {
                let pre = std::mem::take(&mut self.pre);
                let h = self.call(callee, targs, args, exp, span);
                let first = std::mem::replace(&mut self.pre, pre);
                if first.is_empty() {
                    return h;
                }
                let ty = h.ty.clone();
                hx(HK::Block(first, Some(bx(h))), ty, span)
            }
            EK::Field { obj, name, safe } => self.field_expr(obj, name, *safe, span),
            EK::Index(b, i) => self.index(b, i, span),
            EK::NotNull(x) => {
                let h = self.expr(x, &Exp::Any);
                match self.shallow(&h.ty) {
                    Ty::Nullable(t) => hx(HK::NotNull(bx(h)), *t, span),
                    Ty::Error => h,
                    _ => {
                        self.err(Diag::warning("needless-null-check", span, "this can never be null, so `!!` does nothing"));
                        h
                    }
                }
            }
            EK::Lambda(l) => {
                if let Some(Ty::Iface(i, args)) = &want_in {
                    if let Some(c) = self.wrappers.get(i).copied() {
                        let t = self.p.field_ty(c, args, 0, 0);
                        let h = self.lambda(l, Some(t.clone()), span);
                        let h = self.coerce(h, &t);
                        if matches!(h.ty, Ty::Error) {
                            return h;
                        }
                        return hx(HK::New { adt: c, variant: 0, targs: args.clone(), args: vec![h] }, Ty::Adt(c, args.clone()), span);
                    }
                }
                self.lambda(l, want_in, span)
            }
            EK::If { cond, then, els } => {
                if let Some(w) = self.type_test(cond, then, els.as_deref(), span) {
                    return self.expr(&w, exp);
                }
                let c = self.check(cond, &Ty::Bool);
                let (yes, no) = self.facts(&c);
                let before = self.known_now();
                let value = !matches!(exp, Exp::Discard);
                let exp = if els.is_none() { &Exp::Discard } else { exp };
                self.fc.narrowed.extend(yes);
                let lone = els.is_none() && value && want.is_none();
                let mut t = if lone { self.expr(then, &Exp::Any) } else { self.branch(then, exp) };
                let after_then = self.know(before);
                self.fc.narrowed.extend(no);
                let mut f = els.as_ref().map(|e| self.branch(e, exp));
                let t_never = matches!(self.shallow(&t.ty), Ty::Never);
                let f_never = f.as_ref().is_some_and(|f| matches!(self.shallow(&f.ty), Ty::Never));
                if f_never {
                    self.know(after_then);
                } else if !t_never {
                    self.also(after_then);
                }
                let ty = match &mut f {
                    Some(f) => self.join(vec![&mut t, f], exp),
                    None => {
                        let needed = match &want {
                            Some(w) => !matches!(self.shallow(w), Ty::Unit | Ty::Error | Ty::Var(_)),
                            None => value && !matches!(self.shallow(&t.ty), Ty::Unit | Ty::Never | Ty::Error),
                        };
                        if needed {
                            let d = Diag::error("missing-else", span, "this `if` is used as a value, so it needs an `else`");
                            self.err(d.help("say what the value is otherwise: `if (...) a else b`"));
                            return self.bad(span);
                        }
                        Ty::Unit
                    }
                };
                hx(HK::If(bx(c), bx(t), f.map(bx)), ty, span)
            }
            EK::When { mode, subject, arms } => match subject {
                // `pet?.age = 5`, also when it is known that there is a pet
                Some(s) if matches!(arms.last(), Some(a) if matches!(&a.pats[..], [ast::Pattern { kind: ast::PK::Name(n, None), .. }] if n[0].s == "$there")) => {
                    self.no_narrow = true;
                    let h = self.expr(s, &Exp::Any);
                    self.no_narrow = false;
                    let maybe = matches!(self.shallow(&h.ty), Ty::Nullable(_) | Ty::Error);
                    let at = s.span;
                    self.lowered.push(Some(h));
                    let s = ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: at };
                    if !maybe {
                        self.err(Diag::warning("needless-null-check", span, "this can never be null, so `.` is enough"));
                    }
                    self.when(*mode, &s, if maybe { arms } else { &arms[1..] }, exp, span)
                }
                Some(s) => match self.narrow_arms(*mode, s, arms) {
                    Some((mode, arms)) => self.when(mode, s, &arms, exp, span),
                    None => self.when(*mode, s, arms, exp, span),
                },
                None => {
                    let mut chain: Option<Box<ast::Expr>> = None;
                    for a in arms.iter().rev() {
                        let mut cond: Option<ast::Expr> = None;
                        for p in &a.pats {
                            if let ast::PK::Cond(c) = &p.kind {
                                cond = Some(match cond {
                                    None => (**c).clone(),
                                    Some(o) => ast::Expr { span: p.span, kind: EK::Binary(BinOp::Or, Box::new(o), c.clone()) },
                                });
                            }
                        }
                        chain = Some(Box::new(match cond {
                            None => a.body.clone(),
                            Some(c) => ast::Expr {
                                span,
                                kind: EK::If { cond: Box::new(c), then: Box::new(a.body.clone()), els: chain },
                            },
                        }));
                    }
                    match chain {
                        Some(c) => self.branch(&c, exp),
                        None => hx(HK::Unit, Ty::Unit, span),
                    }
                }
            },
            EK::Block(b) => self.block(b, exp),
            EK::Is(x, t) => {
                let h = self.expr(x, &Exp::Any);
                let t = self.ty(t);
                match (self.shallow(&h.ty), &t) {
                    (Ty::Error, _) | (_, Ty::Error) => self.bad(span),
                    (Ty::Iface(i, args), Ty::Adt(..)) if self.fits(&t, i, &args) => hx(HK::Is(bx(h), t), Ty::Bool, span),
                    (Ty::Adt(a, xs), Ty::Adt(b, ys)) if a != *b && self.p.descends(*b, a) && self.probe(&Ty::Adt(a, self.p.up_args(*b, ys, a)), &Ty::Adt(a, xs.clone())) => hx(HK::Is(bx(h), t), Ty::Bool, span),
                    (have, t) if have == *t || matches!((&have, t), (Ty::Adt(a, _), Ty::Adt(b, _)) if self.p.descends(*a, *b)) || matches!(t, Ty::Iface(i, args) if self.fits(&have, *i, args)) => {
                        let d = Diag::warning("needless-check", span, format!("{} is always {}, so this is always true", an(&self.show(&have)), an(&self.show(t))));
                        self.err(d);
                        hx(HK::Bool(true), Ty::Bool, span)
                    }
                    (have, Ty::Iface(..)) if matches!(have, Ty::Iface(..) | Ty::Adt(..)) && self.asks(&have, &t, span) => hx(HK::Is(bx(h), t), Ty::Bool, span),
                    (Ty::Iface(..) | Ty::Adt(..), Ty::Iface(..)) => self.bad(span),
                    (have, _) => {
                        let d = Diag::error("type-mismatch", span, format!("{} can never be {}", an(&self.show(&have)), an(&self.show(&t))))
                            .help("`is` asks which class is behind an interface or a parent class");
                        self.err(d);
                        self.bad(span)
                    }
                }
            }
            EK::Try(x) => {
                self.fc.cover += 1;
                let h = self.expr(x, exp);
                self.fc.cover -= 1;
                h
            }
            EK::Finally { body, cleanup } => self.finally(body, cleanup, exp, span),
            EK::TryCatch { body, catches } => {
                let mut list: Vec<(usize, Ty, bool)> = vec![];
                for c in catches {
                    let err = match &c.ty {
                        Some(t) => self.ty(t),
                        None => self.fresh(),
                    };
                    self.labels += 1;
                    list.push((self.labels, err, false));
                }
                let kind = if catches.last().unwrap().ty.is_some() { Catches::Named } else { Catches::All };
                let before = self.known_now();
                self.fc.handlers.push(Handlers { kind, list });
                self.fc.cover += 1;
                let mut b = self.block(body, exp);
                self.fc.cover -= 1;
                let list = self.fc.handlers.pop().unwrap().list;
                if list.iter().all(|x| !x.2) {
                    self.err(Diag::warning("needless-try", span, "nothing in this `try` block can fail"));
                } else if let Some(i) = list.iter().position(|x| !x.2) {
                    let t = self.show(&list[i].1);
                    self.err(Diag::warning("needless-try", catches[i].var.span, format!("nothing in this `try` block can fail with {}", an(&t))));
                }
                // The body can stop anywhere, so a handler only knows what the body cannot change.
                let mut done = (!matches!(self.shallow(&b.ty), Ty::Never)).then(|| self.known_now());
                self.know(before);
                let whole = ast::Expr { kind: EK::Block(body.clone()), span };
                self.forget_assigned(&[&whole]);
                let start = self.known_now();
                let mut made = vec![];
                for (c, (label, err, _)) in catches.iter().zip(list) {
                    if matches!(self.shallow(&err), Ty::Var(_)) {
                        self.unify(&err, &Ty::Unit);
                    }
                    self.know(start.clone());
                    let (var, handler) = self.scoped(|cx| {
                        let id = cx.local(&c.var.s, err.clone(), c.var.span, LocalKind::Let, Mode::Own, false);
                        // Ignoring the error's details is fine.
                        cx.p.locals[id].used = true;
                        (id, cx.block(&c.handler, exp))
                    });
                    if !matches!(self.shallow(&handler.ty), Ty::Never) {
                        if let Some(d) = done.take() {
                            self.also(d);
                        }
                        done = Some(self.known_now());
                    }
                    made.push(HCatch { label, err, var, handler });
                }
                self.know(done.unwrap_or(start));
                let ty = self.join(std::iter::once(&mut b).chain(made.iter_mut().map(|c| &mut c.handler)).collect(), exp);
                hx(HK::TryCatch { body: bx(b), catches: made }, ty, span)
            }
            EK::Throw(x) => {
                // The type to expect, when there is only one.
                let target = match self.fc.handlers.iter().rfind(|h| h.kind != Catches::Passing) {
                    Some(h) if h.list.len() == 1 => Some(h.list[0].1.clone()),
                    Some(_) => None,
                    None => self.fc.throws.clone().filter(|t| self.either(t).is_none()),
                };
                let h = match &target {
                    Some(t) => self.expr(x, &Exp::Is(t.clone())),
                    None => self.expr(x, &Exp::Any),
                };
                let ty = h.ty.clone();
                let explicit = !matches!(&x.kind, EK::Name(n) if n == "$err");
                match self.throw_to(&ty, span, explicit) {
                    Some(to) => {
                        let t = std::mem::replace(&mut self.sent, Ty::Error);
                        let h = if to.upcast.is_none() { self.coerce(h, &t) } else { h };
                        hx(HK::Throw(bx(h), to), Ty::Never, span)
                    }
                    None => self.bad(span),
                }
            }
            EK::Return(x) => {
                x.iter().for_each(|x| self.lent(x));
                if self.fc.in_lambda && !self.fc.whole {
                    self.err(Diag::error("return-in-lambda", span, "`return` cannot be used in a lambda that is stored or passed to your own function")
                        .help("the last line of a lambda is its result"));
                    return self.bad(span);
                }
                let ret = self.fc.ret.clone();
                let h = match x {
                    Some(x) if matches!(self.shallow(&ret), Ty::Unit) => {
                        let h = self.expr(x, &Exp::Any);
                        if !matches!(self.shallow(&h.ty), Ty::Unit | Ty::Never | Ty::Error) {
                            let d = Diag::error("type-mismatch", h.span, format!("`{}` does not declare a result, but this returns `{}`", self.fc.name, self.show(&h.ty)))
                                .help(format!("declare it: `function {}(...): {}`", self.fc.name, self.show(&h.ty)));
                            self.err(d);
                        }
                        Some(bx(h))
                    }
                    Some(x) => Some(bx(self.check(x, &ret))),
                    None => {
                        if !matches!(self.shallow(&ret), Ty::Unit | Ty::Error) {
                            self.err(Diag::error("type-mismatch", span, format!("this must return a `{}`", self.show(&ret))));
                        }
                        None
                    }
                };
                if self.fc.finals.is_empty() {
                    return hx(HK::Return(h), Ty::Never, span);
                }
                // The result is worked out before the `finally` blocks run.
                let mut stmts = vec![];
                let mut back = None;
                match h {
                    Some(h) if matches!(self.shallow(&h.ty), Ty::Never | Ty::Error) => return *h,
                    Some(h) if matches!(self.shallow(&h.ty), Ty::Unit) => stmts.push(HStmt::Expr(*h)),
                    Some(h) => {
                        let id = self.local("$result", h.ty.clone(), span, LocalKind::Let, Mode::Own, false);
                        stmts.push(HStmt::Let(id, *h));
                        back = Some(bx(self.var(id, span)));
                    }
                    None => {}
                }
                let (more, left) = self.run_finals(0);
                stmts.extend(more);
                let go = hx(HK::Return(back), Ty::Never, span);
                hx(HK::Block(stmts, if left { None } else { Some(bx(go)) }), Ty::Never, span)
            }
            EK::Break(l) => self.jump(true, l, span),
            EK::Continue(l) => self.jump(false, l, span),
        }
    }

    fn splice(&self, n: &str) -> Option<ast::Expr> {
        self.splices.last()?.iter().find(|(k, _)| *k == n).map(|(_, e)| e.clone())
    }

    fn name(&mut self, n: &str, span: Span) -> HExpr {
        if let Some(id) = self.lookup(n) {
            return self.var_of(id, span);
        }
        if self.fc.outer.iter().any(|o| o == n) && self.inner_fn(n).is_none() {
            let d = Diag::error("inner-function", span, format!("a function inside a function cannot see `{n}`, which belongs to the code around it"))
                .help(format!("add a parameter for `{n}`, or use a lambda: `val name = {{ x: Int -> ... }}`"));
            self.err(d);
            return self.bad(span);
        }
        self.name_at = Some(span);
        // A field of `this`, as in Java and Kotlin.
        if let Some(h) = self.own_field(n, span) {
            return h;
        }
        if let Owner::Adt(a) = self.fc.owner {
            if let Some(h) = self.static_val(a, n, span) {
                return h;
            }
            // Inside `enum Color`, `Red` means `Color.Red`.
            if self.own_case(n).is_some() {
                return self.type_member(a, &ast::Name { s: n.into(), span }, None, &Exp::Any, span);
            }
        }
        // `int MAX = 5;` of an interface, for itself and its classes
        let ifaces: Vec<IfaceId> = match self.fc.owner {
            Owner::Iface(i) => self.p.iface_all(i, &[]).into_iter().map(|x| x.0).collect(),
            Owner::Adt(a) => self.p.adts[a].ifaces.iter().map(|x| x.0).collect(),
            _ => vec![],
        };
        for i in ifaces {
            let own = crate::parser::beside(&self.p.ifaces[i].name);
            let at = self.p.ifaces[i].span;
            if let Some(Decl::Adt(a)) = self.decls.get(&(at.file, own)).copied() {
                if let Some(h) = self.static_val(a, n, span) {
                    return h;
                }
            }
        }
        if let Some(h) = self.around(span, |cx, t| cx.has_field(t, n)) {
            return self.field(h, &ast::Name { s: n.into(), span }, span);
        }
        let found = self.inner_fn(n).map(Decl::Fn).or_else(|| self.decl(n, span));
        if let Some(Decl::Global(i)) = found {
            return self.global(i, span);
        }
        if let Some(Decl::Fn(id)) = found {
            // A function used as a value becomes a lambda that calls it.
            let names: Vec<ast::Name> =
                (0..self.p.fns[id].params.len()).map(|i| ast::Name { s: format!("$a{i}"), span }).collect();
            let args = names
                .iter()
                .map(|n| ast::Arg { name: None, mode: Mode::Read, span, expr: ast::Expr { kind: EK::Name(n.s.clone()), span } })
                .collect();
            let call = ast::Expr {
                span,
                kind: EK::Call { callee: Box::new(ast::Expr { kind: EK::Name(n.into()), span }), targs: vec![], args },
            };
            let l = ast::Lambda {
                open: false,
                whole: false,
                params: Some(names.into_iter().map(|n| ast::LambdaParam { pat: Pat::Name(n), ty: None }).collect()),
                body: ast::Block { span, stmts: vec![ast::Stmt { span, kind: SK::Expr(call) }] },
            };
            return self.lambda(&l, None, span);
        }
        if let Some(Decl::Adt(a)) = found {
            if let Some(h) = self.the_object(a, span) {
                return h;
            }
        }
        let mut d = Diag::error("unknown-name", span, format!("there is nothing called `{n}` here"));
        if found.is_some() {
            d = Diag::error("unknown-name", span, format!("`{n}` is a type, not a value")).help(format!("create one with `{n}(...)`"));
        } else {
            let fields: Vec<&str> = match (self.fc.this, self.fc.owner) {
                (Some(_), Owner::Adt(a)) if !self.p.adts[a].is_enum => {
                    self.p.adts[a].variants.iter().flat_map(|v| v.fields.iter().map(|f| f.name.as_str())).collect()
                }
                _ => vec![],
            };
            let habit = match n {
                "System" | "console" | "printf" | "echo" | "puts" => Some("print with `println(...)`"),
                "switch" | "match" => Some("write `when (value) { ... }`"),
                "True" => Some("write `true`"),
                "False" => Some("write `false`"),
                "None" | "nil" | "NULL" | "undefined" => Some("write `null`"),
                "listOf" | "mutableListOf" | "arrayListOf" | "ArrayList" | "Array" | "Vec" | "arrayOf" => Some("a list is written `[1, 2, 3]`, and an empty one `[]`"),
                "mapOf" | "mutableMapOf" | "HashMap" | "hashMapOf" | "dict" => Some("a map is written `[\"a\": 1, \"b\": 2]`, and an empty one `[:]`"),
                "setOf" | "mutableSetOf" | "HashSet" | "hashSetOf" => Some("a set is made from a list: `[1, 2].toSet()`"),
                "Math" | "math" => Some("ask the number itself: `x.sqrt()`, `x.abs()`; there are also `max(a, b)`, `min(a, b)` and `Float.PI`"),
                "sum" | "sorted" | "reversed" | "enumerate" | "zip" => Some("ask the list itself: `items.sum()`, `items.sorted()`, `items.withIndex()`"),
                "abs" | "sqrt" | "pow" | "round" => Some("ask the number itself: `x.abs()`, `x.sqrt()`, `x.pow(2.0)`"),
                "super" => Some("write `super.name()` to use the parent's version of a function"),
                "Random" => Some("write `random(1..6)`, `randomFloat()` or `items.random()`"),
                "PI" | "pi" => Some("it is called `Float.PI`"),
                "async" => Some("write `val task = spawn { ... }`, and `task.wait()` for its result"),
                "len" => Some("ask the value itself: `items.size`"),
                "input" => Some("write `ask(\"question\")`"),
                "range" => Some("write `1..10`, or `0..<10` to leave out the end"),
                "str" => Some("write `value.toString()`"),
                "int" => Some("write `text.toInt()`, which is `null` if the text is not a number"),
                "self" => Some("write `this`"),
                "def" | "fn" | "func" => Some("functions start with `function`"),
                "not" => Some("write `!`"),
                "elif" => Some("write `else if`"),
                "new" => Some("there is no `new`: write `Dog(...)`"),
                _ => None,
            };
            if let Some(h) = to_import(n).or(habit.map(String::from)) {
                self.err(d.help(h));
                return self.bad(span);
            }
            if self.script.contains(&(span.file, n.to_string())) && self.fc.name != "main" {
                let d = Diag::error("unknown-name", span, format!("a function cannot see `{n}`, which belongs to the main part of the program"))
                    .help(format!("hand it over as a parameter: `function name(mutate {n}: Int)` can change it, `function name({n}: Int)` only reads it"));
                self.err(d);
                return self.bad(span);
            }
            // `class Wheel` in `class Car` that wants to see the car
            if let Owner::Adt(a) = self.fc.owner {
                let (outer, own) = (self.p.adts[a].family.clone(), self.p.adts[a].name.clone());
                if outer != own {
                    let has = self.p.adts.iter().any(|d| d.name == outer && d.span.file == span.file && !d.is_enum && d.variants[0].fields.iter().any(|f| f.name == n));
                    if has {
                        self.err(d.help(format!("`{n}` belongs to `{outer}`; write `inner class {own}` to have the object around it")));
                        return self.bad(span);
                    }
                }
            }
            let all = self.fc.scopes.iter().flatten().map(|(n, _)| n.as_str()).chain(fields);
            if let Some(s) = suggest(n, all.chain(self.visible(span.file, false))) {
                d = d.help(format!("did you mean `{s}`?"));
            }
        }
        self.err(d);
        self.bad(span)
    }

    pub fn has_field(&mut self, t: &Ty, n: &str) -> bool {
        let Ty::Adt(a, _) = t else { return false };
        !self.p.adts[*a].is_enum && self.p.adts[*a].variants[0].fields.iter().any(|f| f.name == n) || self.getter(t, n).is_some()
    }

    /// In an `inner` class: the nearest object around this one that suits.
    pub fn around(&mut self, span: Span, suits: impl Fn(&mut Self, &Ty) -> bool) -> Option<HExpr> {
        let outer = |cx: &Self, t: &Ty| match t {
            Ty::Adt(a, _) if !cx.p.adts[*a].is_enum => cx.p.adts[*a].variants[0].fields.iter().position(|f| f.name == "$outer").map(|i| (*a, i)),
            _ => None,
        };
        let mut h = match (self.lookup("$outer"), self.fc.this) {
            (Some(id), _) => self.var(id, span),
            (None, Some(this)) => {
                let t = self.p.locals[this].ty.clone();
                outer(self, &t)?;
                self.var(this, span)
            }
            _ => return None,
        };
        let mut ready = self.lookup("$outer").is_some();
        loop {
            let t = self.shallow(&h.ty);
            if ready && suits(self, &t) {
                return Some(h);
            }
            let (a, i) = outer(self, &t)?;
            let Ty::Adt(_, args) = &t else { return None };
            let ty = self.p.field_ty(a, args, 0, i);
            let ty = self.shallow(&ty);
            h = hx(HK::Field(bx(h), a, i), ty, span);
            ready = true;
        }
    }

    fn own_field(&mut self, n: &str, span: Span) -> Option<HExpr> {
        let this = self.fc.this?;
        let this_ty = self.p.locals[this].ty.clone();
        let field = match &this_ty {
            Ty::Adt(a, _) if !self.p.adts[*a].is_enum => self.p.adts[*a].variants[0].fields.iter().position(|f| f.name == n),
            _ => None,
        };
        let (Ty::Adt(a, targs), Some(i)) = (this_ty.clone(), field) else {
            let g = self.getter(&this_ty, n).or_else(|| self.value_ext(n, &this_ty, span))?;
            let this = self.var(this, span);
            return Some(self.call_fn(g, Some(this), &[], &[], span));
        };
        let f = self.p.adts[a].variants[0].fields[i].clone();
        if !self.can_see(f.from, f.private, f.protected) {
            let d = self.hidden(n, f.from, f.private, span).note(f.span, "declared here");
            self.err(d);
        }
        self.refer(span, Sym::Field(a, 0, i));
        let held = f.held;
        let ty = self.p.field_ty(a, &targs, 0, i);
        let t = self.var(this, span);
        let ty = self.shallow(&ty);
        if let (true, Ty::Nullable(real)) = (held, &ty) {
            let real = (**real).clone();
            return Some(hx(HK::NotNull(bx(hx(HK::Field(bx(t), a, i), ty, span))), real, span));
        }
        Some(self.known(hx(HK::Field(bx(t), a, i), ty, span)))
    }

    pub fn lambda(&mut self, l: &ast::Lambda, want: Option<Ty>, span: Span) -> HExpr {
        let (want_ps, want_ret) = match want {
            Some(Ty::Fn(ps, r)) => (Some(ps), Some(*r)),
            _ => (None, None),
        };
        let it = [ast::LambdaParam { pat: Pat::Name(ast::Name { s: "it".into(), span }), ty: None }];
        let params: &[ast::LambdaParam] = match (&l.params, &want_ps) {
            (Some(ps), _) => ps,
            (None, Some(ps)) if ps.len() == 1 => &it,
            _ => &[],
        };
        if let Some(ps) = &want_ps {
            if ps.len() != params.len() {
                self.err(Diag::error("argument-count", span, format!("this lambda should take {}, but takes {}", some(ps.len(), "parameter"), params.len())));
                return self.bad(span);
            }
        }
        let handlers = std::mem::take(&mut self.fc.handlers);
        let throws = self.fc.throws.take();
        let loops = std::mem::take(&mut self.fc.loops);
        let finals = std::mem::take(&mut self.fc.finals);
        let cover = std::mem::replace(&mut self.fc.cover, 0);
        let in_lambda = std::mem::replace(&mut self.fc.in_lambda, true);
        let was = (std::mem::replace(&mut self.fc.whole, l.whole), self.fc.ret.clone());
        if l.whole {
            let ret = want_ret.clone().unwrap_or_else(|| if l.open { self.fresh() } else { Ty::Unit });
            if !l.open && matches!(self.shallow(&ret), Ty::Var(_)) {
                self.unify(&ret, &Ty::Unit);
            }
            self.fc.ret = ret;
        }
        let want_ret = if l.open { Some(self.fc.ret.clone()) } else { want_ret };
        self.forget_loose();
        let narrowed = self.fc.narrowed.clone();
        let h = self.scoped(|cx| {
            let (mut ids, mut tys) = (vec![], vec![]);
            for (i, p) in params.iter().enumerate() {
                let ty = match (&p.ty, &want_ps) {
                    (Some(t), _) => cx.ty(t),
                    (None, Some(ps)) => ps[i].clone(),
                    _ => cx.fresh(),
                };
                match &p.pat {
                    Pat::Name(n) => {
                        ids.push(cx.local(&n.s, ty.clone(), n.span, LocalKind::LambdaParam, Mode::Read, false));
                        if n.s == "it" {
                            cx.p.locals[ids[i]].used = true;
                        }
                    }
                    Pat::Tuple(ns) => {
                        ids.push(cx.local("$t", ty.clone(), span, LocalKind::LambdaParam, Mode::Read, false));
                        cx.err(Diag::error("syntax", ns.first().map_or(span, |n| n.span), "only lambdas of built-in operations can take a tuple apart")
                            .help("name the parameter and use `.0` and `.1`"));
                    }
                }
                tys.push(ty);
            }
            let (body, ret) = match &want_ret {
                Some(r) if matches!(cx.shallow(r), Ty::Unit) => (cx.block(&l.body, &Exp::Discard), Ty::Unit),
                Some(r) => {
                    let mut b = cx.block(&l.body, &Exp::Is(r.clone()));
                    if matches!(cx.shallow(r), Ty::Var(_)) {
                        b = cx.sure_item(b);
                    }
                    (cx.coerce(b, r), r.clone())
                }
                None => {
                    let b = cx.block(&l.body, &Exp::Any);
                    let b = cx.sure_item(b);
                    let t = b.ty.clone();
                    (b, t)
                }
            };
            hx(HK::Lambda { params: ids, body: bx(body), keeps: l.whole }, Ty::Fn(tys, Box::new(ret)), span)
        });
        self.fc.handlers = handlers;
        self.fc.throws = throws;
        self.fc.loops = loops;
        self.fc.finals = finals;
        self.fc.cover = cover;
        self.fc.in_lambda = in_lambda;
        (self.fc.whole, self.fc.ret) = was;
        self.fc.narrowed = narrowed;
        self.forget_loose();
        h
    }

    /// The types of `throws A, B`.
    pub fn either(&self, t: &Ty) -> Option<(AdtId, Vec<Ty>)> {
        let Ty::Adt(a, _) = self.shallow(t) else { return None };
        let d = &self.p.adts[a];
        d.name.contains(" or ").then(|| (a, d.variants.iter().map(|v| v.fields[0].ty.clone()).collect()))
    }

    /// `catch (e)` takes the errors of `throws A, B` as one, and with nobody to
    /// catch them there is only one thing to say.
    pub fn goes_whole(&mut self, t: &Ty) -> bool {
        let last = self.fc.handlers.iter().rfind(|h| h.kind != Catches::Passing).map(|h| (h.kind == Catches::All && h.list.len() == 1, h.list[0].1.clone()));
        match last {
            Some((true, w)) => matches!(self.shallow(&w), Ty::Var(_)) || self.shallow(&w) == self.shallow(t),
            Some(_) => false,
            None => self.fc.throws.is_none(),
        }
    }

    /// Decide where an error of type `ty` goes from here.
    pub fn throw_to(&mut self, ty: &Ty, span: Span, explicit: bool) -> Option<ThrowTo> {
        let t = self.shallow(ty);
        // Is `w` the right place for a `t`? Some(true) if it has to be boxed.
        let suits = |cx: &mut Self, w: &Ty| match (&t, &cx.shallow(w)) {
            (Ty::Adt(..), Ty::Iface(i, args)) if cx.fits(&t, *i, args) => Some(true),
            (Ty::Adt(a, xs), Ty::Adt(b, ys)) if a != b && cx.p.descends(*a, *b) => {
                let up = cx.p.up_args(*a, xs, *b);
                cx.try_unify(&Ty::Adt(*b, up), &Ty::Adt(*b, ys.clone())).then_some(false)
            }
            (_, w) => cx.try_unify(&t, w).then_some(false),
        };
        for g in (0..self.fc.handlers.len()).rev() {
            for i in 0..self.fc.handlers[g].list.len() {
                let (label, w, _) = self.fc.handlers[g].list[i].clone();
                if let Some(boxed) = suits(self, &w) {
                    self.fc.handlers[g].list[i].2 = true;
                    self.sent = w.clone();
                    return Some(ThrowTo { label: Some(label), upcast: boxed.then(|| self.shallow(&w)), case: None });
                }
            }
            match self.fc.handlers[g].kind {
                Catches::Named => {}
                Catches::Passing => {
                    self.labels += 1;
                    self.fc.handlers[g].list.push((self.labels, t.clone(), true));
                    self.sent = t;
                    return Some(ThrowTo { label: Some(self.labels), upcast: None, case: None });
                }
                Catches::All => {
                    let w = self.fc.handlers[g].list.last().unwrap().1.clone();
                    let (a, b) = (self.show(&w), self.show(&t));
                    if matches!(t, Ty::Error) || matches!(self.shallow(&w), Ty::Error) {
                        return None;
                    }
                    let d = Diag::error("type-mismatch", span, format!("this fails with `{b}`, but `{a}` is expected here"))
                        .help(format!("give each its own `catch`: `catch (e: {a}) {{ ... }} catch (e: {b}) {{ ... }}`"));
                    self.err(d);
                    return None;
                }
            }
        }
        let Some(want) = self.fc.throws.clone() else {
            let shown = self.show(ty);
            let d = if self.fc.in_lambda {
                Diag::error("unhandled-error", span, "errors cannot leave a lambda").help("handle it inside with `try { ... } catch (e) { ... }`")
            } else {
                let what = if explicit { "`throw` sends" } else { "`try` passes" };
                if self.fc.name == "$init" {
                    let shown = shown.replace(" or ", ", ");
                    self.err(Diag::error("unhandled-error", span, format!("{what} the error up, but making `{}` does not declare `throws`", self.fc_class())).help(format!("add `throws {shown}` to its constructor, as in `{}(...) throws {shown} {{ ... }}` or `init throws {shown} {{ ... }}`, or handle it with `try {{ ... }} catch (e) {{ ... }}`", self.fc_class())));
                    return None;
                }
                Diag::error("unhandled-error", span, format!("{what} the error up, but `{}` does not declare `throws`", self.fc.name))
                    .help(format!("add `throws {}` to `{}`, or handle it with `try {{ ... }} catch (e) {{ ... }}`", shown.replace(" or ", ", "), self.fc.name))
            };
            self.err(d);
            return None;
        };
        self.sent = want.clone();
        if let Some((a, all)) = self.either(&want) {
            for (v, w) in all.iter().enumerate() {
                if let Some(boxed) = suits(self, w) {
                    self.sent = w.clone();
                    return Some(ThrowTo { label: None, upcast: boxed.then(|| self.shallow(w)), case: Some((a, v)) });
                }
            }
        }
        match suits(self, &want) {
            Some(boxed) => Some(ThrowTo { label: None, upcast: boxed.then(|| self.shallow(&want)), case: None }),
            // `throw` turns its operand into the right type itself.
            None if explicit && self.either(&want).is_none() => Some(ThrowTo { label: None, upcast: None, case: None }),
            None => {
                let d = Diag::error("type-mismatch", span, format!("this fails with `{}`, but `{}` is expected here", self.show(&t), self.show(&want)))
                    .help("catch it and throw the other type instead");
                self.err(d);
                None
            }
        }
    }

    // ---- operators ----
    fn binary(&mut self, op: BinOp, l: &ast::Expr, r: &ast::Expr, exp: &Exp, span: Span) -> HExpr {
        let ends = std::mem::take(&mut self.ends);
        match op {
            BinOp::And | BinOp::Or => {
                // `return pet instanceof Dog d && d.age() > 3;`
                if op == BinOp::And {
                    let ex = |kind| ast::Expr { kind, span };
                    let whole = ex(EK::Binary(op, Box::new(l.clone()), Box::new(r.clone())));
                    let mut parts = vec![];
                    conjuncts(&whole, &mut parts);
                    let uses = parts.iter().enumerate().any(|(i, e)| matches!(&e.kind, EK::Is(x, _) if matches!(&x.kind, EK::Name(n) if parts[i + 1..].iter().any(|p| format!("{p:?}").contains(&format!("Name({n:?})"))))));
                    if uses {
                        if let Some(w) = self.type_test(&whole, &ex(EK::Bool(true)), Some(&ex(EK::Bool(false))), span) {
                            return self.expr(&w, &Exp::Is(Ty::Bool));
                        }
                    }
                }
                let a = self.check(l, &Ty::Bool);
                let (yes, no) = self.facts(&a);
                let before = self.fc.narrowed.clone();
                self.fc.narrowed.extend(if op == BinOp::And { yes } else { no });
                let b = self.check(r, &Ty::Bool);
                self.fc.narrowed = before;
                hx(HK::Bin(op, bx(a), bx(b)), Ty::Bool, span)
            }
            BinOp::Elvis => {
                let a = self.expr(l, &Exp::Any);
                let t = match self.shallow(&a.ty) {
                    Ty::Nullable(t) => *t,
                    Ty::Error => return a,
                    _ => {
                        self.err(Diag::warning("needless-null-check", l.span, "this can never be null, so the `?:` part is never used"));
                        return a;
                    }
                };
                let hint = match exp {
                    Exp::Is(_) => Exp::Is(t.clone()),
                    _ => Exp::Any,
                };
                let b = self.expr(r, if matches!(r.kind, EK::Name(_) | EK::Call { .. }) { &Exp::Any } else { &hint });
                match self.shallow(&b.ty) {
                    Ty::Nullable(u) => {
                        if !self.unify(&t, &u) {
                            let b = self.coerce(b, &t);
                            return hx(HK::Elvis(bx(a), bx(b)), t, span);
                        }
                        hx(HK::Elvis(bx(a), bx(b)), Ty::Nullable(Box::new(t)), span)
                    }
                    _ => {
                        let b = self.coerce(b, &t);
                        hx(HK::Elvis(bx(a), bx(b)), t, span)
                    }
                }
            }
            BinOp::Range | BinOp::RangeUntil | BinOp::DownTo | BinOp::Step => {
                if op == BinOp::Step {
                    let a = self.expr(l, &Exp::Any);
                    let b = self.check(r, &Ty::Int);
                    if matches!(self.shallow(&a.ty), Ty::List(_)) {
                        let ty = a.ty.clone();
                        return self.runtime_call("$every", vec![a, b], ty, span);
                    }
                    let a = self.coerce(a, &Ty::Range);
                    return self.runtime_call("$step", vec![a, b], Ty::Range, span);
                }
                let a = self.expr(l, &Exp::Any);
                let t = if matches!(self.shallow(&a.ty), Ty::Char) { Ty::Char } else { Ty::Int };
                let a = self.coerce(a, &t);
                let b = self.check(r, &t);
                if t == Ty::Char && (op == BinOp::DownTo || !ends) {
                    let how = hx(HK::Int(match op {
                        BinOp::DownTo => -1,
                        BinOp::Range => 1,
                        _ => 0,
                    }), Ty::Int, span);
                    return self.runtime_call("$chars", vec![a, b, how], Ty::List(Box::new(Ty::Char)), span);
                }
                if op == BinOp::DownTo {
                    return self.runtime_call("$downTo", vec![a, b], Ty::Range, span);
                }
                hx(HK::Range(bx(a), bx(b), op == BinOp::Range), Ty::Range, span)
            }
            BinOp::In | BinOp::NotIn => {
                let a = self.expr(l, &Exp::Any);
                self.ends = matches!(r.kind, EK::Binary(..));
                let b = self.expr(r, &Exp::Any);
                let bt = self.shallow(&b.ty);
                let h = match bt {
                    Ty::Error => return b,
                    Ty::Range => match b.kind {
                        HK::Range(lo, hi, incl) => {
                            let t = lo.ty.clone();
                            let a = self.coerce(a, &t);
                            let hi = self.coerce(*hi, &t);
                            let name = if incl { "$within" } else { "$until" };
                            self.runtime_call(name, vec![a, *lo, hi], Ty::Bool, span)
                        }
                        _ => {
                            let a = self.coerce(a, &Ty::Int);
                            self.runtime_call("$inRange", vec![a, b], Ty::Bool, span)
                        }
                    },
                    Ty::List(t) | Ty::Set(t) => {
                        let a = self.coerce(a, &t);
                        self.runtime_call("contains", vec![b, a], Ty::Bool, span)
                    }
                    Ty::Map(k, _) => {
                        let a = self.coerce(a, &k);
                        self.runtime_call("containsKey", vec![b, a], Ty::Bool, span)
                    }
                    Ty::Str => {
                        let a = if matches!(self.shallow(&a.ty), Ty::Char) { hx(HK::Template(vec![TPart::Code(a)]), Ty::Str, l.span) } else { self.coerce(a, &Ty::Str) };
                        self.runtime_call("contains", vec![b, a], Ty::Bool, span)
                    }
                    t if matches!(t, Ty::Adt(..) | Ty::Iface(..)) && self.has_method(&t, "contains", span) => {
                        self.lowered.push(Some(a));
                        let e = ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: l.span };
                        let arg = ast::Arg { name: None, mode: Mode::Read, span: l.span, expr: e };
                        let h = self.method(b, &ast::Name { s: "contains".into(), span }, &[], &[arg], &Exp::Any, span);
                        self.coerce(h, &Ty::Bool)
                    }
                    t => {
                        self.err(Diag::error("type-mismatch", r.span, format!("`in` does not work on `{}`", self.show(&t))));
                        return self.bad(span);
                    }
                };
                if op == BinOp::NotIn { hx(HK::Not(bx(h)), Ty::Bool, span) } else { h }
            }
            _ => {
                let a = self.expr(l, &Exp::Any);
                let b = self.expr(r, &Exp::Any);
                self.arith(op, a, b, span)
            }
        }
    }

    fn arith(&mut self, op: BinOp, a: HExpr, b: HExpr, span: Span) -> HExpr {
        use BinOp::*;
        let whole = |cx: &mut Self, h: &HExpr| cx.shallow(&h.ty) == Ty::Int;
        let text = op == Add && (self.shallow(&a.ty) == Ty::Str || self.shallow(&b.ty) == Ty::Str);
        let (a, b) = if text && (self.is_top(&a) || self.is_top(&b)) {
            // `"next: " + line.poll()` shows `null` when there is nothing.
            (a, b)
        } else if matches!(op, Eq | Ne) {
            // `text.indexOf("a") == -1`
            if self.is_index(&a) && whole(self, &b) { (self.sure(a), b) } else if self.is_index(&b) && whole(self, &a) { (a, self.sure(b)) } else { (a, b) }
        } else { (self.sure(a), self.sure(b)) };
        let (ta, tb) = (self.shallow(&a.ty), self.shallow(&b.ty));
        if matches!(ta, Ty::Error) || matches!(tb, Ty::Error) {
            return self.bad(span);
        }
        if op == Add && (ta == Ty::Str || tb == Ty::Str) {
            if ta == tb {
                return hx(HK::Bin(op, bx(a), bx(b)), Ty::Str, span);
            }
            return hx(HK::Template(vec![TPart::Code(a), TPart::Code(b)]), Ty::Str, span);
        }
        // Text, characters and collections have their own arithmetic.
        match (op, &ta, &tb) {
            (Mul, Ty::Str, Ty::Int) => return self.runtime_call("repeat", vec![a, b], Ty::Str, span),
            // `3 + 'A'` is a number, as in Java.
            (Add | Sub | Mul | Div | Rem | Lt | Gt | Le | Ge | Eq | Ne, Ty::Int, Ty::Char) => {
                let b = self.runtime_call("code", vec![b], Ty::Int, span);
                return self.arith(op, a, b, span);
            }
            (Mul | Div | Rem | Lt | Gt | Le | Ge | Eq | Ne, Ty::Char, Ty::Int) => {
                let a = self.runtime_call("code", vec![a], Ty::Int, span);
                return self.arith(op, a, b, span);
            }
            (Add, Ty::Char, Ty::Int) => return self.runtime_call("$shift", vec![a, b], Ty::Char, span),
            (Sub, Ty::Char, Ty::Int) => {
                let b = hx(HK::Neg(bx(b)), Ty::Int, span);
                return self.runtime_call("$shift", vec![a, b], Ty::Char, span);
            }
            (Sub, Ty::Char, Ty::Char) => return self.runtime_call("$gap", vec![a, b], Ty::Int, span),
            (Add, Ty::Set(_), Ty::Set(_)) if self.try_unify(&ta, &tb) => return self.runtime_call("union", vec![a, b], ta, span),
            (Sub, Ty::Set(_), Ty::Set(_)) if self.try_unify(&ta, &tb) => return self.runtime_call("minus", vec![a, b], ta, span),
            (Add, Ty::Map(..), Ty::Map(..)) if self.try_unify(&ta, &tb) => return self.runtime_call("$merge", vec![a, b], ta, span),
            (Sub, Ty::List(_), Ty::List(_)) if self.try_unify(&ta, &tb) => return self.runtime_call("$without", vec![a, b], ta, span),
            (Add | Sub, Ty::List(t) | Ty::Set(t), _) if !(op == Add && self.probe(&ta, &tb)) => {
                let same = self.probe(t, &tb) || matches!((self.shallow(t), &tb), (Ty::Adt(x, _), Ty::Adt(y, _)) if self.p.descends(*y, x));
                if same {
                    let b = self.coerce(b, t);
                    return self.runtime_call(if op == Add { "$with" } else { "$butNot" }, vec![a, b], ta, span);
                }
            }
            _ => {}
        }
        if matches!(op, Eq | Ne) {
            for (x, y, t) in [(&a, &b, &tb), (&b, &a, &ta)] {
                if matches!(x.kind, HK::Null) && !matches!(t, Ty::Nullable(_) | Ty::Var(_)) {
                    let d = Diag::warning("needless-null-check", span, format!("`{}` can never be null", self.show(&y.ty)));
                    self.err(d);
                    return hx(HK::Bool(op == Ne), Ty::Bool, span);
                }
            }
        }
        // Operators defined by the class itself.
        if let Ty::Adt(id, _) = &ta {
            let m = match op {
                Add => "plus",
                Sub => "minus",
                Mul => "times",
                Div => "div",
                Rem => "rem",
                Lt | Gt | Le | Ge => "compareTo",
                _ => "",
            };
            let found = self.p.adts[*id].methods.iter().any(|f| self.p.fns[*f].name == m);
            if found {
                self.lowered.push(Some(b));
                let arg = ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span };
                let arg = ast::Arg { name: None, mode: Mode::Read, span, expr: arg };
                let h = self.method(a, &ast::Name { s: m.into(), span }, &[], &[arg], &Exp::Any, span);
                if m == "compareTo" {
                    let h = self.coerce(h, &Ty::Int);
                    return hx(HK::Bin(op, bx(h), bx(hx(HK::Int(0), Ty::Int, span))), Ty::Bool, span);
                }
                return h;
            }
        }
        // `x * 2` with a Float `x`; `maybe == 5`.
        let (a, b) = match (&ta, &tb) {
            (Ty::Float, Ty::Int) => (a, self.coerce(b, &Ty::Float)),
            (Ty::Int, Ty::Float) => (self.coerce(a, &Ty::Float), b),
            (Ty::Nullable(_), t) if matches!(op, Eq | Ne) && !matches!(t, Ty::Nullable(_)) => (a, self.coerce(b, &ta)),
            (t, Ty::Nullable(_)) if matches!(op, Eq | Ne) && !matches!(t, Ty::Nullable(_)) => (self.coerce(a, &tb), b),
            _ => (a, b),
        };
        let (ta, tb) = (self.shallow(&a.ty), self.shallow(&b.ty));
        if matches!(ta, Ty::Error) || matches!(tb, Ty::Error) {
            return self.bad(span);
        }
        let sym = symbol(op);
        if !self.try_unify(&ta, &tb) {
            let mut d = Diag::error("type-mismatch", span, format!("cannot use `{sym}` between `{}` and `{}`", self.show(&ta), self.show(&tb)))
                .label(format!("`{}` {sym} `{}`", self.show(&ta), self.show(&tb)));
            if matches!(ta, Ty::Nullable(_)) || matches!(tb, Ty::Nullable(_)) {
                d = d.help("one side might be null: give a fallback with `?: ...`, or check `!= null` first");
            } else if matches!((&ta, &tb), (Ty::Str, Ty::Int | Ty::Float) | (Ty::Int | Ty::Float, Ty::Str)) {
                let f = if ta == Ty::Float || tb == Ty::Float { "toFloat() ?: 0.0" } else { "toInt() ?: 0" };
                d = d.help(format!("turn the text into a number first: `text.{f}`"));
            }
            self.err(d);
            return self.bad(span);
        }
        let t = self.shallow(&ta);
        let ok = match op {
            Eq | Ne => true,
            Lt | Gt | Le | Ge => {
                if !matches!(t, Ty::Nullable(_)) {
                    self.require(&t, Bound::Comparable, span);
                    true
                } else {
                    false
                }
            }
            Add if matches!(t, Ty::List(_)) => return self.runtime_call("$concat", vec![a, b], t, span),
            Add | Sub | Mul | Div | Rem => matches!(t, Ty::Int | Ty::Float),
            _ => t == Ty::Int || (t == Ty::Bool && matches!(op, BitAnd | BitOr | BitXor)),
        };
        if !ok {
            let mut d = Diag::error("type-mismatch", span, format!("`{sym}` does not work on `{}`", self.show(&t)));
            if matches!(t, Ty::Nullable(_)) {
                d = d.help("it might be null: give a fallback with `?: ...`, or check `!= null` first");
            } else if matches!(t, Ty::Var(_)) {
                d = d.help("its type is not known yet; write it where the variable is declared");
            } else if let Ty::Adt(..) = t {
                d = d.help(format!("define `function {}(other: {}): ...` in the class", ["plus", "minus", "times", "div", "rem"][(op as usize).min(4)], self.show(&t)));
            }
            self.err(d);
            return self.bad(span);
        }
        if matches!(op, Div | Rem) && matches!(b.kind, HK::Int(0)) {
            self.err(Diag::error("divide-by-zero", span, "this always divides by zero"));
        }
        let ty = if matches!(op, Eq | Ne | Lt | Gt | Le | Ge) { Ty::Bool } else { t };
        hx(HK::Bin(op, bx(a), bx(b)), ty, span)
    }

    fn when(&mut self, mode: Mode, subject: &ast::Expr, arms: &[ast::Arm], exp: &Exp, span: Span) -> HExpr {
        let s = self.expr(subject, &Exp::Any);
        let sty = self.shallow(&s.ty);
        let subject_var = match s.kind {
            HK::Var { id, narrowed: false } if mode == Mode::Read => Some(id),
            HK::Field(..) if mode == Mode::Read => self.spot(&s),
            _ => None,
        };
        let mut before = self.known_now();
        let mut after: Option<Known> = None;
        let mut null_done = false;
        let mut out = vec![];
        for a in arms {
            self.know(before.clone());
            if let (true, Some(id)) = (null_done, subject_var) {
                self.fc.narrowed.insert(id);
            }
            let arm = self.scoped(|cx| {
                let pats: Vec<HPat> = a.pats.iter().map(|p| cx.pattern(p, &sty, mode, null_done)).collect();
                if pats.len() > 1 {
                    let mut b = vec![];
                    pats.iter().for_each(|p| p.binds(&mut b));
                    if !b.is_empty() {
                        cx.err(Diag::error("pattern", a.span, "patterns separated by commas cannot name values").help("use `_`, or split this into two arms"));
                    }
                }
                let guard = a.guard.as_ref().map(|g| cx.check(g, &Ty::Bool));
                if guard.as_ref().is_some_and(changes) {
                    // Later cases come after it.
                    let now = cx.known_now();
                    cx.know(before.clone());
                    cx.forget_loose();
                    before = cx.know(now);
                }
                if let Some(g) = &guard {
                    { let f = cx.facts(g).0; cx.fc.narrowed.extend(f); }
                }
                let body = cx.branch(&a.body, exp);
                HArm { pats, guard, body, span: a.span }
            });
            null_done |= arm.guard.is_none() && arm.pats.iter().any(|p| matches!(p, HPat::Null));
            if !matches!(self.shallow(&arm.body.ty), Ty::Never) {
                if let Some(k) = after.take() {
                    self.also(k);
                }
                after = Some(self.known_now());
            }
            out.push(arm);
        }
        self.know(after.unwrap_or(before));
        self.exhaustive(&sty, &out, span);
        let ty = self.join(out.iter_mut().map(|a| &mut a.body).collect(), exp);
        hx(HK::When { mode, subject: bx(s), arms: out }, ty, span)
    }
}

pub fn symbol(op: BinOp) -> &'static str {
    use BinOp::*;
    match op {
        Add => "+",
        Sub => "-",
        Mul => "*",
        Div => "/",
        Rem => "%",
        BitAnd => "&",
        BitOr => "|",
        BitXor => "^",
        Shl => "<<",
        Shr => ">>",
        Ushr => ">>>",
        Eq => "==",
        Ne => "!=",
        Lt => "<",
        Gt => ">",
        Le => "<=",
        Ge => ">=",
        And => "&&",
        Or => "||",
        In => "in",
        NotIn => "!in",
        Elvis => "?:",
        Range => "..",
        RangeUntil => "..<",
        DownTo => "downTo",
        Step => "step",
    }
}

impl Cx {
/// Which variables and fields are known to be non-null when a condition is true / false.
fn facts(&mut self, c: &HExpr) -> (Vec<LocalId>, Vec<LocalId>) {
    match &c.kind {
        HK::Bin(op @ (BinOp::Eq | BinOp::Ne), a, b) => {
            let id = match (&a.kind, &b.kind) {
                (HK::Var { id, narrowed: false }, HK::Null) | (HK::Null, HK::Var { id, narrowed: false }) => vec![*id],
                (HK::Field(..), HK::Null) => self.spot(a).into_iter().collect(),
                (HK::Null, HK::Field(..)) => self.spot(b).into_iter().collect(),
                _ => vec![],
            };
            if *op == BinOp::Ne { (id, vec![]) } else { (vec![], id) }
        }
        HK::Bin(BinOp::And, a, b) => {
            let (mut x, _) = self.facts(a);
            if changes(b) {
                x.retain(|i| !self.is_loose(*i));
            }
            x.extend(self.facts(b).0);
            (x, vec![])
        }
        HK::Bin(BinOp::Or, a, b) => {
            let (_, mut x) = self.facts(a);
            if changes(b) {
                x.retain(|i| !self.is_loose(*i));
            }
            x.extend(self.facts(b).1);
            (vec![], x)
        }
        // `if (ages.containsKey(name)) return ages.get(name);`
        HK::Call { f, args, .. } if self.p.fns[*f].name == "containsKey" => {
            let id = if let [m, k] = &args[..] { self.key_spot(&m.e, &k.e) } else { None };
            (id.into_iter().collect(), vec![])
        }
        HK::Block(_, Some(last)) => self.facts(last),
        HK::Not(a) => {
            let (y, n) = self.facts(a);
            (n, y)
        }
        _ => (vec![], vec![]),
    }
}

/// `a.b.c`: the variable, and the fields from there. Nothing for what is in a list or a map.
fn path(&self, e: &HExpr) -> Option<(LocalId, Vec<(AdtId, usize)>)> {
    let (mut at, mut steps) = (e, vec![]);
    loop {
        match &at.kind {
            HK::Field(b, a, i) => {
                steps.push((*a, *i));
                at = b;
            }
            HK::NotNull(b) => at = b,
            HK::Var { id, .. } => {
                steps.reverse();
                return Some((*id, steps));
            }
            _ => return None,
        }
    }
}

/// The stand-in for a field.
fn spot(&mut self, e: &HExpr) -> Option<LocalId> {
    let key = self.path(e).filter(|k| !k.1.is_empty())?;
    self.last_spot -= 1;
    Some(*self.spots.entry(key).or_insert(self.last_spot))
}

/// The place of one key in a map, for `containsKey`.
fn key_spot(&mut self, map: &HExpr, key: &HExpr) -> Option<LocalId> {
    let (root, mut steps) = self.path(map)?;
    let k = match &key.kind {
        HK::Int(n) => format!("{n}"),
        HK::Str(s) => format!("{s:?}"),
        _ => format!("{:?}", self.path(key)?),
    };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&k, &mut h);
    steps.push((AdtId::MAX, std::hash::Hasher::finish(&h) as usize));
    self.last_spot -= 1;
    Some(*self.spots.entry((root, steps)).or_insert(self.last_spot))
}
/// `ages.get(name)` right after `ages.containsKey(name)`
fn is_kept(&mut self, h: &HExpr) -> bool {
    let (m, k) = match &h.kind {
        HK::Call { f, args, .. } if self.p.fns[*f].name == "get" && args.len() == 2 && matches!(self.shallow(&args[0].e.ty), Ty::Map(..)) => (&args[0].e, &args[1].e),
        HK::MapGet(m, k) => (&**m, &**k),
        _ => return false,
    };
    self.key_spot(m, k).is_some_and(|s| self.fc.narrowed.contains(&s))
}

/// Can this field get another value while its variable stays the same?
fn loose(&self, root: LocalId, steps: &[(AdtId, usize)]) -> bool {
    let l = &self.p.locals[root];
    (l.mutable || l.mode == Mode::Mut) && steps.iter().any(|(a, i)| *a == AdtId::MAX || self.p.adts[*a].variants[0].fields[*i].mutable)
}
fn is_loose(&self, id: LocalId) -> bool {
    self.spots.iter().any(|(k, x)| *x == id && self.loose(k.0, &k.1))
}

/// Something could have changed this place, so forget about the fields in it.
pub fn changed(&mut self, e: &HExpr) {
    let Some((root, at)) = self.path(e) else { return };
    let whole = matches!(self.shallow(&e.ty), Ty::Nullable(_));
    let hit = |k: &(LocalId, Vec<(AdtId, usize)>)| k.0 == root && k.1.starts_with(&at) && (whole || k.1.len() > at.len()) && self.loose(root, &k.1);
    let gone: Vec<_> = self.spots.keys().filter(|k| hit(k)).cloned().collect();
    self.spots.retain(|k, _| !gone.contains(k));
}
/// Forget about every field that can change, before code that may run later or more than once.
fn forget_loose(&mut self) {
    let gone: Vec<_> = self.spots.keys().filter(|k| self.loose(k.0, &k.1)).cloned().collect();
    self.spots.retain(|k, _| !gone.contains(k));
}

fn known_now(&self) -> Known {
    (self.fc.narrowed.clone(), self.spots.clone())
}
fn know(&mut self, k: Known) -> Known {
    (std::mem::replace(&mut self.fc.narrowed, k.0), std::mem::replace(&mut self.spots, k.1))
}
/// Two ways come together: only what is known on both is still known.
fn also(&mut self, other: Known) {
    let (theirs, spots) = other;
    let mut both: HashSet<LocalId> = self.fc.narrowed.intersection(&theirs).copied().collect();
    let mine = std::mem::take(&mut self.spots);
    for (k, a) in mine {
        match spots.get(&k) {
            Some(b) if *b == a => drop(self.spots.insert(k, a)),
            Some(b) if self.fc.narrowed.contains(&a) && theirs.contains(b) => {
                self.last_spot -= 1;
                both.insert(self.last_spot);
                self.spots.insert(k, self.last_spot);
            }
            _ => {}
        }
    }
    self.fc.narrowed = both;
}

/// A field, which may be known not to be null here.
pub fn known(&mut self, h: HExpr) -> HExpr {
    let Ty::Nullable(t) = self.shallow(&h.ty) else { return h };
    if self.no_narrow || self.fc.narrowed.is_empty() || !self.spot(&h).is_some_and(|s| self.fc.narrowed.contains(&s)) {
        return h;
    }
    let span = h.span;
    hx(HK::NotNull(bx(h)), *t, span)
}

/// A variable got another value, so what was known about its fields is gone.
pub fn unknown_fields(&mut self, root: LocalId) {
    let gone: Vec<LocalId> = self.spots.iter().filter(|(k, _)| k.0 == root).map(|x| *x.1).collect();
    self.fc.narrowed.retain(|x| !gone.contains(x));
    self.spots.retain(|_, x| !gone.contains(x));
}
}

/// Does working this out change an object?
pub fn changes(e: &HExpr) -> bool {
    let mut hit = match &e.kind {
        HK::Call { args, .. } => args.iter().any(|a| matches!(a.mode, AMode::Mut | AMode::FullMut)),
        HK::Block(ss, _) => ss.iter().any(|s| matches!(s, HStmt::Assign { .. })),
        _ => false,
    };
    e.kids(&mut |k| hit = hit || changes(k));
    hit
}

fn target_local(cx: &Cx, e: &ast::Expr) -> Option<LocalId> {
    match &e.kind {
        EK::Name(n) => cx.lookup(n),
        _ => None,
    }
}

/// Can this be worked out before the program runs?
/// The name as written, without what tells it apart from others.
/// `Color.Red.name`, `.ordinal` and `Color.valueOf("Red")`.
fn knows_itself(e: &mut ast::Enum) {
    let span = e.name.span;
    let has = |e: &ast::Enum, n: &str| e.methods.iter().any(|f| f.name.s == n) || e.variants.iter().any(|v| v.name.s == n || v.fields.iter().any(|f| f.name.s == n));
    let ex = |kind| ast::Expr { kind, span };
    let nm = |s: &str| ast::Name { s: s.into(), span };
    let ty = |s: &str| ast::Type { kind: TypeKind::Named(s.into(), vec![]), span };
    let arm = |kind, body| ast::Arm { pats: vec![ast::Pattern { kind, span }], guard: None, body, span };
    let short = e.name.s.rsplit('.').next().unwrap().to_string();
    for (n, t) in [("name", "String"), ("ordinal", "Int")] {
        if has(e, n) || e.variants.is_empty() {
            continue;
        }
        let what = |i: usize, v: &ast::Variant| if n == "name" { EK::Str(v.name.s.clone()) } else { EK::Int(i as i64) };
        let arms = e.variants.iter().enumerate().map(|(i, v)| arm(ast::PK::Name(vec![nm(&short), v.name.clone()], None), ex(what(i, v)))).collect();
        let body = ex(EK::When { mode: Mode::Read, subject: Some(Box::new(ex(EK::This))), arms });
        e.methods.push(ast::Fun { getter: true, ret: Some(ty(t)), ..ast::Fun::new(nm(n), ast::FnBody::Expr(body)) });
    }
    if !has(e, "valueOf") && e.tparams.is_empty() && e.variants.iter().all(|v| v.fields.is_empty()) {
        let case = |v: &ast::Variant| ex(EK::Field { obj: Box::new(ex(EK::Name(e.name.s.clone()))), name: v.name.clone(), safe: false });
        let mut arms: Vec<ast::Arm> = e.variants.iter().map(|v| arm(ast::PK::Lit(Box::new(ex(EK::Str(v.name.s.clone())))), case(v))).collect();
        arms.push(arm(ast::PK::Wild, ex(EK::Null)));
        let body = ex(EK::When { mode: Mode::Read, subject: Some(Box::new(ex(EK::Name("name".into())))), arms });
        let own = ast::Type { kind: TypeKind::Nullable(Box::new(ty(&e.name.s))), span };
        let params = vec![ast::Param { name: nm("name"), mode: Mode::Read, ty: ty("String"), default: None, many: false }];
        e.methods.push(ast::Fun { is_static: true, params, ret: Some(own), ..ast::Fun::new(nm("valueOf"), ast::FnBody::Expr(body)) });
    }
}

pub fn base(name: &str) -> &str {
    if name.starts_with('(') { name } else { name.split('(').next().unwrap() }
}

/// The parts of `a && b && c`
fn conjuncts(e: &ast::Expr, out: &mut Vec<ast::Expr>) {
    match &e.kind {
        EK::Binary(BinOp::And, a, b) => {
            conjuncts(a, out);
            conjuncts(b, out);
        }
        _ => out.push(e.clone()),
    }
}
/// Numbers from here on stand for `autos`, among those of static values.
pub const AUTO: usize = 1 << 40;
/// Does this file come with Xoco?
fn own_file(file: u16, cx: &Cx) -> bool {
    cx.decls.contains_key(&(file, "ExecutorService".to_string())) && cx.decls.contains_key(&(file, "ReentrantLock".to_string()))
}
/// What a class that `implements Runnable`, `Comparator<Dog>` and so on can be asked to do.
const STANDS: [&str; 7] = ["run", "call", "compare", "apply", "accept", "test", "get"];

pub fn is_const(e: &ast::Expr) -> bool {
    let upper = |n: &str| n.starts_with(|c: char| c.is_uppercase());
    match &e.kind {
        EK::Null | EK::Lambda(_) => true,
        EK::List(es) | EK::Tuple(es) => es.iter().all(is_const),
        EK::Map(es) => es.iter().all(|(k, v)| is_const(k) && is_const(v)),
        EK::Template(ps) => ps.iter().all(|p| match p {
            ast::TemplatePart::Lit(_) => true,
            ast::TemplatePart::Code(e) => is_const(e),
        }),
        EK::Field { obj, .. } => is_const(obj),
        EK::Call { callee, args, .. } => {
            let made = match &callee.kind {
                EK::Name(n) => upper(n),
                // `Map.of("a", 1)`
                EK::Field { obj, .. } if matches!(&obj.kind, EK::Name(n) if ["List", "Map", "Set", "Arrays", "Math", "Optional"].contains(&n.as_str())) => true,
                EK::Field { obj, name, .. } => is_const(obj) && upper(&name.s),
                _ => false,
            };
            made && args.iter().all(|a| is_const(&a.expr))
        }
        EK::Int(_) | EK::Float(_) | EK::Str(_) | EK::Char(_) | EK::Bool(_) | EK::Name(_) => true,
        EK::Unary(_, a) => is_const(a),
        EK::Binary(_, a, b) => is_const(a) && is_const(b),
        _ => false,
    }
}

/// Does this always end in `return`, `throw`, `break` or `continue`?
fn leaves(e: &ast::Expr) -> bool {
    match &e.kind {
        EK::Return(_) | EK::Throw(_) | EK::Break(_) | EK::Continue(_) => true,
        EK::Block(b) => matches!(b.stmts.last(), Some(ast::Stmt { kind: SK::Expr(e), .. }) if leaves(e)),
        _ => false,
    }
}

/// `1 argument`, `2 arguments`
pub fn some(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// `an Animal`, `a Dog`
pub fn an(name: &str) -> String {
    let a = if name.starts_with(['A', 'E', 'I', 'O', 'a', 'e', 'i', 'o']) { "an" } else { "a" };
    format!("{a} `{name}`")
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Change {
    /// Gets a new value.
    Set,
    /// Passed as `mutate`.
    Arg,
    /// A field or item is set, or some method is called on it.
    Part,
}
type Changes = HashSet<(String, Change)>;

/// The variable that `a.b[c]` starts from.
fn root_name(e: &ast::Expr) -> Option<&str> {
    match &e.kind {
        EK::Name(n) => Some(n),
        EK::Field { obj: x, .. } | EK::Index(x, _) | EK::NotNull(x) => root_name(x),
        _ => None,
    }
}

/// Variables that `e` changes, or might change.
fn assigned(e: &ast::Expr, splices: &[Vec<(&'static str, ast::Expr)>], out: &mut Changes) {
    let mut go = |e: &ast::Expr| assigned(e, splices, out);
    match &e.kind {
        EK::Name(n) if n.starts_with('$') => {
            if let Some((frame, rest)) = splices.split_last() {
                if let Some((_, e)) = frame.iter().find(|(k, _)| k == n) {
                    assigned(e, rest, out);
                }
            }
        }
        EK::Template(ps) => ps.iter().for_each(|p| {
            if let ast::TemplatePart::Code(e) = p {
                go(e)
            }
        }),
        EK::List(es) | EK::Tuple(es) => es.iter().for_each(go),
        EK::Map(es) => es.iter().for_each(|(k, v)| {
            go(k);
            go(v)
        }),
        EK::Comp { loops, .. } | EK::MapComp { loops, .. } => {
            match &e.kind {
                EK::MapComp { key, value, .. } => {
                    go(key);
                    go(value);
                }
                EK::Comp { body, .. } => go(body),
                _ => {}
            }
            loops.iter().for_each(|l| {
                go(&l.iter);
                l.cond.iter().for_each(&mut go);
            });
        }
        EK::Unary(_, a) | EK::NotNull(a) | EK::Try(a) | EK::Throw(a) | EK::Is(a, _) | EK::As(a, ..) | EK::Refer(a, _) | EK::Inlined(a) | EK::Field { obj: a, .. } => go(a),
        EK::Binary(_, a, b) | EK::Index(a, b) => {
            go(a);
            go(b)
        }
        EK::Return(a) => a.iter().for_each(|a| go(a)),
        EK::Call { callee, args, .. } => {
            go(callee);
            for a in args {
                go(&a.expr);
            }
            for a in args {
                if let (Mode::Mut, Some(n)) = (a.mode, root_name(&a.expr)) {
                    out.insert((n.into(), if matches!(a.expr.kind, EK::Name(_)) { Change::Arg } else { Change::Part }));
                }
            }
            if let EK::Field { obj, .. } = &callee.kind {
                out.extend(root_name(obj).map(|n| (n.into(), Change::Part)));
            }
        }
        EK::Lambda(l) => assigned_block(&l.body, splices, out),
        EK::If { cond, then, els } => {
            go(cond);
            go(then);
            els.iter().for_each(|e| go(e));
        }
        EK::When { subject, arms, .. } => {
            subject.iter().for_each(|s| go(s));
            for a in arms {
                a.guard.iter().for_each(&mut go);
                go(&a.body);
            }
        }
        EK::Block(b) => assigned_block(b, splices, out),
        EK::Step(_, e) => go(e),
        EK::TryCatch { body, catches } => {
            assigned_block(body, splices, out);
            catches.iter().for_each(|c| assigned_block(&c.handler, splices, out));
        }
        EK::Finally { body, cleanup } => {
            assigned(body, splices, out);
            assigned_block(cleanup, splices, out);
        }
        _ => {}
    }
}

fn assigned_block(b: &ast::Block, splices: &[Vec<(&'static str, ast::Expr)>], out: &mut Changes) {
    for s in &b.stmts {
        match &s.kind {
            SK::Let { init, .. } => assigned(init, splices, out),
            SK::Assign { target, value, .. } => {
                if let Some(n) = root_name(target) {
                    out.insert((n.into(), if matches!(target.kind, EK::Name(_)) { Change::Set } else { Change::Part }));
                }
                assigned(target, splices, out);
                assigned(value, splices, out);
            }
            SK::Expr(e) => assigned(e, splices, out),
            SK::Fun(_) => {}
            SK::While { cond, body, step, .. } => {
                assigned(cond, splices, out);
                assigned(body, splices, out);
                step.iter().for_each(|b| assigned_block(b, splices, out));
            }
            SK::For { iter, body, .. } => {
                assigned(iter, splices, out);
                assigned(body, splices, out);
            }
        }
    }
}

/// What comes with Xoco, but only after an `import`.
fn to_import(name: &str) -> Option<String> {
    let file = match name {
        "Window" | "Canvas" | "World" | "Shape" | "Event" => "ui",
        "Date" | "DateTime" | "LocalDate" | "LocalDateTime" => "time",
        "Queue" | "Stack" | "PriorityQueue" | "SortedMap" | "SortedSet" => "collections",
        _ => return None,
    };
    Some(format!("write `import {file}` at the top of the file"))
}
