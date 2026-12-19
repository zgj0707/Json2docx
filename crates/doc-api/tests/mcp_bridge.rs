use doc_api::{build_router, DocumentStore, PairingDecision};
use doc_core::{Document, DocumentMeta, CURRENT_SCHEMA_VERSION};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use tokio::net::TcpListener;

fn run_bridge(root: &Path, input: &[Value]) -> (Vec<Value>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_json2docx-mcp"))
        .env("LOCALAPPDATA", root)
        .env("XDG_DATA_HOME", root)
        .env("JSON2DOCX_CLIENT_NAME", "测试客户端")
        .env_remove("JSON2DOCX_MCP_URL")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for request in input { writeln!(stdin, "{request}").unwrap(); }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let responses = stdout.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    (responses, String::from_utf8(output.stderr).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bridge_pairs_remembers_retries_and_reports_denial_without_stdout_noise() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
        .join(format!("mcp-bridge-test-{}", uuid::Uuid::new_v4().simple()));
    let auth_dir = root.join("Json2docx");
    let doc = Document {
        schema_version: CURRENT_SCHEMA_VERSION.into(), doc_id: "bridge-test".into(), rev: 1,
        meta: DocumentMeta { title: "测试".into(), ..Default::default() }, blocks: vec![], annotations: vec![],
    };
    let store = DocumentStore::new(doc, "");
    store.set_auth_storage_dir(auth_dir.clone()).unwrap();
    let mode = Arc::new(AtomicU8::new(0));
    let callback_store = store.clone();
    let callback_mode = mode.clone();
    store.set_pairing_callback(Arc::new(move || {
        for pair in callback_store.list_pending_pairings() {
            let decision = match callback_mode.load(Ordering::SeqCst) {
                0 => PairingDecision::Trust,
                1 => PairingDecision::AllowOnce,
                _ => PairingDecision::Deny,
            };
            callback_store.decide_pairing(&pair.pair_id, decision).unwrap();
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    store.write_runtime_info(port, &format!("http://127.0.0.1:{port}"), std::process::id()).unwrap();
    let router = build_router(store.clone(), PathBuf::from("."));
    let (shutdown, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).with_graceful_shutdown(async { let _ = stopped.await; }).await.unwrap();
    });

    let input = vec![
        json!({"jsonrpc":"2.0","id":11,"method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":"中文-id","method":"tools/list","params":{}}),
    ];
    let run_root = root.clone();
    let first = tokio::task::spawn_blocking(move || run_bridge(&run_root, &input)).await.unwrap();
    assert_eq!(first.0.len(), 2);
    assert_eq!(first.0[0]["id"], 11);
    assert_eq!(first.0[1]["id"], "中文-id");
    assert!(first.0[1]["result"]["tools"].is_array());
    assert!(first.1.contains("等待在 Json2docx 窗口中确认连接授权..."));
    let cached: Value = serde_json::from_slice(&std::fs::read(auth_dir.join("mcp-client-token.json")).unwrap()).unwrap();
    assert!(cached["测试客户端"].is_string());
    assert!(store.list_trusted_agents()[0].remembered);

    let run_root = root.clone();
    let second = tokio::task::spawn_blocking(move || run_bridge(&run_root, &[json!({"jsonrpc":"2.0","id":12,"method":"tools/list"})])).await.unwrap();
    assert_eq!(second.0[0]["id"], 12);
    assert!(!second.1.contains("等待在 Json2docx"));

    let id = store.list_trusted_agents()[0].id.clone();
    store.revoke_trusted_agent(&id).unwrap();
    mode.store(1, Ordering::SeqCst);
    let run_root = root.clone();
    let retry = tokio::task::spawn_blocking(move || run_bridge(&run_root, &[json!({"jsonrpc":"2.0","id":13,"method":"tools/list"})])).await.unwrap();
    assert_eq!(retry.0[0]["id"], 13);
    assert!(retry.0[0]["result"]["tools"].is_array());
    assert!(retry.1.contains("等待在 Json2docx"));
    let cached: Value = serde_json::from_slice(&std::fs::read(auth_dir.join("mcp-client-token.json")).unwrap()).unwrap();
    assert!(cached.get("测试客户端").is_none());
    assert!(!store.list_trusted_agents()[0].remembered);

    mode.store(2, Ordering::SeqCst);
    let run_root = root.clone();
    let denied = tokio::task::spawn_blocking(move || run_bridge(&run_root, &[json!({"jsonrpc":"2.0","id":"denied","method":"tools/list"})])).await.unwrap();
    assert_eq!(denied.0.len(), 1);
    assert_eq!(denied.0[0]["id"], "denied");
    assert!(denied.0[0]["error"]["message"].as_str().unwrap().contains("拒绝"));

    shutdown.send(()).unwrap();
    server.await.unwrap();
    let run_root = root.clone();
    let unreachable = tokio::task::spawn_blocking(move || run_bridge(&run_root, &[json!({"jsonrpc":"2.0","id":99,"method":"tools/list"})])).await.unwrap();
    assert_eq!(unreachable.0.len(), 1);
    assert_eq!(unreachable.0[0]["id"], 99);
    assert!(unreachable.0[0]["error"]["message"].as_str().unwrap().contains("无法连接"));
    store.remove_runtime_info().unwrap();
    for file in ["trusted-agents.json", "mcp-client-token.json"] { std::fs::remove_file(auth_dir.join(file)).unwrap(); }
    std::fs::remove_dir(&auth_dir).unwrap();
    std::fs::remove_dir(&root).unwrap();
}
