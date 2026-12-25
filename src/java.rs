//! What Java calls differently. A name from here only counts when the program
//! has nothing of its own with that name.
use crate::ast::{self, Mode, EK};
use crate::check::{Cx, Exp};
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
        "HashMap" | "LinkedHashMap" => "Map",
        "HashSet" | "LinkedHashSet" => "Set",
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
        ("Math", "max", 2) => "max($a, $b)",
        ("Math", "min", 2) => "min($a, $b)",
        ("Math", "abs", 1) => "$a.abs()",
        ("Math", "sqrt", 1) => "{ val x: Float = $a; x.sqrt() }",
        ("Math", "pow", 2) => "{ val x: Float = $a; val y: Float = $b; x.pow(y) }",
        ("Math", "hypot", 2) => "{ val x: Float = $a; val y: Float = $b; (x * x + y * y).sqrt() }",
        ("Math", "atan2", 2) => "{ val x: Float = $a; val y: Float = $b; x.atan2(y) }",
        ("Math", "floor", 1) => "{ val x: Float = $a; x.floor() }",
        ("Math", "ceil", 1) => "{ val x: Float = $a; x.ceil() }",
        ("Math", "round", 1) => "{ val x: Float = $a; x.roundToInt() }",
        ("Math", "sin", 1) => "{ val x: Float = $a; x.sin() }",
        ("Math", "cos", 1) => "{ val x: Float = $a; x.cos() }",
        ("Math", "tan", 1) => "{ val x: Float = $a; x.tan() }",
        ("Math", "asin", 1) => "{ val x: Float = $a; x.asin() }",
        ("Math", "acos", 1) => "{ val x: Float = $a; x.acos() }",
        ("Math", "atan", 1) => "{ val x: Float = $a; x.atan() }",
        ("Math", "exp", 1) => "{ val x: Float = $a; x.exp() }",
        ("Math", "log", 1) => "{ val x: Float = $a; x.ln() }",
        ("Math", "log10", 1) => "{ val x: Float = $a; x.log10() }",
        ("Math", "toRadians", 1) => "{ val x: Float = $a; x * 3.141592653589793 / 180.0 }",
        ("Math", "toDegrees", 1) => "{ val x: Float = $a; x * 180.0 / 3.141592653589793 }",
        ("Math", "random", 0) => "randomFloat()",
        ("Integer" | "Long", "parseInt" | "parseLong" | "valueOf", 1) => "$a.toInt()",
        ("Integer" | "Long", "parseInt" | "parseLong", 2) => "$a.toInt($b)",
        ("Double", "parseDouble" | "valueOf", 1) => "$a.toFloat()",
        ("Integer" | "Long" | "Double" | "Boolean" | "Character" | "Arrays" | "Objects", "toString", 1) | ("String", "valueOf", 1) => "$a.toString()",
        ("Integer" | "Long" | "Double" | "Character" | "Boolean", "compare", 2) => "$a.compareTo($b)",
        ("Integer" | "Long", "sum", 2) => "($a + $b)",
        ("Integer" | "Long" | "Double", "max", 2) => "max($a, $b)",
        ("Integer" | "Long" | "Double", "min", 2) => "min($a, $b)",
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
        ("Objects", "hash", 1) => "$a.hashCode()",
        ("Arrays" | "Collections", "sort", 1) => "$a.sort()",
        ("Collections", "reverse", 1) => "$a.reverse()",
        ("Collections", "shuffle", 1) => "$a.shuffle()",
        ("Collections", "swap", 3) => "$a.swap($b, $c)",
        ("System", "currentTimeMillis", 0) => "$now()",
        ("System", "exit", 1) => "exit($a)",
        ("Thread", "sleep", 1) => "sleep($a)",
        _ => return None,
    })
}

/// What `Math`, `Integer` and so on have, with how many values it takes. Numbers as `Math.PI` have none.
pub fn members(on: &str) -> Vec<(&'static str, Option<usize>)> {
    let all = [
        "abs", "max", "min", "sqrt", "pow", "round", "floor", "ceil", "random", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "hypot", "exp", "log", "log10", "toRadians", "toDegrees", "parseInt", "parseLong", "parseDouble", "valueOf",
        "toString", "compare", "sum", "isNaN", "isDigit", "isLetter", "isLetterOrDigit", "isWhitespace", "isUpperCase", "isLowerCase", "toUpperCase", "toLowerCase", "join", "equals", "hash", "sort", "reverse", "shuffle", "swap", "currentTimeMillis",
        "exit", "sleep",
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
        (Ty::List(_), "getFirst", 0) => "$recv.first()",
        (Ty::List(_), "getLast", 0) => "$recv.last()",
        (Ty::List(_), "sort", 1) => "$recv.sortWith($a)",
        (Ty::Map(..), "getOrDefault", 2) => "($recv[$a] ?: $b)",
        (Ty::Map(..), "keySet", 0) => "$recv.keys()",
        (Ty::Map(..), "containsValue", 1) => "$recv.values().contains($a)",
        (Ty::Map(..), "putAll", 1) => "$recv.addAll($a)",
        (Ty::Map(..), "putIfAbsent", 2) => "{ $recv.getOrPut($a) { $b } }",
        (Ty::Handle(Handle::Task, _), "join", 0) => "$recv.wait()",
        _ => return None,
    })
}

const HOLES: [&str; 3] = ["$a", "$b", "$c"];

impl Cx {
    /// `Math` when that is Java's and nothing of the program.
    fn from_java<'a>(&mut self, obj: &'a ast::Expr) -> Option<&'a str> {
        let EK::Name(n) = &obj.kind else { return None };
        let known = ["Math", "String", "Arrays", "Objects", "Collections", "System", "Thread", "List", "Set", "Map"];
        let hit = known.contains(&n.as_str()) || type_name(n).is_some();
        (hit && self.lookup(n).is_none() && self.decl(n, obj.span).is_none()).then_some(n)
    }

    /// Work out one of the texts above.
    fn spell(&mut self, src: &str, recv: Option<HExpr>, args: &[ast::Arg], exp: &Exp, span: Span) -> HExpr {
        let mut frame: Vec<(&'static str, ast::Expr)> = HOLES.iter().zip(args).map(|(h, a)| (*h, ast::Expr { span: a.expr.span, kind: EK::Inlined(Box::new(a.expr.clone())) })).collect();
        if let Some(r) = recv {
            self.lowered.push(Some(r));
            frame.push(("$recv", ast::Expr { kind: EK::Lowered(self.lowered.len() - 1), span }));
        }
        let src = if src.starts_with('{') { src.to_string() } else { format!("{{ {src} }}") };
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
            ("List", "of" | "copyOf") | ("Arrays", "asList") | ("Set", "of") => {
                // `List.of(other)` would be a list with a list in it, as in Java.
                let list = ex(EK::List(items()));
                if on == "Set" {
                    ex(EK::Call { callee: Box::new(ex(EK::Field { obj: Box::new(list), name: ast::Name { s: "toSet".into(), span }, safe: false })), targs: vec![], args: vec![] })
                } else {
                    list
                }
            }
            ("Map", "of") if args.len() % 2 == 0 => ex(EK::Map(items().chunks(2).map(|c| (c[0].clone(), c[1].clone())).collect())),
            ("String", "format") if !args.is_empty() => return Some(self.java_format(args, span)),
            (on, n) => {
                let src = static_fn(on, n, args.len())?;
                return Some(self.spell(src, None, args, exp, span));
            }
        };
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
        let at = matches!((ty, name.s.as_str(), args), (Ty::List(t), "remove", [ast::Arg { expr: ast::Expr { kind: EK::Int(_), .. }, .. }]) if !matches!(self.shallow(t), Ty::Int | Ty::Float | Ty::Var(_)));
        if let (Ty::List(_), "stream", []) = (ty, name.s.as_str(), args) {
            return Ok(recv);
        }
        if let (Ty::Str, "formatted", HK::Str(s)) = (ty, name.s.as_str(), &recv.kind) {
            let text = arg(ast::Expr { kind: EK::Str(s.clone()), span: recv.span }, Mode::Read);
            let all: Vec<ast::Arg> = std::iter::once(text).chain(args.iter().cloned()).collect();
            return Ok(self.java_format(&all, span));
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
            Some(src) if args.iter().all(|a| a.name.is_none()) => Ok(self.spell(src, Some(recv), args, exp, span)),
            _ => Err(recv),
        }
    }

    /// `new ArrayList<>(other)` is a copy, and `new HashSet<>(list)` a set.
    pub fn java_copy(&mut self, n: &str, a: &ast::Arg, exp: &Exp, span: Span) -> Option<HExpr> {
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
                        'd' => ("val x: Int = $a; ", "x.toString()".to_string()),
                        'x' => ("val x: Int = $a; ", "x.toString(16)".into()),
                        'f' => ("val x: Float = $a; ", format!("x.format({})", places.unwrap_or(6))),
                        _ => ("", "$a.toString()".into()),
                    };
                    let src = match (width, flags.contains('-'), flags.contains('0')) {
                        (None, ..) => format!("{{ {first}{text} }}"),
                        (Some(w), true, _) => format!("{{ {first}val t = {text}; t.padEnd({w}) }}"),
                        (Some(w), _, true) => format!("{{ {first}val t = {text}; if (t.startsWith(\"-\")) \"-\" + t.drop(1).padStart({}, \"0\") else t.padStart({w}, \"0\") }}", w.max(1) - 1),
                        (Some(w), ..) => format!("{{ {first}val t = {text}; t.padStart({w}) }}"),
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

pub fn arg(expr: ast::Expr, mode: Mode) -> ast::Arg {
    ast::Arg { name: None, mode, span: expr.span, expr }
}
