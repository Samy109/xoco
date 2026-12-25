//! What Java calls differently. A name from here only counts when the program
//! has nothing of its own with that name.
use crate::ast::{self, BinOp, Mode, EK};
use crate::check::{Cx, Decl, Exp};
use crate::diag::{Diag, Span};
use crate::hir::*;

/// `ArrayList<Integer>` is a `List<Int>`.
pub fn type_name(n: &str) -> Option<&'static str> {
    Some(match n {
        "Integer" | "Long" | "Short" | "Byte" => "Int",
        "Double" => "Float",
        "Boolean" => "Bool",
        "Character" => "Char",
        "StringBuilder" => "String",
        "ArrayList" | "LinkedList" => "List",
        "HashMap" | "LinkedHashMap" | "EnumMap" => "Map",
        "HashSet" | "LinkedHashSet" => "Set",
        // From `collections`, which comes along with these names
        "TreeMap" => "SortedMap",
        "TreeSet" => "SortedSet",
        "ArrayDeque" | "Deque" => "Queue",
        // From `time`
        "LocalDate" => "Date",
        "LocalDateTime" => "DateTime",
        "AtomicLong" => "AtomicInteger",
        "BlockingQueue" | "ArrayBlockingQueue" => "LinkedBlockingQueue",
        "Future" => "Task",

        _ => return None,
    })
}

/// `Function<Int, String>` is `(Int) -> String`.
pub fn fn_type(n: &str, a: &[Ty]) -> Option<Ty> {
    let f = |ps: &[Ty], r: Ty| Some(Ty::Fn(ps.to_vec(), Box::new(r)));
    match (n, a) {
        ("Runnable", []) => f(&[], Ty::Unit),
        ("Supplier", [r]) => f(&[], r.clone()),
        ("Consumer", [x]) => f(&[x.clone()], Ty::Unit),
        ("BiConsumer", [x, y]) => f(&[x.clone(), y.clone()], Ty::Unit),
        ("Predicate", [x]) => f(&[x.clone()], Ty::Bool),
        ("BiPredicate", [x, y]) => f(&[x.clone(), y.clone()], Ty::Bool),
        ("Comparator", [x]) => f(&[x.clone(), x.clone()], Ty::Int),
        ("ToIntFunction" | "ToLongFunction", [x]) => f(&[x.clone()], Ty::Int),
        ("ToDoubleFunction", [x]) => f(&[x.clone()], Ty::Float),
        ("IntPredicate", []) => f(&[Ty::Int], Ty::Bool),
        ("IntFunction", [r]) => f(&[Ty::Int], r.clone()),
        ("IntUnaryOperator", []) => f(&[Ty::Int], Ty::Int),
        ("IntBinaryOperator", []) => f(&[Ty::Int, Ty::Int], Ty::Int),
        ("UnaryOperator", [x]) => f(&[x.clone()], x.clone()),
        ("BinaryOperator", [x]) => f(&[x.clone(), x.clone()], x.clone()),
        ("Function", [x, r]) => f(&[x.clone()], r.clone()),
        ("BiFunction", [x, y, r]) => f(&[x.clone(), y.clone()], r.clone()),
        _ => None,
    }
}

/// `Math.sqrt(x)` and its friends, written in Xoco.
fn static_fn(on: &str, n: &str, args: usize) -> Option<&'static str> {
    Some(match (on, n, args) {
        ("Math", "max", 2) => "$std_max($a, $b)",
        ("Math", "min", 2) => "$std_min($a, $b)",
        ("Math", "abs", 1) => "$a.abs()",
        ("Math", "sqrt", 1) => "{ val $ma: Float = $a; $ma.sqrt() }",
        ("Math", "pow", 2) => "{ val $ma: Float = $a; val $mb: Float = $b; $ma.pow($mb) }",
        ("Math", "hypot", 2) => "{ val $ma: Float = $a; val $mb: Float = $b; ($ma * $ma + $mb * $mb).sqrt() }",
        ("Math", "atan2", 2) => "{ val $ma: Float = $a; val $mb: Float = $b; $ma.atan2($mb) }",
        ("Math", "floor", 1) => "{ val $ma: Float = $a; $ma.floor() }",
        ("Math", "ceil", 1) => "{ val $ma: Float = $a; $ma.ceil() }",
        ("Math", "round", 1) => "{ val $ma: Float = $a; $ma.roundToInt() }",
        ("Math", "sin", 1) => "{ val $ma: Float = $a; $ma.sin() }",
        ("Math", "cos", 1) => "{ val $ma: Float = $a; $ma.cos() }",
        ("Math", "tan", 1) => "{ val $ma: Float = $a; $ma.tan() }",
        ("Math", "asin", 1) => "{ val $ma: Float = $a; $ma.asin() }",
        ("Math", "acos", 1) => "{ val $ma: Float = $a; $ma.acos() }",
        ("Math", "atan", 1) => "{ val $ma: Float = $a; $ma.atan() }",
        ("Math", "exp", 1) => "{ val $ma: Float = $a; $ma.exp() }",
        ("Math", "log", 1) => "{ val $ma: Float = $a; $ma.ln() }",
        ("Math", "log10", 1) => "{ val $ma: Float = $a; $ma.log10() }",
        ("Math", "toRadians", 1) => "{ val $ma: Float = $a; $ma * 3.141592653589793 / 180.0 }",
        ("Math", "toDegrees", 1) => "{ val $ma: Float = $a; $ma * 180.0 / 3.141592653589793 }",
        ("Math", "random", 0) => "$std_randomFloat()",
        ("Integer" | "Long", "parseInt" | "parseLong", 1) => "$a.toInt()",
        ("Integer" | "Long", "parseInt" | "parseLong", 2) => "$a.toInt($b)",
        ("Double", "parseDouble" | "valueOf", 1) => "$a.toFloat()",
        ("Integer" | "Long" | "Double" | "Boolean" | "Character" | "Arrays" | "Objects", "toString", 1) | ("String", "valueOf", 1) => "$a.toString()",
        ("Integer" | "Long" | "Double" | "Character" | "Boolean", "compare", 2) => "$a.compareTo($b)",
        ("Integer" | "Long", "sum", 2) => "($a + $b)",
        ("Integer" | "Long" | "Double", "max", 2) => "$std_max($a, $b)",
        ("Integer" | "Long" | "Double", "min", 2) => "$std_min($a, $b)",
        ("Double", "isNaN", 1) => "$a.isNaN()",
        ("Character", "isDigit", 1) => "$a.isDigit()",
        ("Character", "isLetter" | "isAlphabetic", 1) => "$a.isLetter()",
        ("Character", "isLetterOrDigit", 1) => "$a.isLetterOrDigit()",
        ("Character", "isWhitespace" | "isSpaceChar", 1) => "$a.isWhitespace()",
        ("Character", "isUpperCase", 1) => "$a.isUppercase()",
        ("Character", "isLowerCase", 1) => "$a.isLowercase()",
        ("Character", "toUpperCase", 1) => "$a.uppercase()",
        ("Character", "toLowerCase", 1) => "$a.lowercase()",
        ("String", "join", 2) => "$b.joinToString($a)",
        ("Objects", "equals", 2) => "($a == $b)",
        ("Objects", "hash" | "hashCode", 1) => "$a.hashCode()",
        ("Objects", "isNull", 1) => "($a == null)",
        ("Objects", "nonNull", 1) => "($a != null)",
        ("Objects", "requireNonNull", 1) => "$a!!",
        ("Arrays" | "Collections", "sort", 1) => "$a.sort()",
        ("Collections", "reverse", 1) => "$a.reverse()",
        ("Collections", "shuffle", 1) => "$a.shuffle()",
        ("Collections", "swap", 3) => "$a.swap($b, $c)",
        ("LocalDate", "of", 3) => "Date($a, $b, $c)",
        ("LocalDate", "now", 0) => "Date.today()",
        ("LocalDate", "parse", 1) => "Date.parse($a)",
        ("LocalDateTime", "now", 0) => "DateTime.now()",
        ("LocalDateTime", "parse", 1) => "DateTime.parse($a)",
        ("System", "getenv", 1) => "$env($a)",
        ("System", "lineSeparator", 0) => "\"\\n\"",
        ("System", "currentTimeMillis", 0) => "$now()",
        ("System", "exit", 1) => "$std_exit($a)",
        ("Integer" | "Long", "toBinaryString", 1) => "{ val $ma: Int = $a; $ma.toString(2) }",
        ("Integer" | "Long", "bitCount", 1) => "{ var $mn: Int = $a; var $mc = 0; while ($mn != 0) { $mn = $mn & ($mn - 1); $mc += 1 }; $mc }",
        ("Integer" | "Long", "toHexString", 1) => "{ val $ma: Int = $a; $ma.toString(16) }",
        ("Integer" | "Long", "toOctalString", 1) => "{ val $ma: Int = $a; $ma.toString(8) }",
        ("Integer" | "Long", "signum", 1) => "$a.compareTo(0)",
        ("Math", "signum", 1) => "{ val $ma: Float = $a; if ($ma > 0.0) 1.0 else if ($ma < 0.0) -1.0 else $ma }",
        ("Math", "cbrt", 1) => "{ val $ma: Float = $a; if ($ma < 0.0) -((-$ma).pow(1.0 / 3.0)) else $ma.pow(1.0 / 3.0) }",
        ("Math", "floorMod", 2) => "{ val $ma: Int = $a; val $mb: Int = $b; (($ma % $mb) + $mb) % $mb }",
        ("Math", "floorDiv", 2) => "{ val $ma: Int = $a; val $mb: Int = $b; ($ma - ((($ma % $mb) + $mb) % $mb)) / $mb }",
        ("Math", "clamp", 3) => "$std_max($b, $std_min($c, $a))",
        ("Character", "getNumericValue", 1) => "($a - '0')",
        ("Boolean", "parseBoolean", 1) => "($a.lowercase() == \"true\")",
        ("Collections", "max", 1) => "$a.max()!!",
        ("Collections", "min", 1) => "$a.min()!!",
        ("Collections", "unmodifiableList" | "unmodifiableSet" | "unmodifiableMap", 1) | ("Arrays", "copyOf", 1) => "$a.clone()",
        ("Arrays", "copyOfRange", 3) => "$a[$b..<$c]",
        ("Arrays", "stream", 1) => "$a.clone()",
        ("Arrays", "equals", 2) => "($a == $b)",
        ("Arrays", "deepToString", 1) => "$a.toString()",
        ("Arrays", "fill", 2) => "{ for ($mi in 0..<$a.size) $a[$mi] = $b }",
        ("System", "nanoTime", 0) => "($now() * 1000000)",
        ("IntStream", "range", 2) => "($a..<$b).toList()",
        ("IntStream", "rangeClosed", 2) => "($a..$b).toList()",
        ("Thread", "sleep", 1) => "$std_sleep($a)",
        _ => return None,
    })
}

/// What `Math`, `Integer` and so on have, with how many values it takes. Numbers as `Math.PI` have none.
pub fn members(on: &str) -> Vec<(&'static str, Option<usize>)> {
    let all = [
        "abs", "max", "min", "sqrt", "pow", "round", "floor", "ceil", "random", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "hypot", "exp", "log", "log10", "toRadians", "toDegrees", "parseInt", "parseLong", "parseDouble", "valueOf",
        "toString", "compare", "sum", "isNaN", "isDigit", "isLetter", "isLetterOrDigit", "isWhitespace", "isUpperCase", "isLowerCase", "toUpperCase", "toLowerCase", "join", "equals", "hash", "sort", "reverse", "shuffle", "swap", "currentTimeMillis",
        "exit", "sleep", "range", "rangeClosed", "toBinaryString", "bitCount", "toHexString", "signum", "cbrt", "floorMod", "floorDiv", "clamp", "getNumericValue", "fill", "copyOfRange", "nanoTime",
    ];
    let values = ["PI", "E", "MAX_VALUE", "MIN_VALUE", "POSITIVE_INFINITY", "NEGATIVE_INFINITY"];
    let fns = all.into_iter().filter_map(|n| (0..4).find(|k| static_fn(on, n, *k).is_some()).map(|k| (n, Some(k))));
    fns.chain(values.into_iter().filter(|n| static_value(on, n).is_some()).map(|n| (n, None))).collect()
}

fn static_value(on: &str, n: &str) -> Option<EK> {
    Some(match (on, n) {
        ("Math", "PI") => EK::Float(std::f64::consts::PI),
        ("Math", "E") => EK::Float(std::f64::consts::E),
        ("Integer" | "Long", "MAX_VALUE") => EK::Int(i64::MAX),
        ("Integer" | "Long", "MIN_VALUE") => EK::Int(i64::MIN),
        ("Double", "MAX_VALUE") => EK::Float(f64::MAX),
        ("Double", "MIN_VALUE") => EK::Float(f64::from_bits(1)),
        ("Double", "POSITIVE_INFINITY") => EK::Float(f64::INFINITY),
        // Text that is typed: a `Scanner` or reader without a file.
        ("System", "in") => EK::Null,
        ("TimeUnit", _) => EK::Int(0),
        ("Double", "NEGATIVE_INFINITY") => EK::Float(f64::NEG_INFINITY),
        _ => return None,
    })
}

/// `text.charAt(0)` is `text[0]`.
fn member(ty: &Ty, n: &str, args: usize) -> Option<&'static str> {
    Some(match (ty, n, args) {
        (Ty::Str | Ty::List(_), "length", 0) => "$recv.size",
        (Ty::Str, "charAt", 1) => "$recv[$a]",
        (Ty::Str, "substring", 1) => "$recv[$a..]",
        (Ty::Str, "substring", 2) | (Ty::List(_), "subList", 2) => "$recv[$a..<$b]",
        (Ty::Str | Ty::Char, "toUpperCase", 0) => "$recv.uppercase()",
        (Ty::Str | Ty::Char, "toLowerCase", 0) => "$recv.lowercase()",
        (Ty::Str, "strip", 0) => "$recv.trim()",
        (Ty::Str, "toCharArray", 0) => "$recv.chars()",
        (Ty::Str, "concat", 1) => "($recv + $a)",
        (Ty::Str, "equalsIgnoreCase", 1) => "($recv.lowercase() == $a.lowercase())",
        (Ty::Str, "append", 1) => "{ $recv += $a.toString() }",
        (Ty::List(_), "set", 2) | (Ty::Map(..), "put", 2) => "{ $recv[$a] = $b }",
        (Ty::List(_), "push" | "append" | "addLast", 1) => "$recv.add($a)",
        (Ty::List(_), "add", 2) => "$recv.insert($a, $b)",
        (Ty::List(_), "toList", 0) => "$recv.clone()",
        (Ty::List(_), "getFirst", 0) => "$recv[0]",
        (Ty::List(_), "getLast", 0) => "$recv.last()",
        (Ty::List(_), "sort", 1) => "$recv.sortWith($a)",
        (Ty::Map(..), "getOrDefault", 2) => "($recv[$a] ?: $b)",
        (Ty::Map(..), "entrySet", 0) => "$recv.toList()",
        (Ty::Map(..), "merge", 3) => "{ val $mk = $a; val $mv = $b; val $mo = $recv.get($mk); $recv[$mk] = if ($mo == null) $mv else $c($mo, $mv) }",
        (Ty::Map(..), "computeIfAbsent", 2) => "$recv.getOrPut($a, $b)",
        (Ty::Tuple(ts), "getKey", 0) if ts.len() == 2 => "$recv.0",
        (Ty::Tuple(ts), "getValue", 0) if ts.len() == 2 => "$recv.1",
        (Ty::List(_), "sorted", 1) => "$recv.sortedWith($a)",
        (Ty::List(_), "findFirst" | "findAny", 0) => "$recv.first()",
        (Ty::Str, "insert", 2) => "{ val $mi: Int = $a; $recv = $recv[0..<$mi] + $b.toString() + $recv[$mi..] }",
        (Ty::Str, "deleteCharAt", 1) => "{ val $mi: Int = $a; $recv = $recv[0..<$mi] + $recv[($mi + 1)..] }",
        (Ty::Str, "setCharAt", 2) => "{ val $mi: Int = $a; $recv = $recv[0..<$mi] + $b.toString() + $recv[($mi + 1)..] }",
        (Ty::Str, "delete", 2) => "{ val $mi: Int = $a; $recv = $recv[0..<$mi] + $recv[($b)..] }",
        (Ty::Str, "replace", 3) => "{ val $mi: Int = $a; $recv = $recv[0..<$mi] + $c + $recv[($b)..] }",
        (Ty::Int, "doubleValue" | "floatValue", 0) => "($recv * 1.0)",
        (Ty::Int, "intValue" | "longValue", 0) => "$recv",
        (Ty::Float, "intValue" | "longValue", 0) => "$recv.toInt()",
        (Ty::Float, "doubleValue" | "floatValue", 0) | (Ty::Bool, "booleanValue", 0) | (Ty::Char, "charValue", 0) => "$recv",
        (Ty::List(_), "count", 0) => "$recv.size",
        (Ty::Map(..), "computeIfPresent", 2) => "{ val $mk = $a; val $mo = $recv.get($mk); if ($mo != null) $recv[$mk] = $b($mk, $mo) }",
        (Ty::Str, "setLength", 1) => "{ val $mi: Int = $a; $recv = $recv[0..<$mi] }",
        (Ty::Map(..), "keySet", 0) => "$recv.keys()",
        (Ty::Map(..), "containsValue", 1) => "$recv.values().contains($a)",
        (Ty::Map(..), "putAll", 1) => "$recv.addAll($a)",
        (Ty::Map(..), "putIfAbsent", 2) => "{ $recv.getOrPut($a) { $b } }",
        (Ty::Handle(Handle::Task, _), "join" | "get", 0) => "$recv.wait()",
        (Ty::Nullable(_), "isPresent", 0) => "($recv != null)",
        (Ty::Nullable(_), "isEmpty", 0) => "($recv == null)",
        (Ty::Nullable(_), "get" | "orElseThrow" | "getAsInt" | "getAsDouble", 0) => "$recv!!",
        (Ty::Nullable(_), "orElse", 1) => "($recv ?: $a)",
        (Ty::Nullable(_), "orElseGet", 1) => "($recv ?: $a())",
        (Ty::List(_), "iterator" | "listIterator", 0) => "ListIterator($recv.clone())",
        (Ty::Set(_), "iterator", 0) => "ListIterator($recv.toList())",
        (Ty::Set(_) | Ty::Map(..), "stream", 0) => "$recv.toList()",
        (Ty::Str, "compareToIgnoreCase", 1) => "$recv.lowercase().compareTo($a.lowercase())",
        (Ty::Str, "stripIndent", 0) => "$recv.trim()",
        (Ty::Str, "isBlank", 0) => "($recv.trim() == \"\")",
        _ => return None,
    })
}

/// The same operation under its Java name. It gets the same lambda.
fn same_as(ty: &Ty, n: &str, args: usize) -> Option<&'static str> {
    Some(match (ty, n, args) {
        (Ty::List(_), "mapToInt" | "mapToLong" | "mapToDouble" | "mapToObj", 1) => "map",
        (Ty::List(_), "limit", 1) => "take",
        (Ty::List(_), "skip", 1) => "drop",
        (Ty::List(_), "anyMatch", 1) => "any",
        (Ty::List(_), "allMatch", 1) => "all",
        (Ty::List(_), "noneMatch", 1) => "none",
        (Ty::List(_), "reduce", 2) => "fold",
        _ => return None,
    })
}

/// What `TreeMap`, `TreeSet` and `ArrayDeque` have, in the words of `collections`.
fn collection(on: &str, n: &str, args: usize) -> Option<&'static str> {
    Some(match (on, n, args) {
        ("Date" | "DateTime", "getYear", 0) => "$recv.year",
        ("Date", "getMonthValue", 0) => "$recv.month",
        ("Date", "getDayOfMonth", 0) => "$recv.day",
        ("Date", "getDayOfWeek", 0) => "$recv.weekday()",
        ("Date" | "DateTime", "minusDays", 1) => "$recv.plusDays(-($a))",
        ("Date" | "DateTime", "isBefore", 1) => "($recv.compareTo($a) < 0)",
        ("Date" | "DateTime", "isAfter", 1) => "($recv.compareTo($a) > 0)",
        ("Date" | "DateTime", "isEqual", 1) => "($recv.compareTo($a) == 0)",
        ("DateTime", "getHour", 0) => "$recv.hour",
        ("DateTime", "getMinute", 0) => "$recv.minute",
        ("DateTime", "toLocalDate", 0) => "$recv.date",
        ("SortedSet" | "Queue" | "PriorityQueue" | "SortedMap", "stream", 0) => "$recv.toList()",
        ("SortedSet" | "Queue" | "PriorityQueue", "forEach", 1) => "$recv.toList().forEach($a)",
        ("SortedMap", "putIfAbsent", 2) => "{ if (!$recv.containsKey($a)) $recv.set($a, $b) }",
        ("SortedMap", "merge", 3) => "{ val $mk = $a; val $mv = $b; val $mo = $recv.get($mk); $recv.set($mk, if ($mo == null) $mv else $c($mo, $mv)) }",
        ("SortedMap", "computeIfAbsent", 2) => "{ val $mk = $a; val $mf = $b; $recv.get($mk) ?: { val $mn = $mf($mk); $recv.set($mk.clone(), $mn.clone()); $mn } }",
        ("SortedMap", "firstEntry", 0) => "$recv.toList().first()",
        ("SortedMap", "lastEntry", 0) => "$recv.toList().last()",
        ("SortedSet", "pollFirst", 0) => "{ val $mo = $recv.first(); if ($mo != null) $recv.remove($mo); $mo }",
        ("SortedMap", "put", 2) => "$recv.set($a, $b)",
        ("SortedMap", "getOrDefault", 2) => "($recv.get($a) ?: $b)",
        ("SortedMap", "keySet", 0) => "$recv.keys()",
        ("SortedMap", "entrySet", 0) => "$recv.toList()",
        ("SortedMap" | "SortedSet" | "Queue" | "Stack" | "PriorityQueue" | "PriorityQueueBy", "size", 0) => "$recv.size",
        ("Queue", "offer" | "addLast" | "offerLast", 1) => "$recv.add($a)",
        ("Queue", "push" | "offerFirst", 1) => "$recv.addFirst($a)",
        ("Queue", "remove" | "removeFirst", 0) => "$recv.pop()",
        ("Queue", "pollFirst", 0) => "$recv.poll()",
        ("Queue", "removeLast", 0) => "$recv.pollLast()",
        ("Queue", "getFirst" | "peekFirst" | "element", 0) => "$recv.peek()",
        ("Queue", "getLast", 0) => "$recv.peekLast()",
        ("Queue" | "SortedSet", "addAll", 1) => "{ for ($mi in $a) $recv.add($mi.clone()) }",
        ("Stack", "addAll", 1) => "{ for ($mi in $a) $recv.push($mi.clone()) }",
        ("LinkedBlockingQueue", "size", 0) => "$recv.size()",
        ("PriorityQueue" | "PriorityQueueBy", "offer", 1) => "$recv.add($a)",
        ("PriorityQueue" | "PriorityQueueBy", "remove", 0) => "$recv.poll()",
        _ => return None,
    })
}

/// `Comparator.comparing(...)`, and what comes after it: which of `x` and `y` goes first?
fn order(e: &ast::Expr, x: &str, y: &str) -> Option<ast::Expr> {
    let ex = |kind| ast::Expr { kind, span: e.span };
    let name = |s: &str| ast::Name { s: s.into(), span: e.span };
    let call = |on: ast::Expr, n: &str, a: ast::Expr| ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(on), name: name(n), safe: false })), targs: vec![], args: vec![arg(a, Mode::Read)] });
    let by = |f: &ast::Expr| {
        let of = |v: &str| match &f.kind {
            EK::Refer(..) => ex(EK::Call { callee: Box::new(f.clone()), targs: vec![], args: vec![arg(ex(EK::Name(v.into())), Mode::Read)] }),
            _ => call(ex(EK::Name(v.into())), "let", f.clone()),
        };
        call(of(x), "compareTo", of(y))
    };
    let EK::Call { callee, args, .. } = &e.kind else { return None };
    let EK::Field { obj, name: n, safe: false } = &callee.kind else { return None };
    let on = Cx::joined(obj);
    Some(match (on.as_deref(), n.s.as_str(), &args[..]) {
        (Some("Comparator"), "comparing" | "comparingInt" | "comparingDouble" | "comparingLong", [f]) => by(&f.expr),
        (Some("Comparator"), "naturalOrder", []) => call(ex(EK::Name(x.into())), "compareTo", ex(EK::Name(y.into()))),
        (Some("Comparator"), "reverseOrder", []) | (Some("Collections"), "reverseOrder", []) => call(ex(EK::Name(y.into())), "compareTo", ex(EK::Name(x.into()))),
        (Some("Map.Entry"), "comparingByKey" | "comparingByValue", []) => {
            let of = |v: &str| ex(EK::Field { obj: Box::new(ex(EK::Name(v.into()))), name: name(if n.s == "comparingByKey" { "0" } else { "1" }), safe: false });
            call(of(x), "compareTo", of(y))
        }
        (_, "reversed", []) => order(obj, y, x)?,
        (_, "thenComparing" | "thenComparingInt" | "thenComparingDouble" | "thenComparingLong", [f]) => {
            let first = order(obj, x, y)?;
            let next = order(&f.expr, x, y).unwrap_or_else(|| by(&f.expr));
            let first = ast::Stmt { span: e.span, kind: ast::SK::Let { mutable: false, pat: ast::Pat::Name(name("$first")), ty: None, init: first } };
            let same = ex(EK::Binary(BinOp::Eq, Box::new(ex(EK::Name("$first".into()))), Box::new(ex(EK::Int(0)))));
            let pick = ex(EK::If { cond: Box::new(same), then: Box::new(next), els: Some(Box::new(ex(EK::Name("$first".into())))) });
            ex(EK::Block(ast::Block { span: e.span, stmts: vec![first, ast::Stmt { span: e.span, kind: ast::SK::Expr(pick) }] }))
        }
        _ => return None,
    })
}

/// What a `StringBuilder` does that can go on with the next thing.
pub fn builds(n: &str, args: usize) -> bool {
    matches!((n, args), ("append", 1) | ("insert", 2) | ("deleteCharAt", 1) | ("delete", 2) | ("replace", 3))
}

const HOLES: [&str; 3] = ["$a", "$b", "$c"];

impl Cx {
    /// `Math` when that is Java's and nothing of the program.
    fn from_java<'a>(&mut self, obj: &'a ast::Expr) -> Option<&'a str> {
        let EK::Name(n) = &obj.kind else { return None };
        let known = ["Math", "String", "Arrays", "Objects", "Collections", "System", "Thread", "List", "Set", "Map", "IntStream", "Stream", "Optional", "TimeUnit"];
        let hit = known.contains(&n.as_str()) || type_name(n).is_some();
        (hit && self.lookup(n).is_none() && self.decl(n, obj.span).is_none()).then_some(n)
    }

    /// `Comparator.comparing(Dog::name).reversed()` is a lambda that compares two of them.
    pub fn java_order(&mut self, e: &ast::Expr) -> Option<ast::Expr> {
        let body = order(e, "$one", "$two")?;
        if self.decl("Comparator", e.span).is_some() {
            return None;
        }
        let param = |n: &str| ast::LambdaParam { pat: ast::Pat::Name(ast::Name { s: n.into(), span: e.span }), ty: None };
        let body = ast::Block { span: e.span, stmts: vec![ast::Stmt { span: e.span, kind: ast::SK::Expr(body) }] };
        Some(ast::Expr { span: e.span, kind: EK::Lambda(ast::Lambda { whole: false, open: false, params: Some(vec![param("$one"), param("$two")]), body }) })
    }

    /// `Integer::parseInt`, `Math::max` and `System.out::println`: how many values it takes, and
    /// of which type if that is always the same.
    pub fn java_refer(&mut self, of: &ast::Expr, name: &str, given: Option<usize>) -> Option<(usize, Option<Ty>)> {
        if Self::joined(of).as_deref() == Some("System.out") && self.lookup("System").is_none() {
            return matches!(name, "println" | "print").then_some((1, None));
        }
        let on = self.from_java(of)?.to_string();
        // `Integer::toString` and `String::valueOf` take one; `Character::compare` two.
        let n = given.filter(|n| static_fn(&on, name, *n).is_some()).or_else(|| (0..4).find(|n| static_fn(&on, name, *n).is_some()))?;
        let ty = match (on.as_str(), name) {
            (_, "parseInt" | "parseLong" | "parseDouble") => Some(Ty::Str),
            (_, "valueOf") | ("Objects" | "Arrays" | "Collections", _) => None,
            ("Integer" | "Long", _) => Some(Ty::Int),
            ("Double", _) => Some(Ty::Float),
            ("Character", _) => Some(Ty::Char),
            ("Boolean", _) => Some(Ty::Bool),
            _ => None,
        };
        Some((n, ty))
    }
    /// `String::length`: how many values does it take besides the text itself?
    pub fn java_refer_member(&self, ty: &Ty, name: &str, given: Option<usize>) -> Option<usize> {
        let has = |n: &usize| member(ty, name, *n).is_some();
        given.and_then(|n| n.checked_sub(1)).filter(has).or_else(|| (0..3).find(has))
    }

    /// Work out one of the texts above.
    pub fn spell(&mut self, src: &str, recv: Option<HExpr>, args: &[ast::Arg], exp: &Exp, span: Span) -> HExpr {
        let mut frame: Vec<(&'static str, ast::Expr)> = HOLES.iter().zip(args).map(|(h, a)| (*h, ast::Expr { span: a.expr.span, kind: EK::Inlined(Box::new(a.expr.clone())) })).collect();
        let mut src = if src.starts_with('{') { src.to_string() } else { format!("{{ {src} }}") };
        if let Some(r) = recv {
            // A place that is named several times
            for n in &["$recv1", "$recv2", "$recv3", "$recv4"][..src.matches("$recv").count() - 1] {
                src = src.replacen("$recv", &n.replace("$recv", "$RECV"), 1);
                self.lowered.push(Some(r.clone()));
                frame.push((n, ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span }));
            }
            src = src.replace("$RECV", "$recv");
            self.lowered.push(Some(r));
            frame.push(("$recv", ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span }));
        }
        let tree = crate::parser::parse_template(crate::lexer::lex_internal(&src, span)).expect("template parses");
        self.splices.push(frame);
        let h = self.expr(&tree, exp);
        self.splices.pop();
        h
    }

    /// `Math.max(a, b)`, `List.of(1, 2)`, `Integer.parseInt(text)`
    pub fn java_static(&mut self, obj: &ast::Expr, name: &ast::Name, args: &[ast::Arg], exp: &Exp, span: Span) -> Option<HExpr> {
        let on = self.from_java(obj)?;
        let ex = |kind| ast::Expr { kind, span };
        let items = || args.iter().map(|a| a.expr.clone()).collect::<Vec<_>>();
        let made = match (on, name.s.as_str()) {
            ("List", "of" | "copyOf") | ("Arrays", "asList") | ("Stream" | "IntStream", "of") | ("Set", "of") => {
                // `List.of(other)` would be a list with a list in it, as in Java.
                let list = ex(EK::List(items()));
                if on == "Set" {
                    ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(list), name: ast::Name { s: "toSet".into(), span }, safe: false })), targs: vec![], args: vec![] })
                } else {
                    list
                }
            }
            ("Map", "of") if args.len() % 2 == 0 => ex(EK::Map(items().chunks(2).map(|c| (c[0].clone(), c[1].clone())).collect())),
            ("Integer" | "Long" | "Double" | "Boolean" | "Character", "valueOf") if args.len() == 1 => {
                let h = self.expr(&args[0].expr, &Exp::Any);
                if !matches!(self.shallow(&h.ty), Ty::Str) {
                    return Some(h);
                }
                return Some(self.spell(if on == "Double" { "$recv.toFloat()" } else { "$recv.toInt()" }, Some(h), &[], exp, span));
            }
            ("Objects", "hash") if args.len() > 1 => {
                // Numbers, text and lists together: their own `hashCode` one after the other
                let mut all = items().into_iter().map(|e| {
                    let f = ex(EK::Field { obj: Box::new(e), name: ast::Name { s: "hashCode".into(), span }, safe: false });
                    ex(EK::Call { callee: Box::new(f), targs: vec![], args: vec![] })
                });
                ex(EK::List(all.by_ref().collect()))
            }
            ("Optional", "of" | "ofNullable") if args.len() == 1 => {
                let h = self.expr(&args[0].expr, &Exp::Any);
                if matches!(self.shallow(&h.ty), Ty::Nullable(_)) {
                    return Some(h);
                }
                let t = Ty::Nullable(Box::new(h.ty.clone()));
                return Some(HExpr { kind: HK::Wrap(Box::new(h)), ty: t, span });
            }
            ("Optional", "empty") if args.is_empty() => ex(EK::Null),
            ("String", "format") if !args.is_empty() => return Some(self.java_format(args, span)),
            (on, n) => {
                let src = static_fn(on, n, args.len())?;
                if n.starts_with("parse") && ["Integer", "Long", "Double"].contains(&on) || src == "$a.toFloat()" {
                    let mut h = self.spell(src, None, args, &Exp::Any, span);
                    while let HK::Block(ss, Some(last)) = h.kind {
                        if !ss.is_empty() {
                            h.kind = HK::Block(ss, Some(last));
                            break;
                        }
                        h = *last;
                    }
                    h.span = span;
                    self.parsed.insert(span);
                    return Some(h);
                }
                return Some(self.spell(src, None, args, exp, span));
            }
        };
        if (on, name.s.as_str()) == ("Objects", "hash") {
            let h = self.expr(&made, &Exp::Any);
            return Some(self.runtime_call("hashCode", vec![h], Ty::Int, span));
        }
        Some(self.expr(&made, exp))
    }
    pub fn java_value(&mut self, obj: &ast::Expr, name: &ast::Name, span: Span) -> Option<HExpr> {
        let on = self.from_java(obj)?;
        let kind = static_value(on, &name.s)?;
        Some(self.expr(&ast::Expr { kind, span }, &Exp::Any))
    }

    /// A function that Java has under this name.
    pub fn java_member(&mut self, recv: HExpr, ty: &Ty, name: &ast::Name, args: &[ast::Arg], exp: &Exp, span: Span) -> Result<HExpr, HExpr> {
        // `names.remove(0)` takes out by place when the items are no numbers.
        let mut at = false;
        let one;
        let mut args = args;
        if let (Ty::List(t), "remove", [a]) = (ty, name.s.as_str(), args) {
            let t = self.shallow(t);
            if !matches!(t, Ty::Int | Ty::Float | Ty::Var(_)) && a.name.is_none() && !matches!(a.expr.kind, EK::Lambda(_)) {
                let h = self.expr(&a.expr, &Exp::Any);
                at = matches!(self.shallow(&h.ty), Ty::Int);
                let span = h.span;
                self.lowered.push(Some(h));
                one = [ast::Arg { expr: ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span }, ..a.clone() }];
                args = &one;
            }
        }
        if let (Ty::List(_), "stream", []) = (ty, name.s.as_str(), args) {
            return Ok(recv);
        }
        if let (Ty::Str, "formatted", HK::Str(s)) = (ty, name.s.as_str(), &recv.kind) {
            let text = arg(ast::Expr { kind: EK::Str(s.clone()), span: recv.span }, Mode::Read);
            let all: Vec<ast::Arg> = std::iter::once(text).chain(args.iter().cloned()).collect();
            return Ok(self.java_format(&all, span));
        }
        // `pet.getClass()` is the name of its class.
        if let ("getClass", []) = (name.s.as_str(), args) {
            return Ok(self.class_name(recv, ty, span));
        }
        if let (Ty::Str, "getSimpleName" | "getName" | "getTypeName", []) = (ty, name.s.as_str(), args) {
            return Ok(recv);
        }
        // `Optional<Dog>` is a `Dog?`.
        if let (Ty::Nullable(_), "ifPresent" | "map" | "flatMap", [a]) = (ty, name.s.as_str(), args) {
            let ex = |kind| ast::Expr { kind, span };
            let word = |s: &str| ast::Name { s: s.into(), span };
            let f = if matches!(a.expr.kind, EK::Lambda(_)) {
                a.clone()
            } else {
                let call = ex(EK::Call { callee: Box::new(a.expr.clone()), targs: vec![], args: vec![arg(ex(EK::Name("$one".into())), Mode::Read)] });
                let body = ast::Block { span, stmts: vec![ast::Stmt { span, kind: ast::SK::Expr(call) }] };
                arg(ex(EK::Lambda(ast::Lambda { whole: false, open: false, params: Some(vec![ast::LambdaParam { pat: ast::Pat::Name(word("$one")), ty: None }]), body })), Mode::Read)
            };
            self.lowered.push(Some(recv));
            let on = ex(EK::Lowered(self.lowered.len() - 1));
            let call = EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(on), name: word("let"), safe: true })), targs: vec![], args: vec![f] };
            return Ok(self.expr(&ex(call), if name.s == "ifPresent" { &Exp::Discard } else { exp }));
        }
        // There are no regular expressions, but most of these need none.
        if let (Ty::Str, "replaceAll" | "replaceFirst" | "matches", [first, ..]) = (ty, name.s.as_str(), args) {
            let plain = matches!(&first.expr.kind, EK::Str(s) if !s.contains(|c| ".[](){}*+?\\^$|".contains(c)));
            if plain && name.s == "replaceAll" {
                return Ok(self.method(recv, &ast::Name { s: "replace".into(), span: name.span }, &[], args, exp, span));
            }
            let d = Diag::error("unknown-method", name.span, format!("`{}` needs regular expressions, which Xoco leaves to a library", name.s))
                .help("go through the text itself: `text.chars().filter { it.isDigit() }`, or add the Rust crate `regex` with `xoco add`");
            return Ok(self.unknown_error(span, d));
        }
        // `numbers.average().orElse(0)`
        if let (Ty::Float, "orElse", [other], HK::Call { f, args: on, .. }) = (ty, name.s.as_str(), args, &recv.kind) {
            if self.p.fns[*f].name == "average" && on.len() == 1 {
                let list = on[0].e.clone();
                return Ok(self.spell("{ val $list = $recv; if ($list.isEmpty()) $a else $list.average() }", Some(list), std::slice::from_ref(other), &Exp::Is(Ty::Float), span));
            }
        }
        if let (Ty::Int | Ty::Float, "getAsDouble" | "getAsInt" | "getAsLong", []) = (ty, name.s.as_str(), args) {
            return Ok(recv);
        }
        if let (Ty::List(_), "sort", [ast::Arg { expr: ast::Expr { kind: EK::Null, .. }, .. }]) = (ty, name.s.as_str(), args) {
            return Ok(self.method(recv, name, &[], &[], exp, span));
        }
        if let Some(n) = same_as(ty, &name.s, args.len()) {
            return Ok(self.method(recv, &ast::Name { s: n.into(), span: name.span }, &[], args, exp, span));
        }
        if let (Ty::List(_), "boxed" | "asLongStream" | "parallelStream", []) = (ty, name.s.as_str(), args) {
            return Ok(recv);
        }
        // `.collect(Collectors.joining(", "))`
        if let (Ty::List(_), "collect", [a]) = (ty, name.s.as_str(), args) {
            if let EK::Call { callee, args, .. } = &a.expr.kind {
                if let (EK::Field { obj, name: n, .. }, true) = (&callee.kind, args.iter().all(|a| a.name.is_none())) {
                    let src = match (n.s.as_str(), args.len()) {
                        ("toList" | "toUnmodifiableList", 0) => "$recv",
                        ("toSet" | "toUnmodifiableSet", 0) => "$recv.toSet()",
                        ("joining", 0) => "$recv.joinToString(\"\")",
                        ("joining", 1) => "$recv.joinToString($a)",
                        ("counting", 0) => "$recv.size",
                        ("summingInt" | "summingLong" | "summingDouble", 1) => "$recv.sumOf($a)",
                        ("averagingInt" | "averagingDouble" | "averagingLong", 1) => "$recv.map($a).average()",
                        ("groupingBy", 1) => "$recv.groupBy($a)",
                        ("partitioningBy", 1) => "$recv.partition($a)",
                        _ => "",
                    };
                    if let ("mapping" | "filtering", [f, rest]) = (n.s.as_str(), &args[..]) {
                        let to = if n.s == "mapping" { "map" } else { "filter" };
                        let h = self.method(recv, &ast::Name { s: to.into(), span }, &[], std::slice::from_ref(f), &Exp::Any, span);
                        return Ok(self.method(h, name, &[], std::slice::from_ref(rest), exp, span));
                    }
                    if let ("toMap", [f, g, both @ ..]) = (n.s.as_str(), &args[..]) {
                        let word = |s: &str| ast::Name { s: s.into(), span };
                        let mut first = vec![];
                        let all = if recv.is_place() {
                            recv
                        } else {
                            let id = self.scoped(|cx| cx.local("$all", recv.ty.clone(), span, LocalKind::Let, Mode::Own, false));
                            first.push(HStmt::Let(id, recv));
                            self.var(id, span)
                        };
                        let again = all.clone();
                        let keys = self.method(all, &word("map"), &[], std::slice::from_ref(f), &Exp::Any, span);
                        let values = self.method(again, &word("map"), &[], std::slice::from_ref(g), &Exp::Any, span);
                        self.lowered.push(Some(values));
                        let values = arg(ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span }, Mode::Read);
                        let two = self.method(keys, &word("zip"), &[], &[values], &Exp::Any, span);
                        let src = if both.is_empty() { "$recv.toMap()" } else { "{ val $two = $recv; var $out = $two[0..<0].toMap(); for (($mk, $mv) in $two) $out.merge($mk.clone(), $mv.clone(), $a); $out }" };
                        let h = self.spell(src, Some(two), &both[..both.len().min(1)], exp, span);
                        let ty = h.ty.clone();
                        return Ok(HExpr { kind: HK::Block(first, Some(Box::new(h))), ty, span });
                    }
                    if let ("groupingBy", [f, rest]) = (n.s.as_str(), &args[..]) {
                        let h = self.method(recv, &ast::Name { s: "groupBy".into(), span }, &[], std::slice::from_ref(f), &Exp::Any, span);
                        let ex = |kind| ast::Expr { kind, span };
                        let on = ex(EK::Field { obj: Box::new(ex(EK::Name("$one".into()))), name: name.clone(), safe: false });
                        let call = ex(EK::Call { callee: Box::new(on), targs: vec![], args: vec![rest.clone()] });
                        let body = ast::Block { span, stmts: vec![ast::Stmt { span, kind: ast::SK::Expr(call) }] };
                        let param = |n: &str| ast::LambdaParam { pat: ast::Pat::Name(ast::Name { s: n.into(), span }), ty: None };
                        let l = ex(EK::Lambda(ast::Lambda { whole: false, open: false, params: Some(vec![param("_"), param("$one")]), body }));
                        return Ok(self.method(h, &ast::Name { s: "mapValues".into(), span }, &[], &[arg(l, Mode::Read)], exp, span));
                    }
                    if matches!(&obj.kind, EK::Name(c) if c == "Collectors") && !src.is_empty() {
                        return Ok(self.spell(src, Some(recv), args, exp, span));
                    }
                }
            }
        }
        // `new StringBuilder(text).reverse()`: a variable changes in its place.
        if let (Ty::Str, "reverse", []) = (ty, name.s.as_str(), args) {
            let held = !crate::check::changes(&recv) && recv.root().is_some_and(|r| self.p.locals[r].mutable || self.p.locals[r].mode == Mode::Mut);
            let src = match (held, exp) {
                (false, _) => "$recv.reversed()",
                (_, Exp::Discard) => "{ $recv = $recv.reversed() }",
                _ => "{ $recv = $recv.reversed(); $recv.clone() }",
            };
            return Ok(self.spell(src, Some(recv), args, exp, span));
        }
        // What does `merge` do with two values? It takes and gives what is in the map.
        if let (Ty::Map(_, v), "merge", [key, value, f], true) = (ty, name.s.as_str(), args, recv.root().is_some() && !crate::check::changes(&recv)) {
            let f = self.check(&f.expr, &Ty::Fn(vec![(**v).clone(), (**v).clone()], v.clone()));
            let at = f.span;
            self.lowered.push(Some(f));
            let f = arg(ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: at }, Mode::Read);
            let src = member(ty, "merge", 3).unwrap();
            return Ok(self.spell(src, Some(recv), &[key.clone(), value.clone(), f], exp, span));
        }
        // `map.computeIfAbsent(key, k -> new ArrayList<>())`
        if let (Ty::Map(..), "computeIfAbsent", [key, f]) = (ty, name.s.as_str(), args) {
            let mut f = f.clone();
            if let EK::Lambda(l) = &mut f.expr.kind {
                if let Some([ast::LambdaParam { pat: ast::Pat::Name(n), .. }]) = l.params.as_deref() {
                    if format!("{:?}", l.body).contains(&format!("Name({:?})", n.s)) {
                        let copy = EK::Field { obj: Box::new(key.expr.clone()), name: ast::Name { s: "clone".into(), span }, safe: false };
                        let copy = EK::Call { callee: Box::new(ast::Expr { kind: copy, span }), targs: vec![], args: vec![] };
                        let first = ast::SK::Let { mutable: false, pat: ast::Pat::Name(n.clone()), ty: None, init: ast::Expr { kind: copy, span } };
                        l.body.stmts.insert(0, ast::Stmt { span, kind: first });
                    }
                }
                l.params = None;
            }
            return Ok(self.method(recv, &ast::Name { s: "getOrPut".into(), span: name.span }, &[], &[key.clone(), f], exp, span));
        }
        if let Ty::Adt(a, _) = ty {
            let own = self.p.adts[*a].methods.iter().any(|m| self.p.fns[*m].name == name.s && !self.p.fns[*m].getter);
            let hit = collection(&self.p.adts[*a].name, &name.s, args.len()).filter(|_| !own && (self.from_collections(*a) || self.decls.iter().any(|(k, _)| k.0 == self.p.adts[*a].span.file && k.1 == "isLeapYear")));
            if let Some(src) = hit {
                return Ok(self.spell(src, Some(recv), args, exp, span));
            }
        }
        // `point.x()` of a `record`
        if let (Ty::Adt(a, _), []) = (ty, args) {
            let d = &self.p.adts[*a];
            if d.data && !d.is_enum && d.variants[0].fields.iter().any(|f| f.name == name.s && !f.private) {
                return Ok(self.field(recv, name, span));
            }
        }
        let src = if at { Some("$recv.removeAt($a)") } else { member(ty, &name.s, args.len()) };
        match src {
            // Only a variable or what is in one can be named twice.
            Some(src) if src.matches("$recv").count() > 1 && (recv.root().is_none() || crate::check::changes(&recv)) => Err(recv),
            Some(src) if args.iter().all(|a| a.name.is_none()) => Ok(self.spell(src, Some(recv), args, exp, span)),
            _ => Err(recv),
        }
    }

    fn class_name(&mut self, recv: HExpr, ty: &Ty, span: Span) -> HExpr {
        let ex = |kind| ast::Expr { kind, span };
        let Ty::Adt(a, _) = ty else {
            let shown = self.show(ty);
            return self.expr(&ex(EK::Str(shown)), &Exp::Any);
        };
        let mut all: Vec<AdtId> = (0..self.p.adts.len()).filter(|b| b != a && self.p.descends(*b, *a) && self.p.adts[*b].tparams.is_empty()).collect();
        // A child before its parent
        all.sort_by_key(|b| (0..self.p.adts.len()).filter(|c| c != b && self.p.descends(*c, *b)).count());
        let mut arms = vec![];
        for b in all {
            let n = self.p.adts[b].name.clone();
            if !matches!(self.dotted(&n, span), Some(Decl::Adt(c)) if c == b) {
                continue;
            }
            let of = ast::Type { kind: ast::TypeKind::Named(n.clone(), vec![]), span };
            let kind = ast::PK::Typed(of, ast::Name { s: "$one".into(), span });
            arms.push(ast::Arm { pats: vec![ast::Pattern { kind, span }], guard: None, body: ex(EK::Str(n.rsplit('.').next().unwrap().into())), span });
        }
        let own = ex(EK::Str(self.p.adts[*a].name.rsplit('.').next().unwrap().into()));
        if arms.is_empty() {
            return self.expr(&own, &Exp::Any);
        }
        arms.push(ast::Arm { pats: vec![ast::Pattern { kind: ast::PK::Wild, span }], guard: None, body: own, span });
        self.lowered.push(Some(recv));
        let on = ex(EK::Lowered(self.lowered.len() - 1));
        self.expr(&ex(EK::When { mode: Mode::Read, subject: Some(Box::new(on)), arms }), &Exp::Any)
    }

    /// Is this class from the `collections` that come with Xoco?
    pub fn from_collections(&self, a: AdtId) -> bool {
        self.decls.iter().any(|(k, _)| k.0 == self.p.adts[a].span.file && k.1 == "PriorityQueueBy")
    }

    /// `new ArrayList<>(other)` is a copy, and `new HashSet<>(list)` a set.
    pub fn java_copy(&mut self, n: &str, a: &ast::Arg, exp: &Exp, span: Span) -> Option<HExpr> {
        // `new EnumMap<>(Day.class)`
        if matches!(&a.expr.kind, EK::Field { name, .. } if name.s == "$class") {
            let kind = EK::Call { callee: Box::new(ast::Expr { kind: EK::Name(n.into()), span }), targs: vec![], args: vec![] };
            return Some(self.expr(&ast::Expr { kind, span }, exp));
        }
        let h = self.expr(&a.expr, &Exp::Any);
        let src = match (n, self.shallow(&h.ty)) {
            ("List", Ty::List(_)) | ("Set", Ty::Set(_)) | ("Map", Ty::Map(..)) | ("String", Ty::Str) => "$recv.clone()",
            ("Set", Ty::List(_)) => "$recv.toSet()",
            ("List", Ty::Set(_) | Ty::Range | Ty::Str) => "$recv.toList()",
            // How much room to make at first
            (_, Ty::Int) => {
                let kind = if n == "String" { EK::Str(String::new()) } else { EK::Call { callee: Box::new(ast::Expr { kind: EK::Name(n.into()), span }), targs: vec![], args: vec![] } };
                return Some(self.expr(&ast::Expr { kind, span }, exp));
            }
            _ => return None,
        };
        Some(self.spell(src, Some(h), &[], exp, span))
    }

    /// `String.format("%s is %d years, %.1f m", ...)`
    pub fn java_format(&mut self, args: &[ast::Arg], span: Span) -> HExpr {
        let at = args[0].expr.span;
        let EK::Str(text) = &args[0].expr.kind else {
            let d = Diag::error("format", at, "the text with the `%` has to be written right here").help("or put values into text directly: `\"$name is ${price.format(2)}\"`");
            return self.unknown_error(span, d);
        };
        let mut parts = vec![];
        let mut lit = String::new();
        let mut rest = args[1..].iter();
        let mut cs = text.chars().peekable();
        while let Some(c) = cs.next() {
            if c != '%' {
                lit.push(c);
                continue;
            }
            let mut flags = String::new();
            while let Some(f) = cs.next_if(|c| "-0+, ".contains(*c)) {
                flags.push(f);
            }
            let number = |cs: &mut std::iter::Peekable<std::str::Chars>| {
                let mut n = String::new();
                while let Some(d) = cs.next_if(char::is_ascii_digit) {
                    n.push(d);
                }
                n.parse::<usize>().ok()
            };
            let width = number(&mut cs);
            let places = if cs.next_if_eq(&'.').is_some() { number(&mut cs) } else { None };
            let kind = cs.next();
            match kind {
                Some('%') => lit.push('%'),
                Some('n') => lit.push('\n'),
                Some(k @ ('d' | 's' | 'f' | 'c' | 'b' | 'x')) if !flags.contains(['+', ',', ' ']) => {
                    let Some(a) = rest.next() else {
                        let d = Diag::error("argument-count", at, format!("there is no value for the `%{k}` here"));
                        return self.unknown_error(span, d);
                    };
                    let (first, text) = match k {
                        'd' => ("val $fx: Int = $a; ", "$fx.toString()".to_string()),
                        'x' => ("val $fx: Int = $a; ", "$fx.toString(16)".into()),
                        'f' => ("val $fx: Float = $a; ", format!("$fx.format({})", places.unwrap_or(6))),
                        _ => ("", "$a.toString()".into()),
                    };
                    let src = match (width, flags.contains('-'), flags.contains('0')) {
                        (None, ..) => format!("{{ {first}{text} }}"),
                        (Some(w), true, _) => format!("{{ {first}val $ft = {text}; $ft.padEnd({w}) }}"),
                        (Some(w), _, true) => format!("{{ {first}val $ft = {text}; if ($ft.startsWith(\"-\")) \"-\" + $ft.drop(1).padStart({}, \"0\") else $ft.padStart({w}, \"0\") }}", w.max(1) - 1),
                        (Some(w), ..) => format!("{{ {first}val $ft = {text}; $ft.padStart({w}) }}"),
                    };
                    let h = self.spell(&src, None, std::slice::from_ref(a), &Exp::Any, a.span);
                    self.lowered.push(Some(h));
                    parts.push(ast::TemplatePart::Lit(std::mem::take(&mut lit)));
                    parts.push(ast::TemplatePart::Code(ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span: a.span }));
                }
                _ => {
                    let d = Diag::error("format", at, "this `%` cannot be used").help("there are `%d` for whole numbers, `%.2f` for others, `%s` for anything, `%n` for a new line and `%%`");
                    return self.unknown_error(span, d);
                }
            }
        }
        if let Some(a) = rest.next() {
            let d = Diag::error("argument-count", a.span, "there is no `%` for this value");
            return self.unknown_error(span, d);
        }
        parts.push(ast::TemplatePart::Lit(lit));
        self.expr(&ast::Expr { kind: EK::Template(parts), span }, &Exp::Any)
    }

    /// `sorted.computeIfAbsent(key, k -> new ArrayList<>()).add(1)`: the list is taken out, changed and put back.
    pub fn java_inside(&mut self, obj: &ast::Expr, name: &ast::Name, args: &[ast::Arg], exp: &Exp, span: Span) -> Option<HExpr> {
        let EK::Call { callee, args: given, .. } = &obj.kind else { return None };
        let EK::Field { obj: map, name: n, safe: false } = &callee.kind else { return None };
        let plain = matches!(&map.kind, EK::Name(_)) || matches!(&map.kind, EK::Field { obj, .. } if matches!(obj.kind, EK::This));
        if n.s != "computeIfAbsent" || given.len() != 2 || !plain {
            return None;
        }
        let h = self.expr(map, &Exp::Any);
        if !matches!(self.shallow(&h.ty), Ty::Adt(a, _) if self.p.adts[a].name == "SortedMap" && self.from_collections(a)) {
            return None;
        }
        let ex = |kind| ast::Expr { kind, span };
        let word = |s: &str| ast::Name { s: s.into(), span };
        let var = |s: &str| ex(EK::Name(s.into()));
        let call = |on: ast::Expr, n: &str, args: Vec<ast::Arg>| ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(on), name: word(n), safe: false })), targs: vec![], args });
        let keep = |n: &str, mutable: bool, init: ast::Expr| ast::Stmt { span, kind: ast::SK::Let { mutable, pat: ast::Pat::Name(word(n)), ty: None, init } };
        let made = match &given[1].expr.kind {
            EK::Lambda(_) => call(var("$ik"), "let", vec![given[1].clone()]),
            _ => ex(EK::Call { callee: Box::new(given[1].expr.clone()), targs: vec![], args: vec![arg(var("$ik"), Mode::Read)] }),
        };
        let old = call((**map).clone(), "remove", vec![arg(var("$ik"), Mode::Read)]);
        let stmts = vec![
            keep("$ik", false, given[0].expr.clone()),
            keep("$iv", true, ex(EK::Binary(BinOp::Elvis, Box::new(old), Box::new(made)))),
            if matches!(exp, Exp::Discard) { ast::Stmt { span, kind: ast::SK::Expr(call(var("$iv"), &name.s, args.to_vec())) } } else { keep("$ir", false, call(var("$iv"), &name.s, args.to_vec())) },
            ast::Stmt { span, kind: ast::SK::Expr(call((**map).clone(), "set", vec![arg(var("$ik"), Mode::Read), arg(var("$iv"), Mode::Own)])) },
        ];
        let mut stmts: Vec<ast::Stmt> = stmts;
        if !matches!(exp, Exp::Discard) {
            stmts.push(ast::Stmt { span, kind: ast::SK::Expr(var("$ir")) });
        }
        Some(self.expr(&ex(EK::Block(ast::Block { stmts, span })), exp))
    }

    /// `text.append(a).append(b)` one after the other
    pub fn java_chain(&mut self, callee: &ast::Expr, args: &[ast::Arg], span: Span) -> Option<HExpr> {
        let mut all = vec![];
        let (mut callee, mut args) = (callee, args);
        let root = loop {
            let (EK::Field { obj, name, safe: false }, [_]) = (&callee.kind, args) else { return None };
            if name.s != "append" {
                return None;
            }
            all.push((name, args));
            match &obj.kind {
                EK::Call { callee: c, args: a, .. } => (callee, args) = (c, a),
                EK::Name(n) if all.len() > 1 => {
                    let id = self.lookup(n)?;
                    let ty = self.p.locals[id].ty.clone();
                    if !matches!(self.shallow(&ty), Ty::Str) {
                        return None;
                    }
                    break obj;
                }
                _ => return None,
            }
        };
        let ex = |kind| ast::Expr { kind, span };
        let stmts = all.into_iter().rev().map(|(name, args)| {
            let call = EK::Call { callee: Box::new(ex(EK::Field { obj: root.clone(), name: name.clone(), safe: false })), targs: vec![], args: args.to_vec() };
            ast::Stmt { span, kind: ast::SK::Expr(ex(call)) }
        });
        let b = ast::Block { stmts: stmts.collect(), span };
        Some(self.expr(&ex(EK::Block(b)), &Exp::Discard))
    }
}

/// `grid[2, 3]` hands over both numbers.
pub fn spread(i: &ast::Expr) -> Vec<ast::Arg> {
    match &i.kind {
        EK::Call { callee, args, .. } if matches!(&callee.kind, EK::Name(n) if n == "$many") => args.clone(),
        _ => vec![arg(i.clone(), Mode::Read)],
    }
}

/// `(a, b) = (b, a)`: do both sides name the same places?
pub fn same_place(a: &ast::Expr, b: &ast::Expr) -> bool {
    match (&a.kind, &b.kind) {
        (EK::Name(x), EK::Name(y)) => x == y,
        (EK::This, EK::This) => true,
        (EK::Int(x), EK::Int(y)) => x == y,
        (EK::Field { obj: a, name: x, safe: false }, EK::Field { obj: b, name: y, safe: false }) => x.s == y.s && same_place(a, b),
        (EK::Index(a, i), EK::Index(b, j)) => same_place(a, b) && same_place(i, j),
        (EK::Binary(o, a, i), EK::Binary(p, b, j)) => o == p && same_place(a, b) && same_place(i, j),
        _ => false,
    }
}

/// Is `a` a field somewhere inside `b`?
pub fn within(a: &ast::Expr, b: &ast::Expr) -> bool {
    match &a.kind {
        EK::Field { obj, safe: false, .. } => same_place(obj, b) || within(obj, b),
        EK::NotNull(a) => within(a, b) || same_place(a, b),
        _ => false,
    }
}

pub fn arg(expr: ast::Expr, mode: Mode) -> ast::Arg {
    ast::Arg { name: None, mode, span: expr.span, expr }
}
