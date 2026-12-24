//! The part between Xoco and libraries in C and C++: a header for them, and Rust code that calls them.
use crate::ast::Mode;
use crate::hir::*;
use crate::library::Kind;
use crate::natives::native_name;
use std::fmt::Write;

/// One value on its way to C.
struct Way {
    /// How the header writes it.
    c: String,
    /// The types that `extern "C"` sees.
    raw: Vec<String>,
    /// What the Rust function takes, what it prepares, and what it hands over.
    takes: String,
    before: String,
    gives: Vec<String>,
    /// For C++: the nicer type, and how to make it.
    cpp: String,
    made: String,
}

pub struct Half<'a> {
    pub p: &'a Program,
    pub file: u16,
    pub name: String,
    pub kind: Kind,
}

fn number(t: &Ty) -> Option<(&'static str, &'static str, &'static str)> {
    // C, C++, Rust
    Some(match t {
        Ty::Int => ("int64_t", "int64_t", "i64"),
        Ty::Float => ("double", "double", "f64"),
        Ty::Bool => ("bool", "bool", "bool"),
        Ty::Char => ("uint32_t", "char32_t", "u32"),
        _ => return None,
    })
}

impl Half<'_> {
    fn thing(&self, t: &Ty) -> Option<&str> {
        match t {
            Ty::Adt(a, _) if self.p.adts[*a].native && self.p.adts[*a].span.file == self.file => Some(&self.p.adts[*a].name),
            _ => None,
        }
    }
    /// A class of this file that C can fill in value by value.
    fn record(&self, t: &Ty) -> Option<(&str, Vec<(String, Ty)>)> {
        let Ty::Adt(a, ts) = t else { return None };
        let d = &self.p.adts[*a];
        let fits = !d.native && !d.is_enum && d.data && ts.is_empty() && d.span.file == self.file;
        fits.then(|| (d.name.as_str(), d.params.iter().map(|p| (p.name.clone(), p.ty.clone())).collect()))
    }

    fn into(&self, n: &str, t: &Ty, mode: Mode) -> Option<Way> {
        let way = |c: String, raw: &[&str], takes: &str, before: String, gives: &[String], cpp: &str, made: String| Some(Way { c, raw: raw.iter().map(|s| s.to_string()).collect(), takes: takes.into(), before, gives: gives.to_vec(), cpp: cpp.into(), made });
        if let Some(c) = self.thing(t) {
            let own = mode == Mode::Own;
            let gives = if own { format!("std::mem::ManuallyDrop::new({n}).0") } else { format!("{n}.0") };
            return way(format!("{c} *{n}"), &["*mut c_void"], &if own { c.to_string() } else { format!("&mut {c}") }, String::new(), &[gives], &if own { format!("std::unique_ptr<{c}>") } else { format!("{c} &") }, if own { format!("std::unique_ptr<{c}>({n})") } else { format!("*{n}") });
        }
        if let Some((c, cpp, raw)) = number(t) {
            let (takes, gives) = if *t == Ty::Char { ("char", format!("{n} as u32")) } else { (raw, n.to_string()) };
            return way(format!("{c} {n}"), &[raw], takes, String::new(), &[gives], cpp, if *t == Ty::Char { format!("static_cast<char32_t>({n})") } else { n.into() });
        }
        match t {
            Ty::Str => way(format!("const char *{n}"), &["*const c_char"], "String", format!("let {n} = rt::c::string({n}); "), &[format!("{n}.as_ptr()")], "const std::string &", format!("std::string({n})")),
            Ty::Nullable(x) if **x == Ty::Str => way(
                format!("const char *{n}"),
                &["*const c_char"],
                "Option<String>",
                format!("let {n} = {n}.map(rt::c::string); "),
                &[format!("{n}.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())")],
                "const std::optional<std::string> &",
                format!("({n} ? std::optional<std::string>({n}) : std::nullopt)"),
            ),
            Ty::Nullable(x) if **x != Ty::Char => {
                let (c, cpp, raw) = number(x)?;
                way(format!("const {c} *{n}"), &[&format!("*const {raw}")], &format!("Option<{raw}>"), String::new(), &[format!("{n}.as_ref().map_or(std::ptr::null(), |x| x as *const {raw})")], &format!("const std::optional<{cpp}> &"), format!("({n} ? std::optional<{cpp}>(*{n}) : std::nullopt)"))
            }
            Ty::List(x) if **x == Ty::Str => way(
                format!("const char *const *{n}, size_t {n}_size"),
                &["*const *const c_char", "usize"],
                "Vec<String>",
                format!("let {n}: Vec<_> = {n}.into_iter().map(rt::c::string).collect(); let {n}: Vec<_> = {n}.iter().map(|s| (s, s.as_ptr())).collect(); let {n}_p: Vec<_> = {n}.iter().map(|s| s.1).collect(); "),
                &[format!("{n}_p.as_ptr()"), format!("{n}_p.len()")],
                "const std::vector<std::string> &",
                format!("std::vector<std::string>({n}, {n} + {n}_size)"),
            ),
            Ty::List(x) if matches!(**x, Ty::Int | Ty::Float) => {
                let (c, cpp, raw) = number(x)?;
                way(format!("const {c} *{n}, size_t {n}_size"), &[&format!("*const {raw}"), "usize"], &format!("Vec<{raw}>"), String::new(), &[format!("{n}.as_ptr()"), format!("{n}.len()")], &format!("const std::vector<{cpp}> &"), format!("std::vector<{cpp}>({n}, {n} + {n}_size)"))
            }
            Ty::Fn(ps, r) => {
                let mut c = String::new();
                let (mut raw, mut takes, mut calls, mut cpp, mut lams, mut hands) = (String::new(), vec![], vec![], vec![], vec![], String::new());
                for (i, p) in ps.iter().enumerate() {
                    let (pc, pcpp, praw, prust, call) = match p {
                        Ty::Str => ("const char *", "const std::string &", "*const c_char", "String", format!("rt::c::text(a{i})")),
                        Ty::Char => ("uint32_t ", "char32_t", "u32", "char", format!("rt::c::letter(a{i})")),
                        p => {
                            let (a, b, r) = number(p)?;
                            (if a == "int64_t" { "int64_t " } else if a == "double" { "double " } else { "bool " }, b, r, r, format!("a{i}"))
                        }
                    };
                    write!(c, ", {}", pc.trim_end()).unwrap();
                    write!(raw, ", a{i}: {praw}").unwrap();
                    takes.push(prust);
                    calls.push(call);
                    cpp.push(pcpp);
                    lams.push(format!("{pcpp} a{i}"));
                    write!(hands, ", a{i}{}", if *p == Ty::Str { ".c_str()" } else { "" }).unwrap();
                }
                let (rc, rcpp, rraw) = if **r == Ty::Unit { ("void", "void", "()") } else { number(r).filter(|_| **r != Ty::Char)? };
                let boxed = |life: &str| format!("Box<dyn Fn({}) -> {rraw}{life}>", takes.join(", "));
                let bare: String = raw.split(", a").skip(1).map(|x| format!(", {}", x.split(": ").nth(1).unwrap())).collect();
                way(
                    format!("{rc} (*{n})(void *{n}_with{c}), void *{n}_with"),
                    &[&format!("extern \"C\" fn(*mut c_void{bare}) -> {rraw}"), "*mut c_void"],
                    &boxed(" + '_"),
                    format!("extern \"C\" fn c_{n}(w: *mut c_void{raw}) -> {rraw} {{ (unsafe {{ &*(w as *const {}) }})({}) }} ", boxed(""), calls.join(", ")),
                    &[format!("c_{n}"), format!("&{n} as *const _ as *mut c_void")],
                    &format!("const std::function<{rcpp}({})> &", cpp.join(", ")),
                    format!("std::function<{rcpp}({})>([=]({}) {{ return {n}({n}_with{hands}); }})", cpp.join(", "), lams.join(", ")),
                )
            }
            _ => None,
        }
    }

    /// The C++ type of a result, and the Rust code that reads it from `o`.
    fn back(&self, t: &Ty, last: bool) -> Option<(String, String)> {
        if let Some(c) = self.thing(t) {
            return Some((format!("std::unique_ptr<{c}>"), format!("{c}(o.thing())")));
        }
        Some(match t {
            Ty::Int => ("int64_t".into(), "o.int()".into()),
            Ty::Float => ("double".into(), "o.float()".into()),
            Ty::Bool => ("bool".into(), "(o.int() != 0)".into()),
            Ty::Char => ("char32_t".into(), "rt::c::letter(o.int() as u32)".into()),
            Ty::Str => ("std::string".into(), "o.text()".into()),
            Ty::Nullable(x) if !matches!(**x, Ty::List(_)) => {
                let (c, r) = self.back(x, last)?;
                (if self.thing(x).is_some() { c } else { format!("std::optional<{c}>") }, format!("(if o.null() {{ None }} else {{ Some({r}) }})"))
            }
            // A list has no end of its own, so nothing can come after it.
            Ty::List(x) if last => {
                let (c, r) = self.back(x, false)?;
                (format!("std::vector<{c}>"), format!("{{ let mut v = vec![]; while o.more() {{ v.push({r}); }} v }}"))
            }
            Ty::Tuple(ts) => {
                let all: Option<Vec<_>> = ts.iter().enumerate().map(|(i, t)| self.back(t, last && i + 1 == ts.len())).collect();
                let all = all?;
                (format!("std::tuple<{}>", all.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")), format!("({},)", all.iter().map(|x| x.1.as_str()).collect::<Vec<_>>().join(", ")))
            }
            t => {
                let (n, fs) = self.record(t)?;
                let all: Option<Vec<String>> = fs.iter().map(|f| self.back(&f.1, false).map(|x| x.1)).collect();
                (n.into(), format!("{n}::new({})", all?.join(", ")))
            }
        })
    }

    fn funs(&self) -> impl Iterator<Item = FnId> + '_ {
        (0..self.p.fns.len()).filter(|i| self.p.fns[*i].native() && self.p.fns[*i].span.file == self.file)
    }
    fn params(&self, id: FnId) -> Vec<(String, &Ty, Mode)> {
        let f = &self.p.fns[id];
        let this = match f.owner {
            Owner::Adt(a) if !f.is_static => self.p.locals.get(f.this.unwrap_or(usize::MAX)).map(|l| ("self".to_string(), &l.ty, f.self_mode)).filter(|_| self.p.adts[a].native),
            _ => None,
        };
        const WORDS: [&str; 38] = ["self", "out", "in", "new", "int", "long", "char", "short", "default", "register", "delete", "template", "union", "struct", "double", "float", "auto", "signed", "unsigned", "volatile", "typedef", "extern", "goto", "namespace", "type", "match", "fn", "loop", "ref", "move", "use", "where", "impl", "trait", "mod", "crate", "pub", "let"];
        let clean = |n: &str| if WORDS.contains(&n) { format!("{n}_") } else { n.to_string() };
        this.into_iter().chain(f.params.iter().map(|p| (clean(&p.name), &p.ty, p.mode))).collect()
    }
    fn called(&self, id: FnId) -> String {
        let n = native_name(self.p, id);
        if self.p.fns[id].owner == Owner::None { format!("{}_{n}", self.name) } else { n }
    }

    /// Functions that C cannot be asked for, and why.
    pub fn problems(&self) -> Vec<(FnId, String)> {
        let mut out = vec![];
        for id in self.funs() {
            let f = &self.p.fns[id];
            if let Some((n, t, _)) = self.params(id).iter().find(|(n, t, m)| self.into(n, t, *m).is_none() || (*m == Mode::Mut && self.thing(t).is_none())) {
                out.push((id, format!("C cannot be handed `{n}`, a `{}`", self.p.show(t))));
            } else if let Some(t) = f.ret.as_ref().filter(|t| **t != Ty::Unit && self.back(t, true).is_none()) {
                out.push((id, format!("C cannot give back a `{}`", self.p.show(t))));
            } else if f.throws.as_ref().is_some_and(|t| *t != Ty::Str) {
                out.push((id, "what goes wrong in C is a text, so write `throws String`".into()));
            }
        }
        for a in self.p.adts.iter().filter(|a| a.native && a.data && a.span.file == self.file) {
            if let Some(m) = a.methods.first() {
                out.push((*m, format!("`{}` cannot be copied by itself in C, so write `native class`, without `data`", a.name)));
            }
        }
        out
    }

    /// The header, the rest for C++ after `/*-- after --*/`, and the Rust side.
    pub fn write(&self) -> (String, String) {
        let cpp = self.kind == Kind::Cpp;
        let things: Vec<&str> = self.p.adts.iter().filter(|a| a.native && a.span.file == self.file).map(|a| a.name.as_str()).collect();
        let mut head = format!("// Made by Xoco from {}.xoco. Changes are lost: change that file instead.\n#pragma once\n", self.name);
        head += if cpp { CPP_HEAD } else { C_HEAD };
        let mut rust = String::from("use std::ffi::{c_char, c_void};\n");
        let (mut raw, mut tail) = (String::new(), String::new());
        for t in &things {
            if cpp {
                writeln!(head, "struct {t};").unwrap();
                writeln!(tail, "extern \"C\" void x_{0}_{t}_free({t} *self) {{ delete self; }}", self.name).unwrap();
            } else {
                writeln!(head, "typedef struct {t} {t};\nvoid {t}_free({t} *self);").unwrap();
            }
            let free = if cpp { format!("x_{}_{t}_free", self.name) } else { format!("{t}_free") };
            writeln!(raw, "fn {free}(p: *mut c_void);").unwrap();
            writeln!(rust, "pub struct {t}(*mut c_void); unsafe impl Send for {t} {{}} impl Drop for {t} {{ fn drop(&mut self) {{ unsafe {{ raw::{free}(self.0) }} }} }}").unwrap();
        }
        if cpp {
            // Parts before the whole.
            let mut left: Vec<Ty> = (0..self.p.adts.len()).filter(|a| self.p.adts[*a].tparams.is_empty()).map(|a| Ty::Adt(a, vec![])).filter(|t| self.record(t).is_some() && self.back(t, true).is_some()).collect();
            let mut done: Vec<String> = vec![];
            while !left.is_empty() {
                let names: Vec<String> = left.iter().map(|t| self.record(t).unwrap().0.to_string()).collect();
                let at = left.iter().position(|t| self.record(t).unwrap().1.iter().all(|f| !names.iter().any(|n| self.p.show(&f.1).trim_end_matches('?') == n))).unwrap_or(0);
                let t = left.remove(at);
                let (n, fs) = self.record(&t).unwrap();
                let list: String = fs.iter().map(|(f, t)| format!("{} {f}; ", self.back(t, false).unwrap().0)).collect();
                writeln!(head, "struct {n} {{ {list}}};").unwrap();
                let puts: String = fs.iter().map(|(f, _)| format!("xoco_put(o, v.{f}); ")).collect();
                writeln!(tail, "static void xoco_put(xoco_out *o, const {n} &v) {{ {puts}}}").unwrap();
                done.push(n.into());
            }
            tail = format!("{CPP_PUT}{tail}{CPP_PUT_MANY}");
        }
        for id in self.funs() {
            let f = &self.p.fns[id];
            let ways: Vec<Way> = self.params(id).iter().map(|(n, t, m)| self.into(n, t, *m)).collect::<Option<_>>().unwrap_or_default();
            let name = self.called(id);
            let ret = f.ret.clone().unwrap_or(Ty::Unit);
            let maybe = matches!(&ret, Ty::Nullable(x) if self.thing(x).is_some());
            let thing = self.thing(if let Ty::Nullable(x) = &ret { x } else { &ret });
            let direct = number(&ret);
            // What C returns with `return`.
            let (rc, rraw) = match (thing, direct) {
                (Some(t), _) => (format!("{t} *"), "*mut c_void"),
                (_, Some((c, _, r))) => (format!("{c} "), r),
                _ => ("void ".to_string(), "()"),
            };
            let sink = f.throws.is_some() || cpp || (thing.is_none() && direct.is_none() && ret != Ty::Unit);
            let symbol = if cpp { format!("x_{}_{name}", self.name) } else { name.clone() };
            let mut cps: Vec<String> = ways.iter().map(|w| w.c.clone()).collect();
            let mut raws: Vec<String> = ways.iter().flat_map(|w| w.raw.clone()).collect();
            let mut gives: Vec<String> = ways.iter().flat_map(|w| w.gives.clone()).collect();
            if sink {
                cps.push("xoco_out *out".into());
                raws.push("*mut rt::c::Sink".into());
                gives.push("&mut sink".into());
            }
            let list = |v: &[String]| if v.is_empty() { "void".to_string() } else { v.join(", ") };
            if cpp {
                let rcpp = if ret == Ty::Unit { "void".to_string() } else { self.back(&ret, true).map_or("void".into(), |b| b.0) };
                writeln!(head, "{rcpp} {name}({});", ways.iter().zip(self.params(id)).map(|(w, (n, ..))| format!("{}{}{n}", w.cpp, if w.cpp.ends_with('&') { "" } else { " " })).collect::<Vec<_>>().join(", ")).unwrap();
                let call = format!("{name}({})", ways.iter().map(|w| w.made.as_str()).collect::<Vec<_>>().join(", "));
                let run = match (thing, direct) {
                    (Some(_), _) => format!("return {call}.release();"),
                    (_, Some((c, ..))) => format!("return static_cast<{c}>({call});"),
                    _ if ret == Ty::Unit => format!("{call};"),
                    _ => format!("xoco_put(out, {call});"),
                };
                let end = if rraw == "()" { "" } else if thing.is_some() { " return nullptr;" } else { " return 0;" };
                writeln!(tail, "extern \"C\" {rc}{symbol}({}) {{ try {{ {run} }} catch (const std::exception &e) {{ xoco_fail(out, e.what()); }} catch (const std::string &e) {{ xoco_fail(out, e.c_str()); }} catch (const char *e) {{ xoco_fail(out, e); }} catch (...) {{ xoco_fail(out, \"no reason given\"); }}{end} }}", list(&cps)).unwrap();
            } else {
                writeln!(head, "{rc}{name}({});", list(&cps)).unwrap();
            }
            writeln!(raw, "fn {symbol}({}) -> {rraw};", raws.iter().enumerate().map(|(i, r)| format!("a{i}: {r}")).collect::<Vec<_>>().join(", ")).unwrap();
            let takes: Vec<String> = self.params(id).iter().zip(&ways).map(|((n, ..), w)| format!("{}: {}", if n == "self" { "self_" } else { n }, w.takes)).collect();
            let fix = |s: &str| s.replace("self.", "self_.").replace("new(self)", "new(self_)");
            let before: String = ways.iter().map(|w| w.before.as_str()).collect();
            let (value, vt) = match (thing, direct) {
                (Some(t), _) if maybe => (format!("(if r.is_null() {{ None }} else {{ Some({t}(r)) }})"), format!("Option<{t}>")),
                (Some(t), _) => (format!("{{ if r.is_null() {{ panic!(\"it could not make a {t}\") }} {t}(r) }}"), t.to_string()),
                (_, Some(_)) if ret == Ty::Char => ("rt::c::letter(r)".into(), "char".into()),
                (_, Some((_, _, r))) => ("r".into(), r.into()),
                _ if ret == Ty::Unit => ("()".into(), "()".into()),
                _ => (self.back(&ret, true).map_or(String::new(), |b| b.1), "_".into()),
            };
            let vt = if vt == "_" { self.rust_back(&ret) } else { vt };
            let (rt, end) = if f.throws.is_some() {
                (format!("Result<{vt}, String>"), format!("if let Some(e) = o.failed.take() {{ return Err(e) }} Ok({value})"))
            } else {
                (vt, format!("if let Some(e) = o.failed.take() {{ panic!(\"{{e}}\") }} {value}"))
            };
            writeln!(rust, "pub fn {}({}) -> {rt} {{ let mut o = rt::c::Vals::default(); let mut sink = o.sink(); {}let r = unsafe {{ raw::{symbol}({}) }}; {end} }}", native_name(self.p, id), takes.join(", "), before, fix(&gives.join(", "))).unwrap();
        }
        writeln!(rust, "extern crate xoco_libraries as _;\nmod raw {{ use super::*; unsafe extern \"C\" {{\n{}}} }}", raw.replace("fn ", "pub fn ").replace("extern \"C\" pub fn", "extern \"C\" fn")).unwrap();
        (format!("{head}\n/*-- after --*/\n{tail}"), rust)
    }

    /// The Rust type that `back` makes.
    fn rust_back(&self, t: &Ty) -> String {
        if let Some(c) = self.thing(t) {
            return c.into();
        }
        match t {
            Ty::Int => "i64".into(),
            Ty::Float => "f64".into(),
            Ty::Bool => "bool".into(),
            Ty::Char => "char".into(),
            Ty::Str => "String".into(),
            Ty::Nullable(t) => format!("Option<{}>", self.rust_back(t)),
            Ty::List(t) => format!("Vec<{}>", self.rust_back(t)),
            Ty::Tuple(ts) => format!("({},)", ts.iter().map(|t| self.rust_back(t)).collect::<Vec<_>>().join(", ")),
            t => self.record(t).map_or("()".into(), |r| r.0.into()),
        }
    }
}

const C_HEAD: &str = r#"#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Hand over a result, one value after the other. Everything is copied at once.
typedef struct xoco_out { void *to; void (*give)(void *to, int kind, int64_t i, double f, const void *p); } xoco_out;
static inline void xoco_int(xoco_out *o, int64_t v) { o->give(o->to, 1, v, 0, 0); }
static inline void xoco_float(xoco_out *o, double v) { o->give(o->to, 2, 0, v, 0); }
static inline void xoco_bool(xoco_out *o, bool v) { o->give(o->to, 1, v, 0, 0); }
static inline void xoco_text(xoco_out *o, const char *v) { o->give(o->to, 3, 0, 0, v); }
static inline void xoco_thing(xoco_out *o, void *v) { o->give(o->to, 4, 0, 0, v); }
static inline void xoco_null(xoco_out *o) { o->give(o->to, 0, 0, 0, 0); }
// Say what went wrong. Return right after it.
static inline void xoco_fail(xoco_out *o, const char *why) { o->give(o->to, 5, 0, 0, why); }
// Stop the whole program with a message.
void xoco_stop(const char *why);
static inline void xoco_fit(int64_t v, int64_t low, int64_t high) { if (v < low || v > high) xoco_stop("a number does not fit what the library takes"); }

"#;
const CPP_HEAD: &str = r#"#include <cstddef>
#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <stdexcept>
#include <string>
#include <tuple>
#include <vector>

// Say what went wrong with `throw std::runtime_error("...")`.

"#;
const CPP_PUT: &str = r#"struct xoco_out { void *to; void (*give)(void *to, int kind, int64_t i, double f, const void *p); };
static void xoco_fail(xoco_out *o, const char *why) { o->give(o->to, 5, 0, 0, why); }
static void xoco_put(xoco_out *o, int64_t v) { o->give(o->to, 1, v, 0, 0); }
static void xoco_put(xoco_out *o, bool v) { o->give(o->to, 1, v, 0, 0); }
static void xoco_put(xoco_out *o, char32_t v) { o->give(o->to, 1, v, 0, 0); }
static void xoco_put(xoco_out *o, double v) { o->give(o->to, 2, 0, v, 0); }
static void xoco_put(xoco_out *o, const std::string &v) { o->give(o->to, 3, 0, 0, v.c_str()); }
template <class T> static void xoco_put(xoco_out *o, std::unique_ptr<T> &v) { o->give(o->to, 4, 0, 0, v.release()); }
template <class T> static void xoco_put(xoco_out *o, const std::optional<T> &v) { if (v) xoco_put(o, *v); else o->give(o->to, 0, 0, 0, 0); }
"#;
const CPP_PUT_MANY: &str = r#"template <class T> static void xoco_put(xoco_out *o, std::vector<T> v) { for (auto &&x : v) { if constexpr (std::is_same_v<T, bool>) xoco_put(o, static_cast<bool>(x)); else xoco_put(o, x); } }
template <class... T> static void xoco_put(xoco_out *o, std::tuple<T...> v) { std::apply([&](auto &...x) { (xoco_put(o, x), ...); }, v); }
"#;
