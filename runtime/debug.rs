// Only in programs that are started by a debugger: where the program is, what
// its variables hold, and when it should stop.
type Look = dyn Fn(&mut Vars);
#[derive(Clone, Copy)]
struct Place {
    loc: usize,
    id: u32,
    /// Shows the variables; it lives in the function that is running.
    vars: Option<*const Look>,
}
struct Frame {
    name: &'static str,
    at: Place,
}
thread_local! {
    static FRAMES: std::cell::RefCell<Vec<Frame>> = const { std::cell::RefCell::new(vec![]) };
    static CHANGE: std::cell::RefCell<Option<(String, String)>> = const { std::cell::RefCell::new(None) };
}
static BREAKS: std::sync::RwLock<Vec<usize>> = std::sync::RwLock::new(vec![]);
static LINK: OnceLock<Mutex<std::net::TcpStream>> = OnceLock::new();
static ORDERS: OnceLock<Mutex<std::sync::mpsc::Receiver<String>>> = OnceLock::new();
static HELD: Mutex<()> = Mutex::new(());
static STOPPED: AtomicU64 = AtomicU64::new(0);
static LOOK: AtomicU64 = AtomicU64::new(0);
static ON_ERROR: AtomicU64 = AtomicU64::new(0);
#[derive(Clone, Copy)]
enum Step {
    No,
    Any,
    Into(u64),
    /// This thread, at most this deep.
    Over(u64, usize),
    To(usize),
}
static STEP: Mutex<Step> = Mutex::new(Step::No);
/// Where a step began: thread, depth and place.
static FROM: Mutex<(u64, usize, usize, u32)> = Mutex::new((0, 0, 0, 0));

fn step(s: Step) {
    *STEP.lock().unwrap() = s;
    LOOK.store(!matches!(s, Step::No) as u64, At::Relaxed);
}
fn quote(s: &str, o: &mut String) {
    use std::fmt::Write;
    o.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => { o.push('\\'); o.push(c) }
            c if (c as u32) < 32 => { let _ = write!(o, "\\u{:04x}", c as u32); }
            c => o.push(c),
        }
    }
    o.push('"');
}

pub struct Vars {
    out: String,
    /// The function that is running itself, not one that waits for it.
    now: bool,
    left: usize,
}
fn node(o: &mut Vars, name: &str, ty: &str, can: bool, v: &dyn XShow, deep: usize) {
    if o.left == 0 { return; }
    o.left -= 1;
    if !o.out.ends_with(['[', '\u{0}']) { o.out.push(','); }
    o.out.push_str("{\"n\":");
    quote(name, &mut o.out);
    o.out.push_str(",\"t\":");
    quote(ty, &mut o.out);
    o.out.push_str(",\"v\":");
    let mut s = String::new();
    let good = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| v.show_in(&mut s))).is_ok();
    if !good { s = "<its toString stopped>".into(); }
    if s.len() > 2000 {
        let mut n = 2000;
        while !s.is_char_boundary(n) { n -= 1 }
        s.truncate(n);
        s.push('…');
    }
    quote(&s, &mut o.out);
    if can { o.out.push_str(",\"w\":1"); }
    o.out.push_str(",\"k\":[");
    if deep > 0 {
        let mut n = 0;
        v.kids(&mut |name, v| {
            n += 1;
            if n <= 100 { node(o, name, "", false, v, deep - 1) }
        });
        if n > 100 { o.out.push_str(&format!(",{{\"n\":\"…\",\"t\":\"\",\"v\":\"{} more\",\"k\":[]}}", n - 100)); }
    }
    o.out.push_str("]}");
}
impl Vars {
    /// `free`: the statement that runs does not touch it, so callers can show it too.
    pub fn add<T: XShow>(&mut self, name: &str, ty: &str, can: bool, free: bool, v: &T) {
        if self.now || free { node(self, name, ty, can && self.now, v, 5) } else { self.text(name, ty, "(being changed)") }
    }
    pub fn text(&mut self, name: &str, ty: &str, v: &str) {
        node(self, name, ty, false, &Plain(v), 0)
    }
}
struct Plain<'a>(&'a str);
impl XShow for Plain<'_> { fn show(&self, o: &mut String) { o.push_str(self.0) } }

pub struct Leave(bool);
impl Drop for Leave { fn drop(&mut self) { if self.0 { FRAMES.with(|f| drop(f.borrow_mut().pop())) } } }
pub fn enter(name: &'static str) -> Leave {
    if DUMPING.with(|d| d.get()) { return Leave(false); }
    FRAMES.with(|f| f.borrow_mut().push(Frame { name, at: Place { loc: 0, id: 0, vars: None } }));
    Leave(true)
}
pub struct Back(Option<Place>);
impl Drop for Back { fn drop(&mut self) { if let Some(p) = self.0 { FRAMES.with(|f| if let Some(t) = f.borrow_mut().last_mut() { t.at = p }) } } }
/// The end of a block goes back to what was shown before it.
pub fn block() -> Back {
    if DUMPING.with(|d| d.get()) { return Back(None); }
    Back(FRAMES.with(|f| f.borrow().last().map(|t| t.at)))
}

/// Before every statement. True: a variable gets a new value, see `change`.
#[inline(never)]
pub fn at(loc: usize, id: u32, vars: &(dyn Fn(&mut Vars) + '_)) -> bool {
    if DUMPING.with(|d| d.get()) || LINK.get().is_none() { return false; }
    // Only ever used while that function is running, see `block` and `enter`.
    let look: *const Look = unsafe { std::mem::transmute(vars) };
    let (old, deep) = FRAMES.with(|f| {
        let mut f = f.borrow_mut();
        let deep = f.len();
        (f.last_mut().map(|t| std::mem::replace(&mut t.at, Place { loc, id, vars: Some(look) })), deep)
    });
    let Some(old) = old else { return false };
    if STOPPED.load(At::Relaxed) > 0 { drop(HELD.lock()); }
    let mut why = "";
    if CHANGE.with(|c| c.borrow().is_some()) {
        CHANGE.with(|c| c.borrow_mut().take());
        why = "changed";
    }
    if why.is_empty() && LOOK.load(At::Relaxed) > 0 {
        let me = ME.with(|m| *m);
        let from = *FROM.lock().unwrap();
        // Another part of the line where the step began, but not the next round of a loop.
        let still = from.0 == me && from.1 == deep && from.2 == loc && from.3 != id;
        why = match *STEP.lock().unwrap() {
            Step::Any => "pause",
            Step::Into(t) if t == me && !still => "step",
            Step::Over(t, d) if t == me && deep <= d && !still => "step",
            Step::To(l) if l == loc => "step",
            _ => "",
        };
    }
    if why.is_empty() && !(old.loc == loc && old.id != id) && BREAKS.read().unwrap().contains(&loc) { why = "breakpoint"; }
    !why.is_empty() && stop(why, "")
}
/// Give a variable the value that was typed.
pub fn change(set: impl FnOnce(&str, &str) -> bool) {
    let c = CHANGE.with(|c| c.borrow().clone());
    if let Some((n, t)) = c { if !set(&n, &t) { say(&format!("{{\"note\":\"this is not a value that fits\"}}")); } }
}
pub trait XPut { fn put(&mut self, t: &str) -> bool; }
macro_rules! put { ($($t:ty),*) => { $(impl XPut for $t { fn put(&mut self, t: &str) -> bool { t.trim().parse().map(|v| *self = v).is_ok() } })* }; }
put!(i64, f64, bool);
impl XPut for char { fn put(&mut self, t: &str) -> bool { let mut c = t.trim().trim_matches('\'').chars(); match (c.next(), c.next()) { (Some(x), None) => { *self = x; true } _ => false } } }
impl XPut for XStr { fn put(&mut self, t: &str) -> bool { let t = t.trim(); *self = st(t.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(t)); true } }
impl<T: XPut + Default2> XPut for Option<T> { fn put(&mut self, t: &str) -> bool { if t.trim() == "null" { *self = None; return true; } let mut v = T::start(); let ok = v.put(t); if ok { *self = Some(v) } ok } }
pub trait Default2 { fn start() -> Self; }
impl Default2 for i64 { fn start() -> Self { 0 } }
impl Default2 for f64 { fn start() -> Self { 0.0 } }
impl Default2 for bool { fn start() -> Self { false } }
impl Default2 for char { fn start() -> Self { ' ' } }
impl Default2 for XStr { fn start() -> Self { lit("") } }

fn say(s: &str) {
    if let Some(l) = LINK.get() { let _ = l.lock().unwrap().write_all(format!("{s}\n").as_bytes()); }
}
fn frames() -> String {
    let all: Vec<(&'static str, Place)> = FRAMES.with(|f| f.borrow().iter().rev().map(|x| (x.name, x.at)).collect());
    DUMPING.with(|d| d.set(true));
    let mut out = String::from("[");
    for (i, (name, at)) in all.iter().take(200).enumerate() {
        if i > 0 { out.push(','); }
        out.push_str("{\"fn\":");
        quote(name, &mut out);
        out.push_str(&format!(",\"loc\":{},\"vars\":", at.loc));
        let mut v = Vars { out: "[".into(), now: i == 0, left: if i < 30 { 4000 } else { 0 } };
        if let Some(l) = at.vars { unsafe { (*l)(&mut v) } }
        out.push_str(&v.out);
        out.push_str("]}");
    }
    DUMPING.with(|d| d.set(false));
    out + "]"
}
fn stop(why: &str, msg: &str) -> bool {
    let _one = HELD.lock().unwrap_or_else(|e| e.into_inner());
    STOPPED.store(1, At::Relaxed);
    step(Step::No);
    flush();
    let mut s = format!("{{\"stop\":\"{why}\",\"thread\":{},\"msg\":", ME.with(|m| *m));
    quote(msg, &mut s);
    s.push_str(",\"frames\":");
    s.push_str(&frames());
    s.push('}');
    say(&s);
    let (me, deep, loc, id) = (ME.with(|m| *m), FRAMES.with(|f| f.borrow().len()), FRAMES.with(|f| f.borrow().last().map_or(0, |t| t.at.loc)), FRAMES.with(|f| f.borrow().last().map_or(0, |t| t.at.id)));
    let orders = ORDERS.get().unwrap().lock().unwrap_or_else(|e| e.into_inner());
    let mut again = false;
    loop {
        let Ok(o) = orders.recv() else { std::process::exit(1) };
        let (word, rest) = o.split_once(' ').unwrap_or((&o, ""));
        *FROM.lock().unwrap() = (me, deep, loc, id);
        match word {
            "go" => step(Step::No),
            "into" => step(Step::Into(me)),
            "over" => step(Step::Over(me, deep)),
            "out" => step(Step::Over(me, deep.saturating_sub(1))),
            "to" => step(rest.parse().map_or(Step::No, Step::To)),
            "set" => {
                let (n, t) = rest.split_once(' ').unwrap_or((rest, ""));
                CHANGE.with(|c| *c.borrow_mut() = Some((n.into(), t.replace("\\n", "\n"))));
                again = true;
            }
            _ => continue,
        }
        break;
    }
    STOPPED.store(0, At::Relaxed);
    if !again { say("{\"go\":1}"); }
    again
}
pub fn thrown<E: XShow>(e: &E, loc: usize) {
    if ON_ERROR.load(At::Relaxed) > 0 && !DUMPING.with(|d| d.get()) {
        FRAMES.with(|f| if let Some(t) = f.borrow_mut().last_mut() { t.at.loc = loc });
        stop("error", &text(e));
    }
}
fn crashed(msg: &str, loc: usize) {
    if LINK.get().is_none() || DUMPING.with(|d| d.get()) { return; }
    if loc > 0 { FRAMES.with(|f| if let Some(t) = f.borrow_mut().last_mut() { t.at.loc = loc }); }
    stop("crash", msg);
}
/// Find the debugger, tell it about this program and wait for its first orders.
pub fn connect(files: &[&str], lines: &[usize]) {
    let Ok(to) = std::env::var("XOCO_DEBUG") else { return };
    let (addr, key) = to.rsplit_once('/').unwrap_or((&to, ""));
    let Ok(mut s) = std::net::TcpStream::connect(addr) else { eprintln!("the debugger does not answer"); return };
    let _ = s.set_nodelay(true);
    let mut hello = String::from("{\"key\":");
    quote(key, &mut hello);
    hello.push_str(",\"files\":[");
    for (i, f) in files.iter().enumerate() { if i > 0 { hello.push(',') } quote(f, &mut hello); }
    hello.push_str(&format!("],\"lines\":{lines:?}}}\n"));
    let _ = s.write_all(hello.as_bytes());
    let input = s.try_clone().unwrap();
    let _ = LINK.set(Mutex::new(s));
    let (tx, rx) = std::sync::mpsc::channel();
    let (ready, first) = std::sync::mpsc::channel::<()>();
    let _ = ORDERS.set(Mutex::new(rx));
    let _ = ON_FAIL.set(crashed);
    std::thread::spawn(move || {
        use std::io::BufRead;
        let mut ready = Some(ready);
        for l in std::io::BufReader::new(input).lines() {
            let Ok(l) = l else { break };
            match l.split_once(' ').unwrap_or((&l, "")) {
                ("breaks", v) => *BREAKS.write().unwrap() = v.split(' ').filter_map(|x| x.parse().ok()).collect(),
                ("errors", v) => ON_ERROR.store((v == "1") as u64, At::Relaxed),
                ("pause", _) => step(Step::Any),
                ("start", _) => drop(ready.take()),
                _ => { let _ = tx.send(l); }
            }
        }
        std::process::exit(1);
    });
    let _ = first.recv();
}
