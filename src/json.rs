//! Reading JSON, as `cargo` and `rustdoc` write it.
use std::collections::HashMap;
use std::ops::Index;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Json>),
    Map(HashMap<String, Json>),
}

static NONE: Json = Json::Null;

impl Index<&str> for Json {
    type Output = Json;
    fn index(&self, k: &str) -> &Json {
        if let Json::Map(m) = self { m.get(k).unwrap_or(&NONE) } else { &NONE }
    }
}

impl Json {
    pub fn str(&self) -> &str {
        if let Json::Str(s) = self { s } else { "" }
    }
    pub fn list(&self) -> &[Json] {
        if let Json::List(l) = self { l } else { &[] }
    }
    pub fn is(&self) -> bool {
        *self == Json::Bool(true)
    }
    pub fn some(&self) -> Option<&Json> {
        (*self != Json::Null).then_some(self)
    }
    /// The one entry of `{ "kind": ... }`.
    pub fn only(&self) -> (&str, &Json) {
        match self {
            Json::Map(m) if m.len() == 1 => m.iter().next().map(|(k, v)| (k.as_str(), v)).unwrap(),
            Json::Str(s) => (s, &NONE),
            _ => ("", &NONE),
        }
    }
    /// A number or a text as text, for ids.
    pub fn id(&self) -> String {
        match self {
            Json::Num(n) => format!("{n}"),
            Json::Str(s) => s.clone(),
            _ => String::new(),
        }
    }
}

pub fn parse(s: &str) -> Option<Json> {
    let mut r = Reader { s: s.as_bytes(), at: 0, deep: 0 };
    let v = r.value()?;
    r.gap();
    (r.at == r.s.len()).then_some(v)
}

struct Reader<'a> {
    s: &'a [u8],
    at: usize,
    deep: usize,
}

impl Reader<'_> {
    fn gap(&mut self) {
        while self.s.get(self.at).is_some_and(|c| c.is_ascii_whitespace()) {
            self.at += 1;
        }
    }
    fn eat(&mut self, c: u8) -> Option<()> {
        self.gap();
        (self.s.get(self.at) == Some(&c)).then(|| self.at += 1)
    }
    fn word(&mut self, w: &str, v: Json) -> Option<Json> {
        self.s[self.at..].starts_with(w.as_bytes()).then(|| {
            self.at += w.len();
            v
        })
    }
    fn value(&mut self) -> Option<Json> {
        self.gap();
        self.deep += 1;
        if self.deep > 500 {
            return None;
        }
        let v = match self.s.get(self.at)? {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'"' => self.text().map(Json::Str),
            b'[' => {
                self.at += 1;
                let mut v = vec![];
                if self.eat(b']').is_none() {
                    loop {
                        v.push(self.value()?);
                        if self.eat(b',').is_none() {
                            self.eat(b']')?;
                            break;
                        }
                    }
                }
                Some(Json::List(v))
            }
            b'{' => {
                self.at += 1;
                let mut m = HashMap::new();
                if self.eat(b'}').is_none() {
                    loop {
                        self.gap();
                        let k = self.text()?;
                        self.eat(b':')?;
                        m.insert(k, self.value()?);
                        if self.eat(b',').is_none() {
                            self.eat(b'}')?;
                            break;
                        }
                    }
                }
                Some(Json::Map(m))
            }
            _ => {
                let from = self.at;
                while self.s.get(self.at).is_some_and(|c| b"+-.eE0123456789".contains(c)) {
                    self.at += 1;
                }
                std::str::from_utf8(&self.s[from..self.at]).ok()?.parse().ok().map(Json::Num)
            }
        };
        self.deep -= 1;
        v
    }
    fn text(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut out = vec![];
        loop {
            let c = *self.s.get(self.at)?;
            self.at += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let c = *self.s.get(self.at)?;
                    self.at += 1;
                    match c {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let mut n = self.hex()?;
                            if (0xd800..0xdc00).contains(&n) && self.s[self.at..].starts_with(b"\\u") {
                                self.at += 2;
                                n = 0x10000 + ((n - 0xd800) << 10) + self.hex()?.wrapping_sub(0xdc00) % 0x400;
                            }
                            out.extend(char::from_u32(n).unwrap_or('\u{fffd}').to_string().bytes());
                        }
                        c => out.push(c),
                    }
                }
                c => out.push(c),
            }
        }
    }
    fn hex(&mut self) -> Option<u32> {
        let h = std::str::from_utf8(self.s.get(self.at..self.at + 4)?).ok()?;
        self.at += 4;
        u32::from_str_radix(h, 16).ok()
    }
}

#[test]
fn reads_json() {
    let j = parse(r#" {"a": [1, -2.5e1, "x\n\u00e9\ud83d\ude00\"", null, true], "b": {}} "#).unwrap();
    assert_eq!(j["a"].list()[1], Json::Num(-25.0));
    assert_eq!(j["a"].list()[2].str(), "x\né😀\"");
    assert_eq!(j["b"]["nothing"].str(), "");
    assert!(parse("[1,").is_none() && parse("{\"a\"}").is_none() && parse(&"[".repeat(9999)).is_none());
}
