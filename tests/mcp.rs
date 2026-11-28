use std::sync::Arc;

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use serde_json::{Value, json};
use task_server::{AppState, SharedClock, store::Store};
use time::macros::datetime;
use tower::ServiceExt;

async fn rpc(app: axum::Router, session: Option<&str>, message: Value) -> (HeaderMap, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", "localhost")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(session) = session {
        request = request.header("mcp-session-id", session);
    }
    let response = app
        .oneshot(
            request
                .body(Body::from(message.to_string()))
                .expect("test request builds"),
        )
        .await
        .expect("router responds");
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body readable");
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

async fn init_session(app: &axum::Router) -> String {
    let (headers, _) = rpc(
        app.clone(),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "1"}
            }
        }),
    )
    .await;
    let session = headers
        .get("mcp-session-id")
        .expect("initialize returns mcp-session-id")
        .to_str()
        .expect("session header is ascii")
        .to_owned();
    let _ = rpc(
        app.clone(),
        Some(&session),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;
    session
}

async fn call_tool(
    app: &axum::Router,
    session: &str,
    name: &str,
    arguments: Value,
) -> (bool, Value) {
    let (_, reply) = rpc(
        app.clone(),
        Some(session),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }),
    )
    .await;
    let result = &reply["result"];
    (
        result["isError"] == true,
        result["structuredContent"].clone(),
    )
}

#[tokio::test]
async fn serves_healthz_only_without_frontend_and_exposes_eight_mcp_tools() {
    let dir = tempfile::tempdir().unwrap();
    let clock = SharedClock::at(datetime!(2026-11-28 14:00 UTC));
    let state = AppState::new(Store::open(dir.path()).unwrap()).with_clock(Arc::new(clock));
    let app = task_server::app(state);

    let health = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK, "/healthz responds 200");

    let root = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(root.status(), StatusCode::NOT_FOUND, "frontend is removed");

    let session = init_session(&app).await;
    let (_, listed) = rpc(
        app.clone(),
        Some(&session),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}}),
    )
    .await;
    let mut names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "task_append",
            "task_create",
            "task_delete",
            "task_get",
            "task_list",
            "task_move",
            "task_search",
            "task_update",
        ],
        "exactly eight concise MCP tools are registered"
    );
}

#[tokio::test]
async fn mcp_create_list_batch_get_and_search() {
    let dir = tempfile::tempdir().unwrap();
    let clock = SharedClock::at(datetime!(2026-11-28 15:00 UTC));
    let state = AppState::new(Store::open(dir.path()).unwrap()).with_clock(Arc::new(clock.clone()));
    let app = task_server::app(state);
    let session = init_session(&app).await;

    let (err, created_a) = call_tool(
        &app,
        &session,
        "task_create",
        json!({
            "id": "alpha",
            "title": "Alpha work",
            "body": "Prepare MCP endpoint",
            "status": "ready",
            "project": "sunny-side/task-server",
            "priority": 10,
            "tags": ["mcp"]
        }),
    )
    .await;
    assert!(!err, "create alpha succeeds: {created_a}");
    assert_eq!(created_a["status"], "ready", "created directly in ready");

    clock.advance_secs(1);
    let (err, created_b) = call_tool(
        &app,
        &session,
        "task_create",
        json!({
            "id": "beta",
            "title": "Beta idea",
            "body": "Follow up after alpha",
            "status": "ideas",
            "depends_on": ["alpha"]
        }),
    )
    .await;
    assert!(!err, "create beta succeeds: {created_b}");

    let (err, list_active) = call_tool(&app, &session, "task_list", json!({})).await;
    assert!(!err, "default list succeeds: {list_active}");
    assert_eq!(list_active["total"], 1, "active list excludes ideas");
    assert_eq!(list_active["counts"]["ideas"], 1, "counts include ideas");
    assert_eq!(list_active["counts"]["ready"], 1, "counts include ready");

    let (err, batch) = call_tool(
        &app,
        &session,
        "task_get",
        json!({"ids": ["alpha", "beta"]}),
    )
    .await;
    assert!(!err, "batch get succeeds: {batch}");
    assert_eq!(
        batch["tasks"].as_array().unwrap().len(),
        2,
        "returns both tasks"
    );

    let (err, search) =
        call_tool(&app, &session, "task_search", json!({"query": "endpoint"})).await;
    assert!(!err, "search succeeds: {search}");
    assert_eq!(search["total"], 1, "search finds alpha across all folders");
    assert_eq!(search["hits"][0]["id"], "alpha", "hit id matches");
}

#[tokio::test]
async fn mcp_move_cas_append_update_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let clock = SharedClock::at(datetime!(2026-11-28 16:00 UTC));
    let state = AppState::new(Store::open(dir.path()).unwrap()).with_clock(Arc::new(clock));
    let app = task_server::app(state);
    let session = init_session(&app).await;

    let (err, _) = call_tool(
        &app,
        &session,
        "task_create",
        json!({"id": "alpha", "title": "Alpha", "status": "ready"}),
    )
    .await;
    assert!(!err, "alpha created");
    let (err, _) = call_tool(
        &app,
        &session,
        "task_create",
        json!({"id": "beta", "title": "Beta", "status": "ideas", "depends_on": ["alpha"]}),
    )
    .await;
    assert!(!err, "beta created");

    let (err, moved) = call_tool(
        &app,
        &session,
        "task_move",
        json!({"id": "alpha", "to": "wip", "expected_status": "ready"}),
    )
    .await;
    assert!(!err, "CAS move ready -> wip succeeds: {moved}");

    let (err, conflict) = call_tool(
        &app,
        &session,
        "task_move",
        json!({"id": "alpha", "to": "wip", "expected_status": "ready"}),
    )
    .await;
    assert!(err, "second CAS claim conflicts: {conflict}");
    assert_eq!(conflict["code"], "conflict", "conflict error code");

    let (err, appended) = call_tool(
        &app,
        &session,
        "task_append",
        json!({
            "id": "alpha",
            "text": "## Result\nDone cleanly.",
            "status": "done",
            "expected_status": "wip"
        }),
    )
    .await;
    assert!(!err, "append + done succeeds: {appended}");
    assert_eq!(appended["status"], "done", "status moved to done");

    let (err, updated) = call_tool(
        &app,
        &session,
        "task_update",
        json!({"id": "beta", "status": "ready", "project": "sunny-side/task-server"}),
    )
    .await;
    assert!(!err, "promote idea to ready via update succeeds: {updated}");

    let (err, runnable) = call_tool(&app, &session, "task_list", json!({"ready_only": true})).await;
    assert!(!err, "ready_only list succeeds: {runnable}");
    assert_eq!(
        runnable["tasks"][0]["id"], "beta",
        "beta is now runnable because alpha is done"
    );

    let (err, deleted) = call_tool(&app, &session, "task_delete", json!({"id": "beta"})).await;
    assert!(!err, "delete succeeds: {deleted}");
    assert_eq!(deleted["deleted"], true, "delete receipt confirms removal");
}
