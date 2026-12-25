//! Ownership: who holds each value, who may change it, and when it is gone.
//! Runs after type checking and is at least as strict as Rust's borrow checker.
use crate::ast::{BinOp, Mode};
use crate::diag::{Diag, Span};
use crate::hir::*;
use std::collections::{HashMap, HashSet};

/// A variable and the fields that lead to the value in question.
#[derive(Clone, Debug)]
struct Path {
    root: LocalId,
    steps: Vec<usize>,
}

impl Path {
    fn overlaps(&self, o: &Path) -> bool {
        self.root == o.root && self.steps.iter().zip(&o.steps).all(|(a, b)| a == b)
    }
}

struct Borrow {
    path: Path,
    exclusive: bool,
    span: Span,
    why: &'static str,
}

#[derive(Clone, Default)]
struct State {
    /// What was given away: a variable, or just some field of it.
    moved: HashMap<(LocalId, Vec<usize>), Span>,
    /// Which `val a: Int` may have got its value.
    given: HashSet<LocalId>,
    dead: bool,
}

impl State {
    fn merge(&mut self, o: State) {
        if self.dead {
            *self = o;
        } else if !o.dead {
            self.moved.extend(o.moved);
            self.given.extend(o.given);
        }
    }
}

struct Owner<'a> {
    p: &'a Program,
    diags: Vec<Diag>,
    st: State,
    borrows: Vec<Borrow>,
    exits: Vec<(usize, State)>,
    /// Locals captured by each enclosing stored or passed lambda.
    captured: Vec<HashSet<LocalId>>,
    log: Vec<((LocalId, Vec<usize>), Span)>,
    mutated: HashSet<LocalId>,
    /// The result of the next expression is only looked at, never kept.
    look: bool,
    copied: Copied,
    /// Inside the constructor of a class.
    making: bool,
    watch: bool,
    /// Is a variable itself replaced, and not something in it?
    whole: bool,
    seen: Seen,
    changed: Vec<LocalId>,
    /// Variables without a value at first.
    later: HashSet<LocalId>,
    /// Inside the `init` of this class.
    begins: Option<AdtId>,
}

/// Stored values to copy, because a branch or `?:` that only gets looked at picks them.
pub type Copied = HashSet<usize>;

/// How the ownership check identifies an expression afterwards.
pub fn key(e: &HExpr) -> usize {
    e as *const HExpr as usize
}

/// What a debugger may show, by statement.
#[derive(Default)]
pub struct Seen {
    /// Given away, or being changed by the code around it.
    pub gone: HashMap<usize, HashSet<LocalId>>,
    /// Changed or given away by the statement itself.
    pub busy: HashMap<usize, HashSet<LocalId>>,
}

/// Returns the problems found, which locals are ever changed, and what to copy.
pub fn check(p: &Program) -> (Vec<Diag>, HashSet<LocalId>, Copied) {
    let o = checked(p, false);
    (o.0, o.1, o.2)
}

pub fn checked(p: &Program, watch: bool) -> (Vec<Diag>, HashSet<LocalId>, Copied, Seen) {
    let mut o = Owner {
        p,
        diags: vec![],
        st: State::default(),
        borrows: vec![],
        exits: vec![],
        captured: vec![],
        log: vec![],
        mutated: HashSet::new(),
        look: false,
        copied: HashSet::new(),
        making: true,
        watch,
        whole: false,
        seen: Seen::default(),
        changed: vec![],
        later: HashSet::new(),
        begins: None,
    };
    for a in &p.adts {
        o.st = State::default();
        // What becomes a field is still needed for the object itself.
        let kept: HashSet<LocalId> = a.variants.iter().flat_map(|v| &v.fields).filter_map(|f| f.local).collect();
        if let Some(e) = &a.up {
            o.captured.push(kept.clone());
            o.value(e);
            o.captured.pop();
        }
        for f in a.variants.iter().flat_map(|v| &v.fields) {
            if let Some(e) = &f.init {
                o.captured.push(kept.clone());
                o.value(e);
                o.captured.pop();
            }
        }
    }
    o.making = false;
    for e in &p.statics {
        o.st = State::default();
        o.value(e);
    }
    for f in &p.fns {
        if let Some(b) = &f.body {
            o.all_come(b);
            o.st = State::default();
            o.begins = match f.owner {
                crate::hir::Owner::Adt(a) if f.name == "$init" || f.name == "$begin" => Some(a),
                _ => None,
            };
            o.noted(b, |o| if f.ret == Some(Ty::Unit) && b.is_place() { o.read(b) } else { o.value(b) })
        }
    }
    (o.diags, o.mutated, o.copied, o.seen)
}

/// The shared constant that `NAMES[0].size` starts from.
fn in_static(e: &HExpr) -> bool {
    match &e.kind {
        HK::Static(_) => true,
        HK::Field(b, ..) | HK::TupleField(b, _) | HK::Index(b, _) | HK::NotNull(b) | HK::MapGet(b, _) | HK::GetOrPut(b, ..) | HK::Upcast(b) => in_static(b),
        _ => false,
    }
}

impl Owner<'_> {
    /// Remember what is there before `e`, and what it changes.
    fn noted(&mut self, e: &HExpr, f: impl FnOnce(&mut Self)) {
        if !self.watch {
            return f(self);
        }
        let gone: Vec<LocalId> = self.st.moved.keys().map(|k| k.0).chain(self.borrows.iter().filter(|b| b.exclusive).map(|b| b.path.root)).collect();
        self.seen.gone.entry(key(e)).or_default().extend(gone);
        let (a, b) = (self.log.len(), self.changed.len());
        f(self);
        let busy: Vec<LocalId> = self.log[a..].iter().map(|x| x.0.0).chain(self.changed[b..].iter().copied()).collect();
        self.seen.busy.entry(key(e)).or_default().extend(busy);
    }
    fn err(&mut self, d: Diag) {
        if !self.diags.iter().any(|o| o.span == d.span && o.code == d.code) {
            self.diags.push(d);
        }
    }
    fn name(&self, id: LocalId) -> String {
        let n = &self.p.locals[id].name;
        if n.starts_with('$') { "this value".into() } else { format!("`{n}`") }
    }
    /// The expression as the user would write it, for messages.
    fn text(&self, e: &HExpr) -> String {
        match &e.kind {
            HK::Var { id, .. } => self.p.locals[*id].name.clone(),
            HK::Field(b, a, i) => format!("{}.{}", self.text(b), self.p.adts[*a].variants[0].fields[*i].name),
            HK::TupleField(b, i) => format!("{}.{i}", self.text(b)),
            HK::Index(b, _) | HK::MapGet(b, _) => format!("{}[...]", self.text(b)),
            // Known not to be null, without `!!` in the program
            HK::NotNull(b) if b.span == e.span => self.text(b),
            HK::NotNull(b) => format!("{}!!", self.text(b)),
            _ => "value".into(),
        }
    }

    fn path(&self, e: &HExpr) -> Option<Path> {
        fn go(e: &HExpr, steps: &mut Vec<usize>, clear: &mut bool) -> Option<LocalId> {
            match &e.kind {
                HK::Var { id, narrowed } => {
                    *clear = !narrowed;
                    Some(*id)
                }
                HK::Field(b, _, i) | HK::TupleField(b, i) => {
                    let r = go(b, steps, clear)?;
                    if *clear {
                        steps.push(*i);
                    }
                    Some(r)
                }
                HK::Index(b, _) | HK::MapGet(b, _) | HK::NotNull(b) | HK::GetOrPut(b, ..) | HK::Upcast(b) => {
                    let r = go(b, steps, clear)?;
                    *clear = false;
                    Some(r)
                }
                _ => None,
            }
        }
        let mut steps = vec![];
        let root = go(e, &mut steps, &mut true)?;
        Some(Path { root, steps })
    }

    fn forget(&mut self, id: LocalId) {
        self.st.moved.retain(|k, _| k.0 != id);
    }

    /// The path of a plain field, if `e` is nothing more than that.
    fn exact(e: &HExpr) -> Option<Path> {
        match &e.kind {
            HK::Var { id, narrowed: false } => Some(Path { root: *id, steps: vec![] }),
            HK::Field(b, _, i) | HK::TupleField(b, i) => {
                let mut p = Self::exact(b)?;
                p.steps.push(*i);
                Some(p)
            }
            _ => None,
        }
    }

    fn usable(&mut self, p: &Path, span: Span) {
        let id = p.root;
        let gone = self.st.moved.iter().filter(|(k, _)| k.0 == id && k.1.iter().zip(&p.steps).all(|(a, b)| a == b));
        let gone = gone.min_by_key(|(k, at)| (k.1.len(), at.lo)).map(|(k, at)| (k.1.len() > p.steps.len(), *at));
        if let (Some((part, at)), false) = (gone, self.st.dead) {
            let n = if part { format!("a part of {}", self.name(id)) } else { self.name(id) };
            let d = if self.later.contains(&id) && at == self.p.locals[id].span {
                Diag::error("no-value", span, format!("{} might not have a value here yet", self.name(id)))
                    .note(at, "declared without a value")
                    .help("give it one on every way that leads here")
            } else if at == span {
                Diag::error("use-after-move", span, format!("{n} is given away in the first round of this loop, so it is gone in the next"))
                    .label("given away here, every round")
                    .help(format!("give away a copy instead: add `.clone()`; for a lambda, make the copy in front of it: `var mine = {}.clone()`", self.p.locals[id].name))
            } else {
                Diag::error("use-after-move", span, format!("{n} was given away, so it cannot be used here"))
                    .label("used here, but it is gone")
                    .note(at, "given away here")
                    .help(format!("if both places need it, give away a copy: `{}.clone()`", self.p.locals[id].name.trim_start_matches('$')))
            };
            self.err(d);
        }
    }

    fn conflict(&mut self, path: &Path, exclusive: bool, span: Span) {
        if self.st.dead {
            return;
        }
        let hit = self.borrows.iter().rev().find(|b| (b.exclusive || exclusive) && b.path.overlaps(path));
        if let Some(b) = hit {
            let n = self.name(path.root);
            let what = if exclusive { "changed" } else { "used" };
            let d = Diag::error("in-use", span, format!("{n} cannot be {what} here, because it is still being {}", b.why))
                .label(format!("{what} here"))
                .note(b.span, format!("being {} here", b.why))
                .help(if b.why == "looped over" {
                    "collect the changes in a new list and apply them after the loop, or loop over a `.clone()`"
                } else {
                    "finish with it first, or work on a `.clone()`"
                });
            self.err(d);
        }
    }

    fn cannot_take(&mut self, e: &HExpr, why: String, help: Option<String>) {
        let t = self.text(e);
        let d = Diag::error("borrowed", e.span, why)
            .label(format!("this would take the `{}` away from its owner", self.p.show(&e.ty)))
            .help(help.unwrap_or_else(|| if let (Ty::Nullable(_), true) = (&e.ty, t.starts_with("this.")) {
                format!("take a copy: `{0}.clone()`, or move it out and leave `null` behind: `{0}.take()`", t.trim_start_matches("this."))
            } else if t.contains('$') || t == "value" { "take a copy: add `.clone()`".into() } else { format!("take a copy: `{t}.clone()`") }));
        self.err(d);
    }

    /// Move a non-copyable stored value out of its place.
    fn take(&mut self, e: &HExpr) {
        self.read(e);
        let mut at = e;
        loop {
            match &at.kind {
                HK::Field(b, ..) | HK::TupleField(b, _) | HK::NotNull(b) => at = b,
                HK::Var { id, .. } => {
                    let l = &self.p.locals[*id];
                    let (n, t) = (self.name(*id), l.name.clone());
                    if self.captured.last().is_some_and(|c| c.contains(id)) {
                        if self.making {
                            let d = Diag::error("borrowed", e.span, format!("{n} becomes a field here, so it cannot also be given to something else"))
                                .help(format!("give away a copy: `{t}.clone()`; or, if the parent keeps it, call it by the name of the parent's field"));
                            self.err(d);
                        } else {
                            self.cannot_take(e, format!("this code may run more than once, so it cannot give {n} away"), None);
                        }
                    } else if self.p.repr(*id) != Repr::Val {
                        let help = match l.kind {
                            LocalKind::Param => Some(format!("take a copy: `{}.clone()`, or ask for the whole value with `own {t}: {}`", self.text(e), self.p.show(&l.ty))),
                            LocalKind::Loop => Some(format!("take a copy: `{}.clone()`, or empty the list with `for (own {t} in ...)`", self.text(e))),
                            LocalKind::Pattern if !t.starts_with('$') && t != "it" => Some(format!("take a copy: `{}.clone()`, or use up the value with `when (own ...)`", self.text(e))),
                            _ => None,
                        };
                        self.cannot_take(e, format!("{n} is only being looked at here, so it cannot be given away"), help);
                    } else {
                        let id = *id;
                        self.conflict(&Path { root: id, steps: vec![] }, true, e.span);
                        let key = (id, Self::exact(e).map_or(vec![], |p| p.steps));
                        self.st.moved.insert(key.clone(), e.span);
                        self.log.push((key, e.span));
                    }
                    return;
                }
                _ => {
                    self.cannot_take(e, "a value cannot be taken out of a collection like this".into(), None);
                    return;
                }
            }
        }
    }

    /// Use the value itself: copy it, or move it.
    fn value(&mut self, e: &HExpr) {
        let peek = matches!(e.kind, HK::Var { .. } | HK::Field(..) | HK::TupleField(..) | HK::Index(..) | HK::MapGet(..) | HK::NotNull(_) | HK::GetOrPut(..));
        if !peek {
            return self.eval(e);
        }
        if self.p.copyable(&e.ty) {
            self.read(e);
            if let (HK::Var { id, .. }, Ty::Fn(..)) = (&e.kind, &e.ty) {
                if self.p.repr(*id) == Repr::Ref {
                    let n = self.p.locals[*id].name.clone();
                    self.cannot_take(e, format!("the function `{n}` is only borrowed here, so it cannot be stored"), Some(format!("declare the parameter as `own {n}: {}`", self.p.show(&e.ty))));
                }
            }
        } else if e.is_place() {
            self.take(e);
        } else {
            match &e.kind {
                HK::Field(b, ..) | HK::TupleField(b, _) | HK::NotNull(b) => self.value(b),
                _ => {
                    self.read(e);
                    self.cannot_take(e, "a value cannot be taken out of a collection like this".into(), None);
                }
            }
        }
    }

    /// Work out a value that is only looked at, such as `println(a ?: b)`.
    fn peek(&mut self, e: &HExpr) {
        if e.is_place() && !self.p.copyable(&e.ty) {
            self.read(e);
            self.copied.insert(key(e));
        } else if matches!(e.kind, HK::Elvis(..) | HK::If(..) | HK::When { .. } | HK::Block(..) | HK::Bind { .. }) {
            self.look = true;
            self.eval(e);
        } else {
            self.value(e);
        }
    }

    fn result(&mut self, look: bool, e: &HExpr) {
        if look { self.peek(e) } else { self.value(e) }
    }

    /// Look at a value without taking it.
    fn read(&mut self, e: &HExpr) {
        if let Some(p) = self.path(e) {
            self.usable(&p, e.span);
        }
        self.reach(e);
    }

    fn reach(&mut self, e: &HExpr) {
        match &e.kind {
            HK::Var { .. } => {}
            HK::Field(b, ..) | HK::TupleField(b, _) | HK::NotNull(b) => self.reach(b),
            HK::Index(b, i) | HK::MapGet(b, i) => {
                self.reach(b);
                self.hold(b, false, "indexed", |o| o.read(i));
            }
            HK::GetOrPut(..) => return self.mutate(e),
            HK::Upcast(b) => return self.read(b),
            _ => return self.peek(e),
        }
        if let Some(p) = self.path(e) {
            self.conflict(&p, false, e.span);
        }
    }

    /// Is this something that `id` can point at: a part of what stays as it is while the function runs?
    fn stays(&self, id: LocalId, e: &HExpr) -> bool {
        match &e.kind {
            HK::Null => true,
            // `n = small ? n.left : n.right;`
            HK::If(_, a, Some(b)) => self.stays(id, a) && self.stays(id, b),
            HK::Block(ss, Some(e)) => ss.is_empty() && self.stays(id, e),
            _ => e.is_place() && e.ty == self.p.locals[id].ty && e.root().is_some_and(|r| r == id || self.p.steady.contains(&r) || self.p.locals[r].mode == Mode::Read && matches!(self.p.locals[r].kind, LocalKind::Param | LocalKind::This)),
        }
    }
    /// A variable that only points at what somebody else has.
    fn points(&self, id: LocalId) -> bool {
        self.p.locals[id].kind == LocalKind::Let && self.p.locals[id].mode == Mode::Read
    }
    /// Change a value in place.
    fn mutate(&mut self, e: &HExpr) {
        if in_static(e) {
            let d = Diag::error("not-changeable", e.span, "this is a constant, so it can never change")
                .help("leave out `final` there to let it change, or work on a copy: `var mine = NAME.clone()`");
            return self.err(d);
        }
        if let Some(p) = self.path(e) {
            self.usable(&p, e.span);
        }
        self.change(e);
    }

    fn change(&mut self, e: &HExpr) {
        match &e.kind {
            HK::Var { id, .. } => self.may_change(*id, e.span),
            HK::Field(b, a, i) => {
                self.change(b);
                let f = &self.p.adts[*a].variants[0].fields[*i];
                let first = f.late && self.begins == Some(f.from) && matches!(b.kind, HK::Var { .. });
                if !f.mutable && !first {
                    if f.name == "$outer" {
                        let d = Diag::error("not-changeable", e.span, "an inner object keeps a copy of the object around it, so changing that would do nothing")
                            .help("keep what both of them change in a `Shared`: `val count = Shared(0)`, and then `count.update { it + 1 }`");
                        self.err(d);
                        return;
                    }
                    let d = Diag::error("not-changeable", e.span, format!("`{}` never changes", f.name))
                        .note(f.span, "declared here")
                        .help("write `var` in front of it there, without `val` or `final`");
                    self.err(d);
                }
            }
            HK::TupleField(b, _) | HK::NotNull(b) | HK::Upcast(b) => self.change(b),
            HK::Index(b, i) | HK::MapGet(b, i) => {
                self.read(i);
                self.change(b);
            }
            HK::GetOrPut(b, k, v) => {
                self.value(k);
                self.value(v);
                self.change(b);
            }
            _ => return self.value(e),
        }
        if let Some(p) = self.path(e) {
            self.conflict(&p, true, e.span);
        }
    }

    fn may_change(&mut self, id: LocalId, span: Span) {
        self.mutated.insert(id);
        if self.watch {
            self.changed.push(id);
        }
        let l = &self.p.locals[id];
        let n = self.name(id);
        if self.captured.last().is_some_and(|c| c.contains(&id)) {
            let d = Diag::error("not-changeable", span, format!("this lambda cannot change {n}, which belongs to the code around it"))
                .help("return the new value from the lambda, or keep it in a `Shared(...)` and change it with `.with { }`");
            self.err(d);
            return;
        }
        if l.kind == LocalKind::Let && l.mode == Mode::Read && !self.whole {
            let d = Diag::error("not-changeable", span, format!("{n} only points at what somebody else has, so it cannot be changed here"))
                .note(l.span, "declared here")
                .help("to change a copy, add `.clone()` there; to change the thing itself, mark the function with `mutate` and use its full name");
            self.err(d);
            return;
        }
        if l.name.starts_with("$is") && !self.whole {
            self.err(Diag::error("not-changeable", span, "this is a copy of what `instanceof` looked at, so changing it would do nothing").note(l.span, "the copy").help("put `instanceof` first in an `if`, or look at a variable with it"));
            return;
        }
        if l.mutable {
            return;
        }
        let ty = self.p.show(&l.ty);
        let d = Diag::error("not-changeable", span, format!("{n} cannot be changed here"));
        let d = match l.kind {
            LocalKind::Let => d.note(l.span, "declared with `val` or `final`, which means it never changes").help(format!("declare it with `var {}`, or without `final`", l.name)),
            LocalKind::This => Diag::error("not-changeable", span, "this function changes its object, but does not say so")
                .note(l.span, "this function only promises to read")
                .help("mark it with `mutate`: `mutate function ...`, or `mutate void ...` if the type is in front"),
            LocalKind::Param => d.note(l.span, "the function only borrows this to read it").help(format!("ask to change the caller's value with `mutate {}: {ty}`", l.name)),
            LocalKind::Loop => d.help(format!("write `for (mutate {} in ...)` to change the items", l.name)),
            LocalKind::Pattern => d.help("write `when (mutate ...)` to change the parts"),
            LocalKind::LambdaParam => d.help("lambda parameters are read-only"),
        };
        self.err(d);
    }

    /// Run `f` while `e` is borrowed.
    fn hold(&mut self, e: &HExpr, exclusive: bool, why: &'static str, f: impl FnOnce(&mut Self)) {
        let Some(path) = self.path(e) else { return f(self) };
        self.borrows.push(Borrow { path, exclusive, span: e.span, why });
        f(self);
        self.borrows.pop();
    }

    fn lambda(&mut self, params: &[LocalId], body: &HExpr, stored: bool, keeps: bool, span: Span) -> Vec<LocalId> {
        let vars = free_vars(params, body);
        for v in &vars {
            let e = HExpr { kind: HK::Var { id: *v, narrowed: false }, ty: self.p.locals[*v].ty.clone(), span };
            // Functions can use their object, so a lambda gets a copy of it.
            let l = &self.p.locals[*v];
            let copies = (keeps || l.name == "this") && !matches!(l.ty, Ty::Fn(..)) && (keeps || self.p.repr(*v) == Repr::Ref);
            if stored && !copies { self.value(&e) } else { self.read(&e) }
        }
        let after = self.st.clone();
        for v in &vars {
            self.forget(*v);
        }
        self.captured.push(vars.iter().copied().collect());
        // A stored lambda owns its captures, so outside borrows do not matter.
        let held = if stored { std::mem::take(&mut self.borrows) } else { vec![] };
        self.noted(body, |o| o.value(body));
        if stored {
            self.borrows = held;
        }
        self.captured.pop();
        self.st = after;
        vars
    }

    fn branches(&mut self, runs: Vec<Box<dyn FnOnce(&mut Self) + '_>>) {
        let start = self.st.clone();
        let mut end = State { dead: true, ..State::default() };
        for r in runs {
            self.st = start.clone();
            r(self);
            end.merge(std::mem::take(&mut self.st));
        }
        self.st = end;
    }

    /// These names start again with a new value, as they do in every round of a loop.
    fn fresh(&mut self, ids: &[LocalId]) {
        for id in ids {
            self.forget(*id);
        }
    }

    fn each(&mut self, id: usize, ids: &[LocalId], body: &HExpr) {
        self.looped(id, false, |o| {
            o.fresh(ids);
            o.value(body);
        });
    }

    fn looped(&mut self, id: usize, forever: bool, mut round: impl FnMut(&mut Self)) {
        let start = self.st.clone();
        self.exits.push((id, State { dead: true, ..State::default() }));
        round(self);
        // Second round: anything moved in the first is now gone.
        self.st.merge(start.clone());
        round(self);
        let exits = self.exits.pop().unwrap().1;
        if forever {
            self.st = exits;
        } else {
            self.st.merge(start);
            self.st.merge(exits);
        }
    }

    fn args(&mut self, args: &[HArg]) {
        for a in args.iter() {
            let by_value = a.mode == AMode::Own || !(a.e.is_place() || matches!(a.e.kind, HK::Lambda { .. } | HK::Upcast(_)));
            if !by_value {
                continue;
            }
            if matches!(a.mode, AMode::Mut | AMode::FullMut) && in_static(&a.e) {
                self.mutate(&a.e);
            } else if a.mode == AMode::Own {
                if a.needs_own && a.e.is_place() && !self.p.copyable(&a.e.ty) {
                    let t = self.text(&a.e);
                    let d = Diag::error("needs-own", a.e.span, format!("this function keeps `{t}` for good, so the call has to say so"))
                        .help(format!("write `own {t}` to give it away, or pass a copy: `{t}.clone()`"));
                    self.err(d);
                }
                self.value(&a.e);
            } else {
                self.read(&a.e);
            }
        }
        let mut used: Vec<(Vec<Path>, bool, Span)> = vec![];
        for a in args.iter().filter(|a| a.mode != AMode::Own) {
            let exclusive = matches!(a.mode, AMode::Mut | AMode::FullMut);
            let paths = if let HK::Lambda { params, body, .. } = &a.e.kind {
                let vars = self.lambda(params, body, false, false, a.e.span);
                vars.into_iter().map(|root| Path { root, steps: vec![] }).collect()
            } else if a.e.is_place() || matches!(a.e.kind, HK::Upcast(_)) {
                if exclusive {
                    self.mutate(&a.e);
                    if let (Ty::Iface(..), HK::Var { id, .. }, AMode::FullMut) = (&a.e.ty, &a.e.kind, a.mode) {
                        if self.p.repr(*id) == Repr::Mut {
                            let d = Diag::error("borrowed", a.e.span, "a borrowed interface value cannot be passed to a generic `mutate` parameter");
                            self.err(d);
                        }
                    }
                } else {
                    self.read(&a.e);
                    if self.p.copyable(&a.e.ty) {
                        continue;
                    }
                }
                self.path(&a.e).into_iter().collect()
            } else {
                continue;
            };
            used.push((paths, exclusive, a.e.span));
        }
        for (i, (ps, x, span)) in used.iter().enumerate() {
            for (qs, y, other) in &used[..i] {
                if (*x || *y) && ps.iter().any(|p| qs.iter().any(|q| p.overlaps(q))) {
                    let n = self.name(ps[0].root);
                    let d = Diag::error("in-use", *span, format!("{n} is used twice in this call while the call is changing it"))
                        .label("used again here")
                        .note(*other, "first used here")
                        .help("pass a copy for one of them: `.clone()`");
                    self.err(d);
                }
            }
        }
    }

    /// Everything that is not simply a stored value.
    /// `map[return]`: the value that is needed here never comes.
    fn comes(&mut self, e: &HExpr) {
        if e.ty == Ty::Never {
            self.err(Diag::error("no-value", e.span, "nothing comes out of this, so there is no value to go on with").help("write it as a line of its own"));
        }
    }
    fn all_come(&mut self, e: &HExpr) {
        let uses = match &e.kind {
            HK::Bin(op, ..) => !matches!(op, BinOp::And | BinOp::Or),
            HK::Template(_) | HK::Neg(_) | HK::Not(_) | HK::NotNull(_) | HK::Index(..) | HK::MapGet(..) | HK::GetOrPut(..) | HK::Range(..) => true,
            HK::List(_) | HK::MapLit(_) | HK::Tuple(_) | HK::Call { .. } | HK::CallVal(..) | HK::New { .. } | HK::Copy { .. } => true,
            HK::Block(all, _) => {
                for s in all {
                    if let HStmt::Assign { op: Some(_), value, .. } = s {
                        self.comes(value);
                    }
                }
                false
            }
            _ => false,
        };
        e.kids(&mut |k| {
            if uses {
                self.comes(k);
            }
            self.all_come(k);
        });
    }

    fn eval(&mut self, e: &HExpr) {
        let look = std::mem::take(&mut self.look);
        match &e.kind {
            HK::Lambda { params, body, keeps } => {
                self.lambda(params, body, true, *keeps, e.span);
            }
            HK::Bin(BinOp::And | BinOp::Or, a, b) => {
                self.value(a);
                let before = self.st.clone();
                self.value(b);
                self.st.merge(before);
            }
            HK::Bin(_, a, b) => {
                self.read(a);
                self.read(b);
            }
            HK::Template(ps) => ps.iter().for_each(|p| {
                if let TPart::Code(e) = p {
                    self.read(e)
                }
            }),
            HK::Is(a, _) => self.read(a),
            HK::Elvis(a, b) => {
                self.result(look, a);
                let before = self.st.clone();
                self.result(look, b);
                self.st.merge(before);
            }
            HK::Call { args, .. } => self.args(args),
            HK::CallVal(f, args) => {
                self.read(f);
                args.iter().for_each(|a| self.read(a));
            }
            HK::Copy { base, sets, .. } => {
                sets.iter().for_each(|(_, e)| self.value(e));
                self.read(base);
            }
            HK::Bind { id, mode, recv, body, .. } => {
                let lock = matches!(recv.ty, Ty::Handle(Handle::Shared, _)) && *mode == Mode::Mut && self.p.locals[*id].ty != recv.ty;
                if lock {
                    self.read(recv);
                    return self.value(body);
                }
                let held = self.p.repr(*id) != Repr::Val;
                match mode {
                    Mode::Own => self.value(recv),
                    Mode::Read => self.read(recv),
                    Mode::Mut => self.mutate(recv),
                }
                self.fresh(&[*id]);
                let before = self.st.clone();
                if held {
                    self.hold(recv, *mode == Mode::Mut, "used", |o| o.result(look, body));
                } else {
                    self.value(body);
                }
                self.st.merge(before);
            }
            HK::If(c, t, f) => {
                self.value(c);
                self.branches(vec![
                    Box::new(|o| o.noted(t, |o| o.result(look, t))),
                    Box::new(|o| {
                        if let Some(f) = f {
                            o.noted(f, |o| o.result(look, f))
                        }
                    }),
                ]);
            }
            HK::When { mode, subject, arms } => {
                match mode {
                    Mode::Own => self.value(subject),
                    Mode::Read => self.read(subject),
                    Mode::Mut => self.mutate(subject),
                }
                let runs = arms
                    .iter()
                    .map(|a| {
                        let mut ids = vec![];
                        a.pats.iter().for_each(|p| p.binds(&mut ids));
                        let held = ids.iter().any(|i| self.p.repr(*i) != Repr::Val);
                        let run: Box<dyn FnOnce(&mut Self)> = Box::new(move |o: &mut Self| {
                            let go = |o: &mut Self| {
                                o.fresh(&ids);
                                if let Some(g) = &a.guard {
                                    o.value(g);
                                }
                                o.noted(&a.body, |o| o.result(look, &a.body));
                            };
                            if held { o.hold(subject, *mode == Mode::Mut, "matched on", go) } else { go(o) }
                        });
                        run
                    })
                    .collect();
                self.branches(runs);
            }
            HK::Block(ss, tail) => {
                for s in ss {
                    self.stmt(s);
                }
                if let Some(t) = tail {
                    // Something made in this block can simply be handed over.
                    let made = |id| ss.iter().any(|s| matches!(s, HStmt::Let(i, _) if *i == id));
                    let peek = look && !t.root().is_some_and(made);
                    self.noted(t, |o| if peek { o.peek(t) } else if t.ty == Ty::Unit && t.is_place() { o.read(t) } else { o.value(t) });
                }
            }
            HK::TryCatch { body, catches } => {
                let before = self.st.clone();
                let mark = self.log.len();
                self.value(body);
                let ok = std::mem::replace(&mut self.st, before);
                let lost = self.log[mark..].to_vec();
                self.st.moved.extend(lost);
                self.st.given.extend(ok.given.iter().copied());
                let failed = std::mem::replace(&mut self.st, ok);
                for c in catches {
                    let done = std::mem::replace(&mut self.st, failed.clone());
                    self.fresh(&[c.var]);
                    self.value(&c.handler);
                    self.st.merge(done);
                }
            }
            HK::Throw(x, _) => {
                self.value(x);
                self.st.dead = true;
            }
            HK::Return(x) => {
                if let Some(x) = x {
                    self.value(x);
                }
                self.st.dead = true;
            }
            HK::Break(id) | HK::Continue(id) => {
                let st = self.st.clone();
                if let Some(x) = self.exits.iter_mut().rfind(|x| x.0 == *id) {
                    x.1.merge(st);
                }
                self.st.dead = true;
            }
            _ => e.kids(&mut |k| self.value(k)),
        }
        if e.ty == Ty::Never {
            self.st.dead = true;
        }
    }

    fn stmt(&mut self, s: &HStmt) {
        self.noted(first(s), |o| o.stmt_of(s));
    }

    fn stmt_of(&mut self, s: &HStmt) {
        match s {
            HStmt::Let(id, e) if matches!(e.kind, HK::Later) => {
                self.later.insert(*id);
                self.st.given.remove(id);
                self.st.moved.insert((*id, vec![]), self.p.locals[*id].span);
            }
            HStmt::Let(id, e) => {
                if self.points(*id) { self.read(e) } else { self.value(e) }
                self.fresh(&[*id]);
            }
            HStmt::LetTuple(ids, e) => {
                self.value(e);
                self.fresh(ids);
            }
            HStmt::Expr(e) => {
                if e.is_place() { self.read(e) } else { self.value(e) }
            }
            HStmt::Assign { target, op, value, span } => {
                let cursor = match &target.kind {
                    HK::Var { id, .. } if self.points(*id) => Some(*id),
                    _ => None,
                };
                match cursor {
                    Some(_) if matches!(value.kind, HK::Null) => {}
                    Some(id) => {
                        let stays = self.stays(id, value);
                        if stays {
                            self.read(value);
                        } else {
                            let n = self.p.locals[id].name.clone();
                            let d = Diag::error("borrowed", value.span, format!("`{n}` only points at something that stays where it is, so it cannot hold this")).note(self.p.locals[id].span, "declared here").help(format!("let `{n}` start with a copy of its own: add `.clone()` where it is declared"));
                            self.err(d);
                        }
                    }
                    None => self.value(value),
                }
                // `final List<Integer> xs` stays the same list.
                let at = match &target.kind {
                    HK::Var { id, .. } => Some((self.p.locals[*id].span, self.p.locals[*id].name.clone(), self.later.contains(id))),
                    HK::Field(b, a, i) => {
                        let f = &self.p.adts[*a].variants[0].fields[*i];
                        Some((f.span, f.name.clone(), f.late && self.begins == Some(f.from) && matches!(b.kind, HK::Var { .. })))
                    }
                    _ => None,
                };
                if let Some((at, n, first)) = at {
                    if self.p.finals.contains(&at) && !first {
                        let d = Diag::error("not-changeable", target.span, format!("`{n}` is `final`, so it stays the same one"))
                            .note(at, "declared here")
                            .help(format!("change what is in it, as in `{n}.add(...)`, or leave out `final`"));
                        self.err(d);
                    }
                }
                if let (HK::Var { id, .. }, None) = (&target.kind, op) {
                    let first = self.later.contains(id) && !self.p.locals[*id].mutable && !self.captured.last().is_some_and(|c| c.contains(id));
                    if !first {
                        self.whole = true;
                        self.may_change(*id, target.span);
                        self.whole = false;
                    } else if !self.st.given.insert(*id) && !self.st.dead {
                        let n = &self.p.locals[*id];
                        let d = Diag::error("not-changeable", target.span, format!("`{}` may already have a value here", n.name))
                            .note(n.span, "declared with `val`, which means it never changes")
                            .help(format!("declare it with `var {}`, if it gets several values", n.name));
                        self.err(d);
                    }
                    self.conflict(&Path { root: *id, steps: vec![] }, true, *span);
                    self.forget(*id);
                    let family = matches!(target.ty, Ty::Adt(a, _) if self.p.extended(a));
                    if (family || target.ty.dynamic()) && self.p.repr(*id) == Repr::Mut {
                        let d = Diag::error("not-changeable", *span, if family { "this may really be one of the child classes, so it cannot be replaced by another object" } else { "a borrowed interface or function value cannot be replaced" })
                            .help("change its fields, or return the new value instead");
                        self.err(d);
                    }
                } else {
                    // A field that was given away can be filled in again.
                    if let (Some(p), None) = (Self::exact(target), op) {
                        self.st.moved.retain(|k, _| k.0 != p.root || !k.1.starts_with(&p.steps));
                    }
                    self.mutate(target);
                }
            }
            HStmt::While { id, cond, body } => {
                self.looped(*id, matches!(cond.kind, HK::Bool(true)), |o| {
                    o.value(cond);
                    let done = o.st.clone();
                    if let Some(x) = o.exits.last_mut() {
                        if !matches!(cond.kind, HK::Bool(true)) {
                            x.1.merge(done);
                        }
                    }
                    o.value(body);
                });
            }
            HStmt::For { id, ids, mode, iter, body, .. } => {
                let held = !self.p.copyable(&iter.ty) && *mode != Mode::Own;
                match mode {
                    Mode::Own => self.value(iter),
                    Mode::Read if held => self.read(iter),
                    Mode::Read => self.value(iter),
                    Mode::Mut => self.mutate(iter),
                }
                if held {
                    let exclusive = *mode == Mode::Mut;
                    self.hold(iter, exclusive, "looped over", |o| o.each(*id, ids, body));
                } else {
                    self.each(*id, ids, body);
                }
            }
        }
    }
}

/// The expression that stands for a whole statement.
pub fn first(s: &HStmt) -> &HExpr {
    match s {
        HStmt::Let(_, e) | HStmt::LetTuple(_, e) | HStmt::Expr(e) | HStmt::Assign { value: e, .. } | HStmt::While { cond: e, .. } | HStmt::For { iter: e, .. } => e,
    }
}

/// Outer variables a lambda mentions.
pub fn free_vars(params: &[LocalId], body: &HExpr) -> Vec<LocalId> {
    fn declared(e: &HExpr, out: &mut HashSet<LocalId>) {
        match &e.kind {
            HK::Block(ss, _) => ss.iter().for_each(|s| match s {
                HStmt::Let(id, _) => drop(out.insert(*id)),
                HStmt::LetTuple(ids, _) | HStmt::For { ids, .. } => out.extend(ids),
                _ => {}
            }),
            HK::Bind { id, .. } => drop(out.insert(*id)),
            HK::TryCatch { catches, .. } => out.extend(catches.iter().map(|c| c.var)),
            HK::Lambda { params, .. } => out.extend(params),
            HK::When { arms, .. } => arms.iter().flat_map(|a| &a.pats).for_each(|p| {
                let mut v = vec![];
                p.binds(&mut v);
                out.extend(v);
            }),
            _ => {}
        }
        e.kids(&mut |k| declared(k, out));
    }
    let mut own: HashSet<LocalId> = params.iter().copied().collect();
    declared(body, &mut own);
    let mut vars = vec![];
    body.vars(&mut vars);
    vars.retain(|v| !own.contains(v));
    vars.sort();
    vars.dedup();
    vars
}
