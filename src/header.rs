//! Starts a library from the simple functions of a C header: those with numbers and texts.
use crate::adopt::camel;
use std::fmt::Write;
use std::path::Path;

/// Xoco, and the smallest and biggest value if it is a whole number that is smaller than `Int`.
fn plain(t: &str) -> Option<(&'static str, Option<(&'static str, &'static str)>)> {
    let words: Vec<&str> = t.split_whitespace().filter(|w| !["const", "extern", "static", "inline", "register", "signed"].contains(w)).collect();
    Some(match words.join(" ").as_str() {
        "int" | "int32_t" => ("Int", Some(("INT32_MIN", "INT32_MAX"))),
        "" if t.contains("signed") => ("Int", Some(("INT32_MIN", "INT32_MAX"))),
        "long" | "long int" => ("Int", Some(("LONG_MIN", "LONG_MAX"))),
        "long long" | "long long int" | "int64_t" | "ssize_t" | "ptrdiff_t" | "intptr_t" => ("Int", None),
        "short" | "short int" | "int16_t" => ("Int", Some(("INT16_MIN", "INT16_MAX"))),
        "char" | "int8_t" => ("Int", Some(("INT8_MIN", "INT8_MAX"))),
        "unsigned" | "unsigned int" | "uint32_t" => ("Int", Some(("0", "UINT32_MAX"))),
        "unsigned long" | "unsigned long int" => ("Int", Some(("0", "(ULONG_MAX > INT64_MAX ? INT64_MAX : (int64_t)ULONG_MAX)"))),
        "unsigned long long" | "uint64_t" | "size_t" | "uintptr_t" => ("Int", Some(("0", "INT64_MAX"))),
        "unsigned short" | "uint16_t" => ("Int", Some(("0", "UINT16_MAX"))),
        "unsigned char" | "uint8_t" => ("Int", Some(("0", "UINT8_MAX"))),
        "float" | "double" => ("Float", None),
        "bool" | "_Bool" => ("Bool", None),
        "void" => ("Unit", None),
        _ => return None,
    })
}
fn text(t: &str) -> bool {
    let t = t.replace(' ', "");
    t == "constchar*" || t == "charconst*"
}

/// Without comments, lines for the preprocessor, and what is inside `{ }`.
fn bare(all: &str) -> String {
    let (mut out, mut deep, mut rest) = (String::new(), 0, all);
    let mut start = true;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("/*") {
            rest = rest.split_once("*/").map_or("", |r| r.1);
            out.push(' ');
            continue;
        }
        if rest.starts_with("//") || start && c == '#' {
            loop {
                let (l, r) = rest.split_once('\n').unwrap_or((rest, ""));
                rest = r;
                if !l.trim_end().ends_with('\\') || r.is_empty() {
                    break;
                }
            }
            start = true;
            continue;
        }
        if rest.starts_with("extern \"C\"") {
            // Its functions are just as good.
            rest = rest[10..].trim_start();
            rest = rest.strip_prefix('{').unwrap_or(rest);
            continue;
        }
        start = c == '\n' || start && c.is_whitespace();
        match c {
            '{' => deep += 1,
            '}' if deep > 0 => {
                deep -= 1;
                if deep == 0 {
                    out.push_str(" {} ");
                }
            }
            '}' => {}
            _ if deep == 0 => out.push(c),
            _ => {}
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

pub struct Read {
    pub xoco: String,
    pub glue: String,
    pub funs: usize,
    pub left: Vec<String>,
}

pub fn read(all: &str, name: &str, include: &str) -> Read {
    let mut r = Read { xoco: String::new(), glue: format!("#include \"{name}.h\"\n#include <limits.h>\n#include {include:?}\n\n"), funs: 0, left: vec![] };
    let mut seen: Vec<String> = vec![];
    for l in all.lines() {
        // Simple constants.
        let mut w = l.trim().strip_prefix("#define").unwrap_or("").split_whitespace();
        if let (Some(n), Some(v), None) = (w.next(), w.next(), w.next()) {
            let v = v.trim_matches(|c| c == '(' || c == ')');
            let good = v.parse::<i64>().is_ok() || (v.parse::<f64>().is_ok() && v.contains('.') && v.starts_with(|c: char| c.is_ascii_digit() || c == '-')) || (v.len() > 2 && v.starts_with('"') && v.ends_with('"') && !v[1..v.len() - 1].contains(['"', '\\', '$']));
            if good && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.starts_with('_') && !seen.contains(&n.to_string()) {
                seen.push(n.into());
                writeln!(r.xoco, "val {n} = {v}").unwrap();
            }
        }
    }
    if !r.xoco.is_empty() {
        r.xoco += "\n";
    }
    for s in bare(all).split(';').flat_map(|s| s.split("{}")) {
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        let Some((front, back)) = s.split_once('(') else { continue };
        let front = front.trim();
        if front.starts_with("typedef") || !s.ends_with(')') {
            continue;
        }
        let at = front.rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_').map_or(0, |i| i + 1);
        let (ret, f) = (front[..at].trim(), &front[at..]);
        if f.is_empty() || ret.is_empty() || seen.contains(&f.to_string()) {
            continue;
        }
        seen.push(f.into());
        let list = back[..back.len() - 1].trim();
        // Macros in front of the type, such as `API int f(int)`.
        let ret = ret.split_whitespace().filter(|w| !(w.len() > 2 && w.chars().all(|c| c.is_ascii_uppercase() || c == '_'))).collect::<Vec<_>>().join(" ");
        let mut fits = !list.contains(['(', '[', '.']);
        let (mut xs, mut cs, mut give, mut check) = (vec![], vec![], vec![], String::new());
        for (i, p) in list.split(',').map(str::trim).filter(|p| !p.is_empty() && *p != "void").enumerate() {
            let cut = p.rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_').map_or(0, |i| i + 1);
            // `int` alone has no name; `int count` has.
            let (t, n) = if text(p) || plain(p).is_some() { (p, format!("value{}", i + 1)) } else { (p[..cut].trim(), camel(&p[cut..])) };
            if text(t) {
                xs.push(format!("{n}: String"));
                cs.push(format!("const char *a{i}"));
                give.push(format!("a{i}"));
            } else if let Some((x, small)) = plain(t).filter(|x| x.0 != "Unit") {
                xs.push(format!("{n}: {x}"));
                cs.push(format!("{} a{i}", if x == "Int" { "int64_t" } else if x == "Float" { "double" } else { "bool" }));
                if let Some((lo, hi)) = small {
                    write!(check, "xoco_fit(a{i}, {lo}, {hi}); ").unwrap();
                }
                give.push(format!("({t})a{i}"));
            } else {
                fits = false;
            }
        }
        let is_text = text(&ret);
        let kind = plain(&ret).map(|p| p.0);
        if !fits || !(is_text || kind.is_some()) {
            r.left.push(f.into());
            continue;
        }
        let x = camel(f);
        let run = format!("{f}({})", give.join(", "));
        let (rx, rc, body) = if is_text {
            cs.push("xoco_out *out".into());
            (": String?", "void", format!("xoco_text(out, {run});"))
        } else {
            match kind.unwrap() {
                "Unit" => ("", "void", format!("{run};")),
                "Int" => (": Int", "int64_t", format!("return (int64_t){run};")),
                "Float" => (": Float", "double", format!("return {run};")),
                _ => (": Bool", "bool", format!("return {run};")),
            }
        };
        writeln!(r.xoco, "native function {x}({}){rx}", xs.join(", ")).unwrap();
        writeln!(r.glue, "{rc} {name}_{x}({}) {{ {check}{body} }}", if cs.is_empty() { "void".into() } else { cs.join(", ") }).unwrap();
        r.funs += 1;
    }
    r
}

pub fn adopt(file: &Path, shelf: &Path) -> Result<String, String> {
    let all = std::fs::read(file).map_err(|e| format!("cannot open {}: {e}", file.display()))?;
    let all = String::from_utf8_lossy(&all);
    let name: String = file.file_stem().unwrap_or_default().to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let to = shelf.join(&name);
    if to.exists() {
        return Err(format!("{} is there already. To get it anew, first: xoco remove {name}", to.display()));
    }
    let base = file.file_name().unwrap_or_default().to_string_lossy().to_string();
    let mut r = read(&all, &name, &format!("source/{base}"));
    if r.funs == 0 {
        return Err(format!("there is no function with only numbers and texts in {}. How to write such a library by hand: docs/LIBRARIES.md", file.display()));
    }
    if !r.left.is_empty() {
        write!(r.xoco, "\n// Not here, because they use more than numbers and texts. They can be added by hand:\n// {}\n", r.left.join(", ")).unwrap();
    }
    let source = file.with_extension("c");
    let has = source.is_file();
    let toml = if has { format!("[native]\nsources = [\"source/{}\"]\ninclude = [\"source\"]\n", source.file_name().unwrap().to_string_lossy()) } else { format!("# The name of the library on this computer, and the folders it is in.\n[native]\ninclude = [\"source\"]\nlink = [\"{}\"]\nsearch = []\n", name.trim_start_matches("lib")) };
    let put = || -> std::io::Result<()> {
        std::fs::create_dir_all(to.join("source"))?;
        std::fs::copy(file, to.join("source").join(&base))?;
        if has {
            std::fs::copy(&source, to.join("source").join(source.file_name().unwrap()))?;
        }
        std::fs::write(to.join("library.toml"), toml)?;
        std::fs::write(to.join(&name).with_extension("c"), &r.glue)?;
        std::fs::write(to.join(&name).with_extension("xoco"), format!("// Made by `xoco add` from {base}. You can change this file and {name}.c.\n\n{}", r.xoco))
    };
    put().map_err(|e| format!("cannot write to {}: {e}", to.display()))?;
    let left = if r.left.is_empty() { String::new() } else { format!(" {} did not fit, listed at the end.", r.left.len()) };
    let link = if has { String::new() } else { format!("\nThere is no {} next to it, so say in libraries/{name}/library.toml where the library is.", source.file_name().unwrap().to_string_lossy()) };
    Ok(format!("Added {name}: {} function{}.{left}{link}\nUse it with: import {name}", r.funs, if r.funs == 1 { "" } else { "s" }))
}

#[test]
fn reads_headers() {
    let r = read("#ifndef A\n#define A\n#define MAX 10\n#define PI 3.14\n/* no int x(int); */\nextern \"C\" {\ntypedef struct S { int a; } S;\nAPI int add_all(int a, unsigned char);\nconst char *name_of(const char *who, size_t n);\nvoid go(void); double f(float x), g;\nS *make(int);\nint print(const char *f, ...);\nstatic inline int two(void) { return 2; }\n}\n", "t", "t.h");
    assert_eq!(r.xoco, "val MAX = 10\nval PI = 3.14\n\nnative function addAll(a: Int, value2: Int): Int\nnative function nameOf(who: String, n: Int): String?\nnative function go()\nnative function two(): Int\n");
    assert_eq!(r.left, ["make", "print"]);
}
