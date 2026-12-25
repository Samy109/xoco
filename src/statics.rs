//! `static int made = 0;` that changes. Inside it is a `Shared`, so threads never see it half changed:
//! reading takes a copy, and what changes it or looks inside happens in one `with { }` block.
use crate::ast::{self, BinOp, Mode, EK, SK};
use crate::check::{Cx, Exp, AUTO};
use crate::diag::{Diag, Span};
use crate::hir::*;

/// Is a function called in there? It could use the same static value.
fn calls(e: &ast::Expr) -> bool {
    !matches!(e.kind, EK::Lambda(_)) && format!("{:?}", e.kind).contains("Call {")
}
fn block(stmts: Vec<ast::Stmt>, span: Span) -> ast::Expr {
    ast::Expr { kind: EK::Block(ast::Block { stmts, span }), span }
}

impl Cx {
    /// The name of a static value while it is held.
    fn held(g: usize) -> String {
        format!("$lock{g}")
    }

    /// The static value of a class, or of one of its parents or outer classes.
    fn static_of(&self, a: AdtId, n: &str) -> Option<usize> {
        let mut at = Some(a);
        while let Some(a) = at {
            if let Some(s) = self.p.adts[a].statics.iter().find(|s| s.0 == n) {
                return Some(s.1);
            }
            at = self.p.adts[a].parent;
        }
        None
    }

    /// `made` or `Dog.made`, when that is a static value that can change and is not held yet.
    fn moving(&mut self, e: &ast::Expr) -> Option<usize> {
        if let EK::Name(n) = &e.kind {
            if let Some(id) = self.lookup(n).filter(|id| self.autos.contains(id)) {
                return self.lookup(&Self::held(AUTO + id)).is_none().then_some(AUTO + id);
            }
        }
        let g = match &e.kind {
            EK::Name(n) if self.loose_names.contains(n) && self.lookup(n).is_none() => {
                if let Some(t) = self.fc.this {
                    let ty = self.p.locals[t].ty.clone();
                    if self.has_field(&ty, n) {
                        return None;
                    }
                }
                let Owner::Adt(a) = self.fc.owner else { return None };
                self.static_of(a, n)?
            }
            EK::Field { obj, name, safe: false } if self.loose_names.contains(&name.s) => {
                let a = self.type_ref(obj)?;
                self.static_of(a, &name.s)?
            }
            _ => return None,
        };
        (self.globals[g].changes && self.lookup(&Self::held(g)).is_none()).then_some(g)
    }

    /// The same for what is inside it: `all[0].name`.
    fn loose_root(&mut self, e: &ast::Expr) -> Option<usize> {
        if let Some(g) = self.moving(e) {
            return Some(g);
        }
        match &e.kind {
            EK::Field { obj, .. } | EK::Index(obj, _) | EK::NotNull(obj) => self.loose_root(obj),
            _ => None,
        }
    }

    /// Reading the whole value.
    pub fn read_static(&mut self, g: usize, span: Span) -> HExpr {
        if let Some(id) = self.lookup(&Self::held(g)) {
            return self.var(id, span);
        }
        let h = self.global_of(g, span);
        let Ty::Handle(_, t) = self.shallow(&h.ty) else { return h };
        self.runtime_call("get", vec![h], *t, span)
    }

    /// Do something while the value is held.
    fn hold(&mut self, g: usize, what: ast::Stmt, exp: &Exp) -> HExpr {
        let span = what.span;
        let ex = |kind| ast::Expr { kind, span };
        let name = |s: &str| ast::Name { s: s.into(), span };
        let h = self.global_of(g, span);
        if matches!(h.ty, Ty::Error) {
            return h;
        }
        self.lowered.push(Some(h));
        let on = ex(EK::Lowered(self.lowered.len() - 1));
        let param = ast::LambdaParam { pat: ast::Pat::Name(name(&Self::held(g))), ty: None };
        let l = ast::Lambda { whole: false, open: false, params: Some(vec![param]), body: ast::Block { stmts: vec![what], span } };
        let f = ex(EK::Field { obj: Box::new(on), name: name("with"), safe: false });
        self.expr(&ex(EK::Call { callee: Box::new(f), targs: vec![], args: vec![crate::java::arg(ex(EK::Lambda(l)), Mode::Read)] }), exp)
    }

    /// Work `e` out first, and use its result by name.
    fn before(&mut self, e: &mut ast::Expr, first: &mut Vec<ast::Stmt>) {
        let name = ast::Name { s: format!("$pre{}", self.lowered.len()), span: e.span };
        self.lowered.push(None);
        let init = std::mem::replace(e, ast::Expr { kind: EK::Name(name.s.clone()), span: e.span });
        first.push(ast::Stmt { span: e.span, kind: SK::Let { mutable: false, pat: ast::Pat::Name(name), ty: None, init } });
    }

    /// An expression that looks into a static value or changes it.
    pub fn use_static(&mut self, e: &ast::Expr, exp: &Exp) -> Option<HExpr> {
        if self.loose_names.is_empty() {
            return None;
        }
        let span = e.span;
        let mut whole = e.clone();
        let mut first = vec![];
        let g = match &mut whole.kind {
            EK::Field { obj, .. } | EK::Index(obj, _) => {
                if self.moving(e).is_some() {
                    return None;
                }
                let g = self.loose_root(obj)?;
                let f = EK::Field { obj: Box::new(whole), name: ast::Name { s: "clone".into(), span }, safe: false };
                whole = ast::Expr { span, kind: EK::Call { callee: Box::new(ast::Expr { kind: f, span }), targs: vec![], args: vec![] } };
                g
            }
            EK::Call { callee, args, .. } => {
                let on = match &callee.kind {
                    EK::Field { obj, .. } => self.loose_root(obj),
                    _ => None,
                };
                let g = match on {
                    Some(g) => g,
                    None => args.iter().filter(|a| a.mode == Mode::Mut).find_map(|a| self.loose_root(&a.expr))?,
                };
                for a in args.iter_mut().filter(|a| a.mode != Mode::Mut && calls(&a.expr)) {
                    self.before(&mut a.expr, &mut first);
                }
                g
            }
            _ => return None,
        };
        if first.is_empty() {
            return Some(self.hold(g, ast::Stmt { span, kind: SK::Expr(whole) }, exp));
        }
        first.push(ast::Stmt { span, kind: SK::Expr(whole) });
        Some(self.expr(&block(first, span), exp))
    }

    /// `made = 5`, `made++` and `all[0].name = "Rex"`
    pub fn set_static(&mut self, target: &ast::Expr, op: Option<BinOp>, value: &ast::Expr, span: Span) -> Option<HExpr> {
        if self.loose_names.is_empty() {
            return None;
        }
        let direct = self.moving(target);
        let g = match direct {
            Some(g) => g,
            None => self.loose_root(target)?,
        };
        if g < AUTO && direct.is_some() && self.p.finals.contains(&self.globals[g].name.span) {
            let n = self.globals[g].name.clone();
            let d = Diag::error("not-changeable", target.span, format!("`{}` is `final`, so it stays the same one", n.s)).note(n.span, "declared here").help(format!("change what is in it, as in `{}.add(...)`, or leave out `final`", n.s));
            self.err(d);
        }
        if let (Some(g), None) = (direct, op) {
            let h = self.global_of(g, span);
            let Ty::Handle(_, t) = self.shallow(&h.ty) else { return Some(h) };
            self.lent(value);
            let v = self.check(value, &t);
            return Some(self.runtime_call("set", vec![h, v], Ty::Unit, span));
        }
        let (mut value, mut first) = (value.clone(), vec![]);
        if calls(&value) {
            self.before(&mut value, &mut first);
        }
        let set = ast::Stmt { span, kind: SK::Assign { target: target.clone(), op, value } };
        if first.is_empty() {
            return Some(self.hold(g, set, &Exp::Discard));
        }
        first.push(set);
        Some(self.expr(&block(first, span), &Exp::Discard))
    }

    /// A list or object that everyone shares cannot be handed out: the other side would only get a copy.
    pub fn lent(&mut self, e: &ast::Expr) {
        let Some(g) = self.moving(e) else { return };
        let h = self.global_of(g, e.span);
        let Ty::Handle(_, t) = self.shallow(&h.ty) else { return };
        let t = self.zonk(&t);
        let inner = if let Ty::Nullable(t) = &t { (**t).clone() } else { t.clone() };
        if !self.p.copyable(&inner) && !matches!(inner, Ty::Str | Ty::Error | Ty::Handle(..)) {
            let n = if g < AUTO { self.globals[g].name.s.clone() } else { self.p.locals[g - AUTO].name.clone() };
            let d = Diag::error("borrowed", e.span, if g < AUTO { format!("the whole program shares `{n}`, so it cannot be given away") } else { format!("`{n}` belongs to this object, so it cannot be given away") })
                .help(match &inner {
                    Ty::Adt(..) => format!("take a copy: `{n}.clone()`, or use it where it is, as in `{n}.name`"),
                    _ => format!("take a copy: `{n}.clone()`, or use it where it is: `{n}.size`, `{n}.add(...)`"),
                });
            self.err(d);
        }
    }
}
