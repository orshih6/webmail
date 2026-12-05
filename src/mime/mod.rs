//! Turning RFC 822 bytes into API shapes.

pub mod ical;
pub mod sanitize;

use std::collections::HashMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use mail_parser::{HeaderValue, Message, MessageParser, MessagePart, MimeHeaders};

use crate::types::{Address, Attachment, Flags, MessageDetail};

/// Inline images larger than this are left out of the rendered HTML (still downloadable).
const MAX_INLINE_IMAGE: usize = 5 * 1024 * 1024;

pub fn address(a: &mail_parser::Addr) -> Address {
    Address {
        name: a
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned),
        email: a.address.as_deref().unwrap_or_default().to_owned(),
    }
}

pub fn addresses(a: Option<&mail_parser::Address>) -> Vec<Address> {
    a.map(|a| a.iter().map(address).collect())
        .unwrap_or_default()
}

pub fn id_list(v: &HeaderValue) -> Vec<String> {
    match v {
        HeaderValue::Text(t) => vec![t.to_string()],
        HeaderValue::TextList(l) => l.iter().map(|t| t.to_string()).collect(),
        _ => Vec::new(),
    }
}

/// Number of ancestors a message declares: its References, or 1 for a bare In-Reply-To.
pub fn depth(m: &Message) -> u32 {
    match id_list(m.references()).len() {
        0 if !id_list(m.in_reply_to()).is_empty() => 1,
        n => n as u32,
    }
}

/// Conversation key: the first Message-ID in References, else In-Reply-To, else its own.
pub fn thread_key(m: &Message, uid: u32) -> String {
    id_list(m.references())
        .into_iter()
        .next()
        .or_else(|| id_list(m.in_reply_to()).into_iter().next())
        .or_else(|| m.message_id().map(str::to_owned))
        .unwrap_or_else(|| format!("uid:{uid}"))
}

fn content_type(p: &MessagePart) -> String {
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
    };
    match p.content_type() {
        Some(ct) => {
            let sub = ct.subtype().unwrap_or("octet-stream");
            if token(ct.ctype()) && token(sub) {
                format!("{}/{}", ct.ctype(), sub).to_ascii_lowercase()
            } else {
                "application/octet-stream".to_owned()
            }
        }
        None => "application/octet-stream".to_owned(),
    }
}

/// The bytes of an attachment; a forwarded message (message/rfc822) is its raw source.
fn part_bytes<'a>(p: &'a MessagePart) -> &'a [u8] {
    match p.message() {
        Some(m) => m.raw_message(),
        None => p.contents(),
    }
}

fn filename(p: &MessagePart, index: usize) -> String {
    match p.attachment_name() {
        Some(n) if !n.trim().is_empty() => n.trim().to_owned(),
        _ if p.is_message() => format!("message-{}.eml", index + 1),
        _ => format!("attachment-{}", index + 1),
    }
}

pub fn detail(
    folder: &str,
    uid: u32,
    raw: &[u8],
    flags: Flags,
    allow_remote: bool,
) -> MessageDetail {
    let parser = MessageParser::new();
    let Some(m) = parser.parse(raw) else {
        return MessageDetail {
            folder: folder.to_owned(),
            uid,
            subject: String::new(),
            from: None,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            reply_to: vec![],
            date: None,
            message_id: None,
            in_reply_to: None,
            references: vec![],
            flags,
            html: None,
            text: Some(String::from_utf8_lossy(raw).into_owned()),
            remote_images_blocked: false,
            attachments: vec![],
            receipt_to: None,
            invite: None,
            priority: 3,
            unsubscribe: None,
            list_post: None,
            cards: vec![],
            sender_is_contact: false,
            sender_photo: None,
        };
    };

    // Only a real text/html part counts: mail-parser synthesises HTML from text otherwise.
    let html_src = m
        .html_part(0)
        .filter(|p| p.is_text_html())
        .and_then(|_| m.body_html(0));

    let mut inline_cids: HashMap<String, String> = HashMap::new();
    let mut attachments = Vec::new();
    let mut cards = Vec::new();
    for (i, p) in m.attachments().enumerate() {
        let ct = content_type(p);
        let cid = p.content_id().map(|c| {
            c.trim()
                .trim_start_matches('<')
                .trim_end_matches('>')
                .to_owned()
        });
        let referenced = match (&cid, &html_src) {
            (Some(c), Some(h)) => h.contains(&format!("cid:{c}")),
            _ => false,
        };
        if referenced && ct.starts_with("image/") {
            let bytes = part_bytes(p);
            if bytes.len() <= MAX_INLINE_IMAGE {
                inline_cids.insert(
                    cid.clone().unwrap_or_default(),
                    format!("data:{ct};base64,{}", STANDARD.encode(bytes)),
                );
                continue;
            }
        }
        let name = filename(p, i);
        // A contact card: show who is in it, so the reader can offer to import them.
        if is_vcard(&ct, &name) && part_bytes(p).len() <= 1024 * 1024 && cards.len() < 20 {
            for c in crate::vcard::parse_vcards(&String::from_utf8_lossy(part_bytes(p)))
                .into_iter()
                .take(20)
            {
                cards.push(crate::types::CardPreview {
                    index: i as u32,
                    name: c.name,
                    email: c.emails.first().cloned().unwrap_or_default(),
                });
            }
        }
        attachments.push(Attachment {
            index: i as u32,
            filename: name,
            content_type: ct,
            size: part_bytes(p).len() as u32,
        });
    }

    let (html, remote_images_blocked) = match &html_src {
        Some(h) => {
            let (doc, blocked) = sanitize::document(h, &inline_cids, allow_remote);
            (Some(doc), blocked)
        }
        None => (None, false),
    };

    MessageDetail {
        folder: folder.to_owned(),
        uid,
        subject: m.subject().unwrap_or_default().to_owned(),
        from: m.from().and_then(|a| a.first()).map(address),
        to: addresses(m.to()),
        cc: addresses(m.cc()),
        bcc: addresses(m.bcc()),
        reply_to: addresses(m.reply_to()),
        date: m.date().map(|d| d.to_rfc3339()),
        message_id: m.message_id().map(str::to_owned),
        in_reply_to: id_list(m.in_reply_to()).into_iter().next(),
        references: id_list(m.references()),
        flags,
        html,
        text: m.body_text(0).map(|t| t.into_owned()),
        remote_images_blocked,
        attachments,
        receipt_to: receipt_to(&m),
        invite: calendar(&m).and_then(|c| ical::parse(&c)).map(|p| p.invite),
        priority: priority(&m),
        unsubscribe: unsubscribe(&m),
        list_post: list_post(&m),
        cards,
        sender_is_contact: false,
        sender_photo: None,
    }
}

/// A vCard attachment, by type or by name.
pub fn is_vcard(content_type: &str, filename: &str) -> bool {
    matches!(
        content_type,
        "text/vcard" | "text/x-vcard" | "text/directory"
    ) || filename.to_ascii_lowercase().ends_with(".vcf")
}

/// RFC 2369 List-Post: `<mailto:list@example.org>` (maybe `?subject=…`); `NO` when the
/// list takes no posts. Only a plain address comes back.
pub fn list_post(m: &Message) -> Option<String> {
    let v = m.header_raw("List-Post")?;
    let start = v.find("<mailto:")? + "<mailto:".len();
    let rest = &v[start..];
    let addr = rest[..rest.find('>')?].split('?').next()?.trim();
    let addr = percent_decode(addr);
    (addr.contains('@') && !addr.contains([' ', ',', '<', '>', '"']) && addr.len() <= 254)
        .then_some(addr)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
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

/// 1 (highest) … 5 (lowest), 3 normal: X-Priority ("1 (Highest)"), else Importance / Priority.
pub fn priority(m: &Message) -> u8 {
    let raw = |h: &str| m.header_raw(h).map(|v| v.trim().to_ascii_lowercase());
    if let Some(v) = raw("X-Priority")
        && let Some(d) = v.chars().next().and_then(|c| c.to_digit(10))
        && (1..=5).contains(&d)
    {
        return d as u8;
    }
    match raw("Importance").or_else(|| raw("Priority")).as_deref() {
        Some("high" | "urgent") => 1,
        Some("low" | "non-urgent") => 5,
        _ => 3,
    }
}

/// List-Unsubscribe (RFC 2369): `<mailto:…>, <https://…>`; one-click when the list also
/// sends `List-Unsubscribe-Post: List-Unsubscribe=One-Click` (RFC 8058) for an https URL.
pub fn unsubscribe(m: &Message) -> Option<crate::types::Unsubscribe> {
    let v = m.header_raw("List-Unsubscribe")?;
    let (mut url, mut mailto) = (None, None);
    for part in v.split(',') {
        let item = part
            .trim()
            .trim_start_matches('<')
            .trim_end_matches('>')
            .trim();
        let low = item.to_ascii_lowercase();
        if low.starts_with("mailto:") && mailto.is_none() {
            mailto = Some(item.to_owned());
        } else if (low.starts_with("https://") || low.starts_with("http://")) && url.is_none() {
            url = Some(item.to_owned());
        }
    }
    if url.is_none() && mailto.is_none() {
        return None;
    }
    let one_click = url
        .as_deref()
        .is_some_and(|u| u.to_ascii_lowercase().starts_with("https://"))
        && m.header_raw("List-Unsubscribe-Post").is_some_and(|p| {
            p.to_ascii_lowercase()
                .contains("list-unsubscribe=one-click")
        });
    Some(crate::types::Unsubscribe {
        one_click,
        url,
        mailto,
    })
}

/// Every attachment the reader lists (inline images in the HTML excluded), as a zip.
pub fn attachments_zip(raw: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    let listed = detail("", 0, raw, Flags::default(), false).attachments;
    if listed.is_empty() {
        return None;
    }
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut used: Vec<String> = Vec::new();
    for a in listed {
        let data = attachment(raw, a.index)?;
        // Names inside the zip: no paths, no duplicates.
        let base: String = a
            .filename
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("attachment")
            .chars()
            .map(|c| if c.is_control() { '_' } else { c })
            .collect();
        let base = if base.trim_matches('.').is_empty() {
            "attachment".to_owned()
        } else {
            base
        };
        let mut name = base.clone();
        let mut n = 2;
        while used.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
            name = match base.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
                _ => format!("{base} ({n})"),
            };
            n += 1;
        }
        used.push(name.clone());
        w.start_file(name, opts).ok()?;
        w.write_all(&data.data).ok()?;
    }
    Some(w.finish().ok()?.into_inner())
}

/// RFC 2047 encoded-word for a header value, when it isn't plain ASCII.
fn header_text(s: &str) -> String {
    let s: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    if s.is_ascii() {
        s
    } else {
        format!("=?UTF-8?B?{}?=", STANDARD.encode(s.as_bytes()))
    }
}

/// A read receipt (RFC 8098 multipart/report) from `me` for message `m`, to `to`.
pub fn mdn(m: &Message, me: &str, to: &str, app: &str) -> Vec<u8> {
    let subject = m.subject().unwrap_or_default();
    let original = m.message_id().map(|i| format!("<{i}>"));
    let domain = me.rsplit_once('@').map_or("localhost", |d| d.1);
    let boundary = format!(
        "mdn-{}",
        STANDARD
            .encode(rand::random::<[u8; 12]>())
            .replace(['+', '/', '='], "x")
    );
    let now = chrono::Utc::now();
    let sent = m.date().map(|d| d.to_rfc822()).unwrap_or_default();
    let human = format!(
        "This is a read receipt for the message you sent to {me}.\r\n\r\n\
         Subject: {subject}\r\nSent: {sent}\r\n\r\n\
         It only confirms that the message was displayed; it doesn't say it was read or understood.\r\n"
    );
    let mut out = String::new();
    out.push_str(&format!("Date: {}\r\n", now.to_rfc2822()));
    out.push_str(&format!("From: {me}\r\nTo: {to}\r\n"));
    out.push_str(&format!(
        "Subject: {}\r\n",
        header_text(&format!("Read: {subject}"))
    ));
    out.push_str(&format!(
        "Message-ID: <{}@{domain}>\r\n",
        STANDARD
            .encode(rand::random::<[u8; 15]>())
            .replace(['+', '/'], "x")
    ));
    if let Some(o) = &original {
        out.push_str(&format!("In-Reply-To: {o}\r\nReferences: {o}\r\n"));
    }
    out.push_str("Auto-Submitted: auto-replied\r\nMIME-Version: 1.0\r\n");
    out.push_str(&format!(
        "Content-Type: multipart/report; report-type=disposition-notification;\r\n boundary=\"{boundary}\"\r\n\r\n"
    ));
    out.push_str(&format!(
        "--{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"
    ));
    let b64 = STANDARD.encode(human.as_bytes());
    for chunk in b64.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push_str("\r\n");
    }
    out.push_str(&format!(
        "--{boundary}\r\nContent-Type: message/disposition-notification\r\n\r\n"
    ));
    out.push_str(&format!(
        "Reporting-UA: {}\r\n",
        app.replace(['\r', '\n'], "")
    ));
    out.push_str(&format!("Final-Recipient: rfc822;{me}\r\n"));
    if let Some(o) = &original {
        out.push_str(&format!("Original-Message-ID: {o}\r\n"));
    }
    out.push_str("Disposition: manual-action/MDN-sent-manually; displayed\r\n\r\n");
    out.push_str(&format!("--{boundary}--\r\n"));
    out.into_bytes()
}

/// The address a read receipt goes to (Disposition-Notification-To, RFC 8098), if the
/// sender asked for one. Only a single plain address is honoured.
pub fn receipt_to(m: &Message) -> Option<String> {
    use std::str::FromStr;
    let v = m.header_raw("Disposition-Notification-To")?;
    let addr = mail_parser::MessageParser::new()
        .parse_headers(format!("To: {}\r\n\r\n", v.trim()).as_bytes())?
        .to()?
        .first()?
        .address()?
        .to_owned();
    lettre::Address::from_str(&addr).ok().map(|_| addr)
}

/// The text of the message's calendar part (text/calendar, or an attached .ics), if any.
pub fn calendar(m: &Message) -> Option<String> {
    m.parts.iter().find_map(|p| {
        let ct = content_type(p);
        let ics_name = p
            .attachment_name()
            .is_some_and(|n| n.to_ascii_lowercase().ends_with(".ics"));
        (ct == "text/calendar" || ct == "application/ics" || ics_name)
            .then(|| String::from_utf8_lossy(p.contents()).into_owned())
            .filter(|t| t.contains("BEGIN:VEVENT"))
    })
}

/// The From address, for the "load images from contacts" preference.
pub fn sender(raw: &[u8]) -> Option<String> {
    let m = MessageParser::new().parse_headers(raw)?;
    m.from()?.first()?.address.as_deref().map(str::to_owned)
}

/// The script that opens the print dialog, and the CSP hash that allows exactly it.
pub const PRINT_SCRIPT: &str = "addEventListener('load',function(){print()})";

/// A printable page: a header block (escaped) above the sanitized body. Served as its own
/// document under a CSP that allows only `PRINT_SCRIPT`.
pub fn print_document(raw: &[u8], allow_remote: bool) -> String {
    let (subject, section) = print_section(raw, allow_remote);
    print_page(&subject, &section)
}

/// Every message of a conversation on one page, oldest first, under one title.
pub fn print_conversation(raws: &[Vec<u8>], allow_remote: bool) -> String {
    let mut subject = String::new();
    let mut body = String::new();
    for (i, raw) in raws.iter().enumerate() {
        let (s, section) = print_section(raw, allow_remote);
        if i == 0 {
            subject = s;
        } else {
            body.push_str("<hr class=\"wm-sep\">");
        }
        body.push_str(&section);
    }
    print_page(&subject, &body)
}

/// (subject, header table + sanitized body) of one message, for printing.
fn print_section(raw: &[u8], allow_remote: bool) -> (String, String) {
    let d = detail("", 0, raw, Flags::default(), allow_remote);
    let list = |a: &[Address]| {
        a.iter()
            .map(|a| match &a.name {
                Some(n) => format!("{n} <{}>", a.email),
                None => a.email.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut rows = Vec::new();
    if let Some(f) = &d.from {
        rows.push(("From", list(std::slice::from_ref(f))));
    }
    for (k, v) in [("To", &d.to), ("Cc", &d.cc)] {
        if !v.is_empty() {
            rows.push((k, list(v)));
        }
    }
    if let Some(date) = &d.date {
        rows.push(("Date", date.clone()));
    }
    let header: String = rows
        .iter()
        .map(|(k, v)| format!("<tr><th>{k}</th><td>{}</td></tr>", sanitize::escape(v)))
        .collect();
    let body = match &d.html {
        Some(_) => {
            let cids = inline_images(raw);
            let src = MessageParser::new()
                .parse(raw)
                .and_then(|m| m.body_html(0).map(|h| h.into_owned()))
                .unwrap_or_default();
            sanitize::body(&src, &cids, allow_remote).0
        }
        None => format!(
            "<pre>{}</pre>",
            sanitize::escape(d.text.as_deref().unwrap_or(""))
        ),
    };
    (
        d.subject.clone(),
        format!("<div class=\"wm-print\"><table>{header}</table></div>{body}"),
    )
}

fn print_page(subject: &str, body: &str) -> String {
    let subject = if subject.is_empty() {
        "(no subject)"
    } else {
        subject
    };
    let head = format!(
        "<title>{}</title><style>.wm-print{{border-bottom:1px solid #ccc;margin:0 0 16px;padding-bottom:8px}}\
         h1.wm-title{{font-size:18px;margin:0 0 8px}}.wm-print th{{text-align:left;padding-right:12px;\
         color:#666;font-weight:500;vertical-align:top}}hr.wm-sep{{margin:28px 0 18px;border:0;\
         border-top:2px solid #999}}</style><script>{PRINT_SCRIPT}</script>",
        sanitize::escape(subject)
    );
    sanitize::wrap(
        &format!(
            "<h1 class=\"wm-title\">{}</h1>{body}",
            sanitize::escape(subject)
        ),
        &head,
    )
}

/// cid → data: URI for the inline images an HTML body references.
fn inline_images(raw: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Some(m) = MessageParser::new().parse(raw) {
        for p in m.attachments() {
            let ct = content_type(p);
            if let (Some(cid), true) = (p.content_id(), ct.starts_with("image/")) {
                let bytes = part_bytes(p);
                if bytes.len() <= MAX_INLINE_IMAGE {
                    out.insert(
                        cid.trim()
                            .trim_start_matches('<')
                            .trim_end_matches('>')
                            .to_owned(),
                        format!("data:{ct};base64,{}", STANDARD.encode(bytes)),
                    );
                }
            }
        }
    }
    out
}

/// Raster formats a browser can show without running anything. SVG is deliberately absent:
/// it can carry script, so it is only ever downloaded.
pub fn previewable(content_type: &str) -> bool {
    matches!(
        content_type,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

pub struct AttachmentData {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

pub fn attachment(raw: &[u8], index: u32) -> Option<AttachmentData> {
    let m = MessageParser::new().parse(raw)?;
    let p = m.attachments().nth(index as usize)?;
    Some(AttachmentData {
        filename: filename(p, index as usize),
        content_type: content_type(p),
        data: part_bytes(p).to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALT: &[u8] = b"From: \"Bob\" <bob@example.test>\r\n\
To: alice@example.test, Carol <carol@example.test>\r\n\
Subject: =?UTF-8?B?0J/RgNC40LLQtdGC?=\r\n\
Message-ID: <m2@example.test>\r\n\
In-Reply-To: <m1@example.test>\r\n\
References: <m0@example.test> <m1@example.test>\r\n\
Date: Thu, 1 Oct 2026 10:00:00 +0000\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"outer\"\r\n\
\r\n\
--outer\r\n\
Content-Type: multipart/related; boundary=\"rel\"\r\n\
\r\n\
--rel\r\n\
Content-Type: multipart/alternative; boundary=\"alt\"\r\n\
\r\n\
--alt\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
plain body\r\n\
--alt\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p onclick=\"x()\">html <b>body</b><img src=\"cid:logo@x\"><img src=\"https://t.example/p.gif\"></p><script>alert(1)</script>\r\n\
--alt--\r\n\
--rel\r\n\
Content-Type: image/png\r\n\
Content-ID: <logo@x>\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--rel--\r\n\
--outer\r\n\
Content-Type: application/pdf; name=\"report.pdf\"\r\n\
Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQ=\r\n\
--outer--\r\n";

    #[test]
    fn list_post_address() {
        let parse = |h: &str| {
            let raw = format!("{h}\r\nSubject: x\r\n\r\nbody\r\n");
            list_post(
                &mail_parser::MessageParser::default()
                    .parse(raw.as_bytes())
                    .unwrap(),
            )
        };
        assert_eq!(
            parse("List-Post: <mailto:devs@lists.example.org>").as_deref(),
            Some("devs@lists.example.org")
        );
        assert_eq!(
            parse("List-Post: <mailto:a%2Bb@x.org?subject=hi>, <https://x.org/post>").as_deref(),
            Some("a+b@x.org")
        );
        assert_eq!(parse("List-Post: NO"), None);
        assert_eq!(parse("List-Post: <https://x.org/post>"), None);
        assert_eq!(parse("List-Post: <mailto:%E2%9C%93é>"), None);
        assert_eq!(parse("From: a@b.c"), None);
    }

    #[test]
    fn parses_headers_bodies_and_attachments() {
        let d = detail("INBOX", 7, ALT, Flags::default(), false);
        assert_eq!(d.subject, "Привет");
        assert_eq!(d.from.as_ref().unwrap().email, "bob@example.test");
        assert_eq!(d.from.as_ref().unwrap().name.as_deref(), Some("Bob"));
        assert_eq!(d.to.len(), 2);
        assert_eq!(d.references, vec!["m0@example.test", "m1@example.test"]);
        assert_eq!(d.text.as_deref().map(str::trim), Some("plain body"));

        let html = d.html.unwrap();
        assert!(html.contains("<b>body</b>"));
        assert!(!html.contains("script") && !html.contains("onclick"));
        assert!(html.contains("data:image/png;base64,"), "cid image inlined");
        assert!(!html.contains("t.example"), "remote image blocked");
        assert!(d.remote_images_blocked);

        // The inline logo is not listed; the PDF is, with its parser index.
        assert_eq!(d.attachments.len(), 1);
        assert_eq!(d.attachments[0].filename, "report.pdf");
        assert_eq!(d.attachments[0].content_type, "application/pdf");
        let a = attachment(ALT, d.attachments[0].index).unwrap();
        assert_eq!(a.data, b"%PDF-1.4");
    }

    #[test]
    fn remote_images_allowed_on_request() {
        let d = detail("INBOX", 7, ALT, Flags::default(), true);
        assert!(d.html.unwrap().contains("https://t.example/p.gif"));
        assert!(!d.remote_images_blocked);
    }

    #[test]
    fn thread_key_prefers_references_root() {
        let m = MessageParser::new().parse_headers(ALT).unwrap();
        assert_eq!(thread_key(&m, 1), "m0@example.test");
        let m = MessageParser::new()
            .parse_headers(b"Message-ID: <solo@x>\r\n\r\n".as_slice())
            .unwrap();
        assert_eq!(thread_key(&m, 1), "solo@x");
    }

    #[test]
    fn print_document_escapes_headers_and_keeps_body_safe() {
        let raw = b"From: \"<script>x</script>\" <a@x>\r\nSubject: <b>hi</b>\r\nContent-Type: text/html\r\n\r\n<p>ok</p><script>bad()</script>\r\n";
        let doc = print_document(raw, false);
        assert!(doc.contains("&lt;b&gt;hi&lt;/b&gt;"));
        assert!(doc.contains("&lt;script&gt;x"));
        assert!(doc.contains("<p>ok</p>"));
        assert!(!doc.contains("bad()"));
        assert_eq!(doc.matches("<script>").count(), 1, "only the print script");
        assert!(doc.contains(PRINT_SCRIPT));
    }

    #[test]
    fn plain_text_message_has_no_html() {
        let raw = b"From: a@x\r\nSubject: hi\r\n\r\njust text <b>not html</b>\r\n";
        let d = detail("INBOX", 1, raw, Flags::default(), false);
        assert!(d.html.is_none());
        assert!(d.text.unwrap().contains("<b>not html</b>"));
    }
}
