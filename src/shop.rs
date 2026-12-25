//! `xoco add`, `xoco remove` and `xoco libraries`.
use crate::adopt::{Adopted, Bad, adopt};
use crate::diag::Severity;
use crate::driver::{Make, cache_dir, compile_as, quiet};
use crate::library::{glue, metadata, prepare, recipe, run_cargo_as};
use crate::{header, json};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The libraries of a project, with a line about each.
pub fn list(home: &Path) -> Vec<(String, String)> {
    let mut out = vec![];
    for d in std::fs::read_dir(home.join("libraries")).into_iter().flatten().flatten().map(|d| d.path()) {
        let name = d.file_name().unwrap_or_default().to_string_lossy().to_string();
        let file = d.join(&name).with_extension("xoco");
        if !file.is_file() {
            continue;
        }
        let made = match glue(&file.with_extension("")).map(|g| g.0) {
            Some(crate::library::Kind::Rust) => "Rust",
            Some(crate::library::Kind::C) => "C",
            Some(crate::library::Kind::Cpp) => "C++",
            None => "Xoco",
        };
        let needs = recipe(&d).map(|r| r.dependencies.iter().map(|(n, v)| format!("{n} {}", v.split('"').nth(1).unwrap_or(""))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        out.push((name, if needs.is_empty() { made.to_string() } else { format!("{made}, uses {needs}") }));
    }
    out.sort();
    out
}

fn plain(name: &str) -> Result<&str, String> {
    let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && !name.starts_with('-');
    if ok { Ok(name) } else { Err(format!("`{name}` cannot be the name of a library")) }
}

pub fn remove(home: &Path, name: &str) -> Result<String, String> {
    let dir = home.join("libraries").join(plain(name)?);
    if !dir.join(name).with_extension("xoco").is_file() {
        return Err(format!("there is no library `{name}` in {}", home.join("libraries").display()));
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("cannot remove {}: {e}", dir.display()))?;
    Ok(format!("Removed {name}."))
}

/// `what` is a name on crates.io, a folder, an address for Git or a C header.
/// `rest`: a version, then `with` and the extra parts of a Rust library to turn on.
pub fn add(home: &Path, what: &str, rest: &[String], say: &dyn Fn(&str)) -> Result<String, String> {
    let shelf = home.join("libraries");
    if ["https://", "git@", "ssh://", "file://"].iter().any(|s| what.starts_with(s)) {
        if what.starts_with('-') || what.contains(['"', '\\', '\n']) {
            return Err(format!("`{what}` is not an address"));
        }
        let name = what.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or("").trim_end_matches(".git").trim_start_matches("xoco-").to_string();
        let to = free(&shelf, plain(&name)?)?;
        std::fs::create_dir_all(&shelf).map_err(|e| format!("cannot write to {}: {e}", shelf.display()))?;
        say(&format!("getting {what} ..."));
        let o = quiet(&mut Command::new("git")).args(["clone", "--quiet", "--depth", "1", "--", what]).arg(&to).env("GIT_TERMINAL_PROMPT", "0").output().map_err(|_| "this needs Git: https://git-scm.com".to_string())?;
        if !o.status.success() {
            return Err(format!("Git could not get it:\n{}", String::from_utf8_lossy(&o.stderr).trim()));
        }
        if let (false, Some(pack)) = (to.join(&name).with_extension("xoco").is_file(), package(&to)) {
            // A library made for Rust: the recipe remembers exactly this state of it.
            let gone = Gone(to.clone());
            let rev = quiet(&mut Command::new("git")).arg("-C").arg(&to).args(["rev-parse", "HEAD"]).output().map_err(|e| e.to_string())?;
            let rev = String::from_utf8_lossy(&rev.stdout).trim().to_string();
            drop(gone);
            return rust(&shelf, &pack, Source::Git(what.into(), rev), rest, say);
        }
        return ready(&to, &name);
    }
    let path = Path::new(what);
    if path.extension().is_some_and(|e| e == "h") {
        return header::adopt(path, &shelf);
    }
    if path.is_dir() {
        let full = std::path::absolute(path).unwrap_or(path.to_path_buf());
        let name = full.file_name().unwrap_or_default().to_string_lossy().to_string();
        if let (false, Some(pack)) = (full.join(&name).with_extension("xoco").is_file(), package(&full)) {
            return rust(&shelf, &pack, Source::Folder(full), rest, say);
        }
        let to = free(&shelf, plain(&name)?)?;
        if to.starts_with(&full) {
            return Err("a library cannot be copied into itself".into());
        }
        copy(&full, &to).map_err(|e| format!("cannot copy {}: {e}", full.display()))?;
        return ready(&to, &name);
    }
    if what.contains(['/', '\\', '.']) {
        return Err(format!("there is no folder `{what}`"));
    }
    rust(&shelf, plain(what)?, Source::Shop, rest, say)
}

/// Where a library made for Rust comes from.
enum Source {
    /// crates.io
    Shop,
    /// An address, and which state of it.
    Git(String, String),
    Folder(PathBuf),
}

/// The name of the Rust library in a folder.
fn package(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let part = text.split("[package]").nth(1)?.split("\n[").next()?;
    let line = part.lines().find(|l| l.trim_start().strip_prefix("name").is_some_and(|r| r.trim_start().starts_with('=')))?;
    plain(line.split('"').nth(1)?).ok().map(String::from)
}

fn free(shelf: &Path, name: &str) -> Result<PathBuf, String> {
    let to = shelf.join(name);
    if to.exists() { Err(format!("{} is there already. To get it anew, first: xoco remove {name}", to.display())) } else { Ok(to) }
}

/// Is what was put there a library?
fn ready(at: &Path, name: &str) -> Result<String, String> {
    if at.join(name).with_extension("xoco").is_file() {
        return Ok(format!("Added {name}. Use it with: import {name}"));
    }
    let _ = std::fs::remove_dir_all(at);
    Err(format!("that is not a library for Xoco: there is no {name}.xoco in it"))
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for f in std::fs::read_dir(from)? {
        let f = f?;
        let n = f.file_name();
        if n == ".git" || n == "target" {
            continue;
        }
        if f.file_type()?.is_dir() { copy(&f.path(), &to.join(n))? } else { std::fs::copy(f.path(), to.join(n)).map(drop)? }
    }
    Ok(())
}

fn rust(shelf: &Path, name: &str, source: Source, rest: &[String], say: &dyn Fn(&str)) -> Result<String, String> {
    let (first, extra) = match rest.iter().position(|r| r == "with") {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, &[][..]),
    };
    let version = first.first().map_or("*", |s| s.as_str());
    if !matches!(source, Source::Shop) && !first.is_empty() {
        return Err(format!("`{version}` does not belong here: a folder or an address has only one version"));
    }
    let odd = |s: &str| !s.chars().all(|c| c.is_ascii_alphanumeric() || "._-+*^=~<>, ".contains(c));
    if odd(version) || extra.iter().any(|e| odd(e)) {
        return Err(format!("`{version}` is not a version"));
    }
    let import = name.replace('-', "_");
    let to = free(shelf, &import)?;
    let base = cache_dir().with_file_name("libraries");
    let work = base.join(format!("about-{import}-{}", std::process::id()));
    let io = |e: std::io::Error| format!("cannot write to {}: {e}", work.display());
    std::fs::create_dir_all(work.join("src")).map_err(io)?;
    let done = Gone(work.clone());
    let more = if extra.is_empty() { String::new() } else { format!(", features = {extra:?}") };
    // A folder is copied, unless it needs things from outside of it.
    let copied = match &source {
        Source::Folder(f) => !std::fs::read_to_string(f.join("Cargo.toml")).unwrap_or_default().lines().any(|l| l.contains("workspace = true") || (l.contains("path") && l.contains("..")) || l.trim() == "[workspace]"),
        _ => false,
    };
    let parts = |v: &str, last: bool| match &source {
        Source::Shop if more.is_empty() => format!("{v:?}"),
        Source::Shop => format!("{{ version = {v:?}{more} }}"),
        Source::Git(from, rev) => format!("{{ git = {from:?}, rev = {rev:?}{more} }}"),
        Source::Folder(_) if copied && last => format!("{{ path = \"source\"{more} }}"),
        Source::Folder(f) => format!("{{ path = {:?}{more} }}", f.to_string_lossy().replace('\\', "/")),
    };
    std::fs::write(work.join("Cargo.toml"), format!("[package]\nname = \"about\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n[dependencies]\n{name} = {}\n", parts(version, false))).map_err(io)?;
    std::fs::write(work.join("src/lib.rs"), "").map_err(io)?;
    say(&format!("reading what {name} offers ..."));
    let shared = base.join("built");
    let meta = metadata(&work, &shared, false)?;
    let root = meta["resolve"]["root"].str();
    let node = meta["resolve"]["nodes"].list().iter().find(|n| n["id"].str() == root).ok_or("cargo gave an unreadable answer")?;
    let (id, called) = node["deps"].list().first().map(|d| (d["pkg"].str().to_string(), d["name"].str().to_string())).ok_or("cargo gave an unreadable answer")?;
    let pack = meta["packages"].list().iter().find(|p| p["id"].str() == id).ok_or("cargo gave an unreadable answer")?;
    let got = pack["version"].str().to_string();
    let docs = base.join("described");
    run_cargo_as(&work, &docs, &["rustdoc", "--lib", "-p", &format!("{name}@{got}"), "--", "-Z", "unstable-options", "--output-format", "json", "--cap-lints", "allow"], true)?;
    let file = docs.join("doc").join(&called).with_extension("json");
    let about = std::fs::read_to_string(&file).ok().and_then(|t| json::parse(&t)).ok_or("this version of Rust describes libraries in a way that Xoco does not know")?;

    // Write it, and let both compilers say what does not work.
    let trial = work.join("libraries").join(&import);
    std::fs::create_dir_all(&trial).map_err(io)?;
    let toml = format!("# {}\n[dependencies]\n{name} = {}\n", pack["description"].str().split_whitespace().collect::<Vec<_>>().join(" "), parts(&got, true));
    std::fs::write(trial.join("library.toml"), &toml).map_err(io)?;
    if let (true, Source::Folder(f)) = (copied, &source) {
        copy(f, &trial.join("source")).map_err(io)?;
    }
    let mut bad = Bad::default();
    say("writing the Xoco side of it ...");
    let mut made;
    let mut round = 0;
    loop {
        made = adopt(&about, &called, &got, &bad);
        std::fs::write(trial.join(&import).with_extension("xoco"), &made.xoco).map_err(io)?;
        std::fs::write(trial.join(&import).with_extension("rs"), &made.rust).map_err(io)?;
        if made.funs == 0 {
            return Err(format!("nothing in {name} {got} can be used from Xoco directly. {HAND}"));
        }
        let wrong = trouble(&work, &import, &made)?;
        if wrong.is_empty() {
            break;
        }
        round += 1;
        let before = (bad.funs.len(), bad.types.values().sum::<usize>());
        for w in &wrong {
            match w.strip_prefix("type ") {
                Some(t) => *bad.types.entry(t.into()).or_default() += 1,
                None => drop(bad.funs.insert(w.clone())),
            }
        }
        if round > 25 || before == (bad.funs.len(), bad.types.values().sum::<usize>()) {
            return Err(format!("{name} {got} does not fit: {}. {HAND}", wrong.into_iter().next().unwrap_or_default()));
        }
    }
    copy(&trial, &to).map_err(|e| format!("cannot write to {}: {e}", to.display()))?;
    drop(done);
    let some = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let left = if made.left > 0 { format!(" {} did not fit, listed at the end.", made.left) } else { String::new() };
    let shown = Path::new("libraries").join(&import).join(&import).with_extension("xoco");
    let types = if made.classes == 0 { String::new() } else { some(made.classes, "type", "types") + " and " };
    Ok(format!("Added {name} {got}: {types}{}.{left}\nSee what it offers in {}. Use it with: import {import}", some(made.funs, "function", "functions"), shown.display()))
}

const HAND: &str = "It needs a few lines written by hand: see docs/LIBRARIES.md";

/// Removes the folder in the end, whatever happens.
struct Gone(PathBuf);
impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The functions and types that one of the two compilers does not accept.
fn trouble(work: &Path, name: &str, made: &Adopted) -> Result<Vec<String>, String> {
    let entry = work.join("try.xoco");
    std::fs::write(&entry, format!("import {name}\nfunction main() {{ }}\n")).map_err(|e| e.to_string())?;
    let c = compile_as(&entry, Make { all: true, ..Make::default() }, None)?;
    let mut out: Vec<String> = vec![];
    let mut note = |k: Option<&String>| {
        if let Some(k) = k.filter(|k| !k.is_empty() && !out.contains(k)) {
            out.push(k.clone());
        }
    };
    for d in c.diags.iter().filter(|d| d.sev == Severity::Error) {
        let f = &c.files[d.span.file as usize];
        if f.name.ends_with(&format!("{name}.xoco")) {
            note(made.xoco_lines.get(f.locate(d.span.lo).0 - 1));
        }
    }
    let Some(code) = c.code else {
        let why = c.diags.iter().find(|d| d.sev == Severity::Error).map_or(String::new(), |d| d.render(&c.files));
        return if out.is_empty() { Err(format!("this is a bug in `xoco add`: {why}")) } else { Ok(out) };
    };
    let flags = prepare(&code)?;
    let rs = work.join("try.rs");
    std::fs::write(&rs, &code).map_err(|e| e.to_string())?;
    let o = quiet(&mut Command::new("rustc"))
        .args(["--edition", "2024", "--emit", "metadata", "--error-format", "short", "--cap-lints", "allow", "--crate-name", "program", "-o"])
        .arg(work.join("try.rmeta"))
        .args(&flags)
        .arg(&rs)
        .output()
        .map_err(|_| "Xoco needs the Rust compiler. Install it from https://rustup.rs".to_string())?;
    if o.status.success() {
        return Ok(vec![]);
    }
    let said = String::from_utf8_lossy(&o.stderr).to_string();
    if std::env::var_os("XOCO_SHOW").is_some() {
        eprintln!("{said}");
    }
    let lines: Vec<&str> = code.lines().collect();
    for l in said.lines().filter(|l| l.contains(": error")) {
        // `file:line:column: error[E0277]: ...`
        let Some((at, _)) = l.split_once(": error") else { continue };
        let mut parts = at.rsplitn(3, ':');
        let (_, line, file) = (parts.next(), parts.next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0), parts.next().unwrap_or(""));
        if line == 0 {
            continue;
        }
        if file.ends_with(&format!("{name}.rs")) {
            note(made.rust_lines.get(line - 1));
            continue;
        }
        let text = lines.get(line - 1).copied().unwrap_or("");
        // Names of the library's own part are written `lib3::Name`.
        let mut rest = text;
        while let Some(i) = rest.find("lib") {
            rest = &rest[i + 3..];
            let n = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            if n.len() < rest.len() && n.starts_with("::") {
                let word: String = n[2..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if made.names.contains_key(&word) {
                    note(made.names.get(&word));
                    break;
                }
            }
        }
    }
    if out.is_empty() { Err(format!("the Rust compiler does not accept it, and Xoco cannot say which part:\n{}", said.lines().take(8).collect::<Vec<_>>().join("\n"))) } else { Ok(out) }
}
