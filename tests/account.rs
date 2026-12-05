//! Changing the password and auto sign-out, against the dev stack (dave@example.test):
//! `WEBMAIL_IT=1 cargo test --test account`. A separate test binary, so it never runs at the
//! same time as tests/integration.rs: a password change makes the mail server reload its
//! accounts, which briefly drops every IMAP connection.
//! Skipped (passes trivially) without WEBMAIL_IT=1 so plain `cargo test` needs no services.

use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{Request, Response, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use webmail::{AppState, app, config::Config, db};

struct Client {
    app: Router,
    cookie: String,
    csrf: String,
}

impl Client {
    async fn login(app: &Router, email: &str, password: &str) -> Result<Client, u16> {
        let res = app
            .clone()
            .oneshot(
                Request::post("/api/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({"email": email, "password": password}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        if !res.status().is_success() {
            return Err(res.status().as_u16());
        }
        let cookie = res.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let body = json_body(res).await;
        Ok(Client {
            app: app.clone(),
            cookie,
            csrf: body["csrf"].as_str().unwrap().to_owned(),
        })
    }

    async fn req(&self, method: &str, path: &str, body: Option<Value>) -> Response<Body> {
        let mut r = Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, &self.cookie)
            .header("x-csrf-token", &self.csrf);
        if body.is_some() {
            r = r.header(header::CONTENT_TYPE, "application/json");
        }
        let body = body.map_or(Body::empty(), |b| Body::from(b.to_string()));
        self.app
            .clone()
            .oneshot(r.body(body).unwrap())
            .await
            .unwrap()
    }

    async fn get(&self, path: &str) -> Value {
        let res = self.req("GET", path, None).await;
        assert!(res.status().is_success(), "GET {path}: {}", res.status());
        json_body(res).await
    }

    async fn post(&self, path: &str, body: Value) -> u16 {
        let res = self.req("POST", path, Some(body)).await;
        let status = res.status().as_u16();
        if status >= 400 {
            panic!(
                "POST {path}: {status} {}",
                String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes())
            );
        }
        status
    }
}

async fn json_body(res: Response<Body>) -> Value {
    serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

/// A stand-in for dms-admin's `PATCH /api/users/{email}`: checks the bearer key and changes
/// the password on the dev mail server with docker-mailserver's own `setup` script.
async fn fake_password_api() -> String {
    use axum::{extract::Path, http::HeaderMap, routing::patch};
    async fn update(
        Path(email): Path<String>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> (axum::http::StatusCode, Json<Value>) {
        if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer test-key") {
            return (
                axum::http::StatusCode::UNAUTHORIZED,
                Json(json!({"ok": false, "error": "bad key"})),
            );
        }
        let pw = body["password"].as_str().unwrap_or_default().to_owned();
        let ok = tokio::process::Command::new("docker")
            .args([
                "exec",
                "webmail-dev-mail-1",
                "setup",
                "email",
                "update",
                &email,
                &pw,
            ])
            .status()
            .await
            .is_ok_and(|s| s.success());
        if ok {
            (axum::http::StatusCode::OK, Json(json!({"ok": true})))
        } else {
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"ok": false, "error": "setup failed"})),
            )
        }
    }
    use axum::Json;
    let app = Router::new().route("/api/users/{email}", patch(update));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}/api")
}

#[tokio::test]
async fn password_and_sign_out() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let mut config = Config::from_env().unwrap();
    config.password_api_url = Some(fake_password_api().await);
    config.password_api_key = Some("test-key".into());
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool.clone()));
    // ---- Auto sign-out: the preference reaches the session; idle past it, signed out.
    // Dave's account only: this and the password change sign sessions out, and the other
    // suites use alice and bob at the same time.
    let carol = Client::login(&app, "dave@example.test", "davepass")
        .await
        .unwrap();
    let mut p = carol.get("/api/prefs").await;
    p["auto_logout_minutes"] = json!(15);
    carol.post("/api/prefs", p.clone()).await;
    sqlx::query("UPDATE sessions SET last_seen_at = now() - interval '20 minutes' WHERE email = 'dave@example.test' AND idle_minutes = 15")
        .execute(&pool).await.unwrap();
    assert_eq!(
        carol.req("GET", "/api/session", None).await.status(),
        401,
        "signed out after 15 idle minutes"
    );
    let dave = Client::login(&app, "dave@example.test", "davepass")
        .await
        .unwrap();
    let mut p = dave.get("/api/prefs").await;
    p["auto_logout_minutes"] = json!(0);
    dave.post("/api/prefs", p).await;

    // ---- Change password: wrong current refused; then new works, old doesn't, other
    // sessions are out; and back again.
    let res = dave
        .req(
            "POST",
            "/api/password",
            Some(json!({"current": "nope", "new": "brand-new-pass-1"})),
        )
        .await;
    assert_eq!(res.status(), 400);
    let other = Client::login(&app, "dave@example.test", "davepass")
        .await
        .unwrap();
    let res = dave
        .req(
            "POST",
            "/api/password",
            Some(json!({"current": "davepass", "new": "brand-new-pass-1"})),
        )
        .await;
    assert_eq!(
        res.status(),
        204,
        "{}",
        String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes())
    );
    assert_eq!(
        other.req("GET", "/api/session", None).await.status(),
        401,
        "other sessions signed out"
    );
    let mut ok = None;
    for _ in 0..30 {
        if let Ok(c) = Client::login(&app, "dave@example.test", "brand-new-pass-1").await {
            ok = Some(c);
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let dave2 = ok.expect("the new password works");
    assert!(
        Client::login(&app, "dave@example.test", "davepass")
            .await
            .is_err(),
        "old one doesn't"
    );
    let res = dave2
        .req(
            "POST",
            "/api/password",
            Some(json!({"current": "brand-new-pass-1", "new": "davepass-restored"})),
        )
        .await;
    assert_eq!(res.status(), 204);
    // The dev account's real password is "davepass" (8 chars, under the 10 minimum): reset it
    // directly so other suites keep working.
    let st = tokio::process::Command::new("docker")
        .args([
            "exec",
            "webmail-dev-mail-1",
            "setup",
            "email",
            "update",
            "dave@example.test",
            "davepass",
        ])
        .status()
        .await
        .unwrap();
    assert!(st.success());
    for _ in 0..30 {
        if Client::login(&app, "dave@example.test", "davepass")
            .await
            .is_ok()
        {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!("dave's dev password was not restored");
}
