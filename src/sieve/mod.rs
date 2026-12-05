//! Filters and the automatic reply, stored on the mail server as a Sieve script and
//! edited over ManageSieve (RFC 5804). One short connection per request: filters are
//! edited rarely, and this keeps no second long-lived connection per user.
//!
//! ManageSieve has no implicit-TLS port, so the connection starts in plain text and is
//! upgraded with STARTTLS; it never authenticates before TLS is up, so the password still
//! never crosses a plaintext socket.

pub mod script;

use std::{collections::BTreeSet, sync::Arc};

use base64::Engine;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use tokio_rustls::{TlsConnector, rustls::ClientConfig, rustls::pki_types::ServerName};

use crate::{
    config::Config,
    error::{AppError, AppResult},
    types::Filters,
};

/// Roundcube's script name, so both clients edit the same script when neither is active.
const SCRIPT: &str = "roundcube";
const MAX_RESPONSE: usize = 1024 * 1024;

fn unavailable() -> AppError {
    AppError::Unavailable("the filter server is not responding".into())
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Atom(String),
    Str(String),
}

/// One response: data lines, then the final `OK` / `NO` / `BYE` with its text.
struct Reply {
    lines: Vec<Vec<Item>>,
    ok: bool,
    message: String,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

struct Conn<S: Io> {
    io: BufReader<S>,
}

impl<S: Io> Conn<S> {
    async fn send(&mut self, line: &str) -> AppResult<()> {
        self.io
            .get_mut()
            .write_all(line.as_bytes())
            .await
            .map_err(|_| unavailable())?;
        self.io.get_mut().flush().await.map_err(|_| unavailable())
    }

    async fn reply(&mut self) -> AppResult<Reply> {
        let mut lines = Vec::new();
        let mut total = 0;
        loop {
            let mut items = Vec::new();
            loop {
                let mut raw = Vec::new();
                let n = self
                    .io
                    .read_until(b'\n', &mut raw)
                    .await
                    .map_err(|_| unavailable())?;
                total += n;
                if n == 0 || total > MAX_RESPONSE {
                    return Err(unavailable());
                }
                let text = String::from_utf8_lossy(&raw);
                let text = text.trim_end_matches(['\r', '\n']);
                let literal = parse_line(text, &mut items)?;
                match literal {
                    Some(len) => {
                        if len > MAX_RESPONSE {
                            return Err(unavailable());
                        }
                        let mut buf = vec![0; len];
                        self.io
                            .read_exact(&mut buf)
                            .await
                            .map_err(|_| unavailable())?;
                        total += len;
                        items.push(Item::Str(String::from_utf8_lossy(&buf).into_owned()));
                        // The line continues after the literal.
                    }
                    None => break,
                }
            }
            let status = match items.first() {
                Some(Item::Atom(a)) => a.to_ascii_uppercase(),
                _ => String::new(),
            };
            if matches!(status.as_str(), "OK" | "NO" | "BYE") {
                // The last string after the status word: `NO (CODE) "text"`.
                let message = items[1..]
                    .iter()
                    .rev()
                    .find_map(|i| match i {
                        Item::Str(s) => Some(s.clone()),
                        Item::Atom(_) => None,
                    })
                    .unwrap_or_default();
                return Ok(Reply {
                    lines,
                    ok: status == "OK",
                    message,
                });
            }
            if !items.is_empty() {
                lines.push(items);
            }
        }
    }

    async fn command(&mut self, line: &str) -> AppResult<Reply> {
        self.send(line).await?;
        self.reply().await
    }

    async fn ok(&mut self, line: &str) -> AppResult<Reply> {
        let r = self.command(line).await?;
        if !r.ok {
            return Err(AppError::Mail(if r.message.is_empty() {
                "the filter server refused the request".into()
            } else {
                r.message
            }));
        }
        Ok(r)
    }
}

/// Tokens of one line into `items`; `Some(n)` when it ends with a literal `{n}` to read.
fn parse_line(text: &str, items: &mut Vec<Item>) -> AppResult<Option<usize>> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b' ' => i += 1,
            b'"' => {
                i += 1;
                let mut s = Vec::new();
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        i += 1;
                    }
                    s.push(b[i]);
                    i += 1;
                }
                i += 1;
                items.push(Item::Str(String::from_utf8_lossy(&s).into_owned()));
            }
            b'{' => {
                let end = text[i..].find('}').ok_or_else(unavailable)? + i;
                let n = text[i + 1..end]
                    .trim_end_matches('+')
                    .parse()
                    .map_err(|_| unavailable())?;
                return Ok(Some(n));
            }
            b'(' => {
                // Response code, e.g. (WARNINGS) or (TAG "x"): skip it.
                let end = text[i..].find(')').map_or(b.len(), |e| e + i + 1);
                i = end;
            }
            _ => {
                let end = text[i..].find(' ').map_or(b.len(), |e| e + i);
                items.push(Item::Atom(text[i..end].to_owned()));
                i = end;
            }
        }
    }
    Ok(None)
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn literal(s: &str) -> String {
    format!("{{{}+}}\r\n{s}", s.len())
}

pub struct Sieve {
    host: String,
    port: u16,
    tls_name: String,
    tls: Arc<ClientConfig>,
    timeout: std::time::Duration,
}

/// A signed-in session over TLS.
struct Session {
    conn: Conn<tokio_rustls::client::TlsStream<TcpStream>>,
}

impl Sieve {
    pub fn new(cfg: &Config) -> Option<Self> {
        let host = cfg.sieve_host.clone()?;
        Some(Self {
            tls_name: cfg.sieve_tls_name.clone().unwrap_or_else(|| host.clone()),
            host,
            port: cfg.sieve_port,
            tls: crate::imap::tls_config(cfg.tls_accept_invalid_certs),
            timeout: cfg.mail_timeout,
        })
    }

    async fn login(&self, user: &str, pass: &str) -> AppResult<Session> {
        let tcp = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "sieve connect");
                unavailable()
            })?;
        let mut plain = Conn {
            io: BufReader::new(tcp),
        };
        let greeting = plain.reply().await?;
        if !has(&greeting, "STARTTLS") {
            return Err(AppError::Mail(
                "the filter server does not offer TLS; refusing to send the password".into(),
            ));
        }
        plain.ok("STARTTLS\r\n").await?;
        let name = ServerName::try_from(self.tls_name.clone())
            .map_err(|e| AppError::Mail(format!("server name: {e}")))?;
        let stream = TlsConnector::from(self.tls.clone())
            .connect(name, plain.io.into_inner())
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "sieve tls");
                unavailable()
            })?;
        let mut conn = Conn {
            io: BufReader::new(stream),
        };
        // RFC 5804 §2.2: the server repeats its capabilities after STARTTLS.
        let caps = conn.reply().await?;
        if !sasl(&caps).iter().any(|m| m.eq_ignore_ascii_case("PLAIN")) {
            return Err(AppError::Mail(
                "the filter server does not accept password sign-in".into(),
            ));
        }
        let token = base64::engine::general_purpose::STANDARD.encode(format!("\0{user}\0{pass}"));
        let r = conn
            .command(&format!("AUTHENTICATE \"PLAIN\" {}\r\n", quoted(&token)))
            .await?;
        if !r.ok {
            return Err(AppError::Mail(
                "the filter server did not accept your password".into(),
            ));
        }
        Ok(Session { conn })
    }

    async fn with<T>(
        &self,
        user: &str,
        pass: &str,
        f: impl AsyncFnOnce(&mut Session) -> AppResult<T>,
    ) -> AppResult<T> {
        let work = async {
            let mut s = self.login(user, pass).await?;
            let out = f(&mut s).await;
            let _ = s.conn.send("LOGOUT\r\n").await;
            out
        };
        tokio::time::timeout(self.timeout, work)
            .await
            .map_err(|_| unavailable())?
    }

    pub async fn load(&self, user: &str, pass: &str) -> AppResult<Filters> {
        self.with(user, pass, async |s| {
            Ok(script::parse(&s.current().await?.1).filters)
        })
        .await
    }

    /// Writes `f` over the current script and makes it active. Returns what was stored.
    pub async fn save(&self, user: &str, pass: &str, mut f: Filters) -> AppResult<Filters> {
        script::validate(&mut f)?;
        self.with(user, pass, async |s| {
            let (name, text, active) = s.current_full().await?;
            let requires: BTreeSet<String> = script::parse(&text).requires;
            let new = script::generate(&f, &requires);
            let r = s
                .conn
                .command(&format!(
                    "PUTSCRIPT {} {}\r\n",
                    quoted(&name),
                    literal(&new)
                ))
                .await?;
            if !r.ok {
                return Err(AppError::BadRequest(format!(
                    "the mail server rejected the filters: {}",
                    r.message
                )));
            }
            if !active {
                s.conn
                    .ok(&format!("SETACTIVE {}\r\n", quoted(&name)))
                    .await?;
            }
            Ok(script::parse(&new).filters)
        })
        .await
    }
}

impl Session {
    async fn current(&mut self) -> AppResult<(String, String)> {
        let (n, t, _) = self.current_full().await?;
        Ok((n, t))
    }

    /// The script to edit: the active one, else ours if it exists, else a new one.
    /// Returns (name, text, is active).
    async fn current_full(&mut self) -> AppResult<(String, String, bool)> {
        let list = self.conn.ok("LISTSCRIPTS\r\n").await?;
        let mut active = None;
        let mut names = Vec::new();
        for line in &list.lines {
            if let Some(Item::Str(name)) = line.first() {
                names.push(name.clone());
                if line
                    .get(1)
                    .is_some_and(|i| *i == Item::Atom("ACTIVE".into()))
                {
                    active = Some(name.clone());
                }
            }
        }
        let (name, is_active) = match active {
            Some(a) => (a, true),
            None => (SCRIPT.to_owned(), false),
        };
        if !names.contains(&name) {
            return Ok((name, String::new(), is_active));
        }
        let r = self
            .conn
            .ok(&format!("GETSCRIPT {}\r\n", quoted(&name)))
            .await?;
        let text = r
            .lines
            .iter()
            .flatten()
            .find_map(|i| match i {
                Item::Str(s) => Some(s.clone()),
                Item::Atom(_) => None,
            })
            .unwrap_or_default();
        Ok((name, text, is_active))
    }
}

fn has(r: &Reply, cap: &str) -> bool {
    r.lines
        .iter()
        .any(|l| matches!(l.first(), Some(Item::Str(s)) if s.eq_ignore_ascii_case(cap)))
}

fn sasl(r: &Reply) -> Vec<String> {
    r.lines
        .iter()
        .find(|l| matches!(l.first(), Some(Item::Str(s)) if s.eq_ignore_ascii_case("SASL")))
        .and_then(|l| match l.get(1) {
            Some(Item::Str(s)) => Some(s.split_whitespace().map(str::to_owned).collect()),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_replies_with_literals() {
        let wire = b"\"IMPLEMENTATION\" \"Dovecot\"\r\n\"SASL\" \"PLAIN LOGIN\"\r\n\"STARTTLS\"\r\nOK \"ready\"\r\n{11}\r\nrequire \"x\"\r\nOK (WARNINGS) \"done\"\r\nNO \"bad \\\"script\\\"\"\r\n";
        let (client, mut server) = tokio::io::duplex(4096);
        server.write_all(wire).await.unwrap();
        let mut c = Conn {
            io: BufReader::new(client),
        };
        let caps = c.reply().await.unwrap();
        assert!(caps.ok && has(&caps, "starttls"));
        assert_eq!(sasl(&caps), ["PLAIN", "LOGIN"]);
        let get = c.reply().await.unwrap();
        assert!(get.ok);
        assert_eq!(get.message, "done");
        assert_eq!(get.lines, vec![vec![Item::Str("require \"x\"".into())]]);
        let no = c.reply().await.unwrap();
        assert!(!no.ok);
        assert_eq!(no.message, "bad \"script\"");
    }
}
