use std::{net::SocketAddr, time::Duration};

use anyhow::{Context, Result};

/// Runtime configuration, read once from the environment at startup.
#[derive(Clone, Debug)]
pub struct Config {
    pub listen: SocketAddr,
    pub database_url: String,
    /// Shown in the UI and the User-Agent header of sent mail.
    pub app_name: String,
    /// Where users can get this program's source (AGPL-3.0 §13). Point it at your fork if
    /// you run a modified version.
    pub source_url: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    /// ManageSieve server for filters and the automatic reply (SIEVE_HOST); `None` hides them.
    pub sieve_host: Option<String>,
    pub sieve_port: u16,
    /// Name the sieve server's certificate is checked against (SIEVE_TLS_NAME, default
    /// SIEVE_HOST) — for reaching it by an internal address that the certificate doesn't name.
    pub sieve_tls_name: Option<String>,
    /// Where passwords are changed (PASSWORD_API_URL): an API with `PATCH {url}/users/{email}`
    /// taking `{"password": "…"}`, as docker-mailserver's dms-admin offers. `None` hides it.
    pub password_api_url: Option<String>,
    /// Bearer token for that API (PASSWORD_API_KEY).
    pub password_api_key: Option<String>,
    /// Key (32 bytes, base64) that encrypts the stored passwords send-later and snooze need
    /// while something is pending (SCHEDULE_KEY); `None` hides both features.
    pub schedule_key: Option<[u8; 32]>,
    /// Dev only (dev/compose.yml uses a self-signed cert). Never set in the cluster.
    pub tls_accept_invalid_certs: bool,
    /// Off only for plain-http local development.
    pub cookie_secure: bool,
    /// How long an API call may wait on the mail server before giving up (MAIL_TIMEOUT_SECS).
    /// Sending and attachment transfers get four times this.
    pub mail_timeout: Duration,
    /// Memory for parsed, sanitized messages (MESSAGE_CACHE_MB; 0 disables).
    pub message_cache_bytes: usize,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            listen: var_or("LISTEN_ADDR", "0.0.0.0:8080")
                .parse()
                .context("LISTEN_ADDR")?,
            database_url: required("DATABASE_URL")?,
            app_name: var_or("APP_NAME", "Webmail"),
            source_url: var_or("SOURCE_URL", "https://github.com/orshih6/webmail"),
            // Implicit TLS only (IMAPS / SMTPS): credentials never cross a plaintext socket.
            imap_host: required("IMAP_HOST")?,
            imap_port: var_or("IMAP_PORT", "993").parse().context("IMAP_PORT")?,
            smtp_host: required("SMTP_HOST")?,
            smtp_port: var_or("SMTP_PORT", "465").parse().context("SMTP_PORT")?,
            sieve_host: optional("SIEVE_HOST"),
            sieve_port: var_or("SIEVE_PORT", "4190").parse().context("SIEVE_PORT")?,
            sieve_tls_name: optional("SIEVE_TLS_NAME"),
            password_api_url: optional("PASSWORD_API_URL")
                .map(|u| u.trim_end_matches('/').to_owned()),
            password_api_key: optional("PASSWORD_API_KEY"),
            schedule_key: optional("SCHEDULE_KEY")
                .map(|k| {
                    use base64::Engine;
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(k.trim())
                        .context("SCHEDULE_KEY is not base64")?;
                    <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| {
                        anyhow::anyhow!("SCHEDULE_KEY must be 32 bytes (openssl rand -base64 32)")
                    })
                })
                .transpose()?,
            tls_accept_invalid_certs: var_or("TLS_ACCEPT_INVALID_CERTS", "0") == "1",
            cookie_secure: var_or("COOKIE_SECURE", "1") != "0",
            message_cache_bytes: var_or("MESSAGE_CACHE_MB", "64")
                .parse::<usize>()
                .context("MESSAGE_CACHE_MB")?
                * 1024
                * 1024,
            mail_timeout: Duration::from_secs(
                var_or("MAIL_TIMEOUT_SECS", "30")
                    .parse()
                    .context("MAIL_TIMEOUT_SECS")?,
            ),
        })
    }
}

fn required(key: &str) -> Result<String> {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .with_context(|| format!("{key} is required"))
}

fn optional(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn var_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_owned())
}
