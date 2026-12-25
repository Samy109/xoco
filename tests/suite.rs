//! `tests/ok/*.xoco` must print exactly their `.out` file.
//! `tests/err/*.xoco` hold many small programs, split by `//# code` lines; each
//! must report exactly that error code (`code ~ text` also looks for the text) (`stops: text` = fails when run).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

fn xoco(cmd: &str, file: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xoco")).arg(cmd).arg(file).env("NO_COLOR", "1")
        // Keep test programs out of the user's own cache.
        .env(if cfg!(windows) { "LOCALAPPDATA" } else { "XDG_CACHE_HOME" }, env!("CARGO_TARGET_TMPDIR"))
        .output().unwrap()
}

fn sources(dir: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "xoco")).collect();
    v.sort();
    v
}

/// Run jobs on a few threads and collect what went wrong.
fn all<T: Sync>(jobs: &[T], run: impl Fn(&T) -> Result<(), String> + Sync) {
    let (next, bad) = (AtomicUsize::new(0), Mutex::new(vec![]));
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                while let Some(j) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(e) = run(j) {
                        bad.lock().unwrap().push(e);
                    }
                }
            });
        }
    });
    let bad = bad.into_inner().unwrap();
    assert!(bad.is_empty(), "{} of {} failed:\n\n{}", bad.len(), jobs.len(), bad.join("\n\n"));
}

#[test]
fn programs_print_the_right_thing() {
    let mut files = sources("tests/ok");
    files.extend(sources("examples").into_iter().filter(|p| p.with_extension("out").exists()));
    all(&files, |f| {
        let o = xoco("run", f);
        let want = std::fs::read_to_string(f.with_extension("out")).unwrap().replace("\r\n", "\n");
        let got = String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n");
        if o.status.success() && got == want {
            return Ok(());
        }
        let diff = got.lines().zip(want.lines()).enumerate().find(|(_, (a, b))| a != b);
        Err(format!("{}: first difference {diff:?}\n{}", f.display(), String::from_utf8_lossy(&o.stderr).chars().take(3000).collect::<String>()))
    });
}

#[test]
fn mistakes_are_caught() {
    let dir = std::env::temp_dir().join(format!("xoco-err-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut jobs = vec![];
    for f in sources("tests/err") {
        let text = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
        for (i, part) in text.split("//# ").skip(1).enumerate() {
            let (code, body) = part.split_once('\n').unwrap();
            let path = dir.join(format!("{}_{i}.xoco", f.file_stem().unwrap().to_string_lossy()));
            std::fs::write(&path, body).unwrap();
            jobs.push((code.trim().to_string(), path, body.to_string()));
        }
    }
    all(&jobs, |(code, path, body)| {
        let stops = code.strip_prefix("stops: ");
        let o = xoco(if stops.is_some() { "run" } else { "check" }, path);
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        // `code ~ text`: the report must also contain the text.
        let (code, hint) = code.split_once(" ~ ").unwrap_or((code, ""));
        let ok = err.contains(hint) && match (stops, code.strip_prefix("warning ")) {
            (Some(s), _) => !o.status.success() && err.contains("The program stopped") && err.contains(s),
            (_, Some(w)) => o.status.success() && err.contains(&format!("warning[{w}]")),
            _ if code == "fine" => o.status.success() && err.is_empty(),
            _ => !o.status.success() && err.matches("error[").count() == 1 && err.contains(&format!("error[{code}]")),
        };
        if ok { Ok(()) } else { Err(format!("wanted `{code}` for:\n{body}\ngot:\n{err}")) }
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every `xoco` block in the docs must run and print the `text` block after it.
/// `xoco-error CODE` blocks must report that error.
#[test]
fn documentation_is_true() {
    let dir = std::env::temp_dir().join(format!("xoco-docs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut jobs = vec![];
    for doc in ["README.md", "docs/LEARN.md"] {
        let text = std::fs::read_to_string(doc).unwrap().replace("\r\n", "\n");
        let parts: Vec<&str> = text.split("```").collect();
        for (i, part) in parts.iter().enumerate().skip(1).step_by(2) {
            let (tag, body) = part.split_once('\n').unwrap();
            let want = match tag.strip_prefix("xoco-error ") {
                Some(code) => Err(code.to_string()),
                None if tag == "xoco" => Ok(parts[i + 2].strip_prefix("text\n").expect("output follows").to_string()),
                None => continue,
            };
            let path = dir.join(format!("block{}.xoco", jobs.len()));
            std::fs::write(&path, body).unwrap();
            jobs.push((path, body.to_string(), want));
        }
    }
    assert!(jobs.len() > 15);
    all(&jobs, |(path, body, want)| {
        let o = xoco(if want.is_ok() { "run" } else { "check" }, path);
        let (out, err) = (String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"), String::from_utf8_lossy(&o.stderr).to_string());
        let ok = match want {
            Ok(w) => o.status.success() && out == *w && err.is_empty(),
            Err(code) => !o.status.success() && err.contains(&format!("error[{code}]")),
        };
        if ok { Ok(()) } else { Err(format!("{body}\nprinted:\n{out}\n{err}")) }
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A program that a debugger can look into still does the same thing.
#[test]
fn debug_builds_do_the_same() {
    use xoco::driver::{Make, build, compile_as};
    // SAFETY: nothing else in this test reads it while it is set.
    unsafe { std::env::set_var(if cfg!(windows) { "LOCALAPPDATA" } else { "XDG_CACHE_HOME" }, env!("CARGO_TARGET_TMPDIR")) };
    let mut files = sources("tests/ok");
    files.extend(sources("examples").into_iter().filter(|p| p.with_extension("out").exists()));
    all(&files, |f| {
        let f = f.clone();
        let made = std::thread::Builder::new().stack_size(64 << 20).spawn(move || {
            let c = compile_as(&f, Make { debug: true, ..Make::default() }, None)?;
            Ok::<_, String>((build(&f, &c.code.ok_or("it has mistakes")?, true).map_err(|e| e.chars().take(6000).collect::<String>())?, f))
        });
        let (exe, f) = made.unwrap().join().unwrap()?;
        let o = Command::new(exe).output().unwrap();
        let want = std::fs::read_to_string(f.with_extension("out")).unwrap().replace("\r\n", "\n");
        if String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n") == want { Ok(()) } else { Err(format!("{}: it prints something else\n{}", f.display(), String::from_utf8_lossy(&o.stderr))) }
    });
}

#[test]
fn tests_run_and_fail() {
    let path = std::env::temp_dir().join(format!("xoco-tests-{}.xoco", std::process::id()));
    std::fs::write(&path, "fun half(x: Int) = x / 2\ntest \"half of ten\" { assert(half(10) == 5) }\ntest \"a wrong one\" { assert(half(3) == 2, \"half is $1\") }\ntest \"divides\" { val z = 0; println(1 / z) }\n".replace("$1", "off")).unwrap();
    let o = xoco("test", &path);
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(!o.status.success() && out.contains("ok   half of ten") && out.contains("FAIL a wrong one") && out.contains("half is off") && out.contains("cannot divide by zero") && out.contains("3 tests: 1 passed, 2 failed"), "{out}\n{}", String::from_utf8_lossy(&o.stderr));
    let _ = std::fs::remove_file(&path);
}

/// A file of tests needs no `main`, but its mistakes are still found.
#[test]
fn tests_can_be_checked() {
    let path = std::env::temp_dir().join(format!("xoco-only-tests-{}.xoco", std::process::id()));
    let half = "fun half(x: Int): Int = x / 2\n";
    let good = format!("{half}test \"half of ten\" {{ assert(half(10) == 5) }}\n");
    let wrong = format!("{half}test \"half of ten\" {{ assert(half(\"ten\") == 5) }}\n");
    let odd = format!("{good}fun main(n: Int) {{ println(n) }}\n");
    for (text, fine, says) in [(good.as_str(), true, "No mistakes found."), (&wrong, false, "error[type-mismatch]"), (&odd, false, "error[main]"), (half, false, "there is no `main` function")] {
        std::fs::write(&path, text).unwrap();
        let o = xoco("check", &path);
        let out = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success() == fine && out.contains(says), "{text}\n{out}");
    }
    let _ = std::fs::remove_file(&path);
}

/// Tidying twice is the same as tidying once, and never changes a program.
#[test]
fn formatting_is_stable() {
    let mut files = sources("tests/ok");
    files.extend(sources("tests/ok/lib"));
    files.extend(sources("examples"));
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let once = xoco::format::format(&text);
        assert_eq!(once, xoco::format::format(&once), "{}", f.display());
        let far = once.lines().zip(text.lines()).filter(|(a, b)| a != b).map(|(a, b)| format!("{b}\n  -> {a}")).collect::<Vec<_>>();
        assert!(!f.starts_with("examples") || far.len() * 4 < text.lines().count() + 8, "{} changes a lot:\n{}", f.display(), far.join("\n"));
    }
}

/// What a library does wrong stops the program with a message that says where.
#[test]
fn libraries_fail_clearly() {
    all(&sources("tests/ok/libraries"), |f| {
        let want = std::fs::read_to_string(f).unwrap().lines().next().unwrap().replace("// stops: ", "");
        let o = xoco("run", f);
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        if !o.status.success() && err.contains("The program stopped") && err.contains(&want) && err.contains(".xoco:") { Ok(()) } else { Err(format!("{}: wanted `{want}`, got:\n{err}", f.display())) }
    });
}

/// `xoco add` with a real library. Without a connection there is nothing to test.
#[test]
fn rust_libraries_can_be_added() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("add-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let go = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_xoco")).args(args).current_dir(&dir).env("NO_COLOR", "1").env(if cfg!(windows) { "LOCALAPPDATA" } else { "XDG_CACHE_HOME" }, env!("CARGO_TARGET_TMPDIR")).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
    };
    let (ok, said) = go(&["add", "semver", "1"]);
    if !ok && ["download", "offline", "resolve host", "index", "network"].iter().any(|w| said.contains(w)) {
        eprintln!("skipped, there is no connection: {said}");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    assert!(ok, "{said}");
    std::fs::write(dir.join("a.xoco"), "import semver\nfun main() {\n    try {\n        println(Version.parse(\"1.2.3\") < Version(1, 10, 0))\n        println(VersionReq.parse(\">=1.2\").matches(Version(1, 1, 0)))\n        Version.parse(\"oh\")\n    } catch (e) { println(e) }\n}\n").unwrap();
    let (ok, said) = go(&["run", "a.xoco"]);
    assert!(ok && said.contains("true\nfalse\nunexpected character"), "{said}");
    assert!(go(&["libraries"]).1.contains("semver"));
    assert!(go(&["remove", "semver"]).0 && !dir.join("libraries/semver").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
