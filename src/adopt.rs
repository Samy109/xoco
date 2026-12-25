//! Writes the Xoco side of a Rust library from the description that `rustdoc` makes of it.
use crate::json::Json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;

type Env = HashMap<String, Json>;
type Fit<T> = Result<T, &'static str>;

const GENERIC: &str = "they need a type of their own to be chosen";
const VIEW: &str = "they lend a part of something";
const ELSE: &str = "they use something that has no place in Xoco";
const OTHER: &str = "they use a type of another library";
const STREAM: &str = "they write to a stream";

const WORDS: [&str; 36] = [
    "fun", "function", "mutate", "val", "var", "class", "enum", "interface", "if", "else", "when", "for", "while", "in", "return", "break", "continue", "true",
    "false", "null", "this", "throw", "throws", "try", "catch", "mut", "own", "static", "private", "import", "is", "super", "abstract", "final", "native", "test",
];
const TAKEN: [&str; 18] = [
    "Int", "Float", "Bool", "Char", "String", "Unit", "Nothing", "Range", "List", "Set", "Map", "Shared", "Task", "Channel", "Comparable", "Hashable", "Self", "Any",
];
const WHOLE: [&str; 12] = ["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize"];

/// What to leave out, because the compiler said that it does not work.
#[derive(Default)]
pub struct Bad {
    pub funs: HashSet<String>,
    /// How many times a type was a problem: first an enum becomes a class, then it goes.
    pub types: HashMap<String, usize>,
}

pub struct Adopted {
    pub xoco: String,
    pub rust: String,
    /// Which function or type a line belongs to; a type starts with `type `.
    pub xoco_lines: Vec<String>,
    pub rust_lines: Vec<String>,
    /// The key of each function by its name in the Rust file.
    pub names: HashMap<String, String>,
    pub classes: usize,
    pub funs: usize,
    pub left: usize,
}

#[derive(Clone, PartialEq, Debug)]
enum Sort {
    /// Has `Clone`: a value.
    Value,
    /// Something outside.
    Thing,
    /// Only names: becomes an enum of Xoco. True: there can be more names later.
    Names(Vec<String>, bool),
    /// Lives only while something else does: becomes a data class with what it can tell.
    Seen(Vec<(String, String, String, String)>),
}

struct Class {
    id: String,
    name: String,
    /// How Rust writes it.
    path: String,
    env: Env,
    sort: Sort,
    json: Json,
    docs: String,
}

struct Way {
    xoco: String,
    rust: String,
    pass: String,
    mode: &'static str,
}

struct Back {
    xoco: String,
    rust: String,
    make: String,
    throws: bool,
}

struct Fun {
    key: String,
    name: String,
    /// `function`, `static function`, `constructor` ...
    head: String,
    params: Vec<(String, String)>,
    ret: String,
    docs: String,
    /// The Rust function without its name.
    body: String,
}

struct Lib<'a> {
    ix: &'a Json,
    paths: &'a Json,
    bad: &'a Bad,
    /// The shortest public way to say each thing.
    say: HashMap<String, String>,
    order: Vec<String>,
    classes: Vec<Class>,
    known: HashMap<String, usize>,
    used: BTreeSet<String>,
    left: BTreeMap<&'static str, Vec<String>>,
    /// Short names that the library has for chosen types.
    short: Vec<(String, Json)>,
    /// Which types have a trait.
    having: HashMap<String, Vec<Json>>,
    /// How many ways there are to choose a type for the last function.
    ways: usize,
}

fn tail(p: &str) -> &str {
    p.rsplit("::").next().unwrap_or(p).trim_start_matches("r#")
}
fn args(p: &Json) -> Vec<Json> {
    p["args"]["angle_bracketed"]["args"].list().iter().filter_map(|a| a["type"].some().cloned()).collect()
}
fn has_life(p: &Json) -> bool {
    p["args"]["angle_bracketed"]["args"].list().iter().any(|a| a["lifetime"].some().is_some_and(|l| l.str() != "'static"))
}

pub fn camel(s: &str) -> String {
    let s = s.trim_start_matches("r#");
    let lead: String = s.chars().take_while(|c| *c == '_').collect();
    let mut out = lead;
    let mut up = false;
    for c in s.trim_start_matches('_').chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    if s.len() > 1 && s.chars().all(|c| !c.is_lowercase()) {
        out = s.to_string();
    } else if out.starts_with(|c: char| c.is_uppercase()) {
        out = out[..1].to_lowercase() + &out[1..];
    }
    if WORDS.contains(&out.as_str()) { out + "_" } else { out }
}
fn pascal(s: &str) -> String {
    let c = camel(s);
    c[..1].to_uppercase() + &c[1..]
}

/// The first paragraph, without the links.
fn docs(j: &Json, pad: &str) -> String {
    let mut s = String::new();
    for l in j.str().lines().map(str::trim).skip_while(|l| l.is_empty()).take_while(|l| !l.is_empty()) {
        if l.starts_with("```") || l.starts_with('#') || l.starts_with('|') {
            break;
        }
        s += l;
        s += " ";
    }
    let mut out = String::new();
    let mut rest = s.trim();
    while let Some(i) = rest.find('[') {
        out += &rest[..i];
        rest = &rest[i + 1..];
        let Some(e) = rest.find(']') else { break };
        out += &rest[..e];
        rest = &rest[e + 1..];
        if rest.starts_with('(') || rest.starts_with('[') {
            rest = rest.split_once([')', ']']).map_or("", |r| r.1);
        }
    }
    out += rest;
    let out: String = out.replace("::", ".");
    if out.trim().is_empty() {
        return String::new();
    }
    let (mut lines, mut line) = (String::new(), String::new());
    for w in out.split_whitespace() {
        if line.len() + w.len() > 96 {
            writeln!(lines, "{pad}/// {}", line.trim()).unwrap();
            line.clear();
        }
        line += w;
        line += " ";
    }
    writeln!(lines, "{pad}/// {}", line.trim()).unwrap();
    lines
}

impl Lib<'_> {
    fn item(&self, id: &str) -> &Json {
        &self.ix[id]
    }

    /// Walk through everything public, nearest first.
    fn walk(&mut self, root: &str, name: &str) {
        let mut todo = std::collections::VecDeque::from([(root.to_string(), format!("::{name}"))]);
        let mut seen = HashSet::new();
        while let Some((id, path)) = todo.pop_front() {
            let it = &self.ix[id.as_str()];
            if it.some().is_none() || !seen.insert((id.clone(), it["inner"].only().0 == "module")) {
                continue;
            }
            if it["attrs"].list().iter().any(|a| a.str().contains("hidden") || a["other"].str().contains("hidden")) || it["deprecation"].some().is_some() {
                continue;
            }
            let (kind, v) = it["inner"].only();
            match kind {
                "module" => {
                    for c in v["items"].list() {
                        let c = c.id();
                        let i = &self.ix[c.as_str()];
                        if i["visibility"].str() != "public" {
                            continue;
                        }
                        let (k, u) = i["inner"].only();
                        if k == "use" {
                            let to = u["id"].id();
                            let sub = if u["is_glob"].is() { path.clone() } else { format!("{path}::{}", u["name"].str()) };
                            // What an enum gives with `*` are its cases.
                            if !u["is_glob"].is() || self.ix[to.as_str()]["inner"].only().0 == "module" {
                                todo.push_back((to, sub));
                            }
                        } else {
                            todo.push_back((c, format!("{path}::{}", i["name"].str())));
                        }
                    }
                }
                "struct" | "enum" | "trait" | "function" | "constant" | "static" | "type_alias" => {
                    self.say.insert(id.clone(), path);
                    self.order.push(id);
                }
                _ => {}
            }
        }
    }

    /// Put in what is known, and look behind other names.
    fn known_as(&self, t: &Json, env: &Env) -> Fit<Json> {
        Ok(match t {
            Json::Map(m) => {
                if let Some(Json::Str(g)) = m.get("generic") {
                    return Ok(env.get(g).cloned().unwrap_or_else(|| t.clone()));
                }
                if let Some(q) = m.get("qualified_path") {
                    let me = self.known_as(&q["self_type"], env)?;
                    if me["primitive"].str() == "str" && q["name"].str() == "Owned" {
                        return Ok(Json::Map([("primitive".to_string(), Json::Str("str".into()))].into()));
                    }
                    return self.assoc(&me, q["name"].str(), &q["trait"]["id"].id()).ok_or(GENERIC);
                }
                if let Some(p) = m.get("resolved_path") {
                    let alias = &self.item(&p["id"].id())["inner"]["type_alias"];
                    if alias.some().is_some() {
                        let given = args(p);
                        let mut sub = Env::new();
                        for (i, g) in alias["generics"]["params"].list().iter().filter(|g| g["kind"]["type"].some().is_some()).enumerate() {
                            let v = given.get(i).cloned().or_else(|| g["kind"]["type"]["default"].some().cloned()).ok_or(GENERIC)?;
                            sub.insert(g["name"].str().into(), self.known_as(&v, env)?);
                        }
                        return self.known_as(&alias["type"], &sub);
                    }
                }
                let mut out = HashMap::new();
                for (k, v) in m {
                    out.insert(k.clone(), self.known_as(v, env)?);
                }
                Json::Map(out)
            }
            Json::List(l) => Json::List(l.iter().map(|x| self.known_as(x, env)).collect::<Fit<_>>()?),
            x => x.clone(),
        })
    }

    /// The type called `name` that belongs to `t` through a trait.
    fn assoc(&self, t: &Json, name: &str, of: &str) -> Option<Json> {
        let p = &t["resolved_path"];
        for (im, env) in self.impls(p) {
            if !of.is_empty() && im["trait"]["id"].id() != of {
                continue;
            }
            for i in im["items"].list() {
                let i = self.item(&i.id());
                if i["name"].str() == name && i["inner"]["assoc_type"].some().is_some() {
                    return self.known_as(&i["inner"]["assoc_type"]["type"], &env).ok();
                }
            }
        }
        None
    }

    /// Everything implemented for a type of this library, with what its parameters are there.
    fn impls(&self, p: &Json) -> Vec<(&Json, Env)> {
        let it = self.item(&p["id"].id());
        let whole = Json::Map([("resolved_path".to_string(), p.clone())].into());
        it["inner"].only().1["impls"]
            .list()
            .iter()
            .filter_map(|i| {
                let im = &self.item(&i.id())["inner"]["impl"];
                if im["blanket_impl"].some().is_some() || im["is_negative"].is() || im["is_synthetic"].is() {
                    return None;
                }
                let mut env = Env::new();
                if !matches(&im["for"], &whole, &mut env) {
                    return None;
                }
                env.insert("Self".into(), whole.clone());
                Some((im, env))
            })
            .collect()
    }

    fn never(&self, p: &Json, what: &str) -> bool {
        self.item(&p["id"].id())["inner"].only().1["impls"].list().iter().any(|i| {
            let im = &self.item(&i.id())["inner"]["impl"];
            im["is_negative"].is() && tail(im["trait"]["path"].str()) == what
        })
    }

    /// A type of this library.
    fn class(&mut self, p: &Json, deep: usize) -> Fit<usize> {
        let id = p["id"].id();
        let Some(path) = self.say.get(&id).cloned() else {
            return Err(if self.item(&id).some().is_some() || self.paths[id.as_str()]["crate_id"].id() == "0" { ELSE } else { OTHER });
        };
        let it = self.item(&id).clone();
        let (kind, v) = it["inner"].only();
        if kind != "struct" && kind != "enum" {
            return Err(ELSE);
        }
        let v = v.clone();
        let given = args(p);
        let (mut env, mut list, mut called, mut lives, mut at) = (Env::new(), vec![], String::new(), false, 0);
        for g in v["generics"]["params"].list() {
            let k = &g["kind"];
            if k["lifetime"].some().is_some() {
                // `'static` lends nothing.
                lives = true;
                list.push("'_".to_string());
            } else if k["type"].some().is_some() {
                let a = given.get(at).cloned().or_else(|| k["type"]["default"].some().cloned()).ok_or(GENERIC)?;
                at += 1;
                if a["generic"].some().is_some() || deep > 2 {
                    return Err(GENERIC);
                }
                let (said, short) = self.rust_type(&a, deep + 1)?;
                if said.contains("'_") {
                    lives = true;
                }
                list.push(said);
                called += &short;
                env.insert(g["name"].str().into(), a);
            } else {
                return Err(GENERIC);
            }
        }
        if lives && !has_life(p) && !list.iter().any(|a| a.contains("'_")) {
            lives = false;
        }
        let full = if list.is_empty() { path.clone() } else { format!("{path}<{}>", list.join(", ")) };
        if let Some(i) = self.known.get(&full) {
            return Ok(*i);
        }
        if self.classes.len() > 400 {
            return Err(ELSE);
        }
        let mut name = pascal(it["name"].str()) + &called;
        if let Some(s) = l_short(&self.short, p).filter(|_| !list.is_empty() && !lives) {
            name = s;
        }
        let modules: Vec<&str> = path.split("::").filter(|x| !x.is_empty()).collect();
        let mut up = modules.len().saturating_sub(1);
        while TAKEN.contains(&name.as_str()) || self.classes.iter().any(|c| c.name == name) {
            if up == 0 {
                name += "_";
                continue;
            }
            up -= 1;
            name = pascal(modules[up]) + &name;
        }
        let tries = self.bad.types.get(&name).copied().unwrap_or(0);
        if tries > 1 || (tries == 1 && kind != "enum") {
            return Err(ELSE);
        }
        let traits: Vec<String> = self.impls(p).iter().map(|(i, _)| tail(i["trait"]["path"].str()).to_string()).collect();
        let more = it["attrs"].list().iter().any(|a| a.only().0 == "non_exhaustive" || a.str().contains("non_exhaustive"));
        let cases: Vec<Json> = v["variants"].list().iter().map(|x| self.item(&x.id()).clone()).collect();
        let plain = kind == "enum" && tries == 0 && !cases.is_empty() && !v["has_stripped_variants"].is() && cases.iter().all(|c| c["inner"]["variant"]["kind"].str() == "plain");
        let sort = if lives {
            Sort::Seen(vec![])
        } else if plain {
            Sort::Names(cases.iter().map(|c| c["name"].str().to_string()).collect(), more || cases.iter().any(|c| c["deprecation"].some().is_some()))
        } else if self.never(p, "Send") {
            return Err("they stay in the task that made them");
        } else if traits.iter().any(|t| t == "Clone") && !self.never(p, "Sync") {
            Sort::Value
        } else {
            Sort::Thing
        };
        let n = self.classes.len();
        self.known.insert(full.clone(), n);
        let seen = matches!(sort, Sort::Seen(_));
        self.classes.push(Class { id, name: name.clone(), path: full, env, sort, json: p.clone(), docs: docs(&it["docs"], "") });
        if seen {
            let mut fields: Vec<(String, String, String, String)> = vec![];
            let mut funs = vec![];
            for (im, env) in self.impls(p) {
                let of = im["trait"]["path"].str().to_string();
                if of.is_empty() || self.say.contains_key(&im["trait"]["id"].id()) {
                    funs.extend(im["items"].list().iter().map(|f| (f.id(), env.clone())));
                }
            }
            for (f, env) in funs {
                let f = self.item(&f).clone();
                let g = &f["inner"]["function"];
                let one = g["sig"]["inputs"].list();
                let public = f["visibility"].str() != "crate" && f["visibility"].only().0 != "restricted" && f["deprecation"].some().is_none();
                let simple = one.len() == 1 && one[0].list()[0].str() == "self" && one[0].list()[1]["borrowed_ref"]["is_mutable"] == Json::Bool(false);
                let open = g["generics"]["params"].list().iter().any(|p| p["kind"]["lifetime"].some().is_none());
                if !public || !simple || open || g["header"]["is_unsafe"].is() || self.bad.funs.contains(&format!("{name}.{}", f["name"].str())) {
                    continue;
                }
                let Ok(t) = self.known_as(&g["sig"]["output"], &env) else { continue };
                if t.some().is_none() {
                    continue;
                }
                // It cannot hold itself.
                if t["resolved_path"]["id"].id() == p["id"].id() {
                    continue;
                }
                if let Ok(b) = self.back(&t, &format!("v.{}()", f["name"].str()), deep + 1) {
                    let called = camel(f["name"].str());
                    if !b.throws && !fields.iter().any(|x| x.0 == called) {
                        fields.push((called, b.xoco, b.make, f["name"].str().to_string()));
                    }
                }
            }
            if !fields.iter().any(|f| f.0 == "text") && fields.is_empty() && traits.iter().any(|t| t == "Display") {
                fields.push(("text".into(), "String".into(), "v.to_string()".into(), "text".into()));
            }
            self.classes[n].sort = Sort::Seen(fields);
        }
        Ok(n)
    }

    /// How Rust writes a type that is chosen for another one, and a short name for it.
    fn rust_type(&mut self, t: &Json, deep: usize) -> Fit<(String, String)> {
        let (k, v) = t.only();
        match k {
            "primitive" if v.str() != "never" => Ok((v.str().into(), pascal(v.str()))),
            "borrowed_ref" if v["type"]["primitive"].str() == "str" => Ok(("&'_ str".into(), String::new())),
            "resolved_path" if tail(v["path"].str()) == "Vec" => {
                let (t, n) = self.rust_type(args(v).first().ok_or(GENERIC)?, deep)?;
                Ok((format!("Vec<{t}>"), n))
            }
            "resolved_path" => {
                if tail(v["path"].str()) == "String" {
                    return Ok(("String".into(), "String".into()));
                }
                let n = self.class(v, deep)?;
                Ok((self.classes[n].path.clone(), self.classes[n].name.clone()))
            }
            _ => Err(GENERIC),
        }
    }

    /// Something that goes from Xoco to Rust, called `n`.
    fn into(&mut self, t: &Json, bounds: &HashMap<String, Vec<Json>>, n: &str, top: bool) -> Fit<Way> {
        let way = |x: &str, r: &str, p: String| Ok(Way { xoco: x.into(), rust: r.into(), pass: p, mode: "" });
        let (k, v) = t.only();
        match k {
            "primitive" => match v.str() {
                w if WHOLE.contains(&w) => way("Int", w, n.into()),
                w @ ("f32" | "f64") => way("Float", w, n.into()),
                "bool" => way("Bool", "bool", n.into()),
                "char" => way("Char", "char", n.into()),
                _ => Err(ELSE),
            },
            "generic" => {
                let b = bounds.get(v.str()).cloned().ok_or(GENERIC)?;
                self.bound(&b, bounds, n, top)
            }
            "impl_trait" => self.bound(v.list(), bounds, n, top),
            "borrowed_ref" => {
                let q = &v["type"];
                let changes = v["is_mutable"].is();
                if q["primitive"].str() == "str" {
                    return if changes { Err(ELSE) } else { way("String", "&str", n.into()) };
                }
                if let Some(p) = q["resolved_path"].some() {
                    match tail(p["path"].str()) {
                        "Path" | "OsStr" if !changes => return way("String", if tail(p["path"].str()) == "Path" { "&std::path::Path" } else { "&std::ffi::OsStr" }, n.into()),
                        _ => {}
                    }
                    if self.say.contains_key(&p["id"].id()) {
                        let c = self.class(p, 0)?;
                        let c = &self.classes[c];
                        return match (&c.sort, changes) {
                            (Sort::Seen(_), _) => Err(VIEW),
                            (Sort::Names(..), false) => Ok(Way { xoco: c.name.clone(), rust: c.path.clone(), pass: format!("&{n}"), mode: "" }),
                            (Sort::Names(..), true) => Err(ELSE),
                            (_, true) if top => Ok(Way { xoco: c.name.clone(), rust: format!("&mut {}", c.name), pass: n.into(), mode: if c.sort == Sort::Value { "mut " } else { "" } }),
                            (Sort::Thing, _) if !top => Err("they need a list of things from outside"),
                            _ => way(&c.name.clone(), &format!("&{}", c.name), n.into()),
                        };
                    }
                }
                if changes {
                    // Only what is read from can be given as bytes.
                    return if q["generic"].some().is_some() { self.into(q, bounds, n, top).and_then(|w| if w.pass.contains("Cursor") { Ok(Way { pass: format!("&mut {}", w.pass), ..w }) } else { Err(ELSE) }) } else { Err(ELSE) };
                }
                if !top {
                    return Err(VIEW);
                }
                let q = if let Some(s) = q["slice"].some() { vec_of(s) } else { q.clone() };
                let w = self.into(&q, bounds, n, top)?;
                if w.pass == n { Ok(Way { pass: format!("&{n}"), ..w }) } else if w.pass == format!("{n}.clone()") { Ok(Way { pass: n.into(), ..w }) } else { Ok(Way { pass: format!("&{}", w.pass), ..w }) }
            }
            "array" => {
                let w = self.into(&v["type"], bounds, n, false)?;
                let len = v["len"].str();
                if !len.chars().all(|c| c.is_ascii_digit()) || w.pass != n {
                    return Err(ELSE);
                }
                way(&format!("List<{}>", w.xoco), &format!("[{}; {len}]", w.rust), n.into())
            }
            "tuple" => {
                let all = v.list().iter().map(|x| self.into(x, bounds, n, false)).collect::<Fit<Vec<_>>>()?;
                if all.len() < 2 || all.len() > 6 || all.iter().any(|w| w.pass != n) {
                    return Err(ELSE);
                }
                way(&format!("({})", join(&all, |w| &w.xoco)), &format!("({})", join(&all, |w| &w.rust)), n.into())
            }
            "resolved_path" => {
                let name = tail(v["path"].str());
                if self.say.contains_key(&v["id"].id()) {
                    let c = self.class(v, 0)?;
                    let c = &self.classes[c];
                    return match &c.sort {
                        Sort::Seen(_) => Err(VIEW),
                        Sort::Names(..) => way(&c.name, &c.path, n.into()),
                        Sort::Value if top => way(&c.name, &format!("&{}", c.name), format!("{n}.clone()")),
                        Sort::Value => way(&c.name, &c.name, n.into()),
                        Sort::Thing if top => Ok(Way { xoco: c.name.clone(), rust: c.name.clone(), pass: n.into(), mode: "own " }),
                        Sort::Thing => Err("they need a list of things from outside"),
                    };
                }
                let a = args(v);
                match name {
                    "String" => way("String", "String", n.into()),
                    "PathBuf" => way("String", "std::path::PathBuf", n.into()),
                    "OsString" => way("String", "std::ffi::OsString", n.into()),
                    "Cow" if a[0]["primitive"].str() == "str" => way("String", "String", format!("{n}.into()")),
                    "Duration" => way("Float", "std::time::Duration", n.into()),
                    "Box" if a[0]["primitive"].str() == "str" => way("String", "Box<str>", n.into()),
                    "Box" if a[0]["dyn_trait"].some().is_some() => Err(GENERIC),
                    "Box" => {
                        let w = self.into(&a[0], bounds, n, top)?;
                        Ok(Way { pass: format!("Box::new({})", w.pass), ..w })
                    }
                    "Option" => {
                        let q = &a[0]["borrowed_ref"]["type"];
                        if let Some(s) = q["slice"].some() {
                            let w = self.into(&vec_of(s), bounds, n, false)?;
                            return way(&format!("{}?", w.xoco), &format!("Option<{}>", w.rust), format!("{n}.as_deref()"));
                        }
                        let w = self.into(&a[0], bounds, n, false)?;
                        if w.pass != n || w.xoco.ends_with('?') || w.xoco.contains("->") {
                            return Err(ELSE);
                        }
                        way(&format!("{}?", w.xoco), &format!("Option<{}>", w.rust), n.into())
                    }
                    "Vec" => {
                        let w = self.into(&a[0], bounds, n, false)?;
                        if w.pass != n || w.xoco.contains("->") { Err(ELSE) } else { way(&format!("List<{}>", w.xoco), &format!("Vec<{}>", w.rust), n.into()) }
                    }
                    "HashSet" | "BTreeSet" => {
                        let w = self.key(&a[0], bounds, n)?;
                        way(&format!("Set<{}>", w.xoco), &format!("std::collections::{name}<{}>", w.rust), n.into())
                    }
                    "HashMap" | "BTreeMap" if a.len() >= 2 => {
                        let (w, x) = (self.key(&a[0], bounds, n)?, self.into(&a[1], bounds, n, false)?);
                        if x.pass != n {
                            return Err(ELSE);
                        }
                        way(&format!("Map<{}, {}>", w.xoco, x.xoco), &format!("std::collections::{name}<{}, {}>", w.rust, x.rust), n.into())
                    }
                    _ => Err(OTHER),
                }
            }
            _ => Err(ELSE),
        }
    }

    fn key(&mut self, t: &Json, bounds: &HashMap<String, Vec<Json>>, n: &str) -> Fit<Way> {
        let w = self.into(t, bounds, n, false)?;
        if w.pass == n && ["Int", "String", "Char", "Bool"].contains(&w.xoco.as_str()) { Ok(w) } else { Err(ELSE) }
    }

    /// A type that the caller chooses: take the one that is easiest in Xoco.
    fn bound(&mut self, bs: &[Json], bounds: &HashMap<String, Vec<Json>>, n: &str, top: bool) -> Fit<Way> {
        let way = |x: &str, r: &str, p: String| Ok(Way { xoco: x.into(), rust: r.into(), pass: p, mode: "" });
        let mut inner = bounds.clone();
        inner.retain(|_, b| b != bs);
        let kept = bs.iter().any(|b| b["outlives"].str() == "'static" || tail(b["trait_bound"]["trait"]["path"].str()) == "Send");
        let mut reads = false;
        for b in bs {
            let t = &b["trait_bound"]["trait"];
            let name = tail(t["path"].str());
            let a = args(t);
            match name {
                "AsRef" | "Borrow" if a.len() == 1 => {
                    let q = &a[0];
                    if q["primitive"].str() == "str" || ["Path", "OsStr"].contains(&tail(q["resolved_path"]["path"].str())) {
                        return way("String", "&str", n.into());
                    }
                    let q = if let Some(s) = q["slice"].some() { vec_of(s) } else { q.clone() };
                    return self.into(&q, &inner, n, top);
                }
                "Into" if a.len() == 1 => {
                    let w = match self.into(&a[0], &inner, n, top) {
                        Ok(w) => w,
                        // `wrap(text, 20)`: something simple that it can be made from.
                        Err(why) => {
                            let from: Vec<Json> = self.impls(&a[0]["resolved_path"]).iter().filter(|(im, _)| tail(im["trait"]["path"].str()) == "From").filter_map(|(im, env)| self.known_as(args(&im["trait"]).first()?, env).ok()).filter(|t| t["primitive"].some().is_some() || t["borrowed_ref"]["type"]["primitive"].str() == "str").collect();
                            return from.iter().find_map(|t| self.into(t, &inner, n, top).ok()).ok_or(why);
                        }
                    };
                    return if w.xoco == "String" && w.pass != n { way("String", "String", n.into()) } else { Ok(w) };
                }
                "ToString" | "Display" => return way("String", "&str", n.into()),
                "Fn" | "FnMut" | "FnOnce" => {
                    let f = &t["args"]["parenthesized"];
                    let ins = f["inputs"].list().iter().enumerate().map(|(i, x)| self.back(x, &format!("x{i}"), 1)).collect::<Fit<Vec<_>>>()?;
                    if ins.len() > 3 || ins.iter().any(|b| b.throws) {
                        return Err(ELSE);
                    }
                    let (rx, rr) = match f["output"].some() {
                        None => ("Unit".to_string(), "()".to_string()),
                        Some(o) if o["tuple"] == Json::List(vec![]) => ("Unit".into(), "()".into()),
                        Some(o) => {
                            let w = self.into(o, &inner, n, false)?;
                            if w.pass != n || w.rust.contains('&') {
                                return Err(ELSE);
                            }
                            (w.xoco, w.rust)
                        }
                    };
                    let names: Vec<String> = (0..ins.len()).map(|i| format!("x{i}")).collect();
                    return Ok(Way {
                        xoco: format!("({}) -> {rx}", join(&ins, |b| &b.xoco)),
                        rust: format!("Box<dyn Fn({}) -> {rr} + {}>", join(&ins, |b| &b.rust), if kept { "Send + Sync" } else { "'_" }),
                        pass: format!("{}|{}| {n}({})", if kept { "move " } else { "" }, names.join(", "), join(&ins, |b| &b.make)),
                        mode: if kept { "own " } else { "" },
                    });
                }
                "IntoIterator" | "Iterator" => {
                    let item = t["args"]["angle_bracketed"]["constraints"].list().iter().find(|c| c["name"].str() == "Item");
                    let it = item.map(|c| c["binding"]["equality"]["type"].clone()).filter(|c| c.some().is_some()).ok_or(GENERIC)?;
                    let w = self.into(&vec_of(&it), &inner, n, false)?;
                    return Ok(if name == "Iterator" { Way { pass: format!("{n}.into_iter()"), ..w } } else { w });
                }
                "Read" | "BufRead" | "Seek" => reads = true,
                "Write" => return Err(STREAM),
                "Sized" | "Clone" | "Send" | "Sync" | "Unpin" | "" | "Copy" | "Debug" => {}
                _ => {
                    // A trait of the library itself: text often has it.
                    let id = t["id"].id();
                    let std = ["std", "core", "alloc"].contains(&self.paths[id.as_str()]["path"].list().first().map_or("", |p| p.str()));
                    let first = self.having.get(&id).filter(|_| !std).and_then(|v| v.first()).cloned();
                    return match first { Some(t) => self.into(&t, &inner, n, top), None => Err(GENERIC) };
                }
            }
        }
        if reads { way("List<Int>", "Vec<u8>", format!("std::io::Cursor::new({n})")) } else { Err(GENERIC) }
    }

    /// Something that comes from Rust; `e` is how to get it.
    fn back(&mut self, t: &Json, e: &str, deep: usize) -> Fit<Back> {
        let back = |x: &str, r: &str, m: String| Ok(Back { xoco: x.into(), rust: r.into(), make: m, throws: false });
        if deep > 5 {
            return Err(ELSE);
        }
        let (k, v) = t.only();
        match k {
            "primitive" => match v.str() {
                w if WHOLE.contains(&w) => back("Int", "i64", format!("<_ as rt::Out<i64>>::taken({e})")),
                "f32" | "f64" => back("Float", "f64", format!("<_ as rt::Out<f64>>::taken({e})")),
                w @ ("bool" | "char") => back(if w == "bool" { "Bool" } else { "Char" }, w, e.into()),
                "str" => back("String", "String", format!("{e}.to_string()")),
                _ => Err(ELSE),
            },
            "borrowed_ref" => {
                let q = &v["type"];
                let (k2, w) = q.only();
                match k2 {
                    "primitive" if w.str() == "str" => back("String", "String", format!("{e}.to_string()")),
                    "primitive" => self.back(q, &format!("(*{e})"), deep),
                    "slice" | "array" => {
                        let el = if k2 == "slice" { w } else { &w["type"] };
                        let b = self.back(&lent(el), "x", deep + 1)?;
                        if b.throws { Err(ELSE) } else { back(&format!("List<{}>", b.xoco), &format!("Vec<{}>", b.rust), format!("{e}.iter().map(|x| {}).collect::<Vec<_>>()", b.make)) }
                    }
                    "borrowed_ref" => self.back(q, &format!("(*{e})"), deep),
                    "resolved_path" => {
                        let name = tail(w["path"].str());
                        if self.say.contains_key(&w["id"].id()) {
                            let c = self.class(w, deep)?;
                            let c = &self.classes[c];
                            return match c.sort {
                                Sort::Thing => Err("they lend something that cannot be copied"),
                                Sort::Seen(_) => Err(VIEW),
                                _ => {
                                    let r = if c.sort == Sort::Value { c.name.clone() } else { c.name.clone() };
                                    let m = if c.sort == Sort::Value { format!("{e}.clone()") } else { format!("see_{}({e})", c.name) };
                                    back(&c.name, &r, m)
                                }
                            };
                        }
                        let a = args(w);
                        match name {
                            "Path" | "PathBuf" | "OsStr" | "OsString" => back("String", "String", format!("<_ as rt::Out<rt::XStr>>::taken({e}).as_str().to_string()")),
                            "String" | "Cow" | "IpAddr" | "Ipv4Addr" | "Ipv6Addr" | "SocketAddr" => self.back(q, e, deep),
                            "Duration" => self.back(q, &format!("(*{e})"), deep),
                            "Box" => self.back(&lent(&a[0]), &format!("(**{e})"), deep),
                            "Option" => self.list("?", &lent(&a[0]), &format!("{e}.as_ref()"), deep),
                            "Vec" | "VecDeque" | "HashSet" | "BTreeSet" => self.list(name, &lent(&a[0]), &format!("{e}.iter()"), deep),
                            "HashMap" | "BTreeMap" if a.len() >= 2 => self.map(&lent(&a[0]), &lent(&a[1]), &format!("{e}.iter()"), deep),
                            _ => Err(OTHER),
                        }
                    }
                    "generic" => Err(GENERIC),
                    _ => Err(ELSE),
                }
            }
            "array" if !v["len"].str().chars().all(|c| c.is_ascii_digit()) => Err(GENERIC),
            "array" => self.list("Vec", &v["type"], &format!("{e}.into_iter()"), deep),
            "tuple" => {
                let l = v.list();
                if l.is_empty() {
                    return back("Unit", "()", e.into());
                }
                if l.len() < 2 || l.len() > 6 {
                    return Err(ELSE);
                }
                let all = l.iter().enumerate().map(|(i, x)| self.back(x, &format!("t.{i}"), deep + 1)).collect::<Fit<Vec<_>>>()?;
                if all.iter().any(|b| b.throws) {
                    return Err(ELSE);
                }
                back(&format!("({})", join(&all, |b| &b.xoco)), &format!("({})", join(&all, |b| &b.rust)), format!("{{ let t = {e}; ({}) }}", join(&all, |b| &b.make)))
            }
            "impl_trait" => {
                for b in v.list() {
                    let t = &b["trait_bound"]["trait"];
                    if ["Iterator", "IntoIterator", "DoubleEndedIterator", "ExactSizeIterator"].contains(&tail(t["path"].str())) {
                        let item = t["args"]["angle_bracketed"]["constraints"].list().iter().find(|c| c["name"].str() == "Item").map(|c| c["binding"]["equality"]["type"].clone()).ok_or(GENERIC)?;
                        return self.list("Vec", &item, &format!("{e}.into_iter()"), deep);
                    }
                    if tail(t["path"].str()) == "Display" {
                        return back("String", "String", format!("{e}.to_string()"));
                    }
                }
                Err(GENERIC)
            }
            "resolved_path" => {
                let name = tail(v["path"].str());
                if self.say.contains_key(&v["id"].id()) {
                    // What walks through a borrowed thing becomes a list.
                    let c = self.class(v, deep)?;
                    if matches!(self.classes[c].sort, Sort::Seen(_)) {
                        let whole = Json::Map([("resolved_path".to_string(), v.clone())].into());
                        let walks = self.impls(v).iter().find(|(i, _)| tail(i["trait"]["path"].str()) == "Iterator").map(|(i, _)| i["trait"]["id"].id());
                        if let Some(item) = walks.and_then(|w| self.assoc(&whole, "Item", &w)) {
                            return self.list("Vec", &item, e, deep);
                        }
                    }
                    let c = &self.classes[c];
                    return match &c.sort {
                        Sort::Seen(f) if f.is_empty() => Err(VIEW),
                        Sort::Seen(_) | Sort::Names(..) => {
                            let borrow = if matches!(c.sort, Sort::Seen(_)) { "" } else { "&" };
                            back(&c.name, &c.name, format!("see_{}({borrow}{e})", c.name))
                        }
                        _ => back(&c.name, &c.name, e.into()),
                    };
                }
                let a = args(v);
                match name {
                    "String" | "IpAddr" | "Ipv4Addr" | "Ipv6Addr" | "SocketAddr" => back("String", "String", format!("{e}.to_string()")),
                    "Cow" if a.first().is_some_and(|a| a["primitive"].str() == "str") => back("String", "String", format!("{e}.to_string()")),
                    "Cow" if a.first().is_some_and(|a| a["slice"].some().is_some()) => self.list("Vec", &a[0]["slice"], &format!("{e}.into_owned().into_iter()"), deep),
                    "PathBuf" | "OsString" => back("String", "String", format!("<_ as rt::Out<rt::XStr>>::taken({e}).as_str().to_string()")),
                    "Duration" => back("Float", "f64", format!("{e}.as_secs_f64()")),
                    "Ordering" => back("Int", "i64", format!("({e} as i64)")),
                    "NonZero" => back("Int", "i64", format!("<_ as rt::Out<i64>>::taken({e}.get())")),
                    "Box" if a.first().is_some_and(|a| a["primitive"].str() == "str") => back("String", "String", format!("{e}.to_string()")),
                    "Box" if a.first().is_some_and(|a| a["dyn_trait"].some().is_some()) => Err(GENERIC),
                    "Box" if !a.is_empty() => self.back(&a[0], &format!("(*{e})"), deep),
                    "Result" if !a.is_empty() => {
                        let b = self.back(&a[0], "x", deep + 1)?;
                        if b.throws || deep > 0 {
                            return Err(ELSE);
                        }
                        Ok(Back { xoco: b.xoco, rust: format!("Result<{}, String>", b.rust), make: format!("match {e} {{ Ok(x) => Ok({}), Err(e) => Err(oops!(e)) }}", b.make), throws: true })
                    }
                    "Option" if !a.is_empty() => {
                        if deep == 0 && tail(a[0]["resolved_path"]["path"].str()) == "Result" && !self.say.contains_key(&a[0]["resolved_path"]["id"].id()) {
                            let b = self.back(&args(&a[0]["resolved_path"])[0], "x", deep + 1)?;
                            if b.throws || b.xoco.ends_with('?') {
                                return Err(ELSE);
                            }
                            return Ok(Back { xoco: format!("{}?", b.xoco), rust: format!("Result<Option<{}>, String>", b.rust), make: format!("match {e} {{ None => Ok(None), Some(Ok(x)) => Ok(Some({})), Some(Err(e)) => Err(oops!(e)) }}", b.make), throws: true });
                        }
                        self.list("?", &a[0], e, deep)
                    }
                    "Vec" | "VecDeque" | "HashSet" | "BTreeSet" if !a.is_empty() => self.list(name, &a[0], &format!("{e}.into_iter()"), deep),
                    "HashMap" | "BTreeMap" if a.len() >= 2 => self.map(&a[0], &a[1], &format!("{e}.into_iter()"), deep),
                    _ => Err(OTHER),
                }
            }
            "generic" => Err(GENERIC),
            _ => Err(ELSE),
        }
    }

    /// Several of one kind: `kind` is `?` for a value that can be missing.
    fn list(&mut self, kind: &str, t: &Json, e: &str, deep: usize) -> Fit<Back> {
        let r = &t["resolved_path"];
        if deep == 0 && kind == "Vec" && tail(r["path"].str()) == "Result" && !self.say.contains_key(&r["id"].id()) {
            let b = self.back(args(r).first().ok_or(ELSE)?, "x", deep + 1)?;
            if b.throws {
                return Err(ELSE);
            }
            return Ok(Back { xoco: format!("List<{}>", b.xoco), rust: format!("Result<Vec<{}>, String>", b.rust), make: format!("{e}.map(|x| match x {{ Ok(x) => Ok({}), Err(e) => Err(oops!(e)) }}).collect()", b.make), throws: true });
        }
        let b = self.back(t, "x", deep + 1)?;
        if b.throws || b.xoco == "Unit" {
            return Err(ELSE);
        }
        let (xoco, rust, make) = match kind {
            "?" if b.xoco.ends_with('?') => return Err(ELSE),
            "?" => (format!("{}?", b.xoco), format!("Option<{}>", b.rust), format!("{e}.map(|x| {})", b.make)),
            "HashSet" | "BTreeSet" => {
                if !["Int", "String", "Char", "Bool"].contains(&b.xoco.as_str()) {
                    return Err(ELSE);
                }
                (format!("Set<{}>", b.xoco), format!("std::collections::BTreeSet<{}>", b.rust), format!("{e}.map(|x| {}).collect::<std::collections::BTreeSet<_>>()", b.make))
            }
            _ => (format!("List<{}>", b.xoco), format!("Vec<{}>", b.rust), format!("{e}.map(|x| {}).collect::<Vec<_>>()", b.make)),
        };
        Ok(Back { xoco, rust, make, throws: false })
    }

    fn map(&mut self, k: &Json, v: &Json, e: &str, deep: usize) -> Fit<Back> {
        let (a, b) = (self.back(k, "k", deep + 1)?, self.back(v, "x", deep + 1)?);
        if a.throws || b.throws || !["Int", "String", "Char", "Bool"].contains(&a.xoco.as_str()) {
            return Err(ELSE);
        }
        let r = format!("std::collections::BTreeMap<{}, {}>", a.rust, b.rust);
        Ok(Back { xoco: format!("Map<{}, {}>", a.xoco, b.xoco), make: format!("{e}.map(|(k, x)| ({}, {})).collect::<{r}>()", a.make, b.make), rust: r, throws: false })
    }

    /// One function. `me` is the class it belongs to, `call` how Rust says its name.
    #[allow(clippy::too_many_arguments)]
    fn fun(&mut self, key: &str, name: &str, f: &Json, docs_: &Json, env: &Env, im: Option<&Json>, me: Option<usize>, call: &str, pick: usize) -> Fit<Fun> {
        self.ways = 1;
        let g = &f["inner"]["function"];
        if g["header"]["is_unsafe"].is() {
            return Err("they are `unsafe`");
        }
        if g["header"]["is_async"].is() {
            return Err("they are `async`");
        }
        if self.bad.funs.contains(key) {
            return Err("the Rust compiler does not accept them this way");
        }
        let mut bounds: HashMap<String, Vec<Json>> = HashMap::new();
        for gs in im.into_iter().map(|i| &i["generics"]).chain([&g["generics"]]) {
            for p in gs["params"].list() {
                if p["kind"]["const"].some().is_some() {
                    return Err(GENERIC);
                }
                if p["kind"]["type"].some().is_some() && !env.contains_key(p["name"].str()) {
                    let b = p["kind"]["type"]["bounds"].list().iter().map(|b| self.known_as(b, env)).collect::<Fit<Vec<_>>>()?;
                    bounds.entry(p["name"].str().into()).or_default().extend(b);
                }
            }
            for w in gs["where_predicates"].list() {
                let w = &w["bound_predicate"];
                if let Some(b) = bounds.get(w["type"]["generic"].str()).cloned() {
                    let more = w["bounds"].list().iter().map(|b| self.known_as(b, env)).collect::<Fit<Vec<_>>>()?;
                    bounds.insert(w["type"]["generic"].str().into(), b.into_iter().chain(more).collect());
                }
            }
        }
        // Where any type with some trait would do, take those that the library has.
        let mut env = env.clone();
        let mut known: Vec<String> = bounds.keys().cloned().collect();
        known.sort();
        for g in known {
            let fits: Vec<Json> = bounds[&g]
                .iter()
                .filter_map(|b| {
                    let id = b["trait_bound"]["trait"]["id"].id();
                    let from = self.paths[id.as_str()]["path"].list().first().map_or("", |p| p.str());
                    self.having.get(&id).filter(|_| !["std", "core", "alloc"].contains(&from))
                })
                .next()
                .cloned()
                .unwrap_or_default();
            if fits.is_empty() {
                continue;
            }
            let given = g_used(&g, f);
            let at = if given && self.ways == 1 { pick } else { 0 };
            if given && self.ways == 1 {
                self.ways = fits.len().min(6);
            }
            env.insert(g.clone(), fits[at.min(fits.len() - 1)].clone());
            bounds.remove(&g);
        }
        let env = &env;
        let (mut params, mut rust, mut pass, mut head) = (vec![], vec![], vec![], String::new());
        let mut is_static = true;
        for (i, p) in g["sig"]["inputs"].list().iter().enumerate() {
            let (n, t) = (p.list()[0].str(), self.known_as(&p.list()[1], env)?);
            if n == "self" && i == 0 && me.is_some() {
                is_static = false;
                let c = &self.classes[me.ok_or(ELSE)?];
                let by = &t["borrowed_ref"];
                let (changes, whole) = (by["is_mutable"].is(), by.some().is_none());
                if whole && t != Json::Map([("resolved_path".to_string(), c.json.clone())].into()) {
                    return Err(ELSE);
                }
                match &c.sort {
                    Sort::Names(..) => {
                        if changes {
                            return Err(ELSE);
                        }
                        rust.push(format!("this: {}", c.path));
                        pass.push(if whole { "this".to_string() } else { "&this".into() });
                    }
                    Sort::Value => {
                        rust.push(format!("this: &{}{}", if changes { "mut " } else { "" }, c.name));
                        pass.push(if whole { "this.clone()".to_string() } else { "this".into() });
                        head = if changes { "mut ".into() } else { String::new() };
                    }
                    Sort::Thing => {
                        rust.push(if whole { format!("this: {}", c.name) } else { format!("this: &mut {}", c.name) });
                        pass.push("this".into());
                        head = if whole { "own ".into() } else { String::new() };
                    }
                    Sort::Seen(_) => return Err(VIEW),
                }
                continue;
            }
            let w = self.into(&t, &bounds, &format!("a{i}"), true)?;
            let mut n = if n == "self" { "text".into() } else { camel(n) };
            if n.is_empty() || !n.chars().all(|c| c.is_alphanumeric() || c == '_') || n.starts_with('_') {
                n = if params.is_empty() { "value".into() } else { format!("value{}", params.len() + 1) };
            }
            while params.iter().any(|p: &(String, String)| p.0.ends_with(&format!(" {n}")) || p.0 == n) {
                n += "2";
            }
            params.push((format!("{}{n}", w.mode), w.xoco));
            rust.push(format!("a{i}: {}", w.rust));
            pass.push(w.pass);
        }
        let out = &g["sig"]["output"];
        let run = format!("{call}({})", pass.join(", "));
        let mine = me.map(|m| Json::Map([("resolved_path".to_string(), self.classes[m].json.clone())].into()));
        let b = if out.some().is_none() {
            Back { xoco: "Unit".into(), rust: "()".into(), make: run, throws: false }
        } else {
            let t = self.known_as(out, env)?;
            if t["borrowed_ref"]["is_mutable"].is() {
                if Some(&t["borrowed_ref"]["type"]) != mine.as_ref() || is_static {
                    return Err("they give out a place to change");
                }
                // `this.set(1).set(2)` in Rust; in Xoco these are two lines.
                Back { xoco: "Unit".into(), rust: "()".into(), make: format!("{{ {run}; }}"), throws: false }
            } else {
                self.back(&t, &run, 0)?
            }
        };
        let ret = if b.xoco == "Unit" { String::new() } else { b.xoco.clone() };
        let made = me.is_some_and(|m| self.classes[m].name == b.xoco && matches!(self.classes[m].sort, Sort::Value | Sort::Thing));
        let (name, head, ret) = if is_static && me.is_some() && name == "new" && made {
            ("new".to_string(), "constructor".to_string(), String::new())
        } else {
            let n = if name == "new" { "make".into() } else { name.to_string() };
            (n, format!("{head}{}fun", if is_static && me.is_some() { "static " } else { "" }), ret)
        };
        let ret = format!("{}{}", if ret.is_empty() { ret } else { format!(": {ret}") }, if b.throws { " throws String" } else { "" });
        Ok(Fun { key: key.into(), name, head, params, ret, docs: docs(docs_, if me.is_some() { "    " } else { "" }), body: format!("({}) -> {} {{ {} }}", rust.join(", "), b.rust, b.make) })
    }

    fn keep(&mut self, all: &mut Vec<Fun>, key: &str, f: Fit<Fun>) {
        match f {
            Ok(f) => {
                let same = |g: &Fun| g.name == f.name && g.params.len() == f.params.len() && g.params.iter().zip(&f.params).all(|(a, b)| a.1 == b.1);
                if !all.iter().any(same) {
                    all.push(f);
                }
            }
            Err(why) => self.left.entry(why).or_default().push(key.to_string()),
        }
    }

    /// Something small that Rust has in another form.
    fn extra(&mut self, all: &mut Vec<Fun>, c: usize, head: &str, name: &str, params: &[(String, Way)], ret: Fit<Back>) {
        let Ok(b) = ret else { return };
        let key = format!("{}.{name}({})", self.classes[c].name, params.iter().map(|p| p.1.xoco.as_str()).collect::<Vec<_>>().join(", "));
        if self.bad.funs.contains(&key) {
            return;
        }
        let this = match &self.classes[c].sort {
            Sort::Names(..) => format!("this: {}", self.classes[c].path),
            Sort::Value => format!("this: &{}{}", if head.contains("mut") { "mut " } else { "" }, self.classes[c].name),
            _ => format!("this: {}{}", if head.contains("own") { "" } else { "&mut " }, self.classes[c].name),
        };
        let mut rust: Vec<String> = if head.contains("static") || head == "constructor" { vec![] } else { vec![this] };
        rust.extend(params.iter().enumerate().map(|(i, p)| format!("a{i}: {}", p.1.rust)));
        let ret = if head == "constructor" || b.xoco == "Unit" { String::new() } else { format!(": {}", b.xoco) } + if b.throws { " throws String" } else { "" };
        let f = Fun { key: key.clone(), name: name.into(), head: head.into(), params: params.iter().map(|p| (format!("{}{}", p.1.mode, p.0), p.1.xoco.clone())).collect(), ret, docs: String::new(), body: format!("({}) -> {} {{ {} }}", rust.join(", "), b.rust, b.make) };
        self.keep(all, &key, Ok(f));
    }

    fn methods(&mut self, c: usize) -> Vec<Fun> {
        let mut all = vec![];
        if matches!(self.classes[c].sort, Sort::Seen(_)) {
            return all;
        }
        let (name, path, json) = (self.classes[c].name.clone(), self.classes[c].path.clone(), self.classes[c].json.clone());
        let whole = Json::Map([("resolved_path".to_string(), json.clone())].into());
        let none = HashMap::new();
        let impls: Vec<(Json, Env)> = self.impls(&json).into_iter().map(|(i, e)| (i.clone(), e)).collect();
        // Its own functions first, then those of the library's traits.
        for own in [true, false] {
            for (im, env) in &impls {
                let of = &im["trait"];
                if own != of.some().is_none() || (!own && !self.say.contains_key(&of["id"].id())) {
                    continue;
                }
                let mut items: Vec<String> = im["items"].list().iter().map(|i| i.id()).collect();
                let mut call = format!("<{path}>");
                if !own {
                    if !args(of).is_empty() {
                        continue;
                    }
                    let id = of["id"].id();
                    call = format!("<{path} as {}>", self.say[&id]);
                    let given: Vec<String> = im["provided_trait_methods"].list().iter().map(|n| n.str().to_string()).collect();
                    let all = self.item(&id)["inner"]["trait"]["items"].list().iter().map(|i| i.id()).collect::<Vec<_>>();
                    let have: Vec<String> = items.iter().map(|i| self.item(i)["name"].str().to_string()).collect();
                    items.extend(all.into_iter().filter(|i| {
                        let n = self.item(i)["name"].str().to_string();
                        given.contains(&n) && !have.contains(&n)
                    }));
                }
                for i in items {
                    let f = self.item(&i).clone();
                    let n = f["name"].str().to_string();
                    let hidden = f["attrs"].list().iter().any(|a| a.str().contains("hidden") || a["other"].str().contains("hidden"));
                    if f["deprecation"].some().is_some() || hidden || (own && f["visibility"].str() != "public") {
                        continue;
                    }
                    let key = format!("{name}.{n}");
                    if f["inner"]["function"].some().is_some() {
                        let mut pick = 0;
                        loop {
                            let key = if pick == 0 { key.clone() } else { format!("{key} ({})", pick + 1) };
                            let r = self.fun(&key, &camel(&n), &f, &f["docs"], env, Some(im), Some(c), &format!("{call}::{n}"), pick);
                            pick += 1;
                            if r.is_ok() || pick == 1 {
                                self.keep(&mut all, &key, r);
                            }
                            if pick >= self.ways {
                                break;
                            }
                        }
                    } else if own && f["inner"]["assoc_const"].some().is_some() {
                        let b = self.known_as(&f["inner"]["assoc_const"]["type"], env).and_then(|t| self.back(&t, &format!("{call}::{n}"), 0));
                        self.extra(&mut all, c, "static fun", &n, &[], b);
                    }
                }
            }
        }
        // Fields that everyone can see.
        let kind = self.item(&self.classes[c].id)["inner"]["struct"]["kind"]["plain"].clone();
        let env = self.classes[c].env.clone();
        let mut fields = vec![];
        for f in kind["fields"].list() {
            let f = self.item(&f.id()).clone();
            if f["visibility"].str() != "public" {
                continue;
            }
            let Ok(t) = self.known_as(&f["inner"]["struct_field"], &env) else { continue };
            let n = f["name"].str().to_string();
            let b = self.back(&lent(&t), &format!("(&this.{n})"), 1);
            self.extra(&mut all, c, "fun", &camel(&n), &[], b);
            fields.push((n, t));
        }
        let complete = !kind["has_stripped_fields"].is() && fields.len() == kind["fields"].list().len() && !fields.is_empty();
        if complete && !all.iter().any(|f| f.head == "constructor") {
            let ways: Fit<Vec<(String, Way)>> = fields.iter().enumerate().map(|(i, (n, t))| self.into(t, &none, &format!("a{i}"), true).map(|w| (camel(n), w))).collect();
            if let Ok(ways) = ways {
                let set: Vec<String> = ways.iter().zip(&fields).map(|(w, f)| format!("{}: {}", f.0, w.1.pass)).collect();
                let plain = path.split('<').next().unwrap();
                let b = Back { xoco: name.clone(), rust: name.clone(), make: format!("{plain} {{ {} }}", set.join(", ")), throws: false };
                self.extra(&mut all, c, "constructor", "new", &ways, Ok(b));
            }
        }
        // The cases of an enum with something inside.
        let is_names = matches!(self.classes[c].sort, Sort::Names(..));
        let cases: Vec<Json> = if is_names { vec![] } else { self.item(&self.classes[c].id)["inner"]["enum"]["variants"].list().iter().map(|v| self.item(&v.id()).clone()).collect() };
        let plain = path.split('<').next().unwrap().to_string();
        let mut arms = String::new();
        for v in &cases {
            let (n, k) = (v["name"].str().to_string(), &v["inner"]["variant"]["kind"]);
            write!(arms, "{plain}::{n} {{ .. }} => {n:?}, ").unwrap();
            let got = Back { xoco: name.clone(), rust: name.clone(), make: String::new(), throws: false };
            if k.str() == "plain" {
                self.extra(&mut all, c, "static fun", &camel(&n), &[], Ok(Back { make: format!("{plain}::{n}"), ..got }));
                continue;
            }
            let fs: Vec<Json> = k["tuple"].list().iter().map(|f| self.item(&f.id())["inner"]["struct_field"].clone()).collect();
            let fs: Fit<Vec<Json>> = fs.iter().map(|t| self.known_as(t, &env)).collect();
            let Ok(fs) = fs else { continue };
            if fs.is_empty() || k["tuple"].some().is_none() {
                continue;
            }
            let ways: Fit<Vec<(String, Way)>> = fs.iter().enumerate().map(|(i, t)| self.into(t, &none, &format!("a{i}"), true).map(|w| (if i == 0 { "value".to_string() } else { format!("value{}", i + 1) }, w))).collect();
            if let Ok(ways) = ways {
                let make = format!("{plain}::{n}({})", ways.iter().map(|w| w.1.pass.as_str()).collect::<Vec<_>>().join(", "));
                self.extra(&mut all, c, "static fun", &camel(&n), &ways, Ok(Back { make, ..got }));
            }
            if fs.len() == 1 {
                if let Ok(b) = self.back(&lent(&fs[0]), "x", 1) {
                    if !b.xoco.ends_with('?') {
                        let b = Back { xoco: format!("{}?", b.xoco), rust: format!("Option<{}>", b.rust), make: format!("match this {{ {plain}::{n}(x) => Some({}), _ => None }}", b.make), throws: false };
                        self.extra(&mut all, c, "fun", &format!("as{}", pascal(&n)), &[], Ok(b));
                    }
                }
            }
        }
        if !cases.is_empty() {
            let more = self.item(&self.classes[c].id)["attrs"].list().iter().any(|a| a.only().0 == "non_exhaustive" || a.str().contains("non_exhaustive")) || self.item(&self.classes[c].id)["inner"]["enum"]["has_stripped_variants"].is();
            let b = Back { xoco: "String".into(), rust: "String".into(), make: format!("(match this {{ {arms}{} }}).to_string()", if more { "_ => \"Other\"" } else { "" }), throws: false };
            self.extra(&mut all, c, "fun", "caseName", &[], Ok(b));
        }
        // What Rust says with traits of its own.
        let value = self.classes[c].sort == Sort::Value;
        let text = || Way { xoco: "String".into(), rust: "&str".into(), pass: "a0".into(), mode: "" };
        for (im, env) in &impls {
            let of = &im["trait"];
            let t = tail(of["path"].str());
            let a: Vec<Json> = args(of).iter().filter_map(|x| self.known_as(x, env).ok()).collect();
            match t {
                "FromStr" => {
                    let b = Back { xoco: name.clone(), rust: format!("Result<{name}, String>"), make: format!("a0.parse::<{path}>().map_err(|e| oops!(e))"), throws: true };
                    let b = if is_names { Back { rust: format!("Result<{name}, String>"), make: format!("match a0.parse::<{path}>() {{ Ok(x) => Ok(see_{name}(&x)), Err(e) => Err(oops!(e)) }}"), ..b } } else { b };
                    self.extra(&mut all, c, "static fun", "parse", &[("text".into(), text())], Ok(b));
                }
                "Default" if !is_names && !all.iter().any(|f| f.head == "constructor" && f.params.is_empty()) => {
                    let b = Back { xoco: name.clone(), rust: name.clone(), make: format!("<{path} as Default>::default()"), throws: false };
                    self.extra(&mut all, c, "constructor", "new", &[], Ok(b));
                }
                "Display" if !value => {
                    self.extra(&mut all, c, "fun", "toString", &[], Ok(Back { xoco: "String".into(), rust: "String".into(), make: "this.to_string()".into(), throws: false }));
                }
                "Ord" if value => {
                    let w = Way { xoco: name.clone(), rust: format!("&{name}"), pass: "a0".into(), mode: "" };
                    self.extra(&mut all, c, "fun", "compareTo", &[("other".into(), w)], Ok(Back { xoco: "Int".into(), rust: "i64".into(), make: "(Ord::cmp(this, a0) as i64)".into(), throws: false }));
                }
                "Iterator" => {
                    if let Some(item) = self.assoc(&whole, "Item", &of["id"].id()) {
                        let maybe = Json::Map([("resolved_path".to_string(), Json::Map([("path".to_string(), Json::Str("Option".into())), ("args".to_string(), wrap_args(&item))].into()))].into());
                        let b = self.back(&maybe, "Iterator::next(this)", 0);
                        self.extra(&mut all, c, if value { "mut fun" } else { "fun" }, "next", &[], b);
                    }
                }
                "IntoIterator" if im["for"]["resolved_path"].some().is_some() && !is_names => {
                    if let Some(item) = self.assoc(&whole, "Item", &of["id"].id()) {
                        let b = self.list("Vec", &item, if value { "this.clone().into_iter()" } else { "this.into_iter()" }, 0);
                        self.extra(&mut all, c, if value { "fun" } else { "own fun" }, "toList", &[], b);
                    }
                }
                "Add" | "Sub" | "Mul" | "Div" | "Rem" if value => {
                    let (n, sign) = match t {
                        "Add" => ("plus", "+"),
                        "Sub" => ("minus", "-"),
                        "Mul" => ("times", "*"),
                        "Div" => ("div", "/"),
                        _ => ("rem", "%"),
                    };
                    let other = a.first().cloned().unwrap_or(whole.clone());
                    let Ok(w) = self.into(&other, &none, "a0", true) else { continue };
                    let out = im["items"].list().iter().map(|i| &self.item(&i.id())["inner"]["assoc_type"]["type"]).find(|t| t.some().is_some()).and_then(|t| self.known_as(t, env).ok());
                    let Some(out) = out else { continue };
                    let b = self.back(&out, &format!("(this.clone() {sign} {})", w.pass), 1);
                    self.extra(&mut all, c, "fun", n, &[("other".into(), w)], b);
                }
                "From" | "TryFrom" if a.len() == 1 && !is_names => {
                    let mut open: HashMap<String, Vec<Json>> = HashMap::new();
                    for p in im["generics"]["params"].list().iter().filter(|p| p["kind"]["type"].some().is_some() && !env.contains_key(p["name"].str())) {
                        open.insert(p["name"].str().into(), p["kind"]["type"]["bounds"].list().to_vec());
                    }
                    for w in im["generics"]["where_predicates"].list().iter().map(|w| &w["bound_predicate"]) {
                        if let Some(b) = open.get_mut(w["type"]["generic"].str()) {
                            b.extend(w["bounds"].list().iter().cloned());
                        }
                    }
                    let Ok(w) = self.into(&a[0], &open, "a0", true) else { continue };
                    let b = if t == "From" {
                        Back { xoco: name.clone(), rust: name.clone(), make: format!("<{path}>::from({})", w.pass), throws: false }
                    } else {
                        Back { xoco: name.clone(), rust: format!("Result<{name}, String>"), make: format!("<{path}>::try_from({}).map_err(|e| oops!(e))", w.pass), throws: true }
                    };
                    self.extra(&mut all, c, "static fun", if t == "From" { "from" } else { "tryFrom" }, &[("value".into(), w)], Ok(b));
                }
                _ => {}
            }
        }
        all
    }
}

fn l_short(all: &[(String, Json)], p: &Json) -> Option<String> {
    all.iter().find(|(_, t)| t["id"] == p["id"] && args(t) == args(p)).map(|s| s.0.clone())
}

fn join<T>(v: &[T], f: impl Fn(&T) -> &String) -> String {
    v.iter().map(|x| f(x).as_str()).collect::<Vec<_>>().join(", ")
}
fn wrap_args(t: &Json) -> Json {
    let m = |k: &str, v: Json| Json::Map([(k.to_string(), v)].into());
    m("angle_bracketed", m("args", Json::List(vec![m("type", t.clone())])))
}
/// Is the type parameter `g` in what a function takes?
fn g_used(g: &str, f: &Json) -> bool {
    fn has(t: &Json, g: &str) -> bool {
        match t {
            Json::Map(m) => m.get("generic").is_some_and(|x| x.str() == g) || m.values().any(|x| has(x, g)),
            Json::List(l) => l.iter().any(|x| has(x, g)),
            _ => false,
        }
    }
    has(&f["inner"]["function"]["sig"]["inputs"], g)
}
fn vec_of(t: &Json) -> Json {
    Json::Map([("resolved_path".to_string(), Json::Map([("path".to_string(), Json::Str("Vec".into())), ("args".to_string(), wrap_args(t))].into()))].into())
}
fn lent(t: &Json) -> Json {
    if t["borrowed_ref"].some().is_some() {
        return t.clone();
    }
    Json::Map([("borrowed_ref".to_string(), Json::Map([("is_mutable".to_string(), Json::Bool(false)), ("type".to_string(), t.clone())].into()))].into())
}

/// Does `what` fit the pattern of an `impl<T> ... for Pattern<T>`?
fn matches(pattern: &Json, what: &Json, env: &mut Env) -> bool {
    if let Some(g) = pattern["generic"].some() {
        let old = env.get(g.str());
        if let Some(o) = old {
            return o == what;
        }
        env.insert(g.str().into(), what.clone());
        return true;
    }
    if pattern["qualified_path"].some().is_some() {
        // Rust checks this one later.
        return true;
    }
    let ((a, x), (b, y)) = (pattern.only(), what.only());
    if a != b {
        return false;
    }
    match a {
        "resolved_path" => {
            let (p, q) = (args(x), args(y));
            // Parameters that were left out have their usual value.
            x["id"] == y["id"] && p.iter().zip(&q).all(|(p, q)| matches(p, q, env))
        }
        _ => x == y,
    }
}

/// `about` is what `rustdoc` says about the library.
pub fn adopt(about: &Json, name: &str, version: &str, bad: &Bad) -> Adopted {
    let mut l = Lib { ix: &about["index"], paths: &about["paths"], bad, say: HashMap::new(), order: vec![], classes: vec![], known: HashMap::new(), used: BTreeSet::new(), left: BTreeMap::new(), short: vec![], having: HashMap::new(), ways: 0 };
    l.walk(&about["root"].id(), name);
    for id in &l.order {
        let a = &l.item(id)["inner"]["type_alias"];
        if a.some().is_some() && a["generics"]["params"].list().is_empty() {
            if let Ok(t) = l.known_as(&a["type"], &Env::new()) {
                l.short.push((pascal(l.item(id)["name"].str()), t["resolved_path"].clone()));
            }
        }
    }
    if let Json::Map(all) = l.ix {
        let mut ids: Vec<&String> = all.keys().collect();
        ids.sort_by_key(|i| i.parse::<u64>().unwrap_or(0));
        for i in ids {
            let im = &all[i]["inner"]["impl"];
            let t = &im["for"];
            if im["trait"].some().is_none() || im["blanket_impl"].some().is_some() || im["is_synthetic"].is() || im["is_negative"].is() {
                continue;
            }
            let text = t["primitive"].str() == "str" || t["borrowed_ref"]["type"]["primitive"].str() == "str";
            let own = &t["resolved_path"];
            let plain = own.some().is_some() && l.say.contains_key(&own["id"].id()) && l.item(&own["id"].id())["inner"].only().1["generics"]["params"].list().is_empty();
            let small = ["usize", "i64", "f64", "bool"].contains(&t["primitive"].str());
            if text || plain || small {
                let t = if text { lent(&Json::Map([("primitive".to_string(), Json::Str("str".into()))].into())) } else { t.clone() };
                let list = l.having.entry(im["trait"]["id"].id()).or_default();
                if !list.contains(&t) {
                    list.push(t);
                }
            }
        }
    }
    // Text first, then what has the most to offer.
    let rich = |t: &Json| match t["resolved_path"].some() {
        None => usize::MAX,
        Some(p) => l.item(&p["id"].id())["inner"].only().1["impls"].list().iter().map(|i| &l.item(&i.id())["inner"]["impl"]).filter(|i| i["trait"].some().is_none()).map(|i| i["items"].list().len()).sum(),
    };
    let mut having = l.having.clone();
    having.values_mut().for_each(|v| v.sort_by_key(|t| std::cmp::Reverse(rich(t))));
    l.having = having;
    // Everything that is a type by itself; others appear when a function uses them.
    let (mut free, mut alone) = (vec![], vec![]);
    for id in l.order.clone() {
        let it = l.item(&id).clone();
        let (k, v) = it["inner"].only();
        match k {
            "struct" | "enum" => {
                if v["generics"]["params"].list().is_empty() {
                    let p = Json::Map([("path".to_string(), it["name"].clone()), ("id".to_string(), it["id"].clone()), ("args".to_string(), Json::Null)].into());
                    if let Ok(c) = l.class(&p, 0) {
                        alone.push(c);
                    }
                }
            }
            "function" => free.push(id),
            "constant" => free.push(id),
            _ => {}
        }
    }
    let empty = Env::new();
    let mut top: Vec<Fun> = vec![];
    for id in free {
        let it = l.item(&id).clone();
        let say = l.say[&id].clone();
        let short = it["name"].str().to_string();
        let key = say.trim_start_matches(':').split_once("::").map_or(short.clone(), |x| x.1.to_string());
        let mut more = vec![];
        let mut named = if it["inner"]["constant"].some().is_some() { short.clone() } else { camel(&short) };
        // The same name in two modules.
        if l.order.iter().filter(|i| **i != id && l.item(i)["name"].str() == short && l.say[*i].len() < say.len() && l.item(i)["inner"].only().0 == "function").count() > 0 {
            let m: Vec<&str> = say.rsplit("::").collect();
            named = camel(m[1]) + &pascal(&short);
        }
        let f = if it["inner"]["constant"].some().is_some() {
            let b = l.known_as(&it["inner"]["constant"]["type"], &empty).and_then(|t| l.back(&t, &say, 0));
            b.and_then(|b| if bad.funs.contains(&key) { Err(ELSE) } else { Ok(Fun { key: key.clone(), name: named, head: "fun".into(), params: vec![], ret: format!(": {}", b.xoco), docs: docs(&it["docs"], ""), body: format!("() -> {} {{ {} }}", b.rust, b.make) }) })
        } else {
            let first = l.fun(&key, &named, &it, &it["docs"], &empty, None, None, &say, 0);
            for pick in 1..l.ways {
                let key = format!("{key} ({})", pick + 1);
                if let Ok(f) = l.fun(&key, &named, &it, &it["docs"], &empty, None, None, &say, pick) {
                    more.push((key, f));
                }
            }
            first
        };
        l.keep(&mut top, &key, f);
        more.into_iter().for_each(|(k, f)| l.keep(&mut top, &k, Ok(f)));
    }
    // What the library adds to the text type of Rust: `text.to_snake_case()` becomes `toSnakeCase(text)`.
    let mut added: Vec<(String, Json)> = vec![];
    if let Json::Map(all) = l.ix {
        for it in all.values() {
            let im = &it["inner"]["impl"];
            let id = im["trait"]["id"].id();
            let on = &im["for"];
            if (on["primitive"].str() == "str" || on["borrowed_ref"]["type"]["primitive"].str() == "str") && l.say.contains_key(&id) && im["blanket_impl"].some().is_none() && !im["is_negative"].is() {
                added.push((id, im.clone()));
            }
        }
    }
    added.sort_by_key(|a| (l.order.iter().position(|o| *o == a.0), a.1["for"]["primitive"].str().is_empty()));
    added.dedup_by_key(|a| a.0.clone());
    for (id, im) in added {
        let it = l.item(&id).clone();
        let on = if im["for"]["primitive"].some().is_some() { "str" } else { "&str" };
        let env: Env = [("Self".to_string(), im["for"].clone())].into();
        let own: Vec<Json> = im["items"].list().iter().map(|i| l.item(&i.id()).clone()).collect();
        for f in it["inner"]["trait"]["items"].list() {
            let first = l.item(&f.id()).clone();
            if first["inner"]["function"].some().is_none() {
                continue;
            }
            let n = first["name"].str().to_string();
            let f = own.iter().find(|o| o["name"].str() == n).cloned().unwrap_or(first.clone());
            let (key, call) = (format!("{}.{n}", it["name"].str()), format!("<{on} as {}>::{n}", l.say[&id]));
            let made = l.fun(&key, &camel(&n), &f, &first["docs"], &env, None, None, &call, 0);
            l.keep(&mut top, &key, made);
        }
    }
    let mut funs: Vec<Vec<Fun>> = vec![];
    while funs.len() < l.classes.len() {
        let f = l.methods(funs.len());
        funs.push(f);
    }

    // Classes that nobody can get or ask anything are left out.
    let mut live: Vec<bool> = funs.iter().map(|f| !f.is_empty()).collect();
    let words = |s: &str| s.split(|c: char| !c.is_alphanumeric() && c != '_').map(String::from).collect::<HashSet<_>>();
    let text = |f: &Fun| format!("{} {}", f.params.iter().map(|p| p.1.as_str()).collect::<Vec<_>>().join(" "), f.ret);
    let mut used: HashSet<String> = top.iter().flat_map(|f| words(&text(f))).collect();
    loop {
        let before = used.len();
        for (i, c) in l.classes.iter().enumerate() {
            live[i] |= used.contains(&c.name);
            if live[i] {
                used.extend(funs[i].iter().flat_map(|f| words(&text(f))));
                if let Sort::Seen(fs) = &c.sort {
                    used.extend(fs.iter().flat_map(|f| words(&f.1)));
                }
            }
        }
        if used.len() == before {
            break;
        }
    }
    l.used = used.into_iter().collect();

    let (mut x, mut r) = (Page::default(), Page::default());
    x.put("", &format!("// Made by `xoco add` from the Rust library {name} {version}.\n// You can change this file and {name}.rs; `xoco add` does not touch them again.\n"));
    r.put("", &format!("// Made by `xoco add` from the Rust library {name} {version}.\n#[allow(unused_macros)]\nmacro_rules! oops {{ ($e:expr) => {{{{ use rt::{{Looks1, Looks2, Looks3}}; let e = $e; (&&&rt::Seem(&e)).said().unwrap_or(\"no reason given\".into()) }}}} }}\n"));
    let mut names = HashMap::new();
    let (mut count, mut classes) = (0, 0);
    for (i, c) in l.classes.iter().enumerate().filter(|(i, _)| live[*i]) {
        classes += 1;
        let key = format!("type {}", c.name);
        names.insert(c.name.clone(), key.clone());
        let open = match &c.sort {
            Sort::Value | Sort::Thing => {
                r.put(&key, &format!("pub type {} = {};\n", c.name, c.path));
                format!("native {}class {} {{\n", if c.sort == Sort::Value { "data " } else { "" }, c.name)
            }
            Sort::Names(cases, more) => {
                let n = &c.name;
                let see: String = cases.iter().map(|v| format!("{}::{v} => {n}::{v}(), ", c.path)).collect();
                let give: String = cases.iter().map(|v| format!("{v:?} => {}::{v}, ", c.path)).collect();
                r.put(&key, &format!("#[allow(deprecated, unreachable_patterns)] pub fn see_{n}(v: &{}) -> {n} {{ match v {{ {see}{} }} }} impl rt::In<{}> for &{n} {{ fn given(self) -> {} {{ match self.case() {{ {give}_ => panic!(\"it does not know this case\") }} }} }}\n", c.path, if *more { format!("_ => {n}::Other()") } else { String::new() }, c.path, c.path));
                format!("enum {n} {{\n    {}{}{}\n", cases.join(", "), if *more { ", Other" } else { "" }, if funs[i].is_empty() { "" } else { ";" })
            }
            Sort::Seen(fs) => {
                let n = &c.name;
                r.put(&key, &format!("#[allow(unused_variables)] pub fn see_{n}(v: {}) -> {n} {{ {n}::new(\n", c.path));
                fs.iter().for_each(|f| r.put(&format!("{n}.{}", f.3), &format!("    {},\n", f.2)));
                r.put(&key, ") }\n");
                let list: String = fs.iter().map(|f| format!("    val {}: {},\n", f.0, f.1)).collect();
                x.put(&key, &format!("\n{}data class {n}(\n{list})\n", c.docs));
                continue;
            }
        };
        x.put(&key, &format!("\n{}{open}", c.docs));
        let mut times: HashMap<&str, usize> = HashMap::new();
        for f in &funs[i] {
            count += 1;
            let t = times.entry(&f.name).or_default();
            *t += 1;
            let glue = format!("{}_{}{}", c.name, f.name, if *t > 1 { t.to_string() } else { String::new() });
            f.write(&mut x, &mut r, &glue, "    ");
            names.insert(glue, f.key.clone());
        }
        x.put("", "}\n");
    }
    x.put("", "\n");
    let mut times: HashMap<&str, usize> = HashMap::new();
    for f in &top {
        count += 1;
        let t = times.entry(&f.name).or_default();
        *t += 1;
        let glue = format!("{}{}", f.name, if *t > 1 { t.to_string() } else { String::new() });
        f.write(&mut x, &mut r, &glue, "");
        names.insert(glue, f.key.clone());
    }
    let mut left = 0;
    if !l.left.is_empty() {
        x.put("", "\n// Not here:\n");
        for (why, all) in &l.left {
            left += all.len();
            let shown: Vec<&str> = all.iter().take(40).map(|s| s.as_str()).collect();
            x.put("", &format!("// - {}{}, because {why}\n", shown.join(", "), if all.len() > 40 { format!(" and {} more", all.len() - 40) } else { String::new() }));
        }
    }
    Adopted { xoco: x.text, rust: r.text, xoco_lines: x.lines, rust_lines: r.lines, names, classes, funs: count, left }
}

#[derive(Default)]
struct Page {
    text: String,
    lines: Vec<String>,
}
impl Page {
    fn put(&mut self, key: &str, s: &str) {
        self.text += s;
        self.lines.extend(s.matches('\n').map(|_| key.to_string()));
    }
}

/// `mutate function` as it is written today.
fn today(words: &str) -> String {
    words.split(' ').map(crate::lexer::spelled).collect::<Vec<_>>().join(" ")
}

impl Fun {
    fn write(&self, x: &mut Page, r: &mut Page, glue: &str, pad: &str) {
        let ps: Vec<String> = self.params.iter().map(|p| format!("{}: {}", p.0, p.1)).collect();
        let named = if self.head == "constructor" { String::new() } else { format!(" {}", self.name) };
        x.put(&self.key, &format!("{}{pad}native {}{named}({}){}\n", self.docs, today(&self.head), ps.iter().map(|p| today(p)).collect::<Vec<_>>().join(", "), self.ret));
        r.put(&self.key, &format!("pub fn {glue}{}\n", self.body));
    }
}
