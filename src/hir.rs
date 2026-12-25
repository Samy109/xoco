//! The checked program: names resolved, types known, sugar removed.
use crate::ast::{self, BinOp, Mode};
use crate::diag::Span;

pub type LocalId = usize;
pub type FnId = usize;
pub type AdtId = usize;
pub type IfaceId = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Shared,
    Task,
    Channel,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Int,
    Float,
    Bool,
    Char,
    Str,
    Unit,
    Never,
    Range,
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Set(Box<Ty>),
    Nullable(Box<Ty>),
    Tuple(Vec<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    /// A class or an enum.
    Adt(AdtId, Vec<Ty>),
    Iface(IfaceId, Vec<Ty>),
    /// `Shared<T>`, `Task<T>`, `Channel<T>`: reference-counted, thread-safe handles.
    Handle(Handle, Box<Ty>),
    Param(usize),
    /// Not known yet.
    Var(usize),
    /// Already reported; silences follow-up errors.
    Error,
}

impl Ty {
    pub fn scalar(&self) -> bool {
        matches!(self, Ty::Int | Ty::Float | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never | Ty::Range)
    }
    /// Held as a pointer to an unsized value in Rust: `Box<dyn I>` or `XFn<dyn Fn>`.
    pub fn dynamic(&self) -> bool {
        matches!(self, Ty::Iface(..) | Ty::Fn(..))
    }
    pub fn map(&self, f: &mut impl FnMut(&Ty) -> Option<Ty>) -> Ty {
        if let Some(t) = f(self) {
            return t;
        }
        let mut b = |t: &Ty| Box::new(t.map(f));
        match self {
            Ty::List(t) => Ty::List(b(t)),
            Ty::Set(t) => Ty::Set(b(t)),
            Ty::Nullable(t) => Ty::Nullable(b(t)),
            Ty::Map(k, v) => Ty::Map(b(k), b(v)),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| t.map(f)).collect()),
            Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(|t| t.map(f)).collect(), Box::new(r.map(f))),
            Ty::Adt(id, ts) => Ty::Adt(*id, ts.iter().map(|t| t.map(f)).collect()),
            Ty::Iface(id, ts) => Ty::Iface(*id, ts.iter().map(|t| t.map(f)).collect()),
            Ty::Handle(h, t) => Ty::Handle(*h, b(t)),
            t => t.clone(),
        }
    }
    pub fn subst(&self, from: &[usize], to: &[Ty]) -> Ty {
        self.map(&mut |t| match t {
            Ty::Param(p) => from.iter().position(|x| x == p).map(|i| to[i].clone()),
            _ => None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AMode {
    /// By value: copied or moved.
    Own,
    Ref,
    Mut,
    /// Reference to the full stored value, for generic parameters.
    FullRef,
    FullMut,
}

#[derive(Clone, Debug)]
pub struct HArg {
    pub mode: AMode,
    pub e: HExpr,
    /// Moving this argument requires the caller to write `own`.
    pub needs_own: bool,
}

#[derive(Clone, Debug)]
pub struct HExpr {
    pub kind: HK,
    pub ty: Ty,
    pub span: Span,
}

/// Where a failure goes: out of the function, or to an enclosing `catch`.
#[derive(Clone, Debug)]
pub struct ThrowTo {
    pub label: Option<usize>,
    pub upcast: Option<Ty>,
    /// Which one it is of `throws A, B`.
    pub case: Option<(AdtId, usize)>,
}

#[derive(Clone, Debug)]
pub enum TPart {
    Lit(String),
    Code(HExpr),
}

#[derive(Clone, Debug)]
pub enum HK {
    Unit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Char(char),
    Str(String),
    Null,
    /// `val a: Int`: nothing yet.
    Later,
    /// A top-level or `static` value that is made once and shared.
    Static(usize),
    Template(Vec<TPart>),
    Var { id: LocalId, narrowed: bool },
    Field(Box<HExpr>, AdtId, usize),
    TupleField(Box<HExpr>, usize),
    Index(Box<HExpr>, Box<HExpr>),
    MapGet(Box<HExpr>, Box<HExpr>),
    GetOrPut(Box<HExpr>, Box<HExpr>, Box<HExpr>),
    List(Vec<HExpr>),
    MapLit(Vec<(HExpr, HExpr)>),
    SetNew,
    Tuple(Vec<HExpr>),
    Neg(Box<HExpr>),
    Not(Box<HExpr>),
    Bin(BinOp, Box<HExpr>, Box<HExpr>),
    Range(Box<HExpr>, Box<HExpr>, bool),
    Elvis(Box<HExpr>, Box<HExpr>),
    NotNull(Box<HExpr>),
    /// `T` used as `T?`.
    Wrap(Box<HExpr>),
    /// Class to interface; the target is this expression's type.
    Upcast(Box<HExpr>),
    /// `value is Class`
    Is(Box<HExpr>, Ty),
    /// `direct` calls (`super.name()`) skip overriding.
    Call { f: FnId, targs: Vec<Ty>, args: Vec<HArg>, throws: Option<ThrowTo>, direct: bool },
    CallVal(Box<HExpr>, Vec<HExpr>),
    New { adt: AdtId, variant: usize, targs: Vec<Ty>, args: Vec<HExpr> },
    Copy { base: Box<HExpr>, adt: AdtId, sets: Vec<(usize, HExpr)> },
    /// `recv?.body` (unwrap) or `recv.let { body }`.
    Bind { id: LocalId, mode: Mode, unwrap: bool, flat: bool, recv: Box<HExpr>, body: Box<HExpr> },
    /// `keeps`: it copies what it uses from around it, instead of taking it away.
    Lambda { params: Vec<LocalId>, body: Box<HExpr>, keeps: bool },
    If(Box<HExpr>, Box<HExpr>, Option<Box<HExpr>>),
    When { mode: Mode, subject: Box<HExpr>, arms: Vec<HArm> },
    Block(Vec<HStmt>, Option<Box<HExpr>>),
    TryCatch { body: Box<HExpr>, catches: Vec<HCatch> },
    Throw(Box<HExpr>, ThrowTo),
    Return(Option<Box<HExpr>>),
    /// With the number of the loop.
    Break(usize),
    Continue(usize),
}

#[derive(Clone, Debug)]
pub struct HArm {
    pub pats: Vec<HPat>,
    pub guard: Option<HExpr>,
    pub body: HExpr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum HPat {
    Wild,
    Bind(LocalId),
    Lit(HExpr),
    Range(HExpr, HExpr, bool),
    Variant(AdtId, usize, Vec<HPat>),
    Tuple(Vec<HPat>),
    Null,
    Some(Box<HPat>),
    /// An interface value that is really this class.
    Down(Ty, Box<HPat>),
}

impl HPat {
    pub fn binds(&self, out: &mut Vec<LocalId>) {
        match self {
            HPat::Bind(id) => out.push(*id),
            HPat::Variant(_, _, ps) | HPat::Tuple(ps) => ps.iter().for_each(|p| p.binds(out)),
            HPat::Some(p) | HPat::Down(_, p) => p.binds(out),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ForKind {
    Plain,
    /// `(k, v)` over a Map.
    Pair,
    /// `(i, x)` over `list.withIndex()`.
    Enumerate,
    /// `(a, b)` over a list of tuples.
    Tuple,
}

#[derive(Clone, Debug)]
pub struct HCatch {
    pub label: usize,
    pub err: Ty,
    pub var: LocalId,
    pub handler: HExpr,
}

#[derive(Clone, Debug)]
pub enum HStmt {
    Let(LocalId, HExpr),
    LetTuple(Vec<LocalId>, HExpr),
    Assign { target: HExpr, op: Option<BinOp>, value: HExpr, span: Span },
    Expr(HExpr),
    While { id: usize, cond: HExpr, body: HExpr },
    For { id: usize, mode: Mode, kind: ForKind, ids: Vec<LocalId>, iter: HExpr, body: HExpr },
}

macro_rules! kids {
    ($name:ident, $stmt:ident, $($m:tt)?) => {
        pub fn $stmt<'a>(s: &'a $($m)? HStmt, f: &mut dyn FnMut(&'a $($m)? HExpr)) {
            match s {
                HStmt::Let(_, e) | HStmt::LetTuple(_, e) | HStmt::Expr(e) => f(e),
                HStmt::Assign { target, value, .. } => { f(target); f(value) }
                HStmt::While { cond, body, .. } => { f(cond); f(body) }
                HStmt::For { iter, body, .. } => { f(iter); f(body) }
            }
        }
        impl HExpr {
            /// Visit direct sub-expressions.
            pub fn $name<'a>(&'a $($m)? self, f: &mut dyn FnMut(&'a $($m)? HExpr)) {
                match &$($m)? self.kind {
                    HK::Unit | HK::Int(_) | HK::Float(_) | HK::Bool(_) | HK::Char(_) | HK::Str(_) | HK::Null | HK::Later | HK::Static(_)
                    | HK::Var { .. } | HK::SetNew | HK::Break(_) | HK::Continue(_) | HK::Return(None) => {}
                    HK::Template(ps) => for p in ps { if let TPart::Code(e) = p { f(e) } },
                    HK::Field(e, ..) | HK::TupleField(e, _) | HK::Neg(e) | HK::Not(e) | HK::NotNull(e) | HK::Wrap(e)
                    | HK::Upcast(e) | HK::Is(e, _) | HK::Throw(e, _) | HK::Return(Some(e)) | HK::Lambda { body: e, .. } => f(e),
                    HK::Index(a, b) | HK::MapGet(a, b) | HK::Bin(_, a, b) | HK::Range(a, b, _) | HK::Elvis(a, b)
                    | HK::Bind { recv: a, body: b, .. } => { f(a); f(b) }
                    HK::TryCatch { body, catches } => { f(body); for c in catches { f(&$($m)? c.handler) } }
                    HK::GetOrPut(a, b, c) => { f(a); f(b); f(c) }
                    HK::List(es) | HK::Tuple(es) | HK::New { args: es, .. } => for e in es { f(e) },
                    HK::MapLit(es) => for (k, v) in es { f(k); f(v) },
                    HK::Call { args, .. } => for a in args { f(&$($m)? a.e) },
                    HK::CallVal(e, es) => { f(e); for e in es { f(e) } }
                    HK::Copy { base, sets, .. } => { f(base); for (_, e) in sets { f(e) } }
                    HK::If(c, t, e) => { f(c); f(t); if let Some(e) = e { f(e) } }
                    HK::When { subject, arms, .. } => {
                        f(subject);
                        for a in arms { if let Some(g) = &$($m)? a.guard { f(g) } f(&$($m)? a.body) }
                    }
                    HK::Block(ss, e) => { for s in ss { $stmt(s, f) } if let Some(e) = e { f(e) } }
                }
            }
        }
    };
}
kids!(kids, stmt_kids,);
kids!(kids_mut, stmt_kids_mut, mut);

impl HExpr {
    /// Names a stored value, as opposed to computing a new one.
    pub fn is_place(&self) -> bool {
        match &self.kind {
            HK::Var { .. } | HK::GetOrPut(..) => true,
            HK::Field(e, ..) | HK::TupleField(e, _) | HK::Index(e, _) | HK::NotNull(e) | HK::MapGet(e, _) => e.is_place(),
            _ => false,
        }
    }
    pub fn root(&self) -> Option<LocalId> {
        match &self.kind {
            HK::Var { id, .. } => Some(*id),
            HK::Field(e, ..) | HK::TupleField(e, _) | HK::Index(e, _) | HK::NotNull(e) | HK::MapGet(e, _)
            | HK::GetOrPut(e, ..) => e.root(),
            _ => None,
        }
    }
    /// Every local mentioned anywhere inside.
    pub fn vars(&self, out: &mut Vec<LocalId>) {
        if let HK::Var { id, .. } = self.kind {
            out.push(id);
        }
        self.kids(&mut |e| e.vars(out));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LocalKind {
    Let,
    Param,
    Loop,
    Pattern,
    LambdaParam,
    This,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
    pub span: Span,
    pub kind: LocalKind,
    pub mode: Mode,
    pub mutable: bool,
    pub used: bool,
}

#[derive(Clone, Debug)]
pub struct FieldDef {
    pub name: String,
    pub span: Span,
    pub ty: Ty,
    pub mutable: bool,
    pub private: bool,
    pub protected: bool,
    pub boxed: bool,
    /// Gets its value in `init`, or later.
    pub late: bool,
    /// Has nothing in it before that, so it is kept as `T?`.
    pub held: bool,
    pub default: Option<ast::Expr>,
    /// Set for properties declared in the class body.
    pub init: Option<HExpr>,
    /// The class that declares it; subclasses list inherited fields first.
    pub from: AdtId,
    /// Holds its value while an object is being made.
    pub local: Option<LocalId>,
}

pub struct VariantDef {
    pub name: String,
    pub fields: Vec<FieldDef>,
}

pub struct AdtDef {
    pub name: String,
    /// The outermost class around this one, or itself.
    pub family: String,
    pub span: Span,
    pub is_enum: bool,
    pub data: bool,
    /// Made inside another object, which it keeps as `$outer`.
    pub inner: bool,
    pub tparams: Vec<usize>,
    pub variants: Vec<VariantDef>,
    pub methods: Vec<FnId>,
    pub ifaces: Vec<(IfaceId, Vec<Ty>)>,
    pub is_abstract: bool,
    pub is_final: bool,
    pub sealed: bool,
    pub private_ctor: bool,
    pub object: bool,
    /// Made by a library. With `data` it is a value, otherwise every copy means the same thing.
    pub native: bool,
    pub parent: Option<AdtId>,
    /// The type arguments given to the parent, as in `class Names : Repo<String>()`.
    pub parent_args: Vec<Ty>,
    /// The parent's constructor call, before and after checking.
    pub up_ast: Option<(Span, Vec<ast::Arg>)>,
    pub up: Option<HExpr>,
    /// What the constructor of a class takes.
    pub params: Vec<ParamDef>,
    /// `static val`: the name, which global it is, private, protected.
    pub statics: Vec<(String, usize, bool, bool)>,
    /// Constructor-parameter locals that property initializers can read.
    pub init_locals: Vec<LocalId>,
}

pub struct IfaceDef {
    pub name: String,
    pub sealed: bool,
    pub span: Span,
    pub tparams: Vec<usize>,
    pub parents: Vec<(IfaceId, Vec<Ty>)>,
    pub methods: Vec<FnId>,
}

pub struct TParamDef {
    pub name: String,
    pub span: Span,
    pub comparable: bool,
    pub hashable: bool,
    pub ifaces: Vec<(IfaceId, Vec<Ty>)>,
}

#[derive(Clone)]
pub struct ParamDef {
    pub name: String,
    pub span: Span,
    pub ty: Ty,
    pub mode: Mode,
    pub default: Option<ast::Expr>,
    /// Takes any number of values, as a list.
    pub many: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Owner {
    None,
    Adt(AdtId),
    Iface(IfaceId),
    /// Extension function: the receiver type is `FnDef::recv`.
    Ext,
}

pub struct FnDef {
    pub name: String,
    pub span: Span,
    pub owner: Owner,
    pub is_static: bool,
    pub private: bool,
    pub protected: bool,
    /// Used without parentheses, like a field.
    pub getter: bool,
    pub self_mode: Mode,
    pub recv: Option<Ty>,
    pub tparams: Vec<usize>,
    pub params: Vec<ParamDef>,
    pub ret: Option<Ty>,
    pub throws: Option<Ty>,
    pub ast: Option<ast::Fun>,
    /// Implemented by the runtime under this name; the flag means "takes a source line".
    pub runtime: Option<(String, bool)>,
    pub this: Option<LocalId>,
    pub locals: Vec<LocalId>,
    pub body: Option<HExpr>,
}

impl FnDef {
    /// Is the body in another language?
    pub fn native(&self) -> bool {
        self.ast.as_ref().is_some_and(|a| a.native)
    }
}

pub struct Program {
    pub adts: Vec<AdtDef>,
    pub ifaces: Vec<IfaceDef>,
    pub fns: Vec<FnDef>,
    pub tparams: Vec<TParamDef>,
    pub locals: Vec<Local>,
    /// Where `final` names are declared whose insides may change.
    pub finals: std::collections::HashSet<Span>,
    pub autos: std::collections::HashSet<Span>,
    pub nulls: std::collections::HashSet<Span>,
    /// Loop variables and pointers into something that stays as it is while the function runs.
    pub steady: std::collections::HashSet<LocalId>,
    /// Values behind `HK::Static`.
    pub statics: Vec<HExpr>,
}

impl Program {
    /// An interface and everything it builds on.
    pub fn iface_all(&self, i: IfaceId, args: &[Ty]) -> Vec<(IfaceId, Vec<Ty>)> {
        let mut out = vec![(i, args.to_vec())];
        let mut at = 0;
        while at < out.len() {
            let (i, args) = out[at].clone();
            for (p, ps) in &self.ifaces[i].parents {
                if !out.iter().any(|x| x.0 == *p) {
                    out.push((*p, ps.iter().map(|t| t.subst(&self.ifaces[i].tparams, &args)).collect()));
                }
            }
            at += 1;
        }
        out
    }
    pub fn iface_methods(&self, i: IfaceId) -> Vec<FnId> {
        let own: Vec<Ty> = self.ifaces[i].tparams.iter().map(|t| Ty::Param(*t)).collect();
        self.iface_all(i, &own).into_iter().flat_map(|x| self.ifaces[x.0].methods.clone()).collect()
    }
    /// The `compareTo` that puts objects of a class in order.
    pub fn compare_fn(&self, a: AdtId) -> Option<FnId> {
        self.adts[a].methods.iter().copied().find(|m| {
            let f = &self.fns[*m];
            f.name == "compareTo"
                && !f.is_static
                && f.self_mode == Mode::Read
                && f.ret == Some(Ty::Int)
                && f.throws.is_none()
                && matches!(&f.params[..], [ParamDef { mode: Mode::Read, ty: Ty::Adt(b, _), .. }] if self.descends(a, *b))
        })
    }
    /// The `equals` that says when two objects of a class are the same.
    pub fn equals_fn(&self, a: AdtId) -> Option<FnId> {
        self.own_fn(a, "equals", &Ty::Bool, 1)
    }
    /// The `hashCode` that goes with it.
    pub fn hash_fn(&self, a: AdtId) -> Option<FnId> {
        self.own_fn(a, "hashCode", &Ty::Int, 0)
    }
    fn own_fn(&self, a: AdtId, name: &str, ret: &Ty, params: usize) -> Option<FnId> {
        self.adts[a].methods.iter().copied().find(|m| {
            let f = &self.fns[*m];
            f.name == name && !f.is_static && f.self_mode == Mode::Read && f.ret.as_ref() == Some(ret) && f.throws.is_none() && f.params.len() == params && f.body.is_some()
                && f.params.iter().all(|p| p.mode == Mode::Read && matches!(&p.ty, Ty::Adt(b, _) if self.descends(a, *b)))
        })
    }
    /// An enum whose cases hold nothing: ordered as written.
    pub fn plain_enum(&self, a: AdtId) -> bool {
        let a = &self.adts[a];
        a.is_enum && !a.variants.is_empty() && a.variants.iter().all(|v| v.fields.is_empty())
    }
    pub fn setup_fn(&self, a: AdtId) -> Option<FnId> {
        self.adts[a].methods.iter().copied().find(|m| self.fns[*m].name == "$init" && self.fns[*m].owner == Owner::Adt(a))
    }

    /// Is `a` the class `b`, or below it?
    pub fn descends(&self, a: AdtId, b: AdtId) -> bool {
        a == b || self.adts[a].parent.is_some_and(|p| self.descends(p, b))
    }
    pub fn own_args(&self, a: AdtId) -> Vec<Ty> {
        self.adts[a].tparams.iter().map(|t| Ty::Param(*t)).collect()
    }
    /// What `a<args>` is as its parent class `to`: the type arguments of `to`.
    pub fn up_args(&self, a: AdtId, args: &[Ty], to: AdtId) -> Vec<Ty> {
        let d = &self.adts[a];
        match d.parent {
            Some(p) if a != to => {
                let args: Vec<Ty> = d.parent_args.iter().map(|t| t.subst(&d.tparams, args)).collect();
                self.up_args(p, &args, to)
            }
            _ => args.to_vec(),
        }
    }
    /// Is this a function of an interface with type parameters of its own?
    pub fn open(&self, f: FnId) -> bool {
        let f = &self.fns[f];
        matches!(f.owner, Owner::Iface(i) if f.tparams.len() > self.ifaces[i].tparams.len())
    }

    /// The type parameters of `to`, a relative of `a`, in terms of those of `a`.
    pub fn over_args(&self, a: AdtId, to: AdtId) -> Vec<Ty> {
        if self.descends(a, to) {
            return self.up_args(a, &self.own_args(a), to);
        }
        let shared = self.common(a, to).unwrap();
        let (mine, theirs) = (self.up_args(a, &self.own_args(a), shared), self.up_args(to, &self.own_args(to), shared));
        self.own_args(to).iter().map(|t| theirs.iter().position(|x| x == t).map_or(Ty::Error, |i| mine[i].clone())).collect()
    }
    /// The classes that are both a `from` and the interface `to`, with their type
    /// arguments. Err if those cannot be known for one of them.
    pub fn behind(&self, from: &Ty, to: &Ty) -> Result<Vec<(AdtId, Vec<Ty>)>, AdtId> {
        let mut out = vec![];
        for (c, d) in self.adts.iter().enumerate() {
            // `$with_...` holds a lambda, and is only ever that one interface.
            if d.is_abstract || d.name.starts_with('$') {
                continue;
            }
            // Work out the type arguments from those of the two sides.
            let mut args: Vec<Option<Ty>> = vec![None; d.tparams.len()];
            let mut fit = |have: &[Ty], want: &[Ty]| {
                have.iter().zip(want).all(|(h, w)| match h {
                    Ty::Param(p) if d.tparams.contains(p) => {
                        let slot = &mut args[d.tparams.iter().position(|t| t == p).unwrap()];
                        slot.get_or_insert(w.clone()) == w
                    }
                    h => h == w,
                })
            };
            let mut side = |t: &Ty| match t {
                Ty::Iface(i, want) => d.ifaces.iter().find(|x| x.0 == *i).is_some_and(|x| fit(&x.1, want)),
                Ty::Adt(a, want) => self.descends(c, *a) && fit(&self.up_args(c, &self.own_args(c), *a), want),
                _ => false,
            };
            if side(from) && side(to) {
                out.push((c, args.into_iter().collect::<Option<Vec<Ty>>>().ok_or(c)?));
            }
        }
        Ok(out)
    }
    /// The classes that a value of a sealed type can really be.
    pub fn cases(&self, t: &Ty) -> Option<Vec<(AdtId, Vec<Ty>)>> {
        let open = |c: AdtId| (c, vec![Ty::Error; self.adts[c].tparams.len()]);
        match t {
            Ty::Iface(i, _) if self.ifaces[*i].sealed => Some(self.behind(t, t).unwrap_or_else(|_| {
                (0..self.adts.len()).filter(|c| !self.adts[*c].is_abstract && self.adts[*c].ifaces.iter().any(|x| x.0 == *i)).map(open).collect()
            })),
            Ty::Adt(a, args) if self.adts[*a].sealed => {
                let of = |c: AdtId| (c, self.over_args(*a, c).iter().map(|t| t.subst(&self.adts[*a].tparams, args)).collect());
                Some(self.below(*a).into_iter().filter(|c| !self.adts[*c].is_abstract).map(of).collect())
            }
            _ => None,
        }
    }
    /// Do all classes of a family simply pass their type parameters on?
    pub fn plain_family(&self, a: AdtId) -> bool {
        self.below(self.top(a)).into_iter().all(|c| self.adts[c].parent.is_none() || self.adts[c].parent_args == self.own_args(c))
    }
    /// The topmost parent. Its whole family shares one struct in the generated code.
    pub fn top(&self, a: AdtId) -> AdtId {
        self.adts[a].parent.map_or(a, |p| self.top(p))
    }
    /// The class itself and everything below it.
    pub fn below(&self, a: AdtId) -> Vec<AdtId> {
        (0..self.adts.len()).filter(|d| self.descends(*d, a)).collect()
    }
    pub fn extended(&self, a: AdtId) -> bool {
        self.adts.iter().any(|d| d.parent == Some(a))
    }
    pub fn in_family(&self, a: AdtId) -> bool {
        self.adts[a].parent.is_some() || self.extended(a)
    }
    /// The nearest class that both descend from.
    pub fn common(&self, a: AdtId, b: AdtId) -> Option<AdtId> {
        if self.descends(b, a) { Some(a) } else { self.common(self.adts[a].parent?, b) }
    }
    /// Made by a generated `new_` function rather than a plain struct literal?
    pub fn has_new(&self, a: AdtId) -> bool {
        !self.adts[a].is_enum && (self.in_family(a) || self.setup_fn(a).is_some() || self.adts[a].variants[0].fields.iter().any(|f| f.init.is_some()))
    }
    /// What a call to `f` can end up running: the classes, and their version of it.
    pub fn versions(&self, f: FnId) -> Vec<(AdtId, FnId)> {
        let d = &self.fns[f];
        let Owner::Adt(a) = d.owner else { return vec![] };
        if d.is_static || d.private || !self.extended(a) {
            return vec![];
        }
        let find = |c: AdtId| self.adts[c].methods.iter().copied().find(|m| self.fns[*m].name == d.name);
        let all: Vec<_> = self.below(a).into_iter().filter_map(|c| Some((c, find(c)?))).collect();
        if all.iter().all(|x| x.1 == f) { vec![] } else { all }
    }

    pub fn field_ty(&self, adt: AdtId, args: &[Ty], variant: usize, field: usize) -> Ty {
        let a = &self.adts[adt];
        a.variants[variant].fields[field].ty.subst(&a.tparams, args)
    }

    /// Can this type be a Map key or a Set item?
    pub fn hashable(&self, t: &Ty) -> bool {
        self.all_parts(t, &mut vec![], &|p, t| match t {
            Ty::Float | Ty::Map(..) | Ty::Set(_) | Ty::Fn(..) | Ty::Iface(..) | Ty::Handle(..) | Ty::Range => Some(false),
            Ty::Adt(a, _) if p.in_family(*a) || p.adts[*a].native => Some(false),
            // Equal objects have to end up in the same place.
            Ty::Adt(a, _) if p.equals_fn(*a).is_some() => Some(p.hash_fn(*a).is_some()),
            Ty::Param(i) => Some(p.tparams[*i].hashable),
            _ => None,
        }, true)
    }

    /// Like `hashable`, but leaves type parameters to the user of the type.
    pub fn can_derive_hash(&self, t: &Ty) -> bool {
        self.all_parts(t, &mut vec![], &|p, t| match t {
            Ty::Adt(a, _) if p.in_family(*a) || p.adts[*a].native => Some(false),
            Ty::Adt(a, _) if p.equals_fn(*a).is_some() => Some(p.hash_fn(*a).is_some()),
            Ty::Float | Ty::Map(..) | Ty::Set(_) | Ty::Fn(..) | Ty::Iface(..) | Ty::Handle(..) | Ty::Range => Some(false),
            _ => None,
        }, true)
    }

    /// Copied implicitly instead of moved?
    /// Does this class keep what changes in a `Shared`? Then a copy is as good as the thing itself.
    pub fn shares(&self, a: AdtId, deep: usize) -> bool {
        let fields = self.adts[a].variants.iter().flat_map(|v| &v.fields);
        deep < 20 && !self.in_family(a) && fields.into_iter().any(|f| match &f.ty {
            Ty::Handle(Handle::Shared, _) => true,
            Ty::Adt(b, _) => *b != a && self.adts[*b].variants.iter().all(|v| v.fields.iter().all(|f| !f.mutable)) && self.shares(*b, deep + 1),
            _ => false,
        })
    }
    /// Can something in a value of this type change while it stays the same value?
    pub fn moves_inside(&self, t: &Ty) -> bool {
        match t {
            Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Iface(..) => true,
            Ty::Nullable(t) => self.moves_inside(t),
            Ty::Tuple(ts) => ts.iter().any(|t| self.moves_inside(t)),
            Ty::Adt(a, _) => {
                let a = &self.adts[*a];
                a.native || self.extended_or_changes(a)
            }
            _ => false,
        }
    }
    fn extended_or_changes(&self, a: &AdtDef) -> bool {
        a.variants.iter().any(|v| v.fields.iter().any(|f| f.mutable)) || a.methods.iter().any(|m| self.fns[*m].self_mode == Mode::Mut)
    }
    /// `final Point p` of a point that never changes is not open to changes either.
    pub fn settle_finals(&mut self) {
        loop {
            let mut stop = vec![];
            for (a, d) in self.adts.iter().enumerate() {
                for (v, d) in d.variants.iter().enumerate() {
                    for (f, d) in d.fields.iter().enumerate() {
                        if d.mutable && self.finals.contains(&d.span) && !self.moves_inside(&d.ty) {
                            stop.push((a, v, f));
                        }
                    }
                }
            }
            if stop.is_empty() {
                return;
            }
            for (a, v, f) in stop {
                self.adts[a].variants[v].fields[f].mutable = false;
            }
        }
    }
    pub fn copyable(&self, t: &Ty) -> bool {
        self.all_parts(t, &mut vec![], &|p, t| match t {
            Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Iface(..) | Ty::Param(_) => Some(false),
            Ty::Fn(..) | Ty::Handle(..) => Some(true),
            Ty::Adt(id, _) if p.adts[*id].native => Some(!p.adts[*id].data || p.adts[*id].methods.iter().all(|m| p.fns[*m].self_mode == Mode::Read)),
            Ty::Adt(id, _) => {
                let a = &p.adts[*id];
                let frozen = a.variants.iter().all(|v| v.fields.iter().all(|f| !f.mutable));
                if frozen && (a.is_enum || a.data || p.shares(*id, 0)) { None } else { Some(false) }
            }
            _ => None,
        }, false)
    }

    /// Does `test` hold for a type and everything stored inside it?
    /// `test` answers directly or returns None to look inside.
    fn all_parts(&self, t: &Ty, seen: &mut Vec<AdtId>, test: &dyn Fn(&Program, &Ty) -> Option<bool>, on_cycle: bool) -> bool {
        if let Some(b) = test(self, t) {
            return b;
        }
        match t {
            Ty::List(t) | Ty::Nullable(t) => self.all_parts(t, seen, test, on_cycle),
            Ty::Tuple(ts) => ts.iter().all(|t| self.all_parts(t, seen, test, on_cycle)),
            Ty::Adt(id, args) => {
                if seen.contains(id) {
                    return on_cycle;
                }
                seen.push(*id);
                let a = &self.adts[*id];
                let ok = (0..a.variants.len()).all(|v| {
                    (0..a.variants[v].fields.len())
                        .all(|f| self.all_parts(&self.field_ty(*id, args, v, f), seen, test, on_cycle))
                });
                seen.pop();
                ok
            }
            _ => true,
        }
    }

    pub fn show(&self, t: &Ty) -> String {
        let list = |ts: &[Ty]| ts.iter().map(|t| self.show(t)).collect::<Vec<_>>().join(", ");
        match t {
            Ty::Int => "Int".into(),
            Ty::Float => "Float".into(),
            Ty::Bool => "Bool".into(),
            Ty::Char => "Char".into(),
            Ty::Str => "String".into(),
            Ty::Unit => "Unit".into(),
            Ty::Never => "Nothing".into(),
            Ty::Range => "Range".into(),
            Ty::List(t) => format!("List<{}>", self.show(t)),
            Ty::Set(t) => format!("Set<{}>", self.show(t)),
            Ty::Map(k, v) => format!("Map<{}, {}>", self.show(k), self.show(v)),
            Ty::Nullable(t) if matches!(**t, Ty::Fn(..)) => format!("({})?", self.show(t)),
            Ty::Nullable(t) => format!("{}?", self.show(t)),
            Ty::Tuple(ts) => format!("({})", list(ts)),
            Ty::Fn(ps, r) => format!("({}) -> {}", list(ps), self.show(r)),
            Ty::Adt(id, ts) if ts.is_empty() => shown(&self.adts[*id].name).into(),
            Ty::Adt(id, ts) => format!("{}<{}>", shown(&self.adts[*id].name), list(ts)),
            Ty::Iface(id, ts) if ts.is_empty() => self.ifaces[*id].name.clone(),
            Ty::Iface(id, ts) => format!("{}<{}>", self.ifaces[*id].name, list(ts)),
            Ty::Handle(h, t) => format!("{h:?}<{}>", self.show(t)),
            Ty::Param(i) => self.tparams[*i].name.clone(),
            Ty::Var(_) | Ty::Error => "_".into(),
        }
    }
}

/// How a local variable is held in the generated code.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Repr {
    Val,
    Ref,
    Mut,
}

impl Program {
    pub fn repr(&self, id: LocalId) -> Repr {
        let l = &self.locals[id];
        match l.mode {
            Mode::Own => Repr::Val,
            Mode::Mut => Repr::Mut,
            Mode::Read if l.ty.scalar() || (l.kind == LocalKind::Pattern && self.copyable(&l.ty)) => Repr::Val,
            Mode::Read => Repr::Ref,
        }
    }
}

/// The class of an object without a name is called after what it was made from: `Shape$1`.
pub fn shown(name: &str) -> &str {
    name.split_once('$').map_or(name, |s| if s.0.is_empty() { name } else { s.0 })
}
