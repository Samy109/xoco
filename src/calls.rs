//! Calls, fields, indexing and the inlined collection operations.
use crate::ast::{self, EK, Mode, Pat};
use crate::check::{Bound, Cx, Decl, Exp, Fc, Sym, an, base, bx, hx, some};
use crate::diag::{Diag, Span, suggest};
use crate::hir::*;
use crate::{lexer, parser};

/// Prelude functions that are written without parentheses.
pub const PROPS: &[&str] = &["size", "keys", "values", "code", "indices", "lastIndex"];

fn amode(mode: Mode, declared: &Ty) -> AMode {
    let generic = matches!(declared, Ty::Param(_));
    match mode {
        Mode::Own => AMode::Own,
        Mode::Mut if generic => AMode::FullMut,
        Mode::Mut => AMode::Mut,
        Mode::Read if generic => AMode::FullRef,
        Mode::Read if declared.scalar() => AMode::Own,
        Mode::Read => AMode::Ref,
    }
}

fn adt_static(a: &AdtDef, name: &str) -> bool {
    a.statics.iter().any(|s| s.0 == name)
}

/// `(pet as Dog).name` and `(pet as? Dog)?.name`
fn cast_at(obj: &ast::Expr, safe: bool) -> Option<(&ast::Expr, &ast::Type)> {
    match &obj.kind {
        EK::As(x, t, maybe) if *maybe == safe => Some((x, t)),
        _ => None,
    }
}

impl Cx {
    pub fn unknown_error(&mut self, span: Span, d: Diag) -> HExpr {
        self.err(d);
        self.bad(span)
    }

    /// A class or enum named by `e`, as in `Shape.Circle` or `shapes.Shape`.
    pub fn type_ref(&mut self, e: &ast::Expr) -> Option<AdtId> {
        let d = match &e.kind {
            EK::Name(n) if self.lookup(n).is_none() => match self.decl(n, e.span) {
                Some(Decl::Alias(i)) => match self.alias(i) {
                    Ty::Adt(a, _) => Some(Decl::Adt(a)),
                    _ => None,
                },
                d => d,
            },
            EK::Field { obj, name, safe: false } => match self.module(obj) {
                Some(f) => {
                    let d = self.exported(f, &name.s);
                    self.refer(obj.span, Sym::Module(f));
                    if let Some(Decl::Adt(a)) = d {
                        self.refer(name.span, Sym::Adt(a));
                    }
                    d
                }
                None => Self::joined(e).filter(|n| !self.root_known(n)).and_then(|n| self.inside(&n, e.span)),
            },
            _ => None,
        };
        match d {
            Some(Decl::Adt(a)) => Some(a),
            // `Shape.unit()` of an interface.
            Some(Decl::Iface(i)) => {
                let (n, file) = (self.p.ifaces[i].name.clone(), self.p.ifaces[i].span.file);
                self.p.adts.iter().position(|a| a.span.file == file && a.name == format!("$static_{n}"))
            }
            _ => None,
        }
    }

    /// Is the first part of `a.b.c` a variable?
    fn root_known(&self, n: &str) -> bool {
        self.lookup(n.split('.').next().unwrap()).is_some()
    }
    /// A class inside a class, by its whole name.
    fn inside(&mut self, n: &str, at: Span) -> Option<Decl> {
        self.dotted(n, at).filter(|d| match d {
            Decl::Adt(a) => n.ends_with(&self.p.adts[*a].name),
            _ => false,
        })
    }

    pub fn call(&mut self, callee: &ast::Expr, targs: &[ast::Type], args: &[ast::Arg], exp: &Exp, span: Span) -> HExpr {
        if let EK::Field { name, safe: false, .. } = &callee.kind {
            if ["comparing", "reversed", "thenCompar", "naturalOrder", "reverseOrder"].iter().any(|n| name.s.starts_with(n)) {
                let whole = ast::Expr { kind: EK::Call { callee: Box::new(callee.clone()), targs: vec![], args: args.to_vec() }, span };
                if let Some(l) = self.java_order(&whole) {
                    return self.expr(&l, exp);
                }
            }
        }
        if let EK::Field { obj, name, safe: false } = &callee.kind {
            if let Some(h) = self.java_inside(obj, name, args, exp, span) {
                return h;
            }
        }
        match &callee.kind {
            EK::Name(_) if self.writes_lambda(callee) => self.call_lambda(callee, args, span),
            // Inside `constructor(...) : this(...)`
            EK::Name(n) if n == "$new" => {
                let Owner::Adt(a) = self.fc.owner else { unreachable!() };
                self.construct(a, 0, targs, args, exp, span, false)
            }
            // Inside a constructor that can fail: the plain object first
            EK::Name(n) if n == "$main" => {
                let Owner::Adt(a) = self.fc.owner else { unreachable!() };
                self.construct(a, 0, targs, args, exp, span, true)
            }
            // The one that comes with Xoco, whatever the program calls its own functions
            EK::Name(n) if n == "$std_printf" => {
                let text = self.java_format(args, span);
                self.call_print(text, callee.span, exp, span)
            }
            EK::Name(n) if n.starts_with("$std_") => {
                if n == "$std_println" && args.is_empty() {
                    let nothing = ast::Expr { kind: EK::Str(String::new()), span };
                    return self.call(callee, &[], &[crate::java::arg(nothing, Mode::Read)], exp, span);
                }
                if n.starts_with("$std_print") && args.len() > 1 {
                    let plain = ast::Expr { kind: EK::Name(n[5..].into()), span: callee.span };
                    return self.call(&plain, targs, args, exp, span);
                }
                self.name_at = Some(callee.span);
                let Some(Decl::Fn(f)) = self.decls.get(&(0, n[5..].to_string())).copied() else { unreachable!("{n}") };
                let args = &self.same_numbers(&n[5..], args);
                self.call_fn(f, None, targs, args, span)
            }
            EK::Name(n) => {
                if self.hole(n) {
                    self.offer_names(None);
                    return self.bad(span);
                }
                if self.lookup(n).is_some() {
                    let f = self.expr(callee, &Exp::Any);
                    return self.call_value(f, args, span);
                }
                self.name_at = Some(callee.span);
                if let Some(f) = self.inner_fn(n) {
                    return self.call_fn(f, None, targs, args, span);
                }
                if n == "getClass" && args.is_empty() && self.fc.this.is_some() && self.decl(n, span).is_none() {
                    let this = ast::Expr { kind: EK::This, span: callee.span };
                    let f = EK::Field { obj: Box::new(this), name: ast::Name { s: n.clone(), span: callee.span }, safe: false };
                    return self.call(&ast::Expr { kind: f, span: callee.span }, targs, args, exp, span);
                }
                if let Some(this) = self.fc.this {
                    let ms = match self.fc.owner {
                        Owner::Adt(a) => self.p.adts[a].methods.clone(),
                        Owner::Iface(i) => self.p.iface_methods(i),
                        Owner::Ext => match self.p.locals[this].ty {
                            Ty::Adt(a, _) => self.p.adts[a].methods.clone(),
                            Ty::Iface(i, _) => self.p.iface_methods(i),
                            _ => vec![],
                        },
                        _ => vec![],
                    };
                    if let Some(m) = ms.into_iter().find(|m| self.p.fns[*m].name == *n) {
                        let recv = if self.p.fns[m].is_static { None } else { Some(self.var(this, callee.span)) };
                        return self.call_fn(m, recv, targs, args, span);
                    }
                }
                if let Owner::Adt(a) = self.fc.owner {
                    if let Some(m) = self.static_fn(a, n) {
                        return self.call_fn(m, None, targs, args, span);
                    }
                }
                // What an interface does for its classes
                if let (Some(this), Owner::Adt(a)) = (self.fc.this, self.fc.owner) {
                    let all: Vec<IfaceId> = self.p.adts[a].ifaces.iter().map(|x| x.0).collect();
                    if all.iter().any(|i| self.p.iface_methods(*i).iter().any(|m| self.p.fns[*m].name == *n)) {
                        let recv = self.var(this, callee.span);
                        return self.method(recv, &ast::Name { s: n.clone(), span: callee.span }, targs, args, exp, span);
                    }
                }
                let has = |cx: &mut Self, t: &Ty| matches!(t, Ty::Adt(a, _) if cx.p.adts[*a].methods.iter().any(|m| base(&cx.p.fns[*m].name) == *n && !cx.p.fns[*m].getter));
                if let Some(h) = self.around(callee.span, has) {
                    let Ty::Adt(a, _) = self.shallow(&h.ty) else { unreachable!() };
                    if let Some(m) = self.p.adts[a].methods.iter().copied().find(|m| base(&self.p.fns[*m].name) == *n && self.p.fns[*m].is_static) {
                        return self.call_fn(m, None, targs, args, span);
                    }
                    return self.method(h, &ast::Name { s: n.clone(), span: callee.span }, targs, args, exp, span);
                }
                if let Some(a) = self.own_case(n) {
                    return self.type_member(a, &ast::Name { s: n.clone(), span: callee.span }, Some((targs, args)), exp, span);
                }
                if let Some(h) = self.special(n, targs, args, exp, span) {
                    return h;
                }
                // Inside `function String.shout()`, `uppercase()` means `this.uppercase()`.
                if let (Some(this), None) = (self.fc.this, self.decl(n, callee.span)) {
                    let ty = self.p.locals[this].ty.clone();
                    if self.ext(n, &ty, span).is_some() || template(n, &ty).is_some() {
                        let recv = self.var(this, callee.span);
                        return self.method(recv, &ast::Name { s: n.clone(), span: callee.span }, targs, args, exp, span);
                    }
                }
                match self.decl(n, callee.span) {
                    Some(Decl::Fn(id)) => {
                        let same;
                        let args = if self.p.fns[id].runtime.is_some() && matches!(n.as_str(), "min" | "max") { same = self.same_numbers(n, args); &same[..] } else { args };
                        if n == "println" && args.is_empty() {
                            let e = ast::Expr { kind: EK::Str(String::new()), span };
                            let a = ast::Arg { name: None, mode: Mode::Read, expr: e, span };
                            return self.call_fn(id, None, targs, &[a], span);
                        }
                        // `println("a", b)` puts spaces between, as in Python.
                        if self.p.fns[id].runtime.is_some() && matches!(n.as_str(), "println" | "print") && args.len() > 1 && args.iter().all(|a| a.name.is_none()) {
                            let mut parts = vec![];
                            for a in args {
                                if !parts.is_empty() {
                                    parts.push(ast::TemplatePart::Lit(" ".into()));
                                }
                                parts.push(ast::TemplatePart::Code(a.expr.clone()));
                            }
                            let a = ast::Arg { name: None, mode: Mode::Read, expr: ast::Expr { kind: EK::Template(parts), span }, span };
                            return self.call_fn(id, None, targs, &[a], span);
                        }
                        self.call_fn(id, None, targs, args, span)
                    }
                    Some(Decl::Alias(i)) => match self.alias(i) {
                        Ty::Adt(a, _) if !self.p.adts[a].is_enum => self.construct(a, 0, targs, args, exp, span, false),
                        _ => {
                            let d = Diag::error("not-callable", span, format!("`{n}` is another name for a type that is not a class"));
                            self.unknown_error(span, d)
                        }
                    },
                    Some(Decl::Adt(a)) if self.p.adts[a].is_enum => {
                        let v = self.p.adts[a].variants.first().map_or("...".into(), |v| v.name.clone());
                        let d = Diag::error("not-callable", span, format!("`{n}` is an enum; pick one of its variants")).help(format!("for example `{n}.{v}`"));
                        self.unknown_error(span, d)
                    }
                    Some(Decl::Adt(a)) => self.construct(a, 0, targs, args, exp, span, false),
                    Some(Decl::Iface(_)) => {
                        let d = Diag::error("not-callable", span, format!("`{n}` is an interface; create one of the classes that implement it"));
                        self.unknown_error(span, d)
                    }
                    _ => {
                        if n == "printf" && !args.is_empty() {
                            let text = self.java_format(args, span);
                            return self.call_print(text, callee.span, exp, span);
                        }
                        // `new ArrayList<>()`
                        // `Queue<Integer> line = new LinkedList<>()`
                        let line = n == "LinkedList" && matches!(exp, Exp::Is(t) if matches!(self.shallow(t), Ty::Adt(a, _) if self.p.adts[a].name == "Queue"));
                        let own = if line { Some("Queue") } else { crate::java::type_name(n) };
                        if let Some(Decl::Adt(a)) = own.and_then(|o| self.decl(o, callee.span)) {
                            return self.construct(a, 0, targs, args, exp, span, false);
                        }
                        if let Some(own) = own.filter(|own| args.is_empty() || args.len() == 1 && ["List", "Set", "Map", "String"].contains(own)) {
                            if own == "String" && args.is_empty() {
                                return self.expr(&ast::Expr { kind: EK::Str(String::new()), span }, exp);
                            }
                            if let Some(h) = self.special(own, targs, args, exp, span) {
                                return h;
                            }
                        }
                        let f = self.expr(callee, &Exp::Any);
                        self.call_value(f, args, span)
                    }
                }
            }
            EK::Field { obj, name, safe } => {
                if let Some(file) = self.module(obj) {
                    self.refer(obj.span, Sym::Module(file));
                    self.name_at = Some(name.span);
                    if self.hole(&name.s) {
                        self.offer_module(file);
                        return self.bad(span);
                    }
                    return match self.exported(file, &name.s) {
                        Some(Decl::Fn(id)) => self.call_fn(id, None, targs, args, span),
                        Some(Decl::Adt(a)) if !self.p.adts[a].is_enum => self.construct(a, 0, targs, args, exp, span, false),
                        _ => {
                            let d = Diag::error("unknown-name", name.span, format!("that file has no public function or class called `{}`", name.s));
                            self.unknown_error(span, d)
                        }
                    };
                }
                if let Some(a) = self.type_ref(callee).filter(|a| !self.p.adts[*a].is_enum) {
                    return self.construct(a, 0, targs, args, exp, span, false);
                }
                if let Some(a) = self.type_ref(obj) {
                    return self.type_member(a, name, Some((targs, args)), exp, span);
                }
                if matches!(&obj.kind, EK::Name(n) if n == "super") && self.lookup("super").is_none() {
                    return self.super_call(name, targs, args, span);
                }
                if let EK::Name(n) = &obj.kind {
                    if let Some(n) = n.strip_prefix("super<").and_then(|n| n.strip_suffix('>')) {
                        return self.super_iface(n, obj.span, name, targs, args, span);
                    }
                }
                // `(pet as Dog).bark()` only looks at `pet`.
                if let Some((x, t)) = cast_at(obj, *safe) {
                    let mode = match self.ty(t) {
                        Ty::Adt(a, _) if self.p.adts[a].methods.iter().any(|m| self.p.fns[*m].name == name.s && self.p.fns[*m].self_mode == Mode::Mut) => Mode::Mut,
                        _ => Mode::Read,
                    };
                    return self.cast(x, t, *safe, obj.span, mode, |e, safe| ast::Expr { kind: EK::Call { callee: Box::new(ast::Expr { kind: EK::Field { obj: Box::new(e), name: name.clone(), safe }, span: callee.span }), targs: targs.to_vec(), args: args.to_vec() }, span });
                }
                if !*safe {
                    if let Some(h) = self.java_static(obj, name, args, exp, span) {
                        return h;
                    }
                    if name.s == "append" {
                        if let Some(h) = self.java_chain(callee, args, span) {
                            return h;
                        }
                    }
                }
                let recv = self.expr(obj, &Exp::Any);
                if *safe {
                    return self.safe(recv, span, |cx, r| cx.method(r, name, targs, args, &Exp::Any, span));
                }
                self.method(recv, name, targs, args, exp, span)
            }
            // The arguments say what a lambda gets.
            _ if self.writes_lambda(callee) => {
                self.call_lambda(callee, args, span)
            }
            _ => {
                let f = self.expr(callee, &Exp::Any);
                self.call_value(f, args, span)
            }
        }
    }

    /// `super.name(...)`: the parent's version, even when it is overridden.
    fn super_call(&mut self, name: &ast::Name, targs: &[ast::Type], args: &[ast::Arg], span: Span) -> HExpr {
        let parent = match (self.fc.owner, self.fc.this) {
            (Owner::Adt(a), Some(this)) => self.p.adts[a].parent.map(|p| (p, this)),
            _ => None,
        };
        let Some((p, this)) = parent else {
            // What an interface does by itself
            let own = format!("$up${}", name.s);
            if let (Owner::Adt(a), Some(this)) = (self.fc.owner, self.fc.this) {
                if let Some(m) = self.p.adts[a].methods.iter().copied().find(|m| self.p.fns[*m].name == own) {
                    let this = self.var(this, span);
                    self.name_at = Some(name.span);
                    return self.call_fn(m, Some(this), targs, args, span);
                }
            }
            let d = Diag::error("super", span, "`super` only works inside a class that has a parent class").help("write `class Dog : Animal()` to give it one");
            return self.unknown_error(span, d);
        };
        let found = self.p.adts[p].methods.iter().copied().find(|m| self.p.fns[*m].name == name.s);
        if self.hole(&name.s) {
            let t = Ty::Adt(p, self.p.own_args(p));
            self.offer_members(&t, false, None);
            return self.bad(span);
        }
        self.name_at = Some(name.span);
        let Some(m) = found else {
            let d = Diag::error("unknown-method", name.span, format!("`{}` has no function called `{}`", self.p.adts[p].name, name.s));
            return self.unknown_error(span, d);
        };
        if self.p.fns[m].ast.as_ref().unwrap().is_abstract {
            let d = Diag::error("abstract", span, format!("`{}` in `{}` is abstract, so there is nothing to call", name.s, self.p.adts[p].name));
            return self.unknown_error(span, d);
        }
        let mut this = self.var(this, span);
        self.name_at = Some(name.span);
        if let Ty::Adt(a, targs) = this.ty.clone() {
            this.ty = Ty::Adt(p, self.p.up_args(a, &targs, p));
        }
        let mut h = self.call_fn(m, Some(this), targs, args, span);
        if let HK::Call { direct, .. } = &mut h.kind {
            *direct = true;
        }
        h
    }

    /// `super<Walker>.move()`: what an interface does by itself, even when the class replaces it.
    fn super_iface(&mut self, n: &str, at: Span, name: &ast::Name, targs: &[ast::Type], args: &[ast::Arg], span: Span) -> HExpr {
        let i = match self.decl(n, at) {
            Some(Decl::Iface(i)) => i,
            _ => {
                let d = Diag::error("super", at, format!("`{n}` is not an interface")).help("the parent class is just called `super`");
                return self.unknown_error(at, d);
            }
        };
        let has = match self.fc.owner {
            Owner::Adt(a) => self.p.adts[a].ifaces.iter().any(|x| x.0 == i),
            _ => false,
        };
        let (Some(this), true) = (self.fc.this, has) else {
            let d = Diag::error("super", at, format!("this class does not have the interface `{n}`"));
            return self.unknown_error(at, d);
        };
        let found = self.p.ifaces[i].methods.iter().copied().find(|m| self.p.fns[*m].name == name.s);
        let Some(m) = found.filter(|m| !matches!(self.p.fns[*m].ast.as_ref().unwrap().body, ast::FnBody::None)) else {
            let d = Diag::error("unknown-method", name.span, format!("`{n}` does not say how `{}` works, so there is nothing to call", name.s));
            return self.unknown_error(span, d);
        };
        let this = self.var(this, span);
        self.name_at = Some(name.span);
        let mut h = self.call_fn(m, Some(this), targs, args, span);
        if let HK::Call { direct, .. } = &mut h.kind {
            *direct = true;
        }
        h
    }

    /// `x as Type`: `then` says what happens with the result.
    pub fn cast(&mut self, x: &ast::Expr, t: &ast::Type, maybe: bool, span: Span, mode: Mode, then: impl FnOnce(ast::Expr, bool) -> ast::Expr) -> HExpr {
        let want = self.ty(t);
        let literal = matches!(x.kind, EK::List(_) | EK::Map(_) | EK::Null | EK::Lambda(_));
        let mut h = self.expr(x, &if literal { Exp::Is(want.clone()) } else { Exp::Any });
        let have = self.shallow(&h.ty);
        if matches!(have, Ty::Error) || matches!(want, Ty::Error) {
            return self.bad(span);
        }
        let convert = match (&have, &want) {
            (Ty::Int, Ty::Float) => Some("toFloat"),
            (Ty::Float, Ty::Int) => Some("toInt"),
            (Ty::Char, Ty::Int) => Some("code"),
            (Ty::Int, Ty::Char) => Some("toChar"),
            _ => None,
        };
        let low = |cx: &mut Self, h: HExpr| {
            cx.lowered.push(Some(h));
            ast::Expr { kind: EK::Lowered(cx.lowered.len() - 1), span }
        };
        let inner = match &have {
            Ty::Nullable(t) => self.shallow(t),
            t => t.clone(),
        };
        let down = match (&inner, &want) {
            (Ty::Adt(a, _), Ty::Adt(b, _)) => a != b && self.p.descends(*b, *a),
            (Ty::Iface(..), Ty::Adt(..)) => true,
            (Ty::Iface(i, _), Ty::Iface(j, _)) => i != j && !self.p.iface_all(*i, &[]).iter().any(|x| x.0 == *j),
            (Ty::Adt(..), Ty::Iface(i, _)) => self.implements(&inner, *i).is_none(),
            _ => false,
        };
        if !down {
            if let Some(f) = convert {
                h = self.runtime_call(f, vec![h], want.clone(), span);
            }
            let h = self.coerce(h, &want);
            let ty = h.ty.clone();
            let sure = !matches!(ty, Ty::Nullable(_) | Ty::Error);
            // Only looking at something that is certainly there: it stays where it is.
            if sure && mode != Mode::Own {
                let e = low(self, h);
                return self.expr(&then(e, false), &Exp::Any);
            }
            let h = if maybe && sure { hx(HK::Wrap(bx(h)), Ty::Nullable(Box::new(ty)), span) } else { h };
            let e = low(self, h);
            return self.expr(&then(e, maybe), &Exp::Any);
        }
        if let (Ty::Nullable(_), false) = (&have, maybe) {
            h = hx(HK::NotNull(bx(h)), inner.clone(), span);
        }
        let mode = if h.is_place() { mode } else { Mode::Own };
        let ex = |kind| ast::Expr { kind, span };
        let name = ast::Name { s: "$cast".into(), span };
        let hit = then(ex(EK::Name(name.s.clone())), false);
        let other = if maybe {
            ex(EK::Null)
        } else {
            let text = ex(EK::Str(format!("this {} is not {}", self.show(&inner), an(&self.show(&want)).replace('`', ""))));
            ex(EK::Call { callee: Box::new(ex(EK::Name("panic".into()))), targs: vec![], args: vec![ast::Arg { name: None, mode: Mode::Read, span, expr: text }] })
        };
        let arm = |kind, body| ast::Arm { pats: vec![ast::Pattern { kind, span }], guard: None, body, span };
        let subject = Some(Box::new(low(self, h)));
        let arms = vec![arm(ast::PK::Typed(t.clone(), name), hit), arm(ast::PK::Wild, other)];
        self.expr(&ex(EK::When { mode, subject, arms }), &Exp::Any)
    }

    /// `Dog::name`, `dog::bark` and `Dog::new`: a lambda that does just that.
    pub fn refer_fn(&mut self, of: &ast::Expr, name: &ast::Name, want: Option<Ty>, span: Span) -> HExpr {
        let given = match want {
            Some(Ty::Fn(ps, _)) => Some(ps),
            _ => None,
        };
        let ex = |kind| ast::Expr { kind, span };
        if let Some((n, ty)) = self.java_refer(of, &name.s, given.as_ref().map(|g| g.len())) {
            let params = (0..n).map(|_| ty.clone().unwrap_or_else(|| self.fresh())).collect();
            let print = matches!(name.s.as_str(), "println" | "print");
            let f = ex(if print { EK::Name(name.s.clone()) } else { EK::Field { obj: Box::new(of.clone()), name: name.clone(), safe: false } });
            let args = (0..n).map(|i| crate::java::arg(ex(EK::Name(format!("$r{i}"))), Mode::Read)).collect();
            return self.refer_lambda(params, given, ex(EK::Call { callee: Box::new(f), targs: vec![], args }), span);
        }
        let of_type = Self::joined(of).filter(|n| {
            let last = n.rsplit('.').next().unwrap();
            self.lookup(n).is_none() && (last.starts_with(|c: char| c.is_uppercase()) || crate::parser::SIMPLE.iter().any(|s| s.0 == last))
        });
        let mut params: Vec<Ty> = vec![];
        let mut whole = None;
        let mut on = of.clone();
        let ty = match &of_type {
            Some(n) => {
                let n = crate::parser::SIMPLE.iter().find(|s| s.0 == n).map_or(n.as_str(), |s| s.1);
                match (n, &given) {
                    ("List" | "Set" | "Map", Some(ps)) if !ps.is_empty() => ps[0].clone(),
                    ("List", _) => Ty::List(Box::new(self.fresh())),
                    ("Set" | "Map", _) => {
                        let d = Diag::error("unknown-type", of.span, format!("what is in this {n}?")).help(format!("write a lambda: `{{ it.{} }}`", name.s));
                        return self.unknown_error(span, d);
                    }
                    _ => match self.decl(n, of.span) {
                        Some(Decl::Adt(a)) => {
                            let args = (0..self.p.adts[a].tparams.len()).map(|_| self.fresh()).collect();
                            Ty::Adt(a, args)
                        }
                        _ => self.ty(&ast::Type { kind: ast::TypeKind::Named(n.into(), vec![]), span: of.span }),
                    },
                }
            }
            None => {
                let h = self.expr(of, &Exp::Any);
                self.shallow(&h.ty)
            }
        };
        if matches!(ty, Ty::Error) {
            return self.bad(span);
        }
        let arg = |i: usize| ex(EK::Name(format!("$r{i}")));
        let mut parens = true;
        if let (Ty::Adt(a, _), true) = (&ty, of_type.is_some()) {
            let adt = &self.p.adts[*a];
            if name.s == "new" && !adt.is_enum {
                params = adt.params.iter().map(|p| p.ty.clone()).collect();
                whole = Some(of.clone());
            } else if let Some(v) = adt.variants.iter().find(|v| adt.is_enum && v.name == name.s) {
                params = v.fields.iter().map(|f| f.ty.clone()).collect();
                whole = Some(ex(EK::Field { obj: Box::new(of.clone()), name: name.clone(), safe: false }));
            } else if let Some(m) = self.static_fn(*a, &name.s) {
                params = self.p.fns[m].params.iter().map(|p| p.ty.clone()).collect();
                whole = Some(ex(EK::Field { obj: Box::new(of.clone()), name: name.clone(), safe: false }));
            }
        }
        if whole.is_none() {
            let own = match &ty {
                Ty::Adt(a, _) => self.p.adts[*a].methods.clone(),
                Ty::Iface(i, _) => self.p.iface_methods(*i),
                _ => vec![],
            };
            let f = own.into_iter().find(|m| base(&self.p.fns[*m].name) == name.s).or_else(|| self.ext(&name.s, &ty, span));
            let field = matches!(&ty, Ty::Adt(a, _) if !self.p.adts[*a].is_enum && self.p.adts[*a].variants[0].fields.iter().any(|f| f.name == name.s));
            let Some(f) = f.filter(|_| !field) else {
                let java = if of_type.is_some() && !field { self.java_refer_member(&ty, &name.s, given.as_ref().map(|g| g.len())) } else { None };
                if let Some(n) = java {
                    params.push(ty);
                    params.extend((0..n).map(|_| self.fresh()));
                    let args = (1..=n).map(|i| crate::java::arg(arg(i), Mode::Read)).collect();
                    let f = ex(EK::Field { obj: Box::new(arg(0)), name: name.clone(), safe: false });
                    return self.refer_lambda(params, given, ex(EK::Call { callee: Box::new(f), targs: vec![], args }), span);
                }
                if !field {
                    let d = Diag::error("unknown-method", name.span, format!("`{}` has no function called `{}`", self.show(&ty), name.s));
                    return self.unknown_error(span, d);
                }
                params = if of_type.is_some() { vec![ty] } else { vec![] };
                if of_type.is_some() {
                    on = arg(0);
                }
                let body = ex(EK::Field { obj: Box::new(on), name: name.clone(), safe: false });
                return self.refer_lambda(params, given, body, span);
            };
            let f = &self.p.fns[f];
            parens = !(f.getter || (f.runtime.is_some() && PROPS.contains(&name.s.as_str())));
            let own: Vec<Ty> = f.params.iter().filter(|p| p.default.is_none()).map(|p| p.ty.clone()).collect();
            if of_type.is_some() {
                params.push(ty.clone());
                on = arg(0);
            }
            params.extend(own);
            whole = Some(ex(EK::Field { obj: Box::new(on), name: name.clone(), safe: false }));
        }
        let skip = (of_type.is_some() && matches!(&whole, Some(ast::Expr { kind: EK::Field { obj, .. }, .. }) if matches!(&obj.kind, EK::Name(n) if n == "$r0"))) as usize;
        let whole = whole.unwrap();
        let args = (skip..params.len()).map(|i| ast::Arg { name: None, mode: Mode::Read, span, expr: arg(i) }).collect();
        let body = if parens { ex(EK::Call { callee: Box::new(whole), targs: vec![], args }) } else { whole };
        self.refer_lambda(params, given, body, span)
    }

    fn refer_lambda(&mut self, params: Vec<Ty>, given: Option<Vec<Ty>>, body: ast::Expr, span: Span) -> HExpr {
        let names = (0..params.len()).map(|i| ast::LambdaParam { pat: Pat::Name(ast::Name { s: format!("$r{i}"), span }), ty: None }).collect();
        let l = ast::Lambda { whole: false, open: false, params: Some(names), body: ast::Block { span, stmts: vec![ast::Stmt { span, kind: ast::SK::Expr(body) }] } };
        // What is asked for knows more than a function with type parameters.
        let params = match given {
            Some(g) if g.len() == params.len() => g.into_iter().zip(params).map(|(g, p)| if matches!(self.shallow(&g), Ty::Var(_)) { p } else { g }).collect(),
            _ => params,
        };
        let ret = self.fresh();
        self.lambda(&l, Some(Ty::Fn(params, Box::new(ret))), span)
    }

    /// `val area: Float get() = ...` of a class or interface.
    pub fn getter(&self, ty: &Ty, name: &str) -> Option<FnId> {
        let ms = match ty {
            Ty::Adt(a, _) => self.p.adts[*a].methods.clone(),
            Ty::Iface(i, _) => self.p.iface_methods(*i),
            Ty::Param(p) => self.p.tparams[*p].ifaces.iter().flat_map(|x| self.p.iface_methods(x.0)).collect(),
            _ => vec![],
        };
        ms.into_iter().find(|m| self.p.fns[*m].name == name && self.p.fns[*m].getter)
    }

    /// A static function of a class, or of one of its parents.
    fn static_fn(&self, a: AdtId, name: &str) -> Option<FnId> {
        let m = self.p.adts[a].methods.iter().copied().find(|m| self.p.fns[*m].name == name);
        match m {
            Some(m) => Some(m).filter(|m| self.p.fns[*m].is_static),
            None => self.static_fn(self.p.adts[a].parent?, name),
        }
    }

    /// `Type.name` or `Type.name(...)`: a variant or a static function.
    pub fn type_member(&mut self, a: AdtId, name: &ast::Name, call: Option<(&[ast::Type], &[ast::Arg])>, exp: &Exp, span: Span) -> HExpr {
        if self.hole(&name.s) {
            self.offer_statics(a);
            return self.bad(span);
        }
        self.name_at = Some(name.span);
        let case = self.p.adts[a].variants.iter().position(|v| v.name == name.s);
        if let (true, Some(v)) = (self.p.adts[a].is_enum, case) {
            self.refer(name.span, Sym::Variant(a, v));
        }
        let adt = &self.p.adts[a];
        if adt.is_enum {
            if let Some(v) = adt.variants.iter().position(|v| v.name == name.s) {
                let n = adt.variants[v].fields.len();
                if call.is_none() && n > 0 {
                    let fields = adt.variants[v].fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
                    let d = Diag::error("argument-count", span, format!("`{}` holds {}", name.s, some(n, "value")))
                        .help(format!("write `{}.{}({fields})`", adt.name, name.s));
                    return self.unknown_error(span, d);
                }
                let (t, args) = call.unwrap_or((&[], &[]));
                return self.construct(a, v, t, args, exp, span, false);
            }
        }
        let written = self.name_at.take();
        let it = self.the_object(a, span);
        self.name_at = written;
        if let Some(it) = it {
            let (is_static, ty) = (self.static_fn(a, &name.s).is_some() || adt_static(&self.p.adts[a], &name.s), it.ty.clone());
            if !is_static {
                return match call {
                    Some((t, args)) => self.method(it, name, t, args, exp, span),
                    None if matches!(ty, Ty::Error) => it,
                    None => self.field(it, name, span),
                };
            }
        }
        let plain = self.p.plain_enum(a);
        if call.is_none() || self.static_fn(a, &name.s).is_none() {
            if let Some(h) = self.static_val(a, &name.s, span) {
                return match call {
                    Some((_, args)) => self.call_value(h, args, span),
                    None => h,
                };
            }
        }
        if let (true, "values", Some((_, []))) = (plain, name.s.as_str(), call) {
            let ty = Ty::Adt(a, vec![]);
            let all = (0..self.p.adts[a].variants.len()).map(|v| hx(HK::New { adt: a, variant: v, targs: vec![], args: vec![] }, ty.clone(), span)).collect();
            return hx(HK::List(all), Ty::List(Box::new(ty)), span);
        }
        let adt = &self.p.adts[a];
        let m = self.static_fn(a, &name.s).or_else(|| adt.methods.iter().copied().find(|m| self.p.fns[*m].name == name.s));
        if let (Some(m), Some((t, args))) = (m, call) {
            if self.p.fns[m].is_static {
                return self.call_fn(m, None, t, args, span);
            }
            let d = Diag::error("not-static", span, format!("`{}` needs an object to work on", name.s))
                .help(format!("call it on a value, or declare it `static function {}`", name.s));
            return self.unknown_error(span, d);
        }
        let names: Vec<&str> = adt.variants.iter().filter(|_| adt.is_enum).map(|v| v.name.as_str()).chain(adt.methods.iter().map(|m| self.p.fns[*m].name.as_str())).collect();
        let mut d = Diag::error("unknown-name", name.span, format!("`{}` has nothing called `{}`", adt.name, name.s));
        if let Some(s) = suggest(&name.s, names.into_iter()) {
            d = d.help(format!("did you mean `{s}`?"));
        }
        self.unknown_error(span, d)
    }

    fn call_value(&mut self, f: HExpr, args: &[ast::Arg], span: Span) -> HExpr {
        match self.shallow(&f.ty) {
            Ty::Error => {
                for a in args {
                    self.expr(&a.expr, &Exp::Any);
                }
                self.bad(span)
            }
            Ty::Fn(ps, r) => {
                if ps.len() != args.len() {
                    let d = Diag::error("argument-count", span, format!("this function takes {}, but gets {}", some(ps.len(), "argument"), args.len()));
                    return self.unknown_error(span, d);
                }
                let args = args.iter().zip(&ps).map(|(a, p)| self.check(&a.expr, p)).collect();
                hx(HK::CallVal(bx(f), args), *r, span)
            }
            // `twice(5)` on an object with a function called `invoke`
            t if self.can_do(&t, "invoke") => self.method(f, &ast::Name { s: "invoke".into(), span }, &[], args, &Exp::Any, span),
            t => {
                let d = Diag::error("not-callable", f.span, format!("`{}` is not a function", self.show(&t)));
                self.unknown_error(span, d)
            }
        }
    }

    /// Built-in constructors and `repeat`.
    fn special(&mut self, n: &str, targs: &[ast::Type], args: &[ast::Arg], exp: &Exp, span: Span) -> Option<HExpr> {
        let t = |cx: &mut Self, i: usize| targs.get(i).map(|t| cx.ty(t)).unwrap_or_else(|| cx.fresh());
        match (n, args) {
            ("List", []) => {
                let t = t(self, 0);
                Some(hx(HK::List(vec![]), Ty::List(Box::new(t)), span))
            }
            ("Set", []) => {
                let t = t(self, 0);
                self.require(&t, Bound::Hashable, span);
                Some(hx(HK::SetNew, Ty::Set(Box::new(t)), span))
            }
            ("Map", []) => {
                let (k, v) = (t(self, 0), t(self, 1));
                self.require(&k, Bound::Hashable, span);
                Some(hx(HK::MapLit(vec![]), Ty::Map(Box::new(k), Box::new(v)), span))
            }
            ("Shared", [a]) => {
                let t = t(self, 0);
                if let Exp::Is(w) = exp {
                    if let Ty::Handle(Handle::Shared, w) = self.shallow(w) {
                        self.try_unify(&t, &w);
                    }
                }
                let v = self.check(&a.expr, &t);
                Some(self.runtime_call("$share", vec![v], Ty::Handle(Handle::Shared, Box::new(t)), span))
            }
            ("Channel", [] | [_]) => {
                let t = t(self, 0);
                let unit = match args {
                    [a] => self.check(&a.expr, &Ty::Int),
                    _ => hx(HK::Int(0), Ty::Int, span),
                };
                Some(self.runtime_call("$channel", vec![unit], Ty::Handle(Handle::Channel, Box::new(t)), span))
            }
            ("List" | "Set" | "Map" | "String", [a]) if a.name.is_none() && targs.is_empty() && !matches!(a.expr.kind, EK::Lambda(_)) => {
                let before = self.diags.len();
                self.java_copy(n, a, exp, span).or_else(|| (self.diags.len() > before).then(|| self.bad(span)))
            }
            ("List" | "repeat", [count, f]) => {
                let c = self.check(&count.expr, &Ty::Int);
                let plain = |e: &ast::Expr| matches!(&e.kind, EK::Lambda(l) if l.params.is_none() && matches!(&l.body.stmts[..], [ast::Stmt { kind: ast::SK::Expr(x), .. }] if matches!(x.kind, EK::Int(_) | EK::Float(_) | EK::Bool(_) | EK::Char(_))));
                let src = if n == "List" && plain(&f.expr) {
                    "{ $recv.$filled($body) }"
                } else if n == "List" {
                    "{ var $out = []; for (@x in 0..<$recv) $out.add($body); $out }"
                } else {
                    "{ for (@x in 0..<$recv) { $body } }"
                };
                Some(self.expand(c, src, f, 1, None, &Exp::Any, span))
            }
            _ => None,
        }
    }

    /// The function meant by a call, out of several with the same name.
    pub fn alternatives(&self, id: FnId, recv: Option<&HExpr>) -> Vec<FnId> {
        let f = &self.p.fns[id];
        let name = base(&f.name);
        let of = |ms: &[FnId]| ms.iter().copied().filter(|m| base(&self.p.fns[*m].name) == name).collect::<Vec<_>>();
        match f.owner {
            Owner::None => self.over.get(&id).cloned().unwrap_or_default(),
            Owner::Adt(a) => match recv.map(|r| self.shallow(&r.ty)) {
                Some(Ty::Adt(c, _)) if self.p.descends(c, a) => of(&self.p.adts[c].methods),
                _ => of(&self.p.adts[a].methods),
            },
            Owner::Iface(i) => match recv.map(|r| self.shallow(&r.ty)) {
                Some(Ty::Iface(j, _)) => of(&self.p.iface_methods(j)),
                _ => of(&self.p.ifaces[i].methods),
            },
            Owner::Ext if f.runtime.is_none() => {
                let all = &self.exts[name];
                all.iter().copied().filter(|o| self.p.fns[*o].span.file == f.span.file && self.p.fns[*o].tparams.is_empty() && self.p.fns[*o].recv == f.recv).collect()
            }
            _ => vec![],
        }
    }

    /// Pick the parameter list that fits the arguments best. The arguments are
    /// checked along the way, so they come back changed.
    fn choose(&mut self, lists: &[(Vec<usize>, Vec<ParamDef>)], args: &[ast::Arg]) -> (Vec<usize>, Vec<ast::Arg>) {
        let room = |ps: &[ParamDef]| {
            let many = ps.last().is_some_and(|p| p.many);
            let named = args.iter().filter_map(|a| a.name.as_ref()).all(|n| ps.iter().any(|p| parser::plain(&p.name) == n.s));
            let given = |i: usize, p: &ParamDef| p.default.is_some() || i < args.len() || args.iter().any(|a| a.name.as_ref().is_some_and(|n| n.s == parser::plain(&p.name)));
            named && (many || args.len() <= ps.len()) && ps.iter().enumerate().all(|(i, p)| given(i, p))
        };
        let fit: Vec<usize> = (0..lists.len()).filter(|i| room(&lists[*i].1)).collect();
        if fit.len() < 2 {
            return (fit, args.to_vec());
        }
        let mut args = args.to_vec();
        let mut types = vec![];
        for a in &mut args {
            let open = match &a.expr.kind {
                EK::Lambda(_) | EK::Null => true,
                EK::List(es) => es.is_empty(),
                EK::Map(es) => es.is_empty(),
                _ => false,
            };
            types.push(None);
            if !open {
                let h = self.expr(&a.expr, &Exp::Any);
                *types.last_mut().unwrap() = Some((self.shallow(&h.ty), matches!(h.kind, HK::Int(_))));
                self.lowered.push(Some(h));
                a.expr.kind = EK::Lowered(self.lowered.len() - 1);
            }
        }
        let mut best = (0, vec![]);
        for i in fit {
            let (tps, ps) = &lists[i];
            let fresh: Vec<Ty> = tps.iter().map(|_| self.fresh()).collect();
            let mut total = 1;
            for (n, a) in args.iter().enumerate() {
                let p = match &a.name {
                    Some(name) => ps.iter().find(|p| parser::plain(&p.name) == name.s).unwrap(),
                    None => ps.get(n).unwrap_or(ps.last().unwrap()),
                };
                let mut want = p.ty.subst(tps, &fresh);
                let one = match &want {
                    Ty::List(t) if p.many && a.name.is_none() => Some((**t).clone()),
                    _ => None,
                };
                let s = match (&types[n], &a.expr.kind) {
                    (Some((t, lit)), _) => {
                        let direct = self.score(t, *lit, &want);
                        match one {
                            // One by one counts less than a function that asks for exactly this.
                            Some(one) => {
                                want = one;
                                self.score(t, *lit, &want).max(direct).min(5)
                            }
                            None => direct * 2,
                        }
                    }
                    (None, EK::Lambda(l)) => match (self.shallow(&want), &l.params) {
                        (Ty::Fn(ps, _), Some(l)) => (ps.len() == l.len()) as usize,
                        (Ty::Fn(ps, _), None) => (ps.len() < 2) as usize,
                        (Ty::Var(_), _) => 1,
                        (Ty::Iface(i, _), _) => self.wrappers.contains_key(&i) as usize,
                        _ => 0,
                    },
                    (None, EK::Null) => matches!(self.shallow(&want), Ty::Nullable(_)) as usize,
                    (None, EK::Map(_)) => matches!(self.shallow(&want), Ty::Map(..)) as usize,
                    _ => matches!(self.shallow(&want), Ty::List(_) | Ty::Set(_)) as usize,
                };
                if s == 0 {
                    total = 0;
                    break;
                }
                total += s;
            }
            if total > 0 {
                match total.cmp(&best.0) {
                    std::cmp::Ordering::Greater => best = (total, vec![i]),
                    std::cmp::Ordering::Equal => best.1.push(i),
                    _ => {}
                }
            }
        }
        (best.1, args)
    }

    /// How well does a value of type `t` suit `want`? Zero if not at all.
    fn score(&mut self, t: &Ty, literal: bool, want: &Ty) -> usize {
        let w = self.shallow(want);
        match (t, &w) {
            (_, Ty::Var(_)) => 1,
            (Ty::Error | Ty::Never, _) => 1,
            (Ty::Int, Ty::Float) => 1,
            (Ty::Nullable(a), Ty::Nullable(b)) => self.score(a, false, b),
            (_, Ty::Nullable(b)) => self.score(t, literal, b).min(2),
            (Ty::Adt(a, _), Ty::Adt(b, _)) if a != b && self.p.descends(*a, *b) => 2,
            (Ty::Adt(..) | Ty::Iface(..) | Ty::Param(_), Ty::Iface(i, _)) if !matches!(t, Ty::Iface(j, _) if i == j) && self.implements(t, *i).is_some() => 1,
            _ => 3 * self.probe(t, &w) as usize,
        }
    }

    /// No version of a function, or more than one, fits a call.
    fn unclear(&mut self, what: &str, lists: &[(Vec<usize>, Vec<ParamDef>)], found: usize, span: Span) -> HExpr {
        let shown: Vec<String> = lists.iter().map(|(_, ps)| format!("`{what}({})`", ps.iter().map(|p| self.show(&p.ty)).collect::<Vec<_>>().join(", "))).collect();
        let d = if found == 0 { format!("no version of `{what}` takes these arguments") } else { format!("more than one version of `{what}` takes these arguments") };
        let d = Diag::error("argument-count", span, d).help(format!("there are {}", shown.join(" and ")));
        self.unknown_error(span, d)
    }

    /// `up` when a child class makes its parent part.
    #[allow(clippy::too_many_arguments)]
    pub fn construct(&mut self, a: AdtId, v: usize, targs: &[ast::Type], args: &[ast::Arg], exp: &Exp, span: Span, up: bool) -> HExpr {
        // `new ArrayDeque<>(List.of(1, 2))` starts with these, and `new PriorityQueue<>(50)` with room for 50.
        if let ([one], true) = (args, !up && self.p.adts[a].params.is_empty() && self.from_collections(a)) {
            if !matches!(one.expr.kind, EK::Lambda(_)) && one.name.is_none() {
                let h = self.expr(&one.expr, &Exp::Any);
                let t = self.shallow(&h.ty);
                if t == Ty::Int {
                    return self.construct(a, v, targs, &[], exp, span, up);
                }
                let (put, map) = (if self.p.adts[a].name == "Stack" { "push" } else { "add" }, self.p.adts[a].name == "SortedMap");
                if matches!(t, Ty::Map(..)) && map || matches!(t, Ty::List(_) | Ty::Set(_)) && !map {
                    let made = self.construct(a, v, targs, &[], exp, span, up);
                    self.lowered.push(Some(h));
                    let from = crate::java::arg(ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: one.expr.span }, Mode::Read);
                    let src = if map { "{ var $mq = $recv; for (($mk, $mv) in $a) $mq.set($mk.clone(), $mv.clone()); $mq }".to_string() } else { format!("{{ var $mq = $recv; for ($mi in $a) $mq.{put}($mi.clone()); $mq }}") };
                    return self.spell(&src, Some(made), &[from], exp, span);
                }
                self.lowered.push(Some(h));
                let again = ast::Arg { expr: ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: one.expr.span }, ..one.clone() };
                return self.construct_plain(a, v, targs, &[again], exp, span, up);
            }
        }
        self.construct_plain(a, v, targs, args, exp, span, up)
    }
    fn construct_plain(&mut self, a: AdtId, v: usize, targs: &[ast::Type], args: &[ast::Arg], exp: &Exp, span: Span, up: bool) -> HExpr {
        self.name_at = None;
        if self.p.adts[a].is_abstract && !up {
            let n = self.p.adts[a].name.clone();
            let kids: Vec<String> = self.p.below(a).into_iter().filter(|k| !self.p.adts[*k].is_abstract).map(|k| format!("`{}`", self.p.adts[k].name)).collect();
            let mut d = Diag::error("abstract", span, format!("`{n}` is abstract, so you cannot make one"));
            if !kids.is_empty() {
                d = d.help(format!("make one of its child classes: {}", kids.join(", ")));
            }
            return self.unknown_error(span, d);
        }
        if self.p.adts[a].object && (self.fc.name != "$it" || self.fc.owner != Owner::Adt(a)) {
            let n = self.p.adts[a].name.clone();
            let d = Diag::error("private", span, format!("there is only one `{n}`, and it already exists")).help(format!("write `{n}` without the parentheses"));
            return self.unknown_error(span, d);
        }
        let with;
        let mut args = args;
        if self.p.adts[a].inner && !matches!(args.first(), Some(ast::Arg { expr: ast::Expr { kind: EK::Name(n), .. }, .. }) if n == "$given") {
            let Ty::Adt(o, _) = self.p.adts[a].params[0].ty else { return self.bad(span) };
            let suits = |cx: &mut Self, t: &Ty| matches!(t, Ty::Adt(b, _) if *b == o || cx.p.descends(*b, o));
            let this = self.fc.this.map(|t| self.p.locals[t].ty.clone()).filter(|t| suits(self, t));
            let h = match this {
                Some(_) => Some(self.var(self.fc.this.unwrap(), span)),
                None => self.around(span, suits),
            };
            let Some(h) = h else {
                let (n, o) = (self.p.adts[a].name.clone(), self.p.adts[o].name.clone());
                let d = Diag::error("inner-class", span, format!("`{n}` is an inner class, so it needs {} around it", an(&o))).help(format!("write `value.{n}(...)`, where `value` is {}", an(&o)));
                return self.unknown_error(span, d);
            };
            return self.construct_in(h, a, v, targs, args, exp, span, up);
        }
        if self.p.adts[a].inner {
            // `$given` stands for the object around it.
            with = args.iter().enumerate().map(|(i, x)| if i > 0 { x.clone() } else { ast::Arg { expr: self.copy_of("$given", span), ..x.clone() } }).collect::<Vec<_>>();
            args = &with;
        }
        let native = self.p.adts[a].native;
        // Making one can fail, so there is only the function that handles that.
        let begins = self.p.adts[a].methods.iter().any(|m| self.p.fns[*m].name == "$begin" && self.p.fns[*m].owner == Owner::Adt(a));
        if begins && up && self.fc.owner != Owner::Adt(a) {
            let n = self.p.adts[a].name.clone();
            let d = Diag::error("inheritance", span, format!("making a `{n}` can fail, so it cannot be a parent class")).help(format!("check the values in a `static function` of `{n}` instead of in `init`"));
            return self.unknown_error(span, d);
        }
        let no_main = native || begins;
        let others: Vec<FnId> = if up { vec![] } else { self.p.adts[a].methods.iter().copied().filter(|m| base(&self.p.fns[*m].name) == "$new").collect() };
        let mut chosen = vec![];
        if native && others.is_empty() {
            let adt = &self.p.adts[a];
            let makers: Vec<String> = adt.methods.iter().map(|m| &self.p.fns[*m]).filter(|f| f.is_static && matches!(f.ret, Some(Ty::Adt(b, _)) if a == b)).map(|f| format!("`{}.{}(...)`", adt.name, base(&f.name))).collect();
            let mut d = Diag::error("native", span, format!("a `{}` cannot be made like this", adt.name)).note(adt.span, "declared here");
            if !makers.is_empty() {
                d = d.help(format!("use {}", makers.join(" or ")));
            }
            return self.unknown_error(span, d);
        }
        if let (true, [one]) = (no_main, &others[..]) {
            return self.call_exact(*one, None, targs, args, span);
        }
        if !others.is_empty() {
            let adt = &self.p.adts[a];
            // A native class has no main constructor.
            let mut lists = vec![(adt.tparams.clone(), adt.params.clone())];
            if no_main {
                lists.clear();
            }
            let first = lists.len();
            lists.extend(others.iter().map(|m| (self.p.fns[*m].tparams.clone(), self.p.fns[*m].params.clone())));
            let (hits, same) = self.choose(&lists, args);
            chosen = same;
            match hits[..] {
                [0] if !no_main => args = &chosen,
                [i] => return self.call_exact(others[i - first], None, targs, &chosen, span),
                _ => {
                    let n = self.p.adts[a].name.clone();
                    return self.unclear(&n, &lists, hits.len(), span);
                }
            }
        }
        let near = matches!(self.fc.owner, Owner::Adt(me) if self.p.adts[me].family == self.p.adts[a].family && self.p.adts[me].span.file == self.p.adts[a].span.file);
        if self.p.adts[a].private_ctor && !up && !near {
            let adt = &self.p.adts[a];
            let makers: Vec<String> = adt.methods.iter().map(|m| &self.p.fns[*m]).filter(|f| f.is_static && !f.private && matches!(f.ret, Some(Ty::Adt(b, _)) if a == b)).map(|f| format!("`{}.{}(...)`", adt.name, base(&f.name))).collect();
            let mut d = Diag::error("private", span, format!("the constructor of `{}` is private", adt.name)).note(adt.span, "declared here");
            if !makers.is_empty() {
                d = d.help(format!("use {}", makers.join(" or ")));
            }
            self.err(d);
        }
        let tps = self.p.adts[a].tparams.clone();
        let tys = self.instantiate(&tps, targs, span);
        if let Exp::Is(t) = exp {
            let mut t = self.shallow(t);
            if let Ty::Nullable(x) = t {
                t = self.shallow(&x);
            }
            if matches!(t, Ty::Adt(b, _) if b == a) {
                self.try_unify(&Ty::Adt(a, tys.clone()), &t);
            }
        }
        let var = &self.p.adts[a].variants[v];
        let params: Vec<ParamDef> = if self.p.adts[a].is_enum {
            let param = |f: &FieldDef| ParamDef { name: f.name.clone(), span: f.span, ty: f.ty.clone(), mode: Mode::Own, default: f.default.clone(), many: false };
            var.fields.iter().map(param).collect()
        } else {
            self.p.adts[a].params.clone()
        };
        let name = var.name.clone();
        let ty = Ty::Adt(a, tys.clone());
        self.binding = Some(Sym::Variant(a, v));
        match self.bind_args(&name, &params, &tps, &tys, args, false, span) {
            Some(args) => {
                let args = args.into_iter().map(|a| a.e).collect();
                hx(HK::New { adt: a, variant: v, targs: tys, args }, ty, span)
            }
            None => hx(HK::Unit, Ty::Error, span),
        }
    }

    /// The inner class `n` of `a`, or of one of its parents.
    fn inner_class(&self, a: AdtId, n: &str) -> Option<AdtId> {
        let up: Vec<AdtId> = std::iter::successors(Some(a), |a| self.p.adts[*a].parent).collect();
        self.p.adts.iter().position(|d| d.inner && d.name == n && matches!(d.params.first(), Some(p) if matches!(p.ty, Ty::Adt(o, _) if up.contains(&o))))
    }

    fn copy_of(&self, n: &str, span: Span) -> ast::Expr {
        let ex = |kind| ast::Expr { kind, span };
        let f = EK::Field { obj: Box::new(ex(EK::Name(n.into()))), name: ast::Name { s: "clone".into(), span }, safe: false };
        ex(EK::Call { callee: Box::new(ex(f)), targs: vec![], args: vec![] })
    }

    /// Make an inner object, which keeps a copy of the one around it.
    #[allow(clippy::too_many_arguments)]
    fn construct_in(&mut self, outer: HExpr, a: AdtId, v: usize, targs: &[ast::Type], args: &[ast::Arg], exp: &Exp, span: Span, up: bool) -> HExpr {
        let (ty, at) = (outer.ty.clone(), outer.span);
        self.scoped(|cx| {
            let id = cx.local("$given", ty, at, LocalKind::LambdaParam, Mode::Read, false);
            cx.p.locals[id].used = true;
            let first = ast::Arg { name: None, mode: Mode::Read, span, expr: ast::Expr { kind: EK::Name("$given".into()), span } };
            let args: Vec<ast::Arg> = std::iter::once(first).chain(args.iter().cloned()).collect();
            let h = cx.construct(a, v, targs, &args, exp, span, up);
            let ty = h.ty.clone();
            hx(HK::Bind { id, mode: Mode::Read, unwrap: false, flat: false, recv: bx(outer), body: bx(h) }, ty, span)
        })
    }

    fn instantiate(&mut self, tps: &[usize], targs: &[ast::Type], span: Span) -> Vec<Ty> {
        let tys: Vec<Ty> = tps.iter().map(|_| self.fresh()).collect();
        if targs.len() > tps.len() {
            self.err(Diag::error("type-arguments", span, format!("too many type arguments: at most {}", tps.len())));
        } else {
            // Explicit arguments fill the function's own parameters, which come last.
            for (t, v) in targs.iter().zip(&tys[tps.len() - targs.len()..]) {
                let t = self.ty(t);
                self.unify(&t, v);
            }
        }
        for (i, tp) in tps.iter().enumerate() {
            let d = &self.p.tparams[*tp];
            let (c, h, ifaces) = (d.comparable, d.hashable, d.ifaces.clone());
            if c {
                self.require(&tys[i], Bound::Comparable, span);
            }
            if h {
                self.require(&tys[i], Bound::Hashable, span);
            }
            for (f, args) in ifaces {
                let args = args.iter().map(|t| t.subst(tps, &tys)).collect();
                self.require(&tys[i], Bound::Iface(f, args), span);
            }
        }
        tys
    }

    /// Match arguments to parameters: positional, then named, then defaults.
    #[allow(clippy::too_many_arguments)]
    fn bind_args(&mut self, what: &str, params: &[ParamDef], tps: &[usize], tys: &[Ty], args: &[ast::Arg], strict: bool, span: Span) -> Option<Vec<HArg>> {
        let gathered;
        let mut args = args;
        if let Some(p) = params.last().filter(|p| p.many) {
            gathered = self.gather(p, params.len() - 1, tps, tys, args);
            args = &gathered;
        }
        let binding = self.binding.take();
        if self.marks.is_some() && args.iter().any(|a| matches!(&a.expr.kind, EK::Name(n) if self.hole(n)) && a.name.is_none()) {
            let given: Vec<String> = args.iter().filter_map(|a| a.name.as_ref().map(|n| n.s.clone())).collect();
            self.offer_params(params, &given, tps, tys);
        }
        if let Some(m) = &mut self.marks {
            for (a, p) in args.iter().zip(params) {
                if a.name.is_some() || p.many {
                    break;
                }
                m.args.push((a.expr.span, parser::plain(&p.name).to_string()));
            }
        }
        let mut slots: Vec<Option<&ast::Arg>> = vec![None; params.len()];
        let mut next = 0;
        for a in args {
            let i = match &a.name {
                Some(n) => match params.iter().position(|p| parser::plain(&p.name) == n.s) {
                    Some(i) => {
                        if let Some(sym) = &binding {
                            let sym = match sym {
                                Sym::Fn(f) => Sym::Param(*f, i),
                                Sym::Variant(a, v) => Sym::Field(*a, *v, self.p.adts[*a].variants[*v].fields.iter().position(|f| f.name == n.s).unwrap_or(0)),
                                s => s.clone(),
                            };
                            self.refer(n.span, sym);
                        }
                        i
                    }
                    None => {
                        let mut d = Diag::error("unknown-argument", n.span, format!("`{what}` has no parameter called `{}`", n.s));
                        if let Some(s) = suggest(&n.s, params.iter().map(|p| parser::plain(&p.name))) {
                            d = d.help(format!("did you mean `{s}`?"));
                        }
                        self.err(d);
                        return None;
                    }
                },
                None => {
                    // A trailing lambda fills the last parameter.
                    let last = params.len().wrapping_sub(1);
                    let trailing = std::ptr::eq(a, args.last().unwrap()) && matches!(a.expr.kind, EK::Lambda(_));
                    if trailing && !params.is_empty() && next < last && matches!(params[last].ty, Ty::Fn(..)) { last } else { next }
                }
            };
            if i >= params.len() || slots[i].is_some() {
                let d = if i < params.len() {
                    Diag::error("argument-count", a.span, format!("`{}` is given twice", params[i].name))
                } else {
                    Diag::error("argument-count", a.span, format!("`{what}` takes {}, but gets {}", some(params.len(), "argument"), args.len()))
                };
                self.err(d);
                return None;
            }
            slots[i] = Some(a);
            if a.name.is_none() {
                next = i + 1;
            }
        }
        let missing: Vec<String> = params
            .iter()
            .zip(&slots)
            .filter(|(p, s)| s.is_none() && p.default.is_none())
            .map(|(p, _)| format!("`{}: {}`", p.name, self.show(&p.ty.subst(tps, tys))))
            .collect();
        if !missing.is_empty() {
            self.err(Diag::error("argument-count", span, format!("`{what}` is missing {}", missing.join(" and "))));
            return None;
        }
        let mut out: Vec<Option<HArg>> = vec![None; params.len()];
        // `width: Int, height: Int = width`: then `width` is worked out first.
        let said = |i: usize| {
            let d = params[i].default.as_ref().filter(|_| slots[i].is_none()).map(|d| format!("{d:?}")).unwrap_or_default();
            (0..i).filter(|j| params[*j].mode != Mode::Mut && d.contains(&format!("Name({:?})", parser::plain(&params[*j].name)))).collect::<Vec<_>>()
        };
        let needs: Vec<Vec<usize>> = (0..params.len()).map(said).collect();
        let shared: Vec<usize> = needs.iter().flatten().copied().collect();
        let mut kept: Vec<Option<LocalId>> = vec![None; params.len()];
        // Lambdas last, when the other arguments have fixed the types.
        for lambdas in [false, true] {
            for (i, p) in params.iter().enumerate() {
                let is_lambda = slots[i].is_some_and(|a| matches!(a.expr.kind, EK::Lambda(_)));
                if is_lambda != lambdas {
                    continue;
                }
                let want = p.ty.subst(tps, tys);
                let mode = amode(p.mode, &p.ty);
                let e = match slots[i] {
                    None => {
                        let old = std::mem::replace(&mut self.fc, Fc::new(what));
                        let sp = std::mem::take(&mut self.splices);
                        for j in &needs[i] {
                            if let Some(id) = kept[*j] {
                                self.fc.scopes.last_mut().unwrap().push((parser::plain(&params[*j].name).to_string(), id));
                            }
                        }
                        let mut h = self.check(p.default.as_ref().unwrap(), &want);
                        self.fc = old;
                        self.splices = sp;
                        h.span = span;
                        h
                    }
                    Some(a) => {
                        self.mode_words(what, p, a, strict);
                        if p.mode == Mode::Mut {
                            let full = matches!(self.shallow(&want), Ty::Nullable(_));
                            self.no_narrow = full;
                            let h = self.expr(&a.expr, &Exp::Is(want.clone()));
                            self.no_narrow = false;
                            if let HK::Var { id, .. } = h.kind {
                                if full {
                                    self.fc.narrowed.remove(&id);
                                }
                                self.unknown_fields(id);
                            }
                            // Generic code could put any other value of the type back in.
                            self.exact = !matches!(p.ty, Ty::Adt(..) | Ty::Iface(..));
                            let h = self.coerce(h, &want);
                            self.exact = false;
                            h
                        } else {
                            self.check(&a.expr, &want)
                        }
                    }
                };
                let mut e = e;
                if shared.contains(&i) || !needs[i].is_empty() {
                    let (ty, at) = (self.shallow(&e.ty), e.span);
                    if p.mode == Mode::Read && e.is_place() && !self.p.copyable(&ty) {
                        e = self.runtime_call("clone", vec![e], ty.clone(), at);
                    }
                    let id = self.local("$given", ty, at, LocalKind::Let, Mode::Own, false);
                    self.p.locals[id].used = true;
                    self.pre.push(HStmt::Let(id, e));
                    kept[i] = Some(id);
                    e = self.var(id, at);
                }
                let needs_own = strict && p.mode == Mode::Own && slots[i].is_some_and(|a| a.mode != Mode::Own) && kept[i].is_none();
                out[i] = Some(HArg { mode, e, needs_own });
            }
        }
        out.into_iter().collect()
    }

    /// For `names: String...`: put the rest of the arguments into one list.
    fn gather(&mut self, p: &ParamDef, from: usize, tps: &[usize], tys: &[Ty], args: &[ast::Arg]) -> Vec<ast::Arg> {
        let plain = args.iter().take_while(|a| a.name.is_none()).count();
        if plain <= from {
            return args.to_vec();
        }
        let mut out = args[..from].to_vec();
        out.extend(args[plain..].iter().cloned());
        let rest = &args[from..plain];
        let whole = p.ty.subst(tps, tys);
        let Ty::List(one) = self.shallow(&whole) else { return args.to_vec() };
        let span = rest[0].span.to(rest.last().unwrap().span);
        let name = Some(ast::Name { s: p.name.clone(), span });
        // A list can be handed over as it is.
        if let [a] = rest {
            let nested = matches!(self.shallow(&one), Ty::List(_));
            let direct = match &a.expr.kind {
                EK::List(_) | EK::Comp { .. } => !nested,
                EK::Lambda(_) | EK::Null => false,
                _ => {
                    let h = self.expr(&a.expr, &Exp::Is((*one).clone()));
                    let list = match self.shallow(&h.ty) {
                        Ty::List(t) => self.probe(&t, &one),
                        _ => false,
                    };
                    self.lowered.push(Some(h));
                    let expr = ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: a.expr.span };
                    let a = ast::Arg { expr, ..a.clone() };
                    if !list {
                        out.push(self.one_list(p, &one, &[a], name, span));
                        return out;
                    }
                    out.push(ast::Arg { name, ..a });
                    return out;
                }
            };
            if direct {
                out.push(ast::Arg { name, ..a.clone() });
                return out;
            }
        }
        out.push(self.one_list(p, &one, rest, name, span));
        out
    }
    fn one_list(&mut self, p: &ParamDef, one: &Ty, items: &[ast::Arg], name: Option<ast::Name>, span: Span) -> ast::Arg {
        let mut list = vec![];
        for a in items {
            let mut h = self.check(&a.expr, one);
            if p.mode == Mode::Read && h.is_place() && !self.p.copyable(&self.shallow(&h.ty)) {
                let ty = h.ty.clone();
                h = self.runtime_call("clone", vec![h], ty, a.span);
            }
            list.push(h);
        }
        let h = hx(HK::List(list), Ty::List(Box::new(one.clone())), span);
        self.lowered.push(Some(h));
        ast::Arg { name, mode: p.mode, span, expr: ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span } }
    }

    fn mode_words(&mut self, what: &str, p: &ParamDef, a: &ast::Arg, strict: bool) {
        let word = |m| if m == Mode::Mut { "mutate" } else { "own" };
        let d = match (p.mode, a.mode) {
            (Mode::Mut, Mode::Read | Mode::Own) => {
                Diag::error("needs-mutate", a.span, format!("`{what}` changes `{}`, so the call has to say so", p.name)).help("write `mutate` before the argument")
            }
            (Mode::Read, m @ (Mode::Mut | Mode::Own)) => {
                Diag::error("needless-mode", a.span, format!("`{what}` only reads `{}`", p.name)).help(format!("remove `{}`", word(m)))
            }
            (Mode::Own, Mode::Mut) if strict => {
                Diag::error("needless-mode", a.span, format!("`{what}` takes `{}` for good; it does not change it in place", p.name)).help("write `own` instead of `mutate`")
            }
            _ => return,
        };
        self.err(d);
    }

    /// In `max(0, x)` with a decimal `x`, the 0 is a decimal number too, as in Java.
    fn same_numbers(&mut self, n: &str, args: &[ast::Arg]) -> Vec<ast::Arg> {
        let ([a, b], "min" | "max") = (args, n) else { return args.to_vec() };
        if a.name.is_some() || b.name.is_some() {
            return args.to_vec();
        }
        let mut all: Vec<HExpr> = [a, b].iter().map(|x| self.expr(&x.expr, &Exp::Any)).collect();
        let kinds: Vec<Ty> = all.iter().map(|h| self.shallow(&h.ty)).collect();
        if kinds.contains(&Ty::Float) && kinds.contains(&Ty::Int) {
            all = all.into_iter().map(|h| self.coerce(h, &Ty::Float)).collect();
        }
        all.into_iter().zip(args).map(|(h, x)| {
            let span = h.span;
            self.lowered.push(Some(h));
            ast::Arg { expr: ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span }, ..x.clone() }
        }).collect()
    }
    pub fn call_fn(&mut self, id: FnId, recv: Option<HExpr>, targs: &[ast::Type], args: &[ast::Arg], span: Span) -> HExpr {
        let written = self.name_at.take();
        if let Some(at) = written {
            self.refer(at, Sym::Fn(id));
        }
        let all = self.alternatives(id, recv.as_ref());
        if all.len() < 2 {
            return self.call_exact(id, recv, targs, args, span);
        }
        let lists: Vec<_> = all.iter().map(|f| (self.p.fns[*f].tparams.clone(), self.p.fns[*f].params.clone())).collect();
        let (hits, args) = self.choose(&lists, args);
        if let [i] = hits[..] {
            if let Some(at) = written {
                self.refer(at, Sym::Fn(all[i]));
            }
            return self.call_exact(all[i], recv, targs, &args, span);
        }
        let name = base(&self.p.fns[id].name).to_string();
        self.unclear(&name, &lists, hits.len(), span)
    }

    fn call_exact(&mut self, id: FnId, recv: Option<HExpr>, targs: &[ast::Type], args: &[ast::Arg], span: Span) -> HExpr {
        let ret = self.ensure_ret(id, span);
        let f = &self.p.fns[id];
        if let Some(why) = f.ast.as_ref().and_then(|a| a.old.clone()).filter(|_| f.span.file == 0 || span != f.span) {
            let d = Diag::warning("deprecated", span, format!("`{}` should not be used any more", base(&f.name)));
            self.err(if why.is_empty() { d } else { d.help(why) });
        }
        let f = &self.p.fns[id];
        let hidden = match f.owner {
            Owner::Adt(a) if !self.can_see(a, f.private, f.protected) => Some(self.hidden(&f.name, a, f.private, span)),
            Owner::Adt(_) => None,
            Owner::Iface(_) if f.private && self.fc.owner != f.owner => Some(Diag::error("private", span, format!("`{}` is private", f.name))),
            Owner::Iface(_) => None,
            _ => (f.private && f.span.file != span.file).then(|| Diag::error("private", span, format!("`{}` is private to its file", f.name))),
        };
        if let Some(d) = hidden {
            let d = d.note(f.span, "declared here");
            self.err(d);
        }
        let f = &self.p.fns[id];
        let (mut name, tps, params, strict) = (base(&f.name).to_string(), f.tparams.clone(), f.params.clone(), f.runtime.is_none() && !matches!(f.owner, Owner::Adt(a) if self.from_collections(a)));
        if let ("$new", Owner::Adt(a)) = (name.as_str(), f.owner) {
            name = self.p.adts[a].name.clone();
        }
        let (owner, self_mode, throws) = (f.owner, f.self_mode, f.throws.clone());
        let recv_ty = match owner {
            Owner::Adt(a) => Some(Ty::Adt(a, self.p.adts[a].tparams.iter().map(|t| Ty::Param(*t)).collect())),
            Owner::Ext => f.recv.clone(),
            _ => None,
        };
        let tys = self.instantiate(&tps, targs, span);
        let mut hargs = vec![];
        if let Some(mut r) = recv {
            let mut rt = self.shallow(&r.ty);
            match (&recv_ty, &rt) {
                (Some(Ty::Adt(b, _)), Ty::Adt(a, args)) if a != b && self.p.descends(*a, *b) => {
                    rt = Ty::Adt(*b, self.p.up_args(*a, args, *b));
                    r.ty = rt.clone();
                }
                (Some(t @ Ty::Iface(i, _)), Ty::Adt(..) | Ty::Iface(..)) if !matches!(&rt, Ty::Iface(j, _) if i == j) => {
                    let t = t.subst(&tps, &tys);
                    r = self.coerce(r, &t);
                    rt = t;
                }
                _ => {}
            }
            match (&recv_ty, owner) {
                (Some(t), _) => {
                    let t = t.subst(&tps, &tys);
                    self.unify(&t, &rt);
                }
                (None, Owner::Iface(i)) => {
                    if let Some(a) = self.implements(&rt, i) {
                        a.iter().zip(&tys).for_each(|(a, b)| {
                            self.unify(a, b);
                        });
                    }
                }
                _ => {}
            }
            let mode = amode(self_mode, recv_ty.as_ref().unwrap_or(&Ty::Iface(0, vec![])));
            hargs.push(HArg { mode, e: r, needs_own: false });
        }
        self.binding = Some(Sym::Fn(id));
        let Some(rest) = self.bind_args(&name, &params, &tps, &tys, args, strict, span) else {
            let t = ret.subst(&tps, &tys);
            return hx(HK::Unit, if self.has_unknown(&t) { Ty::Error } else { t }, span);
        };
        hargs.extend(rest);
        let mut several = None;
        let throws = throws.and_then(|t| {
            let t = t.subst(&tps, &tys);
            // In a function that says `throws`, an error just goes on to whoever called it, as in Java.
            if self.fc.cover == 0 && (self.fc.throws.is_none() || self.fc.open) {
                let d = Diag::error("unhandled-error", span, format!("`{name}` can fail with `{}`, and nothing handles that", self.show(&t)))
                    .help(format!("handle it with `try {{ ... }} catch (e) {{ ... }}`, or add `throws {}` to this function to pass it on", self.show(&t)));
                self.err(d);
                return None;
            }
            let whole = self.goes_whole(&t);
            if let Some((_, all)) = self.either(&t).filter(|_| !whole) {
                self.labels += 1;
                several = Some((self.labels, t, all.len()));
                return Some(ThrowTo { label: Some(self.labels), upcast: None, case: None });
            }
            self.throw_to(&t, span, false)
        });
        let ty = ret.subst(&tps, &tys);
        let ty = self.shallow(&ty);
        hargs.iter().filter(|a| matches!(a.mode, AMode::Mut | AMode::FullMut)).for_each(|a| self.changed(&a.e));
        let call = hx(HK::Call { f: id, targs: tys, args: hargs, throws, direct: false }, ty.clone(), span);
        let Some((label, err, n)) = several else { return call };
        // Each of the errors goes its own way.
        let ex = |kind| ast::Expr { kind, span };
        let nm = |s: String| ast::Name { s, span };
        let arms = (0..n)
            .map(|i| {
                let one = ast::Pattern { span, kind: ast::PK::Name(vec![nm("$err".into())], None) };
                let body = ex(EK::Throw(Box::new(ex(EK::Name("$err".into())))));
                ast::Arm { pats: vec![ast::Pattern { span, kind: ast::PK::Name(vec![nm(format!("E{i}"))], Some(vec![one])) }], guard: None, body, span }
            })
            .collect();
        let when = ex(EK::When { mode: Mode::Own, subject: Some(Box::new(ex(EK::Name("$error".into())))), arms });
        let (var, handler) = self.scoped(|cx| {
            let id = cx.local("$error", err.clone(), span, LocalKind::Let, Mode::Own, false);
            cx.p.locals[id].used = true;
            (id, cx.expr(&when, &Exp::Any))
        });
        hx(HK::TryCatch { body: bx(call), catches: vec![HCatch { label, err, var, handler }] }, ty, span)
    }

    fn has_unknown(&self, t: &Ty) -> bool {
        self.show(t).contains('_')
    }

    /// Call a prelude function chosen by the type of its first argument.
    pub fn runtime_call(&mut self, name: &str, args: Vec<HExpr>, ret: Ty, span: Span) -> HExpr {
        let first = self.shallow(&args[0].ty);
        let id = self.ext(name, &first, span).unwrap_or_else(|| panic!("no runtime function {name}"));
        let f = &self.p.fns[id];
        let tps = f.tparams.clone();
        let decls: Vec<(Mode, Ty)> =
            std::iter::once((f.self_mode, f.recv.clone().unwrap())).chain(f.params.iter().map(|p| (p.mode, p.ty.clone()))).collect();
        let tys: Vec<Ty> = tps.iter().map(|_| self.fresh()).collect();
        for tp in tps.iter().enumerate() {
            if self.p.tparams[*tp.1].comparable {
                self.require(&tys[tp.0], Bound::Comparable, span);
            }
        }
        let args = args
            .into_iter()
            .zip(decls)
            .map(|(e, (m, t))| {
                self.unify(&t.subst(&tps, &tys), &e.ty.clone());
                HArg { mode: amode(m, &t), e, needs_own: false }
            })
            .collect::<Vec<_>>();
        args.iter().filter(|a| matches!(a.mode, AMode::Mut | AMode::FullMut)).for_each(|a| self.changed(&a.e));
        hx(HK::Call { f: id, targs: tys, args, throws: None, direct: false }, ret, span)
    }

    /// An extension that is used without parentheses.
    pub fn value_ext(&mut self, name: &str, ty: &Ty, span: Span) -> Option<FnId> {
        self.ext(name, ty, span).filter(|id| self.p.fns[*id].getter || (self.p.fns[*id].runtime.is_some() && PROPS.contains(&name)))
    }

    /// Find an extension function (built-in or user-made) for a receiver type.
    pub fn ext(&mut self, name: &str, ty: &Ty, span: Span) -> Option<FnId> {
        let ids = self.exts.get(name)?.clone();
        let from: Vec<u16> = self.imports.get(&span.file).into_iter().flatten().map(|x| x.1).chain([span.file]).collect();
        let mut general = None;
        for id in ids {
            let f = &self.p.fns[id];
            if f.runtime.is_none() && !from.contains(&f.span.file) {
                continue;
            }
            let (tps, recv) = (f.tparams.clone(), f.recv.clone().unwrap());
            let tys: Vec<Ty> = tps.iter().map(|_| self.fresh()).collect();
            if matches!(recv, Ty::Param(_)) {
                general = general.or(Some(id));
            } else if !matches!(ty, Ty::Var(_)) && self.probe(&recv.subst(&tps, &tys), ty) {
                return Some(id);
            } else if matches!((&recv, ty), (Ty::Iface(i, _), Ty::Adt(..) | Ty::Iface(..)) if self.implements(ty, *i).is_some()) {
                general = Some(id);
            }
        }
        if let Ty::Adt(a, args) = ty {
            if let Some(p) = self.p.adts[*a].parent {
                return self.ext(name, &Ty::Adt(p, self.p.up_args(*a, args, p)), span).or(general);
            }
        }
        general
    }

    // ---- members ----
    fn safe(&mut self, recv: HExpr, span: Span, f: impl FnOnce(&mut Self, HExpr) -> HExpr) -> HExpr {
        // `a?.b?.c` continues inside the first step, so `b` is only looked at.
        if let HExpr { kind: HK::Bind { id, mode, unwrap: true, recv: r, body, .. }, .. } = recv {
            let body = if matches!(self.shallow(&body.ty), Ty::Nullable(_)) { self.safe(*body, span, f) } else { f(self, *body) };
            return self.safe_step(id, mode, r, body, span);
        }
        let Ty::Nullable(t) = self.shallow(&recv.ty) else {
            if !matches!(recv.ty, Ty::Error) {
                self.err(Diag::warning("needless-null-check", span, "this can never be null, so `.` is enough"));
            }
            return f(self, recv);
        };
        let id = self.local("$safe", *t, recv.span, LocalKind::Pattern, Mode::Read, true);
        self.fc.scopes.last_mut().unwrap().pop();
        let v = self.var(id, recv.span);
        let body = f(self, v);
        let mode = if recv.is_place() { Mode::Read } else { Mode::Own };
        self.safe_step(id, mode, bx(recv), body, span)
    }

    fn safe_step(&mut self, id: LocalId, mut mode: Mode, recv: Box<HExpr>, body: HExpr, span: Span) -> HExpr {
        let changes = match &body.kind {
            HK::Call { args, .. } => args.first().is_some_and(|a| matches!(a.mode, AMode::Mut | AMode::FullMut) && a.e.root() == Some(id)),
            HK::Bind { mode: Mode::Mut, recv, .. } => recv.root() == Some(id),
            _ => false,
        };
        if changes && recv.is_place() {
            mode = Mode::Mut;
        }
        self.p.locals[id].mode = mode;
        let bt = self.shallow(&body.ty);
        let flat = matches!(bt, Ty::Nullable(_));
        let ty = match bt {
            Ty::Unit | Ty::Never => Ty::Unit,
            Ty::Error => return self.bad(span),
            t if flat => t,
            t => Ty::Nullable(Box::new(t)),
        };
        hx(HK::Bind { id, mode, unwrap: true, flat, recv, body: bx(body) }, ty, span)
    }

    pub fn field_expr(&mut self, obj: &ast::Expr, name: &ast::Name, safe: bool, span: Span) -> HExpr {
        if let Some(file) = self.module(obj) {
            self.refer(obj.span, Sym::Module(file));
            if self.hole(&name.s) {
                self.offer_module(file);
                return self.bad(span);
            }
            return match self.exported(file, &name.s) {
                Some(Decl::Global(g)) => {
                    self.refer(name.span, Sym::Global(g));
                    self.global(g, span)
                }
                _ => {
                    let d = Diag::error("unknown-name", name.span, format!("that file has no public constant called `{}`", name.s));
                    self.unknown_error(span, d)
                }
            };
        }
        if let Some((x, t)) = cast_at(obj, safe) {
            return self.cast(x, t, safe, obj.span, Mode::Read, |e, safe| ast::Expr { kind: EK::Field { obj: Box::new(e), name: name.clone(), safe }, span });
        }
        if !safe {
            let whole = ast::Expr { kind: EK::Field { obj: Box::new(obj.clone()), name: name.clone(), safe }, span };
            if let Some(h) = self.type_ref(&whole).and_then(|a| self.the_object(a, span)) {
                return h;
            }
        }
        // `Tree.this` in an inner class of `Tree`
        if let (true, Some(a)) = (name.s == "this", self.type_ref(obj)) {
            let this = self.fc.this.map(|t| self.p.locals[t].ty.clone());
            if let (Some(Ty::Adt(b, _)), Some(id)) = (this, self.fc.this) {
                if a == b {
                    return self.var(id, span);
                }
            }
            if let Some(h) = self.around(span, |_, t| matches!(t, Ty::Adt(b, _) if *b == a)) {
                return h;
            }
            let d = Diag::error("no-this", span, format!("there is no `{}` around this", self.p.adts[a].name)).help("only an `inner` class keeps the object it was made in");
            return self.unknown_error(span, d);
        }
        if let Some(a) = self.type_ref(obj) {
            return self.type_member(a, name, None, &Exp::Any, span);
        }
        if let EK::Name(n) = &obj.kind {
            if self.hole(&name.s) && matches!(n.as_str(), "Int" | "Float") {
                self.offer_limits(n);
                return self.bad(span);
            }
            if self.hole(&name.s) && self.lookup(n).is_none() && !crate::java::members(n).is_empty() {
                self.offer_java(n);
                return self.bad(span);
            }
            let kind = match (n.as_str(), name.s.as_str()) {
                ("Int", "MAX") => Some((HK::Int(i64::MAX), Ty::Int)),
                ("Int", "MIN") => Some((HK::Int(i64::MIN), Ty::Int)),
                ("Float", "PI") => Some((HK::Float(std::f64::consts::PI), Ty::Float)),
                ("Float", "E") => Some((HK::Float(std::f64::consts::E), Ty::Float)),
                ("Float", "INFINITY") => Some((HK::Float(f64::INFINITY), Ty::Float)),
                _ => None,
            };
            if let Some((k, t)) = kind {
                return hx(k, t, span);
            }
            if n == "Int" || n == "Float" {
                let d = Diag::error("unknown-field", name.span, format!("`{n}` has no value called `{}`", name.s)).help("there are `Int.MAX`, `Int.MIN`, `Float.PI`, `Float.E` and `Float.INFINITY`");
                return self.unknown_error(span, d);
            }
        }
        if matches!(&obj.kind, EK::Name(n) if n == "super") && self.lookup("super").is_none() {
            return self.super_call(name, &[], &[], span);
        }
        if let Some(h) = self.java_value(obj, name, span).filter(|_| !safe) {
            return h;
        }
        // In `node.next = null`, only `next` may be null.
        let full = std::mem::replace(&mut self.no_narrow, false);
        let recv = self.expr(obj, &Exp::Any);
        self.no_narrow = full;
        if self.hole(&name.s) {
            // Everything this variable can do, also after an `is` made it more exact.
            let was = if let HK::Var { id, .. } = recv.kind { self.also.get(&id).copied() } else { None };
            let more = was.map(|w| self.p.locals[w].ty.clone());
            let t = recv.ty.clone();
            self.offer_members(&t, safe, more);
            return self.bad(span);
        }
        if safe {
            return self.safe(recv, span, |cx, r| cx.field(r, name, span));
        }
        self.field(recv, name, span)
    }

    /// After `if (pet is Swimmer)`, `pet` is still a pet too.
    fn as_before(&mut self, recv: HExpr, name: &ast::Name) -> HExpr {
        if let HK::Var { id, .. } = recv.kind {
            if let Some(was) = self.also.get(&id).copied() {
                if !self.has_method(&recv.ty.clone(), &name.s, name.span) {
                    return self.var(was, recv.span);
                }
            }
        }
        recv
    }

    pub fn field(&mut self, recv: HExpr, name: &ast::Name, span: Span) -> HExpr {
        let recv = self.as_before(recv, name);
        self.name_at = Some(name.span);
        let ty = self.shallow(&recv.ty);
        match &ty {
            Ty::Error => return self.bad(span),
            Ty::Tuple(ts) => {
                if let Some(t) = name.s.parse::<usize>().ok().and_then(|i| ts.get(i)) {
                    let i = name.s.parse().unwrap();
                    return hx(HK::TupleField(bx(recv), i), t.clone(), span);
                }
                let d = Diag::error("unknown-field", name.span, format!("this tuple has {} items: `.0` to `.{}`", ts.len(), ts.len() - 1));
                return self.unknown_error(span, d);
            }
            Ty::Adt(a, args) if !self.p.adts[*a].is_enum => {
                if let Some(i) = self.p.adts[*a].variants[0].fields.iter().position(|f| f.name == name.s) {
                    let f = &self.p.adts[*a].variants[0].fields[i];
                    if !self.can_see(f.from, f.private, f.protected) {
                        let d = self.hidden(&name.s, f.from, f.private, name.span)
                            .note(f.span, "declared here")
                            .help("use one of the class's methods instead");
                        self.err(d);
                    }
                    let t = self.p.field_ty(*a, args, 0, i);
                    let t = self.shallow(&t);
                    if let (true, Ty::Nullable(real)) = (self.p.adts[*a].variants[0].fields[i].held, &t) {
                        self.name_at = None;
                        self.refer(name.span, Sym::Field(*a, 0, i));
                        let real = (**real).clone();
                        return hx(HK::NotNull(bx(hx(HK::Field(bx(recv), *a, i), t, span))), real, span);
                    }
                    self.name_at = None;
                    self.refer(name.span, Sym::Field(*a, 0, i));
                    return self.known(hx(HK::Field(bx(recv), *a, i), t, span));
                }
            }
            _ => {}
        }
        if let Some(g) = self.getter(&ty, &name.s) {
            return self.call_fn(g, Some(recv), &[], &[], span);
        }
        if PROPS.contains(&name.s.as_str()) {
            if let Some(id) = self.ext(&name.s, &ty, span) {
                return self.call_fn(id, Some(recv), &[], &[], span);
            }
        }
        if let Some(id) = self.ext(&name.s, &ty, span).filter(|id| self.p.fns[*id].getter) {
            return self.call_fn(id, Some(recv), &[], &[], span);
        }
        if name.s == "length" && matches!(ty, Ty::Str | Ty::List(_)) {
            return match self.java_member(recv, &ty, name, &[], &Exp::Any, span) {
                Ok(h) | Err(h) => h,
            };
        }
        if matches!(ty, Ty::Nullable(_)) && self.is_get(&recv) {
            let recv = self.sure(recv);
            return self.field(recv, name, span);
        }
        let shown = self.show(&ty);
        let is_method = self.has_method(&ty, &name.s, span);
        let mut d = Diag::error("unknown-field", name.span, format!("`{shown}` has no field called `{}`", name.s));
        if is_method {
            d = Diag::error("unknown-field", name.span, format!("`{}` is a function, so it needs parentheses", name.s)).help(format!("write `{}()`", name.s));
        } else if let Ty::Nullable(t) = &ty {
            let inner = self.show(t);
            d = Diag::error("maybe-null", span, format!("this might be null, so `.{}` could fail", name.s))
                .label(format!("this is `{shown}`, not `{inner}`"))
                .help(format!("use `?.{}`, give a fallback with `?: ...`, or check `!= null` first", name.s));
        } else if matches!(name.s.as_str(), "length" | "count" | "len") && self.ext("size", &ty, span).is_some() {
            d = d.help("did you mean `size`?");
        } else if let Ty::Adt(a, _) = &ty {
            let adt = &self.p.adts[*a];
            if adt.is_enum {
                d = d.help("use `when` to look inside an enum");
            } else if let Some(s) = suggest(&name.s, adt.variants[0].fields.iter().map(|f| f.name.as_str())) {
                d = d.help(format!("did you mean `{s}`?"));
            }
        }
        self.unknown_error(span, d)
    }

    pub fn has_method(&mut self, ty: &Ty, name: &str, span: Span) -> bool {
        let own = match ty {
            Ty::Adt(a, _) => self.p.adts[*a].methods.clone(),
            Ty::Iface(i, _) => self.p.iface_methods(*i),
            _ => vec![],
        };
        own.iter().any(|m| self.p.fns[*m].name == name) || self.ext(name, ty, span).is_some()
    }

    fn as_text(&self, a: &ast::Arg) -> ast::Arg {
        let span = a.expr.span;
        let one = match &a.expr.kind {
            EK::Char(c) => return ast::Arg { expr: ast::Expr { kind: EK::Str(c.to_string()), span }, ..a.clone() },
            EK::Name(n) => self.lookup(n).is_some_and(|l| matches!(self.p.locals[l].ty, Ty::Char)),
            EK::Call { callee, .. } => matches!(&callee.kind, EK::Field { name, .. } if name.s == "charAt"),
            _ => false,
        };
        if !one {
            return a.clone();
        }
        let f = EK::Field { obj: Box::new(a.expr.clone()), name: ast::Name { s: "toString".into(), span }, safe: false };
        let call = EK::Call { callee: Box::new(ast::Expr { kind: f, span }), targs: vec![], args: vec![] };
        ast::Arg { expr: ast::Expr { kind: call, span }, ..a.clone() }
    }

    /// `{ x -> x + 1 }`, or a `$a` that stands for one
    fn writes_lambda(&self, e: &ast::Expr) -> bool {
        match &e.kind {
            EK::Lambda(_) => true,
            EK::Inlined(x) => self.writes_lambda(x),
            EK::Name(n) if n.starts_with('$') => self.splices.last().is_some_and(|f| f.iter().any(|(k, x)| k == n && matches!(&x.kind, EK::Inlined(x) if matches!(x.kind, EK::Lambda(_))))),
            _ => false,
        }
    }
    /// The arguments say what the lambda gets.
    fn call_lambda(&mut self, callee: &ast::Expr, args: &[ast::Arg], span: Span) -> HExpr {
        let mut args = args.to_vec();
        let mut tys = vec![];
        for a in &mut args {
            let h = self.expr(&a.expr, &Exp::Any);
            tys.push(h.ty.clone());
            self.lowered.push(Some(h));
            a.expr.kind = EK::Lowered(self.lowered.len() - 1);
        }
        let want = Ty::Fn(tys, Box::new(self.fresh()));
        let f = self.expr(callee, &Exp::Is(want));
        self.call_value(f, &args, span)
    }

    fn call_print(&mut self, text: HExpr, at: Span, exp: &Exp, span: Span) -> HExpr {
        self.lowered.push(Some(text));
        let text = ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span };
        let print = ast::Expr { kind: EK::Name("$std_print".into()), span: at };
        self.call(&print, &[], &[crate::java::arg(text, Mode::Read)], exp, span)
    }

    /// Does this function end with `return this`, or is it one of `StringBuilder`?
    fn fluent(&mut self, recv: &HExpr, n: &str, args: usize) -> bool {
        match self.shallow(&recv.ty) {
            Ty::Adt(a, _) => self.p.adts[a].methods.iter().any(|m| self.p.fns[*m].ast.as_ref().is_some_and(|a| a.fluent) && self.p.fns[*m].name == n),
            Ty::Str => crate::java::builds(n, args),
            _ => false,
        }
    }

    pub fn method(&mut self, mut recv: HExpr, name: &ast::Name, targs: &[ast::Type], args: &[ast::Arg], exp: &Exp, span: Span) -> HExpr {
        // `house.add(door).add(roof)`: all of them work on the same house.
        if matches!(&recv.kind, HK::Block(_, Some(at)) if self.again.is_some_and(|s| s == recv.span) && at.is_place()) {
            let HK::Block(mut stmts, Some(at)) = recv.kind else { unreachable!() };
            let mut h = self.method(*at, name, targs, args, exp, span);
            if self.again == Some(span) && matches!(&h.kind, HK::Block(_, Some(at)) if at.is_place()) {
                let HK::Block(more, Some(at)) = h.kind else { unreachable!() };
                stmts.extend(more);
                let ty = h.ty;
                h = *at;
                return hx(HK::Block(stmts, Some(bx(h))), ty, span);
            }
            self.again = matches!(&h.kind, HK::Block(_, Some(at)) if at.is_place() && self.again == Some(span)).then_some(span);
            let ty = h.ty.clone();
            return hx(HK::Block(stmts, Some(bx(h))), ty, span);
        }
        if self.fluent(&recv, &name.s, args.len()) && (!recv.is_place() || !matches!(exp, Exp::Discard)) {
            let (mut stmts, ty) = (vec![], recv.ty.clone());
            let place = if recv.is_place() {
                recv
            } else {
                let id = self.scoped(|cx| cx.local("$same", ty.clone(), span, LocalKind::Let, Mode::Own, true));
                stmts.push(HStmt::Let(id, recv));
                self.var(id, span)
            };
            let call = self.method(place.clone(), name, targs, args, &Exp::Discard, span);
            stmts.push(HStmt::Expr(call));
            self.again = Some(span);
            return hx(HK::Block(stmts, Some(bx(place))), ty, span);
        }
        if self.hole(&name.s) {
            let t = recv.ty.clone();
            self.offer_members(&t, false, None);
            return self.bad(span);
        }
        recv = self.as_before(recv, name);
        self.name_at = Some(name.span);
        if let (Ty::List(_), "count", []) = (self.shallow(&recv.ty), name.s.as_str(), args) {
            return self.runtime_call("size", vec![recv], Ty::Int, span);
        }
        // `text.indexOf('a')`
        let chars;
        let mut args = args;
        if matches!(self.shallow(&recv.ty), Ty::Str) && matches!(name.s.as_str(), "contains" | "indexOf" | "lastIndexOf" | "split" | "replace" | "startsWith" | "endsWith") {
            chars = args.iter().map(|a| self.as_text(a)).collect::<Vec<_>>();
            args = &chars;
        }
        // `x.take()` moves the value out of a nullable place and leaves `null`.
        if name.s == "take" && args.is_empty() {
            if let HK::Var { id, narrowed: true } = recv.kind {
                let ty = self.p.locals[id].ty.clone();
                recv = hx(HK::Var { id, narrowed: false }, ty, recv.span);
                self.fc.narrowed.remove(&id);
            }
            let ty = self.shallow(&recv.ty);
            if matches!(ty, Ty::Nullable(_)) {
                return self.runtime_call("$take", vec![recv], ty, span);
            }
        }
        let ty = self.shallow(&recv.ty);
        let n = name.s.as_str();
        let mut ifaces: Vec<IfaceId> = vec![];
        match &ty {
            Ty::Error => {
                for a in args {
                    if !matches!(a.expr.kind, EK::Lambda(_)) {
                        self.expr(&a.expr, &Exp::Any);
                    }
                }
                return self.bad(span);
            }
            Ty::Adt(a, _) => {
                let adt = &self.p.adts[*a];
                if let Some(m) = adt.methods.iter().copied().find(|m| self.p.fns[*m].name == n) {
                    if self.p.fns[m].getter {
                        let h = self.field(recv, name, span);
                        if let (Ty::Fn(..), _) | (_, [_, ..]) = (self.shallow(&h.ty), args) {
                            return self.call_value(h, args, span);
                        }
                        // `Color.RED.name()`
                        if self.p.adts[*a].is_enum && matches!(n, "name" | "ordinal") || n == "size" && self.from_collections(*a) {
                            return h;
                        }
                        let d = Diag::error("not-callable", span, format!("`{n}` is a value, not a function")).help(format!("leave out the parentheses: `.{n}`"));
                        return self.unknown_error(span, d);
                    }
                    if self.p.fns[m].is_static {
                        let d = Diag::error("static", span, format!("`{n}` is static")).help(format!("call it as `{}.{n}(...)`", adt.name));
                        return self.unknown_error(span, d);
                    }
                    return self.call_fn(m, Some(recv), targs, args, span);
                }
                // `list.Node(5)` makes an inner object.
                if let Some(c) = self.inner_class(*a, n) {
                    return self.construct_in(recv, c, 0, targs, args, exp, span, false);
                }
                let adt = &self.p.adts[*a];
                if n == "copy" && adt.data && !adt.is_enum {
                    return self.copy(recv, *a, args, span);
                }
                if !adt.is_enum && adt.variants[0].fields.iter().any(|f| f.name == n && (matches!(f.ty, Ty::Fn(..)) || self.can_do(&f.ty, "invoke"))) {
                    let f = self.field(recv, name, span);
                    return self.call_value(f, args, span);
                }
                ifaces = adt.ifaces.iter().map(|x| x.0).collect();
            }
            Ty::Iface(i, _) => ifaces.push(*i),
            Ty::Param(p) => ifaces = self.p.tparams[*p].ifaces.iter().map(|x| x.0).collect(),
            _ => {}
        }
        let ifaces: Vec<IfaceId> = ifaces.into_iter().flat_map(|i| self.p.iface_all(i, &vec![Ty::Error; self.p.ifaces[i].tparams.len()])).map(|x| x.0).collect();
        for i in ifaces {
            if let Some(m) = self.p.ifaces[i].methods.iter().copied().find(|m| self.p.fns[*m].name == n) {
                return self.call_fn(m, Some(recv), targs, args, span);
            }
        }
        match (n, &ty, args) {
            ("let", _, [f]) | ("with", Ty::Handle(Handle::Shared, _), [f]) => {
                self.refer(name.span, Sym::Op(n.into()));
                let lock = n == "with";
                let t = match &ty {
                    Ty::Handle(_, t) if lock => (**t).clone(),
                    t => t.clone(),
                };
                return self.bind_inline(recv, t, f, lock, span);
            }
            // `Dog("Rex").also { it.bark() }`: do something with a new value and pass it on.
            ("also", _, [_]) | ("update", Ty::Handle(Handle::Shared, _), [_]) if self.marks.is_some() && !matches!(self.marks.as_ref().unwrap().refs.last(), Some((s, Sym::Op(_))) if *s == name.span) => {
                self.refer(name.span, Sym::Op(n.into()));
                return self.method(recv, name, targs, args, exp, span);
            }
            ("also", _, [f]) => return self.expand(recv, "{ var @x = $recv; $body; @x }", f, 1, None, exp, span),
            ("update", Ty::Handle(Handle::Shared, _), [f]) => {
                return self.expand(recv, "{ $recv.with { @x -> @x = $body } }", f, 1, None, &Exp::Discard, span);
            }
            ("getOrPut", Ty::Map(k, v), [key, f]) => {
                let key = self.check(&key.expr, k);
                let body = match &f.expr.kind {
                    EK::Lambda(l) if l.params.as_ref().is_none_or(|p| p.is_empty()) => {
                        let e = ast::Expr { span: l.body.span, kind: EK::Block(l.body.clone()) };
                        self.check(&ast::Expr { span, kind: EK::Inlined(Box::new(e)) }, v)
                    }
                    _ => {
                        let d = Diag::error("type-mismatch", f.span, "`getOrPut` needs a block that makes the value").help("write `map.getOrPut(key) { [] }`");
                        return self.unknown_error(span, d);
                    }
                };
                return hx(HK::GetOrPut(bx(recv), bx(key), bx(body)), (**v).clone(), span);
            }
            _ => {}
        }
        if let ("reduce", Ty::List(_), [_, _]) = (n, &ty, args) {
            return self.method(recv, &ast::Name { s: "fold".into(), span: name.span }, targs, args, exp, span);
        }
        if let Some((src, params, extra)) = template(n, &ty) {
            self.refer(name.span, Sym::Op(n.into()));
            if args.len() == 1 + extra as usize {
                return self.expand(recv, src, &args[args.len() - 1], params, extra.then(|| &args[0].expr), exp, span);
            }
            let d = Diag::error("argument-count", span, format!("`{n}` needs {}a lambda", if extra { "a starting value and " } else { "" }))
                .help(if extra { "for example `numbers.fold(0) { sum, x -> sum + x }`" } else { "for example `items.map { it.name }`" });
            return self.unknown_error(span, d);
        }
        // `names.add(0, "Ada")` and `names.remove(0)` mean something else in Java.
        let odd = matches!((n, &ty, args.len()), ("add", Ty::List(_), 2) | ("remove" | "sort" | "sorted", Ty::List(_), 1));
        if odd {
            recv = match self.java_member(recv, &ty, name, args, exp, span) {
                Ok(h) => return h,
                Err(r) => r,
            };
        }
        if let Some(id) = self.ext(n, &ty, span) {
            return self.call_fn(id, Some(recv), targs, args, span);
        }
        if let (Ty::Fn(..), "apply" | "accept" | "test" | "run" | "get" | "compare" | "applyAsInt" | "applyAsDouble") = (&ty, n) {
            return self.call_value(recv, args, span);
        }
        let recv = match self.java_member(recv, &ty, name, args, exp, span) {
            Ok(h) => return h,
            Err(r) => r,
        };
        if matches!(ty, Ty::Nullable(_)) && self.is_get(&recv) {
            let recv = self.sure(recv);
            return self.method(recv, name, targs, args, exp, span);
        }
        let shown = self.show(&ty);
        let d = if let Ty::Nullable(_) = &ty {
            Diag::error("maybe-null", span, format!("this might be null, so `.{n}()` could fail"))
                .label(format!("this is `{shown}`"))
                .help(format!("use `?.{n}(...)`, give a fallback with `?: ...`, or check `!= null` first"))
        } else if let Ty::Var(_) = &ty {
            Diag::error("unknown-type", recv.span, "the type of this is not known yet").help("write the type where the variable is declared, for example `val xs: List<Int> = []`")
        } else {
            let mut names: Vec<String> = match &ty {
                Ty::Adt(a, _) => self.p.adts[*a].methods.iter().map(|m| self.p.fns[*m].name.clone()).collect(),
                Ty::Iface(i, _) => self.p.iface_methods(*i).iter().map(|m| self.p.fns[*m].name.clone()).collect(),
                _ => vec![],
            };
            let mut all: Vec<String> = self.exts.keys().cloned().collect();
            all.sort();
            for e in all {
                if self.ext(&e, &ty, span).is_some() {
                    names.push(e);
                }
            }
            names.extend(TEMPLATES.iter().filter(|t| template(t, &ty).is_some()).map(|s| s.to_string()));
            let d = Diag::error("unknown-method", name.span, format!("`{shown}` has no function called `{n}`"));
            let how = match n {
                "apply" => Some("write `value.also { it.name = ... }`, which gives the value back"),
                "run" => Some("write `value.let { it.name }`"),
                "substring" | "slice" | "subList" | "substr" => Some("take a slice: `text[2..<5]`, `text[2..]` or `text[..<5]`"),
                "getOrDefault" | "getOrElse" => Some("write `map[key] ?: other`"),
                "containsValue" => Some("write `value in map.values`"),
                "entries" | "items" | "entrySet" => Some("loop over the map itself: `for ((key, value) in map)`"),
                "equals" => Some("compare with `==`"),
                "isNullOrEmpty" => Some("write `text == null || text.isEmpty()`"),
                "sortedWith" | "sortWith" => Some("say what to sort by: `sortedBy { it.name }`, or `sortedBy { (it.last, it.first) }` for several things"),
                "coerceAtLeast" => Some("write `max(value, low)`"),
                "coerceAtMost" => Some("write `min(value, high)`"),
                _ => None,
            };
            if let Some(h) = how {
                return self.unknown_error(span, d.help(h));
            }
            let java = match n {
                "push" | "append" | "push_back" => Some("add"),
                "length" | "len" | "count" => Some("size"),
                "put" => Some("map[key] = value"),
                "get" => Some("[...]"),
                "toUpperCase" | "upper" => Some("uppercase"),
                "toLowerCase" | "lower" => Some("lowercase"),
                "strip" => Some("trim"),
                "join" => Some("joinToString"),
                "has" | "includes" => Some("contains"),
                "stream" => Some("map or filter directly"),
                "charAt" => Some("text[0]"),
                "removeAll" => Some("removeIf"),
                "startswith" => Some("startsWith"),
                "endswith" => Some("endsWith"),
                "splitlines" => Some("lines"),
                "concat" | "extend" => Some("addAll"),
                "flat" => Some("flatten"),
                "asSequence" | "collect" | "iterator" => Some("the list itself, which needs no conversion"),
                "sort_by" => Some("sortBy"),
                "isdigit" => Some("isDigit"),
                "reverse" => Some("reversed"),
                "firstOrNull" => Some("first"),
                "lastOrNull" => Some("last"),
                "random" => Some("random(1..6)"),
                _ => None,
            };
            match java.map(String::from).or_else(|| suggest(n, names.iter().map(|s| s.as_str()))) {
                Some(s) => d.help(format!("did you mean `{s}`?")),
                None => d,
            }
        };
        self.unknown_error(span, d)
    }

    fn copy(&mut self, recv: HExpr, a: AdtId, args: &[ast::Arg], span: Span) -> HExpr {
        let ty = self.shallow(&recv.ty);
        let Ty::Adt(_, targs) = &ty else { unreachable!() };
        let mut sets = vec![];
        for x in args {
            let i = x.name.as_ref().and_then(|n| self.p.adts[a].variants[0].fields.iter().position(|f| f.name == n.s));
            match i {
                Some(i) => {
                    let t = self.p.field_ty(a, targs, 0, i);
                    sets.push((i, self.check(&x.expr, &t)));
                }
                None => self.err(Diag::error("unknown-argument", x.span, "`copy` needs the names of the fields to change").help("write `point.copy(x = 5)`")),
            }
        }
        hx(HK::Copy { base: bx(recv), adt: a, sets }, ty, span)
    }

    /// `value.let { x -> ... }` and `shared.with { x -> ... }`.
    fn bind_inline(&mut self, recv: HExpr, t: Ty, f: &ast::Arg, lock: bool, span: Span) -> HExpr {
        let EK::Lambda(l) = &f.expr.kind else {
            let d = Diag::error("type-mismatch", f.span, "this needs a lambda").help("for example `value.let { x -> x + 1 }`");
            return self.unknown_error(span, d);
        };
        let name = match l.params.as_deref() {
            None => ast::Name { s: "it".into(), span },
            Some([ast::LambdaParam { pat: Pat::Name(n), .. }]) => n.clone(),
            _ => {
                let d = Diag::error("argument-count", f.span, "this lambda takes one parameter");
                return self.unknown_error(span, d);
            }
        };
        let mode = match (lock, recv.is_place()) {
            (true, _) => Mode::Mut,
            (_, true) => Mode::Read,
            _ => Mode::Own,
        };
        self.scoped(|cx| {
            let id = cx.local(&name.s, t, name.span, LocalKind::Pattern, mode, lock);
            if name.s == "it" {
                cx.p.locals[id].used = true;
            }
            let body = ast::Expr { span: l.body.span, kind: EK::Block(l.body.clone()) };
            let body = cx.expr(&ast::Expr { span, kind: EK::Inlined(Box::new(body)) }, &Exp::Any);
            let ty = body.ty.clone();
            hx(HK::Bind { id, mode, unwrap: false, flat: false, recv: bx(recv), body: bx(body) }, ty, span)
        })
    }

    /// Inline a collection operation by splicing the lambda into a template.
    #[allow(clippy::too_many_arguments)]
    fn expand(&mut self, recv: HExpr, src: &str, f: &ast::Arg, params: usize, extra: Option<&ast::Expr>, exp: &Exp, span: Span) -> HExpr {
        let ex = |kind| ast::Expr { kind, span };
        let mut src = src.to_string();
        let defaults: &[&str] = if params == 1 { &["$x"] } else { &["$x", "$y"] };
        let mut names: Vec<String> = defaults.iter().map(|s| s.to_string()).collect();
        let body = match &f.expr.kind {
            EK::Lambda(l) if !l.open => {
                let mut wrap: Option<Vec<ast::Name>> = None;
                match (l.params.as_deref(), params) {
                    (None | Some([]), 1) => names[0] = "it".into(),
                    (Some([ast::LambdaParam { pat: Pat::Tuple(ns), .. }]), 1) => wrap = Some(ns.clone()),
                    (Some([ast::LambdaParam { pat: Pat::Tuple(ns), .. }]), 2) if ns.len() == 2 => {
                        names = ns.iter().map(|n| n.s.clone()).collect();
                    }
                    (Some(ps), n) if ps.len() == n && ps.iter().all(|p| matches!(p.pat, Pat::Name(_))) => {
                        for (i, p) in ps.iter().enumerate() {
                            if let Pat::Name(n) = &p.pat {
                                if n.s != "_" {
                                    names[i] = n.s.clone();
                                }
                            }
                        }
                    }
                    (ps, n) => {
                        let has = ps.map_or(0, |p| p.len());
                        let d = Diag::error("argument-count", f.span, format!("this lambda should take {}, but takes {has}", some(n, "parameter")))
                            .help("write them before an arrow: `{ a, b -> ... }`");
                        return self.unknown_error(span, d);
                    }
                }
                let block = ast::Expr { span: l.body.span, kind: EK::Block(l.body.clone()) };
                match wrap {
                    None => block,
                    Some(ns) => {
                        let sub = ns
                            .into_iter()
                            .map(|n| ast::Pattern { span: n.span, kind: if n.s == "_" { ast::PK::Wild } else { ast::PK::Name(vec![n], None) } })
                            .collect();
                        let arm = ast::Arm {
                            pats: vec![ast::Pattern { kind: ast::PK::Tuple(sub), span }],
                            guard: None,
                            body: block,
                            span,
                        };
                        ex(EK::When { mode: Mode::Read, subject: Some(Box::new(ex(EK::Name("$x".into())))), arms: vec![arm] })
                    }
                }
            }
            // Any other function value is simply called.
            _ => {
                let args = names.iter().map(|n| ast::Arg { name: None, mode: Mode::Read, span, expr: ex(EK::Name(n.clone())) }).collect();
                ex(EK::Call { callee: Box::new(f.expr.clone()), targs: vec![], args })
            }
        };
        src = src.replace("@x", &names[0]);
        if let Some(y) = names.get(1) {
            src = src.replace("@y", y);
        }
        self.lowered.push(Some(recv));
        let mut frame = vec![
            ("$recv", ex(EK::Lowered(self.lowered.len() - 1))),
            ("$body", ex(EK::Inlined(Box::new(body)))),
        ];
        if let Some(e) = extra {
            frame.push(("$init", e.clone()));
        }
        let tree = parser::parse_template(lexer::lex_internal(&src, span)).expect("template parses");
        self.splices.push(frame);
        let exp = if matches!(exp, Exp::Discard) { Exp::Discard } else { Exp::Any };
        let first = self.p.locals.len();
        let h = self.expr(&tree, &exp);
        self.splices.pop();
        // Where the lambda names its own parameters.
        let mut own: Vec<(String, Span)> = vec![];
        if let EK::Lambda(l) = &f.expr.kind {
            for p in l.params.iter().flatten() {
                match &p.pat {
                    Pat::Name(n) => own.push((n.s.clone(), n.span)),
                    Pat::Tuple(ns) => own.extend(ns.iter().map(|n| (n.s.clone(), n.span))),
                }
            }
            own.push(("it".into(), Span { hi: f.expr.span.lo + 1, ..f.expr.span }));
        }
        for l in &mut self.p.locals[first..] {
            // Point lambda parameters at the lambda, and never call them unused.
            if l.span == span {
                l.used = true;
                if matches!(l.kind, LocalKind::Let | LocalKind::Loop | LocalKind::Pattern) {
                    if let Some((_, at)) = own.iter().find(|o| o.0 == l.name) {
                        l.span = *at;
                        l.kind = LocalKind::LambdaParam;
                    }
                }
                if l.kind == LocalKind::Let {
                    l.kind = LocalKind::LambdaParam;
                }
            }
        }
        h
    }

    // ---- indexing ----
    pub fn index(&mut self, b: &ast::Expr, i: &ast::Expr, span: Span) -> HExpr {
        let nn = std::mem::replace(&mut self.no_narrow, false);
        let base = self.expr(b, &Exp::Any);
        let ty = self.shallow(&base.ty);
        let h = match &ty {
            Ty::Map(k, v) => {
                let i = self.check(i, k);
                hx(HK::MapGet(bx(base), bx(i)), Ty::Nullable(v.clone()), span)
            }
            Ty::List(_) | Ty::Str if from_end(i) => {
                let EK::Binary(op, lo, hi) = &i.kind else { unreachable!() };
                let (lo, hi) = (self.check(lo, &Ty::Int), self.check(hi, &Ty::Int));
                let incl = hx(HK::Bool(*op == ast::BinOp::Range), Ty::Bool, span);
                self.runtime_call("$cut", vec![base, lo, hi, incl], ty.clone(), span)
            }
            Ty::Adt(..) | Ty::Iface(..) | Ty::Param(_) if self.has_method(&ty, "get", span) => {
                self.method(base, &ast::Name { s: "get".into(), span }, &[], &crate::java::spread(i), &Exp::Any, span)
            }
            Ty::List(_) | Ty::Str if crate::java::spread(i).len() > 1 => {
                let d = Diag::error("type-mismatch", span, "this takes one number at a time").help("for a list of lists write `grid[row][column]`");
                self.unknown_error(span, d)
            }
            Ty::List(_) | Ty::Str => {
                let i = self.expr(i, &Exp::Any);
                match (self.shallow(&i.ty), &ty) {
                    (Ty::Range, _) => self.runtime_call("$slice", vec![base, i], ty.clone(), span),
                    (_, Ty::List(t)) => {
                        let i = self.coerce(i, &Ty::Int);
                        let t = self.shallow(t);
                        hx(HK::Index(bx(base), bx(i)), t, span)
                    }
                    _ => {
                        let i = self.coerce(i, &Ty::Int);
                        self.runtime_call("$charAt", vec![base, i], Ty::Char, span)
                    }
                }
            }
            Ty::Error => self.bad(span),
            Ty::Nullable(_) => {
                let d = Diag::error("maybe-null", span, "this might be null, so `[...]` could fail").help("give a fallback with `?: ...`, or check `!= null` first");
                self.unknown_error(span, d)
            }
            t => {
                let mut d = Diag::error("type-mismatch", span, format!("`[...]` does not work on `{}`", self.show(t)));
                if matches!(t, Ty::Adt(..)) {
                    d = d.help("give the class a `function get(index: Int): ...` to allow it");
                }
                self.unknown_error(span, d)
            }
        };
        self.no_narrow = nn;
        h
    }
}

/// `1..-1` or `-3..-1`: a slice that counts from the end.
fn from_end(i: &ast::Expr) -> bool {
    let neg = |e: &ast::Expr| matches!(e.kind, EK::Int(n) if n < 0);
    matches!(&i.kind, EK::Binary(ast::BinOp::Range | ast::BinOp::RangeUntil, a, b) if neg(a) || neg(b))
}

pub const TEMPLATES: &[&str] = &[
    "map", "mapIndexed", "mapNotNull", "filter", "forEach", "any", "all", "none", "find", "count", "sumOf", "fold", "flatMap", "groupBy", "sortedBy",
    "sortedByDescending", "maxBy", "minBy", "associateWith", "mapValues", "partition", "takeWhile", "dropWhile", "forEachIndexed", "filterIndexed",
    "filterNot", "associateBy", "associate", "reduce", "distinctBy", "maxOf", "minOf", "findLast", "indexOfFirst", "sortBy", "sortByDescending", "removeIf",
];

/// Source of an inlined operation, its number of lambda parameters, and whether
/// it takes a starting value. `@x` / `@y` become the lambda's parameter names.
pub fn template(name: &str, ty: &Ty) -> Option<(&'static str, usize, bool)> {
    let one = |s| Some((s, 1, false));
    let two = |s| Some((s, 2, false));
    let list = matches!(ty, Ty::List(_));
    match ty {
        Ty::List(_) | Ty::Set(_) | Ty::Range => match name {
            "map" => one("{ var $out = []; for (@x in $recv) $out.add($body); $out }"),
            "mapIndexed" => two("{ var $out = []; var @x = 0; for (@y in $recv) { $out.add($body); @x += 1 }; $out }"),
            "mapNotNull" => one("{ var $out = []; for (@x in $recv) { val $v = $body; if ($v != null) $out.add($v) }; $out }"),
            "filter" => one("{ var $out = []; for (@x in $recv) { if ($body) $out.add(@x.clone()) }; $out }"),
            "takeWhile" => one("{ var $out = []; for (@x in $recv) { if (!$body) break; $out.add(@x.clone()) }; $out }"),
            "filterNot" => one("{ var $out = []; for (@x in $recv) { if (!$body) $out.add(@x.clone()) }; $out }"),
            "filterIndexed" => two("{ var $out = []; var @x = 0; for (@y in $recv) { if ($body) $out.add(@y.clone()); @x += 1 }; $out }"),
            "dropWhile" => one("{ var $out = []; var $go = true; for (@x in $recv) { if ($go) $go = $body; if (!$go) $out.add(@x.clone()) }; $out }"),
            "forEach" => one("{ for (@x in $recv) { $body } }"),
            "forEachIndexed" => two("{ var @x = 0; for (@y in $recv) { $body; @x += 1 } }"),
            "findLast" => one("{ var $r = null; for (@x in $recv) { if ($body) $r = @x.clone() }; $r }"),
            "indexOfFirst" => one("{ var $r = null; var $n = 0; for (@x in $recv) { if ($body) { $r = $n; break }; $n += 1 }; $r }"),
            "reduce" => two("{ var $r = null; for (@y in $recv) { if ($r == null) $r = @y.clone() else { val @x = $r; $r = $body } }; $r }"),
            "associateBy" => one("{ var $out = [:]; for (@x in $recv) $out[$body] = @x.clone(); $out }"),
            "associate" => one("{ var $out = [:]; for (@x in $recv) { val ($a, $b) = $body; $out[$a] = $b }; $out }"),
            "distinctBy" => one("{ var $out = []; var $seen = [:]; for (@x in $recv) { val $k = $body; if (!$seen.containsKey($k)) { $seen[$k] = true; $out.add(@x.clone()) } }; $out }"),
            "maxOf" => one("{ var $best = null; for (@x in $recv) { val $k = $body; if ($best == null || $k > $best) $best = $k }; $best }"),
            "minOf" => one("{ var $best = null; for (@x in $recv) { val $k = $body; if ($best == null || $k < $best) $best = $k }; $best }"),
            "sortBy" if list => one("{ when (mut $recv) { $l -> { var $keys = []; for (@x in $l) $keys.add($body); $l.$sortByKeys(own $keys, false) } } }"),
            "sortByDescending" if list => one("{ when (mut $recv) { $l -> { var $keys = []; for (@x in $l) $keys.add($body); $l.$sortByKeys(own $keys, true) } } }"),
            "removeIf" if list => one("{ when (mut $recv) { $l -> { var $keep = []; for (@x in $l) $keep.add(!$body); $l.$keep(own $keep) } } }"),
            "any" => one("{ var $r = false; for (@x in $recv) { if ($body) { $r = true; break } }; $r }"),
            "all" => one("{ var $r = true; for (@x in $recv) { if (!$body) { $r = false; break } }; $r }"),
            "none" => one("{ var $r = true; for (@x in $recv) { if ($body) { $r = false; break } }; $r }"),
            "find" => one("{ var $r = null; for (@x in $recv) { if ($body) { $r = @x.clone(); break } }; $r }"),
            "count" => one("{ var $n = 0; for (@x in $recv) { if ($body) $n += 1 }; $n }"),
            "sumOf" => one("{ var $out = []; for (@x in $recv) $out.add($body); $out.sum() }"),
            "fold" => Some(("{ var @x = $init; for (@y in $recv) @x = $body; @x }", 2, true)),
            "flatMap" => one("{ var $out = []; for (@x in $recv) $out.addAll($body); $out }"),
            "groupBy" => one("{ var $out = [:]; for (@x in $recv) $out.getOrPut($body) { [] }.add(@x.clone()); $out }"),
            "associateWith" => one("{ var $out = [:]; for (@x in $recv) $out[@x.clone()] = $body; $out }"),
            "partition" => one("{ var $a = []; var $b = []; for (@x in $recv) { if ($body) $a.add(@x.clone()) else $b.add(@x.clone()) }; ($a, $b) }"),
            "sortedBy" => one("{ var $out = []; var $keys = []; for (@x in $recv) { $keys.add($body); $out.add(@x.clone()) }; $out.$sortByKeys(own $keys, false); $out }"),
            "sortedByDescending" => one("{ var $out = []; var $keys = []; for (@x in $recv) { $keys.add($body); $out.add(@x.clone()) }; $out.$sortByKeys(own $keys, true); $out }"),
            "maxBy" => one("{ var $best = null; var $key = null; for (@x in $recv) { val $k = $body; if ($key == null || $k > $key) { $best = @x.clone(); $key = $k } }; $best }"),
            "minBy" => one("{ var $best = null; var $key = null; for (@x in $recv) { val $k = $body; if ($key == null || $k < $key) { $best = @x.clone(); $key = $k } }; $best }"),
            _ => None,
        },
        Ty::Map(..) => match name {
            "map" => two("{ var $out = []; for ((@x, @y) in $recv) $out.add($body); $out }"),
            "mapValues" => two("{ var $out = [:]; for ((@x, @y) in $recv) $out[@x.clone()] = $body; $out }"),
            "filter" => two("{ var $out = [:]; for ((@x, @y) in $recv) { if ($body) $out[@x.clone()] = @y.clone() }; $out }"),
            "forEach" => two("{ for ((@x, @y) in $recv) { $body } }"),
            "any" => two("{ var $r = false; for ((@x, @y) in $recv) { if ($body) { $r = true; break } }; $r }"),
            "all" => two("{ var $r = true; for ((@x, @y) in $recv) { if (!$body) { $r = false; break } }; $r }"),
            "none" => two("{ var $r = true; for ((@x, @y) in $recv) { if ($body) { $r = false; break } }; $r }"),
            "count" => two("{ var $n = 0; for ((@x, @y) in $recv) { if ($body) $n += 1 }; $n }"),
            "sumOf" => two("{ var $out = []; for ((@x, @y) in $recv) $out.add($body); $out.sum() }"),
            "find" => two("{ var $r = null; for ((@x, @y) in $recv) { if ($body) { $r = (@x.clone(), @y.clone()); break } }; $r }"),
            "sortedBy" => two("{ var $out = []; var $keys = []; for ((@x, @y) in $recv) { $keys.add($body); $out.add((@x.clone(), @y.clone())) }; $out.$sortByKeys(own $keys, false); $out }"),
            "sortedByDescending" => two("{ var $out = []; var $keys = []; for ((@x, @y) in $recv) { $keys.add($body); $out.add((@x.clone(), @y.clone())) }; $out.$sortByKeys(own $keys, true); $out }"),
            "maxBy" => two("{ var $best = null; var $key = null; for ((@x, @y) in $recv) { val $k = $body; if ($key == null || $k > $key) { $best = (@x.clone(), @y.clone()); $key = $k } }; $best }"),
            "minBy" => two("{ var $best = null; var $key = null; for ((@x, @y) in $recv) { val $k = $body; if ($key == null || $k < $key) { $best = (@x.clone(), @y.clone()); $key = $k } }; $best }"),
            _ => None,
        },
        // Text works like a list of characters, but filtering text gives text.
        Ty::Str => match name {
            "filter" => one("{ var $out = []; for (@x in $recv) { if ($body) $out.add(@x) }; $out.joinToString(\"\") }"),
            "filterNot" => one("{ var $out = []; for (@x in $recv) { if (!$body) $out.add(@x) }; $out.joinToString(\"\") }"),
            "takeWhile" => one("{ var $out = []; for (@x in $recv) { if (!$body) break; $out.add(@x) }; $out.joinToString(\"\") }"),
            "map" | "mapIndexed" | "mapNotNull" | "forEach" | "forEachIndexed" | "any" | "all" | "none" | "find" | "count" | "sumOf" | "fold" | "groupBy" | "indexOfFirst" => template(name, &Ty::Range),
            _ => None,
        },
        _ => None,
    }
}
