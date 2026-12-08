//! HTTP and MCP share one Markdown directory; every test uses its own temp dir.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use serde_json::{Value, json};
use todo_list::{app, store::Store};
use tower::ServiceExt;

fn server() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().expect("create temp dir");
    let store = Store::open(dir.path().join("todos")).expect("open store in temp dir");
    (dir, app(store))
}

async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let body = body.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    let response = app
        .clone()
        .oneshot(request.body(body).expect("build HTTP request"))
        .await
        .expect("router is infallible");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read response body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn http_adds_lists_completes_and_reopens_markdown_todos() {
    let (dir, app) = server();
    let (status, created) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({"title":"架空の申請書を出す","url":"https://example.com/form","due":"2026-10-01","source":"example-agent","body":"印鑑を持つ"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_owned();
    assert!(created["done_at"].is_null());
    assert_eq!(created["created_at"], created["updated_at"]);

    let file = std::fs::read_to_string(dir.path().join("todos").join(format!("{id}.md"))).unwrap();
    assert!(file.starts_with("---\n"), "{file}");
    assert!(file.contains("title: 架空の申請書を出す\n"), "{file}");
    assert!(file.ends_with("---\n印鑑を持つ"), "{file}");

    let (_, second) = send(&app, "POST", "/api/todos", Some(json!({"title":"undated"}))).await;
    let (status, open) = send(&app, "GET", "/api/todos?done=false", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(open.as_array().unwrap().len(), 2);
    assert_eq!(open[0]["id"], id, "dated item sorts first");
    assert_eq!(open[0]["body"], "印鑑を持つ");

    let (status, done) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{id}"),
        Some(json!({"done":true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(done["done_at"].is_string());
    let (_, open) = send(&app, "GET", "/api/todos?done=false", None).await;
    assert_eq!(open.as_array().unwrap().len(), 1);
    let (_, finished) = send(&app, "GET", "/api/todos?done=true", None).await;
    assert_eq!(finished[0]["id"], id);
    let (_, all) = send(&app, "GET", "/api/todos", None).await;
    assert_eq!(all[0]["id"], second["id"], "open items precede done items");
    assert_eq!(all[1]["id"], id);

    let (_, reopened) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{id}"),
        Some(json!({"done":false,"url":null})),
    )
    .await;
    assert!(reopened["done_at"].is_null());
    assert!(reopened["url"].is_null());
    let (_, fetched) = send(&app, "GET", &format!("/api/todos/{id}"), None).await;
    assert_eq!(fetched, reopened);

    let (status, _) = send(&app, "DELETE", &format!("/api/todos/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, error) = send(&app, "GET", &format!("/api/todos/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error["code"], "not_found");
}

#[tokio::test]
async fn http_rejects_invalid_input_without_writing() {
    let (dir, app) = server();
    for body in [
        json!({}),
        json!({"title":""}),
        json!({"title":"x","url":"javascript:alert(1)"}),
        json!({"title":"x","due":"tomorrow"}),
        json!({"title":"x","id":"chosen"}),
    ] {
        let (status, error) = send(&app, "POST", "/api/todos", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(error["code"], "invalid", "{body}");
    }
    assert_eq!(
        std::fs::read_dir(dir.path().join("todos")).unwrap().count(),
        0
    );
    let (_, created) = send(&app, "POST", "/api/todos", Some(json!({"title":"keep"}))).await;
    let uri = format!("/api/todos/{}", created["id"].as_str().unwrap());
    let (status, _) = send(
        &app,
        "PATCH",
        &uri,
        Some(json!({"title":"changed","due":"2026-13-01"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(send(&app, "GET", &uri, None).await.1["title"], "keep");
    for uri in ["/api/todos/..%2Fescape", "/api/todos/missing"] {
        assert_eq!(
            send(&app, "GET", uri, None).await.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    assert_eq!(
        send(&app, "GET", "/api/todos?done=maybe", None).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn hand_written_files_are_listed_and_keep_unknown_fields() {
    let (dir, app) = server();
    std::fs::write(
        dir.path().join("todos/hand_made.md"),
        "---\ntitle: 手書きの項目\ncreated_at: 2026-01-01T00:00:00Z\nupdated_at: 2026-01-01T00:00:00Z\ncolor: blue\n---\nメモ\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("todos/notes.txt"), "ignored").unwrap();
    let (_, all) = send(&app, "GET", "/api/todos", None).await;
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert_eq!(all[0]["id"], "hand_made");
    assert_eq!(all[0]["color"], "blue");
    send(
        &app,
        "PATCH",
        "/api/todos/hand_made",
        Some(json!({"done":true})),
    )
    .await;
    let file = std::fs::read_to_string(dir.path().join("todos/hand_made.md")).unwrap();
    assert!(file.contains("color: blue\n"), "{file}");
    assert!(file.ends_with("---\nメモ\n"), "{file}");
}

#[tokio::test]
async fn snapshot_returns_every_markdown_file_verbatim() {
    let (dir, app) = server();
    std::fs::write(
        dir.path().join("todos/legacy_item.md"),
        "---\ntitle: legacy\ncreated_at: 2026-01-01T00:00:00Z\nupdated_at: 2026-01-01T00:00:00Z\n---\n",
    )
    .expect("write legacy file");
    let (_, created) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({"title":"a","external_key":"hb:snap:1","done":true})),
    )
    .await;
    let name = format!("{}.md", created["id"].as_str().unwrap());
    let (status, snapshot) = send(&app, "GET", "/api/snapshot", None).await;
    assert_eq!(status, StatusCode::OK);
    let files = snapshot["files"].as_object().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(
        files[&name],
        std::fs::read_to_string(dir.path().join("todos").join(&name)).unwrap()
    );
    assert!(
        files[&name]
            .as_str()
            .expect("snapshot text")
            .contains("external_key: hb:snap:1\n"),
        "snapshot preserves external_key"
    );
    assert_eq!(
        files["legacy_item.md"],
        std::fs::read_to_string(dir.path().join("todos/legacy_item.md")).unwrap()
    );
}

#[tokio::test]
async fn ui_health_and_unknown_api_routes() {
    let (_dir, app) = server();
    let response = app
        .clone()
        .oneshot(Request::get("/somewhere").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/html");
    let response = app
        .clone()
        .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(
        to_bytes(response.into_body(), usize::MAX).await.unwrap(),
        "ok\n"
    );
    assert_eq!(
        send(&app, "GET", "/api/health", None).await.1,
        json!({"status":"ok"})
    );
    for (method, uri) in [
        ("GET", "/api"),
        ("GET", "/api/"),
        ("GET", "/api/missing"),
        ("POST", "/api/notify"),
    ] {
        let (status, body) = send(&app, method, uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
        assert_eq!(body["code"], "not_found", "{method} {uri}");
    }
}

async fn rpc(app: &Router, session: Option<&str>, message: Value) -> (HeaderMap, Value) {
    let mut request = Request::post("/mcp")
        .header("host", "localhost")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(session) = session {
        request = request.header("mcp-session-id", session);
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(Body::from(message.to_string()))
                .expect("build MCP request"),
        )
        .await
        .expect("router is infallible");
    let headers = response.headers().clone();
    assert!(response.status().is_success(), "{}", response.status());
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read MCP response body");
    let text = String::from_utf8(bytes.to_vec()).expect("MCP response is UTF-8");
    let value = text
        .lines()
        .find_map(|line| {
            line.strip_prefix("data: ")
                .and_then(|j| serde_json::from_str(j).ok())
        })
        .or_else(|| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    (headers, value)
}

async fn call(app: &Router, session: &str, name: &str, arguments: Value) -> Value {
    let (_, reply) = rpc(
        app,
        Some(session),
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
    )
    .await;
    reply["result"].clone()
}

/// Initialize a session and check the advertised tools.
async fn session(app: &Router) -> String {
    let (headers, init) = rpc(
        app,
        None,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
    )
    .await;
    assert!(
        init["result"]["capabilities"]["tools"].is_object(),
        "initialize must advertise tools: {init}"
    );
    assert!(
        init["result"]["instructions"]
            .as_str()
            .expect("initialize returns instructions")
            .contains("todo_add"),
        "instructions must mention todo_add: {init}"
    );
    let session = headers["mcp-session-id"]
        .to_str()
        .expect("session id is ASCII")
        .to_owned();
    rpc(
        app,
        Some(&session),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    let (_, tools) = rpc(
        app,
        Some(&session),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    )
    .await;
    let mut names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .expect("tools/list returns an array")
        .iter()
        .map(|t| t["name"].as_str().expect("each tool has a name"))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "todo_add",
            "todo_complete",
            "todo_get",
            "todo_list",
            "todo_update"
        ],
        "tools/list must advertise exactly the to-do tools"
    );

    session
}

#[tokio::test]
async fn mcp_tools_share_the_http_todos() {
    let (_dir, app) = server();
    let session = session(&app).await;
    let added = call(&app, &session, "todo_add", json!({"title":"架空の返却","url":"https://example.org/r","source":"example-agent","body":"memo"})).await;
    let id = added["structuredContent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        send(&app, "GET", &format!("/api/todos/{id}"), None).await.1["source"],
        "example-agent"
    );
    let (_, http) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({"title":"from http","due":"2026-01-01"})),
    )
    .await;

    let listed = call(&app, &session, "todo_list", json!({})).await["structuredContent"].clone();
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["todos"][0]["id"], http["id"]);
    assert!(
        listed["todos"][1].get("body").is_none(),
        "list stays compact"
    );
    let paged =
        call(&app, &session, "todo_list", json!({"limit":1})).await["structuredContent"].clone();
    assert_eq!(paged["todos"].as_array().unwrap().len(), 1);
    assert_eq!(paged["next_offset"], 1);

    let updated = call(
        &app,
        &session,
        "todo_update",
        json!({"id":id,"due":"2026-02-01","url":null}),
    )
    .await;
    assert_eq!(updated["structuredContent"]["due"], "2026-02-01");
    assert!(updated["structuredContent"]["url"].is_null());
    let completed = call(&app, &session, "todo_complete", json!({"id":id})).await;
    assert!(completed["structuredContent"]["done_at"].is_string());
    assert_eq!(
        call(&app, &session, "todo_list", json!({})).await["structuredContent"]["total"],
        1
    );
    assert_eq!(
        call(&app, &session, "todo_list", json!({"done":true})).await["structuredContent"]["todos"]
            [0]["id"],
        id
    );
    let got = call(&app, &session, "todo_get", json!({"id":id})).await;
    assert_eq!(got["structuredContent"]["body"], "memo");
}

#[tokio::test]
async fn mcp_reports_invalid_arguments_as_tool_errors() {
    let (_dir, app) = server();
    let session = session(&app).await;
    let rejected = call(
        &app,
        &session,
        "todo_add",
        json!({"title":"x","url":"javascript:alert(1)"}),
    )
    .await;
    assert_eq!(rejected["isError"], true);
    assert_eq!(rejected["structuredContent"]["code"], "invalid");
    let missing = call(&app, &session, "todo_get", json!({"id":"missing"})).await;
    assert_eq!(missing["structuredContent"]["code"], "not_found");
}

#[tokio::test]
async fn http_external_key_upsert_and_completion_protection() {
    let (dir, app) = server();
    let payload = json!({
        "title": "Moneytree を同期する",
        "source": "home-butler",
        "external_key": "  home-butler:moneytree-sync  ",
        "body": "初回メモ"
    });
    let (status, created) = send(&app, "POST", "/api/todos", Some(payload)).await;
    assert_eq!(status, StatusCode::CREATED, "new item returns 201");
    let id = created["id"].as_str().expect("id string").to_owned();
    assert_eq!(created["external_key"], "home-butler:moneytree-sync");
    let initial_updated_at = created["updated_at"].clone();

    // Resending identical values returns 200 OK without duplicating files or bumping updated_at.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let same = json!({
        "title": "Moneytree を同期する",
        "source": "home-butler",
        "external_key": "home-butler:moneytree-sync",
        "body": "初回メモ"
    });
    let (status, noop) = send(&app, "POST", "/api/todos", Some(same)).await;
    assert_eq!(status, StatusCode::OK, "existing upsert returns 200");
    assert_eq!(noop["id"], id, "upsert reuses existing id");
    assert_eq!(noop["updated_at"], initial_updated_at);
    assert_eq!(
        std::fs::read_dir(dir.path().join("todos")).unwrap().count(),
        1,
        "upsert must not create duplicate files"
    );

    // Updating fields via POST bumps updated_at and preserves id.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (status, updated) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({"title":"Moneytree を同期する（再送）","external_key":"home-butler:moneytree-sync","done":true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "update upsert returns 200");
    assert_eq!(updated["id"], id, "id stays the same");
    assert!(updated["done_at"].is_string(), "done: true completes item");
    assert_ne!(updated["updated_at"], initial_updated_at);
    let done_at = updated["done_at"].clone();

    // Omitting done on a completed item preserves completion even when title changes.
    let (status, protected) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({"title":"Moneytree を同期する（文言更新）","external_key":"home-butler:moneytree-sync"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "protected upsert returns 200");
    assert_eq!(protected["title"], "Moneytree を同期する（文言更新）");
    assert_eq!(protected["done_at"], done_at, "omitting done keeps done_at");

    // Explicit done: false reopens a completed item.
    let (status, reopened) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({"title":"Moneytree を同期する（再発）","external_key":"home-butler:moneytree-sync","done":false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reopen upsert returns 200");
    assert!(reopened["done_at"].is_null(), "done: false reopens item");
}

#[tokio::test]
async fn http_external_key_patch_uniqueness_and_validation() {
    let (_dir, app) = server();
    let (_, first) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({
            "title": "最初のタスク",
            "external_key": "home-butler:moneytree-sync"
        })),
    )
    .await;
    let id = first["id"].as_str().expect("first id").to_owned();

    // PATCH uniqueness: assigning an existing external_key to another item returns 409 duplicate.
    let (status, other) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({"title": "別のタスク"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "second item created");
    let other_id = other["id"].as_str().expect("other id").to_owned();
    let (status, err) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{other_id}"),
        Some(json!({"external_key": "home-butler:moneytree-sync"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "duplicate key returns 409");
    assert_eq!(err["code"], "duplicate", "error code must be duplicate");

    // Clearing external_key on the first item frees it for the second item.
    let (status, cleared) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{id}"),
        Some(json!({"external_key": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "null clears external_key");
    assert!(
        cleared.get("external_key").is_none(),
        "cleared external_key is omitted"
    );
    let (status, claimed) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{other_id}"),
        Some(json!({"external_key": "home-butler:moneytree-sync"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "freed key can be claimed");
    assert_eq!(claimed["external_key"], "home-butler:moneytree-sync");

    // Re-sending the same external_key on the same item is a no-op, not a conflict.
    let claimed_updated = claimed["updated_at"].clone();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (status, same_key) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{other_id}"),
        Some(json!({"external_key": "home-butler:moneytree-sync"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "same external_key on self succeeds");
    assert_eq!(
        same_key["updated_at"], claimed_updated,
        "no-op PATCH must not bump updated_at"
    );

    // Invalid external_key values return 400 invalid.
    let too_long = "k".repeat(201);
    for bad in ["", "   ", "a\nb", "a\rb", "a\tb", too_long.as_str()] {
        let (status, err) = send(
            &app,
            "POST",
            "/api/todos",
            Some(json!({"title": "bad", "external_key": bad})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "POST bad key {bad:?}");
        assert_eq!(err["code"], "invalid", "POST bad key code {bad:?}");

        let (status, err) = send(
            &app,
            "PATCH",
            &format!("/api/todos/{id}"),
            Some(json!({"external_key": bad})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "PATCH bad key {bad:?}");
        assert_eq!(err["code"], "invalid", "PATCH bad key code {bad:?}");
    }
}

#[tokio::test]
async fn http_list_filters_by_done_source_external_key_and_q() {
    let (_dir, app) = server();

    // Empty directory handles all filters cleanly.
    let (status, empty) = send(
        &app,
        "GET",
        "/api/todos?done=false&source=home-butler&external_key=k1&q=sync",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "empty dir filter succeeds");
    assert_eq!(empty, json!([]), "empty dir returns empty array");

    let (_, a) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({
            "title": "Moneytree Sync",
            "source": "home-butler",
            "external_key": "hb:sync:1",
            "body": "Check口座残高"
        })),
    )
    .await;
    let (_, b) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({
            "title": "郵便物を確認",
            "source": "home-butler",
            "external_key": "hb:shoebox:2",
            "done": true
        })),
    )
    .await;
    let (_, _c) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({
            "title": "牛乳を買う",
            "source": "manual"
        })),
    )
    .await;

    let (_, by_source) = send(&app, "GET", "/api/todos?source=home-butler", None).await;
    assert_eq!(
        by_source.as_array().expect("array").len(),
        2,
        "source exact match returns both home-butler items"
    );

    let (_, by_key) = send(&app, "GET", "/api/todos?external_key=hb:shoebox:2", None).await;
    assert_eq!(
        by_key.as_array().expect("array").len(),
        1,
        "external_key exact match returns 1 item"
    );
    assert_eq!(by_key[0]["id"], b["id"]);

    let (_, by_q_body) = send(&app, "GET", "/api/todos?q=check", None).await;
    assert_eq!(
        by_q_body.as_array().expect("array").len(),
        1,
        "q matches body case-insensitively"
    );
    assert_eq!(by_q_body[0]["id"], a["id"]);

    let (_, by_q_key) = send(&app, "GET", "/api/todos?q=SHOEBOX", None).await;
    assert_eq!(
        by_q_key.as_array().expect("array").len(),
        1,
        "q matches external_key case-insensitively"
    );
    assert_eq!(by_q_key[0]["id"], b["id"]);

    let (_, combined) = send(
        &app,
        "GET",
        "/api/todos?done=false&source=home-butler&q=moneytree",
        None,
    )
    .await;
    assert_eq!(
        combined.as_array().expect("array").len(),
        1,
        "AND combination returns matching open item"
    );
    assert_eq!(combined[0]["id"], a["id"]);

    let (_, combined_none) = send(
        &app,
        "GET",
        "/api/todos?done=true&source=home-butler&q=moneytree",
        None,
    )
    .await;
    assert_eq!(
        combined_none,
        json!([]),
        "AND combination excludes non-matching done state"
    );
}

#[tokio::test]
async fn mcp_external_key_upsert_and_reopen() {
    let (dir, app) = server();
    let session = session(&app).await;

    let first = call(
        &app,
        &session,
        "todo_add",
        json!({
            "title": "口座残高を確認",
            "source": "home-butler",
            "external_key": "hb:cashflow:1",
            "body": "引き落とし予定あり"
        }),
    )
    .await["structuredContent"]
        .clone();
    let id = first["id"].as_str().expect("id string").to_owned();
    assert_eq!(first["external_key"], "hb:cashflow:1");

    // Complete then upsert without done -> stays done.
    let completed =
        call(&app, &session, "todo_complete", json!({"id": id})).await["structuredContent"].clone();
    let done_at = completed["done_at"].clone();
    let upserted = call(
        &app,
        &session,
        "todo_add",
        json!({
            "title": "口座残高を確認（更新）",
            "source": "home-butler",
            "external_key": "hb:cashflow:1"
        }),
    )
    .await["structuredContent"]
        .clone();
    assert_eq!(upserted["id"], id, "MCP upsert keeps same id");
    assert_eq!(
        upserted["done_at"], done_at,
        "MCP upsert preserves done_at when done omitted"
    );
    assert_eq!(
        std::fs::read_dir(dir.path().join("todos"))
            .expect("read dir")
            .count(),
        1,
        "MCP upsert does not duplicate files"
    );

    // Reopen via todo_add with done: false.
    let reopened = call(
        &app,
        &session,
        "todo_add",
        json!({
            "title": "口座残高を確認（再発）",
            "source": "home-butler",
            "external_key": "hb:cashflow:1",
            "done": false
        }),
    )
    .await["structuredContent"]
        .clone();
    assert!(reopened["done_at"].is_null(), "done: false reopens via MCP");
}

#[tokio::test]
async fn mcp_external_key_uniqueness_clearing_and_list_filters() {
    let (_dir, app) = server();
    let session = session(&app).await;

    let first = call(
        &app,
        &session,
        "todo_add",
        json!({
            "title": "口座残高を確認",
            "source": "home-butler",
            "external_key": "hb:cashflow:1"
        }),
    )
    .await["structuredContent"]
        .clone();
    let id = first["id"].as_str().expect("id string").to_owned();

    // Add second item and test duplicate rejection on todo_update.
    let second = call(
        &app,
        &session,
        "todo_add",
        json!({"title": "別のタスク", "source": "manual"}),
    )
    .await["structuredContent"]
        .clone();
    let second_id = second["id"].as_str().expect("second id").to_owned();
    let dup = call(
        &app,
        &session,
        "todo_update",
        json!({"id": second_id, "external_key": "hb:cashflow:1"}),
    )
    .await;
    assert_eq!(dup["isError"], true, "duplicate returns tool error");
    assert_eq!(dup["structuredContent"]["code"], "duplicate");

    // Invalid external_key via MCP returns invalid tool error.
    let invalid_add = call(
        &app,
        &session,
        "todo_add",
        json!({"title": "bad", "external_key": "bad\nkey"}),
    )
    .await;
    assert_eq!(invalid_add["isError"], true, "invalid key returns error");
    assert_eq!(invalid_add["structuredContent"]["code"], "invalid");

    // Clearing external_key via MCP todo_update with null works.
    let cleared = call(
        &app,
        &session,
        "todo_update",
        json!({"id": id, "external_key": null}),
    )
    .await["structuredContent"]
        .clone();
    assert!(
        cleared.get("external_key").is_none(),
        "null clears external_key via MCP"
    );
    let restored = call(
        &app,
        &session,
        "todo_update",
        json!({"id": id, "external_key": "hb:cashflow:1"}),
    )
    .await["structuredContent"]
        .clone();
    assert_eq!(restored["external_key"], "hb:cashflow:1");

    // todo_list includes external_key and updated_at and supports filters.
    let listed = call(
        &app,
        &session,
        "todo_list",
        json!({
            "done": false,
            "source": "home-butler",
            "external_key": "hb:cashflow:1",
            "q": "CASHFLOW"
        }),
    )
    .await["structuredContent"]
        .clone();
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["todos"][0]["id"], id);
    assert_eq!(listed["todos"][0]["external_key"], "hb:cashflow:1");
    assert!(
        listed["todos"][0]["updated_at"].is_string(),
        "todo_list entry includes updated_at"
    );
}

#[tokio::test]
async fn http_remind_at_create_update_clear_and_rejects_invalid() {
    let (dir, app) = server();

    // Create with remind_at
    let (status, created) = send(
        &app,
        "POST",
        "/api/todos",
        Some(json!({
            "title": "明日の昼に連絡する",
            "remind_at": "2026-12-09T12:00"
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "POST with remind_at returns 201"
    );
    let id = created["id"].as_str().expect("id string").to_owned();
    assert_eq!(created["remind_at"], "2026-12-09T12:00");

    let file = std::fs::read_to_string(dir.path().join("todos").join(format!("{id}.md")))
        .expect("read md");
    assert!(
        file.contains("remind_at: 2026-12-09T12:00\n"),
        "frontmatter stores remind_at: {file}"
    );

    // GET list & single item include remind_at
    let (status, listed) = send(&app, "GET", "/api/todos", None).await;
    assert_eq!(status, StatusCode::OK, "GET /api/todos succeeds");
    assert_eq!(listed[0]["remind_at"], "2026-12-09T12:00");

    let (status, fetched) = send(&app, "GET", &format!("/api/todos/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "GET /api/todos/{{id}} succeeds");
    assert_eq!(fetched["remind_at"], "2026-12-09T12:00");

    // PATCH updates remind_at
    let (status, updated) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{id}"),
        Some(json!({"remind_at": "2026-12-10T09:30"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "PATCH remind_at succeeds");
    assert_eq!(updated["remind_at"], "2026-12-10T09:30");

    // Invalid remind_at on PATCH is rejected with 400 and leaves item unchanged
    let (status, error) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{id}"),
        Some(json!({"remind_at": "2026-12-09T25:00"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "invalid remind_at returns 400"
    );
    assert_eq!(error["code"], "invalid");
    let (_, still) = send(&app, "GET", &format!("/api/todos/{id}"), None).await;
    assert_eq!(still["remind_at"], "2026-12-10T09:30");

    // PATCH with null clears remind_at and omits it from YAML
    let (status, cleared) = send(
        &app,
        "PATCH",
        &format!("/api/todos/{id}"),
        Some(json!({"remind_at": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "PATCH remind_at null succeeds");
    assert!(
        cleared.get("remind_at").is_none(),
        "cleared remind_at is omitted from JSON: {cleared}"
    );
    let file = std::fs::read_to_string(dir.path().join("todos").join(format!("{id}.md")))
        .expect("read md");
    assert!(
        !file.contains("remind_at"),
        "cleared remind_at is omitted from YAML: {file}"
    );

    // Invalid remind_at on POST is rejected with 400 without writing a file
    for bad in [
        "2026-12-09T25:00",
        "2026-02-30T12:00",
        "2026-12-09",
        "2026-12-09T12:00:00",
    ] {
        let (status, error) = send(
            &app,
            "POST",
            "/api/todos",
            Some(json!({"title": "bad", "remind_at": bad})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "POST bad remind_at={bad}");
        assert_eq!(error["code"], "invalid", "POST bad remind_at={bad}");
    }
    assert_eq!(
        std::fs::read_dir(dir.path().join("todos"))
            .expect("read dir")
            .count(),
        1,
        "invalid POST must not write new files"
    );
}

#[tokio::test]
async fn mcp_remind_at_add_update_get_list_and_rejects_invalid() {
    let (_dir, app) = server();
    let session = session(&app).await;

    let added = call(
        &app,
        &session,
        "todo_add",
        json!({"title": "昼に薬を飲む", "remind_at": "2026-12-09T12:00"}),
    )
    .await["structuredContent"]
        .clone();
    let id = added["id"].as_str().expect("id string").to_owned();
    assert_eq!(added["remind_at"], "2026-12-09T12:00");

    let got =
        call(&app, &session, "todo_get", json!({"id": id})).await["structuredContent"].clone();
    assert_eq!(got["remind_at"], "2026-12-09T12:00");

    let listed = call(&app, &session, "todo_list", json!({})).await["structuredContent"].clone();
    assert_eq!(listed["todos"][0]["remind_at"], "2026-12-09T12:00");

    let updated = call(
        &app,
        &session,
        "todo_update",
        json!({"id": id, "remind_at": "2026-12-09T18:30"}),
    )
    .await["structuredContent"]
        .clone();
    assert_eq!(updated["remind_at"], "2026-12-09T18:30");

    let cleared = call(
        &app,
        &session,
        "todo_update",
        json!({"id": id, "remind_at": null}),
    )
    .await["structuredContent"]
        .clone();
    assert!(
        cleared.get("remind_at").is_none(),
        "null clears remind_at via MCP"
    );

    let listed_after =
        call(&app, &session, "todo_list", json!({})).await["structuredContent"].clone();
    assert!(
        listed_after["todos"][0]["remind_at"].is_null(),
        "todo_list reports null after clearing remind_at"
    );

    let rejected = call(
        &app,
        &session,
        "todo_add",
        json!({"title": "bad", "remind_at": "2026-12-09T25:00"}),
    )
    .await;
    assert_eq!(
        rejected["isError"], true,
        "invalid remind_at returns tool error"
    );
    assert_eq!(rejected["structuredContent"]["code"], "invalid");
}
