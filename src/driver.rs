//! From source files to a checked program, and on to an executable.
use crate::diag::{Diag, Severity, SourceFile, Span};
use crate::{check, codegen, hir, lexer, own, parser};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

pub const PRELUDE: &str = include_str!("../runtime/prelude.xoco");
/// Modules that come with Xoco: `import time` finds them if there is no file with that name.
pub const MODULES: &[(&str, &str)] = &[("collections", include_str!("../runtime/collections.xoco")), ("exceptions", include_str!("../runtime/exceptions.xoco")), ("time", include_str!("../runtime/time.xoco")), ("java", include_str!("../runtime/java.xoco")), ("ui", include_str!("../runtime/ui.xoco"))];
/// Their files are only called this; they are inside the compiler.
pub const OWN: &str = "<xoco>";
const RUNTIME: &str = include_str!("../runtime/rt.rs");
const DEBUG: &str = include_str!("../runtime/debug.rs");

pub struct Compiled {
    pub files: Vec<SourceFile>,
    pub diags: Vec<Diag>,
    pub code: Option<String>,
}

/// How to look at a program: the command only wants the result, an editor wants more.
#[derive(Default)]
pub struct Ask<'a> {
    /// Text that is newer than the file on disk.
    pub text: Option<&'a dyn Fn(&Path) -> Option<String>>,
    /// Remember what every name means.
    pub marks: bool,
    /// Work around mistakes in the writing, to understand the rest.
    pub mend: bool,
    /// Where the cursor is in the first file, to find out what fits there.
    pub hole: Option<usize>,
    /// Only the `test` blocks run, so no `main` is needed.
    pub tests: bool,
}

pub struct Front {
    pub files: Vec<SourceFile>,
    pub diags: Vec<Diag>,
    pub cx: check::Cx,
    pub modules: Vec<(u16, Outline)>,
    pub mutated: HashSet<hir::LocalId>,
    pub copied: own::Copied,
    /// Some lines were left out to understand the rest.
    pub mended: bool,
}

/// What a file declares, for the structure view; the checker uses up the tree itself.
pub type Outline = crate::ide::Outline;

pub fn failed(ds: &[Diag]) -> bool {
    ds.iter().any(|d| d.sev == Severity::Error)
}

fn shown(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

/// The text of a module that comes with Xoco, called `<xoco>/time.xoco` for example.
pub fn own_text(p: &Path) -> Option<&'static str> {
    let n = p.strip_prefix(OWN).ok()?;
    MODULES.iter().find(|m| n == Path::new(m.0).with_extension("xoco")).map(|m| m.1)
}

/// Run the whole front end on a program and everything it imports.
pub fn front(entry: &Path, ask: &Ask) -> Result<Front, String> {
    let own = own_text;
    let read = |p: &Path| -> Result<String, String> {
        if let Some(t) = own(p) {
            return Ok(t.into());
        }
        match ask.text.and_then(|t| t(p)) {
            Some(t) => Ok(t),
            None => std::fs::read_to_string(p).map_err(|e| format!("cannot open {}: {e}", p.display())),
        }
    };
    let mut files = vec![SourceFile { name: "<built in>".into(), text: PRELUDE.into() }];
    let mut cx = check::Cx::new();
    cx.in_prelude = true;
    let toks = lexer::lex_prelude(PRELUDE);
    cx.declare_all(vec![(0, parser::parse(toks, Default::default()).expect("prelude parses"))]);
    cx.in_prelude = false;
    if ask.marks {
        cx.marks = Some(Default::default());
    }

    let mut paths: HashMap<PathBuf, u16> = HashMap::new();
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    files.push(SourceFile { name: shown(entry), text: read(entry)? });
    paths.insert(real(entry), 1);
    let mut todo = vec![(1u16, entry.to_path_buf())];
    let mut diags = vec![];
    let mut mended = false;
    // All files first: an `infix function` in one changes how another is read.
    let mut texts = vec![];
    let mut infix = HashSet::new();
    while let Some((id, path)) = todo.pop() {
        let mut text = files[id as usize].text.clone();
        if let (1, Some(at)) = (id, ask.hole) {
            text.insert(at.min(text.len()), check::HOLE);
        }
        let toks = match if own(&path).is_some() { Ok(lexer::lex_own(&text, id)) } else { lexer::lex(&text, id) } {
            Ok(t) => t,
            Err(d) => {
                diags.push(d);
                if !ask.mend {
                    continue;
                }
                mended = true;
                let Some(t) = crate::mend::lexed(&mut text, id) else { continue };
                t
            }
        };
        parser::infix_names(&toks, &mut infix);
        for import in parser::imports(&toks) {
            let rel: PathBuf = import.iter().map(|n| n.s.as_str()).collect::<PathBuf>().with_extension("xoco");
            let span: Span = import[0].span.to(import.last().unwrap().span);
            let there = |p: &PathBuf| p.is_file() || ask.text.is_some_and(|t| t(p).is_some());
            let found = [path.parent(), entry.parent()].into_iter().flatten().map(|d| d.join(&rel)).find(there);
            let found = found.or_else(|| (import.len() == 1).then(|| crate::library::find(&import[0].s, entry)).flatten());
            let found = found.or_else(|| Some(Path::new(OWN).join(&rel)).filter(|p| own(p).is_some()));
            let Some(p) = found else {
                if ask.hole.is_none() {
                    diags.push(Diag::error("import", span, format!("there is no file `{}` next to this one", rel.display())).help(format!("check the name, or get a library with it: xoco add {}", import[0].s)));
                }
                continue;
            };
            let key = real(&p);
            let target = match paths.get(&key) {
                Some(t) => *t,
                None => {
                    let t = files.len() as u16;
                    files.push(SourceFile { name: shown(&p), text: read(&p)? });
                    paths.insert(key, t);
                    todo.push((t, p));
                    t
                }
            };
            cx.refer(import.last().unwrap().span, check::Sym::Module(target));
            cx.imports.entry(id).or_default().push((import.last().unwrap().s.clone(), target));
        }
        texts.push((id, toks, text));
    }
    // `throw new Exception("...")` and `new TreeMap<>()` need no `import`.
    const ERRORS: &[&str] = &[
        "Exception", "RuntimeException", "IllegalArgumentException", "IllegalStateException", "UnsupportedOperationException", "NumberFormatException", "ArithmeticException",
        "IndexOutOfBoundsException", "NoSuchElementException", "IOException", "FileNotFoundException",
    ];
    // Each stands for itself: a program with its own `Random` still gets the `Scanner`.
    const JAVA: &[&str] = &[
        "Iterator", "Iterable", "hasNext", "InputStreamReader", "FileReader", "BufferedReader", "Scanner", "Thread", "ExecutorService", "Executors", "AtomicInteger", "AtomicLong",
        "AtomicBoolean", "ConcurrentHashMap", "ReentrantLock", "Random", "iterator", "LinkedBlockingQueue", "ArrayBlockingQueue", "BlockingQueue", "Files", "Path", "Paths", "File", "FileWriter", "BufferedWriter", "PrintWriter",
    ];
    const KEPT: &[&str] = &["TreeMap", "TreeSet", "ArrayDeque", "Deque", "Queue", "Stack", "PriorityQueue"];
    // Under the names that Java has for them
    const TIME: &[&str] = &["LocalDate", "LocalDateTime"];
    for (file, all, more) in [("java", JAVA, &[][..]), ("exceptions", ERRORS, &[][..]), ("collections", KEPT, &[]), ("time", TIME, &[])] {
        let named = |t: &lexer::Token, all: &[&str]| matches!(&t.tok, lexer::Tok::Ident(n) if all.contains(&n.as_str()));
        let made = |w: &[lexer::Token]| matches!(w[0].tok, lexer::Tok::Kw("class" | "enum" | "interface" | "type")) || matches!(&w[0].tok, lexer::Tok::Ident(n) if n == "record");
        let at = Path::new(OWN).join(format!("{file}.xoco"));
        let there = paths.get(&real(&at)).copied();
        let own_ones = texts.iter().any(|(id, ts, _)| Some(*id) != there && ts.windows(2).any(|w| made(w) && (named(&w[1], all) || named(&w[1], more))));
        let taken = |t: &lexer::Token| texts.iter().any(|(id, ts, _)| Some(*id) != there && ts.windows(2).any(|w| made(w) && w[1].tok == t.tok));
        let alone = ["java", "collections"].contains(&file);
        let own_ones = own_ones && !alone;
        let using = |ts: &[lexer::Token]| ts.iter().any(|t| named(t, all) && (!alone || !taken(t))) || parser::uses_java_util(ts) && ts.iter().any(|t| named(t, more));
        let using: Vec<u16> = texts.iter().filter(|(id, ts, _)| Some(*id) != there && using(ts)).map(|x| x.0).collect();
        if own_ones || using.is_empty() {
            continue;
        }
        let id = there.unwrap_or_else(|| {
            let id = files.len() as u16;
            let text = own_text(&at).unwrap().to_string();
            files.push(SourceFile { name: shown(&at), text: text.clone() });
            texts.push((id, lexer::lex_own(&text, id), text));
            id
        });
        for u in using {
            let has = cx.imports.entry(u).or_default();
            if has.iter().all(|x| x.1 != id) {
                has.push((file.into(), id));
            }
        }
    }
    let infix = Rc::new(infix);
    let mut modules = vec![];
    for (id, toks, text) in texts {
        let mut parsed = parser::parse(toks, infix.clone());
        if let Err(d) = &parsed {
            if diags.iter().all(|o: &Diag| o.span.file != id) {
                diags.push(d.clone());
            }
            if ask.mend {
                mended = true;
                let hole = ask.hole.filter(|_| id == 1);
                parsed = crate::mend::parsed(text, id, &infix, hole);
            }
        }
        let Ok(m) = parsed else { continue };
        let script = m.funs.iter().find(|f| f.name.s == "main" && f.name.span.hi - f.name.span.lo != 4);
        if let (true, Some(f)) = (id != 1, script) {
            let d = Diag::error("import", f.name.span, "an imported file can only have functions, classes and constants").help("move the statements into a function");
            diags.push(d);
        }
        modules.push((id, m));
    }
    let outlines = if ask.marks { modules.iter().map(|(id, m)| (*id, crate::ide::outline(m))).collect() } else { vec![] };
    let mut out = Front { files, diags, cx, modules: outlines, mutated: HashSet::new(), copied: HashSet::new(), mended };
    if !out.diags.is_empty() && !ask.mend {
        return Ok(out);
    }
    let written = !out.diags.is_empty();
    let said: Vec<_> = modules.iter_mut().flat_map(|(_, m)| std::mem::take(&mut m.said)).collect();
    // Every name must exist before any type that mentions it is resolved.
    out.cx.declare_all(modules);
    out.cx.check_all();
    if ask.marks {
        out.cx.said(said);
    }
    let mut found = std::mem::take(&mut out.cx.diags);
    if ask.marks || ask.tests {
        // In an editor every file is looked at by itself, also those without a `main`.
        found.retain(|d| !(d.code == "main" && d.msg.starts_with("there is no")));
    }
    if written || ask.hole.is_some() {
        // What was left out would only cause confusing messages.
        out.diags.sort_by_key(|d| (d.span.file, d.span.lo));
        return Ok(out);
    }
    out.diags = found;
    if !failed(&out.diags) {
        let (more, mutated, copied) = own::check(&out.cx.p);
        out.diags.extend(more);
        out.diags.extend(crate::natives::problems(&out.cx.p, &out.files));
        for (i, l) in out.cx.p.locals.iter().enumerate() {
            if l.kind != hir::LocalKind::Let || l.name.starts_with(['$', '_']) {
                continue;
            }
            if !l.used {
                out.diags.push(Diag::warning("unused", l.span, format!("`{}` is never used", l.name)).help(format!("remove it, or call it `_{}` to keep it", l.name)));
            } else if l.mutable && !mutated.contains(&i) && !out.cx.p.finals.contains(&l.span) && !typed_first(&out.files[l.span.file as usize].text, l.span.lo as usize) {
                out.diags.push(Diag::warning("needless-var", l.span, format!("`{}` never changes", l.name)).help("declare it with `val`"));
            }
        }
        if failed(&out.diags) {
            // Next to a mistake these would only be confusing.
            out.diags.retain(|d| !["unused", "needless-var"].contains(&d.code));
        }
        (out.mutated, out.copied) = (mutated, copied);
    }
    out.diags.sort_by_key(|d| (d.sev == Severity::Error, d.span.file, d.span.lo));
    for d in &mut out.diags {
        // The hidden names of constructor parameters
        let clean = |s: &mut String| *s = s.replace(parser::GIVEN, "").replace(parser::HELD, "");
        clean(&mut d.msg);
        d.help.iter_mut().for_each(clean);
        let text = &out.files[d.span.file as usize].text;
        if d.code == "missing-case" && text[d.span.lo as usize..].starts_with("switch") {
            d.span.hi = d.span.lo + 6;
            d.msg = d.msg.replace("this `when`", "this `switch`");
            if let Some(h) = &mut d.help {
                *h = h.replace("an `else ->", "a `default ->");
                if let Some(rest) = h.strip_prefix("add `").filter(|r| !h.starts_with("add a ") && !r.is_empty()) {
                    *h = format!("add `case {rest}");
                }
            }
        }
    }
    // One mistake is said once, also if two rules found it.
    out.diags.dedup_by(|a, b| a.code == b.code && (a.span.file, a.span.lo) == (b.span.file, b.span.lo) && a.msg == b.msg);
    Ok(out)
}

/// `int age = 5`, which asks for no choice between `val` and `var`.
fn typed_first(text: &str, name: usize) -> bool {
    let line = text[..name].trim_end();
    if let (Some(rest), start) = (line.strip_suffix(','), line.rfind('\n').map_or(0, |i| i + 1)) {
        // `int a = 1, b = 2`
        return !rest[start.min(rest.len())..].contains("var ");
    }
    line.ends_with(['>', '?', ']']) || line.ends_with(|c: char| c.is_alphanumeric() || c == '_') && !line.ends_with("var")
}

/// What to make out of a program.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Make {
    /// Run its `test` blocks instead of `main`.
    pub tests: bool,
    /// Let a debugger look inside.
    pub debug: bool,
    /// Keep also what is not used of the libraries, to try it.
    pub all: bool,
}

pub fn compile(entry: &Path) -> Result<Compiled, String> {
    compile_as(entry, Make::default(), None)
}

pub fn compile_as(entry: &Path, make: Make, text: Option<&dyn Fn(&Path) -> Option<String>>) -> Result<Compiled, String> {
    let f = front(entry, &Ask { tests: make.tests, text, ..Ask::default() })?;
    let code = (!failed(&f.diags)).then(|| {
        let seen = make.debug.then(|| own::checked(&f.cx.p, true).3);
        let how = codegen::How { tests: make.tests, debug: seen.as_ref(), all: make.all };
        if make.debug { codegen::generate(&f.cx.p, &f.files, &format!("{RUNTIME}\n{DEBUG}"), &f.copied, &how) } else { codegen::generate(&f.cx.p, &f.files, RUNTIME, &f.copied, &how) }
    });
    Ok(Compiled { files: f.files, diags: f.diags, code })
}

/// Without a window of its own when a window program starts it.
pub fn quiet(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(c, 0x0800_0000);
    c
}

/// The folder `xoco-data` next to the program, if there is one. Then everything is kept in there,
/// and Xoco can be carried around on a stick.
pub fn carried() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.join("xoco-data");
    dir.is_dir().then_some(dir)
}

/// Built programs are kept in the user's own cache folder, so projects stay clean.
pub fn cache_dir() -> PathBuf {
    if let Some(d) = carried() {
        return d.join("programs");
    }
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) { var("LOCALAPPDATA") } else { var("XDG_CACHE_HOME").or_else(|| Some(var("HOME")?.join(".cache"))) };
    base.unwrap_or_else(std::env::temp_dir).join("xoco").join("programs")
}

/// Forget programs that were built more than two weeks ago.
fn tidy(dir: &Path) {
    let old = std::time::Duration::from_secs(14 * 24 * 3600);
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let age = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > old) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Make an executable. `quick`: build it fast, rather than making it run fast.
pub fn build(entry: &Path, code: &str, quick: bool) -> Result<PathBuf, String> {
    crate::library::headers(code);
    let mut h = DefaultHasher::new();
    (code, env!("CARGO_PKG_VERSION"), quick).hash(&mut h);
    crate::library::hash_into(code, &mut h);
    let dir = cache_dir();
    let stem = entry.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let name = format!("{stem}-{:016x}", h.finish());
    let exe = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if exe.is_file() {
        return Ok(exe);
    }
    let libraries = crate::library::prepare(code)?;
    // Two builds at once, also of the same program, stay out of each other's way.
    static BUILDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let own = format!("{name}.{}-{}", std::process::id(), BUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let rs = dir.join(format!("{own}.rs"));
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&rs, code)) {
        return Err(format!("cannot write to {}: {e}", dir.display()));
    }
    tidy(&dir);
    // Build under a temporary name, so an interrupted build is never reused.
    let part = dir.join(format!("{own}.part"));
    let rustc = |extra: &[&str]| {
        quiet(&mut Command::new("rustc"))
            .args(["--edition", "2024", "-C", if quick { "opt-level=0" } else { "opt-level=3" }, "-C", "debuginfo=0", "--crate-name", "program"])
            .args(extra)
            .args(&libraries)
            .arg("-o")
            .arg(&part)
            .arg(&rs)
            .output()
    };
    // Rust's bundled linker is quicker than Microsoft's; fall back if it cannot be used.
    let fast: &[&str] = if cfg!(windows) { &["-C", "linker=rust-lld"] } else { &[] };
    let mut out = rustc(fast);
    if cfg!(windows) && out.as_ref().is_ok_and(|o| !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("link")) {
        out = rustc(&[]);
    }
    match out {
        Err(_) => {
            Err("Xoco needs the Rust compiler to build programs. Install it from https://rustup.rs".into())
        }
        Ok(o) if !o.status.success() => {
            let said = String::from_utf8_lossy(&o.stderr).to_string();
            if code.starts_with(crate::library::MARK) {
                return Err(format!("a library does not fit what its .xoco file says. The Rust compiler said:\n{said}\nThe whole code is in {}.", rs.display()));
            }
            Err(format!("this is a bug in the Xoco compiler, not in your program.\nThe generated code is in {}. The Rust compiler said:\n{}", rs.display(), said))
        }
        Ok(_) => match std::fs::remove_file(&rs).and(std::fs::rename(&part, &exe)) {
            Err(e) if !exe.is_file() => {
                Err(format!("cannot write {}: {e}", exe.display()))
            }
            _ => Ok(exe),
        },
    }
}

