//! Reading and writing the user's Sieve script (RFC 5228) as filters and an automatic reply.
//!
//! The script uses Roundcube's layout — each rule starts with a `# rule:[Name]` comment, a
//! disabled rule is `if false # <its test>`, the automatic reply is the rule holding a
//! `vacation` action — so filters made here and in Roundcube's managesieve plugin are the
//! same filters (`fixtures/roundcube.sieve` is a script Roundcube wrote). Anything the
//! editor can't represent is kept word for word as a `raw` filter: saving never loses a
//! rule some other program wrote.

use std::collections::BTreeSet;

use crate::{
    error::{AppError, AppResult},
    imap::utf7,
    types::{Filter, FilterAction, FilterMatch, FilterRule, Filters, RuleField, RuleOp, Vacation},
};

/// Roundcube's name for the automatic-reply rule.
pub const VACATION_RULE: &str = "Out of Office";
const MAX_FILTERS: usize = 200;
const MAX_RULES: usize = 20;
const MAX_ACTIONS: usize = 10;

// ---- Tokens ------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    /// `:contains` → "contains"
    Tag(String),
    Str(String),
    /// "100K"
    Num(String),
    LBracket,
    RBracket,
    LParen,
    RParen,
    Comma,
    LBrace,
    RBrace,
    Semi,
}

/// Tokens with the byte range each came from.
fn tokenize(src: &str) -> Option<Vec<(Tok, std::ops::Range<usize>)>> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = src[i + 2..].find("*/")?;
                i += 2 + end + 2;
            }
            b'[' | b']' | b'(' | b')' | b',' | b'{' | b'}' | b';' => {
                i += 1;
                out.push((
                    match c {
                        b'[' => Tok::LBracket,
                        b']' => Tok::RBracket,
                        b'(' => Tok::LParen,
                        b')' => Tok::RParen,
                        b',' => Tok::Comma,
                        b'{' => Tok::LBrace,
                        b'}' => Tok::RBrace,
                        _ => Tok::Semi,
                    },
                    start..i,
                ));
            }
            b'"' => {
                i += 1;
                let mut s = String::new();
                loop {
                    let ch = src[i..].chars().next()?;
                    i += ch.len_utf8();
                    match ch {
                        '"' => break,
                        '\\' => {
                            let next = src[i..].chars().next()?;
                            i += next.len_utf8();
                            s.push(next);
                        }
                        _ => s.push(ch),
                    }
                }
                // Sieve strings use CRLF; the UI uses \n.
                out.push((Tok::Str(s.replace("\r\n", "\n")), start..i));
            }
            b':' => {
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                out.push((Tok::Tag(src[start + 1..i].to_ascii_lowercase()), start..i));
            }
            b'0'..=b'9' => {
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                if i < b.len() && matches!(b[i].to_ascii_uppercase(), b'K' | b'M' | b'G') {
                    i += 1;
                }
                out.push((Tok::Num(src[start..i].to_ascii_uppercase()), start..i));
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let word = src[start..i].to_ascii_lowercase();
                if word == "text" && b.get(i) == Some(&b':') {
                    // Multi-line string: rest of the line is ignored, then lines up to ".".
                    let nl = src[i..].find('\n')?;
                    i += nl + 1;
                    let mut lines = Vec::new();
                    loop {
                        let end = src[i..].find('\n').map_or(src.len(), |n| i + n);
                        let line = src[i..end].trim_end_matches('\r');
                        i = (end + 1).min(src.len());
                        if line == "." {
                            break;
                        }
                        if end >= src.len() {
                            return None; // unterminated
                        }
                        lines.push(
                            line.strip_prefix('.')
                                .filter(|l| l.starts_with('.'))
                                .unwrap_or(line),
                        );
                    }
                    out.push((Tok::Str(lines.join("\n")), start..i));
                } else {
                    out.push((Tok::Ident(word), start..i));
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

// ---- Parsing -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Test {
    True,
    False,
    AllOf(Vec<Test>),
    AnyOf(Vec<Test>),
    Not(Box<Test>),
    /// `header`/`address` with a match type, header names and keys.
    Header {
        op: String,
        names: Vec<String>,
        keys: Vec<String>,
    },
    Body {
        op: String,
        keys: Vec<String>,
    },
    Size {
        over: bool,
        value: String,
    },
    CurrentDate {
        zone: Option<String>,
        rel: String,
        value: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Command {
    name: String,
    tags: Vec<(String, Option<Tok>)>,
    args: Vec<Vec<String>>,
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn new(toks: Vec<Tok>) -> Self {
        Self { toks, pos: 0 }
    }
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }
    fn eat(&mut self, t: &Tok) -> Option<()> {
        (self.next()? == *t).then_some(())
    }
    fn done(&self) -> bool {
        self.pos >= self.toks.len()
    }

    /// A string or a string list.
    fn strings(&mut self) -> Option<Vec<String>> {
        match self.next()? {
            Tok::Str(s) => Some(vec![s]),
            Tok::LBracket => {
                let mut out = Vec::new();
                loop {
                    match self.next()? {
                        Tok::Str(s) => out.push(s),
                        _ => return None,
                    }
                    match self.next()? {
                        Tok::Comma => continue,
                        Tok::RBracket => return Some(out),
                        _ => return None,
                    }
                }
            }
            _ => None,
        }
    }

    fn test(&mut self) -> Option<Test> {
        let Tok::Ident(name) = self.next()? else {
            return None;
        };
        match name.as_str() {
            "true" => Some(Test::True),
            "false" => Some(Test::False),
            "not" => Some(Test::Not(Box::new(self.test()?))),
            "allof" | "anyof" => {
                self.eat(&Tok::LParen)?;
                let mut tests = vec![self.test()?];
                while self.peek() == Some(&Tok::Comma) {
                    self.pos += 1;
                    tests.push(self.test()?);
                }
                self.eat(&Tok::RParen)?;
                Some(if name == "allof" {
                    Test::AllOf(tests)
                } else {
                    Test::AnyOf(tests)
                })
            }
            "header" | "address" => {
                let mut op = None;
                while let Some(Tok::Tag(t)) = self.peek().cloned() {
                    self.pos += 1;
                    match t.as_str() {
                        "contains" | "is" => op = Some(t),
                        // Only the default comparator and the whole address keep the meaning
                        // the editor shows.
                        "comparator" => {
                            if self.strings()? != ["i;ascii-casemap"] {
                                return None;
                            }
                        }
                        "all" => {}
                        _ => return None,
                    }
                }
                let names = self.strings()?;
                let keys = self.strings()?;
                Some(Test::Header {
                    op: op.unwrap_or_else(|| "is".into()),
                    names: names.iter().map(|n| n.to_ascii_lowercase()).collect(),
                    keys,
                })
            }
            "body" => {
                let mut op = None;
                while let Some(Tok::Tag(t)) = self.peek().cloned() {
                    self.pos += 1;
                    match t.as_str() {
                        "contains" | "is" => op = Some(t),
                        "text" => {}
                        _ => return None,
                    }
                }
                Some(Test::Body {
                    op: op.unwrap_or_else(|| "is".into()),
                    keys: self.strings()?,
                })
            }
            "size" => {
                let over = match self.next()? {
                    Tok::Tag(t) if t == "over" => true,
                    Tok::Tag(t) if t == "under" => false,
                    _ => return None,
                };
                let Tok::Num(value) = self.next()? else {
                    return None;
                };
                Some(Test::Size { over, value })
            }
            "currentdate" => {
                let (mut zone, mut rel) = (None, None);
                while let Some(Tok::Tag(t)) = self.peek().cloned() {
                    self.pos += 1;
                    match t.as_str() {
                        "zone" => zone = Some(self.strings()?.pop()?),
                        "value" => rel = Some(self.strings()?.pop()?),
                        _ => return None,
                    }
                }
                if self.strings()? != ["date"] {
                    return None;
                }
                let value = self.strings()?.pop()?;
                Some(Test::CurrentDate {
                    zone,
                    rel: rel?,
                    value,
                })
            }
            _ => None,
        }
    }

    fn command(&mut self) -> Option<Command> {
        let Tok::Ident(name) = self.next()? else {
            return None;
        };
        let mut c = Command {
            name,
            tags: vec![],
            args: vec![],
        };
        loop {
            match self.peek()? {
                Tok::Semi => {
                    self.pos += 1;
                    return Some(c);
                }
                Tok::Tag(t) => {
                    let t = t.clone();
                    self.pos += 1;
                    // Tags that take a value.
                    let v = match t.as_str() {
                        "days" | "subject" | "from" | "addresses" | "handle" | "seconds" => {
                            match self.peek()? {
                                Tok::Num(_) | Tok::Str(_) => self.next(),
                                Tok::LBracket => Some(Tok::Str(self.strings()?.join("\u{0}"))),
                                _ => return None,
                            }
                        }
                        _ => None,
                    };
                    c.tags.push((t, v));
                }
                Tok::Str(_) | Tok::LBracket => c.args.push(self.strings()?),
                _ => return None,
            }
        }
    }

    /// `if TEST { COMMANDS }` and nothing else.
    fn rule(&mut self) -> Option<(Test, Vec<Command>)> {
        if self.next()? != Tok::Ident("if".into()) {
            return None;
        }
        let test = self.test()?;
        self.eat(&Tok::LBrace)?;
        let mut cmds = Vec::new();
        while self.peek()? != &Tok::RBrace {
            cmds.push(self.command()?);
        }
        self.pos += 1;
        self.done().then_some((test, cmds))
    }
}

fn rule_of(t: &Test) -> Option<FilterRule> {
    let (negated, t) = match t {
        Test::Not(inner) => (true, inner.as_ref()),
        t => (false, t),
    };
    let op = |op: &str| match (op, negated) {
        ("contains", false) => Some(RuleOp::Contains),
        ("contains", true) => Some(RuleOp::NotContains),
        ("is", false) => Some(RuleOp::Is),
        ("is", true) => Some(RuleOp::NotIs),
        _ => None,
    };
    match t {
        Test::Header { op: o, names, keys } if keys.len() == 1 => {
            let mut n: Vec<&str> = names.iter().map(String::as_str).collect();
            n.sort_unstable();
            let field = match n.as_slice() {
                ["subject"] => RuleField::Subject,
                ["from"] => RuleField::From,
                ["to"] => RuleField::To,
                ["cc"] => RuleField::Cc,
                ["cc", "to"] => RuleField::Recipient,
                ["in-reply-to", "references"] => RuleField::Thread,
                _ => return None,
            };
            Some(FilterRule {
                field,
                op: op(o)?,
                value: keys[0].clone(),
            })
        }
        Test::Body { op: o, keys } if keys.len() == 1 => Some(FilterRule {
            field: RuleField::Body,
            op: op(o)?,
            value: keys[0].clone(),
        }),
        Test::Size { over, value } if !negated => Some(FilterRule {
            field: RuleField::Size,
            op: if *over { RuleOp::Over } else { RuleOp::Under },
            value: value.clone(),
        }),
        _ => None,
    }
}

fn actions_of(cmds: &[Command]) -> Option<Vec<FilterAction>> {
    let mut out = Vec::new();
    for c in cmds {
        let tag = |t: &str| c.tags.iter().any(|(n, _)| n == t);
        let only_tags =
            |allowed: &[&str]| c.tags.iter().all(|(n, _)| allowed.contains(&n.as_str()));
        let one = || match c.args.as_slice() {
            [a] if a.len() == 1 => Some(a[0].clone()),
            _ => None,
        };
        match c.name.as_str() {
            "fileinto" if only_tags(&["copy"]) => {
                let folder = utf7::encode(&one()?);
                out.push(if tag("copy") {
                    FilterAction::Copy { folder }
                } else {
                    FilterAction::Move { folder }
                });
            }
            "redirect" if only_tags(&["copy"]) => {
                let to = one()?;
                out.push(if tag("copy") {
                    FilterAction::ForwardCopy { to }
                } else {
                    FilterAction::Forward { to }
                });
            }
            "discard" if c.tags.is_empty() && c.args.is_empty() => out.push(FilterAction::Discard),
            "stop" if c.tags.is_empty() && c.args.is_empty() => out.push(FilterAction::Stop),
            "addflag" | "setflag" if c.tags.is_empty() => {
                let [flags] = c.args.as_slice() else {
                    return None;
                };
                for f in flags.iter().flat_map(|f| f.split_whitespace()) {
                    match f.to_ascii_lowercase().as_str() {
                        "\\seen" => out.push(FilterAction::MarkRead),
                        "\\flagged" => out.push(FilterAction::Star),
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
}

fn vacation_of(test: &Test, cmds: &[Command], enabled: bool) -> Option<Vacation> {
    let [c] = cmds else { return None };
    if c.name != "vacation" {
        return None;
    }
    let mut v = Vacation {
        enabled,
        ..Default::default()
    };
    for (tag, val) in &c.tags {
        match (tag.as_str(), val) {
            ("days", Some(Tok::Num(n))) => v.days = Some(n.parse().ok()?),
            ("subject", Some(Tok::Str(s))) => v.subject = s.clone(),
            ("addresses", Some(Tok::Str(s))) => {
                v.addresses = s.split('\u{0}').map(str::to_owned).collect()
            }
            _ => return None,
        }
    }
    let [reason] = c.args.as_slice() else {
        return None;
    };
    v.body = reason.first()?.clone();
    let dates: Vec<&Test> = match test {
        Test::True => vec![],
        Test::AllOf(ts) => ts.iter().collect(),
        t @ Test::CurrentDate { .. } => vec![t],
        _ => return None,
    };
    for d in dates {
        let Test::CurrentDate { zone, rel, value } = d else {
            return None;
        };
        if zone.is_some() {
            v.zone = zone.clone();
        }
        match rel.as_str() {
            "ge" => v.start = Some(value.clone()),
            "le" => v.end = Some(value.clone()),
            _ => return None,
        }
    }
    Some(v)
}

/// The parts of a script needed to save it again: what `Filters` shows, plus the
/// extensions it already requires (raw rules may depend on them).
#[derive(Debug, Default)]
pub struct Parsed {
    pub filters: Filters,
    pub requires: BTreeSet<String>,
}

/// One `# rule:[Name]` block: (name, text after the marker line).
fn blocks(script: &str) -> (String, Vec<(String, String)>) {
    let mut prelude = String::new();
    let mut out: Vec<(String, String)> = Vec::new();
    for line in script.split_inclusive('\n') {
        let t = line.trim_end();
        if let Some(name) = t.strip_prefix("# rule:[").and_then(|r| r.strip_suffix(']')) {
            out.push((name.to_owned(), String::new()));
        } else if let Some((_, body)) = out.last_mut() {
            body.push_str(line);
        } else {
            prelude.push_str(line);
        }
    }
    (prelude, out)
}

pub fn parse(script: &str) -> Parsed {
    let script = script.replace("\r\n", "\n");
    let (prelude, blocks) = blocks(&script);
    let mut p = Parsed::default();

    // The prelude should be just `require` lines; anything else becomes a raw rule.
    let mut leftover = String::new();
    match tokenize(&prelude) {
        Some(toks) => {
            let mut last = 0;
            let mut i = 0;
            while i < toks.len() {
                if toks[i].0 == Tok::Ident("require".into()) {
                    let mut ps = Parser::new(toks[i + 1..].iter().map(|t| t.0.clone()).collect());
                    if let Some(names) = ps.strings()
                        && ps.next() == Some(Tok::Semi)
                    {
                        leftover.push_str(&prelude[last..toks[i].1.start]);
                        p.requires.extend(names);
                        i += 1 + ps.pos;
                        last = toks[i - 1].1.end;
                        continue;
                    }
                }
                i += 1;
            }
            leftover.push_str(&prelude[last..]);
        }
        None => leftover = prelude.clone(),
    }
    // Comments alone are nothing worth keeping.
    let meaningful = tokenize(&leftover).is_none_or(|t| !t.is_empty());
    if meaningful {
        p.filters
            .filters
            .push(raw("Rules from another program", &leftover));
    }

    let mut have_vacation = false;
    for (name, body) in blocks {
        // Disabled: `if false # <test>` — the real test is in the comment.
        let (enabled, text) = match body.trim_start().strip_prefix("if false #") {
            Some(rest) => (false, format!("if {rest}")),
            None => (true, body.clone()),
        };
        let parsed = tokenize(&text)
            .map(|t| t.into_iter().map(|(t, _)| t).collect())
            .and_then(|t| Parser::new(t).rule());
        let Some((test, cmds)) = parsed else {
            p.filters.filters.push(raw(&name, &body));
            continue;
        };
        if !have_vacation && let Some(v) = vacation_of(&test, &cmds, enabled) {
            have_vacation = true;
            p.filters.vacation = v;
            continue;
        }
        let (matching, tests) = match &test {
            Test::True => (FilterMatch::Always, vec![]),
            Test::AllOf(ts) => (FilterMatch::All, ts.clone()),
            Test::AnyOf(ts) => (FilterMatch::Any, ts.clone()),
            t => (FilterMatch::All, vec![t.clone()]),
        };
        let rules: Option<Vec<FilterRule>> = tests.iter().map(rule_of).collect();
        match (rules, actions_of(&cmds)) {
            (Some(rules), Some(actions)) => p.filters.filters.push(Filter {
                name,
                enabled,
                matching,
                rules,
                actions,
                raw: None,
            }),
            _ => p.filters.filters.push(raw(&name, &body)),
        }
    }
    p
}

fn raw(name: &str, text: &str) -> Filter {
    Filter {
        name: name.to_owned(),
        enabled: !text.trim_start().starts_with("if false"),
        matching: FilterMatch::All,
        rules: vec![],
        actions: vec![],
        raw: Some(text.trim().to_owned()),
    }
}

// ---- Writing -----------------------------------------------------------------------------

fn quote(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
    )
}

fn list(items: &[&str]) -> String {
    match items {
        [one] => quote(one),
        _ => format!(
            "[{}]",
            items.iter().map(|s| quote(s)).collect::<Vec<_>>().join(",")
        ),
    }
}

fn test_text(r: &FilterRule, req: &mut BTreeSet<String>) -> String {
    let (not, op) = match r.op {
        RuleOp::Contains => ("", "contains"),
        RuleOp::NotContains => ("not ", "contains"),
        RuleOp::Is => ("", "is"),
        RuleOp::NotIs => ("not ", "is"),
        RuleOp::Over => return format!("size :over {}", r.value),
        RuleOp::Under => return format!("size :under {}", r.value),
    };
    // "is" on an address field compares the address itself (a From header is usually
    // "Name <addr>", which `header :is` would never equal).
    let address_is = matches!(
        r.field,
        RuleField::From | RuleField::To | RuleField::Cc | RuleField::Recipient
    ) && op == "is";
    let names: &[&str] = match r.field {
        RuleField::Thread => &["references", "in-reply-to"],
        RuleField::Subject => &["subject"],
        RuleField::From => &["from"],
        RuleField::To => &["to"],
        RuleField::Cc => &["cc"],
        RuleField::Recipient => &["to", "cc"],
        RuleField::Body => {
            req.insert("body".into());
            return format!("{not}body :text :{op} {}", quote(&r.value));
        }
        RuleField::Size => unreachable!("validated: size takes over/under"),
    };
    let test = if address_is { "address" } else { "header" };
    format!("{not}{test} :{op} {} {}", list(names), quote(&r.value))
}

fn block(name: &str, enabled: bool, test: &str, cmds: &[String]) -> String {
    let head = if enabled {
        format!("if {test}")
    } else {
        format!("if false # {test}")
    };
    let body: String = cmds.iter().map(|c| format!("\t{c};\r\n")).collect();
    format!("# rule:[{name}]\r\n{head}\r\n{{\r\n{body}}}\r\n")
}

fn filter_text(f: &Filter, req: &mut BTreeSet<String>) -> String {
    if let Some(raw) = &f.raw {
        return format!(
            "# rule:[{}]\r\n{}\r\n",
            f.name,
            raw.replace("\r\n", "\n").replace('\n', "\r\n")
        );
    }
    let tests: Vec<String> = f.rules.iter().map(|r| test_text(r, req)).collect();
    let test = match f.matching {
        FilterMatch::Always => "true".to_owned(),
        FilterMatch::All => format!("allof ({})", tests.join(", ")),
        FilterMatch::Any => format!("anyof ({})", tests.join(", ")),
    };
    // Flags first: `fileinto` and `redirect` take the flags set *before* them (RFC 5232),
    // so "move + mark read" must mark first. `stop` last, or what follows it never runs.
    let rank = |a: &FilterAction| match a {
        FilterAction::MarkRead | FilterAction::Star => 0,
        FilterAction::Stop => 2,
        _ => 1,
    };
    let mut actions: Vec<&FilterAction> = f.actions.iter().collect();
    actions.sort_by_key(|a| rank(a));
    let cmds: Vec<String> = actions
        .into_iter()
        .map(|a| match a {
            FilterAction::Move { folder } => {
                req.insert("fileinto".into());
                format!("fileinto {}", quote(&utf7::decode(folder)))
            }
            FilterAction::Copy { folder } => {
                req.extend(["fileinto".into(), "copy".into()]);
                format!("fileinto :copy {}", quote(&utf7::decode(folder)))
            }
            FilterAction::Forward { to } => format!("redirect {}", quote(to)),
            FilterAction::ForwardCopy { to } => {
                req.insert("copy".into());
                format!("redirect :copy {}", quote(to))
            }
            FilterAction::Discard => "discard".into(),
            FilterAction::MarkRead => {
                req.insert("imap4flags".into());
                "addflag \"\\\\Seen\"".into()
            }
            FilterAction::Star => {
                req.insert("imap4flags".into());
                "addflag \"\\\\Flagged\"".into()
            }
            FilterAction::Stop => "stop".into(),
        })
        .collect();
    block(&f.name, f.enabled, &test, &cmds)
}

fn vacation_text(v: &Vacation, req: &mut BTreeSet<String>) -> String {
    req.insert("vacation".into());
    let zone = v
        .zone
        .as_deref()
        .map(|z| format!(":zone {} ", quote(z)))
        .unwrap_or_default();
    let mut dates = Vec::new();
    for (rel, d) in [("ge", &v.start), ("le", &v.end)] {
        if let Some(d) = d {
            dates.push(format!(
                "currentdate {zone}:value {} \"date\" {}",
                quote(rel),
                quote(d)
            ));
        }
    }
    let test = if dates.is_empty() {
        "true".to_owned()
    } else {
        req.extend(["date".into(), "relational".into()]);
        format!("allof ({})", dates.join(", "))
    };
    let mut cmd = "vacation".to_owned();
    if let Some(d) = v.days {
        cmd.push_str(&format!(" :days {d}"));
    }
    if !v.subject.is_empty() {
        cmd.push_str(&format!(" :subject {}", quote(&v.subject)));
    }
    if !v.addresses.is_empty() {
        let a: Vec<&str> = v.addresses.iter().map(String::as_str).collect();
        cmd.push_str(&format!(
            " :addresses [{}]",
            a.iter().map(|s| quote(s)).collect::<Vec<_>>().join(",")
        ));
    }
    cmd.push_str(&format!(" {}", quote(&v.body)));
    block(VACATION_RULE, v.enabled, &test, &[cmd])
}

/// The script for `f`. `requires` are the extensions the current script already declares:
/// kept while any raw rule (which may use them) remains.
pub fn generate(f: &Filters, requires: &BTreeSet<String>) -> String {
    let mut req = BTreeSet::new();
    let mut body = String::new();
    let v = &f.vacation;
    if v.enabled || !v.body.trim().is_empty() || !v.subject.trim().is_empty() {
        body.push_str(&vacation_text(v, &mut req));
    }
    for filter in &f.filters {
        body.push_str(&filter_text(filter, &mut req));
    }
    if f.filters.iter().any(|x| x.raw.is_some()) {
        req.extend(requires.iter().cloned());
    }
    let head = if req.is_empty() {
        String::new()
    } else {
        let r: Vec<&str> = req.iter().map(String::as_str).collect();
        format!(
            "require [{}];\r\n",
            r.iter().map(|s| quote(s)).collect::<Vec<_>>().join(",")
        )
    };
    format!("{head}{body}")
}

// ---- Validation --------------------------------------------------------------------------

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

fn line(s: &str, what: &str, max: usize) -> AppResult<()> {
    if s.chars().count() > max || s.chars().any(|c| c.is_control()) {
        return Err(bad(format!("{what} is too long or has invalid characters")));
    }
    Ok(())
}

fn address(s: &str) -> AppResult<()> {
    use std::str::FromStr;
    lettre::Address::from_str(s.trim())
        .map(|_| ())
        .map_err(|_| bad(format!("“{s}” is not an email address")))
}

fn date(s: &str) -> AppResult<()> {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map(|_| ())
        .map_err(|_| bad("dates are YYYY-MM-DD"))
}

/// Checks (and tidies) what the client sent before it becomes a script.
pub fn validate(f: &mut Filters) -> AppResult<()> {
    if f.filters.len() > MAX_FILTERS {
        return Err(bad("too many filters"));
    }
    for x in &mut f.filters {
        x.name = x.name.trim().to_owned();
        if x.name.is_empty() {
            return Err(bad("every filter needs a name"));
        }
        line(&x.name, "a filter name", 100)?;
        if x.name.contains(']') || x.name == VACATION_RULE {
            return Err(bad(format!("“{}” can't be used as a filter name", x.name)));
        }
        if let Some(raw) = &x.raw {
            if raw.len() > 64 * 1024 {
                return Err(bad("a filter is too long"));
            }
            continue;
        }
        let rules_ok = match x.matching {
            FilterMatch::Always => x.rules.is_empty(),
            _ => (1..=MAX_RULES).contains(&x.rules.len()),
        };
        if !rules_ok {
            return Err(bad(format!(
                "“{}” needs between 1 and {MAX_RULES} conditions",
                x.name
            )));
        }
        for r in &mut x.rules {
            r.value = r.value.trim().to_owned();
            let size = r.field == RuleField::Size;
            if size != matches!(r.op, RuleOp::Over | RuleOp::Under) {
                return Err(bad("size is compared with “over” or “under”"));
            }
            if size {
                r.value = r.value.to_ascii_uppercase().replace(' ', "");
                let digits = r.value.trim_end_matches(['K', 'M', 'G']);
                if digits.is_empty()
                    || digits.len() > 9
                    || !digits.bytes().all(|b| b.is_ascii_digit())
                    || r.value.len() > digits.len() + 1
                {
                    return Err(bad("sizes are a number, optionally with K, M or G"));
                }
            } else {
                if r.value.is_empty() {
                    return Err(bad(format!("a condition in “{}” is empty", x.name)));
                }
                line(&r.value, "a condition", 1000)?;
            }
        }
        if !(1..=MAX_ACTIONS).contains(&x.actions.len()) {
            return Err(bad(format!(
                "“{}” needs between 1 and {MAX_ACTIONS} actions",
                x.name
            )));
        }
        for a in &mut x.actions {
            match a {
                FilterAction::Move { folder } | FilterAction::Copy { folder } => {
                    if folder.is_empty() {
                        return Err(bad("choose a folder"));
                    }
                    line(folder, "a folder name", 1000)?;
                }
                FilterAction::Forward { to } | FilterAction::ForwardCopy { to } => {
                    *to = to.trim().to_owned();
                    address(to)?;
                }
                _ => {}
            }
        }
    }
    let v = &mut f.vacation;
    line(&v.subject, "the subject", 200)?;
    if v.body.len() > 10_000 || v.body.contains('\0') {
        return Err(bad("the reply is too long"));
    }
    if v.enabled && v.body.trim().is_empty() {
        return Err(bad("write the automatic reply before turning it on"));
    }
    for d in [&mut v.start, &mut v.end] {
        if d.as_deref().is_some_and(|s| s.trim().is_empty()) {
            *d = None;
        }
        if let Some(d) = d {
            date(d)?;
        }
    }
    if let (Some(s), Some(e)) = (&v.start, &v.end)
        && e < s
    {
        return Err(bad("the last day is before the first"));
    }
    if let Some(z) = &v.zone {
        let ok = z.len() == 5
            && (z.starts_with('+') || z.starts_with('-'))
            && z[1..].bytes().all(|b| b.is_ascii_digit());
        if !ok {
            return Err(bad("invalid time zone"));
        }
    }
    if v.days.is_some_and(|d| !(1..=365).contains(&d)) {
        return Err(bad("reply at most once every 1 to 365 days"));
    }
    if v.addresses.len() > 20 {
        return Err(bad("too many addresses"));
    }
    for a in &v.addresses {
        address(a)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RC: &str = include_str!("fixtures/roundcube.sieve");

    #[test]
    fn reads_what_roundcube_wrote() {
        let p = parse(RC);
        let f = &p.filters;
        assert_eq!(f.vacation.subject, "Away");
        assert_eq!(f.vacation.body, "I am away until Monday.");
        assert_eq!(f.vacation.days, Some(3));
        assert_eq!(f.vacation.start.as_deref(), Some("2026-12-20"));
        assert_eq!(f.vacation.end.as_deref(), Some("2027-01-03"));
        assert_eq!(f.vacation.zone.as_deref(), Some("+0800"));
        assert!(f.vacation.enabled);
        assert_eq!(f.filters.len(), 2);
        assert_eq!(f.filters[0].name, "Forwarding");
        assert_eq!(f.filters[0].matching, FilterMatch::Always);
        assert_eq!(
            f.filters[0].actions,
            vec![FilterAction::ForwardCopy {
                to: "copy@example.test".into()
            }]
        );
        let z = &f.filters[1];
        assert_eq!(z.name, "Zebra to Archive");
        assert!(!z.enabled);
        assert_eq!(
            z.rules,
            vec![FilterRule {
                field: RuleField::Subject,
                op: RuleOp::Contains,
                value: "zebra".into()
            }]
        );
        assert_eq!(
            z.actions,
            vec![FilterAction::Move {
                folder: "Archive".into()
            }]
        );
        assert!(p.requires.contains("vacation"));
    }

    #[test]
    fn round_trips() {
        let p = parse(RC);
        let again = parse(&generate(&p.filters, &p.requires));
        assert_eq!(again.filters, p.filters);
    }

    #[test]
    fn writes_roundcube_layout() {
        let f = Filters {
            filters: vec![Filter {
                name: "News".into(),
                enabled: true,
                matching: FilterMatch::Any,
                rules: vec![
                    FilterRule {
                        field: RuleField::From,
                        op: RuleOp::Contains,
                        value: "news@".into(),
                    },
                    FilterRule {
                        field: RuleField::Size,
                        op: RuleOp::Over,
                        value: "2M".into(),
                    },
                ],
                actions: vec![
                    FilterAction::Move {
                        folder: utf7::encode("Общее"),
                    },
                    FilterAction::MarkRead,
                    FilterAction::Stop,
                ],
                raw: None,
            }],
            vacation: Vacation::default(),
        };
        let s = generate(&f, &BTreeSet::new());
        assert_eq!(
            s,
            "require [\"fileinto\",\"imap4flags\"];\r\n# rule:[News]\r\nif anyof (header :contains \"from\" \"news@\", size :over 2M)\r\n{\r\n\taddflag \"\\\\Seen\";\r\n\tfileinto \"Общее\";\r\n\tstop;\r\n}\r\n"
        );
        let mut back = parse(&s).filters;
        back.filters[0].actions.swap(0, 1); // written flags-first
        assert_eq!(back, f);
    }

    #[test]
    fn keeps_what_it_cannot_edit() {
        let script = "require [\"fileinto\",\"regex\"];\n# rule:[Regex]\nif header :regex \"subject\" \"^a+$\" { fileinto \"A\"; }\n# rule:[Plain]\nif header :is \"to\" \"x@y.z\" { discard; }\n";
        let p = parse(script);
        assert_eq!(p.filters.filters.len(), 2);
        let r = &p.filters.filters[0];
        assert_eq!(
            r.raw.as_deref(),
            Some("if header :regex \"subject\" \"^a+$\" { fileinto \"A\"; }")
        );
        assert!(p.filters.filters[1].raw.is_none());
        let out = generate(&p.filters, &p.requires);
        assert!(out.contains("\"regex\""), "{out}");
        assert!(out.contains(":regex \"subject\" \"^a+$\""));
        assert_eq!(parse(&out).filters, p.filters);
    }

    #[test]
    fn foreign_script_without_markers_is_kept() {
        let p = parse(
            "require \"fileinto\";\r\nif header :contains \"subject\" \"x\" { fileinto \"X\"; }\r\n",
        );
        assert_eq!(p.filters.filters.len(), 1);
        assert!(
            p.filters.filters[0]
                .raw
                .as_deref()
                .unwrap()
                .contains("fileinto \"X\"")
        );
        assert!(p.requires.contains("fileinto"));
        let out = generate(&p.filters, &p.requires);
        assert!(out.starts_with("require [\"fileinto\"];"), "{out}");
    }

    #[test]
    fn strings_escape_and_multiline() {
        let v = Vacation {
            enabled: true,
            subject: "Out \"now\"".into(),
            body: "Line one\nLine \\two\n.".into(),
            ..Default::default()
        };
        let s = generate(
            &Filters {
                filters: vec![],
                vacation: v.clone(),
            },
            &BTreeSet::new(),
        );
        assert_eq!(parse(&s).filters.vacation, v);
        // text: form other clients use
        let p = parse(
            "require \"vacation\";\n# rule:[Out of Office]\nif true\n{\n\tvacation :subject \"S\" text:\nHello\n..dot\n.\n;\n}\n",
        );
        assert_eq!(p.filters.vacation.body, "Hello\n.dot");
    }

    #[test]
    fn validation() {
        let mut f = Filters::default();
        f.filters.push(Filter {
            name: "x]".into(),
            enabled: true,
            matching: FilterMatch::Always,
            rules: vec![],
            actions: vec![FilterAction::Discard],
            raw: None,
        });
        assert!(validate(&mut f).is_err());
        f.filters[0].name = "ok".into();
        assert!(validate(&mut f).is_ok());
        f.filters[0].actions = vec![FilterAction::Forward { to: "nope".into() }];
        assert!(validate(&mut f).is_err());
        f.filters[0].actions = vec![FilterAction::Discard];
        f.filters[0].matching = FilterMatch::All;
        f.filters[0].rules = vec![FilterRule {
            field: RuleField::Size,
            op: RuleOp::Contains,
            value: "1".into(),
        }];
        assert!(validate(&mut f).is_err());
        f.filters[0].rules[0].op = RuleOp::Over;
        f.filters[0].rules[0].value = "10 k".into();
        assert!(validate(&mut f).is_ok());
        assert_eq!(f.filters[0].rules[0].value, "10K");
        f.vacation.enabled = true;
        assert!(validate(&mut f).is_err(), "empty reply");
        f.vacation.body = "away".into();
        f.vacation.start = Some("2026-02-30".into());
        assert!(validate(&mut f).is_err());
        f.vacation.start = Some("2026-02-03".into());
        f.vacation.end = Some("2026-02-01".into());
        assert!(validate(&mut f).is_err());
    }
}
