//! Message tools: redirect, unsubscribe, labels, folder subscriptions, import / export, and
//! changing the password.

use std::{io::Write, net::IpAddr, time::Duration};

use axum::{
    Json,
    body::Body,
    extract::{Multipart, Query, State},
    http::{StatusCode, header},
    response::Response,
};
use futures::TryStreamExt;
use serde::Deserialize;

use crate::{
    AppState,
    error::{AppError, AppResult},
    imap::ops,
    mime,
    session::Auth,
    types::{
        ImportResult, LabelRequest, PasswordRequest, RedirectRequest, SubscribeRequest,
        UnsubscribeResult,
    },
};

const SANDBOX_CSP: &str = "sandbox; default-src 'none'; frame-ancestors 'none'";
const MAX_IMPORT: usize = 50 * 1024 * 1024;

fn safe_name(s: &str, fallback: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(80)
        .collect();
    let n = n.trim().to_owned();
    if n.is_empty() { fallback.to_owned() } else { n }
}

fn download(ctype: &str, filename: &str, body: Body) -> AppResult<Response> {
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, ctype)
        .header(
            header::CONTENT_DISPOSITION,
            super::mail::disposition(filename),
        )
        .header(header::CONTENT_SECURITY_POLICY, SANDBOX_CSP)
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(body)
        .map_err(|e| anyhow::anyhow!(e))?)
}

fn addresses(list: &str) -> AppResult<Vec<String>> {
    use std::str::FromStr;
    let boxes = lettre::message::Mailboxes::from_str(list.trim().trim_end_matches(','))
        .map_err(|_| AppError::BadRequest("enter one or more email addresses".into()))?;
    let out: Vec<String> = boxes.into_iter().map(|m| m.email.to_string()).collect();
    if out.is_empty() || out.len() > 50 {
        return Err(AppError::BadRequest("enter 1 to 50 addresses".into()));
    }
    Ok(out)
}

async fn fetch_raw(st: &AppState, auth: &Auth, folder: &str, uid: u32) -> AppResult<Vec<u8>> {
    let mut c = st.pool.get(auth).await?;
    ops::select(c.s(), folder).await?;
    let (raw, _) = ops::raw(c.s(), uid, true).await?;
    c.release();
    Ok(raw)
}

// ---- Redirect (Roundcube's "Resend (bounce)") ----------------------------------------------

/// Sends the message on unchanged, as RFC 5322 §3.6.6 resending: Resent-* headers on top,
/// everything else as it arrived.
pub async fn redirect(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<RedirectRequest>,
) -> AppResult<StatusCode> {
    let to = addresses(&r.to)?;
    let raw = fetch_raw(&st, &auth, &r.folder, r.uid).await?;
    let domain = auth.email.rsplit_once('@').map_or("localhost", |d| d.1);
    let id: String = rand::random::<[u8; 16]>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut out = format!(
        "Resent-From: {}\r\nResent-To: {}\r\nResent-Date: {}\r\nResent-Message-ID: <{id}@{domain}>\r\n",
        auth.email,
        to.join(", "),
        chrono::Utc::now().to_rfc2822()
    )
    .into_bytes();
    out.extend_from_slice(&raw);
    crate::compose::send_raw(
        st.pool.config(),
        &auth.email,
        &auth.password,
        Some(&auth.email),
        &to,
        &out,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Unsubscribe ---------------------------------------------------------------------------

/// Addresses a request triggered by mail content must never reach: this host, the cluster,
/// private networks, link-local / metadata addresses.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_documentation()
                || v.is_unspecified()
                || v.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64/10 (CGNAT, Tailscale)
                || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18/15
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return public(IpAddr::V4(v4));
            }
            let s = v.segments();
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80) // link local
        }
    }
}

/// RFC 8058 one-click: POST `List-Unsubscribe=One-Click` to the list's https URL. Only to a
/// public address, pinned to the one checked (no DNS rebinding), no redirects, no cookies.
async fn one_click(url: &str, app: &str) -> AppResult<()> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| AppError::BadRequest("the list's unsubscribe link is invalid".into()))?;
    if parsed.scheme() != "https" {
        return Err(AppError::BadRequest(
            "only https unsubscribe links are followed".into(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::BadRequest("the unsubscribe link has no host".into()))?
        .to_owned();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|_| AppError::BadRequest("the list's server can't be found".into()))?
        .collect();
    let addr = addrs
        .iter()
        .copied()
        .find(|a| public(a.ip()))
        .filter(|_| addrs.iter().all(|a| public(a.ip())))
        .ok_or_else(|| {
            AppError::BadRequest("that unsubscribe link points at a private address".into())
        })?;
    let client = reqwest::Client::builder()
        .resolve(&host, addr)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .user_agent(format!("{app} (unsubscribe)"))
        .build()
        .map_err(|e| anyhow::anyhow!(e))?;
    let res = client
        .post(parsed)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body("List-Unsubscribe=One-Click")
        .send()
        .await
        .map_err(|_| AppError::Mail("the list's server didn't answer".into()))?;
    if !(res.status().is_success() || res.status().is_redirection()) {
        return Err(AppError::Mail(format!(
            "the list's server refused ({})",
            res.status().as_u16()
        )));
    }
    Ok(())
}

/// `mailto:list@x?subject=unsubscribe` → (address, subject, body).
fn parse_mailto(m: &str) -> Option<(String, String, String)> {
    let rest = m.get(7..)?;
    let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
    let decode = |s: &str| {
        let s = s.replace('+', " ");
        let mut out = Vec::new();
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%'
                && i + 2 < b.len()
                && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    let (mut subject, mut body) = ("unsubscribe".to_owned(), "unsubscribe".to_owned());
    for kv in query.split('&') {
        if let Some((k, v)) = kv.split_once('=') {
            match k.to_ascii_lowercase().as_str() {
                "subject" => subject = decode(v),
                "body" => body = decode(v),
                _ => {}
            }
        }
    }
    let addr = decode(addr);
    use std::str::FromStr;
    lettre::Address::from_str(&addr)
        .is_ok()
        .then_some((addr, subject, body))
}

#[derive(Deserialize)]
pub struct MessageRefBody {
    folder: String,
    uid: u32,
}

/// Leaves the list: one-click POST or an email when the list offers one (done for the
/// user), else the web page to finish on.
pub async fn unsubscribe(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<MessageRefBody>,
) -> AppResult<Json<UnsubscribeResult>> {
    let raw = fetch_raw(&st, &auth, &r.folder, r.uid).await?;
    let u = {
        let m = mail_parser::MessageParser::new()
            .parse_headers(&raw)
            .ok_or(AppError::NotFound)?;
        mime::unsubscribe(&m)
            .ok_or_else(|| AppError::BadRequest("this message has no unsubscribe link".into()))?
    };
    let done = if u.one_click {
        one_click(u.url.as_deref().unwrap_or_default(), &st.config.app_name).await?;
        true
    } else if let Some((to, subject, body)) = u.mailto.as_deref().and_then(parse_mailto) {
        let msg = lettre::Message::builder()
            .from(
                auth.email
                    .parse()
                    .map_err(|_| AppError::BadRequest("invalid sender".into()))?,
            )
            .to(to
                .parse()
                .map_err(|_| AppError::BadRequest("invalid list address".into()))?)
            .subject(subject)
            .user_agent(st.config.app_name.clone())
            .body(body)
            .map_err(|e| AppError::BadRequest(e.to_string()))?;
        crate::compose::send(st.pool.config(), &auth.email, &auth.password, &msg).await?;
        true
    } else {
        false
    };
    if !done {
        return Ok(Json(UnsubscribeResult {
            outcome: "open".into(),
            url: u.url,
        }));
    }
    let mut c = st.pool.get(&auth).await?;
    ops::select(c.s(), &r.folder).await?;
    let _ = ops::set_flag(c.s(), &[r.uid], ops::UNSUBSCRIBED, true).await;
    c.release();
    Ok(Json(UnsubscribeResult {
        outcome: "done".into(),
        url: None,
    }))
}

// ---- Labels and folder subscriptions ------------------------------------------------------

pub async fn label(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<LabelRequest>,
) -> AppResult<StatusCode> {
    let keyword = ops::label_keyword(r.label)?;
    let mut c = st.pool.get(&auth).await?;
    ops::select(c.s(), &r.folder).await?;
    ops::set_flag(c.s(), &r.uids, &keyword, r.value).await?;
    c.release();
    Ok(StatusCode::NO_CONTENT)
}

pub async fn subscribe(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<SubscribeRequest>,
) -> AppResult<StatusCode> {
    let mut c = st.pool.get(&auth).await?;
    ops::set_subscribed(c.s(), &r.folder, r.subscribed).await?;
    c.release();
    Ok(StatusCode::NO_CONTENT)
}

// ---- Export --------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ExportQuery {
    folder: String,
    /// Comma-separated UIDs.
    uids: String,
}

/// Selected messages: one as .eml, several as a zip of .eml files.
pub async fn export_messages(
    State(st): State<AppState>,
    auth: Auth,
    Query(q): Query<ExportQuery>,
) -> AppResult<Response> {
    let uids: Vec<u32> = q
        .uids
        .split(',')
        .filter_map(|u| u.trim().parse().ok())
        .take(1000)
        .collect();
    if uids.is_empty() {
        return Err(AppError::BadRequest("no messages selected".into()));
    }
    let mut c = st.pool.get(&auth).await?;
    ops::select(c.s(), &q.folder).await?;
    let mut msgs = Vec::new();
    for &u in &uids {
        let (raw, _) = ops::raw(c.s(), u, true).await?;
        msgs.push(raw);
    }
    c.release();
    let subject = |raw: &[u8]| {
        mail_parser::MessageParser::new()
            .parse_headers(raw)
            .and_then(|m| m.subject().map(str::to_owned))
            .unwrap_or_default()
    };
    if msgs.len() == 1 {
        let name = format!("{}.eml", safe_name(&subject(&msgs[0]), "message"));
        return download("message/rfc822", &name, Body::from(msgs.remove(0)));
    }
    let zip = tokio::task::spawn_blocking(move || -> AppResult<Vec<u8>> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (i, raw) in msgs.iter().enumerate() {
            let name = format!("{:03} {}.eml", i + 1, safe_name(&subject(raw), "message"));
            w.start_file(name, opts).map_err(|e| anyhow::anyhow!(e))?;
            w.write_all(raw).map_err(|e| anyhow::anyhow!(e))?;
        }
        Ok(w.finish().map_err(|e| anyhow::anyhow!(e))?.into_inner())
    })
    .await
    .map_err(|e| anyhow::anyhow!(e))??;
    download("application/zip", "messages.zip", Body::from(zip))
}

/// mbox line escaping (mboxrd): a body line starting with "From " (after any '>') gets
/// one more '>'.
fn mbox_entry(raw: &[u8], out: &mut Vec<u8>) {
    let sender = mail_parser::MessageParser::new()
        .parse_headers(raw)
        .and_then(|m| {
            m.from()
                .and_then(|a| a.first())
                .and_then(|a| a.address().map(str::to_owned))
        })
        .unwrap_or_else(|| "MAILER-DAEMON".into());
    out.extend_from_slice(
        format!(
            "From {sender} {}\n",
            chrono::Utc::now().format("%a %b %e %H:%M:%S %Y")
        )
        .as_bytes(),
    );
    for line in raw.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let gt = line.iter().take_while(|b| **b == b'>').count();
        if line[gt..].starts_with(b"From ") {
            out.push(b'>');
        }
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out.push(b'\n');
}

#[derive(Deserialize)]
pub struct FolderQuery {
    folder: String,
}

/// The whole folder as one mbox file, fetched and sent in chunks.
pub async fn export_folder(
    State(st): State<AppState>,
    auth: Auth,
    Query(q): Query<FolderQuery>,
) -> AppResult<Response> {
    let uids = {
        let mut c = st.pool.get(&auth).await?;
        let u = c.sorted(&q.folder, "ALL").await?;
        c.release();
        let mut u = (*u).clone();
        u.reverse(); // oldest first, as mail clients write mbox
        u
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(2);
    let folder = q.folder.clone();
    let st2 = st.clone();
    tokio::spawn(async move {
        for chunk in uids.chunks(25) {
            let mut buf = Vec::new();
            let res: AppResult<()> = async {
                let mut c = st2.pool.get(&auth).await?;
                ops::select(c.s(), &folder).await?;
                let fetched: Vec<_> = c
                    .s()
                    .uid_fetch(ops::uid_set(chunk)?, "(UID BODY.PEEK[])")
                    .await?
                    .try_collect()
                    .await?;
                c.release();
                for f in &fetched {
                    if let Some(body) = f.body() {
                        mbox_entry(body, &mut buf);
                    }
                }
                Ok(())
            }
            .await;
            let failed = res.is_err();
            let item = res
                .map(|_| buf)
                .map_err(|e| std::io::Error::other(e.to_string()));
            if tx.send(item).await.is_err() || failed {
                return;
            }
        }
    });
    let stream = tokio_stream_from(rx);
    let name = format!(
        "{}.mbox",
        safe_name(&crate::imap::utf7::decode(&q.folder), "folder")
    );
    download("application/mbox", &name, Body::from_stream(stream))
}

fn tokio_stream_from(
    mut rx: tokio::sync::mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
) -> impl futures::Stream<Item = Result<Vec<u8>, std::io::Error>> {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

// ---- Import --------------------------------------------------------------------------------

/// Messages in an upload: one .eml, an mbox, or a zip of .eml/.mbox files.
fn split_messages(name: &str, data: &[u8], out: &mut Vec<Vec<u8>>, skipped: &mut u32) {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".zip") || data.starts_with(b"PK\x03\x04") {
        let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(data)) else {
            *skipped += 1;
            return;
        };
        for i in 0..z.len().min(5000) {
            let Ok(mut f) = z.by_index(i) else { continue };
            if f.is_dir() {
                continue;
            }
            let inner = f.name().map(|n| n.into_owned()).unwrap_or_default();
            let mut buf = Vec::new();
            if std::io::Read::read_to_end(
                &mut std::io::Read::take(&mut f, MAX_IMPORT as u64),
                &mut buf,
            )
            .is_ok()
            {
                split_messages(&inner, &buf, out, skipped);
            }
        }
    } else if data.starts_with(b"From ") {
        let mut cur: Option<Vec<u8>> = None;
        let mut prev_blank = true;
        // A separator is "From <sender> <date … year>" at the start or after a blank line;
        // a body line that merely starts with "From " (unescaped, older mbox) is text.
        let separator = |line: &[u8]| {
            line.starts_with(b"From ")
                && String::from_utf8_lossy(line)
                    .split_whitespace()
                    .any(|w| w.len() == 4 && w.bytes().all(|b| b.is_ascii_digit()))
        };
        for line in data.split_inclusive(|b| *b == b'\n') {
            let blank = line.iter().all(|b| b.is_ascii_whitespace());
            if prev_blank && separator(line) {
                prev_blank = false;
                if let Some(m) = cur.take() {
                    out.push(m);
                }
                cur = Some(Vec::new());
                continue;
            }
            prev_blank = blank;
            if let Some(m) = cur.as_mut() {
                // Undo mboxrd quoting: ">From " → "From ", ">>From " → ">From ".
                let gt = line.iter().take_while(|b| **b == b'>').count();
                let l = if gt > 0 && line[gt..].starts_with(b"From ") {
                    &line[1..]
                } else {
                    line
                };
                m.extend_from_slice(l);
            }
        }
        if let Some(m) = cur {
            out.push(m);
        }
    } else if mail_parser::MessageParser::new()
        .parse_headers(data)
        .is_some_and(|m| m.from().is_some() || m.subject().is_some() || m.date().is_some())
    {
        out.push(data.to_vec());
    } else {
        *skipped += 1;
    }
}

pub async fn import_messages(
    State(st): State<AppState>,
    auth: Auth,
    mut form: Multipart,
) -> AppResult<Json<ImportResult>> {
    let mut folder = None;
    let mut msgs = Vec::new();
    let mut skipped = 0;
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        match field.name() {
            Some("folder") => {
                folder = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| AppError::BadRequest(e.to_string()))?,
                )
            }
            Some("file") => {
                let name = field.file_name().unwrap_or("upload").to_owned();
                let data = field
                    .bytes()
                    .await
                    .map_err(|_| AppError::BadRequest("file too large (50 MB max)".into()))?;
                split_messages(&name, &data, &mut msgs, &mut skipped);
            }
            _ => {}
        }
    }
    let folder = folder.ok_or_else(|| AppError::BadRequest("which folder?".into()))?;
    let mut c = st.pool.get(&auth).await?;
    let mut imported = 0;
    for m in msgs.iter().take(10_000) {
        // Normalise to CRLF, as IMAP APPEND expects.
        let crlf = if m.windows(2).any(|w| w == b"\r\n") {
            m.clone()
        } else {
            m.iter()
                .fold(Vec::with_capacity(m.len() + m.len() / 40), |mut v, &b| {
                    if b == b'\n' {
                        v.push(b'\r');
                    }
                    v.push(b);
                    v
                })
        };
        ops::append(c.s(), &folder, "(\\Seen)", &crlf).await?;
        imported += 1;
    }
    c.release();
    Ok(Json(ImportResult { imported, skipped }))
}

// ---- Contacts: vCard and CSV ----------------------------------------------------------------

#[derive(Deserialize)]
pub struct VcardQuery {
    group: Option<i64>,
}

/// vCard 3.0 of the address book (or one group), with groups as CATEGORIES and photos.
pub async fn contacts_export(
    State(st): State<AppState>,
    auth: Auth,
    Query(q): Query<VcardQuery>,
) -> AppResult<Response> {
    let mut contacts = crate::settings::contacts(&st.db, &auth.email, None).await?;
    let mut name = "contacts.vcf".to_owned();
    if let Some(g) = q.group {
        let groups = crate::settings::groups(&st.db, &auth.email).await?;
        let group = groups
            .iter()
            .find(|x| x.id == g)
            .ok_or(AppError::NotFound)?;
        contacts.retain(|c| group.members.contains(&c.id));
        name = format!("{}.vcf", safe_name(&group.name, "group"));
    }
    let (groups, photos) = crate::settings::export_extras(&st.db, &auth.email).await?;
    let mut out = String::new();
    for c in contacts {
        let g = groups.get(&c.id).map(Vec::as_slice).unwrap_or(&[]);
        let p = photos.get(&c.id).map(|(b, t)| (b.as_slice(), t.as_str()));
        out.push_str(&crate::vcard::write_vcard(&c, g, p));
    }
    download("text/vcard; charset=utf-8", &name, Body::from(out))
}

/// Saves one card: the first address is the main one. Its photo comes along, and its
/// groups when `with_groups`.
async fn save_card(
    st: &AppState,
    owner: &str,
    card: &crate::vcard::Card,
    with_groups: bool,
) -> AppResult<()> {
    let Some((email, more)) = card.emails.split_first() else {
        return Err(AppError::BadRequest("no address".into()));
    };
    let input = crate::types::ContactInput {
        id: None,
        name: card.name.clone(),
        email: email.clone(),
        emails: more.to_vec(),
        phones: card.phones.clone(),
        nickname: card.nickname.clone(),
        organization: card.organization.clone(),
        department: card.department.clone(),
        title: card.title.clone(),
        address: card.address.clone(),
        website: card.website.clone(),
        birthday: card.birthday.clone(),
        notes: card.notes.clone(),
    };
    let saved = crate::settings::save_contact(&st.db, owner, &input).await?;
    if let Some(photo) = &card.photo {
        // A photo the checks refuse is dropped; the contact itself is kept.
        let _ = crate::settings::set_photo(&st.db, owner, saved.id, Some(photo)).await;
    }
    if with_groups && !card.groups.is_empty() {
        crate::settings::add_to_groups(&st.db, owner, saved.id, &card.groups).await?;
    }
    Ok(())
}

async fn save_cards(
    st: &AppState,
    owner: &str,
    cards: &[crate::vcard::Card],
    with_groups: bool,
) -> AppResult<ImportResult> {
    let (mut imported, mut skipped) = (0, 0);
    for card in cards.iter().take(5000) {
        match save_card(st, owner, card, with_groups).await {
            Ok(()) => imported += 1,
            Err(AppError::BadRequest(_)) => skipped += 1,
            Err(e) => return Err(e),
        }
    }
    Ok(ImportResult { imported, skipped })
}

/// Import from vCard (.vcf) or CSV (Gmail, Outlook, or any file with a header row naming
/// its columns). Form fields: `file` (one or more), `groups` = "1" to bring group
/// assignments along (missing groups are created).
pub async fn contacts_import(
    State(st): State<AppState>,
    auth: Auth,
    mut form: Multipart,
) -> AppResult<Json<ImportResult>> {
    let mut cards = Vec::new();
    let mut with_groups = false;
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        match field.name() {
            Some("groups") => with_groups = field.text().await.unwrap_or_default() == "1",
            Some("file") => {
                let data = field
                    .bytes()
                    .await
                    .map_err(|_| AppError::BadRequest("file too large".into()))?;
                let text = String::from_utf8_lossy(&data);
                if text.to_ascii_uppercase().contains("BEGIN:VCARD") {
                    cards.extend(crate::vcard::parse_vcards(&text));
                } else {
                    cards.extend(crate::vcard::parse_csv(&text));
                }
            }
            _ => {}
        }
    }
    Ok(Json(
        save_cards(&st, &auth.email, &cards, with_groups).await?,
    ))
}

/// "Import contact" on a message with a vCard attached (Roundcube's vcard_attachments).
pub async fn contacts_import_attachment(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<crate::types::AttachmentRef>,
) -> AppResult<Json<ImportResult>> {
    let mut c = st.pool.get(&auth).await?;
    ops::select(c.s(), &r.folder).await?;
    let (raw, _) = ops::raw(c.s(), r.uid, true).await?;
    c.release();
    let a = tokio::task::spawn_blocking(move || mime::attachment(&raw, r.index))
        .await
        .map_err(|e| anyhow::anyhow!(e))?
        .ok_or(AppError::NotFound)?;
    if !mime::is_vcard(&a.content_type, &a.filename) {
        return Err(AppError::BadRequest(
            "that attachment is not a contact card".into(),
        ));
    }
    let cards = crate::vcard::parse_vcards(&String::from_utf8_lossy(&a.data));
    Ok(Json(save_cards(&st, &auth.email, &cards, false).await?))
}

/// A contact's photo. Served like attachment bytes: never as a page, own type only.
pub async fn contact_photo(
    State(st): State<AppState>,
    auth: Auth,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> AppResult<Response> {
    let (bytes, kind) = crate::settings::photo(&st.db, &auth.email, id).await?;
    Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, "private, max-age=300")
        .header("x-content-type-options", "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'; frame-ancestors 'none'",
        )
        .body(Body::from(bytes))
        .map_err(|e| anyhow::anyhow!(e).into())
}

/// Sets a contact's photo: the request body is the image (PNG, JPEG, GIF or WebP, ≤ 256 KB).
pub async fn contact_photo_set(
    State(st): State<AppState>,
    auth: Auth,
    axum::extract::Path(id): axum::extract::Path<i64>,
    body: axum::body::Bytes,
) -> AppResult<StatusCode> {
    crate::settings::set_photo(&st.db, &auth.email, id, Some(&body)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn contact_photo_delete(
    State(st): State<AppState>,
    auth: Auth,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> AppResult<StatusCode> {
    crate::settings::set_photo(&st.db, &auth.email, id, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Change password ----------------------------------------------------------------------

/// Through the mail server's admin API (PASSWORD_API_URL). The current password must match
/// the one this session signed in with. Afterwards this browser gets a fresh session and
/// every other session of the account is signed out.
pub async fn change_password(
    State(st): State<AppState>,
    auth: Auth,
    jar: axum_extra::extract::CookieJar,
    Json(r): Json<PasswordRequest>,
) -> AppResult<(axum_extra::extract::CookieJar, StatusCode)> {
    use sha2::{Digest, Sha256};
    let url = st
        .config
        .password_api_url
        .as_deref()
        .ok_or(AppError::NotFound)?;
    // Constant-time: compare digests.
    if Sha256::digest(r.current.as_bytes()) != Sha256::digest(auth.password.as_bytes()) {
        return Err(AppError::BadRequest(
            "your current password is not right".into(),
        ));
    }
    let new = r.new.as_str();
    if new.chars().count() < 10 {
        return Err(AppError::BadRequest("use at least 10 characters".into()));
    }
    if new.len() > 200 || new.chars().any(char::is_control) {
        return Err(AppError::BadRequest("that password can't be used".into()));
    }
    if new == auth.password {
        return Err(AppError::BadRequest("that is your current password".into()));
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| anyhow::anyhow!(e))?;
    let mut req = client
        .patch(format!("{url}/users/{}", urlencode(&auth.email)))
        .json(&serde_json::json!({ "password": new }));
    if let Some(k) = &st.config.password_api_key {
        req = req.bearer_auth(k);
    }
    let res = req
        .send()
        .await
        .map_err(|_| AppError::Unavailable("the password service is not responding".into()))?;
    if !res.status().is_success() {
        let msg = res
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "the mail server refused the new password".into());
        tracing::warn!(error = %msg, "password change refused");
        return Err(AppError::Mail(msg));
    }
    // Everything that holds the old password: sessions, the pooled connection, a password
    // kept for send later / snooze.
    sqlx::query("DELETE FROM sessions WHERE email = $1")
        .bind(&auth.email)
        .execute(&st.db)
        .await?;
    st.pool.remove(&auth.ukey).await;
    let fresh = crate::session::create(&st.db, &auth.email, new, st.config.cookie_secure).await?;
    crate::schedule::refresh(&st, &fresh.auth).await;
    Ok((jar.add(fresh.cookie), StatusCode::NO_CONTENT))
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses() {
        for ip in [
            "10.1.2.3",
            "127.0.0.1",
            "169.254.169.254",
            "192.168.1.1",
            "100.100.1.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "161.97.179.52", "2606:4700::1111"] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn mailto_links() {
        assert_eq!(
            parse_mailto("mailto:list@example.com?subject=Unsubscribe%20me&body=bye"),
            Some((
                "list@example.com".into(),
                "Unsubscribe me".into(),
                "bye".into()
            ))
        );
        assert_eq!(
            parse_mailto("mailto:list@example.com"),
            Some((
                "list@example.com".into(),
                "unsubscribe".into(),
                "unsubscribe".into()
            ))
        );
        assert!(parse_mailto("mailto:not an address").is_none());
    }

    #[test]
    fn mbox_round_trip() {
        let a = b"From: a@x\r\nSubject: one\r\n\r\nFrom here\r\n>From there\r\n".to_vec();
        // An unescaped body line in an old mbox isn't a separator either.
        let (mut loose, mut sk) = (Vec::new(), 0);
        split_messages(
            "o.mbox",
            b"From a@x Thu Jan  1 00:00:00 2026\nSubject: x\n\nFrom here on\n",
            &mut loose,
            &mut sk,
        );
        assert_eq!(loose.len(), 1);
        let b = b"From: b@x\r\nSubject: two\r\n\r\nhi\r\n".to_vec();
        let mut mbox = Vec::new();
        mbox_entry(&a, &mut mbox);
        mbox_entry(&b, &mut mbox);
        let (mut out, mut skipped) = (Vec::new(), 0);
        split_messages("x.mbox", &mbox, &mut out, &mut skipped);
        assert_eq!(out.len(), 2);
        let first = String::from_utf8(out[0].clone()).unwrap();
        assert!(
            first.contains("\nFrom here\n") && first.contains("\n>From there\n"),
            "{first}"
        );
    }
}
