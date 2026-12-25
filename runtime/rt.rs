// The Xoco runtime library, compiled into every program.
use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::{BufWriter, IsTerminal, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering as At};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock};

// ---- starting, stopping, failing ----
static FILES: OnceLock<&'static [&'static str]> = OnceLock::new();
static START: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);
static TTY: LazyLock<bool> = LazyLock::new(|| std::io::stdout().is_terminal());
static OUT: LazyLock<Mutex<BufWriter<std::io::Stdout>>> = LazyLock::new(|| Mutex::new(BufWriter::with_capacity(1 << 16, std::io::stdout())));
/// A debugger that wants to know about a failure first.
static ON_FAIL: OnceLock<fn(&str, usize)> = OnceLock::new();
/// The tests that run: whether failures end the program, or only the test.
static TESTING: AtomicU64 = AtomicU64::new(0);
/// Libraries in other languages say here that a failure was theirs.
pub static ON_GUEST: OnceLock<fn(&std::panic::PanicHookInfo) -> bool> = OnceLock::new();
struct Failed(String, usize);
thread_local! {
    /// A debugger is looking at values.
    static DUMPING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static IN_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
static TASKS: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

fn flush() {
    if let Ok(mut o) = OUT.lock() {
        let _ = o.flush();
    }
}
fn quit(code: i32) -> ! {
    flush();
    std::process::exit(code)
}
pub fn start(files: &'static [&'static str], main: fn()) {
    let _ = FILES.set(files);
    let _ = *START;
    std::panic::set_hook(Box::new(|i| {
        if i.payload().is::<Failed>() { return; }
        if ON_GUEST.get().is_some_and(|f| f(i)) { return; }
        flush();
        eprintln!("internal Xoco error (this is a bug in Xoco, not in your program): {i}");
        std::process::exit(101);
    }));
    let t = std::thread::Builder::new().stack_size(512 << 20).spawn(main).expect("could not start");
    let _ = t.join();
    // Like Java, wait for running tasks before ending the program.
    let mut n = TASKS.0.lock().unwrap();
    while *n > 0 {
        n = TASKS.1.wait(n).unwrap();
    }
    drop(n);
    if let Some(f) = AT_END.get() { f() }
    flush();
}
/// What a window still has to do when the program is ready.
static AT_END: OnceLock<fn()> = OnceLock::new();
#[cold]
#[inline(never)]
pub fn fail(msg: &str, loc: usize) -> ! {
    if DUMPING.with(|d| d.get()) { std::panic::panic_any(Failed(msg.into(), loc)) }
    if let Some(f) = ON_FAIL.get() { f(msg, loc) }
    if IN_TEST.with(|d| d.get()) { std::panic::panic_any(Failed(msg.into(), loc)) }
    flush();
    eprintln!("\nThe program stopped: {msg}");
    if loc > 0 {
        eprintln!("  at {}:{}", FILES.get().map_or("?", |f| f[loc >> 20]), loc & 0xfffff);
    }
    std::process::exit(1)
}
pub fn main_failed<E: XShow>(e: &E) -> ! {
    fail(&format!("nothing handled this error: {}", text(e)), 0)
}

fn spot_of(loc: usize) -> String {
    format!("{}:{}", FILES.get().map_or("?", |f| f[loc >> 20]), loc & 0xfffff)
}
/// Run the `test` blocks, each one by itself.
pub fn run_tests(tests: &'static [(&'static str, usize, fn())]) {
    let only = std::env::var("XOCO_TEST").ok();
    let report = std::env::var_os("XOCO_REPORT").is_some();
    let color = *TTY && std::env::var_os("NO_COLOR").is_none();
    let paint = |c: &str, s: &str| if color { format!("\x1b[{c}m{s}\x1b[0m") } else { s.to_string() };
    let tell = |o: String| { flush(); println!("{o}"); };
    TESTING.store(1, At::Relaxed);
    let (mut good, mut bad) = (0, 0);
    for (name, loc, f) in tests.iter().filter(|t| only.as_ref().is_none_or(|o| o == t.0)) {
        if report { tell(format!("\u{1}start\t{}\t{name}", spot_of(*loc))); }
        let from = std::time::Instant::now();
        let run = move || { IN_TEST.with(|t| t.set(true)); std::panic::catch_unwind(f).err() };
        let r = std::thread::Builder::new().stack_size(256 << 20).spawn(run).expect("could not start").join().unwrap();
        let ms = from.elapsed().as_secs_f64() * 1000.0;
        let ms = if ms < 10.0 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") };
        match r {
            None => {
                good += 1;
                tell(if report { format!("\u{1}pass\t{ms}") } else { format!("{} {name} {}", paint("32", "ok  "), paint("90", &format!("({ms})"))) });
            }
            Some(e) => {
                bad += 1;
                let (msg, at) = e.downcast_ref::<Failed>().map_or(("it stopped".to_string(), 0), |f| (f.0.clone(), f.1));
                let at = spot_of(if at > 0 { at } else { *loc });
                tell(if report { format!("\u{1}fail\t{ms}\t{at}\t{}", msg.replace('\n', " ")) } else { format!("{} {name}\n       {msg}\n       at {at}", paint("31", "FAIL")) });
            }
        }
    }
    let s = if good + bad == 1 { "" } else { "s" };
    let last = format!("{} test{s}: {good} passed, {bad} failed", good + bad);
    tell(if report { format!("\u{1}end\t{good}\t{bad}") } else { format!("\n{}", paint(if bad > 0 { "31" } else { "32" }, &last)) });
    if bad > 0 { quit(1) }
}

// ---- traits every value has ----
pub trait XShow {
    fn show(&self, o: &mut String);
    /// Shown inside a collection or an object, where text gets quotes.
    fn show_in(&self, o: &mut String) {
        self.show(o)
    }
    /// What is inside, for a debugger.
    fn kids(&self, _: &mut dyn FnMut(&str, &dyn XShow)) {}
}
impl<T: XShow + ?Sized> XShow for &T {
    fn show(&self, o: &mut String) { (**self).show(o) }
    fn show_in(&self, o: &mut String) { (**self).show_in(o) }
    fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { (**self).kids(f) }
}
impl<T: XShow + ?Sized> XShow for &mut T {
    fn show(&self, o: &mut String) { (**self).show(o) }
    fn show_in(&self, o: &mut String) { (**self).show_in(o) }
    fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { (**self).kids(f) }
}
pub trait XT: Clone + PartialEq + XShow + Send + Sync + 'static {}
impl<T: Clone + PartialEq + XShow + Send + Sync + 'static> XT for T {}
pub trait XOrd {
    /// Does a `compareTo` that somebody wrote decide?
    const OWN: bool = true;
    fn xcmp(&self, o: &Self) -> Ordering;
}

/// `SortedSet()` that nobody put anything into.
impl XOrd for () {
    fn xcmp(&self, _: &Self) -> Ordering { Ordering::Equal }
}

fn text<T: XShow + ?Sized>(v: &T) -> String {
    let mut s = String::new();
    v.show(&mut s);
    s
}
macro_rules! show_display {
    ($($t:ty),*) => { $(impl XShow for $t { fn show(&self, o: &mut String) { use std::fmt::Write; let _ = write!(o, "{}", self); } })* };
}
show_display!(i64, bool);
impl XShow for f64 {
    fn show(&self, o: &mut String) {
        use std::fmt::Write;
        let _ = write!(o, "{self:?}");
    }
}
impl XShow for char {
    fn show(&self, o: &mut String) {
        o.push(*self)
    }
    fn show_in(&self, o: &mut String) {
        o.push('\'');
        o.push(*self);
        o.push('\'');
    }
}
impl XShow for () {
    fn show(&self, o: &mut String) {
        o.push_str("Unit")
    }
}
/// A field that may hold another object of its own class. `null` needs no memory.
#[derive(Clone)]
pub struct Nul<T>(Option<Box<Option<T>>>);
impl<T: 'static> Nul<T> {
    const NONE: &'static Option<T> = &None;
    #[inline(always)]
    pub fn new(v: Option<T>) -> Self { Nul(if v.is_some() { Some(Box::new(v)) } else { None }) }
    #[inline(always)]
    pub fn out(self) -> Option<T> { self.0.and_then(|b| *b) }
}
impl<T: 'static> std::ops::Deref for Nul<T> {
    type Target = Option<T>;
    #[inline(always)]
    fn deref(&self) -> &Option<T> { match &self.0 { Some(b) => b, None => Self::NONE } }
}
impl<T: 'static> std::ops::DerefMut for Nul<T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Option<T> { self.0.get_or_insert_with(|| Box::new(None)) }
}
impl<T: PartialEq + 'static> PartialEq for Nul<T> { fn eq(&self, o: &Self) -> bool { **self == **o } }
impl<T: Eq + 'static> Eq for Nul<T> {}
impl<T: Hash + 'static> Hash for Nul<T> { fn hash<H: Hasher>(&self, h: &mut H) { (**self).hash(h) } }
impl<T: 'static> XShow for Nul<T> where Option<T>: XShow {
    fn show(&self, o: &mut String) { (**self).show(o) }
    fn show_in(&self, o: &mut String) { (**self).show_in(o) }
    fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { (**self).kids(f) }
}
impl<T: XShow + ?Sized> XShow for Box<T> {
    fn show(&self, o: &mut String) {
        (**self).show(o)
    }
    fn show_in(&self, o: &mut String) {
        (**self).show_in(o)
    }
    fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { (**self).kids(f) }
}
impl<T: XShow> XShow for Option<T> {
    fn show(&self, o: &mut String) {
        match self {
            Some(v) => v.show(o),
            None => o.push_str("null"),
        }
    }
    fn show_in(&self, o: &mut String) {
        match self {
            Some(v) => v.show_in(o),
            None => o.push_str("null"),
        }
    }
    fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { if let Some(v) = self { v.kids(f) } }
}
fn show_all<'a, T: XShow + 'a>(it: impl Iterator<Item = &'a T>, open: char, close: char, o: &mut String) {
    o.push(open);
    let few = DUMPING.with(|d| d.get());
    for (i, v) in it.enumerate() {
        if few && i == 100 {
            o.push_str(", …");
            break;
        }
        if i > 0 {
            o.push_str(", ");
        }
        v.show_in(o);
    }
    o.push(close);
}
impl<T: XShow> XShow for Vec<T> {
    fn show(&self, o: &mut String) {
        show_all(self.iter(), '[', ']', o)
    }
    fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { for (i, v) in self.iter().enumerate() { f(&format!("[{i}]"), v) } }
}
macro_rules! tuples {
    ($($n:ident $i:tt),+) => {
        impl<$($n: XShow),+> XShow for ($($n,)+) {
            fn show(&self, o: &mut String) {
                o.push('(');
                $( if $i > 0 { o.push_str(", "); } self.$i.show_in(o); )+
                o.push(')');
            }
            fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { $( f(concat!(".", $i), &self.$i); )+ }
        }
        impl<$($n: XOrd),+> XOrd for ($($n,)+) {
            const OWN: bool = $($n::OWN)||+;
            fn xcmp(&self, o: &Self) -> Ordering {
                Ordering::Equal$(.then_with(|| self.$i.xcmp(&o.$i)))+
            }
        }
    };
}
tuples!(A 0);
tuples!(A 0, B 1);
tuples!(A 0, B 1, C 2);
tuples!(A 0, B 1, C 2, D 3);
tuples!(A 0, B 1, C 2, D 3, E 4);
tuples!(A 0, B 1, C 2, D 3, E 4, F 5);
macro_rules! ord {
    ($($t:ty),*) => { $(impl XOrd for $t { const OWN: bool = false; fn xcmp(&self, o: &Self) -> Ordering { self.cmp(o) } })* };
}
ord!(i64, bool, char, XStr);
impl XOrd for f64 {
    const OWN: bool = false;
    fn xcmp(&self, o: &Self) -> Ordering {
        self.partial_cmp(o).unwrap_or_else(|| self.total_cmp(o))
    }
}

// ---- functions as values ----
pub struct XFn<F: ?Sized>(pub Arc<F>);
impl<F: ?Sized> Clone for XFn<F> {
    fn clone(&self) -> Self {
        XFn(self.0.clone())
    }
}
impl<F: ?Sized> std::ops::Deref for XFn<F> {
    type Target = F;
    fn deref(&self) -> &F {
        &self.0
    }
}
impl<F: ?Sized> PartialEq for XFn<F> {
    fn eq(&self, o: &Self) -> bool {
        Arc::as_ptr(&self.0) as *const () == Arc::as_ptr(&o.0) as *const ()
    }
}
impl<F: ?Sized> XShow for XFn<F> {
    fn show(&self, o: &mut String) {
        o.push_str("<function>")
    }
}

// ---- numbers ----
macro_rules! checked {
    ($($n:ident $f:ident $w:literal),*) => { $(#[inline(always)] pub fn $n(a: i64, b: i64, loc: usize) -> i64 {
        match a.$f(b) { Some(v) => v, None => fail(&format!(concat!("{} ", $w, " {} is too big for an Int"), a, b), loc) }
    })* };
}
checked!(add checked_add "+", sub checked_sub "-", mul checked_mul "*");
#[inline(always)]
pub fn div(a: i64, b: i64, loc: usize) -> i64 {
    match a.checked_div(b) {
        Some(v) => v,
        None => fail(if b == 0 { "cannot divide by zero" } else { "the result is too big for an Int" }, loc),
    }
}
#[inline(always)]
pub fn rem(a: i64, b: i64, loc: usize) -> i64 {
    match a.checked_rem(b) {
        Some(v) => v,
        None => fail(if b == 0 { "cannot divide by zero" } else { "the result is too big for an Int" }, loc),
    }
}
pub fn neg(a: i64, loc: usize) -> i64 {
    a.checked_neg().unwrap_or_else(|| fail("the result is too big for an Int", loc))
}
pub fn shl(a: i64, b: i64, loc: usize) -> i64 {
    if !(0..64).contains(&b) { fail("a shift must be between 0 and 63", loc) }
    a << b
}
pub fn shr(a: i64, b: i64, loc: usize) -> i64 {
    if !(0..64).contains(&b) { fail("a shift must be between 0 and 63", loc) }
    a >> b
}
pub fn ushr(a: i64, b: i64, loc: usize) -> i64 {
    if !(0..64).contains(&b) { fail("a shift must be between 0 and 63", loc) }
    ((a as u64) >> b) as i64
}
pub fn int_toFloat(a: i64) -> f64 { a as f64 }
pub fn int_toChar(a: i64) -> char { u32::try_from(a).ok().and_then(char::from_u32).unwrap_or('\u{fffd}') }
pub fn int_abs(a: i64, loc: usize) -> i64 { a.checked_abs().unwrap_or_else(|| fail("the result is too big for an Int", loc)) }
pub fn int_sign(a: i64) -> i64 { a.signum() }
pub fn int_isEven(a: i64) -> bool { a & 1 == 0 }
pub fn int_isOdd(a: i64) -> bool { a & 1 == 1 }
pub fn int_pow(a: i64, b: i64, loc: usize) -> i64 {
    if b < 0 { fail("an Int power cannot be negative; use Float", loc) }
    u32::try_from(b).ok().and_then(|b| a.checked_pow(b)).unwrap_or_else(|| fail("the result is too big for an Int", loc))
}
pub fn float_toInt(a: f64) -> i64 { a as i64 }
pub fn float_abs(a: f64) -> f64 { a.abs() }
pub fn float_pow(a: f64, b: f64) -> f64 { a.powf(b) }
pub fn float_sqrt(a: f64) -> f64 { a.sqrt() }
pub fn float_sign(a: f64) -> f64 { if a == 0.0 || a.is_nan() { a } else { a.signum() } }
pub fn float_roundToInt(a: f64) -> i64 { a.round() as i64 }
pub fn float_asin(a: f64) -> f64 { a.asin() }
pub fn float_acos(a: f64) -> f64 { a.acos() }
pub fn float_atan(a: f64) -> f64 { a.atan() }
pub fn float_log10(a: f64) -> f64 { a.log10() }
pub fn float_log2(a: f64) -> f64 { a.log2() }
pub fn float_floor(a: f64) -> f64 { a.floor() }
pub fn float_ceil(a: f64) -> f64 { a.ceil() }
pub fn float_round(a: f64) -> f64 { a.round() }
pub fn float_sin(a: f64) -> f64 { a.sin() }
pub fn float_cos(a: f64) -> f64 { a.cos() }
pub fn float_tan(a: f64) -> f64 { a.tan() }
pub fn float_atan2(a: f64, x: f64) -> f64 { a.atan2(x) }
pub fn float_ln(a: f64) -> f64 { a.ln() }
pub fn float_exp(a: f64) -> f64 { a.exp() }
pub fn float_isNaN(a: f64) -> bool { a.is_nan() }
pub fn float_format(a: f64, n: i64) -> XStr { owned(format!("{a:.*}", n.clamp(0, 300) as usize)) }

// ---- characters ----
pub fn char_isDigit(c: char) -> bool { c.is_ascii_digit() }
pub fn char_isLetter(c: char) -> bool { c.is_alphabetic() }
pub fn char_isWhitespace(c: char) -> bool { c.is_whitespace() }
pub fn char_isUppercase(c: char) -> bool { c.is_uppercase() }
pub fn char_uppercase(c: char) -> char { c.to_uppercase().next().unwrap() }
pub fn char_lowercase(c: char) -> char { c.to_lowercase().next().unwrap() }
pub fn char_code(c: char) -> i64 { c as i64 }
pub fn char_digit(c: char) -> Option<i64> { c.to_digit(10).map(|d| d as i64) }

pub fn char_isLowercase(c: char) -> bool { c.is_lowercase() }
pub fn char_isLetterOrDigit(c: char) -> bool { c.is_alphanumeric() }
pub fn char_x_shift(c: char, by: i64, loc: usize) -> char {
    let n = (c as i64).checked_add(by);
    n.and_then(|n| u32::try_from(n).ok()).and_then(char::from_u32).unwrap_or_else(|| fail("there is no such character", loc))
}
/// `'a'..'e'`, `'a'..<'e'` and `'e' downTo 'a'`
pub fn char_x_chars(a: char, b: char, how: i64) -> Vec<char> {
    match how { 1 => (a..=b).collect(), 0 => (a..b).collect(), _ => (b..=a).rev().collect() }
}
pub fn list_x_every(v: &Vec<char>, by: i64, loc: usize) -> Vec<char> {
    if by <= 0 { fail("a step must be 1 or more", loc) }
    v.iter().step_by(by as usize).copied().collect()
}
pub fn char_x_gap(a: char, b: char) -> i64 { a as i64 - b as i64 }

/// A type parameter of a parent class that a child class filled in, as in
/// `class Names : Repo<String>()`. The class tag of the object, which is checked
/// right before, says that both types are the same one.
#[inline]
pub fn same<A, B>(a: A) -> B {
    assert!(std::mem::size_of::<A>() == std::mem::size_of::<B>() && std::mem::align_of::<A>() == std::mem::align_of::<B>());
    let a = std::mem::ManuallyDrop::new(a);
    unsafe { std::mem::transmute_copy::<A, B>(&a) }
}

// ---- text ----
#[derive(Clone)]
enum Text {
    Static(&'static str),
    Heap(Arc<str>),
    /// Made piece by piece with `+=` or a `StringBuilder`, with room for more.
    Grown(Arc<String>),
}
/// Immutable, shared text. Remembers whether it is plain ASCII, which makes
/// `size` and `s[i]` instant.
#[derive(Clone)]
pub struct XStr {
    t: Text,
    ascii: bool,
}
pub const fn lit(s: &'static str) -> XStr {
    XStr { t: Text::Static(s), ascii: s.is_ascii() }
}
pub fn owned(s: String) -> XStr {
    let ascii = s.is_ascii();
    XStr { t: Text::Heap(s.into()), ascii }
}
fn st(s: &str) -> XStr { owned(s.to_string()) }
impl XStr {
    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.t {
            Text::Static(s) => s,
            Text::Heap(s) => s,
            Text::Grown(s) => s.as_str(),
        }
    }
}
impl PartialEq for XStr { fn eq(&self, o: &Self) -> bool { self.as_str() == o.as_str() } }
impl Eq for XStr {}
impl PartialOrd for XStr { fn partial_cmp(&self, o: &Self) -> Option<Ordering> { Some(self.cmp(o)) } }
impl Ord for XStr { fn cmp(&self, o: &Self) -> Ordering { self.as_str().cmp(o.as_str()) } }
impl Hash for XStr { fn hash<H: Hasher>(&self, h: &mut H) { self.as_str().hash(h) } }
impl XShow for XStr {
    fn show(&self, o: &mut String) { o.push_str(self.as_str()) }
    fn show_in(&self, o: &mut String) {
        o.push('"');
        o.push_str(self.as_str());
        o.push('"');
    }
}
pub fn str_add(a: &XStr, b: &XStr) -> XStr {
    let (x, y) = (a.as_str(), b.as_str());
    let mut s = String::with_capacity(x.len() + y.len());
    s.push_str(x);
    s.push_str(y);
    XStr { t: Text::Heap(s.into()), ascii: a.ascii && b.ascii }
}
/// `a += b`: only copies `a` if somebody else has it too, or its room is full.
pub fn str_push(a: &mut XStr, b: &XStr) {
    let ascii = a.ascii && b.ascii;
    if let Text::Grown(s) = &mut a.t {
        if let Some(s) = Arc::get_mut(s) {
            s.push_str(b.as_str());
            a.ascii = ascii;
            return;
        }
    }
    let (x, y) = (a.as_str(), b.as_str());
    if x.len() + y.len() < 48 { return *a = str_add(a, b); }
    let mut s = String::with_capacity((x.len() + y.len()) * 2);
    s.push_str(x);
    s.push_str(y);
    *a = XStr { t: Text::Grown(Arc::new(s)), ascii };
}
pub fn str_size(s: &XStr) -> i64 { if s.ascii { s.as_str().len() as i64 } else { s.as_str().chars().count() as i64 } }
pub fn str_isEmpty(s: &XStr) -> bool { s.as_str().is_empty() }
pub fn str_isNotEmpty(s: &XStr) -> bool { !s.as_str().is_empty() }
pub fn str_isBlank(s: &XStr) -> bool { s.as_str().trim().is_empty() }
pub fn str_contains(s: &XStr, p: &XStr) -> bool { s.as_str().contains(p.as_str()) }
pub fn str_startsWith(s: &XStr, p: &XStr) -> bool { s.as_str().starts_with(p.as_str()) }
pub fn str_endsWith(s: &XStr, p: &XStr) -> bool { s.as_str().ends_with(p.as_str()) }
pub fn str_indexOf(s: &XStr, p: &XStr) -> Option<i64> { s.as_str().find(p.as_str()).map(|i| s.as_str()[..i].chars().count() as i64) }
pub fn str_split(s: &XStr, p: &XStr) -> Vec<XStr> {
    if p.as_str().is_empty() { return s.as_str().chars().map(|c| st(c.encode_utf8(&mut [0; 4]))).collect(); }
    s.as_str().split(p.as_str()).map(st).collect()
}
pub fn str_lines(s: &XStr) -> Vec<XStr> { s.as_str().lines().map(st).collect() }
pub fn str_chars(s: &XStr) -> Vec<char> { s.as_str().chars().collect() }
pub fn str_isNotBlank(s: &XStr) -> bool { !str_isBlank(s) }
pub fn str_lastIndexOf(s: &XStr, p: &XStr) -> Option<i64> { s.as_str().rfind(p.as_str()).map(|i| s.as_str()[..i].chars().count() as i64) }
pub fn str_first(s: &XStr) -> Option<char> { s.as_str().chars().next() }
pub fn str_last(s: &XStr) -> Option<char> { s.as_str().chars().next_back() }
pub fn str_take(s: &XStr, n: i64) -> XStr { owned(s.as_str().chars().take(n.max(0) as usize).collect()) }
pub fn str_drop(s: &XStr, n: i64) -> XStr { owned(s.as_str().chars().skip(n.max(0) as usize).collect()) }
pub fn str_words(s: &XStr) -> Vec<XStr> { s.as_str().split_whitespace().map(st).collect() }
pub fn str_trimStart(s: &XStr) -> XStr { st(s.as_str().trim_start()) }
pub fn str_trimEnd(s: &XStr) -> XStr { st(s.as_str().trim_end()) }
pub fn str_removePrefix(s: &XStr, p: &XStr) -> XStr { st(s.as_str().strip_prefix(p.as_str()).unwrap_or(s.as_str())) }
pub fn str_removeSuffix(s: &XStr, p: &XStr) -> XStr { st(s.as_str().strip_suffix(p.as_str()).unwrap_or(s.as_str())) }
pub fn str_trim(s: &XStr) -> XStr { st(s.as_str().trim()) }
pub fn str_uppercase(s: &XStr) -> XStr { owned(s.as_str().to_uppercase()) }
pub fn str_lowercase(s: &XStr) -> XStr { owned(s.as_str().to_lowercase()) }
pub fn str_replace(s: &XStr, a: &XStr, b: &XStr) -> XStr { owned(s.as_str().replace(a.as_str(), b.as_str())) }
pub fn str_repeat(s: &XStr, n: i64) -> XStr { owned(s.as_str().repeat(n.max(0) as usize)) }
pub fn str_reversed(s: &XStr) -> XStr { owned(s.as_str().chars().rev().collect()) }
fn pad(s: &XStr, w: i64, with: &XStr) -> String { with.as_str().chars().cycle().take((w - str_size(s)).max(0) as usize).collect() }
pub fn str_padStart(s: &XStr, w: i64, with: &XStr) -> XStr { owned(pad(s, w, with) + s.as_str()) }
pub fn str_padEnd(s: &XStr, w: i64, with: &XStr) -> XStr { owned(s.as_str().to_string() + &pad(s, w, with)) }
pub fn str_toInt(s: &XStr, base: i64, loc: usize) -> Option<i64> {
    if base == 10 { return s.as_str().trim().parse().ok(); }
    i64::from_str_radix(s.as_str().trim(), radix(base, loc)).ok()
}
fn radix(base: i64, loc: usize) -> u32 {
    if !(2..=36).contains(&base) { fail("the base of a number must be from 2 to 36", loc) }
    base as u32
}
pub fn int_toString(n: i64, base: i64, loc: usize) -> XStr {
    if base == 10 { return owned(n.to_string()); }
    let base = radix(base, loc) as u64;
    let (mut rest, mut out) = (n.unsigned_abs(), vec![]);
    loop {
        out.push(char::from_digit((rest % base) as u32, base as u32).unwrap());
        rest /= base;
        if rest == 0 { break; }
    }
    if n < 0 { out.push('-'); }
    owned(out.iter().rev().collect())
}
/// Takes away the spaces that all lines start with, and an empty first and last line.
pub fn str_trimIndent(s: &XStr) -> XStr {
    let mut lines: Vec<&str> = s.as_str().lines().collect();
    let blank = |l: Option<&&str>| l.is_some_and(|l| l.trim().is_empty());
    if blank(lines.first()) { lines.remove(0); }
    if blank(lines.last()) { lines.pop(); }
    let start = |l: &str| l.chars().take_while(|c| c.is_whitespace()).count();
    let least = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| start(l)).min().unwrap_or(0);
    owned(lines.iter().map(|l| l.chars().skip(least).collect::<String>()).collect::<Vec<_>>().join("\n"))
}
pub fn str_toList(s: &XStr) -> Vec<char> { str_chars(s) }
pub fn str_toFloat(s: &XStr) -> Option<f64> { s.as_str().trim().parse().ok() }
pub fn str_x_charAt(s: &XStr, i: i64, loc: usize) -> char {
    let n = str_size(s);
    let at = if i < 0 { n + i } else { i };
    if at < 0 || at >= n { fail(&format!("there is no character {i}; this text has {n}"), loc) }
    if s.ascii { s.as_str().as_bytes()[at as usize] as char } else { s.as_str().chars().nth(at as usize).unwrap() }
}
pub fn str_x_slice(s: &XStr, r: XRange, loc: usize) -> XStr {
    if r.step == 1 && s.ascii {
        if r.len() == 0 { return lit(""); }
        let n = s.as_str().len() as i64;
        if r.start < 0 || r.end >= n { fail(&format!("the slice {} does not fit; this text has {n} characters", text(&r)), loc) }
        return st(&s.as_str()[r.start as usize..=r.end as usize]);
    }
    owned(list_x_slice(&str_chars(s), r, loc).into_iter().collect())
}

/// `[a..b]` where negative numbers count from the end.
fn cut(n: i64, a: i64, b: i64, all: bool, loc: usize) -> std::ops::Range<usize> {
    let from = if a < 0 { n.saturating_add(a) } else { a };
    let to = (if b < 0 { n.saturating_add(b) } else { b }).saturating_add(all as i64);
    if to <= from { return 0..0; }
    if from < 0 || to > n { fail(&format!("the slice {a}{}{b} does not fit; there are {n} items", if all { ".." } else { "..<" }), loc) }
    from as usize..to as usize
}
pub fn str_x_cut(s: &XStr, a: i64, b: i64, all: bool, loc: usize) -> XStr {
    let r = cut(str_size(s), a, b, all, loc);
    if s.ascii { st(&s.as_str()[r]) } else { owned(s.as_str().chars().skip(r.start).take(r.len()).collect()) }
}
pub fn list_x_cut<T: Clone>(v: &Vec<T>, a: i64, b: i64, all: bool, loc: usize) -> Vec<T> { v[cut(v.len() as i64, a, b, all, loc)].to_vec() }

// ---- ranges ----
#[derive(Clone, Copy, PartialEq)]
pub struct XRange {
    start: i64,
    end: i64,
    step: i64,
}
#[inline]
pub fn range(a: i64, b: i64, incl: bool) -> XRange {
    if incl { XRange { start: a, end: b, step: 1 } } else if b <= a { XRange { start: 1, end: 0, step: 1 } } else { XRange { start: a, end: b - 1, step: 1 } }
}
impl XRange {
    fn len(&self) -> i64 {
        let gap = if self.step > 0 { self.end as i128 - self.start as i128 } else { self.start as i128 - self.end as i128 };
        if gap < 0 { 0 } else { (gap / self.step.unsigned_abs() as i128 + 1).min(i64::MAX as i128) as i64 }
    }
}
pub struct RangeIter {
    at: i64,
    left: i64,
    step: i64,
}
impl Iterator for RangeIter {
    type Item = i64;
    #[inline]
    fn next(&mut self) -> Option<i64> {
        if self.left == 0 { return None; }
        let v = self.at;
        self.left -= 1;
        self.at = v.wrapping_add(self.step);
        Some(v)
    }
}
impl IntoIterator for XRange {
    type Item = i64;
    type IntoIter = RangeIter;
    #[inline]
    fn into_iter(self) -> RangeIter { RangeIter { at: self.start, left: self.len(), step: self.step } }
}
impl XShow for XRange {
    fn show(&self, o: &mut String) {
        let mid = if self.step < 0 { " downTo " } else { ".." };
        o.push_str(&format!("{}{mid}{}", self.start, self.end));
        if self.step.abs() != 1 { o.push_str(&format!(" step {}", self.step.abs())); }
    }
}
pub fn range_toList(r: XRange) -> Vec<i64> { r.into_iter().collect() }
pub fn range_size(r: XRange) -> i64 { r.len() }
pub fn range_isEmpty(r: XRange) -> bool { r.len() == 0 }
pub fn range_sum(r: XRange, loc: usize) -> i64 { r.into_iter().fold(0, |a, b| add(a, b, loc)) }
pub fn range_x_step(r: XRange, by: i64, loc: usize) -> XRange {
    if by <= 0 { fail("a step must be 1 or more; use `downTo` to count down", loc) }
    XRange { step: by * r.step.signum(), ..r }
}
pub fn int_x_downTo(a: i64, b: i64, _loc: usize) -> XRange { XRange { start: a, end: b, step: -1 } }
pub fn int_x_inRange(a: i64, r: XRange) -> bool {
    let (lo, hi) = if r.step > 0 { (r.start, r.end) } else { (r.end, r.start) };
    lo <= a && a <= hi && (a as i128 - r.start as i128) % r.step as i128 == 0
}

// ---- anything ----
pub fn any_x_take<T>(x: &mut Option<T>) -> Option<T> { x.take() }
pub fn any_toString<T: XShow>(v: &T) -> XStr { owned(text(v)) }
pub fn any_compareTo<T: XOrd>(a: &T, b: &T) -> i64 { a.xcmp(b) as i64 }
pub fn any_equals<T: PartialEq>(a: &T, b: &T) -> bool { a == b }
pub fn any_hashCode<T: Hash>(v: &T) -> i64 { let mut h = JavaHash(0); v.hash(&mut h); h.0 as i64 }
/// The numbers that Java gives for plain text and whole numbers, and the same ones every time.
struct JavaHash(i32);
impl Hasher for JavaHash {
    fn finish(&self) -> u64 { self.0 as u64 }
    fn write(&mut self, bytes: &[u8]) { for b in bytes { self.write_u32(*b as u32) } }
    /// Rust ends every text with 0xff, which is in no text.
    fn write_u8(&mut self, n: u8) { if n != 0xff { self.write_u32(n as u32) } }
    fn write_u32(&mut self, n: u32) { self.0 = self.0.wrapping_mul(31).wrapping_add(n as i32) }
    fn write_u64(&mut self, n: u64) { self.write_u32((n ^ n >> 32) as u32) }
    fn write_i64(&mut self, n: i64) { let sign = (n >> 63) as u64; self.write_u32((n as u64 ^ (n as u64 >> 32) ^ (sign & 0xffff_ffff)) as u32) }
    fn write_usize(&mut self, n: usize) { self.write_u64(n as u64) }
}
pub fn any_clone<T: Clone>(v: &T) -> T { v.clone() }
pub fn any_coerceIn<T: XOrd + Clone>(v: &T, a: T, b: T) -> T { if v.xcmp(&a).is_lt() { a } else if v.xcmp(&b).is_gt() { b } else { v.clone() } }
pub fn any_x_within<T: XOrd>(v: &T, a: T, b: T) -> bool { a.xcmp(v).is_le() && v.xcmp(&b).is_le() }
pub fn any_x_until<T: XOrd>(v: &T, a: T, b: T) -> bool { a.xcmp(v).is_le() && v.xcmp(&b).is_lt() }
#[inline]
pub fn some<T>(v: Option<T>, loc: usize) -> T {
    match v {
        Some(v) => v,
        None => fail("`!!` was used on something that is null", loc),
    }
}

pub fn given<T>(v: Option<T>, name: &str, loc: usize) -> T {
    match v {
        Some(v) => v,
        None => fail(&format!("`{name}` is used before it got a value"), loc),
    }
}

// ---- lists ----
fn no_item(i: i64, n: usize, loc: usize) -> ! {
    let hint = match n {
        0 => "the list is empty".to_string(),
        1 => "the list has 1 item, number 0".to_string(),
        n => format!("the list has {n} items, numbered 0 to {}", n - 1),
    };
    fail(&format!("there is no item {i}: {hint}"), loc)
}
#[inline(always)]
pub fn list_at<T>(v: &Vec<T>, i: i64, loc: usize) -> &T {
    match v.get(i as usize) { Some(x) => x, None => no_item(i, v.len(), loc) }
}
#[inline(always)]
pub fn list_at_mut<T>(v: &mut Vec<T>, i: i64, loc: usize) -> &mut T {
    let n = v.len();
    match v.get_mut(i as usize) { Some(x) => x, None => no_item(i, n, loc) }
}
/// The same for a list that a loop holds. `steps` are the indexes that led to it, each with the
/// size of the list it goes into: if one of those was wrong, that is what gets reported.
#[inline(always)]
pub fn part_at<'a, T>(v: &'a [T], i: i64, steps: &[(i64, usize)], loc: usize) -> &'a T {
    match v.get(i as usize) { Some(x) => x, None => no_part(i, v.len(), steps, loc) }
}
#[inline(always)]
pub fn part_at_mut<'a, T>(v: &'a mut [T], i: i64, steps: &[(i64, usize)], loc: usize) -> &'a mut T {
    let n = v.len();
    match v.get_mut(i as usize) { Some(x) => x, None => no_part(i, n, steps, loc) }
}
#[inline(always)]
pub fn part_of<T>(v: &[Vec<T>], i: i64) -> &[T] { v.get(i as usize).map_or(&[], |x| &x[..]) }
#[inline(always)]
pub fn part_of_mut<T>(v: &mut [Vec<T>], i: i64) -> &mut [T] { v.get_mut(i as usize).map_or(&mut [], |x| &mut x[..]) }
#[cold]
#[inline(never)]
fn no_part(i: i64, n: usize, steps: &[(i64, usize)], loc: usize) -> ! {
    for (at, size) in steps {
        if *at as usize >= *size { no_item(*at, *size, loc) }
    }
    no_item(i, n, loc)
}
pub fn list_end<T>(v: &Vec<T>, i: i64, loc: usize) -> &T {
    let n = v.len();
    if i as usize > n { no_item(-i, n, loc) }
    &v[n - i as usize]
}
pub fn list_end_mut<T>(v: &mut Vec<T>, i: i64, loc: usize) -> &mut T {
    let n = v.len();
    if i as usize > n { no_item(-i, n, loc) }
    &mut v[n - i as usize]
}
fn place(i: i64, n: usize, limit: usize, loc: usize) -> usize {
    if i < 0 || i as usize >= limit { no_item(i, n, loc) }
    i as usize
}
pub fn list_size<T>(v: &Vec<T>) -> i64 { v.len() as i64 }
pub fn list_isEmpty<T>(v: &Vec<T>) -> bool { v.is_empty() }
pub fn list_isNotEmpty<T>(v: &Vec<T>) -> bool { !v.is_empty() }
#[inline]
pub fn list_add<T>(v: &mut Vec<T>, x: T) { v.push(x) }
pub fn list_addAll<T: Clone>(v: &mut Vec<T>, x: &Vec<T>) { v.extend_from_slice(x) }
pub fn list_insert<T>(v: &mut Vec<T>, i: i64, x: T, loc: usize) { let i = place(i, v.len(), v.len() + 1, loc); v.insert(i, x) }
pub fn list_removeAt<T>(v: &mut Vec<T>, i: i64, loc: usize) -> T { let i = place(i, v.len(), v.len(), loc); v.remove(i) }
pub fn list_removeFirst<T>(v: &mut Vec<T>) -> Option<T> { if v.is_empty() { None } else { Some(v.remove(0)) } }
pub fn list_removeLast<T>(v: &mut Vec<T>) -> Option<T> { v.pop() }
pub fn list_remove<T: PartialEq>(v: &mut Vec<T>, x: &T) -> bool {
    match v.iter().position(|y| y == x) { Some(i) => { v.remove(i); true } None => false }
}
pub fn list_clear<T>(v: &mut Vec<T>) { v.clear() }
pub fn list_swap<T>(v: &mut Vec<T>, a: i64, b: i64, loc: usize) {
    let n = v.len();
    let (a, b) = (place(a, n, n, loc), place(b, n, n, loc));
    v.swap(a, b)
}
pub fn list_reverse<T>(v: &mut Vec<T>) { v.reverse() }
pub fn int_x_filled<T: Clone>(n: i64, x: &T) -> Vec<T> { vec![x.clone(); n.max(0) as usize] }
pub fn list_addFirst<T>(v: &mut Vec<T>, x: T) { v.insert(0, x) }
pub fn list_x_takeAll<T>(v: &mut Vec<T>) -> Vec<T> { std::mem::take(v) }
/// Rust's own sorting is fastest, but it may give up when somebody's `compareTo`
/// contradicts itself. This one always ends, with every item still there.
fn merge<T>(v: &mut Vec<T>, less: &dyn Fn(&T, &T) -> bool) {
    let mut all: Vec<Option<T>> = v.drain(..).map(Some).collect();
    let n = all.len();
    let mut at: Vec<usize> = (0..n).collect();
    let mut to = at.clone();
    let mut width = 1;
    while width < n {
        for lo in (0..n).step_by(2 * width) {
            let (mid, hi) = ((lo + width).min(n), (lo + 2 * width).min(n));
            let (mut a, mut b) = (lo, mid);
            for slot in &mut to[lo..hi] {
                let right = b < hi && (a == mid || less(all[at[b]].as_ref().unwrap(), all[at[a]].as_ref().unwrap()));
                let from = if right { &mut b } else { &mut a };
                *slot = at[*from];
                *from += 1;
            }
        }
        std::mem::swap(&mut at, &mut to);
        width *= 2;
    }
    v.extend(at.into_iter().map(|i| all[i].take().unwrap()));
}
fn order<T, K: XOrd>(v: &mut Vec<T>, key: impl Fn(&T) -> &K, down: bool) {
    let cmp = |a: &T, b: &T| if down { key(b).xcmp(key(a)) } else { key(a).xcmp(key(b)) };
    if K::OWN { merge(v, &|a, b| cmp(a, b).is_lt()) } else { v.sort_by(cmp) }
}
pub fn list_sort<T: XOrd>(v: &mut Vec<T>) { order(v, |x| x, false) }
pub fn list_sortDescending<T: XOrd>(v: &mut Vec<T>) { order(v, |x| x, true) }
pub fn list_sortWith<T>(v: &mut Vec<T>, f: &dyn Fn(&T, &T) -> i64) { merge(v, &|a, b| f(a, b) < 0) }
pub fn list_sortedWith<T: Clone>(v: &Vec<T>, f: &dyn Fn(&T, &T) -> i64) -> Vec<T> { let mut v = v.clone(); list_sortWith(&mut v, f); v }
pub fn list_shuffle<T>(v: &mut Vec<T>) { for i in (1..v.len()).rev() { v.swap(i, below(i + 1)) } }
pub fn list_shuffled<T: Clone>(v: &Vec<T>) -> Vec<T> { let mut v = v.clone(); list_shuffle(&mut v); v }
pub fn list_random<T: Clone>(v: &Vec<T>) -> Option<T> { if v.is_empty() { None } else { Some(v[below(v.len())].clone()) } }
pub fn list_x_keep<T>(v: &mut Vec<T>, these: Vec<bool>) -> bool { let n = v.len(); let mut k = these.into_iter(); v.retain(|_| k.next().unwrap_or(true)); v.len() < n }
pub fn list_x_sortByKeys<T, K: XOrd>(v: &mut Vec<T>, keys: Vec<K>, down: bool) {
    let mut all: Vec<(K, T)> = keys.into_iter().zip(v.drain(..)).collect();
    order(&mut all, |x| &x.0, down);
    v.extend(all.into_iter().map(|x| x.1));
}
pub fn list_sorted<T: XOrd + Clone>(v: &Vec<T>) -> Vec<T> { let mut v = v.clone(); list_sort(&mut v); v }
pub fn list_sortedDescending<T: XOrd + Clone>(v: &Vec<T>) -> Vec<T> { let mut v = v.clone(); list_sortDescending(&mut v); v }
pub fn list_max<T: XOrd + Clone>(v: &Vec<T>) -> Option<T> { v.iter().max_by(|a, b| a.xcmp(b)).cloned() }
pub fn list_min<T: XOrd + Clone>(v: &Vec<T>) -> Option<T> { v.iter().min_by(|a, b| a.xcmp(b)).cloned() }
pub fn list_contains<T: PartialEq>(v: &Vec<T>, x: &T) -> bool { v.contains(x) }
pub fn list_indexOf<T: PartialEq>(v: &Vec<T>, x: &T) -> Option<i64> { v.iter().position(|y| y == x).map(|i| i as i64) }
pub fn list_lastIndexOf<T: PartialEq>(v: &Vec<T>, x: &T) -> Option<i64> { v.iter().rposition(|y| y == x).map(|i| i as i64) }
pub fn list_lastIndex<T>(v: &Vec<T>) -> i64 { v.len() as i64 - 1 }
pub fn list_indices<T>(v: &Vec<T>) -> XRange { XRange { start: 0, end: v.len() as i64 - 1, step: 1 } }
pub fn list_get<T: Clone>(v: &Vec<T>, i: i64) -> Option<T> { v.get(usize::try_from(i).ok()?).cloned() }
pub fn list_first<T: Clone>(v: &Vec<T>) -> Option<T> { v.first().cloned() }
pub fn list_last<T: Clone>(v: &Vec<T>) -> Option<T> { v.last().cloned() }
pub fn list_take<T: Clone>(v: &Vec<T>, n: i64) -> Vec<T> { v.iter().take(n.max(0) as usize).cloned().collect() }
pub fn list_drop<T: Clone>(v: &Vec<T>, n: i64) -> Vec<T> { v.iter().skip(n.max(0) as usize).cloned().collect() }
pub fn list_takeLast<T: Clone>(v: &Vec<T>, n: i64) -> Vec<T> { v[v.len() - (n.max(0) as usize).min(v.len())..].to_vec() }
pub fn list_dropLast<T: Clone>(v: &Vec<T>, n: i64) -> Vec<T> { v[..v.len() - (n.max(0) as usize).min(v.len())].to_vec() }
pub fn list_reversed<T: Clone>(v: &Vec<T>) -> Vec<T> { v.iter().rev().cloned().collect() }
pub fn list_withIndex<T: Clone>(v: &Vec<T>) -> Vec<(i64, T)> { v.iter().cloned().enumerate().map(|(i, x)| (i as i64, x)).collect() }
pub fn list_zip<T: Clone, U: Clone>(v: &Vec<T>, o: &Vec<U>) -> Vec<(T, U)> { v.iter().cloned().zip(o.iter().cloned()).collect() }
pub fn list_chunked<T: Clone>(v: &Vec<T>, n: i64, loc: usize) -> Vec<Vec<T>> {
    if n < 1 { fail("a chunk needs at least 1 item", loc) }
    v.chunks(n as usize).map(|c| c.to_vec()).collect()
}
pub fn list_windowed<T: Clone>(v: &Vec<T>, n: i64, loc: usize) -> Vec<Vec<T>> {
    if n < 1 { fail("a window needs at least 1 item", loc) }
    v.windows(n as usize).map(|c| c.to_vec()).collect()
}
pub fn list_flatten<T: Clone>(v: &Vec<Vec<T>>) -> Vec<T> { v.concat() }
pub fn list_filterNotNull<T: Clone>(v: &Vec<Option<T>>) -> Vec<T> { v.iter().flatten().cloned().collect() }
pub fn list_toSet<T: Hash + Eq + Clone>(v: &Vec<T>) -> XSet<T> { let mut s = XSet::new(); v.iter().for_each(|x| drop(s.0.set(x.clone(), ()))); s }
pub fn list_distinct<T: Hash + Eq + Clone>(v: &Vec<T>) -> Vec<T> { set_toList(&list_toSet(v)) }
pub fn list_joinToString<T: XShow>(v: &Vec<T>, sep: &XStr) -> XStr {
    let mut o = String::new();
    for (i, x) in v.iter().enumerate() {
        if i > 0 { o.push_str(sep.as_str()); }
        x.show(&mut o);
    }
    owned(o)
}
pub fn list_x_concat<T: Clone>(a: &Vec<T>, b: &Vec<T>) -> Vec<T> { a.iter().chain(b).cloned().collect() }
pub fn list_x_with<T: Clone>(a: &Vec<T>, b: &T) -> Vec<T> { a.iter().chain([b]).cloned().collect() }
pub fn list_x_without<T: Clone + PartialEq>(a: &Vec<T>, b: &Vec<T>) -> Vec<T> { a.iter().filter(|x| !b.contains(x)).cloned().collect() }
pub fn list_x_butNot<T: Clone + PartialEq>(a: &Vec<T>, b: &T) -> Vec<T> { a.iter().filter(|x| *x != b).cloned().collect() }
pub fn list_x_slice<T: Clone>(v: &Vec<T>, r: XRange, loc: usize) -> Vec<T> {
    let n = v.len() as i64;
    let len = r.len();
    let last = r.start as i128 + (len as i128 - 1) * r.step as i128;
    if len > 0 && (r.start < 0 || r.start >= n || last < 0 || last >= n as i128) {
        fail(&format!("the slice {} does not fit; there are {n} items, numbered from 0", text(&r)), loc)
    }
    r.into_iter().map(|i| v[i as usize].clone()).collect()
}
pub trait XSum: Copy { const ZERO: Self; fn float(self) -> f64; fn plus(self, o: Self, loc: usize) -> Self; }
impl XSum for i64 { const ZERO: i64 = 0; fn float(self) -> f64 { self as f64 } fn plus(self, o: i64, loc: usize) -> i64 { add(self, o, loc) } }
impl XSum for f64 { const ZERO: f64 = 0.0; fn float(self) -> f64 { self } fn plus(self, o: f64, _: usize) -> f64 { self + o } }
pub fn list_sum<T: XSum>(v: &Vec<T>, loc: usize) -> T { v.iter().fold(T::ZERO, |a, b| a.plus(*b, loc)) }
pub fn list_average<T: XSum>(v: &Vec<T>) -> f64 { v.iter().map(|x| x.float()).sum::<f64>() / v.len() as f64 }
pub fn list_toMap<K: Hash + Eq + Clone, V: Clone>(v: &Vec<(K, V)>) -> XMap<K, V> {
    let mut m = XMap::new();
    v.iter().for_each(|(k, x)| drop(m.set(k.clone(), x.clone())));
    m
}

// ---- maps and sets: hashed, but kept in insertion order ----
#[derive(Clone)]
pub struct XMap<K, V> {
    index: HashMap<K, usize>,
    items: Vec<Option<(K, V)>>,
}
impl<K: Hash + Eq + Clone, V> XMap<K, V> {
    pub fn new() -> Self { XMap { index: HashMap::new(), items: vec![] } }
    pub fn set(&mut self, k: K, v: V) -> bool {
        if let Some(i) = self.index.get(&k) {
            self.items[*i] = Some((k, v));
            return false;
        }
        self.index.insert(k.clone(), self.items.len());
        self.items.push(Some((k, v)));
        true
    }
    pub fn take(&mut self, k: &K) -> Option<V> {
        let i = self.index.remove(k)?;
        let v = self.items[i].take();
        // Squeeze out the holes once they are the majority.
        if self.items.len() > 32 && self.items.len() > 2 * self.index.len() {
            self.items.retain(|x| x.is_some());
            for (i, x) in self.items.iter().enumerate() {
                *self.index.get_mut(&x.as_ref().unwrap().0).unwrap() = i;
            }
        }
        v.map(|x| x.1)
    }
    pub fn len(&self) -> usize { self.index.len() }
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> { self.items.iter().flatten().map(|(k, v)| (k, v)) }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> { self.items.iter_mut().flatten().map(|(k, v)| (&*k, v)) }
    pub fn into_iter(self) -> impl Iterator<Item = (K, V)> { self.items.into_iter().flatten() }
}
impl<K: Hash + Eq, V: PartialEq> PartialEq for XMap<K, V> {
    fn eq(&self, o: &Self) -> bool {
        self.index.len() == o.index.len()
            && self.items.iter().flatten().all(|(k, v)| o.index.get(k).is_some_and(|i| o.items[*i].as_ref().is_some_and(|x| x.1 == *v)))
    }
}
impl<K: XShow, V: XShow> XShow for XMap<K, V> {
    fn show(&self, o: &mut String) {
        if self.index.is_empty() { return o.push_str("[:]"); }
        o.push('[');
        for (i, (k, v)) in self.items.iter().flatten().enumerate() {
            if i > 0 { o.push_str(", "); }
            k.show_in(o);
            o.push_str(": ");
            v.show_in(o);
        }
        o.push(']');
    }
    fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { for (k, v) in self.items.iter().flatten() { let mut n = String::from("["); k.show_in(&mut n); n.push(']'); f(&n, v) } }
}
pub fn map_ref<'a, K: Hash + Eq, V>(m: &'a XMap<K, V>, k: &K) -> Option<&'a V> { m.index.get(k).and_then(|i| m.items[*i].as_ref()).map(|x| &x.1) }
pub fn map_ref_mut<'a, K: Hash + Eq, V>(m: &'a mut XMap<K, V>, k: &K) -> Option<&'a mut V> { let i = *m.index.get(k)?; m.items[i].as_mut().map(|x| &mut x.1) }
pub fn map_size<K: Hash + Eq, V>(m: &XMap<K, V>) -> i64 { m.index.len() as i64 }
pub fn map_isEmpty<K, V>(m: &XMap<K, V>) -> bool { m.index.is_empty() }
pub fn map_isNotEmpty<K, V>(m: &XMap<K, V>) -> bool { !m.index.is_empty() }
pub fn map_get<K: Hash + Eq, V: Clone>(m: &XMap<K, V>, k: &K) -> Option<V> { map_ref(m, k).cloned() }
pub fn map_containsKey<K: Hash + Eq, V>(m: &XMap<K, V>, k: &K) -> bool { m.index.contains_key(k) }
pub fn map_remove<K: Hash + Eq + Clone, V>(m: &mut XMap<K, V>, k: &K) -> Option<V> { m.take(k) }
pub fn map_clear<K: Hash + Eq + Clone, V>(m: &mut XMap<K, V>) { *m = XMap::new() }
pub fn map_x_set<K: Hash + Eq + Clone, V>(m: &mut XMap<K, V>, k: K, v: V) { m.set(k, v); }
pub fn map_addAll<K: Hash + Eq + Clone, V: Clone>(m: &mut XMap<K, V>, o: &XMap<K, V>) { o.iter().for_each(|(k, v)| drop(m.set(k.clone(), v.clone()))) }
pub fn map_x_merge<K: Hash + Eq + Clone, V: Clone>(a: &XMap<K, V>, b: &XMap<K, V>) -> XMap<K, V> { let mut m = a.clone(); map_addAll(&mut m, b); m }
pub fn map_keys<K: Hash + Eq + Clone, V>(m: &XMap<K, V>) -> Vec<K> { m.iter().map(|x| x.0.clone()).collect() }
pub fn map_values<K: Hash + Eq + Clone, V: Clone>(m: &XMap<K, V>) -> Vec<V> { m.iter().map(|x| x.1.clone()).collect() }
pub fn map_toList<K: Hash + Eq + Clone, V: Clone>(m: &XMap<K, V>) -> Vec<(K, V)> { m.iter().map(|(k, v)| (k.clone(), v.clone())).collect() }

#[derive(Clone)]
pub struct XSet<T>(XMap<T, ()>);
impl<T: Hash + Eq + Clone> XSet<T> {
    pub fn new() -> Self { XSet(XMap::new()) }
    pub fn iter(&self) -> impl Iterator<Item = &T> { self.0.iter().map(|x| x.0) }
    pub fn into_iter(self) -> impl Iterator<Item = T> { self.0.into_iter().map(|x| x.0) }
}
impl<T: Hash + Eq> PartialEq for XSet<T> { fn eq(&self, o: &Self) -> bool { self.0 == o.0 } }
impl<T: XShow> XShow for XSet<T> { fn show(&self, o: &mut String) { show_all(self.0.items.iter().flatten().map(|x| &x.0), '{', '}', o) } fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { for (i, v) in self.0.items.iter().flatten().enumerate() { f(&format!("{i}"), &v.0) } } }
pub fn set_size<T: Hash + Eq + Clone>(s: &XSet<T>) -> i64 { s.0.len() as i64 }
pub fn set_isEmpty<T: Hash + Eq + Clone>(s: &XSet<T>) -> bool { s.0.len() == 0 }
pub fn set_isNotEmpty<T: Hash + Eq + Clone>(s: &XSet<T>) -> bool { s.0.len() > 0 }
pub fn set_add<T: Hash + Eq + Clone>(s: &mut XSet<T>, x: T) -> bool { s.0.set(x, ()) }
pub fn set_addAll<T: Hash + Eq + Clone>(s: &mut XSet<T>, o: &XSet<T>) { o.iter().for_each(|x| drop(s.0.set(x.clone(), ()))) }
pub fn set_x_with<T: Hash + Eq + Clone>(s: &XSet<T>, x: &T) -> XSet<T> { let mut s = s.clone(); s.0.set(x.clone(), ()); s }
pub fn set_x_butNot<T: Hash + Eq + Clone>(s: &XSet<T>, x: &T) -> XSet<T> { let mut s = s.clone(); s.0.take(x); s }
pub fn set_remove<T: Hash + Eq + Clone>(s: &mut XSet<T>, x: &T) -> bool { s.0.take(x).is_some() }
pub fn set_contains<T: Hash + Eq>(s: &XSet<T>, x: &T) -> bool { s.0.index.contains_key(x) }
pub fn set_clear<T: Hash + Eq + Clone>(s: &mut XSet<T>) { *s = XSet::new() }
pub fn set_toList<T: Hash + Eq + Clone>(s: &XSet<T>) -> Vec<T> { s.iter().cloned().collect() }
fn gather<T: Hash + Eq + Clone>(it: impl Iterator<Item = T>) -> XSet<T> { let mut s = XSet::new(); it.for_each(|x| drop(s.0.set(x, ()))); s }
pub fn set_union<T: Hash + Eq + Clone>(a: &XSet<T>, b: &XSet<T>) -> XSet<T> { gather(a.iter().chain(b.iter()).cloned()) }
pub fn set_intersect<T: Hash + Eq + Clone>(a: &XSet<T>, b: &XSet<T>) -> XSet<T> { gather(a.iter().filter(|x| set_contains(b, x)).cloned()) }
pub fn set_minus<T: Hash + Eq + Clone>(a: &XSet<T>, b: &XSet<T>) -> XSet<T> { gather(a.iter().filter(|x| !set_contains(b, x)).cloned()) }

// ---- input, output, system ----
fn write_out(s: &str) {
    let mut o = OUT.lock().unwrap();
    let _ = o.write_all(s.as_bytes());
    if *TTY { let _ = o.flush(); }
}
pub fn fn_println<T: XShow>(v: &T) { let mut s = text(v); s.push('\n'); write_out(&s) }
pub fn fn_print<T: XShow>(v: &T) { write_out(&text(v)) }
pub fn fn_readLine() -> Option<XStr> {
    flush();
    let mut s = String::new();
    match std::io::stdin().read_line(&mut s) {
        Ok(n) if n > 0 => Some(st(s.trim_end_matches(['\n', '\r']))),
        _ => None,
    }
}
pub fn fn_ask(q: &XStr) -> XStr { write_out(q.as_str()); fn_readLine().unwrap_or(lit("")) }
pub fn fn_args() -> Vec<XStr> { std::env::args().skip(1).map(owned).collect() }
pub fn fn_clock() -> f64 { START.elapsed().as_secs_f64() }
type Held = std::collections::HashMap<String, (u64, usize)>;
static KEYS: (Mutex<Option<Held>>, Condvar) = (Mutex::new(None), Condvar::new());
/// `synchronized`: one thread at a time per key, and the same one may come in again.
pub fn fn_x_enter(key: &XStr) {
    let me = ME.with(|m| *m);
    let mut g = KEYS.0.lock().unwrap();
    loop {
        match g.get_or_insert_default().get_mut(key.as_str()) {
            Some((who, n)) if *who == me => return *n += 1,
            Some(_) => g = KEYS.1.wait(g).unwrap(),
            None => break,
        }
    }
    g.get_or_insert_default().insert(key.as_str().to_string(), (me, 1));
}
pub fn fn_x_env(name: &XStr) -> Option<XStr> { std::env::var(name.as_str()).ok().map(owned) }
pub fn fn_x_leave(key: &XStr) {
    let me = ME.with(|m| *m);
    let mut g = KEYS.0.lock().unwrap();
    let all = g.get_or_insert_default();
    if let Some((who, n)) = all.get_mut(key.as_str()) {
        if *who == me {
            *n -= 1;
            if *n == 0 {
                all.remove(key.as_str());
                KEYS.1.notify_all();
            }
        }
    }
}
pub fn fn_x_now() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    match SystemTime::now().duration_since(UNIX_EPOCH) { Ok(d) => d.as_millis() as i64, Err(e) => -(e.duration().as_millis() as i64) }
}
/// How many seconds the clocks here are ahead of UTC at this moment.
#[cfg(windows)]
pub fn fn_x_zone(at: i64) -> i64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(a: *const u64, b: *mut [u16; 8]) -> i32;
        fn SystemTimeToFileTime(a: *const [u16; 8], b: *mut u64) -> i32;
        fn SystemTimeToTzSpecificLocalTime(zone: *const u8, a: *const [u16; 8], b: *mut [u16; 8]) -> i32;
    }
    let ticks = (at + 11_644_473_600) as u64 * 10_000_000;
    let (mut utc, mut here, mut out) = ([0u16; 8], [0u16; 8], 0u64);
    // All of these only fill in what they are given, and say whether that worked.
    let ok = unsafe { FileTimeToSystemTime(&ticks, &mut utc) != 0 && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut here) != 0 && SystemTimeToFileTime(&here, &mut out) != 0 };
    if ok { (out as i64 - ticks as i64) / 10_000_000 } else { 0 }
}
#[cfg(not(windows))]
pub fn fn_x_zone(at: i64) -> i64 {
    // A `struct tm`: nine numbers, then the offset, then a name; with room to spare.
    #[repr(C)]
    struct Tm { parts: [i32; 9], offset: std::ffi::c_long, name: *const u8, more: [u64; 4] }
    unsafe extern "C" { fn localtime_r(at: *const i64, out: *mut Tm) -> *mut Tm; }
    let mut tm = Tm { parts: [0; 9], offset: 0, name: std::ptr::null(), more: [0; 4] };
    if unsafe { localtime_r(&at, &mut tm) }.is_null() { 0 } else { tm.offset as i64 }
}
pub fn fn_sleep(ms: i64) { std::thread::sleep(std::time::Duration::from_millis(ms.max(0) as u64)) }
/// 64 random bits (splitmix64).
fn bits() -> u64 {
    use std::hash::BuildHasher;
    static SEED: LazyLock<AtomicU64> = LazyLock::new(|| AtomicU64::new(std::collections::hash_map::RandomState::new().hash_one(1u8)));
    let mut z = SEED.fetch_add(0x9E3779B97F4A7C15, At::Relaxed).wrapping_add(0x9E3779B97F4A7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}
fn below(n: usize) -> usize { ((bits() as u128 * n as u128) >> 64) as usize }
pub fn fn_random(r: XRange) -> i64 {
    if r.len() == 0 { fail("`random` needs a range with at least one number", 0) }
    r.start.wrapping_add((below(r.len() as usize) as i64).wrapping_mul(r.step))
}
/// At least 0.0 and below 1.0.
pub fn fn_randomFloat() -> f64 { (bits() >> 11) as f64 / (1u64 << 53) as f64 }
pub fn fn_panic(m: &XStr, loc: usize) -> ! { fail(m.as_str(), loc) }
pub fn fn_assert(c: bool, m: &XStr, loc: usize) { if !c { fail(&format!("an `assert` failed: {}", m.as_str()), loc) } }
pub fn fn_exit(code: i64) -> ! { quit(code as i32) }
pub fn fn_x_swap<T>(a: &mut T, b: &mut T) { std::mem::swap(a, b) }
pub fn fn_min<T: XOrd>(a: T, b: T) -> T { if b.xcmp(&a).is_lt() { b } else { a } }
pub fn fn_max<T: XOrd>(a: T, b: T) -> T { if b.xcmp(&a).is_gt() { b } else { a } }
pub fn fn_readFile(p: &XStr) -> Result<XStr, XStr> { std::fs::read_to_string(p.as_str()).map(owned).map_err(|e| owned(format!("cannot read {}: {e}", p.as_str()))) }
pub fn fn_appendFile(p: &XStr, t: &XStr) -> Result<(), XStr> {
    std::fs::OpenOptions::new().create(true).append(true).open(p.as_str()).and_then(|mut f| f.write_all(t.as_str().as_bytes())).map_err(|e| owned(format!("cannot write {}: {e}", p.as_str())))
}
pub fn fn_deleteFile(p: &XStr) -> Result<(), XStr> { std::fs::remove_file(p.as_str()).map_err(|e| owned(format!("cannot delete {}: {e}", p.as_str()))) }
pub fn fn_fileExists(p: &XStr) -> bool { std::path::Path::new(p.as_str()).exists() }
pub fn fn_listFiles(p: &XStr) -> Result<Vec<XStr>, XStr> {
    let all = std::fs::read_dir(p.as_str()).map_err(|e| owned(format!("cannot read {}: {e}", p.as_str())))?;
    let mut names: Vec<String> = all.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    Ok(names.into_iter().map(owned).collect())
}
pub fn fn_writeFile(p: &XStr, t: &XStr) -> Result<(), XStr> { std::fs::write(p.as_str(), t.as_str()).map_err(|e| owned(format!("cannot write {}: {e}", p.as_str()))) }

// ---- threads ----
static NEXT_THREAD: AtomicU64 = AtomicU64::new(1);
thread_local!(static ME: u64 = NEXT_THREAD.fetch_add(1, At::Relaxed));

macro_rules! handle {
    ($n:ident) => {
        impl<T> Clone for $n<T> { fn clone(&self) -> Self { $n(self.0.clone()) } }
        impl<T> PartialEq for $n<T> { fn eq(&self, o: &Self) -> bool { Arc::ptr_eq(&self.0, &o.0) } }
    };
}
/// A value with several owners, freed when the last one is gone.
pub struct XShared<T>(Arc<(Mutex<T>, AtomicU64)>);
handle!(XShared);
pub struct Lock<'a, T>(MutexGuard<'a, T>, &'a AtomicU64);
impl<T> std::ops::Deref for Lock<'_, T> { type Target = T; fn deref(&self) -> &T { &self.0 } }
impl<T> std::ops::DerefMut for Lock<'_, T> { fn deref_mut(&mut self) -> &mut T { &mut self.0 } }
impl<T> Drop for Lock<'_, T> { fn drop(&mut self) { self.1.store(0, At::Relaxed) } }
impl<T> XShared<T> {
    pub fn lock(&self, loc: usize) -> Lock<'_, T> { self.lock_as("Shared value", loc) }
    pub fn lock_as(&self, what: &str, loc: usize) -> Lock<'_, T> {
        let me = ME.with(|m| *m);
        if self.0.1.load(At::Relaxed) == me {
            let how = if what == "Shared value" { "inside its own `with { }` block" } else { "by a function that it called itself" };
            fail(&format!("this {what} is already in use, {how}"), loc)
        }
        let g = self.0.0.lock().unwrap();
        self.0.1.store(me, At::Relaxed);
        Lock(g, &self.0.1)
    }
}
impl<T: XShow> XShow for XShared<T> {
    fn show(&self, o: &mut String) {
        o.push_str("Shared(");
        match self.0.0.try_lock() { Ok(v) => v.show_in(o), Err(_) => o.push_str("in use") }
        o.push(')');
    }
    fn kids(&self, f: &mut dyn FnMut(&str, &dyn XShow)) { if let Ok(v) = self.0.0.try_lock() { f("value", &*v) } }
}
pub fn any_x_share<T>(v: T) -> XShared<T> { XShared(Arc::new((Mutex::new(v), AtomicU64::new(0)))) }
pub fn shared_get<T: Clone>(s: &XShared<T>, loc: usize) -> T { s.lock(loc).clone() }
pub fn shared_set<T>(s: &XShared<T>, v: T, loc: usize) { *s.lock(loc) = v }

pub struct XTask<T>(Arc<(Mutex<Option<T>>, Condvar)>);
handle!(XTask);
impl<T> XShow for XTask<T> { fn show(&self, o: &mut String) { o.push_str("<task>") } }
pub fn fn_spawn<T: Send + 'static>(f: XFn<dyn Fn() -> T + Send + Sync>) -> XTask<T> {
    let t = XTask(Arc::new((Mutex::new(None), Condvar::new())));
    let out = t.clone();
    *TASKS.0.lock().unwrap() += 1;
    let run = move || {
        let v = f();
        *out.0.0.lock().unwrap() = Some(v);
        out.0.1.notify_all();
        *TASKS.0.lock().unwrap() -= 1;
        TASKS.1.notify_all();
    };
    if std::thread::Builder::new().stack_size(16 << 20).spawn(run).is_err() { fail("could not start another thread", 0) }
    t
}
pub fn task_wait<T: Clone>(t: &XTask<T>) -> T {
    let mut g = t.0.0.lock().unwrap();
    while g.is_none() { g = t.0.1.wait(g).unwrap(); }
    g.clone().unwrap()
}

pub struct XChannel<T>(Arc<(Mutex<(VecDeque<T>, bool)>, Condvar, usize)>);
handle!(XChannel);
impl<T> XShow for XChannel<T> { fn show(&self, o: &mut String) { o.push_str("<channel>") } }
pub fn int_x_channel<T>(n: i64) -> XChannel<T> { XChannel(Arc::new((Mutex::new((VecDeque::new(), false)), Condvar::new(), n.max(0) as usize))) }
pub fn channel_send<T>(c: &XChannel<T>, v: T, loc: usize) {
    let mut g = c.0.0.lock().unwrap();
    if g.1 { fail("this channel is closed, so nothing more can be sent", loc) }
    while c.0.2 > 0 && g.0.len() >= c.0.2 {
        g = c.0.1.wait(g).unwrap();
        if g.1 { fail("this channel is closed, so nothing more can be sent", loc) }
    }
    g.0.push_back(v);
    c.0.1.notify_all();
}
pub fn channel_receive<T>(c: &XChannel<T>) -> Option<T> {
    let mut g = c.0.0.lock().unwrap();
    loop {
        if let Some(v) = g.0.pop_front() {
            if c.0.2 > 0 { c.0.1.notify_all(); }
            return Some(v);
        }
        if g.1 { return None; }
        g = c.0.1.wait(g).unwrap();
    }
}
pub fn channel_x_offer<T>(c: &XChannel<T>, v: T) -> bool {
    let mut g = c.0.0.lock().unwrap();
    while !g.1 && g.0.len() >= c.0.2.max(1) {
        // Nobody else has this channel any more, so nobody will ask.
        if Arc::strong_count(&c.0) == 1 { return false; }
        g = c.0.1.wait_timeout(g, std::time::Duration::from_millis(20)).unwrap().0;
    }
    if g.1 { return false; }
    g.0.push_back(v);
    c.0.1.notify_all();
    true
}
pub fn channel_toList<T>(c: &XChannel<T>) -> Vec<T> { std::iter::from_fn(|| channel_receive(c)).collect() }
pub struct Drained<T>(XChannel<T>);
impl<T> Iterator for Drained<T> { type Item = T; fn next(&mut self) -> Option<T> { channel_receive(&self.0) } }
impl<T> IntoIterator for XChannel<T> { type Item = T; type IntoIter = Drained<T>; fn into_iter(self) -> Drained<T> { Drained(self) } }
pub fn channel_close<T>(c: &XChannel<T>) { c.0.0.lock().unwrap().1 = true; c.0.1.notify_all(); }
