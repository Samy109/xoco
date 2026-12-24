//! Source files, spans and Rust-style error rendering.
use std::io::IsTerminal;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub file: u16,
    pub lo: u32,
    pub hi: u32,
}

impl Span {
    pub fn to(self, o: Span) -> Span {
        Span { file: self.file, lo: self.lo.min(o.lo), hi: self.hi.max(o.hi) }
    }
}

pub struct SourceFile {
    pub name: String,
    pub text: String,
}

impl SourceFile {
    /// 1-based line and column, plus the text of that line.
    pub fn locate(&self, pos: u32) -> (usize, usize, &str) {
        let pos = (pos as usize).min(self.text.len());
        let start = self.text[..pos].rfind('\n').map_or(0, |i| i + 1);
        let line = self.text[..start].matches('\n').count() + 1;
        let end = self.text[start..].find('\n').map_or(self.text.len(), |i| start + i);
        let col = self.text[start..pos].chars().count() + 1;
        (line, col, self.text[start..end].trim_end_matches('\r'))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug)]
pub struct Diag {
    pub sev: Severity,
    pub code: &'static str,
    pub msg: String,
    pub span: Span,
    pub label: String,
    pub notes: Vec<(Span, String)>,
    pub help: Option<String>,
}

impl Diag {
    pub fn error(code: &'static str, span: Span, msg: impl Into<String>) -> Diag {
        Diag { sev: Severity::Error, code, msg: msg.into(), span, label: String::new(), notes: vec![], help: None }
    }
    pub fn warning(code: &'static str, span: Span, msg: impl Into<String>) -> Diag {
        Diag { sev: Severity::Warning, ..Diag::error(code, span, msg) }
    }
    pub fn label(mut self, s: impl Into<String>) -> Diag {
        self.label = s.into();
        self
    }
    pub fn note(mut self, span: Span, s: impl Into<String>) -> Diag {
        self.notes.push((span, s.into()));
        self
    }
    pub fn help(mut self, s: impl Into<String>) -> Diag {
        self.help = Some(s.into());
        self
    }

    pub fn render(&self, files: &[SourceFile]) -> String {
        let color = std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        let paint = |s: &str, c: &str| if color { format!("\x1b[{c}m{s}\x1b[0m") } else { s.to_string() };
        let (word, tone) = match self.sev {
            Severity::Error => ("error", "1;31"),
            Severity::Warning => ("warning", "1;33"),
        };
        let mut out = format!("{}: {}\n", paint(&format!("{word}[{}]", self.code), tone), paint(&self.msg, "1"));
        let mut spots = vec![(self.span, self.label.clone(), '^', tone)];
        spots.extend(self.notes.iter().map(|(s, m)| (*s, m.clone(), '-', "1;34")));
        let width = spots
            .iter()
            .map(|(s, ..)| files[s.file as usize].locate(s.lo).0.to_string().len())
            .max()
            .unwrap();
        let bar = paint("|", "1;34");
        for (i, (span, label, mark, tone)) in spots.iter().enumerate() {
            let f = &files[span.file as usize];
            let (line, col, text) = f.locate(span.lo);
            let arrow = if i == 0 { "-->" } else { ":::" };
            out += &format!("{:width$}{} {}:{line}:{col}\n", "", paint(arrow, "1;34"), f.name);
            out += &format!("{:width$} {bar}\n", "");
            let shown = text.replace('\t', " ");
            out += &format!("{} {bar} {shown}\n", paint(&format!("{line:width$}"), "1;34"));
            let room = shown.chars().count() + 1 - (col - 1).min(shown.chars().count());
            let len = f.text.get(span.lo as usize..span.hi as usize).map_or(1, |s| s.chars().count()).clamp(1, room.max(1));
            let under = format!("{} {label}", mark.to_string().repeat(len));
            out += &format!("{:width$} {bar} {}{}\n", "", " ".repeat(col - 1), paint(under.trim_end(), tone));
        }
        if let Some(h) = &self.help {
            out += &format!("{:width$} {} {h}\n", "", paint("= help:", "1;36"));
        }
        out
    }
}

/// Closest name by edit distance, for "did you mean".
pub fn suggest<'a>(name: &str, options: impl Iterator<Item = &'a str>) -> Option<String> {
    let dist = |a: &str, b: &str| {
        let b: Vec<char> = b.chars().collect();
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.chars().enumerate() {
            let mut diag = row[0];
            row[0] = i + 1;
            for j in 0..b.len() {
                let cost = if ca.eq_ignore_ascii_case(&b[j]) { diag } else { diag + 1 };
                diag = row[j + 1];
                row[j + 1] = cost.min(row[j] + 1).min(diag + 1);
            }
        }
        row[b.len()]
    };
    options
        .filter(|o| !o.starts_with('$'))
        .map(|o| (dist(name, o), o))
        .filter(|(d, o)| *d <= (name.len().max(o.len()) / 3).max(1) && *d < name.len())
        .min()
        .map(|(_, o)| o.to_string())
}
