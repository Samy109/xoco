//! Libraries: finding them, and building the Rust, C and C++ parts once.
use crate::driver::{cache_dir, quiet};
use crate::json::{self, Json};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Rust,
    C,
    Cpp,
}

/// The file with the other half of `folder/name`, given without `.xoco`.
pub fn glue(stem: &Path) -> Option<(Kind, PathBuf)> {
    [("rs", Kind::Rust), ("c", Kind::C), ("cpp", Kind::Cpp)].into_iter().map(|(e, k)| (k, stem.with_extension(e))).find(|(_, p)| p.is_file())
}

/// Where `import name` finds a library: in `libraries/`, next to the program or further up.
pub fn find(name: &str, entry: &Path) -> Option<PathBuf> {
    let entry = std::path::absolute(entry).ok()?;
    entry.ancestors().skip(1).take(8).map(|d| d.join("libraries").join(name).join(name).with_extension("xoco")).find(|p| p.is_file())
}

/// What `library.toml` says. Lines about Rust libraries are handed to Cargo as they are.
#[derive(Default, Debug)]
pub struct Recipe {
    pub dependencies: Vec<(String, String)>,
    pub native: BTreeMap<String, Vec<String>>,
}

pub fn recipe(dir: &Path) -> Result<Recipe, String> {
    let file = dir.join("library.toml");
    let Ok(text) = std::fs::read_to_string(&file) else { return Ok(Recipe::default()) };
    let mut out = Recipe::default();
    let mut part = String::new();
    let mut lines = text.lines().enumerate();
    while let Some((i, line)) = lines.next() {
        let bad = |what: &str| format!("{}:{}: {what}", file.display(), i + 1);
        let mut line = line.trim().to_string();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.split(']').next()).filter(|_| !line.contains('=')) {
            part = name.trim().to_string();
            if !["dependencies", "native"].contains(&part.as_str()) {
                return Err(bad("only [dependencies] and [native] mean something here"));
            }
            continue;
        }
        // A list can go on over several lines.
        while line.matches('[').count() > line.matches(']').count() || line.matches('{').count() > line.matches('}').count() {
            let Some((_, more)) = lines.next() else { return Err(bad("a bracket is never closed")) };
            line += " ";
            line += more.split(" #").next().unwrap().trim();
        }
        let Some((key, value)) = line.split_once('=') else { return Err(bad("expected `name = value`")) };
        let (key, value) = (key.trim().trim_matches('"').to_string(), value.trim().to_string());
        if part == "dependencies" {
            out.dependencies.push((key, value));
        } else if part == "native" {
            if !["sources", "include", "link", "define", "search"].contains(&key.as_str()) {
                return Err(bad(&format!("`{key}` is not known here; there are sources, include, link, search and define")));
            }
            out.native.insert(key, value.split('"').skip(1).step_by(2).map(String::from).collect());
        }
    }
    Ok(out)
}

/// The first lines of a program say which files its libraries are in.
pub const MARK: &str = "//~ library ";

/// The header for C or C++, and what comes after their code.
fn made<'a>(code: &'a str, name: &str) -> (&'a str, &'a str) {
    let all = code.split_once(&format!("/*~ {name}\n")).and_then(|s| s.1.split_once("\n~*/")).map_or("", |s| s.0);
    all.split_once("\n/*-- after --*/\n").unwrap_or((all, ""))
}
/// Put the headers next to the files that include them.
pub fn headers(code: &str) {
    for stem in needed(code) {
        let Some((kind, _)) = glue(&stem).filter(|g| g.0 != Kind::Rust) else { continue };
        let head = made(code, &stem.file_name().unwrap_or_default().to_string_lossy()).0;
        let file = stem.with_extension(if kind == Kind::C { "h" } else { "hpp" });
        if std::fs::read_to_string(&file).is_ok_and(|old| old == head) {
            continue;
        }
        let _ = std::fs::write(file, head);
    }
}

/// Everything that decides whether something has to be built again.
pub fn hash_into(code: &str, h: &mut impl Hasher) {
    for stem in needed(code) {
        for f in files_of(&stem) {
            f.hash(h);
            std::fs::read(&f).unwrap_or_default().hash(h);
        }
    }
}
fn needed(code: &str) -> Vec<PathBuf> {
    code.lines().map_while(|l| l.strip_prefix(MARK)).map(PathBuf::from).collect()
}
fn files_of(stem: &Path) -> Vec<PathBuf> {
    let dir = stem.parent().unwrap_or(Path::new("."));
    let mut out: Vec<PathBuf> = glue(stem).into_iter().map(|g| g.1).chain([dir.join("library.toml")]).collect();
    // A library in its own folder: everything in there that the compilers can read.
    fn walk(d: &Path, out: &mut Vec<PathBuf>, left: &mut usize) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if *left == 0 { return }
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "target" && n != ".git") {
                    walk(&p, out, left);
                }
            } else if p.extension().is_some_and(|e| ["c", "h", "cpp", "hpp", "cc", "hh", "inl", "rs"].iter().any(|x| e == *x)) {
                *left -= 1;
                out.push(p);
            }
        }
    }
    if dir.file_name() == stem.file_name() {
        walk(dir, &mut out, &mut 5000);
    }
    // Rust libraries that are in a folder of this computer.
    for (_, v) in recipe(dir).unwrap_or_default().dependencies {
        if let Some(p) = v.split_once("path").and_then(|x| x.1.split('"').nth(1)) {
            walk(&dir.join(p), &mut out, &mut 5000);
        }
    }
    out.sort();
    out.dedup();
    out
}

fn quote(s: &str) -> String {
    format!("{s:?}")
}

/// Build what the libraries of a program need, once, and say how `rustc` can use it.
pub fn prepare(code: &str) -> Result<Vec<String>, String> {
    let stems = needed(code);
    let mut deps: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut build = String::new();
    let mut h = DefaultHasher::new();
    for stem in &stems {
        let dir = stem.parent().unwrap_or(Path::new("."));
        let name = stem.file_name().unwrap_or_default().to_string_lossy().to_string();
        let r = recipe(dir)?;
        if r.dependencies.iter().any(|d| d.1.contains("path")) {
            for f in files_of(stem) {
                f.hash(&mut h);
                std::fs::read(&f).unwrap_or_default().hash(&mut h);
            }
        }
        for (k, v) in r.dependencies {
            // Paths are meant from the library's own folder.
            let v = match v.split_once("path") {
                Some((a, b)) if b.trim_start().starts_with('=') && b.matches('"').count() >= 2 => {
                    let p = b.split('"').nth(1).unwrap();
                    format!("{a}path{}", b.replacen(&format!("\"{p}\""), &quote(&dir.join(p).to_string_lossy()), 1))
                }
                _ => v,
            };
            match deps.get(&k) {
                Some((old, from)) if *old != v => return Err(format!("the libraries `{from}` and `{name}` need different versions of `{k}` ({old} and {v})")),
                _ => drop(deps.insert(k, (v, name.clone()))),
            }
        }
        let g = glue(stem);
        if let Some((kind, file)) = g.filter(|g| g.0 != Kind::Rust) {
            for f in files_of(stem) {
                f.hash(&mut h);
                std::fs::read(&f).unwrap_or_default().hash(&mut h);
            }
            let tail = made(code, &name).1;
            tail.hash(&mut h);
            let list = |k: &str| r.native.get(k).cloned().unwrap_or_default();
            let at = |p: &String| quote(&dir.join(p).to_string_lossy());
            let mut sources = list("sources");
            sources.retain(|s| dir.join(s) != file);
            for (cpp, own) in [(false, kind == Kind::C), (true, kind == Kind::Cpp)] {
                let is_cpp = |s: &String| [".cpp", ".cc", ".cxx"].iter().any(|e| s.ends_with(e));
                let mut all: Vec<String> = sources.iter().filter(|s| is_cpp(s) == cpp).map(at).collect();
                if own {
                    all.push(format!("glue({}, {}, {}, {})", quote(&name), quote(tail), quote(&file.to_string_lossy()), cpp));
                }
                if all.is_empty() {
                    continue;
                }
                build += &format!("    {{ let mut b = cc::Build::new(); b.warnings(false).cpp({cpp}); ");
                if cpp {
                    build += "b.std(\"c++17\").flag_if_supported(\"/EHsc\"); ";
                }
                build += &format!("b.include(out()).include({}); ", quote(&dir.to_string_lossy()));
                list("include").iter().for_each(|p| build += &format!("b.include({}); ", at(p)));
                for d in list("define") {
                    let (k, v) = d.split_once('=').map_or((d.as_str(), "None".to_string()), |(k, v)| (k, format!("Some({v:?})")));
                    build += &format!("b.define({k:?}, {v}); ");
                }
                all.iter().for_each(|s| build += &format!("b.file({s}); "));
                build += &format!("b.compile({}); }}\n", quote(&format!("x_{name}_{}", if cpp { "cpp" } else { "c" })));
            }
            list("search").iter().for_each(|p| build += &format!("    println!(\"cargo:rustc-link-search=native={{}}\", {});\n", at(p)));
            list("link").iter().for_each(|l| build += &format!("    println!(\"cargo:rustc-link-lib={l}\");\n"));
        }
    }
    if deps.is_empty() && build.is_empty() {
        return Ok(vec![]);
    }
    let mut toml = String::from("[package]\nname = \"xoco_libraries\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n[profile.dev]\nopt-level = 2\ndebug = false\ndebug-assertions = false\noverflow-checks = true\n");
    if !build.is_empty() {
        toml += "[build-dependencies]\ncc = \"1\"\n";
    }
    toml += "[dependencies]\n";
    deps.iter().for_each(|(k, (v, _))| toml += &format!("{} = {v}\n", quote(k)));
    let build = if build.is_empty() { None } else { Some(format!("{BUILD}\nfn main() {{\n    println!(\"cargo:rerun-if-changed=build.rs\");\n{build}}}\n")) };
    (&toml, &build, env!("CARGO_PKG_VERSION")).hash(&mut h);
    let base = cache_dir().with_file_name("libraries");
    let id = format!("{:016x}", h.finish());
    let dir = base.join(&id);
    // All sets are built in one place, so each needs its own name.
    let toml = toml.replacen("\"xoco_libraries\"", &format!("\"xoco_libraries_{id}\""), 1);
    let done = dir.join("flags.txt");
    if let Some(flags) = read_flags(&done) {
        return Ok(flags);
    }
    let io = |e: std::io::Error| format!("cannot write to {}: {e}", dir.display());
    std::fs::create_dir_all(dir.join("src")).map_err(io)?;
    std::fs::write(dir.join("Cargo.toml"), &toml).map_err(io)?;
    std::fs::write(dir.join("src/lib.rs"), "").map_err(io)?;
    if let Some(b) = &build {
        std::fs::write(dir.join("build.rs"), b).map_err(io)?;
    }
    // The exact versions that worked before are kept with the project.
    let kept = stems.iter().find_map(|s| s.ancestors().find(|a| a.file_name().is_some_and(|n| n == "libraries"))).map(|l| l.join("Cargo.lock"));
    let lock = dir.join("Cargo.lock");
    if let Some(k) = kept.as_ref().filter(|k| k.is_file() && !lock.is_file()) {
        std::fs::copy(k, &lock).map_err(io)?;
    }
    let names: Vec<String> = stems.iter().map(|s| s.file_name().unwrap_or_default().to_string_lossy().to_string()).collect();
    if std::env::var_os("XOCO_QUIET").is_none() {
        eprintln!("building the libraries ({}), only this once ...", names.join(", "));
    }
    let shared = base.join("built");
    let built = run_cargo(&dir, &shared, &["build", "--message-format=json-render-diagnostics"])?;
    let mut flags = vec!["-L".to_string(), format!("dependency={}", shared.join("debug").join("deps").display())];
    // Which name a program uses for which library: `cargo metadata` knows.
    let meta = metadata(&dir, &shared, true)?;
    let root = meta["resolve"]["root"].str().to_string();
    let wanted: Vec<(String, String)> = meta["resolve"]["nodes"].list().iter().filter(|n| n["id"].str() == root).flat_map(|n| n["deps"].list()).filter(|d| d["dep_kinds"].list().iter().any(|k| k["kind"] == Json::Null)).map(|d| (d["name"].str().to_string(), d["pkg"].str().to_string())).collect();
    let mut found = 0;
    for m in built.lines().filter_map(json::parse) {
        match m["reason"].str() {
            "compiler-artifact" => {
                let id = m["package_id"].str();
                let rlib = m["filenames"].list().iter().map(Json::str).find(|f| [".rlib", ".dll", ".so", ".dylib"].iter().any(|e| f.ends_with(e)));
                let lib = m["target"]["kind"].list().iter().any(|k| ["lib", "rlib", "proc-macro", "dylib"].contains(&k.str()));
                let Some(file) = rlib.filter(|_| lib) else { continue };
                for (n, _) in wanted.iter().filter(|w| w.1 == id) {
                    flags.extend(["--extern".into(), format!("{n}={file}")]);
                    found += 1;
                }
                if id == root && build.is_some() {
                    flags.extend(["--extern".into(), format!("xoco_libraries={file}")]);
                }
            }
            "build-script-executed" => m["linked_paths"].list().iter().for_each(|p| flags.extend(["-L".into(), p.str().to_string()])),
            _ => {}
        }
    }
    if found < wanted.len() {
        return Err("a library was built, but cargo did not say where it is".into());
    }
    if let Some(k) = kept.filter(|k| !k.is_file()) {
        let _ = std::fs::copy(&lock, k);
    }
    std::fs::write(&done, flags.join("\n")).map_err(io)?;
    Ok(flags)
}

/// Flags from last time, if everything they name is still there.
fn read_flags(file: &Path) -> Option<Vec<String>> {
    let flags: Vec<String> = std::fs::read_to_string(file).ok()?.lines().map(String::from).collect();
    let there = |f: &String| f.split_once('=').is_none_or(|(_, p)| !p.contains(['/', '\\']) || Path::new(p).exists());
    flags.iter().all(there).then_some(flags)
}

/// Only what this computer needs, not what other systems would.
pub fn metadata(dir: &Path, target: &Path, here: bool) -> Result<Json, String> {
    let about = quiet(&mut Command::new("rustc")).arg("-vV").output().map_err(|_| "libraries need Rust: https://rustup.rs".to_string())?;
    let host = String::from_utf8_lossy(&about.stdout).lines().find_map(|l| l.strip_prefix("host: ").map(String::from)).unwrap_or_default();
    let all = run_cargo_as(dir, target, &["metadata", "--format-version=1", "--filter-platform", &host], here)?;
    json::parse(&all).ok_or("cargo gave an unreadable answer".into())
}

/// Run `cargo` in `dir`; first with what is on this computer already.
pub fn run_cargo(dir: &Path, target: &Path, args: &[&str]) -> Result<String, String> {
    run_cargo_as(dir, target, args, true)
}
/// `here`: first try with what is on this computer. Otherwise look for the newest at once.
pub fn run_cargo_as(dir: &Path, target: &Path, args: &[&str], here: bool) -> Result<String, String> {
    let go = |offline: bool| {
        let mut c = Command::new("cargo");
        quiet(&mut c).args(args).current_dir(dir).env("CARGO_TARGET_DIR", target).env_remove("RUSTFLAGS").env_remove("CARGO_ENCODED_RUSTFLAGS").stdin(std::process::Stdio::null());
        if args.first() == Some(&"rustdoc") {
            // Descriptions as JSON are not final in Rust yet.
            c.env("RUSTC_BOOTSTRAP", "1");
            let at = args.iter().position(|a| *a == "--").unwrap_or(args.len());
            c = Command::new("cargo");
            quiet(&mut c).args(&args[..at]).args(offline.then_some("--offline")).args(&args[at..]).current_dir(dir).env("CARGO_TARGET_DIR", target).env("RUSTC_BOOTSTRAP", "1").stdin(std::process::Stdio::null());
        } else if offline {
            c.arg("--offline");
        }
        c.output().map_err(|_| "libraries need cargo, which comes with Rust: https://rustup.rs".to_string())
    };
    let mut out = go(here)?;
    if here && !out.status.success() {
        let old = String::from_utf8_lossy(&out.stderr).to_string();
        // Compiling failed, or something has to be fetched first?
        if ["offline", "no matching package", "failed to select", "unable to update", "failed to download"].iter().any(|w| old.contains(w)) {
            out = go(false)?;
        }
    }
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).to_string());
    }
    Err(explain(&String::from_utf8_lossy(&out.stderr)))
}

/// The part of cargo's answer that says what is wrong.
fn explain(all: &str) -> String {
    let keep: Vec<&str> = all.lines().map(str::trim_end).filter(|l| !l.trim().is_empty() && !["cargo:", "CC_", "CFLAGS", "HOST", "TARGET", "PATH =", "INCLUDE =", "LIB =", "Compiling", "Locking", "Updating", "Downloading", "Downloaded"].iter().any(|w| l.trim_start().starts_with(w)) && !l.ends_with("= None")).collect();
    let told: Vec<&str> = keep.iter().copied().filter(|l| !l.contains("cc-rs") && !l.contains("custom build command")).filter(|l| l.contains("error") || l.contains("undeclared") || l.contains("undefined")).collect();
    let from = if told.is_empty() { &keep } else { &told };
    let mut s = from.iter().take(12).map(|l| l.trim().replace("\\\\", "\\")).collect::<Vec<_>>().join("\n");
    if from.len() > 12 {
        s += "\n...";
    }
    format!("a library could not be built:\n{s}")
}

const BUILD: &str = r##"
fn out() -> std::path::PathBuf { std::env::var_os("OUT_DIR").unwrap().into() }
/// The library's own file, and what calls it.
fn glue(name: &str, tail: &str, file: &str, cpp: bool) -> std::path::PathBuf {
    println!("cargo:rerun-if-changed={file}");
    let all = out().join(format!("{name}_all.{}", if cpp { "cpp" } else { "c" }));
    std::fs::write(&all, format!("#include {file:?}\n{tail}")).unwrap();
    all
}
"##;
