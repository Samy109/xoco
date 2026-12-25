//! The `xoco` command.
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use xoco::diag::Severity;
use xoco::driver::{Make, build, compile_as};

const HELP: &str = "Xoco, a small safe language that compiles to native programs

  xoco hello.xoco             run a program
  xoco run hello.xoco a b     run it with arguments
  xoco build hello.xoco       make hello.exe        (-o NAME to choose the name)
  xoco check hello.xoco       look for mistakes without running
  xoco test hello.xoco        run its tests; a folder runs all tests inside
  xoco format hello.xoco      tidy the way the code is written
  xoco new hello              write a first program for you
  xoco emit hello.xoco        show the Rust code it becomes

  xoco add regex              get a library that was written in Rust, from crates.io
                              (regex 1.12 for a version, image with png for an extra part;
                              a folder, a Git address or a C header work too)
  xoco remove regex           take it out again
  xoco libraries              show the libraries of this project

  xoco version                show which version this is

The .xoco at the end of a name can be left out after a command.";

/// Report problems; returns the generated code if there were no errors.
fn front(entry: &Path, make: Make) -> Option<String> {
    let c = match compile_as(entry, make, None) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return None;
        }
    };
    for d in &c.diags {
        eprintln!("{}", d.render(&c.files));
    }
    let n = c.diags.iter().filter(|d| d.sev == Severity::Error).count();
    if n > 0 {
        eprintln!("Found {n} problem{} to fix.", if n == 1 { "" } else { "s" });
    }
    c.code
}

/// `hello` can stand for `hello.xoco`.
fn with_ending(name: &str) -> PathBuf {
    if name.ends_with(".xoco") { PathBuf::from(name) } else { PathBuf::from(format!("{name}.xoco")) }
}

fn new_program(name: &str) -> ExitCode {
    let path = with_ending(name);
    if path.exists() {
        eprintln!("error: {} already exists", path.display());
        return ExitCode::FAILURE;
    }
    let text = "val name = ask(\"What is your name? \")\nprintln(\"Hello, $name!\")\n";
    if let Err(e) = std::fs::write(&path, text) {
        eprintln!("error: cannot write {}: {e}", path.display());
        return ExitCode::FAILURE;
    }
    println!("Made {}. Run it with: xoco {}", path.display(), path.display());
    ExitCode::SUCCESS
}

/// All programs in a folder, or just this one.
fn sources(at: &Path, out: &mut Vec<PathBuf>) {
    if !at.is_dir() {
        return out.push(at.to_path_buf());
    }
    let mut all: Vec<PathBuf> = std::fs::read_dir(at).into_iter().flatten().flatten().map(|f| f.path()).collect();
    all.sort();
    for p in all {
        let hidden = p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if p.is_dir() && !hidden || p.extension().is_some_and(|x| x == "xoco") {
            sources(&p, out);
        }
    }
}

/// `xoco test` and `xoco format`, which can do several files at once.
fn many(cmd: &str, names: &[String]) -> ExitCode {
    let mut files = vec![];
    for n in names {
        let p = Path::new(n);
        sources(&if p.exists() { p.to_path_buf() } else { with_ending(n) }, &mut files);
    }
    let (mut bad, mut ran) = (false, 0);
    for f in &files {
        let text = match std::fs::read_to_string(f) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("error: cannot open {}: {e}", f.display());
                bad = true;
                continue;
            }
        };
        if cmd == "format" {
            let new = xoco::format::format(&text);
            if new != text {
                match std::fs::write(f, new) {
                    Ok(()) => println!("Tidied {}", f.display()),
                    Err(e) => eprintln!("error: cannot write {}: {e}", f.display()),
                }
                ran += 1;
            }
            continue;
        }
        if !has_tests(&text) {
            continue;
        }
        ran += 1;
        println!("{}", f.display());
        let made = front(f, Make { tests: true, ..Make::default() }).ok_or(String::new()).and_then(|code| build(f, &code, true));
        match made {
            Ok(exe) => bad |= !Command::new(exe).status().is_ok_and(|s| s.success()),
            Err(e) => {
                if !e.is_empty() {
                    eprintln!("error: {e}");
                }
                bad = true;
            }
        }
        println!();
    }
    if ran == 0 && !bad {
        println!("{}", if cmd == "test" { "There are no tests here. A test looks like: test \"adding works\" { assert(1 + 1 == 2) }" } else { "Everything was tidy already." });
    }
    if bad { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn has_tests(text: &str) -> bool {
    text.lines().any(|l| l.trim_start().starts_with("test \""))
}

fn main() -> ExitCode {
    // Deeply nested programs need a deep stack to compile.
    std::thread::Builder::new().stack_size(256 << 20).spawn(run).unwrap().join().unwrap_or(ExitCode::FAILURE)
}

fn run() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, rest) = match args.first().map(|s| s.as_str()) {
        Some(c @ ("run" | "build" | "check" | "emit" | "new" | "test" | "format" | "add" | "remove" | "libraries")) => (c.to_string(), &args[1..]),
        Some("version" | "--version" | "-V" | "-v") => {
            println!("xoco {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(f) if f.ends_with(".xoco") || with_ending(f).is_file() => ("run".to_string(), &args[..]),
        None | Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Some(o) => {
            eprintln!("error: `{o}` is not a command or a .xoco file\n\n{HELP}");
            return ExitCode::FAILURE;
        }
    };
    if cmd == "test" || cmd == "format" {
        let here = [".".to_string()];
        return many(&cmd, if rest.is_empty() { &here } else { rest });
    }
    if cmd == "libraries" {
        let all = xoco::shop::list(Path::new("."));
        all.iter().for_each(|(n, about)| println!("{n:<16}{about}"));
        if all.is_empty() {
            println!("This project has no libraries. Get one with: xoco add regex");
        }
        return ExitCode::SUCCESS;
    }
    let Some(file) = rest.first() else {
        eprintln!("error: `xoco {cmd}` needs a name after it\n\n{HELP}");
        return ExitCode::FAILURE;
    };
    if cmd == "new" {
        return new_program(file);
    }
    if cmd == "add" || cmd == "remove" {
        let done = if cmd == "add" { xoco::shop::add(Path::new("."), file, &rest[1..], &|s| eprintln!("{s}")) } else { xoco::shop::remove(Path::new("."), file) };
        return match done {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let found = if Path::new(file).is_file() { PathBuf::from(file) } else { with_ending(file) };
    let entry = found.as_path();
    // A file of tests needs no `main`.
    let tests = cmd == "check" && std::fs::read_to_string(entry).is_ok_and(|t| has_tests(&t));
    let Some(code) = front(entry, Make { tests, ..Make::default() }) else { return ExitCode::FAILURE };
    match cmd.as_str() {
        "check" => {
            println!("No mistakes found.");
            return ExitCode::SUCCESS;
        }
        "emit" => {
            println!("{code}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let exe = match build(entry, &code, false) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if cmd == "build" {
        let out = match rest.iter().position(|a| a == "-o").and_then(|i| rest.get(i + 1)) {
            // Windows only starts what is called `.exe`.
            Some(o) if cfg!(windows) && !o.to_lowercase().ends_with(".exe") => PathBuf::from(format!("{o}.exe")),
            Some(o) => PathBuf::from(o),
            None => entry.with_extension(std::env::consts::EXE_EXTENSION),
        };
        if let Err(e) = std::fs::copy(&exe, &out) {
            eprintln!("error: cannot write {}: {e}", out.display());
            return ExitCode::FAILURE;
        }
        println!("Built {}", out.display());
        return ExitCode::SUCCESS;
    }
    match Command::new(&exe).args(&rest[1..]).status() {
        Ok(s) => {
            // Windows reports a full stack as 0xC00000FD, Unix as signal 6 without a code.
            if s.code() == Some(0xC00000FDu32 as i32) || s.code().is_none() {
                eprintln!("The program stopped: a function probably kept calling itself without end.");
            }
            ExitCode::from(s.code().unwrap_or(1) as u8)
        }
        Err(e) => {
            eprintln!("error: cannot start {}: {e}", exe.display());
            ExitCode::FAILURE
        }
    }
}
