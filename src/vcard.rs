//! Address book files: vCard (2.1, 3.0, 4.0) in and out, and CSV in (Gmail, Outlook and
//! plain "Name,Email" exports). Pure functions; the handlers are in `api/tools.rs`.
//! A photo is only ever taken from inline data, never fetched from a URL.

use base64::Engine;

use crate::types::{Contact, Phone};

/// One person from an address book file.
#[derive(Debug, Default, PartialEq)]
pub struct Card {
    pub name: String,
    /// The first is the main address.
    pub emails: Vec<String>,
    pub phones: Vec<Phone>,
    pub nickname: String,
    pub organization: String,
    pub department: String,
    pub title: String,
    pub address: String,
    pub website: String,
    pub birthday: Option<String>,
    pub notes: String,
    pub photo: Option<Vec<u8>>,
    /// Group names (vCard CATEGORIES, Gmail labels, Outlook categories).
    pub groups: Vec<String>,
}

fn phone_kind(types: &str) -> String {
    let t = types.to_ascii_lowercase();
    if t.contains("cell") || t.contains("mobile") {
        "mobile"
    } else if t.contains("work") || t.contains("business") || t.contains("company") {
        "work"
    } else if t.contains("home") {
        "home"
    } else if t.is_empty() || t.contains("voice") || t.contains("pref") || t.contains("main") {
        ""
    } else {
        "other"
    }
    .to_owned()
}

fn set_first(slot: &mut String, v: String, max: usize) {
    if slot.is_empty() {
        *slot = v.trim().chars().take(max).collect();
    }
}

fn b64(s: &str) -> Option<Vec<u8>> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .ok()
        .or_else(|| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(clean.trim_end_matches('=').as_bytes())
                .ok()
        })
}

/// Quoted-printable (vCard 2.1 `ENCODING=QUOTED-PRINTABLE`), as UTF-8.
fn qp_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'='
            && i + 2 < b.len()
            && let Some(n) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(n);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Cards with at least one address. Cards without one are skipped (nothing to write to).
pub fn parse_vcards(text: &str) -> Vec<Card> {
    // Unfold: a line starting with a space or tab continues the previous one. vCard 2.1
    // quoted-printable soft breaks end a line with "=".
    let mut lines: Vec<String> = Vec::new();
    for l in text.replace("\r\n", "\n").split('\n') {
        if let Some(rest) = l.strip_prefix([' ', '\t'])
            && let Some(last) = lines.last_mut()
        {
            last.push_str(rest);
        } else if let Some(last) = lines.last_mut()
            && last.ends_with('=')
            && last.to_ascii_uppercase().contains("QUOTED-PRINTABLE")
        {
            last.pop();
            last.push_str(l);
        } else {
            lines.push(l.to_owned());
        }
    }
    let unescape = |v: &str| {
        let mut out = String::with_capacity(v.len());
        let mut it = v.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                match it.next() {
                    Some('n' | 'N') => out.push('\n'),
                    Some(o) => out.push(o),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        out
    };
    // Splits a structured value on unescaped ';'.
    let parts = |v: &str| -> Vec<String> {
        let mut out = vec![String::new()];
        let mut it = v.chars();
        while let Some(c) = it.next() {
            match c {
                '\\' => {
                    if let Some(n) = it.next() {
                        out.last_mut().unwrap().push('\\');
                        out.last_mut().unwrap().push(n);
                    }
                }
                ';' => out.push(String::new()),
                _ => out.last_mut().unwrap().push(c),
            }
        }
        out.iter().map(|p| unescape(p.trim())).collect()
    };

    let mut out = Vec::new();
    let (mut name, mut n, mut card) = (String::new(), String::new(), Card::default());
    for l in lines {
        let Some((head, value)) = l.split_once(':') else {
            continue;
        };
        let mut params = head.split(';');
        let prop = params.next().unwrap_or("").to_ascii_uppercase();
        let prop = prop.rsplit('.').next().unwrap_or(&prop).to_owned(); // item1.EMAIL
        let params: Vec<String> = params.map(|p| p.to_ascii_uppercase()).collect();
        let types = params
            .iter()
            .map(|p| p.strip_prefix("TYPE=").unwrap_or(p))
            .collect::<Vec<_>>()
            .join(",");
        let value = if params.iter().any(|p| p.contains("QUOTED-PRINTABLE")) {
            qp_decode(value)
        } else {
            value.to_owned()
        };
        let value = value.trim();
        match prop.as_str() {
            "BEGIN" => (name, n, card) = (String::new(), String::new(), Card::default()),
            "FN" => name = unescape(value),
            "N" => {
                let p = parts(value);
                n = [p.get(3), p.get(1), p.get(2), p.first(), p.get(4)]
                    .into_iter()
                    .flatten()
                    .filter(|x| !x.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            "EMAIL" => {
                let e = value.trim_start_matches("mailto:").trim().to_owned();
                if !e.is_empty() && !card.emails.iter().any(|x| x.eq_ignore_ascii_case(&e)) {
                    // A preferred address goes first: it becomes the main one.
                    if types.contains("PREF") {
                        card.emails.insert(0, e);
                    } else {
                        card.emails.push(e);
                    }
                }
            }
            "TEL" => {
                let number: String = unescape(value.trim_start_matches("tel:"))
                    .chars()
                    .take(64)
                    .collect();
                if !number.is_empty() && card.phones.len() < 10 {
                    card.phones.push(Phone {
                        kind: phone_kind(&types),
                        number,
                    });
                }
            }
            "ORG" => {
                let p = parts(value);
                set_first(
                    &mut card.organization,
                    p.first().cloned().unwrap_or_default(),
                    200,
                );
                set_first(
                    &mut card.department,
                    p[1.min(p.len())..]
                        .iter()
                        .filter(|x| !x.is_empty())
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", "),
                    200,
                );
            }
            "TITLE" => set_first(&mut card.title, unescape(value), 200),
            "NICKNAME" => set_first(&mut card.nickname, unescape(value), 100),
            "NOTE" => set_first(&mut card.notes, unescape(value), 5000),
            "URL" => {
                let u = unescape(value);
                if u.starts_with("http://") || u.starts_with("https://") {
                    set_first(&mut card.website, u, 500);
                }
            }
            "BDAY" => {
                if card.birthday.is_none() {
                    let v = value.split('T').next().unwrap_or("");
                    card.birthday = crate::settings::parse_birthday(v);
                }
            }
            "ADR" => {
                let p = parts(value);
                let get = |i: usize| p.get(i).cloned().unwrap_or_default();
                let street = [get(1), get(2)]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                let city = [get(5), get(3)]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                let lines: Vec<String> = [get(0), street, city, get(4), get(6)]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect();
                set_first(&mut card.address, lines.join("\n"), 1000);
            }
            "PHOTO" if card.photo.is_none() => {
                // v4: data:image/jpeg;base64,…  v3/v2.1: ENCODING=b / BASE64 with the data
                // as the value. Anything else (a URL) is left alone.
                let data = if let Some(rest) = value.strip_prefix("data:") {
                    rest.split_once(";base64,").and_then(|(_, d)| b64(d))
                } else if params
                    .iter()
                    .any(|p| p == "ENCODING=B" || p == "ENCODING=BASE64" || p == "BASE64")
                {
                    b64(value)
                } else {
                    None
                };
                card.photo = data.filter(|b| crate::settings::photo_type(b).is_some());
            }
            "CATEGORIES" => {
                for g in value.split(',') {
                    let g: String = unescape(g).trim().chars().take(100).collect();
                    if !g.is_empty() && !card.groups.contains(&g) {
                        card.groups.push(g);
                    }
                }
            }
            "END" => {
                if !card.emails.is_empty() {
                    card.name = if name.is_empty() {
                        n.clone()
                    } else {
                        name.clone()
                    };
                    out.push(std::mem::take(&mut card));
                } else {
                    card = Card::default();
                }
            }
            _ => {}
        }
    }
    out
}

// ---- CSV ----------------------------------------------------------------------------------

/// RFC 4180: commas, quoted fields with "" for a quote, line breaks inside quotes. A
/// semicolon- or tab-separated file is accepted too (the header line decides).
pub fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let text = text.trim_start_matches('\u{feff}');
    let first = text.lines().next().unwrap_or("");
    let sep = [',', ';', '\t']
        .into_iter()
        .max_by_key(|c| first.matches(*c).count())
        .unwrap_or(',');
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                if row.iter().any(|f| !f.trim().is_empty()) {
                    rows.push(std::mem::take(&mut row));
                }
                row.clear();
            }
            c if c == sep => row.push(std::mem::take(&mut field)),
            _ => field.push(c),
        }
    }
    row.push(field);
    if row.iter().any(|f| !f.trim().is_empty()) {
        rows.push(row);
    }
    rows
}

/// M/D/YYYY (Outlook) or YYYY-MM-DD; Outlook's "0/0/00" means none.
fn csv_birthday(s: &str) -> Option<String> {
    let s = s.trim();
    if let Some(b) = crate::settings::parse_birthday(s) {
        return Some(b);
    }
    let p: Vec<&str> = s.split('/').collect();
    if let [m, d, y] = p.as_slice()
        && y.len() == 4
    {
        return crate::settings::parse_birthday(&format!("{y}-{m:0>2}-{d:0>2}"));
    }
    None
}

/// Contacts from a CSV export with a header row. Columns are recognised by name.
pub fn parse_csv(text: &str) -> Vec<Card> {
    let rows = csv_rows(text);
    let Some((head, body)) = rows.split_first() else {
        return Vec::new();
    };
    let h: Vec<String> = head.iter().map(|x| x.trim().to_ascii_lowercase()).collect();
    let col = |names: &[&str]| h.iter().position(|x| names.contains(&x.as_str()));
    let name_col = col(&["name", "display name", "full name", "fn"]);
    let first = col(&["first name", "given name"]);
    let middle = col(&["middle name", "additional name"]);
    let last = col(&["last name", "family name", "surname"]);
    let org = col(&[
        "company",
        "organization",
        "organisation",
        "organization 1 - name",
        "organization name",
    ]);
    let dept = col(&["department", "organization 1 - department"]);
    let title = col(&["job title", "organization 1 - title", "organization title"]);
    let nick = col(&["nickname"]);
    let notes = col(&["notes", "note"]);
    let web = col(&[
        "web page",
        "website",
        "website 1 - value",
        "web site",
        "url",
    ]);
    let bday = col(&["birthday", "bday"]);
    let groups = col(&["labels", "group membership", "categories", "groups"]);
    let formatted = col(&["address 1 - formatted", "address", "home address"]);
    // Every column holding an email address, in order; types are columns of their own.
    let email_cols: Vec<usize> = h
        .iter()
        .enumerate()
        .filter(|(_, x)| {
            (x.contains("e-mail") || x.contains("email"))
                && !x.contains("type")
                && !x.contains("display")
                && !x.contains("label")
        })
        .map(|(i, _)| i)
        .collect();
    let phone_cols: Vec<(usize, Option<usize>, String)> = h
        .iter()
        .enumerate()
        .filter(|(_, x)| {
            (x.contains("phone") || x == &"mobile") && !x.contains("type") && !x.contains("fax")
        })
        .map(|(i, x)| {
            // Gmail: "Phone 1 - Value" with its kind in "Phone 1 - Type".
            let typ = x
                .strip_suffix(" - value")
                .and_then(|p| h.iter().position(|y| *y == format!("{p} - type")));
            (i, typ, x.clone())
        })
        .collect();

    let mut out = Vec::new();
    for r in body {
        let get = |i: Option<usize>| {
            i.and_then(|i| r.get(i))
                .map(|v| v.trim().to_owned())
                .unwrap_or_default()
        };
        let mut card = Card::default();
        for &i in &email_cols {
            for e in get(Some(i)).split(":::") {
                let e = e.trim().trim_start_matches("mailto:").to_owned();
                if e.contains('@') && !card.emails.iter().any(|x| x.eq_ignore_ascii_case(&e)) {
                    card.emails.push(e);
                }
            }
        }
        if card.emails.is_empty() {
            continue;
        }
        card.name = get(name_col);
        if card.name.is_empty() {
            card.name = [get(first), get(middle), get(last)]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
        }
        for (i, typ, header) in &phone_cols {
            for number in get(Some(*i)).split(":::") {
                let number: String = number.trim().chars().take(64).collect();
                if number.is_empty() || card.phones.len() >= 10 {
                    continue;
                }
                let kind = match typ {
                    Some(t) => phone_kind(&get(Some(*t))),
                    None => phone_kind(header),
                };
                card.phones.push(Phone { kind, number });
            }
        }
        card.organization = get(org).chars().take(200).collect();
        card.department = get(dept).chars().take(200).collect();
        card.title = get(title).chars().take(200).collect();
        card.nickname = get(nick).chars().take(100).collect();
        card.notes = get(notes).chars().take(5000).collect();
        let w = get(web);
        if w.starts_with("http://") || w.starts_with("https://") {
            card.website = w.chars().take(500).collect();
        }
        card.birthday = csv_birthday(&get(bday));
        card.address = get(formatted);
        if card.address.is_empty() {
            // Outlook / Gmail split addresses: Home…, Business…, "Address 1 - …".
            for prefix in ["home ", "business ", "other ", "address 1 - "] {
                let part = |names: &[&str]| {
                    names
                        .iter()
                        .find_map(|s| h.iter().position(|x| *x == format!("{prefix}{s}")))
                };
                let street = get(part(&["street"]));
                let city = [get(part(&["postal code"])), get(part(&["city"]))]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                let lines: Vec<String> = [
                    street,
                    city,
                    get(part(&["state", "region"])),
                    get(part(&["country/region", "country"])),
                ]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect();
                if !lines.is_empty() {
                    card.address = lines.join("\n");
                    break;
                }
            }
        }
        card.address = card.address.chars().take(1000).collect();
        for g in get(groups).split([';']).flat_map(|x| x.split(":::")) {
            let g = g.trim();
            // Gmail's own system labels ("* myContacts", "* starred") are not groups.
            if !g.is_empty() && !g.starts_with('*') && !card.groups.iter().any(|x| x == g) {
                card.groups.push(g.chars().take(100).collect());
            }
        }
        out.push(card);
    }
    out
}

// ---- Writing ------------------------------------------------------------------------------

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(',', "\\,")
        .replace(';', "\\;")
        .replace('\n', "\\n")
}

/// Folds a content line at 75 octets (RFC 6350 §3.2), never inside a UTF-8 character.
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut len = 0;
    for c in line.chars() {
        let w = c.len_utf8();
        if len + w > 75 {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(c);
        len += w;
    }
    out.push_str("\r\n");
    out
}

/// One vCard 3.0 for a contact, with its groups as CATEGORIES and its photo inline.
pub fn write_vcard(c: &Contact, groups: &[String], photo: Option<(&[u8], &str)>) -> String {
    let mut lines = vec!["BEGIN:VCARD".to_owned(), "VERSION:3.0".to_owned()];
    let display = if c.name.is_empty() { &c.email } else { &c.name };
    lines.push(format!("FN:{}", escape(display)));
    lines.push(format!("N:;{};;;", escape(&c.name)));
    if !c.nickname.is_empty() {
        lines.push(format!("NICKNAME:{}", escape(&c.nickname)));
    }
    lines.push(format!("EMAIL;TYPE=INTERNET,PREF:{}", c.email));
    for e in &c.emails {
        lines.push(format!("EMAIL;TYPE=INTERNET:{e}"));
    }
    for p in &c.phones {
        let t = match p.kind.as_str() {
            "mobile" => "CELL",
            "work" => "WORK",
            "home" => "HOME",
            _ => "VOICE",
        };
        lines.push(format!("TEL;TYPE={t}:{}", escape(&p.number)));
    }
    if !c.organization.is_empty() || !c.department.is_empty() {
        lines.push(format!(
            "ORG:{};{}",
            escape(&c.organization),
            escape(&c.department)
        ));
    }
    if !c.title.is_empty() {
        lines.push(format!("TITLE:{}", escape(&c.title)));
    }
    if !c.address.is_empty() {
        lines.push(format!("ADR:;;{};;;;", escape(&c.address)));
    }
    if !c.website.is_empty() {
        lines.push(format!("URL:{}", c.website));
    }
    if let Some(b) = &c.birthday {
        lines.push(format!("BDAY:{b}"));
    }
    if !c.notes.is_empty() {
        lines.push(format!("NOTE:{}", escape(&c.notes)));
    }
    if !groups.is_empty() {
        lines.push(format!(
            "CATEGORIES:{}",
            groups
                .iter()
                .map(|g| escape(g))
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    if let Some((bytes, kind)) = photo {
        let t = kind.trim_start_matches("image/").to_ascii_uppercase();
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        lines.push(format!("PHOTO;ENCODING=b;TYPE={t}:{data}"));
    }
    lines.push("END:VCARD".to_owned());
    lines.iter().map(|l| fold(l)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0];

    #[test]
    fn vcards_with_details() {
        let photo = base64::engine::general_purpose::STANDARD.encode(PNG);
        let v = format!(
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Gina G\\, PhD\r\nEMAIL;TYPE=work:gina@x.test\r\nitem1.EMAIL;TYPE=PREF:g2@x.test\r\nTEL;TYPE=cell:+976 9911 2233\r\nTEL;TYPE=WORK,VOICE:70 11\r\nORG:Acme\\, Inc.;Sales\r\nTITLE:Lead\r\nNICKNAME:Gi\r\nNOTE:met in UB\\nlikes tea\r\nADR;TYPE=work:;;1 Peace Ave;Ulaanbaatar;;14200;Mongolia\r\nURL:https://gina.example\r\nBDAY:1990-04-01\r\nCATEGORIES:Friends,Work\r\nPHOTO;ENCODING=b;TYPE=PNG:{photo}\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:2.1\r\nN:Smith;Hal\r\nEMAIL;INTERNET:hal@x.test\r\nNOTE;ENCODING=QUOTED-PRINTABLE;CHARSET=UTF-8:=D0=91=D0=B0=D1=82\r\nBDAY:19851231\r\nPHOTO:https://tracker.example/p.png\r\nEND:VCARD\r\nBEGIN:VCARD\r\nFN:No mail\r\nEND:VCARD\r\n"
        );
        let p = parse_vcards(&v);
        assert_eq!(p.len(), 2);
        let g = &p[0];
        assert_eq!(g.name, "Gina G, PhD");
        assert_eq!(g.emails, vec!["g2@x.test", "gina@x.test"]);
        assert_eq!(
            g.phones,
            vec![
                Phone {
                    kind: "mobile".into(),
                    number: "+976 9911 2233".into()
                },
                Phone {
                    kind: "work".into(),
                    number: "70 11".into()
                }
            ]
        );
        assert_eq!(
            (g.organization.as_str(), g.department.as_str()),
            ("Acme, Inc.", "Sales")
        );
        assert_eq!(g.notes, "met in UB\nlikes tea");
        assert_eq!(g.address, "1 Peace Ave\n14200 Ulaanbaatar\nMongolia");
        assert_eq!(g.birthday.as_deref(), Some("1990-04-01"));
        assert_eq!(g.groups, vec!["Friends", "Work"]);
        assert_eq!(g.photo.as_deref(), Some(PNG));
        let h = &p[1];
        assert_eq!(h.name, "Hal Smith");
        assert_eq!(h.notes, "Бат");
        assert_eq!(h.birthday.as_deref(), Some("1985-12-31"));
        assert_eq!(h.photo, None, "photo URLs are never fetched");
    }

    #[test]
    fn round_trip() {
        let c = Contact {
            id: 1,
            name: "Vee; V".into(),
            email: "vee@x.test".into(),
            saved: true,
            emails: vec!["v2@x.test".into()],
            phones: vec![Phone {
                kind: "home".into(),
                number: "123".into(),
            }],
            nickname: "V".into(),
            organization: "Org".into(),
            department: "Dept".into(),
            title: "Boss".into(),
            address: "Street 1\nCity".into(),
            website: "https://v.example".into(),
            birthday: Some("2000-02-29".into()),
            notes: "a, b".into(),
            has_photo: true,
        };
        let text = write_vcard(&c, &["Team".into()], Some((PNG, "image/png")));
        assert!(text.lines().all(|l| l.len() <= 76), "{text}");
        let back = &parse_vcards(&text)[0];
        assert_eq!(back.name, "Vee; V");
        assert_eq!(back.emails, vec!["vee@x.test", "v2@x.test"]);
        assert_eq!(back.phones[0].kind, "home");
        assert_eq!(back.address, "Street 1\nCity");
        assert_eq!(back.birthday.as_deref(), Some("2000-02-29"));
        assert_eq!(back.groups, vec!["Team"]);
        assert_eq!(back.photo.as_deref(), Some(PNG));
    }

    #[test]
    fn csv_gmail_and_outlook() {
        let gmail = "First Name,Last Name,Nickname,Birthday,Notes,Labels,E-mail 1 - Label,E-mail 1 - Value,E-mail 2 - Value,Phone 1 - Label,Phone 1 - Type,Phone 1 - Value,Organization 1 - Name,Organization 1 - Title\r\nBat,Dorj,Bata,1992-07-15,\"likes, tea\nand milk\",* myContacts ::: Friends,* Work,bat@x.test ::: bat2@x.test,,,Mobile,+976 8800,Acme,CEO\r\n,,,,,,,,,,,,,\r\n";
        let g = parse_csv(gmail);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].name, "Bat Dorj");
        assert_eq!(g[0].emails, vec!["bat@x.test", "bat2@x.test"]);
        assert_eq!(g[0].phones[0].kind, "mobile");
        assert_eq!(g[0].notes, "likes, tea\nand milk");
        assert_eq!(g[0].groups, vec!["Friends"]);
        assert_eq!(
            (g[0].organization.as_str(), g[0].title.as_str()),
            ("Acme", "CEO")
        );
        let outlook = "\u{feff}Title,First Name,Last Name,Company,Job Title,Business Street,Business City,Business Postal Code,Business Country/Region,Mobile Phone,Business Phone,E-mail Address,E-mail Display Name,Birthday,Categories\r\nMr.,Hal,Smith,Corp,Buyer,1 Main St,Darkhan,45000,Mongolia,9911,7011,hal@x.test,Hal Smith (hal@x.test),4/1/1990,VIP;Clients\r\nMs.,No,Mail,,,,,,,,,,,0/0/00,\r\n";
        let o = parse_csv(outlook);
        assert_eq!(o.len(), 1, "a row without an address is skipped");
        assert_eq!(o[0].name, "Hal Smith");
        assert_eq!(
            o[0].title, "Buyer",
            "Outlook's Title column is Mr./Ms., not the job"
        );
        assert_eq!(o[0].address, "1 Main St\n45000 Darkhan\nMongolia");
        assert_eq!(o[0].birthday.as_deref(), Some("1990-04-01"));
        assert_eq!(
            o[0].phones,
            vec![
                Phone {
                    kind: "mobile".into(),
                    number: "9911".into()
                },
                Phone {
                    kind: "work".into(),
                    number: "7011".into()
                }
            ]
        );
        assert_eq!(o[0].groups, vec!["VIP", "Clients"]);
        let plain = parse_csv("name;email\nAnn;ann@x.test\n");
        assert_eq!(
            (plain[0].name.as_str(), plain[0].emails[0].as_str()),
            ("Ann", "ann@x.test")
        );
    }
}
