//! `when` patterns: checking them, and proving that they cover every case.
use crate::ast::{self, Mode, PK};
use crate::check::{Cx, Decl, Sym, an, some};
use crate::diag::{Diag, Span, suggest};
use crate::hir::*;

impl Cx {
    fn wild(&mut self, d: Diag) -> HPat {
        self.err(d);
        HPat::Wild
    }

    pub fn pattern(&mut self, p: &ast::Pattern, ty: &Ty, mode: Mode, null_done: bool) -> HPat {
        let ty = self.shallow(ty);
        let binds = |n: &str| n.starts_with(|c: char| c.is_lowercase() || c == '_' || c == '$');
        if let PK::Name(path, _) = &p.kind {
            if path.last().is_some_and(|n| self.hole(&n.s)) {
                self.offer_cases(&ty);
                return HPat::Wild;
            }
        }
        if matches!(ty, Ty::Error) {
            // Still declare the names, so the arm body has them.
            if let PK::Name(path, args) = &p.kind {
                if let (1, None, true) = (path.len(), args, binds(&path[0].s)) {
                    self.local(&path[0].s, Ty::Error, p.span, LocalKind::Pattern, mode, true);
                }
                for a in args.iter().flatten() {
                    self.pattern(a, &Ty::Error, mode, false);
                }
            }
            return HPat::Wild;
        }
        if let Ty::Nullable(inner) = &ty {
            return match &p.kind {
                PK::Wild => HPat::Wild,
                PK::Null => HPat::Null,
                PK::Name(path, None) if path.len() == 1 && binds(&path[0].s) && !null_done => {
                    HPat::Bind(self.local(&path[0].s, ty.clone(), p.span, LocalKind::Pattern, mode, mode != Mode::Read))
                }
                _ => HPat::Some(Box::new(self.pattern(p, inner, mode, false))),
            };
        }
        let shown = self.show(&ty);
        match &p.kind {
            PK::Wild | PK::Cond(_) => HPat::Wild,
            PK::Null => self.wild(Diag::error("pattern", p.span, format!("`{shown}` can never be null"))),
            PK::Name(path, None) if path.len() == 1 && binds(&path[0].s) => {
                HPat::Bind(self.local(&path[0].s, ty, p.span, LocalKind::Pattern, mode, mode != Mode::Read))
            }
            PK::Name(path, args) => self.named(path, args.as_deref(), &ty, mode, p.span),
            PK::Typed(t, name) => {
                let t = self.ty(t);
                let was = self.lookup(&name.s);
                let sub = if name.s == "_" {
                    HPat::Wild
                } else {
                    HPat::Bind(self.local(&name.s, t.clone(), name.span, LocalKind::Pattern, mode, mode != Mode::Read))
                };
                if let (HPat::Bind(id), Some(was), Some(m)) = (&sub, was, &mut self.marks) {
                    m.same.insert(*id, was);
                }
                if let (HPat::Bind(id), Some(was), Ty::Iface(..)) = (&sub, was, &t) {
                    self.also.insert(*id, was);
                }
                match (&ty, &t) {
                    (_, Ty::Error) => sub,
                    (Ty::Iface(..) | Ty::Adt(..), Ty::Iface(i, args)) if self.implements(&ty, *i).as_ref() != Some(args) => {
                        if self.asks(&ty, &t, p.span) { HPat::Down(t, Box::new(sub)) } else { HPat::Wild }
                    }
                    (Ty::Adt(..), Ty::Iface(..)) => HPat::Wild,
                    (Ty::Iface(i, _), Ty::Adt(..)) if self.implements(&t, *i).is_some() => HPat::Down(t, Box::new(sub)),
                    (Ty::Adt(a, xs), Ty::Adt(b, ys)) if a != b && self.p.descends(*b, *a) && *xs == self.p.up_args(*b, ys, *a) => HPat::Down(t, Box::new(sub)),
                    (Ty::Adt(a, xs), Ty::Adt(b, ys)) if self.p.descends(*a, *b) && self.p.up_args(*a, xs, *b) == *ys => sub,
                    _ if self.probe(&t, &ty) => sub,
                    _ => {
                        let d = Diag::error("pattern", p.span, format!("{} can never be {}", an(&shown), an(&self.show(&t))));
                        self.wild(d)
                    }
                }
            }
            PK::Tuple(ps) => match &ty {
                // `(x, y)` also takes a data class apart.
                Ty::Adt(a, args) if self.p.adts[*a].data && !self.p.adts[*a].is_enum && self.p.adts[*a].variants[0].fields.len() == ps.len() => {
                    let ts: Vec<Ty> = (0..ps.len()).map(|i| self.p.field_ty(*a, args, 0, i)).collect();
                    HPat::Variant(*a, 0, ps.iter().zip(ts).map(|(p, t)| self.pattern(p, &t, mode, false)).collect())
                }
                Ty::Tuple(ts) if ts.len() == ps.len() => {
                    HPat::Tuple(ps.iter().zip(ts).map(|(p, t)| self.pattern(p, t, mode, false)).collect())
                }
                _ => self.wild(Diag::error("pattern", p.span, format!("this pattern has {} parts, but the value is `{shown}`", ps.len()))),
            },
            PK::Lit(e) => {
                let h = self.check(e, &ty);
                if !matches!(h.kind, HK::Int(_) | HK::Float(_) | HK::Str(_) | HK::Char(_) | HK::Bool(_)) && !matches!(h.ty, Ty::Error) {
                    let several = matches!(e.kind, ast::EK::Binary(ast::BinOp::BitOr, ..));
                    let help = if several { "several cases share one answer with a comma: `1, 2 -> ...`" } else { "use a guard: `x if x == limit -> ...`" };
                    return self.wild(Diag::error("pattern", p.span, "a pattern must be a fixed value").help(help));
                }
                HPat::Lit(h)
            }
            PK::Range(a, b, incl) => {
                let (a, b) = (self.check(a, &ty), self.check(b, &ty));
                if !matches!(ty, Ty::Int | Ty::Char | Ty::Float) {
                    return self.wild(Diag::error("pattern", p.span, format!("`{shown}` values have no ranges")));
                }
                HPat::Range(a, b, *incl)
            }
        }
    }

    fn named(&mut self, path: &[ast::Name], args: Option<&[ast::Pattern]>, ty: &Ty, mode: Mode, span: Span) -> HPat {
        let last = path.last().unwrap();
        // The class or constant with this name, and the name without what is around it.
        let full = path.iter().map(|n| n.s.as_str()).collect::<Vec<_>>().join(".");
        let named = self.decl(&full, last.span).or_else(|| if path.len() > 1 { self.dotted(&full, last.span).filter(|d| !matches!(d, Decl::Adt(a) if self.p.adts[*a].is_enum)) } else { None });
        let short = |s: &str| s.rsplit('.').next().unwrap().to_string();
        let last = &ast::Name { s: short(&last.s), span: last.span };
        // A class behind an interface: `Circle(r) -> ...`
        let mut ty = ty.clone();
        let mut down = false;
        if let Ty::Iface(i, _) = ty {
            if let Some(Decl::Adt(a)) = named {
                let args = (0..self.p.adts[a].tparams.len()).map(|_| self.fresh()).collect();
                let t = Ty::Adt(a, args);
                if self.implements(&t, i).is_some() {
                    (ty, down) = (t, true);
                }
            }
        }
        // A child class: `Dog(name, breed) -> ...`
        if let Ty::Adt(p, _) = &ty {
            if self.p.extended(*p) {
                if let Some(Decl::Adt(a)) = named {
                    if a != *p && self.p.descends(a, *p) {
                        let n = self.p.adts[a].tparams.len();
                        let own: Vec<Ty> = (0..n).map(|_| self.fresh()).collect();
                        if self.unify(&Ty::Adt(*p, self.p.up_args(a, &own, *p)), &ty) {
                            (ty, down) = (Ty::Adt(a, own), true);
                        }
                    }
                }
            }
        }
        if let Ty::Adt(id, targs) = &ty {
            let adt = &self.p.adts[*id];
            let vi = if adt.is_enum {
                let qualified = path.len() == 1 || short(&path[path.len() - 2].s) == adt.name;
                adt.variants.iter().position(|v| v.name == last.s).filter(|_| qualified)
            } else {
                (adt.name == last.s).then_some(0)
            };
            if let Some(vi) = vi {
                let sym = if adt.is_enum { Sym::Variant(*id, vi) } else { Sym::Adt(*id) };
                self.refer(last.span, sym);
                let adt = &self.p.adts[*id];
                let v = &adt.variants[vi];
                let n = v.fields.len();
                let subs = match args {
                    None => vec![HPat::Wild; n],
                    Some(ps) if ps.len() == n => {
                        let ts: Vec<Ty> = (0..n).map(|i| self.p.field_ty(*id, targs, vi, i)).collect();
                        ps.iter().zip(ts).map(|(p, t)| self.pattern(p, &t, mode, false)).collect()
                    }
                    Some(ps) => {
                        let names = v.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
                        let d = Diag::error("pattern", span, format!("`{}` holds {}, but the pattern has {}", last.s, some(n, "value"), ps.len()))
                            .help(format!("write `{}({names})`; use `_` for parts you do not need", last.s));
                        return self.wild(d);
                    }
                };
                let pat = HPat::Variant(*id, vi, subs);
                return if down { HPat::Down(ty, Box::new(pat)) } else { pat };
            }
        }
        if let (None, Some(Decl::Global(g))) = (args, named) {
            let h = self.global(g, span);
            return HPat::Lit(self.coerce(h, &ty));
        }
        let mut d = Diag::error("pattern", span, format!("`{}` is not one of the cases of `{}`", last.s, self.show(&ty)));
        if let Ty::Adt(id, _) = &ty {
            if let Some(s) = suggest(&last.s, self.p.adts[*id].variants.iter().map(|v| v.name.as_str())) {
                d = d.help(format!("did you mean `{s}`?"));
            }
        }
        self.wild(d)
    }

    pub fn exhaustive(&mut self, ty: &Ty, arms: &[HArm], span: Span) {
        if matches!(self.shallow(ty), Ty::Error) || self.diags.iter().any(|d| d.code == "pattern") {
            return;
        }
        let mut rows: Vec<Vec<&HPat>> = vec![];
        let mut covered = false;
        let mut late = vec![];
        for a in arms {
            if covered {
                late.push(a.span);
            }
            if a.guard.is_none() {
                rows.extend(a.pats.iter().map(|p| vec![p]));
                covered = covered || self.missing(&rows, &[ty.clone()]).is_none();
            }
        }
        // A number, character or text that an earlier case already caught.
        let mut seen: Vec<&HPat> = vec![];
        for a in arms {
            if a.pats.iter().all(|p| seen.iter().any(|s| within(p, s))) && !late.contains(&a.span) {
                self.err(Diag::warning("unreachable", a.span, "this case can never be reached; an earlier one covers it"));
            }
            if a.guard.is_none() {
                seen.extend(&a.pats);
            }
        }
        for s in late {
            self.err(Diag::warning("unreachable", s, "this case can never be reached; the ones above cover everything"));
        }
        if !covered {
            let w = self.missing(&rows, &[ty.clone()]).unwrap().remove(0);
            let d = if w == "_" {
                Diag::error("missing-case", span, "this `when` does not cover every value").help("add an `else -> ...` case")
            } else {
                Diag::error("missing-case", span, format!("this `when` does not handle `{w}`")).help(format!("add `{w} -> ...`, or an `else -> ...` case"))
            };
            // Underline just the `when` keyword; the body can be long.
            self.err(Diag { span: Span { hi: span.lo + 4, ..span }, ..d });
        }
    }

    /// Find a value no row matches, described as one pattern per column.
    fn missing(&self, rows: &[Vec<&HPat>], tys: &[Ty]) -> Option<Vec<String>> {
        let Some(first) = tys.first() else {
            return if rows.is_empty() { Some(vec![]) } else { None };
        };
        let ty = self.shallow(first);
        // Every way to build a value of this type: name and part types.
        let ctors: Vec<(String, Vec<Ty>)> = match &ty {
            Ty::Nullable(t) => vec![("null".into(), vec![]), ("?".into(), vec![(**t).clone()])],
            Ty::Bool => vec![("true".into(), vec![]), ("false".into(), vec![])],
            Ty::Tuple(ts) => vec![(String::new(), ts.clone())],
            Ty::Adt(id, args) => (0..self.p.adts[*id].variants.len())
                .map(|v| {
                    let d = &self.p.adts[*id].variants[v];
                    (d.name.clone(), (0..d.fields.len()).map(|f| self.p.field_ty(*id, args, v, f)).collect())
                })
                .collect(),
            _ => vec![],
        };
        if let Some(cases) = self.p.cases(&ty).filter(|_| !rows.iter().all(|r| matches!(r[0], HPat::Wild | HPat::Bind(_)))) {
            return self.missing_class(cases, rows, &tys[1..]);
        }
        // Which child class it is stays open.
        let ctors = if rows.iter().any(|r| matches!(r[0], HPat::Down(..))) { vec![] } else { ctors };
        let is_wild = |p: &HPat| matches!(p, HPat::Wild | HPat::Bind(_));
        if ctors.is_empty() || rows.iter().all(|r| is_wild(r[0])) {
            let rest: Vec<Vec<&HPat>> = rows.iter().filter(|r| is_wild(r[0])).map(|r| r[1..].to_vec()).collect();
            let mut w = self.missing(&rest, &tys[1..])?;
            w.insert(0, "_".into());
            return Some(w);
        }
        let wild = &HPat::Wild;
        for (i, (name, fields)) in ctors.iter().enumerate() {
            let sub: Vec<Vec<&HPat>> = rows
                .iter()
                .filter_map(|r| {
                    let mut head: Vec<&HPat> = match r[0] {
                        p if is_wild(p) => vec![wild; fields.len()],
                        HPat::Null if i == 0 => vec![],
                        HPat::Some(p) if i == 1 => vec![p],
                        HPat::Lit(HExpr { kind: HK::Bool(b), .. }) if *b == (i == 0) => vec![],
                        HPat::Tuple(ps) => ps.iter().collect(),
                        HPat::Variant(_, v, ps) if *v == i => ps.iter().collect(),
                        _ => return None,
                    };
                    head.extend(&r[1..]);
                    Some(head)
                })
                .collect();
            let all: Vec<Ty> = fields.iter().chain(&tys[1..]).cloned().collect();
            if let Some(mut w) = self.missing(&sub, &all) {
                let rest = w.split_off(fields.len());
                let shown = match &ty {
                    Ty::Nullable(_) if i == 1 => w.pop().unwrap(),
                    _ if fields.is_empty() => name.clone(),
                    _ => format!("{name}({})", w.join(", ")),
                };
                let mut out = vec![shown];
                out.extend(rest);
                return Some(out);
            }
        }
        None
    }
}

impl Cx {
    /// `missing` for a sealed class or interface: look at each class it can be.
    fn missing_class(&self, cases: Vec<(AdtId, Vec<Ty>)>, rows: &[Vec<&HPat>], rest: &[Ty]) -> Option<Vec<String>> {
        let wild = &HPat::Wild;
        for (c, args) in cases {
            let d = &self.p.adts[c];
            let n = d.variants[0].fields.len();
            let sub: Vec<Vec<&HPat>> = rows
                .iter()
                .filter_map(|r| {
                    let mut p = r[0];
                    while let HPat::Down(t, inner) = p {
                        let fits = match t {
                            Ty::Adt(a, _) => self.p.descends(c, *a),
                            Ty::Iface(i, _) => d.ifaces.iter().any(|x| x.0 == *i),
                            _ => false,
                        };
                        if !fits {
                            return None;
                        }
                        p = inner;
                    }
                    let mut head: Vec<&HPat> = match p {
                        HPat::Variant(_, _, ps) => ps.iter().collect(),
                        _ => vec![],
                    };
                    // A child has the fields of its parent first.
                    head.resize(n, wild);
                    head.extend(&r[1..]);
                    Some(head)
                })
                .collect();
            let fields = (0..n).map(|f| if args.contains(&Ty::Error) { Ty::Error } else { self.p.field_ty(c, &args, 0, f) });
            let all: Vec<Ty> = fields.chain(rest.iter().cloned()).collect();
            if let Some(mut w) = self.missing(&sub, &all) {
                let more = w.split_off(n);
                let shown = if w.iter().all(|x| x == "_") { d.name.clone() } else { format!("{}({})", d.name, w.join(", ")) };
                let mut out = vec![shown];
                out.extend(more);
                return Some(out);
            }
        }
        None
    }
}

/// Is every value that `p` matches also matched by `q`? Only looks at fixed values.
fn within(p: &HPat, q: &HPat) -> bool {
    fn ends(p: &HPat) -> Option<(i64, i64)> {
        let n = |e: &HExpr| match e.kind {
            HK::Int(n) => Some(n),
            HK::Char(c) => Some(c as i64),
            _ => None,
        };
        match p {
            HPat::Lit(e) => Some((n(e)?, n(e)?)),
            HPat::Range(a, b, incl) => Some((n(a)?, n(b)? - !incl as i64)),
            _ => None,
        }
    }
    match (p, q) {
        (HPat::Some(p), HPat::Some(q)) => within(p, q),
        (HPat::Lit(HExpr { kind: HK::Str(a), .. }), HPat::Lit(HExpr { kind: HK::Str(b), .. })) => a == b,
        _ => matches!((ends(p), ends(q)), (Some((a, b)), Some((c, d))) if c <= a && b <= d),
    }
}
