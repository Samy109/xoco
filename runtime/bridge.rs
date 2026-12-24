// ---- libraries in other languages: what goes in and what comes out ----
thread_local! {
    /// The library that is running now.
    static GUEST: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
    /// The line of the program that called it.
    static LINE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
pub fn line(loc: usize) { LINE.with(|l| l.set(loc)) }
fn here() -> usize { LINE.with(|l| l.get()) }
pub struct Visit(&'static str);
impl Drop for Visit { fn drop(&mut self) { GUEST.with(|g| g.set(self.0)) } }
pub fn visit(name: &'static str) -> Visit { Visit(GUEST.with(|g| g.replace(name))) }
/// Something went wrong inside a library.
fn guest_failed(i: &std::panic::PanicHookInfo) -> bool {
    let name = GUEST.with(|g| g.get());
    let p = i.payload();
    let msg = p.downcast_ref::<String>().cloned().or(p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or("no reason given".into());
    if name.is_empty() {
        // A task that a library started by itself.
        let own = i.location().is_none_or(|l| !l.file().contains("registry") && !l.file().contains("libraries"));
        if !own { flush(); eprintln!("a library had a problem in the background: {msg}"); }
        return !own;
    }
    GUEST.with(|g| g.set(""));
    fail(&format!("the library `{name}` failed: {msg}"), here())
}

/// Xoco -> library.
pub trait In<T> { fn given(self) -> T; }
/// Library -> Xoco.
pub trait Out<X> { fn taken(self) -> X; }
pub fn give<A: In<B>, B>(a: A) -> B { a.given() }

fn misfit(n: impl std::fmt::Display, what: &str) -> ! { fail(&format!("the number {n} does not fit {what}"), here()) }
macro_rules! whole { ($($t:ty)*) => { $(
    impl In<$t> for i64 { fn given(self) -> $t { <$t>::try_from(self).unwrap_or_else(|_| misfit(self, concat!("what the library takes (", stringify!($t), ")"))) } }
    impl In<$t> for &i64 { fn given(self) -> $t { (*self).given() } }
    impl Out<i64> for $t { fn taken(self) -> i64 { i64::try_from(self).unwrap_or_else(|_| misfit(self, "an Int")) } }
    impl Out<i64> for &$t { fn taken(self) -> i64 { (*self).taken() } }
)* } }
whole!(i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize);
macro_rules! nonzero { ($($t:ident)*) => { $( impl Out<i64> for std::num::$t { fn taken(self) -> i64 { self.get().taken() } } )* } }
nonzero!(NonZeroU8 NonZeroU16 NonZeroU32 NonZeroU64 NonZeroUsize NonZeroI32 NonZeroI64);
macro_rules! same { ($($t:ty),*) => { $(
    impl In<$t> for $t { fn given(self) -> $t { self } }
    impl In<$t> for &$t { fn given(self) -> $t { *self } }
    impl Out<$t> for $t { fn taken(self) -> $t { self } }
    impl Out<$t> for &$t { fn taken(self) -> $t { *self } }
)* } }
same!(f64, bool, char, ());
impl In<f32> for f64 { fn given(self) -> f32 { self as f32 } }
impl In<f32> for &f64 { fn given(self) -> f32 { *self as f32 } }
impl Out<f64> for f32 { fn taken(self) -> f64 { self as f64 } }
impl Out<f64> for &f32 { fn taken(self) -> f64 { *self as f64 } }
impl In<std::time::Duration> for f64 { fn given(self) -> std::time::Duration { std::time::Duration::try_from_secs_f64(self).unwrap_or_else(|_| misfit(self, "a length of time in seconds")) } }
impl Out<f64> for std::time::Duration { fn taken(self) -> f64 { self.as_secs_f64() } }
impl Out<i64> for Ordering { fn taken(self) -> i64 { self as i64 } }

impl<'a> In<&'a XStr> for &'a XStr { fn given(self) -> &'a XStr { self } }
impl In<XStr> for &XStr { fn given(self) -> XStr { self.clone() } }
impl In<XStr> for XStr { fn given(self) -> XStr { self } }
impl<'a> In<&'a str> for &'a XStr { fn given(self) -> &'a str { self.as_str() } }
impl<'a> In<&'a std::path::Path> for &'a XStr { fn given(self) -> &'a std::path::Path { self.as_str().as_ref() } }
impl<'a> In<&'a std::ffi::OsStr> for &'a XStr { fn given(self) -> &'a std::ffi::OsStr { self.as_str().as_ref() } }
macro_rules! texts { ($($t:ty)*) => { $(
    impl In<$t> for &XStr { fn given(self) -> $t { self.as_str().to_string().into() } }
    impl In<$t> for XStr { fn given(self) -> $t { self.as_str().to_string().into() } }
)* } }
texts!(String std::path::PathBuf std::ffi::OsString Box<str> Arc<str>);
impl Out<XStr> for XStr { fn taken(self) -> XStr { self } }
impl Out<XStr> for &XStr { fn taken(self) -> XStr { self.clone() } }
impl Out<XStr> for String { fn taken(self) -> XStr { owned(self) } }
impl Out<XStr> for &String { fn taken(self) -> XStr { st(self) } }
impl Out<XStr> for &str { fn taken(self) -> XStr { st(self) } }
impl Out<XStr> for &&str { fn taken(self) -> XStr { st(self) } }
impl Out<XStr> for Box<str> { fn taken(self) -> XStr { st(&self) } }
impl Out<XStr> for Arc<str> { fn taken(self) -> XStr { st(&self) } }
impl Out<XStr> for std::borrow::Cow<'_, str> { fn taken(self) -> XStr { owned(self.into_owned()) } }
impl Out<XStr> for std::path::PathBuf { fn taken(self) -> XStr { st(&self.to_string_lossy()) } }
impl Out<XStr> for &std::path::Path { fn taken(self) -> XStr { st(&self.to_string_lossy()) } }
impl Out<XStr> for &std::path::PathBuf { fn taken(self) -> XStr { st(&self.to_string_lossy()) } }
impl Out<XStr> for std::ffi::OsString { fn taken(self) -> XStr { st(&self.to_string_lossy()) } }
impl Out<XStr> for &std::ffi::OsStr { fn taken(self) -> XStr { st(&self.to_string_lossy()) } }

impl<A: In<B>, B> In<Option<B>> for Option<A> { fn given(self) -> Option<B> { self.map(A::given) } }
impl<'a, A, B> In<Option<B>> for &'a Option<A> where &'a A: In<B> { fn given(self) -> Option<B> { self.as_ref().map(|a| a.given()) } }
impl<A: Out<X>, X> Out<Option<X>> for Option<A> { fn taken(self) -> Option<X> { self.map(A::taken) } }
impl<'a, A, X> Out<Option<X>> for &'a Option<A> where &'a A: Out<X> { fn taken(self) -> Option<X> { self.as_ref().map(|a| a.taken()) } }
impl<A: Out<X>, X> Out<X> for Box<A> { fn taken(self) -> X { (*self).taken() } }

impl<A: In<B>, B> In<Vec<B>> for Vec<A> { fn given(self) -> Vec<B> { self.into_iter().map(A::given).collect() } }
impl<'a, A, B> In<Vec<B>> for &'a Vec<A> where &'a A: In<B> { fn given(self) -> Vec<B> { self.iter().map(|a| a.given()).collect() } }
impl<'a, A, B, const N: usize> In<[B; N]> for &'a Vec<A> where &'a A: In<B> {
    fn given(self) -> [B; N] {
        let v: Vec<B> = self.given();
        let n = v.len();
        v.try_into().unwrap_or_else(|_| fail(&format!("the library needs a list of exactly {N}, and this one has {n}"), here()))
    }
}
impl<A: Out<X>, X> Out<Vec<X>> for Vec<A> { fn taken(self) -> Vec<X> { self.into_iter().map(A::taken).collect() } }
impl<A: Out<X>, X> Out<Vec<X>> for VecDeque<A> { fn taken(self) -> Vec<X> { self.into_iter().map(A::taken).collect() } }
impl<A: Out<X>, X, const N: usize> Out<Vec<X>> for [A; N] { fn taken(self) -> Vec<X> { self.into_iter().map(A::taken).collect() } }
impl<'a, A, X> Out<Vec<X>> for &'a [A] where &'a A: Out<X> { fn taken(self) -> Vec<X> { self.iter().map(|a| a.taken()).collect() } }
impl<'a, A, X> Out<Vec<X>> for &'a Vec<A> where &'a A: Out<X> { fn taken(self) -> Vec<X> { self.iter().map(|a| a.taken()).collect() } }
impl<'a, A, X, const N: usize> Out<Vec<X>> for &'a [A; N] where &'a A: Out<X> { fn taken(self) -> Vec<X> { self.iter().map(|a| a.taken()).collect() } }

macro_rules! maps { ($m:ident, $s:ident, $($b:tt)*) => {
    impl<'a, K: Hash + Eq + Clone, V, A: $($b)*, B> In<std::collections::$m<A, B>> for &'a XMap<K, V> where &'a K: In<A>, &'a V: In<B> {
        fn given(self) -> std::collections::$m<A, B> { self.iter().map(|(k, v)| (k.given(), v.given())).collect() }
    }
    impl<A: Out<K>, B: Out<V>, K: Hash + Eq + Clone, V> Out<XMap<K, V>> for std::collections::$m<A, B> {
        fn taken(self) -> XMap<K, V> { let mut m = XMap::new(); for (a, b) in self { m.set(a.taken(), b.taken()); } m }
    }
    impl<'a, T: Hash + Eq + Clone, A: $($b)*> In<std::collections::$s<A>> for &'a XSet<T> where &'a T: In<A> {
        fn given(self) -> std::collections::$s<A> { self.iter().map(|a| a.given()).collect() }
    }
    impl<A: Out<T>, T: Hash + Eq + Clone> Out<XSet<T>> for std::collections::$s<A> {
        fn taken(self) -> XSet<T> { let mut m = XMap::new(); for a in self { m.set(a.taken(), ()); } XSet(m) }
    }
} }
maps!(HashMap, HashSet, Hash + Eq);
maps!(BTreeMap, BTreeSet, Ord);

macro_rules! rows { ($(($($a:ident $b:ident $i:tt),+))*) => { $(
    impl<$($a: In<$b>, $b),+> In<($($b,)+)> for ($($a,)+) { fn given(self) -> ($($b,)+) { ($(self.$i.given(),)+) } }
    impl<'a, $($a, $b),+> In<($($b,)+)> for &'a ($($a,)+) where $(&'a $a: In<$b>),+ { fn given(self) -> ($($b,)+) { ($((&self.$i).given(),)+) } }
    impl<$($a: Out<$b>, $b),+> Out<($($b,)+)> for ($($a,)+) { fn taken(self) -> ($($b,)+) { ($(self.$i.taken(),)+) } }
)* } }
rows!((A B 0) (A B 0, C D 1) (A B 0, C D 1, E F 2) (A B 0, C D 1, E F 2, G H 3) (A B 0, C D 1, E F 2, G H 3, I J 4) (A B 0, C D 1, E F 2, G H 3, I J 4, K L 5));

// Functions of the program that a library calls back.
macro_rules! calls { ($(($($x:ident $l:ident $v:ident),*))*) => { $(
    impl<'a, $($x: 'a, $l: Out<$x> + 'a,)* R: 'a, S: 'a> In<Box<dyn Fn($($l),*) -> S + 'a>> for &'a (dyn Fn($(&$x),*) -> R + 'a) where R: In<S> {
        fn given(self) -> Box<dyn Fn($($l),*) -> S + 'a> { Box::new(move |$($v),*| self($(&$v.taken()),*).given()) }
    }
    impl<$($x: 'static, $l: Out<$x> + 'static,)* R: 'static, S: 'static> In<Box<dyn Fn($($l),*) -> S + Send + Sync>> for XFn<dyn Fn($(&$x),*) -> R + Send + Sync> where R: In<S> {
        fn given(self) -> Box<dyn Fn($($l),*) -> S + Send + Sync> { Box::new(move |$($v),*| self($(&$v.taken()),*).given()) }
    }
)* } }
calls!(() (A B a) (A B a, C D b) (A B a, C D b, E F c));

/// A thing of a library that several names can mean, freed when the last one is gone.
pub type XThing<T> = XShared<Option<T>>;
pub fn thing<T>(t: T) -> XThing<T> { any_x_share(Some(t)) }
pub fn grab<'a, T>(t: &'a XThing<T>, name: &str) -> Lock<'a, Option<T>> {
    let g = t.lock_as(name, here());
    if g.is_none() { fail(&format!("this {name} was used up, so it is not there any more"), here()) }
    g
}

/// What a value of a library looks like, and whether two are the same: whatever it can do itself.
pub struct Seem<'a, T>(pub &'a T);
pub trait Looks1 { fn said(&self) -> Option<String>; }
pub trait Looks2 { fn said(&self) -> Option<String>; }
pub trait Looks3 { fn said(&self) -> Option<String>; }
impl<T: std::fmt::Display> Looks1 for &&Seem<'_, T> { fn said(&self) -> Option<String> { Some(self.0.to_string()) } }
impl<T: std::fmt::Debug> Looks2 for &Seem<'_, T> { fn said(&self) -> Option<String> { Some(format!("{:?}", self.0)) } }
impl<T> Looks3 for Seem<'_, T> { fn said(&self) -> Option<String> { None } }
pub trait Same1<T> { fn same(&self, o: &T) -> Option<bool>; }
pub trait Same2<T> { fn same(&self, o: &T) -> Option<bool>; }
impl<T: PartialEq> Same1<T> for &Seem<'_, T> { fn same(&self, o: &T) -> Option<bool> { Some(self.0 == o) } }
impl<T> Same2<T> for Seem<'_, T> { fn same(&self, _: &T) -> Option<bool> { None } }
pub fn meet() { let _ = ON_GUEST.set(guest_failed); }
pub mod c {
    //! Values that C hands over one after the other.
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    #[repr(C)]
    pub struct Sink { to: *mut c_void, give: extern "C" fn(*mut c_void, c_int, i64, f64, *const c_void) }
    enum Val { Null, Int(i64), Float(f64), Text(String), Thing(*mut c_void) }
    #[derive(Default)]
    pub struct Vals { all: std::collections::VecDeque<Val>, pub failed: Option<String> }
    extern "C" fn give(to: *mut c_void, kind: c_int, i: i64, f: f64, p: *const c_void) {
        let v = unsafe { &mut *(to as *mut Vals) };
        let said = || if p.is_null() { None } else { Some(text(p as *const c_char)) };
        match kind {
            1 => v.all.push_back(Val::Int(i)),
            2 => v.all.push_back(Val::Float(f)),
            3 => v.all.push_back(said().map_or(Val::Null, Val::Text)),
            4 => v.all.push_back(if p.is_null() { Val::Null } else { Val::Thing(p as *mut c_void) }),
            5 => v.failed = Some(said().unwrap_or("no reason given".into())),
            _ => v.all.push_back(Val::Null),
        }
    }
    impl Vals {
        pub fn sink(&mut self) -> Sink { Sink { to: self as *mut Vals as *mut c_void, give } }
        fn next(&mut self) -> Val { self.all.pop_front().unwrap_or_else(|| panic!("it gave less than it promised")) }
        pub fn more(&self) -> bool { !self.all.is_empty() }
        pub fn null(&mut self) -> bool { let n = matches!(self.all.front(), Some(Val::Null) | None); if n { self.all.pop_front(); } n }
        pub fn int(&mut self) -> i64 { match self.next() { Val::Int(i) => i, _ => panic!("it gave something else than a whole number") } }
        pub fn float(&mut self) -> f64 { match self.next() { Val::Float(f) => f, Val::Int(i) => i as f64, _ => panic!("it gave something else than a number") } }
        pub fn text(&mut self) -> String { match self.next() { Val::Text(t) => t, _ => panic!("it gave something else than text") } }
        pub fn thing(&mut self) -> *mut c_void { match self.next() { Val::Thing(p) => p, _ => panic!("it gave something else than a thing") } }
    }
    pub fn text(p: *const c_char) -> String { if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() } }
    pub fn string(s: String) -> CString { CString::new(s).unwrap_or_else(|_| panic!("a text with a zero character in it cannot be given to C")) }
    #[unsafe(no_mangle)]
    pub extern "C" fn xoco_stop(why: *const c_char) { let why = text(why); super::GUEST.with(|g| g.set("")); super::fail(&why, super::here()) }
    pub fn letter(c: u32) -> char { char::from_u32(c).unwrap_or('\u{fffd}') }
}
