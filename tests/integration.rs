//! End-to-end against the dev stack: `dev/up.sh && source dev/dev.env && WEBMAIL_IT=1 cargo test --test integration`.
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

    async fn list(&self, folder: &str, q: &str) -> Vec<Value> {
        let path = format!("/api/messages?folder={}&q={}", enc(folder), enc(q));
        self.get(&path).await["messages"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// Polls until a message with `subject` appears in `folder` (delivery is asynchronous).
    async fn wait_for(&self, folder: &str, subject: &str) -> Value {
        for _ in 0..60 {
            if let Some(m) = self
                .list(folder, subject)
                .await
                .into_iter()
                .find(|m| m["subject"] == subject)
            {
                return m;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        panic!("{subject} never arrived in {folder}");
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn json_body(res: Response<Body>) -> Value {
    serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

fn compose(to: &str, subject: &str, text: &str) -> Value {
    json!({"to": to, "cc": "", "bcc": "", "subject": subject, "text": text, "uploads": [],
           "keep": null, "in_reply_to": null, "references": [], "reply_of": null,
           "forward_of": null, "draft": null})
}

#[tokio::test]
async fn full_mail_flow() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool));
    let tag: u32 = rand::random();

    // Sign-in: wrong password is a 401, right one works, CSRF is enforced.
    assert_eq!(
        Client::login(&app, "alice@example.test", "wrong")
            .await
            .err(),
        Some(401)
    );
    let alice = Client::login(&app, "alice@example.test", "alicepass")
        .await
        .unwrap();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();
    let no_csrf = Client {
        app: app.clone(),
        cookie: alice.cookie.clone(),
        csrf: "x".into(),
    };
    assert_eq!(
        no_csrf
            .req("POST", "/api/messages/flag", Some(json!({})))
            .await
            .status(),
        403
    );

    // Folders with special-use roles.
    let folders = alice.get("/api/folders").await;
    let specials: Vec<&str> = folders
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["special"].as_str())
        .collect();
    for s in ["inbox", "sent", "drafts", "trash", "junk"] {
        assert!(specials.contains(&s), "missing {s}: {folders}");
    }

    // Live updates: subscribe before mail arrives.
    let events = bob.req("GET", "/api/events", None).await;
    assert_eq!(events.status(), 200);
    let mut events = events.into_body();
    tokio::time::sleep(Duration::from_secs(1)).await; // let IDLE start

    // Upload an attachment and send alice → bob (with a non-ASCII subject).
    let boundary = "XyZ";
    let form = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"notes.txt\"\r\nContent-Type: text/plain\r\n\r\nattached bytes\r\n--{boundary}--\r\n"
    );
    let res = alice
        .app
        .clone()
        .oneshot(
            Request::post("/api/uploads")
                .header(header::COOKIE, &alice.cookie)
                .header("x-csrf-token", &alice.csrf)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(form))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let upload = json_body(res).await;

    let subject = format!("Сайн уу {tag}");
    let mut msg = compose("Bob <bob@example.test>", &subject, "Hello Bob");
    msg["uploads"] = json!([upload["id"]]);
    alice.post("/api/send", msg).await;

    // Bob is told about it over SSE.
    let frame = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let f = events.frame().await.expect("stream open").unwrap();
            if let Some(d) = f.data_ref()
                && String::from_utf8_lossy(d).contains("event: change")
            {
                return String::from_utf8_lossy(d).into_owned();
            }
        }
    })
    .await
    .expect("change event within 30s");
    assert!(frame.contains("INBOX"));

    // Bob lists, opens (marks read), downloads the attachment.
    let row = bob.wait_for("INBOX", &subject).await;
    assert_eq!(row["from"]["email"], "alice@example.test");
    assert_eq!(row["has_attachments"], true);
    assert_eq!(row["flags"]["seen"], false);
    let uid = row["uid"].as_u64().unwrap();
    let detail = bob
        .get(&format!("/api/message?folder=INBOX&uid={uid}"))
        .await;
    assert_eq!(detail["text"].as_str().unwrap().trim(), "Hello Bob");
    assert_eq!(detail["attachments"][0]["filename"], "notes.txt");
    let res = bob
        .req(
            "GET",
            &format!(
                "/api/attachment?folder=INBOX&uid={uid}&index={}",
                detail["attachments"][0]["index"]
            ),
            None,
        )
        .await;
    assert!(
        res.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(
        res.into_body().collect().await.unwrap().to_bytes().as_ref(),
        b"attached bytes"
    );
    // Fetching a message never marks it read; the reader marks it explicitly.
    assert_eq!(
        bob.wait_for("INBOX", &subject).await["flags"]["seen"],
        false
    );
    bob.post(
        "/api/messages/flag",
        json!({"folder": "INBOX", "uids": [uid], "flag": "seen", "value": true}),
    )
    .await;
    assert_eq!(bob.wait_for("INBOX", &subject).await["flags"]["seen"], true);

    // Search finds it by a body word; flags toggle.
    assert!(
        bob.list("INBOX", "Hello")
            .await
            .iter()
            .any(|m| m["uid"].as_u64() == Some(uid))
    );
    bob.post(
        "/api/messages/flag",
        json!({"folder": "INBOX", "uids": [uid], "flag": "flagged", "value": true}),
    )
    .await;
    assert_eq!(
        bob.wait_for("INBOX", &subject).await["flags"]["flagged"],
        true
    );

    // Reply: threads with the original, marks it answered, lands in alice's Sent and INBOX.
    let mid = detail["message_id"].as_str().unwrap();
    let mut reply = compose("alice@example.test", &format!("Re: {subject}"), "Hi Alice");
    reply["in_reply_to"] = json!(mid);
    reply["references"] = json!([mid]);
    reply["reply_of"] = json!({"folder": "INBOX", "uid": uid});
    bob.post("/api/send", reply).await;
    assert_eq!(
        bob.wait_for("INBOX", &subject).await["flags"]["answered"],
        true
    );
    let got = alice.wait_for("INBOX", &format!("Re: {subject}")).await;
    let sent = alice.wait_for("Sent", &subject).await;
    assert_eq!(
        got["thread_key"], sent["thread_key"],
        "reply threads with the original"
    );

    // Conversation view from the reply in alice's INBOX includes her original in Sent.
    let t = alice
        .get(&format!("/api/thread?folder=INBOX&uid={}", got["uid"]))
        .await;
    let items = t["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{t}");
    assert_eq!(items[0]["folder"], "Sent", "oldest first");
    assert_eq!(items[0]["message"]["subject"], subject);
    assert_eq!(items[1]["folder"], "INBOX");

    // Draft: save, re-save replaces it, send removes it.
    let draft_subject = format!("draft {tag}");
    let res = alice
        .req(
            "POST",
            "/api/drafts",
            Some(compose("", &draft_subject, "v1")),
        )
        .await;
    let d1 = json_body(res).await["draft"].clone();
    let mut v2 = compose("bob@example.test", &draft_subject, "v2");
    v2["draft"] = d1.clone();
    let res = alice.req("POST", "/api/drafts", Some(v2.clone())).await;
    let d2 = json_body(res).await["draft"].clone();
    assert_ne!(d1["uid"], d2["uid"]);
    assert_eq!(alice.list("Drafts", &draft_subject).await.len(), 1);
    v2["draft"] = d2;
    alice.post("/api/send", v2).await;
    assert_eq!(alice.list("Drafts", &draft_subject).await.len(), 0);

    // Move reports destination UIDs, so moving back (Undo) needs no searching.
    let res = bob
        .req(
            "POST",
            "/api/messages/delete",
            Some(json!({"folder": "INBOX", "uids": [uid]})),
        )
        .await;
    let moved = json_body(res).await;
    assert_eq!(moved["to"], "Trash");
    assert_eq!(moved["uids"].as_array().unwrap().len(), 1);
    let res = bob
        .req(
            "POST",
            "/api/messages/move",
            Some(json!({"folder": "Trash", "uids": moved["uids"], "to": "INBOX"})),
        )
        .await;
    let back = json_body(res).await;
    assert_eq!(back["to"], "INBOX");
    let uid = back["uids"][0].as_u64().unwrap();
    assert_eq!(
        bob.wait_for("INBOX", &subject).await["uid"].as_u64(),
        Some(uid),
        "undo restored it"
    );

    // Junk, then delete → Trash, then empty Trash.
    bob.post(
        "/api/messages/junk",
        json!({"folder": "INBOX", "uids": [uid]}),
    )
    .await;
    let in_junk = bob.wait_for("Junk", &subject).await;
    bob.post(
        "/api/messages/delete",
        json!({"folder": "Junk", "uids": [in_junk["uid"]]}),
    )
    .await;
    bob.wait_for("Trash", &subject).await;
    let res = bob
        .req(
            "POST",
            "/api/folders/empty",
            Some(json!({"folder": "INBOX"})),
        )
        .await;
    assert_eq!(res.status(), 400, "INBOX can never be emptied");
    bob.post("/api/folders/empty", json!({"folder": "Trash"}))
        .await;
    assert!(bob.list("Trash", "").await.is_empty());

    // Sign-out kills the session.
    bob.post("/api/logout", json!({})).await;
    assert_eq!(bob.req("GET", "/api/folders", None).await.status(), 401);
}

#[tokio::test]
async fn settings_identities_contacts() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool));
    let tag: u32 = rand::random();
    let alice = Client::login(&app, "alice@example.test", "alicepass")
        .await
        .unwrap();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();

    // Prefs: an empty save restores the defaults; then round-trip and clamping.
    alice.post("/api/prefs", json!({})).await;
    // Start with an empty address book (other suites, e.g. the browser walkthrough, save to it).
    for c in alice.get("/api/contacts").await.as_array().unwrap() {
        alice
            .req("DELETE", &format!("/api/contacts/{}", c["id"]), None)
            .await;
    }
    let p = alice.get("/api/prefs").await;
    assert_eq!(p["page_size"], 50);
    let res = alice
        .req("POST", "/api/prefs", Some(json!({"page_size": 5000, "conversations": false, "theme": "dark", "remote_images": "contacts"})))
        .await;
    let saved = json_body(res).await;
    assert_eq!(saved["page_size"], 200, "clamped");
    assert_eq!(alice.get("/api/prefs").await["theme"], "dark");

    // Identity: name + Reply-To land in the sent message; From stays the login address.
    let res = alice
        .req("POST", "/api/identities", Some(json!({"id": null, "name": format!("Alice {tag}"), "reply_to": "help@example.test", "signature": "-- \nAlice", "is_default": true})))
        .await;
    let ids = json_body(res).await;
    let id = ids
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == format!("Alice {tag}"))
        .unwrap()["id"]
        .clone();
    assert_eq!(ids[0]["email"], "alice@example.test");
    let res = alice
        .req("POST", "/api/identities", Some(json!({"id": null, "name": "x", "reply_to": "not an address", "signature": "", "is_default": false})))
        .await;
    assert_eq!(res.status(), 400);

    let subject = format!("identity test {tag}");
    let mut msg = compose(&format!("Bobby {tag} <bob@example.test>"), &subject, "hi");
    msg["identity"] = id.clone();
    alice.post("/api/send", msg).await;
    let row = bob.wait_for("INBOX", &subject).await;
    assert_eq!(row["from"]["name"], format!("Alice {tag}"));
    assert_eq!(row["from"]["email"], "alice@example.test");
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={}", row["uid"]))
        .await;
    assert_eq!(d["reply_to"][0]["email"], "help@example.test");

    // The recipient was collected and autocompletes; it is not in the saved book yet.
    let hits = alice.get("/api/contacts?q=bob@exam").await;
    let bobc = hits
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["email"] == "bob@example.test")
        .expect("collected")
        .clone();
    assert_eq!(bobc["saved"], false);
    assert!(
        !alice
            .get("/api/contacts")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["email"] == "bob@example.test")
    );

    // Saving promotes it; it is per-account.
    let res = alice
        .req(
            "POST",
            "/api/contacts",
            Some(json!({"id": null, "name": "Bob B", "email": "bob@example.test"})),
        )
        .await;
    let saved = json_body(res).await;
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["id"], bobc["id"], "same row, promoted");
    assert!(
        alice
            .get("/api/contacts")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["email"] == "bob@example.test")
    );
    assert!(
        !bob.get("/api/contacts?q=bob@example")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == saved["id"])
    );

    // Bob cannot modify or delete Alice's rows by id.
    let res = bob
        .req(
            "POST",
            "/api/contacts",
            Some(json!({"id": saved["id"], "name": "hacked", "email": "x@example.test"})),
        )
        .await;
    assert_eq!(res.status(), 404);
    let res = bob
        .req("DELETE", &format!("/api/contacts/{}", saved["id"]), None)
        .await;
    assert_eq!(res.status(), 204, "no-op for someone else's id");
    assert!(
        alice
            .get("/api/contacts")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == saved["id"])
    );
    let res = bob
        .req("DELETE", &format!("/api/identities/{id}"), None)
        .await;
    let left = json_body(res).await;
    assert!(
        left.as_array()
            .unwrap()
            .iter()
            .all(|i| i["email"] == "bob@example.test")
    );
    assert!(
        alice
            .get("/api/identities")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == id)
    );

    // Clean up so reruns start from the same state.
    alice
        .req("DELETE", &format!("/api/identities/{id}"), None)
        .await;
    alice
        .req("DELETE", &format!("/api/contacts/{}", saved["id"]), None)
        .await;
    alice.req("POST", "/api/prefs", Some(json!({}))).await;
}

#[tokio::test]
async fn folder_management() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool));
    let tag: u32 = rand::random();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();
    let names = |v: Value| -> Vec<(String, String)> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["path"].as_str().unwrap().to_owned(),
                    f["name"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };

    // Create a non-ASCII top-level folder and a child.
    let top = format!("Төсөл {tag}");
    bob.post("/api/folders/create", json!({"parent": null, "name": top}))
        .await;
    let fs = names(bob.get("/api/folders").await);
    let (top_path, _) = fs.iter().find(|(_, n)| *n == top).expect("created").clone();
    assert_ne!(top_path, top, "stored in modified UTF-7 on the wire");
    bob.post(
        "/api/folders/create",
        json!({"parent": top_path, "name": "Child"}),
    )
    .await;
    let child_path = format!("{top_path}.Child");
    assert!(
        names(bob.get("/api/folders").await)
            .iter()
            .any(|(p, _)| *p == child_path)
    );

    // Duplicates and bad names are refused with a reason.
    let res = bob
        .req(
            "POST",
            "/api/folders/create",
            Some(json!({"parent": null, "name": top})),
        )
        .await;
    assert_eq!(res.status(), 400);
    let res = bob
        .req(
            "POST",
            "/api/folders/create",
            Some(json!({"parent": null, "name": "a.b"})),
        )
        .await;
    assert_eq!(res.status(), 400);

    // System folders are protected; a parent with children cannot be deleted.
    for f in ["INBOX", "Sent", "Trash"] {
        let res = bob
            .req("POST", "/api/folders/delete", Some(json!({"folder": f})))
            .await;
        assert_eq!(res.status(), 400, "{f}");
        let res = bob
            .req(
                "POST",
                "/api/folders/rename",
                Some(json!({"folder": f, "name": "x"})),
            )
            .await;
        assert_eq!(res.status(), 400, "{f}");
    }
    let res = bob
        .req(
            "POST",
            "/api/folders/delete",
            Some(json!({"folder": top_path})),
        )
        .await;
    assert_eq!(res.status(), 400, "has a child");

    // Move mail into the child, mark it all read.
    let subject = format!("for folders {tag}");
    bob.post("/api/send", compose("bob@example.test", &subject, "x"))
        .await;
    let m = bob.wait_for("INBOX", &subject).await;
    assert_eq!(m["flags"]["seen"], false);
    bob.post(
        "/api/messages/move",
        json!({"folder": "INBOX", "uids": [m["uid"]], "to": child_path}),
    )
    .await;
    bob.post("/api/folders/read", json!({"folder": child_path}))
        .await;
    assert_eq!(
        bob.wait_for(&child_path, &subject).await["flags"]["seen"],
        true
    );

    // Renaming the parent carries the child (and its mail) along.
    bob.post(
        "/api/folders/rename",
        json!({"folder": top_path, "name": format!("Renamed {tag}")}),
    )
    .await;
    let fs = names(bob.get("/api/folders").await);
    let (new_top, _) = fs
        .iter()
        .find(|(_, n)| *n == format!("Renamed {tag}"))
        .expect("renamed")
        .clone();
    let new_child = format!("{new_top}.Child");
    assert!(fs.iter().any(|(p, _)| *p == new_child));
    bob.wait_for(&new_child, &subject).await;

    // Search across all folders finds it in the subfolder, tagged with that folder.
    let res = bob.get(&format!("/api/search?q={}", enc(&subject))).await;
    let hits = res["hits"].as_array().unwrap();
    assert!(
        hits.iter()
            .any(|h| h["folder"] == new_child && h["message"]["subject"] == subject),
        "{res}"
    );
    let unread = bob
        .get(&format!("/api/search?q={}&filter=unread", enc(&subject)))
        .await;
    assert!(
        unread["hits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["folder"] != new_child),
        "it was marked read"
    );
    assert_eq!(bob.req("GET", "/api/search?q=", None).await.status(), 400);

    // Delete child, then parent.
    bob.post("/api/folders/delete", json!({"folder": new_child}))
        .await;
    bob.post("/api/folders/delete", json!({"folder": new_top}))
        .await;
    assert!(
        !names(bob.get("/api/folders").await)
            .iter()
            .any(|(p, _)| p.starts_with(&new_top))
    );
}

async fn upload(c: &Client, name: &str, ctype: &str, bytes: &[u8]) -> Value {
    let boundary = "B0undary";
    let mut form = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {ctype}\r\n\r\n"
    )
    .into_bytes();
    form.extend_from_slice(bytes);
    form.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let res = c
        .app
        .clone()
        .oneshot(
            Request::post("/api/uploads")
                .header(header::COOKIE, &c.cookie)
                .header("x-csrf-token", &c.csrf)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(form))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    json_body(res).await
}

#[tokio::test]
async fn rich_text_and_reading_essentials() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    use base64::Engine;
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
        .unwrap();
    let config = Config::from_env().unwrap();
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool));
    let tag: u32 = rand::random();
    let alice = Client::login(&app, "alice@example.test", "alicepass")
        .await
        .unwrap();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();

    // A pasted image: previewable by its uploader only.
    let img = upload(&alice, "pasted.png", "image/png", &png).await;
    let id = img["id"].as_str().unwrap();
    let res = alice.req("GET", &format!("/api/uploads/{id}"), None).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        bob.req("GET", &format!("/api/uploads/{id}"), None)
            .await
            .status(),
        404
    );
    let photo = upload(&alice, "photo.png", "image/png", &png).await;

    // Rich-text send with the inline image and a regular image attachment.
    let subject = format!("rich {tag}");
    let mut msg = compose("bob@example.test", &subject, "Hello bold world");
    msg["html"] = json!(format!(
        "<p>Hello <b>bold</b> world</p><p><img src=\"cid:{id}\"></p><script>evil()</script>"
    ));
    msg["inline_uploads"] = json!([id]);
    msg["uploads"] = json!([photo["id"]]);
    alice.post("/api/send", msg).await;
    assert_eq!(
        alice
            .req("GET", &format!("/api/uploads/{id}"), None)
            .await
            .status(),
        404,
        "consumed by send"
    );

    let row = bob.wait_for("INBOX", &subject).await;
    let uid = row["uid"].as_u64().unwrap();
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={uid}"))
        .await;
    let html = d["html"].as_str().unwrap();
    assert!(html.contains("<b>bold</b>"));
    assert!(
        html.contains("data:image/png;base64,"),
        "inline image rendered"
    );
    assert!(!html.contains("evil"));
    assert_eq!(d["text"].as_str().unwrap().trim(), "Hello bold world");
    assert_eq!(
        d["attachments"].as_array().unwrap().len(),
        1,
        "inline image not listed as attachment"
    );

    // Image attachment previews inline; with ?inline=1 only, and always sandboxed.
    let idx = d["attachments"][0]["index"].as_u64().unwrap();
    let res = bob
        .req(
            "GET",
            &format!("/api/attachment?folder=INBOX&uid={uid}&index={idx}&inline=1"),
            None,
        )
        .await;
    assert!(
        res.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("inline")
    );
    assert!(
        res.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .starts_with("sandbox")
    );
    let res = bob
        .req(
            "GET",
            &format!("/api/attachment?folder=INBOX&uid={uid}&index={idx}"),
            None,
        )
        .await;
    assert!(
        res.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );

    // View source is inert text; download is a .eml named after the subject.
    let res = bob
        .req(
            "GET",
            &format!("/api/message/raw?folder=INBOX&uid={uid}"),
            None,
        )
        .await;
    assert_eq!(
        res.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    let src =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(src.contains(&format!("Subject: {subject}")));
    let res = bob
        .req(
            "GET",
            &format!("/api/message/raw?folder=INBOX&uid={uid}&download=1"),
            None,
        )
        .await;
    assert_eq!(res.headers()[header::CONTENT_TYPE], "message/rfc822");
    assert!(
        res.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains(&format!("rich {tag}.eml"))
    );

    // Print view: its own document, one hash-allowed script, no message script.
    let res = bob
        .req(
            "GET",
            &format!("/api/message/print?folder=INBOX&uid={uid}"),
            None,
        )
        .await;
    let csp = res.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(csp.contains("script-src 'sha256-"));
    let page =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(page.contains(&subject) && page.contains("<b>bold</b>") && !page.contains("evil"));

    // Filters: unread / flagged.
    let unread = format!(
        "/api/messages?folder=INBOX&filter=unread&q={}",
        enc(&subject)
    );
    bob.post(
        "/api/messages/flag",
        json!({"folder": "INBOX", "uids": [uid], "flag": "seen", "value": true}),
    )
    .await;
    assert!(
        bob.get(&unread).await["messages"]
            .as_array()
            .unwrap()
            .is_empty(),
        "marked read"
    );
    bob.post(
        "/api/messages/flag",
        json!({"folder": "INBOX", "uids": [uid], "flag": "seen", "value": false}),
    )
    .await;
    assert_eq!(
        bob.get(&unread).await["messages"].as_array().unwrap().len(),
        1
    );
    let flagged = format!(
        "/api/messages?folder=INBOX&filter=flagged&q={}",
        enc(&subject)
    );
    assert!(
        bob.get(&flagged).await["messages"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    bob.post(
        "/api/messages/flag",
        json!({"folder": "INBOX", "uids": [uid], "flag": "flagged", "value": true}),
    )
    .await;
    assert_eq!(
        bob.get(&flagged).await["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn message_cache_keeps_flags_fresh_and_users_apart() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool));
    let tag: u32 = rand::random();
    let alice = Client::login(&app, "alice@example.test", "alicepass")
        .await
        .unwrap();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();

    let subject = format!("cache me {tag}");
    alice
        .post(
            "/api/send",
            compose("bob@example.test", &subject, "body to cache"),
        )
        .await;
    let uid = bob.wait_for("INBOX", &subject).await["uid"]
        .as_u64()
        .unwrap();
    let url = format!("/api/message?folder=INBOX&uid={uid}");

    // Miss, then a hit: same content, but flags always current.
    let first = bob.get(&url).await;
    assert_eq!(first["flags"]["flagged"], false);
    bob.post(
        "/api/messages/flag",
        json!({"folder": "INBOX", "uids": [uid], "flag": "flagged", "value": true}),
    )
    .await;
    let second = bob.get(&url).await;
    assert_eq!(
        second["flags"]["flagged"], true,
        "flags are never served from the cache"
    );
    assert_eq!(second["text"], first["text"]);
    assert_eq!(second["subject"], subject);

    // Same folder name + UID in another account is a different message: never shared.
    // Each user files one fresh message into a new folder of the same name, so both
    // folders hold exactly UID 1.
    let folder = format!("Iso{tag}");
    for (who, client) in [("alice", &alice), ("bob", &bob)] {
        let subj = format!("iso {who} {tag}");
        alice
            .post(
                "/api/send",
                compose(&format!("{who}@example.test"), &subj, "x"),
            )
            .await;
        let uid = client.wait_for("INBOX", &subj).await["uid"].clone();
        client
            .post(
                "/api/folders/create",
                json!({"parent": null, "name": folder}),
            )
            .await;
        client
            .post(
                "/api/messages/move",
                json!({"folder": "INBOX", "uids": [uid], "to": folder}),
            )
            .await;
    }
    let url = format!("/api/message?folder={folder}&uid=1");
    let bob_first = bob.get(&url).await; // warm bob's entry first
    assert_eq!(bob_first["subject"], format!("iso bob {tag}"));
    assert_eq!(
        alice.get(&url).await["subject"],
        format!("iso alice {tag}"),
        "alice sees her own"
    );
    assert_eq!(
        bob.get(&url).await["subject"],
        format!("iso bob {tag}"),
        "bob sees his own"
    );
    for client in [&alice, &bob] {
        client
            .post("/api/folders/delete", json!({"folder": folder}))
            .await;
    }
}

/// Sort orders, archive, not-junk, quota, filters + automatic reply (ManageSieve) and
/// contact groups.
#[tokio::test]
async fn organising_mail() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    assert!(config.sieve_host.is_some(), "dev.env sets SIEVE_HOST");
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool));
    let tag: u32 = rand::random();
    let alice = Client::login(&app, "alice@example.test", "alicepass")
        .await
        .unwrap();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();
    assert_eq!(bob.get("/api/config").await["filters"], true);
    let subjects = |v: &[Value]| -> Vec<String> {
        v.iter()
            .map(|m| m["subject"].as_str().unwrap().to_owned())
            .collect()
    };

    // ---- Sort: by subject both ways, by size, default newest first.
    for (s, body) in [("b", "xx"), ("a", "x".repeat(4000).as_str()), ("c", "x")] {
        alice
            .post(
                "/api/send",
                compose("bob@example.test", &format!("sort{tag} {s}"), body),
            )
            .await;
    }
    bob.wait_for("INBOX", &format!("sort{tag} c")).await;
    for s in ["a", "b"] {
        bob.wait_for("INBOX", &format!("sort{tag} {s}")).await;
    }
    let sorted = |order: &'static str, key: &'static str| {
        let bob = &bob;
        async move {
            let v = bob
                .get(&format!(
                    "/api/messages?folder=INBOX&q=sort{tag}&sort={key}&order={order}"
                ))
                .await;
            subjects(v["messages"].as_array().unwrap())
        }
    };
    let s = |x: &str| format!("sort{tag} {x}");
    assert_eq!(sorted("asc", "subject").await, [s("a"), s("b"), s("c")]);
    assert_eq!(sorted("desc", "subject").await, [s("c"), s("b"), s("a")]);
    assert_eq!(sorted("desc", "size").await[0], s("a"));
    // Delivery order isn't send order; newest-first is oldest-first reversed.
    let mut oldest = sorted("asc", "arrival").await;
    oldest.reverse();
    assert_eq!(sorted("desc", "arrival").await, oldest);
    let res = bob
        .req("GET", "/api/messages?folder=INBOX&sort=bogus", None)
        .await;
    assert_eq!(res.status(), 400, "unknown sort key");

    // ---- Archive: created on first use, recognised as the archive folder after.
    let uid = |m: &Value| m["uid"].as_u64().unwrap();
    let a = bob.wait_for("INBOX", &s("a")).await;
    let res = bob
        .req(
            "POST",
            "/api/messages/archive",
            Some(json!({"folder": "INBOX", "uids": [uid(&a)]})),
        )
        .await;
    assert_eq!(res.status(), 200);
    let moved = json_body(res).await;
    let archive = moved["to"].as_str().unwrap().to_owned();
    assert_eq!(
        moved["uids"].as_array().unwrap().len(),
        1,
        "undo needs the new uid"
    );
    let folders = bob.get("/api/folders").await;
    assert!(
        folders
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == archive && f["special"] == "archive"),
        "{folders}"
    );
    let in_archive = bob.wait_for(&archive, &s("a")).await;
    let res = bob
        .req(
            "POST",
            "/api/messages/archive",
            Some(json!({"folder": archive, "uids": [uid(&in_archive)]})),
        )
        .await;
    assert_eq!(res.status(), 400, "already archived");

    // ---- Junk and back: lands in Inbox again.
    let b = bob.wait_for("INBOX", &s("b")).await;
    let res = bob
        .req(
            "POST",
            "/api/messages/junk",
            Some(json!({"folder": "INBOX", "uids": [uid(&b)]})),
        )
        .await;
    let junk = json_body(res).await["to"].as_str().unwrap().to_owned();
    let in_junk = bob.wait_for(&junk, &s("b")).await;
    let res = bob
        .req(
            "POST",
            "/api/messages/notjunk",
            Some(json!({"folder": junk, "uids": [uid(&in_junk)]})),
        )
        .await;
    assert_eq!(json_body(res).await["to"], "INBOX");
    bob.wait_for("INBOX", &s("b")).await;
    assert!(bob.list(&junk, &s("b")).await.is_empty());

    // ---- Quota: the dev server reports usage (no limit is set there).
    let q = bob.get("/api/quota").await;
    if !q.is_null() {
        assert!(q["used"].as_u64().unwrap() > 0, "{q}");
    }

    // ---- Filters: a rule files matching mail into a (non-ASCII) folder and marks it read.
    let folder_name = format!("Шүүлт {tag}");
    bob.post(
        "/api/folders/create",
        json!({"parent": null, "name": folder_name}),
    )
    .await;
    let folders = bob.get("/api/folders").await;
    let target = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == folder_name.as_str())
        .unwrap()["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let filters = json!({
        "filters": [{
            "name": format!("Reports {tag}"),
            "enabled": true,
            "match": "any",
            "rules": [
                {"field": "subject", "op": "contains", "value": format!("filt{tag}")},
                {"field": "from", "op": "is", "value": "nobody@example.test"}
            ],
            "actions": [{"type": "move", "folder": target}, {"type": "mark_read"}, {"type": "stop"}],
            "raw": null
        }],
        "vacation": {
            "enabled": true, "subject": "Away", "body": "Back on Monday.\nThanks.",
            "start": "2099-01-01", "end": "2099-01-05", "zone": "+0800", "days": 3, "addresses": []
        }
    });
    let res = bob.req("POST", "/api/filters", Some(filters.clone())).await;
    assert_eq!(res.status(), 200, "{}", json_body(res).await);
    let stored = bob.get("/api/filters").await;
    let mut expect = filters.clone();
    // Stored flags-first, so the move takes the \\Seen flag along.
    expect["filters"][0]["actions"] =
        json!([{"type": "mark_read"}, {"type": "move", "folder": target}, {"type": "stop"}]);
    assert_eq!(stored, expect, "what was saved is what loads");
    alice
        .post(
            "/api/send",
            compose("bob@example.test", &format!("filt{tag} report"), "q3"),
        )
        .await;
    let filed = bob.wait_for(&target, &format!("filt{tag} report")).await;
    assert_eq!(filed["flags"]["seen"], true, "marked read by the filter");
    assert!(bob.list("INBOX", &format!("filt{tag}")).await.is_empty());

    // Invalid input is refused before anything is written.
    let mut bad = filters.clone();
    bad["filters"][0]["actions"] = json!([{"type": "forward", "to": "not an address"}]);
    let res = bob.req("POST", "/api/filters", Some(bad)).await;
    assert_eq!(res.status(), 400);
    assert_eq!(bob.get("/api/filters").await, expect, "unchanged");

    // Clean up: no filters, no reply.
    bob.post("/api/filters", json!({"filters": [], "vacation": {"enabled": false, "subject": "", "body": "", "start": null, "end": null, "zone": null, "days": null, "addresses": []}}))
        .await;
    assert!(
        bob.get("/api/filters").await["filters"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    bob.post("/api/folders/delete", json!({"folder": target}))
        .await;

    // ---- Contact groups: owner-scoped, suggested while typing, expand to members. Bob owns
    // them: the settings test empties alice's address book while running in parallel.
    let mut ids = vec![];
    for (n, e) in [
        ("Gina", format!("gina{tag}@example.test")),
        ("Hal", format!("hal{tag}@example.test")),
    ] {
        let res = bob
            .req(
                "POST",
                "/api/contacts",
                Some(json!({"id": null, "name": n, "email": e})),
            )
            .await;
        ids.push(json_body(res).await["id"].as_i64().unwrap());
    }
    let res = bob
        .req(
            "POST",
            "/api/groups",
            Some(json!({"id": null, "name": format!("Team{tag}")})),
        )
        .await;
    let group = json_body(res).await;
    let gid = group["id"].as_i64().unwrap();
    let res = bob
        .req(
            "POST",
            "/api/groups",
            Some(json!({"id": null, "name": format!("team{tag}")})),
        )
        .await;
    assert_eq!(res.status(), 400, "names are unique, ignoring case");
    let g = json_body(
        bob.req(
            "POST",
            &format!("/api/groups/{gid}/members"),
            Some(json!({"contacts": ids, "add": true})),
        )
        .await,
    )
    .await;
    assert_eq!(g["members"].as_array().unwrap().len(), 2);
    let hits = bob.get(&format!("/api/recipients?q=team{tag}")).await;
    let first = &hits[0];
    assert_eq!(first["kind"], "group");
    assert_eq!(
        first["members"][0]["email"],
        format!("gina{tag}@example.test")
    );
    assert_eq!(
        first["members"][1]["email"],
        format!("hal{tag}@example.test")
    );
    let hits = bob.get(&format!("/api/recipients?q=gina{tag}")).await;
    assert_eq!(hits[0]["kind"], "contact");

    // Alice sees none of it and can't change it.
    assert!(
        alice
            .get("/api/groups")
            .await
            .as_array()
            .unwrap()
            .iter()
            .all(|g| g["id"] != gid)
    );
    let res = alice
        .req(
            "POST",
            &format!("/api/groups/{gid}/members"),
            Some(json!({"contacts": [], "add": false})),
        )
        .await;
    assert_eq!(res.status(), 404);
    alice
        .req("DELETE", &format!("/api/groups/{gid}"), None)
        .await;
    assert!(
        alice
            .get(&format!("/api/recipients?q=team{tag}"))
            .await
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        bob.get("/api/groups")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == gid)
    );

    // Deleting a contact takes it out of the group; deleting the group keeps the contacts.
    bob.req("DELETE", &format!("/api/contacts/{}", ids[0]), None)
        .await;
    let gs = bob.get("/api/groups").await;
    let g = gs
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == gid)
        .unwrap();
    assert_eq!(g["members"], json!([ids[1]]));
    bob.req("DELETE", &format!("/api/groups/{gid}"), None).await;
    assert!(
        bob.get("/api/contacts")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == ids[1])
    );
    bob.req("DELETE", &format!("/api/contacts/{}", ids[1]), None)
        .await;
}

/// Saved replies, read receipts, calendar invitations, download-all zip, send later and
/// snooze.
#[tokio::test]
async fn writing_and_reading_extras() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    assert!(config.schedule_key.is_some(), "dev.env sets SCHEDULE_KEY");
    let pool = db::connect(&config.database_url).await.unwrap();
    let state = AppState::new(config, pool.clone());
    let app = app(state.clone());
    let tag: u32 = rand::random();
    let alice = Client::login(&app, "alice@example.test", "alicepass")
        .await
        .unwrap();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();
    assert_eq!(bob.get("/api/config").await["scheduling"], true);
    let uid = |m: &Value| m["uid"].as_u64().unwrap();

    // ---- Saved replies: owner-scoped CRUD.
    let res = alice
        .req(
            "POST",
            "/api/responses",
            Some(
                json!({"id": null, "name": format!("Thanks {tag}"), "text": "Got it,\r\nthanks!"}),
            ),
        )
        .await;
    let list = json_body(res).await;
    let r = list
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == format!("Thanks {tag}"))
        .unwrap()
        .clone();
    assert_eq!(r["text"], "Got it,\nthanks!");
    let rid = r["id"].as_i64().unwrap();
    assert!(
        bob.get("/api/responses")
            .await
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["id"] != rid)
    );
    let res = bob
        .req(
            "POST",
            "/api/responses",
            Some(json!({"id": rid, "name": "x", "text": "y"})),
        )
        .await;
    assert_eq!(res.status(), 404, "not bob's");
    alice
        .req("DELETE", &format!("/api/responses/{rid}"), None)
        .await;
    assert!(
        alice
            .get("/api/responses")
            .await
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["id"] != rid)
    );

    // ---- Read receipts: asked for, shown once, sent as a report, never asked again.
    let mut m = compose(
        "bob@example.test",
        &format!("receipt {tag}"),
        "did you read it?",
    );
    m["receipt"] = json!(true);
    alice.post("/api/send", m).await;
    let got = bob.wait_for("INBOX", &format!("receipt {tag}")).await;
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&got)))
        .await;
    assert_eq!(d["receipt_to"], "alice@example.test");
    assert_eq!(d["flags"]["mdn_sent"], false);
    bob.post(
        "/api/messages/receipt",
        json!({"folder": "INBOX", "uid": uid(&got), "send": true}),
    )
    .await;
    let receipt = alice
        .wait_for("INBOX", &format!("Read: receipt {tag}"))
        .await;
    let raw = alice
        .req(
            "GET",
            &format!("/api/message/raw?folder=INBOX&uid={}", uid(&receipt)),
            None,
        )
        .await;
    let raw =
        String::from_utf8(raw.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(
        raw.contains("report-type=disposition-notification"),
        "{raw}"
    );
    assert!(raw.contains("Disposition: manual-action/MDN-sent-manually; displayed"));
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&got)))
        .await;
    assert_eq!(d["flags"]["mdn_sent"], true, "never asked again");

    // ---- Calendar invitation (an attached .ics): shown, answered, remembered.
    let ics = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//EN\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:it-{tag}\r\nDTSTAMP:20261205T000000Z\r\nDTSTART:20261210T020000Z\r\nDTEND:20261210T030000Z\r\nSUMMARY:Kickoff {tag}\r\nORGANIZER;CN=Alice:mailto:alice@example.test\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:bob@example.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let up = upload(&alice, "invite.ics", "application/ics", ics.as_bytes()).await;
    let mut m = compose("bob@example.test", &format!("invite {tag}"), "join us");
    m["uploads"] = json!([up["id"]]);
    alice.post("/api/send", m).await;
    let inv = bob.wait_for("INBOX", &format!("invite {tag}")).await;
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&inv)))
        .await;
    assert_eq!(d["invite"]["summary"], format!("Kickoff {tag}"));
    assert_eq!(d["invite"]["method"], "REQUEST");
    assert_eq!(d["invite"]["start"], "2026-12-10T02:00:00Z");
    bob.post(
        "/api/messages/invite",
        json!({"folder": "INBOX", "uid": uid(&inv), "reply": "accepted"}),
    )
    .await;
    let ans = alice
        .wait_for("INBOX", &format!("Accepted: Kickoff {tag}"))
        .await;
    let d2 = alice
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&ans)))
        .await;
    assert_eq!(d2["invite"]["method"], "REPLY");
    assert_eq!(d2["invite"]["attendees"][0]["status"], "ACCEPTED");
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&inv)))
        .await;
    assert_eq!(d["flags"]["invite_reply"], "accepted");
    let res = bob
        .req(
            "GET",
            &format!("/api/message/invite.ics?folder=INBOX&uid={}", uid(&inv)),
            None,
        )
        .await;
    assert_eq!(res.status(), 200);

    // ---- Download all attachments: one zip, distinct names.
    let a1 = upload(&alice, "notes.txt", "text/plain", b"one").await;
    let a2 = upload(&alice, "notes.txt", "text/plain", b"two").await;
    let mut m = compose("bob@example.test", &format!("zip {tag}"), "files");
    m["uploads"] = json!([a1["id"], a2["id"]]);
    alice.post("/api/send", m).await;
    let z = bob.wait_for("INBOX", &format!("zip {tag}")).await;
    let res = bob
        .req(
            "GET",
            &format!("/api/message/attachments.zip?folder=INBOX&uid={}", uid(&z)),
            None,
        )
        .await;
    assert_eq!(res.status(), 200);
    assert!(
        res.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains(".zip")
    );
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut names: Vec<String> = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["notes (2).txt", "notes.txt"]);

    // ---- Send later: listed, cancel → back to Drafts; scheduled again, sent by the worker.
    let later = (chrono::Utc::now() + chrono::Duration::minutes(10)).to_rfc3339();
    let mut m = compose(
        "bob@example.test",
        &format!("later {tag}"),
        "from the future",
    );
    m["send_at"] = json!(later);
    let res = alice.req("POST", "/api/send", Some(m.clone())).await;
    assert_eq!(res.status(), 200);
    let s = json_body(res).await;
    let sid = s["id"].as_i64().unwrap();
    assert!(
        alice
            .get("/api/scheduled")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == sid)
    );
    let res = alice
        .req("POST", &format!("/api/scheduled/{sid}/cancel"), None)
        .await;
    let back = json_body(res).await;
    assert!(back["draft"]["uid"].is_u64(), "back in Drafts: {back}");
    let drafts = back["draft"]["folder"].as_str().unwrap().to_owned();
    alice.wait_for(&drafts, &format!("later {tag}")).await;
    let mut past = m.clone();
    past["send_at"] = json!((chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339());
    let res = alice.req("POST", "/api/send", Some(past)).await;
    assert_eq!(res.status(), 400, "a time in the past is refused");
    let res = alice.req("POST", "/api/send", Some(m)).await;
    let sid = json_body(res).await["id"].as_i64().unwrap();
    let kept: (i64,) = sqlx::query_as(
        "SELECT count(*) FROM stored_credentials WHERE owner = 'alice@example.test'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept.0, 1, "password kept while something is pending");
    sqlx::query("UPDATE scheduled_sends SET send_at = now() - interval '1 second' WHERE id = $1")
        .bind(sid)
        .execute(&pool)
        .await
        .unwrap();
    webmail::schedule::run_due(&state).await;
    bob.wait_for("INBOX", &format!("later {tag}")).await;
    alice.wait_for("Sent", &format!("later {tag}")).await;
    assert!(
        alice
            .get("/api/scheduled")
            .await
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["id"] != sid)
    );

    // ---- Snooze: away until the time, then back in Inbox, unread.
    let sz = bob.wait_for("INBOX", &format!("zip {tag}")).await;
    bob.post(
        "/api/messages/flag",
        json!({"folder": "INBOX", "uids": [uid(&sz)], "flag": "seen", "value": true}),
    )
    .await;
    let until = (chrono::Utc::now() + chrono::Duration::hours(3)).to_rfc3339();
    let res = bob
        .req(
            "POST",
            "/api/messages/snooze",
            Some(json!({"folder": "INBOX", "uids": [uid(&sz)], "until": until})),
        )
        .await;
    let moved = json_body(res).await;
    let snoozed = moved["to"].as_str().unwrap().to_owned();
    assert!(bob.list("INBOX", &format!("zip {tag}")).await.is_empty());
    let in_snoozed = bob.wait_for(&snoozed, &format!("zip {tag}")).await;
    let listed = bob.get("/api/snoozed").await;
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["uid"] == in_snoozed["uid"]),
        "{listed}"
    );
    sqlx::query(
        "UPDATE snoozes SET until = now() - interval '1 second' WHERE owner = 'bob@example.test'",
    )
    .execute(&pool)
    .await
    .unwrap();
    webmail::schedule::run_due(&state).await;
    let woke = bob.wait_for("INBOX", &format!("zip {tag}")).await;
    assert_eq!(woke["flags"]["seen"], false, "back as new mail");
    // Unsnooze by hand returns it at once.
    let res = bob
        .req(
            "POST",
            "/api/messages/snooze",
            Some(json!({"folder": "INBOX", "uids": [uid(&woke)], "until": until})),
        )
        .await;
    let again = json_body(res).await["uids"][0].as_u64().unwrap();
    bob.post(
        "/api/messages/unsnooze",
        json!({"folder": snoozed, "uids": [again]}),
    )
    .await;
    bob.wait_for("INBOX", &format!("zip {tag}")).await;
    let left: (i64,) =
        sqlx::query_as("SELECT count(*) FROM stored_credentials WHERE owner = 'bob@example.test'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(left.0, 0, "password dropped when nothing is pending");
}

async fn raw_of(c: &Client, folder: &str, uid: u64) -> String {
    let path = format!("/api/message/raw?folder={}&uid={uid}", enc(folder));
    let res = c.req("GET", &path, None).await;
    String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

/// Priority, forward as attachment, redirect, unsubscribe, labels, search operators, folder
/// subscriptions, export / import and vCards. (Password and sign-out: tests/account.rs.)
#[tokio::test]
async fn tools_and_account() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool.clone()));
    let tag: u32 = rand::random();
    let alice = Client::login(&app, "alice@example.test", "alicepass")
        .await
        .unwrap();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();
    let uid = |m: &Value| m["uid"].as_u64().unwrap();

    // ---- Priority: sent as X-Priority/Importance, shown on the row and the message.
    let mut m = compose("bob@example.test", &format!("urgent {tag}"), "now");
    m["priority"] = json!(1);
    alice.post("/api/send", m).await;
    let u = bob.wait_for("INBOX", &format!("urgent {tag}")).await;
    assert_eq!(u["priority"], 1);
    let raw = raw_of(&bob, "INBOX", uid(&u)).await;
    assert!(
        raw.contains("X-Priority: 1 (Highest)") && raw.contains("Importance: high"),
        "{raw}"
    );

    // ---- Redirect: arrives unchanged, with Resent-* on top.
    bob.post(
        "/api/messages/redirect",
        json!({"folder": "INBOX", "uid": uid(&u), "to": "alice@example.test"}),
    )
    .await;
    let back = alice.wait_for("INBOX", &format!("urgent {tag}")).await;
    let raw = raw_of(&alice, "INBOX", uid(&back)).await;
    assert!(
        raw.contains("Resent-From: bob@example.test") && raw.contains("X-Priority: 1"),
        "{raw}"
    );

    // ---- Forward as attachment: the original rides along as message/rfc822.
    let mut f = compose(
        "alice@example.test",
        &format!("fwd att {tag}"),
        "see attached",
    );
    f["attach_messages"] = json!([{"folder": "INBOX", "uid": uid(&u)}]);
    bob.post("/api/send", f).await;
    let got = alice.wait_for("INBOX", &format!("fwd att {tag}")).await;
    let d = alice
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&got)))
        .await;
    let att = &d["attachments"][0];
    assert_eq!(att["content_type"], "message/rfc822");
    assert_eq!(att["filename"], format!("urgent {tag}.eml"));

    // ---- Labels: keyword on the message, searchable by name.
    bob.post(
        "/api/messages/label",
        json!({"folder": "INBOX", "uids": [uid(&u)], "label": 2, "value": true}),
    )
    .await;
    let hits = bob.list("INBOX", &format!("label:work urgent {tag}")).await;
    assert_eq!(hits.len(), 1, "label:work");
    assert_eq!(hits[0]["flags"]["labels"], 2);
    let res = bob
        .req("GET", "/api/messages?folder=INBOX&q=label:nope", None)
        .await;
    assert_eq!(res.status(), 400);

    // ---- Search operators.
    assert_eq!(
        bob.list(
            "INBOX",
            &format!("from:alice subject:\"urgent {tag}\" is:unread")
        )
        .await
        .len(),
        1
    );
    assert!(
        bob.list("INBOX", &format!("from:carol subject:\"urgent {tag}\""))
            .await
            .is_empty()
    );
    assert!(
        bob.list("INBOX", &format!("urgent {tag} before:2000-01-01"))
            .await
            .is_empty()
    );

    // ---- Unsubscribe: a mailto list gets an email; a one-click link to a private address is
    // refused; a plain web link is handed back to open.
    let lists = [
        (
            format!("list mail {tag}"),
            format!("<mailto:alice@example.test?subject=unsub%20{tag}>"),
            None,
        ),
        (
            format!("list private {tag}"),
            "<https://127.0.0.1/unsub>".to_owned(),
            Some("List-Unsubscribe=One-Click"),
        ),
        (
            format!("list web {tag}"),
            "<http://lists.example.test/unsub>".to_owned(),
            None,
        ),
    ];
    let mut smtp_msgs = vec![];
    for (subject, lu, post) in &lists {
        let mut raw = format!(
            "From: List <alice@example.test>\r\nTo: bob@example.test\r\nSubject: {subject}\r\nDate: {}\r\nMessage-ID: <{subject}@t>\r\nList-Unsubscribe: {lu}\r\n",
            chrono::Utc::now().to_rfc2822()
        )
        .replace(' ', " ");
        if let Some(p) = post {
            raw.push_str(&format!("List-Unsubscribe-Post: {p}\r\n"));
        }
        raw.push_str("\r\nnews\r\n");
        smtp_msgs.push(raw);
    }
    for raw in &smtp_msgs {
        let cfg = Config::from_env().unwrap();
        webmail::compose::send_raw(
            &cfg,
            "alice@example.test",
            "alicepass",
            Some("alice@example.test"),
            &["bob@example.test".into()],
            raw.as_bytes(),
        )
        .await
        .unwrap();
    }
    let lm = bob.wait_for("INBOX", &lists[0].0).await;
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&lm)))
        .await;
    assert_eq!(
        d["unsubscribe"]["mailto"],
        format!("mailto:alice@example.test?subject=unsub%20{tag}")
    );
    let r = json_body(
        bob.req(
            "POST",
            "/api/messages/unsubscribe",
            Some(json!({"folder": "INBOX", "uid": uid(&lm)})),
        )
        .await,
    )
    .await;
    assert_eq!(r["outcome"], "done");
    alice.wait_for("INBOX", &format!("unsub {tag}")).await;
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&lm)))
        .await;
    assert_eq!(d["flags"]["unsubscribed"], true);
    let lp = bob.wait_for("INBOX", &lists[1].0).await;
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={}", uid(&lp)))
        .await;
    assert_eq!(d["unsubscribe"]["one_click"], true);
    let res = bob
        .req(
            "POST",
            "/api/messages/unsubscribe",
            Some(json!({"folder": "INBOX", "uid": uid(&lp)})),
        )
        .await;
    assert_eq!(res.status(), 400, "private address refused");
    let lw = bob.wait_for("INBOX", &lists[2].0).await;
    let r = json_body(
        bob.req(
            "POST",
            "/api/messages/unsubscribe",
            Some(json!({"folder": "INBOX", "uid": uid(&lw)})),
        )
        .await,
    )
    .await;
    assert_eq!(r["outcome"], "open");
    assert_eq!(r["url"], "http://lists.example.test/unsub");

    // ---- Export (zip of .eml, folder mbox) and import into a new folder.
    let ids = format!("{},{}", uid(&u), uid(&lm));
    let res = bob
        .req(
            "GET",
            &format!("/api/messages/export?folder=INBOX&uids={ids}"),
            None,
        )
        .await;
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    let zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(zip.len(), 2);
    let folder = format!("Imported {tag}");
    bob.post(
        "/api/folders/create",
        json!({"parent": null, "name": folder}),
    )
    .await;
    let fs = bob.get("/api/folders").await;
    let path = fs
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == folder.as_str())
        .unwrap()["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let mbox = {
        let res = bob
            .req("GET", "/api/folders/export?folder=Drafts", None)
            .await;
        assert_eq!(res.status(), 200);
        res.into_body().collect().await.unwrap().to_bytes().to_vec()
    };
    assert!(mbox.is_empty() || mbox.starts_with(b"From "));
    let my_mbox = format!(
        "From a@x Thu Jan  1 00:00:00 2026\nFrom: a@x\nSubject: imp one {tag}\nDate: Thu, 1 Jan 2026 00:00:00 +0000\n\nFrom here\n\nFrom b@x Thu Jan  1 00:00:00 2026\nFrom: b@x\nSubject: imp two {tag}\nDate: Thu, 1 Jan 2026 00:00:00 +0000\n\nhi\n"
    );
    let boundary = "Bnd";
    let mut form = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"folder\"\r\n\r\n{path}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"x.mbox\"\r\nContent-Type: application/mbox\r\n\r\n").into_bytes();
    form.extend_from_slice(my_mbox.as_bytes());
    form.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let res = bob
        .app
        .clone()
        .oneshot(
            Request::post("/api/messages/import")
                .header(header::COOKIE, &bob.cookie)
                .header("x-csrf-token", &bob.csrf)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(form))
                .unwrap(),
        )
        .await
        .unwrap();
    let r = json_body(res).await;
    assert_eq!(r["imported"], 2, "{r}");
    bob.wait_for(&path, &format!("imp two {tag}")).await;

    // ---- Folder subscriptions: hidden, then shown again.
    bob.post(
        "/api/folders/subscribe",
        json!({"folder": path, "subscribed": false}),
    )
    .await;
    let fs = bob.get("/api/folders").await;
    assert_eq!(
        fs.as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == path.as_str())
            .unwrap()["subscribed"],
        false
    );
    bob.post(
        "/api/folders/subscribe",
        json!({"folder": path, "subscribed": true}),
    )
    .await;
    bob.post("/api/folders/delete", json!({"folder": path}))
        .await;

    // ---- vCards: export what you have, import adds contacts.
    let vcf = format!(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Vee {tag}\r\nEMAIL:vee{tag}@example.test\r\nTEL;TYPE=cell:+976 8800 1122\r\nORG:Acme;Sales\r\nTITLE:Buyer\r\nNOTE:line one\\nline two\r\nEND:VCARD\r\n"
    );
    let mut form = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"c.vcf\"\r\nContent-Type: text/vcard\r\n\r\n{vcf}\r\n--{boundary}--\r\n").into_bytes();
    form.truncate(form.len());
    let res = bob
        .app
        .clone()
        .oneshot(
            Request::post("/api/contacts/import")
                .header(header::COOKIE, &bob.cookie)
                .header("x-csrf-token", &bob.csrf)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(form))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(json_body(res).await["imported"], 1);
    let res = bob.req("GET", "/api/contacts/export", None).await;
    let text =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(
        text.contains(&format!("EMAIL;TYPE=INTERNET,PREF:vee{tag}@example.test")),
        "{text}"
    );
    // Phone, organization, job title and notes come in and go back out.
    for want in [
        "TEL;TYPE=CELL:+976 8800 1122",
        "ORG:Acme;Sales",
        "TITLE:Buyer",
        "NOTE:line one\\nline two",
    ] {
        assert!(text.contains(want), "{want} in {text}");
    }
    let c = bob.get("/api/contacts").await;
    let vee = c
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["email"] == format!("vee{tag}@example.test"))
        .unwrap()
        .clone();
    assert_eq!(
        vee["phones"],
        json!([{"kind": "mobile", "number": "+976 8800 1122"}])
    );
    assert_eq!(
        (vee["organization"].as_str(), vee["department"].as_str()),
        (Some("Acme"), Some("Sales"))
    );
    assert_eq!(vee["notes"], "line one\nline two");
    let vid = vee["id"].as_i64().unwrap();
    // Editing sets every field; a blank import later keeps them.
    bob.post(
        "/api/contacts",
        json!({"id": vid, "name": format!("Vee {tag}"), "email": format!("vee{tag}@example.test"),
               "phones": [{"kind": "home", "number": "123"}], "organization": "Org", "title": "", "notes": "n"}),
    )
    .await;
    let c = bob.get("/api/contacts").await;
    let vee = c
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == vid)
        .unwrap()
        .clone();
    assert_eq!(
        (vee["phones"][0]["number"].as_str(), vee["title"].as_str()),
        (Some("123"), Some(""))
    );
    bob.post(
        "/api/contacts",
        json!({"id": null, "name": format!("Vee {tag}"), "email": format!("vee{tag}@example.test")}),
    )
    .await;
    let c = bob.get("/api/contacts").await;
    let vee = c
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == vid)
        .unwrap()
        .clone();
    assert_eq!(
        vee["phones"][0]["number"], "123",
        "a save without details keeps them"
    );
    // New preferences: only the offered values are kept.
    let mut p = bob.get("/api/prefs").await;
    p["mark_read_seconds"] = json!(7);
    p["compose_lang"] = json!("en-GB");
    p["spellcheck"] = json!(false);
    bob.post("/api/prefs", p.clone()).await;
    let got = bob.get("/api/prefs").await;
    assert_eq!(got["mark_read_seconds"], 0, "7 is not offered");
    assert_eq!(got["compose_lang"], "en-GB");
    assert_eq!(got["spellcheck"], false);
    p["mark_read_seconds"] = json!(-1);
    p["compose_lang"] = json!("<script>");
    p["spellcheck"] = json!(true);
    bob.post("/api/prefs", p).await;
    let got = bob.get("/api/prefs").await;
    assert_eq!(
        (
            got["mark_read_seconds"].as_i64(),
            got["compose_lang"].as_str()
        ),
        (Some(-1), Some(""))
    );
    let mut p = got;
    p["mark_read_seconds"] = json!(0);
    bob.post("/api/prefs", p).await;
    bob.req("DELETE", &format!("/api/contacts/{vid}"), None)
        .await;
}

/// Fuller contacts (CSV with groups, photos, a card attached to a message), "Reply to list"
/// and where a sent copy goes.
#[tokio::test]
async fn contacts_lists_and_sent_copies() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool));
    let tag: u32 = rand::random();
    let bob = Client::login(&app, "bob@example.test", "bobpass")
        .await
        .unwrap();
    let multipart = |fields: &[(&str, &str, &[u8])]| {
        let mut form = Vec::new();
        for (name, filename, data) in fields {
            let disp = if filename.is_empty() {
                format!("form-data; name=\"{name}\"")
            } else {
                format!("form-data; name=\"{name}\"; filename=\"{filename}\"")
            };
            form.extend_from_slice(
                format!("--Bnd\r\nContent-Disposition: {disp}\r\n\r\n").as_bytes(),
            );
            form.extend_from_slice(data);
            form.extend_from_slice(b"\r\n");
        }
        form.extend_from_slice(b"--Bnd--\r\n");
        form
    };
    let send_form = |path: &'static str, form: Vec<u8>| {
        let app = bob.app.clone();
        let (cookie, csrf) = (bob.cookie.clone(), bob.csrf.clone());
        async move {
            let res = app
                .oneshot(
                    Request::post(path)
                        .header(header::COOKIE, cookie)
                        .header("x-csrf-token", csrf)
                        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=Bnd")
                        .body(Body::from(form))
                        .unwrap(),
                )
                .await
                .unwrap();
            json_body(res).await
        }
    };
    let contact = |email: String| {
        let bob = &bob;
        async move {
            bob.get("/api/contacts")
                .await
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["email"] == email.as_str())
                .cloned()
        }
    };

    // ---- CSV (Gmail) with labels → groups.
    let csv = format!(
        "First Name,Last Name,Labels,E-mail 1 - Value,Phone 1 - Type,Phone 1 - Value,Birthday\r\nAnn,Csv,* myContacts ::: Team{tag},ann{tag}@example.test,Mobile,+976 1,1990-04-01\r\nBen,Csv,Team{tag},ben{tag}@example.test ::: ben.other{tag}@example.test,,,\r\n"
    );
    let r = send_form(
        "/api/contacts/import",
        multipart(&[("groups", "", b"1"), ("file", "c.csv", csv.as_bytes())]),
    )
    .await;
    assert_eq!(r["imported"], 2, "{r}");
    let ann = contact(format!("ann{tag}@example.test")).await.unwrap();
    let ben = contact(format!("ben{tag}@example.test")).await.unwrap();
    assert_eq!(ann["birthday"], "1990-04-01");
    assert_eq!(ann["phones"][0]["kind"], "mobile");
    assert_eq!(
        ben["emails"],
        json!([format!("ben.other{tag}@example.test")])
    );
    let groups = bob.get("/api/groups").await;
    let team = groups
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["name"] == format!("Team{tag}"))
        .expect("group created from the labels")
        .clone();
    assert_eq!(team["members"].as_array().unwrap().len(), 2);
    // Autocomplete finds a contact by its other address.
    let s = bob.get(&format!("/api/contacts?q=ben.other{tag}")).await;
    assert!(
        s.to_string().contains(&format!("ben{tag}@example.test")),
        "{s}"
    );

    // ---- Photos: only real images, served under the sandbox policy.
    let png: &[u8] = &[0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 0];
    let aid = ann["id"].as_i64().unwrap();
    let put = |body: Vec<u8>| {
        let app = bob.app.clone();
        let (cookie, csrf) = (bob.cookie.clone(), bob.csrf.clone());
        async move {
            app.oneshot(
                Request::put(format!("/api/contacts/{aid}/photo"))
                    .header(header::COOKIE, cookie)
                    .header("x-csrf-token", csrf)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
        }
    };
    assert_eq!(put(b"<svg onload=alert(1)>".to_vec()).await, 400);
    assert_eq!(put(png.to_vec()).await, 204);
    let res = bob
        .req("GET", &format!("/api/contacts/{aid}/photo"), None)
        .await;
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
    assert!(
        res.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .starts_with("sandbox")
    );
    assert_eq!(
        contact(format!("ann{tag}@example.test")).await.unwrap()["has_photo"],
        true
    );

    // ---- A list message with a contact card attached, imported into Inbox.
    let vcf = format!(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Vic {tag}\r\nEMAIL:vic{tag}@example.test\r\nTEL;TYPE=work:70 00\r\nEND:VCARD\r\n"
    );
    let mbox = format!(
        "From vic@x Thu Jan  1 00:00:00 2026\nFrom: Vic <vic{tag}@example.test>\nTo: devs@lists.example.test\nSubject: card {tag}\nDate: Thu, 1 Jan 2026 00:00:00 +0000\nMessage-ID: <card{tag}@example.test>\nList-Post: <mailto:devs{tag}@lists.example.test>\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"b1\"\n\n--b1\nContent-Type: text/plain\n\nMy card.\n--b1\nContent-Type: text/vcard; name=\"vic.vcf\"\nContent-Disposition: attachment; filename=\"vic.vcf\"\n\n{vcf}--b1--\n"
    );
    let r = send_form(
        "/api/messages/import",
        multipart(&[
            ("folder", "", b"INBOX"),
            ("file", "m.mbox", mbox.as_bytes()),
        ]),
    )
    .await;
    assert_eq!(r["imported"], 1, "{r}");
    let m = bob.wait_for("INBOX", &format!("card {tag}")).await;
    let uid = m["uid"].as_u64().unwrap();
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={uid}"))
        .await;
    assert_eq!(d["list_post"], format!("devs{tag}@lists.example.test"));
    assert_eq!(d["cards"][0]["email"], format!("vic{tag}@example.test"));
    assert_eq!(d["sender_is_contact"], false);
    let index = d["cards"][0]["index"].clone();
    bob.post(
        "/api/contacts/import-attachment",
        json!({"folder": "INBOX", "uid": uid, "index": index}),
    )
    .await;
    let vic = contact(format!("vic{tag}@example.test"))
        .await
        .expect("imported from the message");
    assert_eq!(vic["phones"][0]["kind"], "work");
    // Now the sender is a contact (looked up fresh, though the message is cached).
    let d = bob
        .get(&format!("/api/message?folder=INBOX&uid={uid}"))
        .await;
    assert_eq!(
        (d["sender_is_contact"].as_bool(), d["sender_photo"].clone()),
        (Some(true), Value::Null)
    );

    // ---- Where the sent copy goes: Sent by default, a chosen folder, or nowhere.
    let folder = format!("Keep{tag}");
    bob.post(
        "/api/folders/create",
        json!({"parent": null, "name": folder}),
    )
    .await;
    let path = bob
        .get("/api/folders")
        .await
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == folder.as_str())
        .unwrap()["path"]
        .as_str()
        .unwrap()
        .to_owned();
    for (save_to, subject) in [
        (Value::Null, format!("copy sent {tag}")),
        (json!(path), format!("copy kept {tag}")),
        (json!(""), format!("copy none {tag}")),
    ] {
        let mut msg = compose("alice@example.test", &subject, "x");
        msg["save_to"] = save_to;
        bob.post("/api/send", msg).await;
    }
    bob.wait_for("Sent", &format!("copy sent {tag}")).await;
    bob.wait_for(&path, &format!("copy kept {tag}")).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let sent = bob.list("Sent", &tag.to_string()).await;
    assert!(
        !sent
            .iter()
            .any(|m| m["subject"] == format!("copy kept {tag}")
                || m["subject"] == format!("copy none {tag}")),
        "only the default copy is in Sent"
    );

    // Clean up.
    bob.post(
        "/api/messages/delete",
        json!({"folder": "INBOX", "uids": [uid]}),
    )
    .await;
    bob.post("/api/folders/delete", json!({"folder": path}))
        .await;
    for c in [ann, ben, vic] {
        bob.req("DELETE", &format!("/api/contacts/{}", c["id"]), None)
            .await;
    }
    bob.req("DELETE", &format!("/api/groups/{}", team["id"]), None)
        .await;
}

/// Block sender and mute (Sieve, on arrival), templates, formatted signatures, storage and
/// printing a conversation.
#[tokio::test]
async fn keeping_mail_tidy() {
    if std::env::var("WEBMAIL_IT").as_deref() != Ok("1") {
        eprintln!("skipped: set WEBMAIL_IT=1 with the dev stack running");
        return;
    }
    let config = Config::from_env().unwrap();
    let pool = db::connect(&config.database_url).await.unwrap();
    let app = app(AppState::new(config, pool));
    let tag: u32 = rand::random();
    let alice = Client::login(&app, "alice@example.test", "alicepass")
        .await
        .unwrap();
    let dave = Client::login(&app, "dave@example.test", "davepass")
        .await
        .unwrap();
    let uid = |m: &Value| m["uid"].as_u64().unwrap();
    // Dave's filters only: bob's and alice's are other suites'.
    dave.post("/api/filters", json!({"filters": [], "vacation": {"enabled": false, "subject": "", "body": "", "start": null, "end": null, "zone": null, "days": null, "addresses": []}})).await;

    // ---- Block: alice's next mail to dave lands in Junk; unblock undoes it.
    let f = json_body(
        dave.req(
            "POST",
            "/api/filters/block",
            Some(json!({"value": "Alice@Example.test", "add": true})),
        )
        .await,
    )
    .await;
    let blocked = &f["filters"][0];
    assert_eq!(blocked["name"], "Blocked senders");
    assert_eq!(
        blocked["rules"][0],
        json!({"field": "from", "op": "is", "value": "alice@example.test"})
    );
    alice
        .post(
            "/api/send",
            compose("dave@example.test", &format!("blocked {tag}"), "spam?"),
        )
        .await;
    let folders = dave.get("/api/folders").await;
    let junk = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["special"] == "junk")
        .unwrap()["path"]
        .as_str()
        .unwrap()
        .to_owned();
    dave.wait_for(&junk, &format!("blocked {tag}")).await;
    assert!(
        dave.list("INBOX", &format!("blocked {tag}"))
            .await
            .is_empty()
    );
    let f = json_body(
        dave.req(
            "POST",
            "/api/filters/block",
            Some(json!({"value": "alice@example.test", "add": false})),
        )
        .await,
    )
    .await;
    assert!(
        f["filters"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["name"] != "Blocked senders"),
        "empty list removed"
    );
    let res = dave
        .req(
            "POST",
            "/api/filters/block",
            Some(json!({"value": "dave@example.test", "add": true})),
        )
        .await;
    assert_eq!(res.status(), 400, "not yourself");

    // ---- Mute: a reply to a muted conversation goes to Archive, not Inbox.
    alice
        .post(
            "/api/send",
            compose("dave@example.test", &format!("thread {tag}"), "first"),
        )
        .await;
    let first = dave.wait_for("INBOX", &format!("thread {tag}")).await;
    let root = first["thread_key"].as_str().unwrap().to_owned();
    let f = json_body(
        dave.req(
            "POST",
            "/api/filters/mute",
            Some(json!({"value": root, "add": true})),
        )
        .await,
    )
    .await;
    assert!(
        f["filters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == "Muted conversations")
    );
    let sent = alice.wait_for("Sent", &format!("thread {tag}")).await;
    let mut reply = compose("dave@example.test", &format!("Re: thread {tag}"), "second");
    reply["in_reply_to"] = json!(sent["message_id"]);
    reply["references"] = json!([sent["message_id"]]);
    alice.post("/api/send", reply).await;
    let folders = dave.get("/api/folders").await;
    let archive = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["special"] == "archive")
        .unwrap()["path"]
        .as_str()
        .unwrap()
        .to_owned();
    dave.wait_for(&archive, &format!("Re: thread {tag}")).await;
    assert!(
        dave.list("INBOX", &format!("Re: thread {tag}"))
            .await
            .is_empty()
    );
    dave.req(
        "POST",
        "/api/filters/mute",
        Some(json!({"value": root, "add": false})),
    )
    .await;
    // Unmuted: the next reply is back in the Inbox.
    let mut reply = compose("dave@example.test", &format!("Re: thread {tag}"), "third");
    reply["in_reply_to"] = json!(sent["message_id"]);
    reply["references"] = json!([sent["message_id"]]);
    alice.post("/api/send", reply).await;
    dave.wait_for("INBOX", &format!("Re: thread {tag}")).await;

    // ---- Printing the conversation: its messages on one page.
    let res = dave
        .req(
            "GET",
            &format!("/api/thread/print?folder=INBOX&uid={}", uid(&first)),
            None,
        )
        .await;
    assert_eq!(res.status(), 200);
    let page =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(
        page.contains("first") && page.contains("third") && page.contains("wm-sep"),
        "{page}"
    );

    // ---- Templates: owner-scoped.
    let list = json_body(dave.req("POST", "/api/templates", Some(json!({"id": null, "name": format!("Weekly {tag}"), "to": "team@example.test", "cc": "", "subject": "Weekly report", "text": "Done:\r\n- ", "html": null}))).await).await;
    let t = list
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == format!("Weekly {tag}"))
        .unwrap()
        .clone();
    assert_eq!(t["text"], "Done:\n- ");
    let tid = t["id"].as_i64().unwrap();
    assert!(
        alice
            .get("/api/templates")
            .await
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["id"] != tid)
    );
    assert_eq!(
        alice
            .req("DELETE", &format!("/api/templates/{tid}"), None)
            .await
            .status(),
        200
    );
    assert!(
        dave.get("/api/templates")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == tid),
        "alice can't delete it"
    );
    dave.req("DELETE", &format!("/api/templates/{tid}"), None)
        .await;

    // ---- Formatted signature: kept, sanitized.
    let ids = json_body(dave.req("POST", "/api/identities", Some(json!({"id": null, "name": "Dave", "reply_to": "", "signature": "Dave", "signature_html": "<p><b>Dave</b> <a href=\"https://x.test\" onclick=\"evil()\">site</a><script>alert(1)</script></p>", "is_default": true}))).await).await;
    let me = &ids[0];
    let sig = me["signature_html"].as_str().unwrap();
    assert!(
        sig.contains("<b>Dave</b>") && sig.contains("https://x.test"),
        "{sig}"
    );
    assert!(!sig.contains("script") && !sig.contains("onclick"), "{sig}");
    dave.req("DELETE", &format!("/api/identities/{}", me["id"]), None)
        .await;

    // ---- Storage: every folder with mail has a size; the quota is there.
    let s = dave.get("/api/storage").await;
    assert!(
        s["folders"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "INBOX" && f["bytes"].as_u64().unwrap() > 0),
        "{s}"
    );
    assert!(s["largest"].is_array());
}
