//! Rust code between a Xoco program and its libraries.
use crate::ast::Mode;
use crate::codegen::Gen;
use crate::diag::{Diag, SourceFile};
use crate::hir::*;
use std::collections::HashSet;
use std::fmt::Write;

/// The files with something `native` in them, or used by it.
pub fn guests(p: &Program) -> Vec<u16> {
    let mut v: Vec<u16> = p.fns.iter().filter(|f| f.native()).map(|f| f.span.file).chain(p.adts.iter().filter(|a| a.native).map(|a| a.span.file)).collect();
    v.sort();
    v.dedup();
    v
}

/// What is wrong with the native parts of a program.
pub fn problems(p: &Program, files: &[SourceFile]) -> Vec<Diag> {
    let mut out = vec![];
    for file in guests(p) {
        let name = &files[file as usize].name;
        let stem = std::path::Path::new(name).with_extension("");
        let short = stem.file_name().unwrap_or_default().to_string_lossy().to_string();
        let first = p.fns.iter().filter(|f| f.native()).map(|f| f.span).chain(p.adts.iter().filter(|a| a.native).map(|a| a.span)).find(|s| s.file == file).unwrap();
        match crate::library::glue(&stem) {
            None => out.push(Diag::error("native", first, format!("there is no other half for `{short}.xoco`")).help(format!("write what is `native` in `{short}.rs`, `{short}.c` or `{short}.cpp`, next to it"))),
            Some((crate::library::Kind::Rust, _)) => {}
            Some((kind, _)) => {
                for (f, why) in (crate::foreign::Half { p, file, name: short, kind }).problems() {
                    out.push(Diag::error("native", p.fns[f].span, why).help("take it apart into numbers, texts and lists of them"));
                }
            }
        }
    }
    out
}

/// `Counter_add`, or `Counter_new2` for a second constructor.
pub fn native_name(p: &Program, id: FnId) -> String {
    let f = &p.fns[id];
    let base = |i: FnId| p.fns[i].name.split('(').next().unwrap().replace("$new", "new");
    match f.owner {
        Owner::Adt(a) => {
            let before = p.adts[a].methods.iter().filter(|m| **m < id && base(**m) == base(id)).count();
            format!("{}_{}{}", p.adts[a].name, base(id), if before > 0 { (before + 1).to_string() } else { String::new() })
        }
        _ => {
            let before = (0..id).filter(|m| p.fns[*m].native() && p.fns[*m].owner == Owner::None && p.fns[*m].span.file == f.span.file && base(*m) == base(id)).count();
            format!("{}{}", base(id), if before > 0 { (before + 1).to_string() } else { String::new() })
        }
    }
}

/// A file made by `xoco add` has one function in each line. Take out those that nobody uses.
fn slim(text: &str, used: &HashSet<String>) -> Option<String> {
    if !text.starts_with("// Made by `xoco add`") {
        return None;
    }
    let name = |l: &str| l.strip_prefix("pub fn ").filter(|_| l.ends_with(" }")).and_then(|l| l.split('(').next()).map(String::from);
    let word = |c: char| !c.is_ascii_alphanumeric() && c != '_';
    let rest: HashSet<&str> = text.lines().filter(|l| name(l).is_none()).flat_map(|l| l.split(word)).collect();
    Some(text.lines().filter(|l| name(l).is_none_or(|n| used.contains(&n) || rest.contains(n.as_str()))).collect::<Vec<_>>().join("\n"))
}

impl Gen<'_> {
    fn guest(&self, file: u16) -> String {
        format!("lib{file}")
    }
    fn stem(&self, file: u16) -> String {
        let n = &self.files[file as usize].name;
        n.rsplit('/').next().unwrap().trim_end_matches(".xoco").to_string()
    }

    /// The other half of every library, and what it can use of the Xoco half.
    /// `kept`: the functions that are used, if the others can go.
    pub fn libraries(&self, kept: Option<&HashSet<FnId>>) -> String {
        let mut out = String::new();
        for file in guests(self.p) {
            let path = std::path::absolute(&self.files[file as usize].name).unwrap_or_default().with_extension("");
            let mut uses = String::new();
            for (i, a) in self.p.adts.iter().enumerate().filter(|(_, a)| a.span.file == file && !a.native && !a.name.starts_with('$')) {
                writeln!(uses, "pub(crate) use super::{} as {};", self.adt_name(i), a.name).unwrap();
            }
            let body = match crate::library::glue(&path) {
                Some((crate::library::Kind::Rust, p)) => {
                    let used = kept.map(|k| k.iter().filter(|f| self.p.fns[**f].span.file == file).map(|f| native_name(self.p, *f)).collect::<HashSet<_>>());
                    used.and_then(|u| slim(&std::fs::read_to_string(&p).ok()?, &u)).unwrap_or_else(|| format!("include!({:?});", p.to_string_lossy()))
                }
                Some((kind, _)) => {
                    let name = self.stem(file);
                    let (made, rust) = crate::foreign::Half { p: self.p, file, name: name.clone(), kind }.write();
                    format!("/*~ {name}\n{made}\n~*/\n{rust}")
                }
                None => String::new(),
            };
            writeln!(out, "mod {} {{\n{uses}use super::rt;\n{body}\n}}", self.guest(file)).unwrap();
            for i in 0..self.p.adts.len() {
                if self.p.adts[i].span.file == file && !self.p.adts[i].native {
                    out += &self.offered(i);
                }
            }
        }
        out
    }

    /// Let the library make objects of a class that is written in Xoco.
    fn offered(&self, id: AdtId) -> String {
        let d = &self.p.adts[id];
        let n = self.adt_name(id);
        if !d.tparams.is_empty() || d.is_abstract || self.p.in_family(id) || d.name.starts_with('$') {
            return String::new();
        }
        let list = |fs: &[(String, Ty)]| (fs.iter().map(|(n, t)| format!("a_{n}: impl rt::Out<{}>, ", self.ty(t))).collect::<String>(), |f: Option<&FieldDef>, n: &str| { let v = format!("rt::Out::taken(a_{n})"); f.map_or(v.clone(), |f| crate::codegen::box_new(f, v)) });
        let plain = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>();
        let mut out = format!("impl {n} {{ ");
        if d.is_enum {
            for (v, var) in d.variants.iter().enumerate() {
                let fs: Vec<_> = var.fields.iter().map(|f| (plain(&f.name), f.ty.clone())).collect();
                let (ps, get) = list(&fs);
                let set: String = var.fields.iter().enumerate().map(|(i, f)| format!("{}: {}, ", self.field(id, v, i), get(Some(f), &plain(&f.name)))).collect();
                write!(out, "pub fn {}({ps}) -> Self {{ {n}::V{v} {{ {set} }} }} ", var.name).unwrap();
            }
            let arms: String = d.variants.iter().enumerate().map(|(v, x)| format!("{n}::V{v} {{ .. }} => {:?}, ", x.name)).collect();
            write!(out, "pub fn case(&self) -> &'static str {{ match self {{ {arms} }} }} ").unwrap();
        } else {
            let ps: Vec<_> = d.params.iter().map(|p| (plain(&p.name), p.ty.clone())).collect();
            let (ps, get) = list(&ps);
            let made = if self.p.has_new(id) {
                format!("new_{n}({})", d.params.iter().map(|p| get(None, &plain(&p.name))).collect::<Vec<_>>().join(", "))
            } else {
                let set: String = d.variants[0].fields.iter().enumerate().map(|(i, f)| format!("{}: {}, ", self.field(id, 0, i), get(Some(f), &plain(&f.name)))).collect();
                format!("{n} {{ {set}mark: std::marker::PhantomData }}")
            };
            write!(out, "pub fn new({ps}) -> Self {{ {made} }} ").unwrap();
            for (i, f) in d.variants[0].fields.iter().enumerate().filter(|(_, f)| f.name != "new" && !f.name.starts_with('$')) {
                write!(out, "pub fn {}(&self) -> &{} {{ &self.{} }} ", plain(&f.name), self.ty(&f.ty), self.field(id, 0, i)).unwrap();
            }
        }
        writeln!(out, "}}").unwrap();
        writeln!(out, "impl rt::Out<{n}> for {n} {{ fn taken(self) -> {n} {{ self }} }} impl rt::In<{n}> for {n} {{ fn given(self) -> {n} {{ self }} }}").unwrap();
        writeln!(out, "impl<'a> rt::In<&'a {n}> for &'a {n} {{ fn given(self) -> &'a {n} {{ self }} }} impl rt::In<{n}> for &{n} {{ fn given(self) -> {n} {{ self.clone() }} }}").unwrap();
        out
    }

    pub fn native_class(&self, id: AdtId) -> String {
        let d = &self.p.adts[id];
        let (n, lib) = (self.adt_name(id), format!("{}::{}", self.guest(d.span.file), d.name));
        let mut out = format!("#[derive(Clone)]\nstruct {n} {{ h: {} }}\n", if d.data { lib.clone() } else { format!("rt::XThing<{lib}>") });
        let own = self.to_string_fn(id).map(|m| format!("o.push_str({}(self).as_str())", self.fn_name(m)));
        let look = "use rt::{Looks1, Looks2, Looks3};";
        let (same, show) = if d.data {
            writeln!(out, "impl rt::Out<{n}> for {lib} {{ fn taken(self) -> {n} {{ {n} {{ h: self }} }} }} impl rt::Out<{n}> for &{lib} {{ fn taken(self) -> {n} {{ {n} {{ h: self.clone() }} }} }}").unwrap();
            writeln!(out, "impl rt::In<{lib}> for {n} {{ fn given(self) -> {lib} {{ self.h }} }} impl rt::In<{lib}> for &{n} {{ fn given(self) -> {lib} {{ self.h.clone() }} }} impl<'a> rt::In<&'a {lib}> for &'a {n} {{ fn given(self) -> &'a {lib} {{ &self.h }} }}").unwrap();
            (
                format!("use rt::{{Same1, Same2}}; {look} (&&rt::Seem(&self.h)).same(&o.h).unwrap_or_else(|| (&&&rt::Seem(&self.h)).said() == (&&&rt::Seem(&o.h)).said())"),
                format!("{look} o.push_str(&(&&&rt::Seem(&self.h)).said().unwrap_or({:?}.into()))", format!("<{}>", d.name)),
            )
        } else {
            writeln!(out, "impl rt::Out<{n}> for {lib} {{ fn taken(self) -> {n} {{ {n} {{ h: rt::thing(self) }} }} }}").unwrap();
            ("self.h == o.h".into(), format!("o.push_str({:?})", format!("<{}>", d.name)))
        };
        writeln!(out, "impl PartialEq for {n} {{ fn eq(&self, o: &Self) -> bool {{ {same} }} }}").unwrap();
        writeln!(out, "impl XShow for {n} {{ fn show(&self, o: &mut String) {{ {} }} }}", own.unwrap_or(show)).unwrap();
        if let Some(m) = self.p.compare_fn(id) {
            writeln!(out, "impl XOrd for {n} {{ fn xcmp(&self, o: &Self) -> std::cmp::Ordering {{ {}(self, o).cmp(&0) }} }}", self.fn_name(m)).unwrap();
        }
        out + &self.answers(id)
    }

    /// A normal function that hands everything over to the library.
    pub fn native_fun(&self, id: FnId) -> String {
        let f = &self.p.fns[id];
        let (mut ps, mut pre, mut args) = (vec![], String::new(), vec![]);
        for l in f.this.iter().chain(&f.locals) {
            let (d, n) = (&self.p.locals[*l], self.local(*l));
            ps.push(format!("mut {n}: {}", self.param_ty(d.mode, &d.ty)));
            let thing = matches!(&d.ty, Ty::Adt(a, _) if self.p.adts[*a].native).then(|| match &d.ty {
                Ty::Adt(a, _) => &self.p.adts[*a],
                _ => unreachable!(),
            });
            args.push(match (thing, d.mode) {
                (Some(a), Mode::Read) if a.data => format!("&{n}.h"),
                (Some(a), Mode::Mut) if a.data => format!("&mut {n}.h"),
                (Some(a), Mode::Own) if a.data => format!("{n}.h"),
                (Some(a), mode) => {
                    write!(pre, "let mut g_{n} = rt::grab(&{n}.h, {:?}); ", a.name).unwrap();
                    if mode == Mode::Own { format!("g_{n}.take().unwrap()") } else { format!("g_{n}.as_mut().unwrap()") }
                }
                (None, Mode::Mut) => n,
                (None, _) => format!("rt::give({n})"),
            });
        }
        let ret = f.ret.as_ref().map_or("()".into(), |t| self.ty(t));
        let unit = ret == "()";
        let call = format!("{}::{}({})", self.guest(f.span.file), native_name(self.p, id), args.join(", "));
        let take = |x: &str| if unit { "()".to_string() } else { format!("<_ as rt::Out<{ret}>>::taken({x})") };
        let end = match &f.throws {
            None => format!("let r = {call}; {}", take("r")),
            Some(Ty::Str) => format!("match {call} {{ Ok(r) => Ok({}), Err(e) => Err(rt::owned(e.to_string())) }}", take("r")),
            Some(t) => format!("match {call} {{ Ok(r) => Ok({}), Err(e) => Err(<_ as rt::Out<{}>>::taken(e)) }}", take("r"), self.ty(t)),
        };
        format!("fn {}({}) -> {} {{ let _v = rt::visit({:?}); {pre}{end} }}\n", self.fn_name(id), ps.join(", "), self.signature(f), self.stem(f.span.file))
    }
}
