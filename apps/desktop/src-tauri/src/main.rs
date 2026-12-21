#![windows_subsystem = "windows"]

use base64::Engine;
use doc_api::{
    bind_local_listener, default_plugin_host, spawn_with_listener, DocDiff, DocSnapshotSummary,
    DocumentStore, resolve_auth_storage_dir, write_private_json, PairingDecision, PendingPairing, TrustedAgentInfo, WorkspaceTab,
};
use doc_core::{
    build_structural_template, canonicalize_document, export_json, list_structural_templates as core_list_structural_templates,
    validate_document, Document, DocumentMeta, StructuralTemplateMeta, ThemeTokens,
    CURRENT_SCHEMA_VERSION,
};
use doc_docx::{render_docx, DocxRenderOptions};
use doc_html::{render_html, HtmlMode, HtmlRenderOptions};
use doc_plugin::{
    fetch_document_from_lark, fetch_document_from_lark_with_progress, list_lark_drive_files, list_lark_history,
    revert_lark_history, search_lark_docs, sync_document_to_lark_with_progress, LarkDriveFileListResult, LarkHistoryEntry,
    LarkImportProgress, LarkSearchItem, LarkSyncResult, PluginDiagnostic, PluginHost, PluginMeta,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

const REPO_ROOT: &str = r"E:\aigc\Rust\Json2docx";

struct PendingWindowDocs(Mutex<HashMap<String, LoadedDocPayload>>);
struct WindowSeq(AtomicUsize);

fn resolve_webview_dir() -> PathBuf {
    let preferred = resolve_auth_storage_dir().join("webview-data");
    if fs::create_dir_all(&preferred).is_ok() {
        preferred
    } else {
        let fallback = std::env::temp_dir().join("json2docx-webview");
        let _ = fs::create_dir_all(&fallback);
        fallback
    }
}

#[derive(Clone, Serialize)]
struct AgentApiInfo {
    url: String,
    rest_url: String,
    mcp_url: String,
    token: String,
}

#[derive(Clone, Serialize)]
struct ExternalDocUpdate {
    doc: Document,
    path: String,
    source: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct LoadedDocPayload {
    doc: Document,
    path: String,
}

#[derive(Serialize)]
struct ExportResult {
    path: String,
    bytes: usize,
}

#[derive(Serialize)]
struct PickedAttachment {
    name: String,
    path: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct RecentDocItem {
    path: String,
    title: String,
    opened_at_ms: u64,
    is_lark: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lark_url: Option<String>,
}

const MAX_RECENT_DOCS: usize = 50;

fn recent_docs_file_path() -> PathBuf {
    resolve_auth_storage_dir().join("recent-docs.json")
}

fn legacy_recent_docs_file_path() -> PathBuf {
    resolve_repo_root().join("target/recent-docs.json")
}

fn read_recent_items(path: &Path) -> Vec<RecentDocItem> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn load_recent_docs_from_disk() -> Vec<RecentDocItem> {
    let primary = recent_docs_file_path();
    let mut items = read_recent_items(&primary);
    let legacy = legacy_recent_docs_file_path();
    if items.is_empty() && legacy != primary && legacy.exists() {
        let migrated: Vec<RecentDocItem> = read_recent_items(&legacy)
            .into_iter()
            .filter(|it| !it.path.trim().is_empty() && Path::new(&it.path).exists())
            .take(MAX_RECENT_DOCS)
            .collect();
        if !migrated.is_empty() {
            save_recent_docs_to_disk(&migrated);
            items = migrated;
        }
    }
    items
        .into_iter()
        .filter(|it| !it.path.trim().is_empty() && Path::new(&it.path).exists())
        .collect()
}

fn save_recent_docs_to_disk(items: &[RecentDocItem]) {
    let p = recent_docs_file_path();
    if let Err(err) = write_private_json(&p, &items) {
        eprintln!("保存最近打开文档列表失败: {err}");
    }
}

fn record_recent_doc(doc: &Document, path: &str) {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut list = load_recent_docs_from_disk();
    let key = trimmed.to_ascii_lowercase();
    list.retain(|it| it.path.to_ascii_lowercase() != key);

    let lark_url = doc
        .meta
        .custom
        .get("lark_doc_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let is_lark = lark_url.is_some()
        || doc
            .meta
            .custom
            .get("lark_doc_token")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
    let title = if doc.meta.title.trim().is_empty() {
        Path::new(trimmed)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名文档")
            .to_string()
    } else {
        doc.meta.title.trim().to_string()
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    list.insert(
        0,
        RecentDocItem {
            path: trimmed.to_string(),
            title,
            opened_at_ms: now_ms,
            is_lark,
            lark_url,
        },
    );
    if list.len() > MAX_RECENT_DOCS {
        list.truncate(MAX_RECENT_DOCS);
    }
    save_recent_docs_to_disk(&list);
}

fn resolve_repo_root() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from(REPO_ROOT));
    if cwd.join("docs/examples").exists() {
        return cwd;
    }
    PathBuf::from(REPO_ROOT)
}

fn resolve_base_dir(base_path: Option<&str>) -> PathBuf {
    let root = resolve_repo_root();
    if let Some(p) = base_path {
        let path = Path::new(p);
        if let Some(parent) = path.parent() {
            if parent.join("docs/examples").exists() {
                return parent.to_path_buf();
            }
            if root.join("docs/examples").exists() {
                return root;
            }
            return parent.to_path_buf();
        }
    }
    root
}

fn load_and_canonicalize(path: &Path) -> Result<LoadedDocPayload, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("读取文件 '{}' 失败: {e}", path.display()))?;
    let mut doc: Document = serde_json::from_str(&raw)
        .map_err(|e| format!("JSON 解析失败 '{}': {e}", path.display()))?;
    canonicalize_document(&mut doc);
    validate_document(&doc).map_err(|issues| {
        issues
            .iter()
            .map(|i| format!("{}: {}", i.path, i.message))
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    Ok(LoadedDocPayload {
        doc,
        path: path.to_string_lossy().into_owned(),
    })
}

fn initial_document_pair() -> (Document, String) {
    if let Some(arg_path) = std::env::args().nth(1) {
        let p = PathBuf::from(&arg_path);
        if p.exists() && p.is_file() {
            if let Ok(loaded) = load_and_canonicalize(&p) {
                return (loaded.doc, loaded.path);
            }
        }
    }
    let default_path = resolve_repo_root().join("docs/examples/demo-report.json");
    if let Ok(loaded) = load_and_canonicalize(&default_path) {
        return (loaded.doc, loaded.path);
    }
    let mut fallback = Document {
        schema_version: CURRENT_SCHEMA_VERSION.to_string(),
        doc_id: String::new(),
        rev: 1,
        annotations: Vec::new(),
        meta: DocumentMeta {
            title: "未命名文档".to_string(),
            ..Default::default()
        },
        blocks: Vec::new(),
    };
    canonicalize_document(&mut fallback);
    (fallback, String::new())
}

#[tauri::command]
fn load_initial_doc(
    window: tauri::Window,
    store: State<'_, DocumentStore>,
    pending: State<'_, PendingWindowDocs>,
) -> LoadedDocPayload {
    if let Ok(mut map) = pending.0.lock() {
        if let Some(payload) = map.remove(window.label()) {
            let _ = store.set_from_ui(payload.doc.clone(), payload.path.clone(), false);
            return payload;
        }
    }
    let snap = store.snapshot();
    record_recent_doc(&snap.doc, &snap.path);
    LoadedDocPayload {
        doc: snap.doc,
        path: snap.path,
    }
}

#[tauri::command]
fn list_recent_docs() -> Vec<RecentDocItem> {
    load_recent_docs_from_disk()
}

#[tauri::command]
fn open_recent_doc(
    path: String,
) -> Result<LoadedDocPayload, String> {
    let loaded = load_and_canonicalize(Path::new(&path))?;
    record_recent_doc(&loaded.doc, &loaded.path);
    Ok(loaded)
}

#[tauri::command]
fn remove_recent_doc(path: String) -> Vec<RecentDocItem> {
    let key = path.trim().to_ascii_lowercase();
    let mut list = load_recent_docs_from_disk();
    list.retain(|it| it.path.to_ascii_lowercase() != key);
    save_recent_docs_to_disk(&list);
    list
}

#[tauri::command]
fn sync_active_tab(
    store: State<'_, DocumentStore>,
    doc: Document,
    path: String,
    base_doc: Option<Document>,
) -> Result<u64, String> {
    store
        .activate_ui_document(doc, path, base_doc)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn register_workspace(window: tauri::Window, store: State<'_, DocumentStore>, seq: u64, active_tab_id: String, tabs: Vec<WorkspaceTab>) {
    store.register_workspace(window.label().to_string(), seq, active_tab_id, tabs);
}

#[tauri::command]
fn acknowledge_workspace_command(store: State<'_, DocumentStore>, request_id: String, ok: bool, message: Option<String>) {
    let result = if ok { Ok(serde_json::json!({"ok": true})) } else { Err(message.unwrap_or_else(|| "工作台拒绝操作".into())) };
    store.acknowledge_workspace_command(&request_id, result);
}

#[tauri::command]
fn create_new_window(
    app: tauri::AppHandle,
    pending: State<'_, PendingWindowDocs>,
    seq: State<'_, WindowSeq>,
    doc: Option<Document>,
    path: Option<String>,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<String, String> {
    let idx = seq.0.fetch_add(1, Ordering::Relaxed) + 1;
    let label = format!("win_{idx}");

    let init_doc = match doc {
        Some(mut d) => {
            canonicalize_document(&mut d);
            d
        }
        None => {
            let mut blank = Document {
                schema_version: CURRENT_SCHEMA_VERSION.to_string(),
                doc_id: String::new(),
                rev: 1,
                annotations: Vec::new(),
                meta: DocumentMeta {
                    title: format!("未命名文档 {idx}"),
                    ..Default::default()
                },
                blocks: Vec::new(),
            };
            canonicalize_document(&mut blank);
            blank
        }
    };
    let init_path = path.unwrap_or_default();

    if let Ok(mut map) = pending.0.lock() {
        map.insert(
            label.clone(),
            LoadedDocPayload {
                doc: init_doc,
                path: init_path,
            },
        );
    }

    let mut builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title("Json2docx — AI 原生本地文档工作台")
        .inner_size(1280.0, 820.0)
        .min_inner_size(920.0, 620.0)
        .decorations(false)
        .visible(true)
        .data_directory(resolve_webview_dir());

    if let (Some(px), Some(py)) = (x, y) {
        builder = builder.position(px.max(0.0), py.max(0.0));
    } else {
        builder = builder.center();
    }

    builder
        .build()
        .map_err(|e| format!("创建新窗口失败: {e}"))?;

    Ok(label)
}

#[tauri::command]
fn try_merge_window_into_other(
    app: tauri::AppHandle,
    window: tauri::Window,
    tabs: Vec<LoadedDocPayload>,
) -> Result<bool, String> {
    let cur_label = window.label().to_string();
    let Ok(cur_pos) = window.outer_position() else {
        return Ok(false);
    };
    let Ok(cur_size) = window.outer_size() else {
        return Ok(false);
    };
    let cx = cur_pos.x + (cur_size.width as i32) / 2;
    let cy = cur_pos.y + 24;

    for (label, target) in app.webview_windows() {
        if label == cur_label {
            continue;
        }
        if let (Ok(t_pos), Ok(t_size)) = (target.outer_position(), target.outer_size()) {
            let in_x = cx >= t_pos.x && cx <= t_pos.x + (t_size.width as i32);
            let in_y = cy >= t_pos.y - 24 && cy <= t_pos.y + 96;
            if in_x && in_y {
                app.emit_to(&label, "tabs:merge-incoming", tabs)
                    .map_err(|e| format!("发送合并事件失败: {e}"))?;
                let _ = window.close();
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[tauri::command]
fn list_other_windows(app: tauri::AppHandle, window: tauri::Window) -> Vec<String> {
    let cur = window.label();
    app.webview_windows()
        .keys()
        .filter(|l| l.as_str() != cur)
        .cloned()
        .collect()
}

#[tauri::command]
fn merge_into_window(
    app: tauri::AppHandle,
    window: tauri::Window,
    target_label: String,
    tabs: Vec<LoadedDocPayload>,
) -> Result<(), String> {
    app.emit_to(&target_label, "tabs:merge-incoming", tabs)
        .map_err(|e| format!("合并窗口失败: {e}"))?;
    let _ = window.close();
    Ok(())
}

#[tauri::command]
fn load_sample_doc(
    name: String,
) -> Result<LoadedDocPayload, String> {
    let safe_name = Path::new(&name)
        .file_name()
        .ok_or_else(|| "无效的样本文件名".to_string())?;
    let path = resolve_repo_root().join("docs/examples").join(safe_name);
    let loaded = load_and_canonicalize(&path)?;
    record_recent_doc(&loaded.doc, &loaded.path);
    Ok(loaded)
}

#[tauri::command]
fn open_json_dialog() -> Result<Option<LoadedDocPayload>, String> {
    let picked = rfd::FileDialog::new()
        .add_filter("JSON 文档", &["json"])
        .set_directory(resolve_repo_root().join("docs/examples"))
        .pick_file();
    match picked {
        Some(path) => {
            let loaded = load_and_canonicalize(&path)?;
            record_recent_doc(&loaded.doc, &loaded.path);
            Ok(Some(loaded))
        }
        None => Ok(None),
    }
}

#[tauri::command]
fn save_doc_to_file(
    store: State<'_, DocumentStore>,
    doc: Document,
    path: String,
    base_doc: Option<Document>,
) -> Result<u64, String> {
    if path.trim().is_empty() {
        return Err("未指定目标 JSON 文件路径".to_string());
    }
    let doc_for_recent = doc.clone();
    let rev = store
        .save_ui_document(doc, path.clone(), base_doc)
        .map_err(|e| e.to_string())?;
    record_recent_doc(&doc_for_recent, &path);
    Ok(rev)
}

#[tauri::command]
fn get_agent_api_info(info: State<'_, AgentApiInfo>) -> AgentApiInfo {
    info.inner().clone()
}

#[tauri::command]
fn issue_permanent_agent_config(
    store: State<'_, DocumentStore>,
    info: State<'_, AgentApiInfo>,
    client_name: Option<String>,
) -> Result<AgentApiInfo, String> {
    let name = client_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("默认本地 Agent (永久)");
    let (_, token) = store.ensure_persistent_agent_token(name)?;
    Ok(AgentApiInfo {
        url: info.url.clone(),
        rest_url: info.rest_url.clone(),
        mcp_url: info.mcp_url.clone(),
        token,
    })
}

#[tauri::command]
fn list_pending_pairings(store: State<'_, DocumentStore>) -> Vec<PendingPairing> {
    store.list_pending_pairings()
}

#[tauri::command]
fn decide_pairing(store: State<'_, DocumentStore>, pair_id: String, decision: PairingDecision) -> Result<(), String> {
    store.decide_pairing(&pair_id, decision)
}

#[tauri::command]
fn list_trusted_agents(store: State<'_, DocumentStore>) -> Vec<TrustedAgentInfo> {
    store.list_trusted_agents()
}

#[tauri::command]
fn revoke_trusted_agent(store: State<'_, DocumentStore>, id: String) -> Result<(), String> {
    store.revoke_trusted_agent(&id)
}

#[tauri::command]
fn render_preview_html(doc: Document, base_path: Option<String>) -> Result<String, String> {
    let mut normalized = doc;
    canonicalize_document(&mut normalized);
    let base_dir = resolve_base_dir(base_path.as_deref());
    render_html(
        &normalized,
        &HtmlRenderOptions {
            mode: HtmlMode::Standalone,
            embed_images: true,
            base_dir: Some(base_dir),
            theme: ThemeTokens::default_cn(),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_plugins(plugins: State<'_, Arc<PluginHost>>) -> Vec<PluginMeta> {
    plugins.list_plugins()
}

#[tauri::command]
fn run_plugins_lint(
    plugins: State<'_, Arc<PluginHost>>,
    doc: Document,
) -> Vec<PluginDiagnostic> {
    let mut normalized = doc;
    canonicalize_document(&mut normalized);
    plugins.run_lint_all(&normalized)
}

#[tauri::command]
fn list_structural_templates() -> Vec<StructuralTemplateMeta> {
    core_list_structural_templates()
}

#[tauri::command]
fn apply_structural_template(
    store: State<'_, DocumentStore>,
    template_id: String,
) -> Result<LoadedDocPayload, String> {
    let doc = build_structural_template(&template_id)
        .ok_or_else(|| format!("未找到结构模板: {template_id}"))?;
    let path = resolve_repo_root()
        .join(format!("target/drafts/{template_id}.json"))
        .to_string_lossy()
        .into_owned();
    if let Some(parent) = Path::new(&path).parent() {
        let _ = fs::create_dir_all(parent);
    }
    store
        .set_from_ui(doc.clone(), path.clone(), true)
        .map_err(|e| e.to_string())?;
    record_recent_doc(&doc, &path);
    Ok(LoadedDocPayload { doc, path })
}

#[tauri::command]
fn list_doc_history(store: State<'_, DocumentStore>) -> Vec<DocSnapshotSummary> {
    store.list_history()
}

#[tauri::command]
fn restore_doc_history(
    store: State<'_, DocumentStore>,
    target_rev: u64,
) -> Result<LoadedDocPayload, String> {
    let restored = store.restore_snapshot(target_rev).map_err(|e| e.to_string())?;
    Ok(LoadedDocPayload {
        doc: restored.doc,
        path: restored.path,
    })
}

#[tauri::command]
fn get_doc_history_diff(
    store: State<'_, DocumentStore>,
    target_rev: u64,
) -> Result<DocDiff, String> {
    store
        .get_snapshot_diff(target_rev)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn import_from_lark(
    app: tauri::AppHandle,
    store: State<'_, DocumentStore>,
    url: String,
) -> Result<LoadedDocPayload, String> {
    let base_dir = resolve_repo_root();
    let app_cb = app.clone();
    let fetched = tauri::async_runtime::spawn_blocking(move || {
        fetch_document_from_lark_with_progress(&url, &base_dir, move |p| {
            let _ = app_cb.emit("lark:import-progress", p);
        })
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("后台拉取任务失败: {e}"))??;

    let safe_id: String = fetched
        .document_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let file_stem = if safe_id.is_empty() {
        format!(
            "lark-import-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        )
    } else {
        safe_id
    };
    let import_path = resolve_repo_root().join(format!("target/imports/{file_stem}.json"));
    if let Some(parent) = import_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let path_str = import_path.to_string_lossy().into_owned();
    store
        .set_from_ui(fetched.doc.clone(), path_str.clone(), true)
        .map_err(|e| e.to_string())?;
    record_recent_doc(&fetched.doc, &path_str);

    let _ = app.emit(
        "lark:import-progress",
        LarkImportProgress {
            percent: 100,
            stage: "完成".to_string(),
            detail: "已生成本地 JSON 并打开编辑标签页".to_string(),
        },
    );

    Ok(LoadedDocPayload {
        doc: fetched.doc,
        path: path_str,
    })
}

#[tauri::command]
async fn search_lark_docs_cmd(query: String) -> Result<Vec<LarkSearchItem>, String> {
    tauri::async_runtime::spawn_blocking(move || search_lark_docs(&query).map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("飞书搜索任务失败: {e}"))?
}

#[tauri::command]
async fn list_lark_drive_files_cmd(
    folder_token: Option<String>,
    page_size: Option<u32>,
    page_token: Option<String>,
) -> Result<LarkDriveFileListResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        list_lark_drive_files(
            folder_token.as_deref(),
            page_size.unwrap_or(50),
            page_token.as_deref(),
            Some("EditedTime"),
            Some("DESC"),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("读取飞书云盘列表失败: {e}"))?
}

#[tauri::command]
async fn list_lark_history_cmd(doc_or_url: String) -> Result<Vec<LarkHistoryEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        list_lark_history(&doc_or_url).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("读取飞书历史版本失败: {e}"))?
}

#[tauri::command]
async fn revert_lark_history_cmd(
    store: State<'_, DocumentStore>,
    doc_or_url: String,
    history_version_id: String,
) -> Result<LoadedDocPayload, String> {
    let base_dir = resolve_repo_root();
    let target = doc_or_url.clone();
    let fetched = tauri::async_runtime::spawn_blocking(move || {
        revert_lark_history(&target, &history_version_id).map_err(|e| e.to_string())?;
        fetch_document_from_lark(&target, &base_dir).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("飞书云端回滚任务失败: {e}"))??;

    let cur_path = store.snapshot().path;
    let target_path = if cur_path.trim().is_empty() {
        resolve_repo_root()
            .join(format!("target/imports/{}.json", fetched.document_id))
            .to_string_lossy()
            .into_owned()
    } else {
        cur_path
    };
    if let Some(parent) = Path::new(&target_path).parent() {
        let _ = fs::create_dir_all(parent);
    }
    store
        .set_from_ui(fetched.doc.clone(), target_path.clone(), true)
        .map_err(|e| e.to_string())?;
    record_recent_doc(&fetched.doc, &target_path);
    Ok(LoadedDocPayload {
        doc: fetched.doc,
        path: target_path,
    })
}

#[tauri::command]
async fn sync_to_lark(
    app: tauri::AppHandle,
    store: State<'_, DocumentStore>,
    doc: Document,
    force_create: bool,
) -> Result<LarkSyncResult, String> {
    let mut normalized = doc;
    canonicalize_document(&mut normalized);
    let sync_source = normalized.clone();
    let (sync_baseline, sync_disk_baseline) = store.prepare_ui_sync(&sync_source)
        .map_err(|e| format!("无法开始飞书同步: {e}"))?;
    let base_dir = resolve_repo_root();
    let app_cb = app.clone();
    let (res, updated_doc) = tauri::async_runtime::spawn_blocking(move || {
        let r = sync_document_to_lark_with_progress(
            &mut normalized,
            &base_dir,
            force_create,
            move |p| {
                let _ = app_cb.emit("lark:sync-progress", p);
            },
        )
        .map_err(|e| e.to_string())?;
        Ok::<_, String>((r, normalized))
    })
    .await
    .map_err(|e| format!("后台任务失败: {e}"))??;

    store.save_synced_from_ui(&sync_baseline, &sync_source, sync_disk_baseline.as_deref(), updated_doc)
        .map_err(|e| format!("飞书云端同步已完成，但本地保存失败: {e}"))?;
    let _ = app.emit(
        "lark:sync-progress",
        LarkImportProgress {
            percent: 100,
            stage: "完成".to_string(),
            detail: "飞书文档已同步完成".to_string(),
        },
    );
    Ok(res)
}

#[tauri::command]
fn export_document_dialog(
    plugins: State<'_, Arc<PluginHost>>,
    doc: Document,
    format: String,
    base_path: Option<String>,
) -> Result<Option<ExportResult>, String> {
    let mut normalized = doc.without_annotations();
    canonicalize_document(&mut normalized);
    plugins
        .run_before_export(&mut normalized, &format)
        .map_err(|e| e.to_string())?;
    normalized.annotations.clear();

    let (ext, filter_name) = match format.as_str() {
        "html" => ("html", "HTML 文档"),
        "docx" => ("docx", "Word 文档 (.docx)"),
        "json" => ("json", "JSON 文档"),
        _ => return Err(format!("不支持的导出格式: {format}")),
    };

    let save_path = rfd::FileDialog::new()
        .add_filter(filter_name, &[ext])
        .set_file_name(&format!("document.{ext}"))
        .save_file();

    let Some(target_path) = save_path else {
        return Ok(None);
    };

    let base_dir = resolve_base_dir(base_path.as_deref());
    let bytes: Vec<u8> = match format.as_str() {
        "json" => export_json(&normalized, true)
            .map_err(|e| e.to_string())?
            .into_bytes(),
        "html" => render_html(
            &normalized,
            &HtmlRenderOptions {
                mode: HtmlMode::Standalone,
                embed_images: true,
                base_dir: Some(base_dir),
                theme: ThemeTokens::default_cn(),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?
        .into_bytes(),
        "docx" => render_docx(
            &normalized,
            &DocxRenderOptions {
                base_dir: Some(base_dir),
                theme: ThemeTokens::default_cn(),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?,
        _ => unreachable!(),
    };

    let len = bytes.len();
    doc_api::atomic_write(&target_path, &bytes)
        .map_err(|e| format!("写入 '{}' 失败: {e}", target_path.display()))?;

    Ok(Some(ExportResult {
        path: target_path.to_string_lossy().into_owned(),
        bytes: len,
    }))
}

#[tauri::command]
fn open_path_in_system(path: String) -> Result<(), String> {
    Command::new("cmd")
        .args(["/C", "start", "", &path])
        .spawn()
        .map_err(|e| format!("打开文件失败: {e}"))?;
    Ok(())
}

#[tauri::command]
fn pick_image_dialog() -> Result<Option<String>, String> {
    let picked = rfd::FileDialog::new()
        .add_filter("图片文件", &["png", "jpg", "jpeg", "webp", "gif"])
        .pick_file();
    let Some(path) = picked else {
        return Ok(None);
    };
    let bytes = fs::read(&path)
        .map_err(|e| format!("读取图片 '{}' 失败: {e}", path.display()))?;
    let mime = match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "application/octet-stream",
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(Some(format!("data:{mime};base64,{b64}")))
}

#[tauri::command]
fn pick_attachment_dialog() -> Result<Option<PickedAttachment>, String> {
    let picked = rfd::FileDialog::new().pick_file();
    let Some(path) = picked else {
        return Ok(None);
    };
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment")
        .to_string();
    Ok(Some(PickedAttachment {
        name,
        path: path.to_string_lossy().into_owned(),
    }))
}

#[tauri::command]
fn read_local_image_data_uri(path: String, base_path: Option<String>) -> Result<String, String> {
    if path.starts_with("data:") || path.starts_with("http://") || path.starts_with("https://") {
        return Ok(path);
    }
    let raw_path = PathBuf::from(&path);
    let resolved = if raw_path.is_absolute() {
        raw_path
    } else {
        let mut candidates = Vec::new();
        if let Some(bp) = base_path.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(parent) = Path::new(bp).parent() {
                candidates.push(parent.join(&raw_path));
            }
        }
        candidates.push(resolve_base_dir(base_path.as_deref()).join(&raw_path));
        candidates.push(resolve_repo_root().join(&raw_path));
        candidates
            .into_iter()
            .find(|candidate| candidate.exists())
            .ok_or_else(|| format!("未找到本地图片文件: {path}"))?
    };
    let bytes = fs::read(&resolved).map_err(|e| format!("读取本地图片失败: {e}"))?;
    let mime = match resolved
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        _ => "image/png",
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{b64}"))
}

fn log_fatal(msg: &str) {
    let primary = resolve_auth_storage_dir().join("desktop-error.log");
    if let Some(parent) = primary.parent() {
        if fs::create_dir_all(parent).is_ok() && fs::write(&primary, msg).is_ok() {
            return;
        }
    }
    let log_path = resolve_repo_root().join("target/desktop-error.log");
    let _ = fs::create_dir_all(log_path.parent().unwrap_or_else(|| Path::new(".")));
    let _ = fs::write(&log_path, msg);
}

fn main() {
    let (init_doc, init_path) = initial_document_pair();
    let store = DocumentStore::new(init_doc, init_path);
    if let Err(err) = store.set_auth_storage_dir(resolve_auth_storage_dir()) {
        let msg = format!("读取 Agent 授权信息失败: {err}");
        log_fatal(&msg);
        eprintln!("{msg}");
        std::process::exit(1);
    }
    let base_dir = resolve_repo_root();
    let plugins = default_plugin_host(&base_dir);

    let res = tauri::Builder::default()
        .manage(store.clone())
        .manage(plugins)
        .manage(PendingWindowDocs(Mutex::new(HashMap::new())))
        .manage(WindowSeq(AtomicUsize::new(0)))
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                window.state::<DocumentStore>().remove_workspace(window.label());
            }
        })
        .setup(move |app| {
            let wv_dir = resolve_webview_dir();

            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Json2docx — AI 原生本地文档工作台")
                .inner_size(1360.0, 860.0)
                .min_inner_size(960.0, 640.0)
                .decorations(false)
                .center()
                .visible(true)
                .data_directory(wv_dir)
                .build()
                .map_err(|e| {
                    let msg = format!("创建主窗口 WebView2 失败: {e}");
                    log_fatal(&msg);
                    e
                })?;

            // 注册人机同步回调：Agent 写入后实时推送事件给前端
            let app_handle = app.handle().clone();
            store.set_external_change_callback(Arc::new(move |doc, path, source| {
                let event = ExternalDocUpdate { doc, path, source };
                if event.source == "agent-open" {
                    let windows = app_handle.webview_windows();
                    let target = windows.iter().find(|(_, w)| w.is_focused().unwrap_or(false))
                        .or_else(|| windows.get_key_value("main"))
                        .or_else(|| windows.iter().next());
                    if let Some((label, _)) = target { let _ = app_handle.emit_to(label, "doc:external-updated", event); }
                } else {
                    let _ = app_handle.emit("doc:external-updated", event);
                }
            }));
            let workspace_app = app.handle().clone();
            store.set_workspace_callback(Arc::new(move |window, command| {
                let _ = workspace_app.emit_to(&window, "agent:workspace-command", command);
            }));
            let pairing_app = app.handle().clone();
            store.set_pairing_callback(Arc::new(move || {
                let _ = pairing_app.emit("agent:pair-request", ());
            }));

            // 启动嵌入式本地 HTTP + MCP 服务
            let (listener, port) = tauri::async_runtime::block_on(bind_local_listener(17890))
                .map_err(|e| {
                    let msg = format!("绑定本地 Agent 端口失败: {e}");
                    log_fatal(&msg);
                    e
                })?;
            let url = format!("http://127.0.0.1:{port}");
            store.write_runtime_info(port, &url, std::process::id())
                .map_err(|e| {
                    let msg = format!("写入 Agent 运行信息 (runtime.json) 失败: {e}");
                    log_fatal(&msg);
                    e
                })?;
            let base_dir = resolve_repo_root();
            let store_for_srv = store.clone();
            tauri::async_runtime::spawn(async move {
                let _ = spawn_with_listener(listener, store_for_srv, base_dir).await;
            });

            app.manage(AgentApiInfo {
                rest_url: format!("{url}/api/doc"),
                mcp_url: format!("{url}/mcp"),
                token: store.api_token().to_string(),
                url,
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            load_initial_doc,
            list_recent_docs,
            open_recent_doc,
            remove_recent_doc,
            sync_active_tab,
            register_workspace,
            acknowledge_workspace_command,
            create_new_window,
            try_merge_window_into_other,
            list_other_windows,
            merge_into_window,
            load_sample_doc,
            open_json_dialog,
            save_doc_to_file,
            get_agent_api_info,
            issue_permanent_agent_config,
            list_pending_pairings,
            decide_pairing,
            list_trusted_agents,
            revoke_trusted_agent,
            list_plugins,
            run_plugins_lint,
            list_structural_templates,
            apply_structural_template,
            list_doc_history,
            get_doc_history_diff,
            restore_doc_history,
            sync_to_lark,
            import_from_lark,
            search_lark_docs_cmd,
            list_lark_drive_files_cmd,
            list_lark_history_cmd,
            revert_lark_history_cmd,
            render_preview_html,
            export_document_dialog,
            open_path_in_system,
            pick_image_dialog,
            pick_attachment_dialog,
            read_local_image_data_uri
        ])
        .build(tauri::generate_context!())
        .map(|app| app.run(|handle, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                if let Err(err) = handle.state::<DocumentStore>().remove_runtime_info() {
                    eprintln!("清理 Agent 运行信息失败: {err}");
                }
            }
        }));

    if let Err(err) = res {
        let msg = format!("启动 Json2docx 桌面工作台失败: {err}");
        log_fatal(&msg);
        eprintln!("{msg}");
        std::process::exit(1);
    }
}
