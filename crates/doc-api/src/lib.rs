use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_core::Stream;
use doc_core::{
    apply_patch, canonicalize_document, export_json, validate_document, AnnotationStatus, Block, BlockKind, DocAnnotation,
    build_structural_template, generate_json_schema, list_structural_templates, DocError, DocPatchOp, Document, DocumentMeta, Inline, ThemeTokens, CURRENT_SCHEMA_VERSION,
};
use doc_docx::{render_docx, DocxRenderOptions};
use doc_html::{render_html, HtmlMode, HtmlRenderOptions};
use doc_plugin::{
    add_lark_comment, add_lark_reply, copy_lark_drive_file_raw, copy_lark_file,
    download_lark_cover, download_lark_media, fetch_document_from_lark,
    get_lark_history_revert_status, get_lark_permission_setting, get_lark_wiki_node,
    insert_lark_media, list_lark_comments, list_lark_drive_files, list_lark_history, list_lark_wiki_nodes,
    list_lark_wiki_spaces, preview_lark_media, react_lark_reply, resolve_lark_comment,
    restore_lark_comment, revert_lark_history, search_lark_docs, sync_document_to_lark,
    update_lark_doc, update_lark_reply, update_lark_title, update_lark_whiteboard,
    upload_lark_media, validate_lark_draft_script, LarkAddCommentRequest, LarkAddReplyRequest,
    LarkCopyRequest, LarkListCommentsRequest, LarkMediaInsertRequest, LarkMediaUploadRequest,
    LarkReactReplyRequest, LarkScriptRequest, LarkUpdateReplyRequest, LarkUpdateRequest,
    LarkUpdateTitleRequest, LarkWhiteboardUpdateRequest, LarkWikiNodeListRequest, PluginHost,
};
use std::collections::HashMap;
use std::convert::Infallible;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

mod auth;
pub use auth::{resolve_auth_storage_dir, write_private_json, PairingCallback, PairingDecision, PendingPairing, TrustedAgentInfo};

pub type DocChangeCallback = Arc<dyn Fn(Document, String, String) + Send + Sync>;
pub type WorkspaceCommandCallback = Arc<dyn Fn(String, Value) + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceTab {
    pub id: String,
    pub doc_id: String,
    pub title: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceWindow {
    pub window: String,
    pub seq: u64,
    pub active_tab_id: String,
    pub tabs: Vec<WorkspaceTab>,
}

/// 人机共享文档状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedDocState {
    pub doc: Document,
    pub path: String,
}

/// 实时状态事件类型（用于 SSE 与长等待工具）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StoreEventKind {
    Snapshot,
    AnnotationChanged,
    DocUpdated,
    TabChanged,
    Lagged,
}

impl StoreEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::AnnotationChanged => "annotation_changed",
            Self::DocUpdated => "doc_updated",
            Self::TabChanged => "tab_changed",
            Self::Lagged => "lagged",
        }
    }
}

/// 实时状态事件载荷。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreEvent {
    pub seq: u64,
    pub kind: StoreEventKind,
    pub doc_id: String,
    pub rev: u64,
    pub annotation_count: usize,
    pub open_annotation_count: usize,
    pub timestamp_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

const EVENT_CHANNEL_CAPACITY: usize = 128;

fn count_open_annotations(doc: &Document) -> usize {
    doc.annotations
        .iter()
        .filter(|ann| ann.status == AnnotationStatus::Open)
        .count()
}

fn build_store_event(seq: u64, kind: StoreEventKind, doc: &Document, message: Option<String>) -> StoreEvent {
    StoreEvent {
        seq,
        kind,
        doc_id: doc.doc_id.clone(),
        rev: doc.rev,
        annotation_count: doc.annotations.len(),
        open_annotation_count: count_open_annotations(doc),
        timestamp_ms: now_ms(),
        message,
    }
}

/// 块级 Diff 变更类型。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    Added,
    Removed,
    Modified,
    MetaChanged,
    AnnotationChanged,
}

/// 单个结构块的变更详情。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockDiffItem {
    pub kind: DiffKind,
    pub block_id: String,
    pub block_type: String,
    pub label: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// 两个版本之间的完整文档 Diff。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocDiff {
    pub from_rev: Option<u64>,
    pub to_rev: u64,
    pub added_count: usize,
    pub removed_count: usize,
    pub modified_count: usize,
    pub items: Vec<BlockDiffItem>,
}

/// 历史版本快照（版本控制记录与回滚用）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocSnapshot {
    pub rev: u64,
    pub timestamp_ms: u64,
    pub source: String,
    pub title: String,
    pub block_count: usize,
    pub doc: Document,
    pub diff: DocDiff,
}

/// 快照摘要（含 Diff 统计，不含大体积正文）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocSnapshotSummary {
    pub rev: u64,
    pub timestamp_ms: u64,
    pub source: String,
    pub title: String,
    pub block_count: usize,
    pub added_count: usize,
    pub removed_count: usize,
    pub modified_count: usize,
    pub diff_summary: String,
}

const MAX_HISTORY_SNAPSHOTS: usize = 30;

fn block_type_label(block: &Block) -> (&'static str, &'static str) {
    match &block.kind {
        BlockKind::Heading { .. } => ("heading", "标题"),
        BlockKind::Paragraph { .. } => ("paragraph", "段落"),
        BlockKind::List { .. } => ("list", "列表"),
        BlockKind::Quote { .. } => ("quote", "引用"),
        BlockKind::Callout { .. } => ("callout", "提示框"),
        BlockKind::CodeBlock { .. } => ("code_block", "代码块"),
        BlockKind::Table { .. } => ("table", "表格"),
        BlockKind::Image { .. } => ("image", "图片"),
        BlockKind::Divider => ("divider", "分割线"),
        BlockKind::PageBreak => ("page_break", "分页符"),
        BlockKind::Toc { .. } => ("toc", "目录"),
        BlockKind::Grid { .. } => ("grid", "分栏"),
    }
}

fn inlines_plain_text(inlines: &[Inline]) -> String {
    let mut s = String::new();
    for i in inlines {
        match i {
            Inline::Text { text, .. } => s.push_str(text),
            Inline::LineBreak => s.push('\n'),
        }
    }
    s
}

fn block_readable_text(block: &Block) -> String {
    match &block.kind {
        BlockKind::Heading { level, inlines } => {
            format!("[H{level}] {}", inlines_plain_text(inlines))
        }
        BlockKind::Paragraph { inlines, .. } => inlines_plain_text(inlines),
        BlockKind::List { kind, items } => items
            .iter()
            .map(|item| {
                let prefix = match (kind, item.checked) {
                    (doc_core::ListKind::Task, Some(true)) => "[x] ",
                    (doc_core::ListKind::Task, _) => "[ ] ",
                    (doc_core::ListKind::Ordered, _) => "1. ",
                    _ => "• ",
                };
                format!("{prefix}{}", inlines_plain_text(&item.inlines))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        BlockKind::Quote {
            inlines,
            attribution,
        } => {
            let mut s = inlines_plain_text(inlines);
            if let Some(a) = attribution {
                s.push_str(&format!(" — {a}"));
            }
            s
        }
        BlockKind::Callout { title, blocks, .. } => {
            let mut parts = Vec::new();
            if let Some(t) = title {
                parts.push(t.clone());
            }
            for b in blocks {
                parts.push(block_readable_text(b));
            }
            parts.join("\n")
        }
        BlockKind::CodeBlock { language, code, .. } => {
            let lang = language.as_deref().unwrap_or("text");
            format!("```{lang}\n{code}\n```")
        }
        BlockKind::Table { headers, rows, .. } => {
            let fmt_rows = |rs: &[doc_core::TableRow]| -> Vec<String> {
                rs.iter()
                    .map(|r| {
                        r.cells
                            .iter()
                            .map(|c| inlines_plain_text(&c.inlines))
                            .collect::<Vec<_>>()
                            .join(" | ")
                    })
                    .collect()
            };
            let mut all = fmt_rows(headers);
            all.extend(fmt_rows(rows));
            all.join("\n")
        }
        BlockKind::Image { src, caption, .. } => {
            let cap = caption.as_deref().unwrap_or("");
            if src.starts_with("data:") {
                format!("[图片] {cap}")
            } else {
                format!("[图片: {src}] {cap}")
            }
        }
        BlockKind::Divider => "---".to_string(),
        BlockKind::PageBreak => "=== 分页符 ===".to_string(),
        BlockKind::Toc { title, .. } => format!("[目录] {}", title.as_deref().unwrap_or("目录")),
        BlockKind::Grid { columns } => columns
            .iter()
            .flat_map(|c| c.blocks.iter().map(block_readable_text))
            .collect::<Vec<_>>()
            .join(" | "),
    }
}

fn annotation_readable_text(annotation: &DocAnnotation) -> String {
    let status = match annotation.status {
        AnnotationStatus::Open => "待处理",
        AnnotationStatus::Resolved => "已解决",
    };
    let mut parts = vec![format!("[{status}] {}", annotation.comment)];
    if !annotation.quote.is_empty() { parts.push(format!("引用: {}", annotation.quote)); }
    if let Some(prefix) = &annotation.prefix { parts.push(format!("前文: {prefix}")); }
    if let Some(suffix) = &annotation.suffix { parts.push(format!("后文: {suffix}")); }
    if let Some(resolution) = &annotation.resolution { parts.push(format!("解决说明: {resolution}")); }
    parts.push(format!("批注 ID: {} / 块 ID: {} / 创建: {} / 更新: {}", annotation.id, annotation.block_id, annotation.created_at_ms, annotation.updated_at_ms));
    parts.join("\n")
}

/// 计算两个文档版本之间的结构化 Diff。
pub fn compute_doc_diff(prev: Option<&Document>, curr: &Document) -> DocDiff {
    let Some(old) = prev else {
        return DocDiff {
            from_rev: None,
            to_rev: curr.rev,
            added_count: 0,
            removed_count: 0,
            modified_count: 0,
            items: Vec::new(),
        };
    };

    let mut items = Vec::new();
    let mut added_count = 0usize;
    let mut removed_count = 0usize;
    let mut modified_count = 0usize;

    let meta_fields: [(&str, String, String); 5] = [
        ("文档标题", old.meta.title.clone(), curr.meta.title.clone()),
        (
            "副标题",
            old.meta.subtitle.clone().unwrap_or_default(),
            curr.meta.subtitle.clone().unwrap_or_default(),
        ),
        (
            "摘要",
            old.meta.summary.clone().unwrap_or_default(),
            curr.meta.summary.clone().unwrap_or_default(),
        ),
        (
            "日期",
            old.meta.date.clone().unwrap_or_default(),
            curr.meta.date.clone().unwrap_or_default(),
        ),
        ("作者", old.meta.authors.join(", "), curr.meta.authors.join(", ")),
    ];
    for (label, before_val, after_val) in meta_fields {
        if before_val != after_val {
            modified_count += 1;
            items.push(BlockDiffItem {
                kind: DiffKind::MetaChanged,
                block_id: "meta".to_string(),
                block_type: "meta".to_string(),
                label: label.to_string(),
                before: Some(before_val),
                after: Some(after_val),
            });
        }
    }

    let old_map: HashMap<&str, &Block> = old.blocks.iter().map(|b| (b.id.as_str(), b)).collect();
    let new_map: HashMap<&str, &Block> = curr.blocks.iter().map(|b| (b.id.as_str(), b)).collect();

    for old_b in &old.blocks {
        if !new_map.contains_key(old_b.id.as_str()) {
            let (bt, label) = block_type_label(old_b);
            removed_count += 1;
            items.push(BlockDiffItem {
                kind: DiffKind::Removed,
                block_id: old_b.id.clone(),
                block_type: bt.to_string(),
                label: label.to_string(),
                before: Some(block_readable_text(old_b)),
                after: None,
            });
        }
    }

    for new_b in &curr.blocks {
        match old_map.get(new_b.id.as_str()) {
            None => {
                let (bt, label) = block_type_label(new_b);
                added_count += 1;
                items.push(BlockDiffItem {
                    kind: DiffKind::Added,
                    block_id: new_b.id.clone(),
                    block_type: bt.to_string(),
                    label: label.to_string(),
                    before: None,
                    after: Some(block_readable_text(new_b)),
                });
            }
            Some(old_b) => {
                if serde_json::to_value(old_b).ok() != serde_json::to_value(new_b).ok() {
                    let (bt, label) = block_type_label(new_b);
                    modified_count += 1;
                    items.push(BlockDiffItem {
                        kind: DiffKind::Modified,
                        block_id: new_b.id.clone(),
                        block_type: bt.to_string(),
                        label: label.to_string(),
                        before: Some(block_readable_text(old_b)),
                        after: Some(block_readable_text(new_b)),
                    });
                }
            }
        }
    }

    let old_annotations: HashMap<&str, &DocAnnotation> = old.annotations.iter().map(|a| (a.id.as_str(), a)).collect();
    let new_annotations: HashMap<&str, &DocAnnotation> = curr.annotations.iter().map(|a| (a.id.as_str(), a)).collect();
    for ann in &old.annotations {
        if !new_annotations.contains_key(ann.id.as_str()) {
            removed_count += 1;
            items.push(BlockDiffItem {
                kind: DiffKind::AnnotationChanged,
                block_id: ann.block_id.clone(), block_type: "annotation".into(), label: "批注".into(),
                before: Some(annotation_readable_text(ann)), after: None,
            });
        }
    }
    for ann in &curr.annotations {
        match old_annotations.get(ann.id.as_str()) {
            None => {
                added_count += 1;
                items.push(BlockDiffItem {
                    kind: DiffKind::AnnotationChanged,
                    block_id: ann.block_id.clone(), block_type: "annotation".into(), label: "批注".into(),
                    before: None, after: Some(annotation_readable_text(ann)),
                });
            }
            Some(old_ann) if *old_ann != ann => {
                modified_count += 1;
                items.push(BlockDiffItem {
                    kind: DiffKind::AnnotationChanged,
                    block_id: ann.block_id.clone(), block_type: "annotation".into(), label: "批注".into(),
                    before: Some(annotation_readable_text(old_ann)), after: Some(annotation_readable_text(ann)),
                });
            }
            _ => {}
        }
    }

    DocDiff {
        from_rev: Some(old.rev),
        to_rev: curr.rev,
        added_count,
        removed_count,
        modified_count,
        items,
    }
}

fn format_diff_summary(diff: &DocDiff) -> String {
    if diff.from_rev.is_none() {
        return "初始版本".to_string();
    }
    let mut parts = Vec::new();
    if diff.added_count > 0 {
        parts.push(format!("+{} 项", diff.added_count));
    }
    if diff.modified_count > 0 {
        parts.push(format!("~{} 处修改", diff.modified_count));
    }
    if diff.removed_count > 0 {
        parts.push(format!("-{} 项", diff.removed_count));
    }
    if parts.is_empty() {
        "无内容变更".to_string()
    } else {
        parts.join(" / ")
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// Opening legacy JSON may generate missing/duplicate IDs in memory. Compare the
// original disk document without mistaking those generated IDs for edits.
fn disk_matches_baseline(disk: &Document, base: &Document) -> bool {
    fn align(disk: &[Block], base: &mut [Block], seen: &mut std::collections::HashSet<String>) {
        for (d, b) in disk.iter().zip(base.iter_mut()) {
            if d.id.trim().is_empty() || !seen.insert(d.id.clone()) { b.id = d.id.clone(); }
            match (&d.kind, &mut b.kind) {
                (BlockKind::List { items: di, .. }, BlockKind::List { items: bi, .. }) => {
                    for (d, b) in di.iter().zip(bi.iter_mut()) { align(&d.children, &mut b.children, seen); }
                }
                (BlockKind::Callout { blocks: db, .. }, BlockKind::Callout { blocks: bb, .. }) => align(db, bb, seen),
                (BlockKind::Grid { columns: dc }, BlockKind::Grid { columns: bc }) => {
                    for (d, b) in dc.iter().zip(bc.iter_mut()) { align(&d.blocks, &mut b.blocks, seen); }
                }
                _ => {}
            }
        }
    }
    let mut expected = base.clone();
    if disk.doc_id.trim().is_empty() { expected.doc_id = disk.doc_id.clone(); }
    if disk.schema_version.trim().is_empty() { expected.schema_version = disk.schema_version.clone(); }
    if disk.rev == 0 { expected.rev = 0; }
    align(&disk.blocks, &mut expected.blocks, &mut std::collections::HashSet::new());
    let mut seen = std::collections::HashSet::new();
    for (disk_ann, expected_ann) in disk.annotations.iter().zip(&mut expected.annotations) {
        if disk_ann.id.trim().is_empty() || !seen.insert(&disk_ann.id) {
            expected_ann.id = disk_ann.id.clone();
        }
    }
    disk == &expected
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let temp = parent.join(format!(".json2docx-{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(&temp); }
    result
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> { fs::rename(from, to) }

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" { fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32; }
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // REPLACE_EXISTING | WRITE_THROUGH; source and destination share a directory.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0x1 | 0x8) } == 0 {
        Err(std::io::Error::last_os_error())
    } else { Ok(()) }
}

/// 线程安全的唯一数据源状态管理器（桌面端 UI 与 AI Agent 共用）。
#[derive(Clone)]
pub struct DocumentStore {
    inner: Arc<RwLock<SharedDocState>>,
    history: Arc<RwLock<Vec<DocSnapshot>>>,
    on_external_change: Arc<RwLock<Option<DocChangeCallback>>>,
    api_token: Arc<String>,
    auth: Arc<Mutex<auth::AuthState>>,
    pairing_callback: Arc<RwLock<Option<PairingCallback>>>,
    workspace: Arc<RwLock<HashMap<String, WorkspaceWindow>>>,
    workspace_callback: Arc<RwLock<Option<WorkspaceCommandCallback>>>,
    workspace_pending: Arc<Mutex<HashMap<String, std::sync::mpsc::SyncSender<Result<Value, String>>>>>,
    event_seq: Arc<AtomicU64>,
    last_annotation_seq: Arc<AtomicU64>,
    event_tx: broadcast::Sender<StoreEvent>,
}

impl DocumentStore {
    pub fn new(mut doc: Document, path: impl Into<String>) -> Self {
        canonicalize_document(&mut doc);
        let init_diff = compute_doc_diff(None, &doc);
        let init_snap = DocSnapshot {
            rev: doc.rev,
            timestamp_ms: now_ms(),
            source: "init".to_string(),
            title: doc.meta.title.clone(),
            block_count: doc.blocks.len(),
            doc: doc.clone(),
            diff: init_diff,
        };
        let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            inner: Arc::new(RwLock::new(SharedDocState {
                doc,
                path: path.into(),
            })),
            history: Arc::new(RwLock::new(vec![init_snap])),
            on_external_change: Arc::new(RwLock::new(None)),
            api_token: Arc::new(format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())),
            auth: Arc::new(Mutex::new(auth::AuthState::new(resolve_auth_storage_dir()))),
            pairing_callback: Arc::new(RwLock::new(None)),
            workspace: Arc::new(RwLock::new(HashMap::new())),
            workspace_callback: Arc::new(RwLock::new(None)),
            workspace_pending: Arc::new(Mutex::new(HashMap::new())),
            event_seq: Arc::new(AtomicU64::new(0)),
            last_annotation_seq: Arc::new(AtomicU64::new(0)),
            event_tx,
        }
    }

    /// 返回当前单调递增的事件序列号。
    pub fn current_event_seq(&self) -> u64 {
        self.event_seq.load(Ordering::SeqCst)
    }

    /// 返回最近一次批注变更对应的事件序列号。
    pub fn last_annotation_seq(&self) -> u64 {
        self.last_annotation_seq.load(Ordering::SeqCst)
    }

    /// 订阅实时变更事件广播。
    pub fn subscribe_events(&self) -> broadcast::Receiver<StoreEvent> {
        self.event_tx.subscribe()
    }

    /// 生成当前状态对应的快照事件（不递增序列号）。
    pub fn snapshot_event(&self) -> StoreEvent {
        let doc = self.snapshot().doc;
        build_store_event(self.current_event_seq(), StoreEventKind::Snapshot, &doc, None)
    }

    /// 在不持有写锁的情况下递增序列号并广播实时事件。
    fn publish_event(&self, kind: StoreEventKind, doc: &Document) -> u64 {
        let seq = self.event_seq.fetch_add(1, Ordering::SeqCst) + 1;
        if kind == StoreEventKind::AnnotationChanged {
            self.last_annotation_seq.fetch_max(seq, Ordering::SeqCst);
        }
        let event = build_store_event(seq, kind, doc, None);
        let _ = self.event_tx.send(event);
        seq
    }

    fn publish_doc_event(&self, annotations_changed: bool, doc: &Document) {
        let kind = if annotations_changed {
            StoreEventKind::AnnotationChanged
        } else {
            StoreEventKind::DocUpdated
        };
        self.publish_event(kind, doc);
    }

    pub fn api_token(&self) -> &str { self.api_token.as_str() }

    pub fn register_workspace(&self, window: String, seq: u64, active_tab_id: String, tabs: Vec<WorkspaceTab>) {
        let updated = {
            let Ok(mut windows) = self.workspace.write() else { return; };
            if windows.get(&window).map(|w| w.seq > seq).unwrap_or(false) { return; }
            windows.insert(window.clone(), WorkspaceWindow { window, seq, active_tab_id, tabs });
            true
        };
        if updated {
            let doc = self.snapshot().doc;
            self.publish_event(StoreEventKind::TabChanged, &doc);
        }
    }

    pub fn remove_workspace(&self, window: &str) {
        let removed = self.workspace.write().ok().and_then(|mut w| w.remove(window)).is_some();
        if removed {
            let doc = self.snapshot().doc;
            self.publish_event(StoreEventKind::TabChanged, &doc);
        }
    }

    pub fn set_workspace_callback(&self, callback: WorkspaceCommandCallback) {
        if let Ok(mut cb) = self.workspace_callback.write() { *cb = Some(callback); }
    }

    pub fn acknowledge_workspace_command(&self, id: &str, result: Result<Value, String>) {
        if let Ok(mut pending) = self.workspace_pending.lock() {
            if let Some(sender) = pending.remove(id) { let _ = sender.send(result); }
        }
    }

    fn workspace_command(&self, window: &str, tab_id: &str, action: &str) -> Result<Value, DocError> {
        let exists = self.workspace.read().map(|w| w.get(window).map(|w| w.tabs.iter().any(|t| t.id == tab_id)).unwrap_or(false)).unwrap_or(false);
        if !exists { return Err(DocError::NotFound("窗口或标签不存在".into())); }
        let callback = self.workspace_callback.read().ok().and_then(|cb| cb.clone()).ok_or_else(|| DocError::Render("桌面工作台未连接".into()))?;
        let id = uuid::Uuid::new_v4().to_string();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        self.workspace_pending.lock().map_err(|_| DocError::Render("工作台请求锁不可用".into()))?.insert(id.clone(), sender);
        callback(window.into(), json!({"request_id": id.clone(), "action": action, "tab_id": tab_id}));
        let result = receiver.recv_timeout(std::time::Duration::from_secs(30));
        if let Ok(mut pending) = self.workspace_pending.lock() { pending.remove(&id); }
        result.map_err(|_| DocError::Render("桌面工作台未在时限内响应".into()))?.map_err(DocError::Render)
    }

    fn push_snapshot(&self, doc: &Document, source: &str) {
        if let Ok(mut hist) = self.history.write() {
            if hist.last().map(|s| &s.doc == doc).unwrap_or(false) {
                return;
            }
            let previous = hist.iter().rev().find(|s| s.doc.doc_id == doc.doc_id);
            let diff = compute_doc_diff(previous.map(|s| &s.doc), doc);
            if previous.is_some() && diff.items.is_empty() {
                return;
            }
            hist.push(DocSnapshot {
                rev: doc.rev,
                timestamp_ms: now_ms(),
                source: source.to_string(),
                title: doc.meta.title.clone(),
                block_count: doc.blocks.len(),
                doc: doc.clone(),
                diff,
            });
            if hist.len() > MAX_HISTORY_SNAPSHOTS {
                let overflow = hist.len() - MAX_HISTORY_SNAPSHOTS;
                hist.drain(0..overflow);
            }
        }
    }

    pub fn list_history(&self) -> Vec<DocSnapshotSummary> {
        let doc_id = self.snapshot().doc.doc_id;
        self.history
            .read()
            .map(|h| {
                h.iter()
                    .rev()
                    .filter(|s| s.doc.doc_id == doc_id)
                    .map(|s| DocSnapshotSummary {
                        rev: s.rev,
                        timestamp_ms: s.timestamp_ms,
                        source: s.source.clone(),
                        title: s.title.clone(),
                        block_count: s.block_count,
                        added_count: s.diff.added_count,
                        removed_count: s.diff.removed_count,
                        modified_count: s.diff.modified_count,
                        diff_summary: format_diff_summary(&s.diff),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn get_snapshot_diff(&self, target_rev: u64) -> Result<DocDiff, DocError> {
        let doc_id = self.snapshot().doc.doc_id;
        let hist = self.history.read().expect("history lock poisoned");
        hist.iter()
            .rev()
            .find(|s| s.rev == target_rev && s.doc.doc_id == doc_id)
            .map(|s| s.diff.clone())
            .ok_or_else(|| DocError::NotFound(format!("未找到版本快照 rev={target_rev}")))
    }

    pub fn restore_snapshot(&self, target_rev: u64) -> Result<SharedDocState, DocError> {
        let doc_id = self.snapshot().doc.doc_id;
        let target_doc = {
            let hist = self.history.read().expect("history lock poisoned");
            hist.iter()
                .rev()
                .find(|s| s.rev == target_rev && s.doc.doc_id == doc_id)
                .map(|s| s.doc.clone())
                .ok_or_else(|| DocError::NotFound(format!("未找到版本快照 rev={target_rev}")))?
        };
        self.replace_from_agent(target_doc, None, &format!("restore-rev-{target_rev}"))
    }

    pub fn set_external_change_callback(&self, cb: DocChangeCallback) {
        if let Ok(mut guard) = self.on_external_change.write() {
            *guard = Some(cb);
        }
    }

    pub fn snapshot(&self) -> SharedDocState {
        self.inner.read().expect("DocumentStore lock poisoned").clone()
    }

    fn open_from_agent(&self, mut doc: Document, path: String) -> Result<SharedDocState, DocError> {
        canonicalize_document(&mut doc);
        validate_document(&doc).map_err(DocError::validation)?;
        let (updated, annotations_changed) = {
            let mut guard = self.inner.write().expect("DocumentStore lock poisoned");
            let annotations_changed = guard.doc.annotations != doc.annotations;
            guard.doc = doc;
            guard.path = path;
            (guard.clone(), annotations_changed)
        };
        self.push_snapshot(&updated.doc, "agent-open");
        self.publish_doc_event(annotations_changed, &updated.doc);
        if let Ok(cb) = self.on_external_change.read() {
            if let Some(cb) = cb.as_ref() { cb(updated.doc.clone(), updated.path.clone(), "agent-open".into()); }
        }
        Ok(updated)
    }

    fn save_as_from_agent(&self, path: String, overwrite: bool, base_rev: u64) -> Result<SharedDocState, DocError> {
        let updated = {
            let mut guard = self.inner.write().expect("DocumentStore lock poisoned");
            if guard.doc.rev != base_rev { return Err(DocError::Conflict { expected_rev: base_rev, current_rev: guard.doc.rev }); }
            if path.trim().is_empty() { return Err(DocError::Render("保存路径不能为空".into())); }
            if Path::new(&path).exists() && !overwrite { return Err(DocError::Render("目标文件已存在；请指定 overwrite=true".into())); }
            let text = export_json(&guard.doc, true)?;
            atomic_write(Path::new(&path), text.as_bytes())?;
            guard.path = path;
            guard.clone()
        };
        if let Ok(cb) = self.on_external_change.read() {
            if let Some(cb) = cb.as_ref() { cb(updated.doc.clone(), updated.path.clone(), "agent-save-as".into()); }
        }
        Ok(updated)
    }

    /// 桌面端打开或保存文档时同步更新共享状态（可选择是否写盘）。
    pub fn set_from_ui(
        &self,
        mut doc: Document,
        path: String,
        persist: bool,
    ) -> Result<u64, DocError> {
        canonicalize_document(&mut doc);
        validate_document(&doc).map_err(DocError::validation)?;
        let mut guard = self.inner.write().expect("DocumentStore lock poisoned");
        let same_document = guard.path == path && guard.doc.doc_id == doc.doc_id;
        if same_document && (guard.doc.rev > doc.rev || (guard.doc.rev == doc.rev && guard.doc != doc)) {
            return Err(DocError::Conflict { expected_rev: doc.rev, current_rev: guard.doc.rev });
        }
        if persist && !path.trim().is_empty() {
            let text = export_json(&doc, true)?;
            atomic_write(Path::new(&path), text.as_bytes())?;
        }
        let rev = doc.rev;
        let annotations_changed = guard.doc.annotations != doc.annotations;
        let changed = annotations_changed || guard.doc != doc || guard.path != path;
        guard.doc = doc.clone();
        guard.path = path;
        drop(guard);
        self.push_snapshot(&doc, "ui");
        if changed {
            self.publish_doc_event(annotations_changed, &doc);
        }
        Ok(rev)
    }

    /// Switch the agent's active tab only if its on-disk baseline is still current.
    pub fn activate_ui_document(&self, mut doc: Document, path: String, base: Option<Document>) -> Result<u64, DocError> {
        canonicalize_document(&mut doc);
        validate_document(&doc).map_err(DocError::validation)?;
        let mut guard = self.inner.write().expect("DocumentStore lock poisoned");
        if !path.is_empty() {
            let disk: Document = serde_json::from_slice(&fs::read(&path)?)?;
            let expected = base.as_ref().unwrap_or(&doc);
            if !disk_matches_baseline(&disk, expected) {
                return Err(DocError::Conflict { expected_rev: expected.rev, current_rev: disk.rev });
            }
        }
        if guard.path == path && guard.doc.doc_id == doc.doc_id &&
            (guard.doc.rev > doc.rev || (guard.doc.rev == doc.rev && guard.doc != doc)) {
            return Err(DocError::Conflict { expected_rev: doc.rev, current_rev: guard.doc.rev });
        }
        let rev = doc.rev;
        let annotations_changed = guard.doc.annotations != doc.annotations;
        let changed = annotations_changed || guard.doc != doc || guard.path != path;
        guard.doc = doc.clone();
        guard.path = path;
        drop(guard);
        self.push_snapshot(&doc, "ui");
        if changed {
            self.publish_doc_event(annotations_changed, &doc);
        }
        Ok(rev)
    }

    /// Save a tab without changing which document the agent is editing.
    pub fn save_ui_document(&self, mut doc: Document, path: String, base: Option<Document>) -> Result<u64, DocError> {
        canonicalize_document(&mut doc);
        validate_document(&doc).map_err(DocError::validation)?;
        let mut guard = self.inner.write().expect("DocumentStore lock poisoned");
        if base.is_none() && Path::new(&path).exists() {
            return Err(DocError::Render("保存已有文档时必须提供磁盘基线".into()));
        }
        if let Some(base) = base {
            let disk: Document = serde_json::from_slice(&fs::read(&path)?)?;
            if !disk_matches_baseline(&disk, &base) {
                return Err(DocError::Conflict { expected_rev: base.rev, current_rev: disk.rev });
            }
        }
        let active = !path.is_empty() && guard.path == path && guard.doc.doc_id == doc.doc_id;
        if active && (guard.doc.rev > doc.rev || (guard.doc.rev == doc.rev && guard.doc != doc)) {
            return Err(DocError::Conflict { expected_rev: doc.rev, current_rev: guard.doc.rev });
        }
        let text = export_json(&doc, true)?;
        atomic_write(Path::new(&path), text.as_bytes())?;
        let mut annotations_changed = false;
        let mut changed = false;
        if active {
            annotations_changed = guard.doc.annotations != doc.annotations;
            changed = annotations_changed || guard.doc != doc;
            guard.doc = doc.clone();
        }
        drop(guard);
        if active {
            self.push_snapshot(&doc, "ui");
            if changed {
                self.publish_doc_event(annotations_changed, &doc);
            }
        }
        Ok(doc.rev)
    }

    /// AI Agent 局部精准修改：事务应用 Patch、写回磁盘、广播通知桌面端。
    pub fn apply_agent_patch(
        &self,
        base_rev: Option<u64>,
        ops: Vec<DocPatchOp>,
        source: &str,
    ) -> Result<SharedDocState, DocError> {
        let (updated, annotations_changed) = {
            let mut guard = self.inner.write().expect("DocumentStore lock poisoned");
            if let Some(locked_arr) = guard
                .doc
                .meta
                .custom
                .get("locked_blocks")
                .and_then(|v| v.as_array())
            {
                let locked_ids: Vec<&str> =
                    locked_arr.iter().filter_map(|v| v.as_str()).collect();
                for op in &ops {
                    let target_id = match op {
                        DocPatchOp::UpdateBlock { block_id, .. }
                        | DocPatchOp::DeleteBlock { block_id } => Some(block_id.as_str()),
                        _ => None,
                    };
                    if let Some(id) = target_id {
                        if locked_ids.contains(&id) {
                            return Err(DocError::Render(format!(
                                "Block '{id}' 已被人类锁定，禁止 Agent 修改"
                            )));
                        }
                    }
                }
            }
            let mut candidate = guard.doc.clone();
            apply_patch(&mut candidate, base_rev, ops)?;
            if !guard.path.trim().is_empty() {
                let text = export_json(&candidate, true)?;
                atomic_write(Path::new(&guard.path), text.as_bytes())?;
            }
            let annotations_changed = guard.doc.annotations != candidate.annotations;
            guard.doc = candidate;
            (guard.clone(), annotations_changed)
        };
        self.push_snapshot(&updated.doc, source);
        self.publish_doc_event(annotations_changed, &updated.doc);

        if let Ok(cb_guard) = self.on_external_change.read() {
            if let Some(cb) = cb_guard.as_ref() {
                cb(updated.doc.clone(), updated.path.clone(), source.to_string());
            }
        }
        Ok(updated)
    }

    /// AI Agent 整篇替换文档（可选 base_rev 乐观锁）。
    pub fn replace_from_agent(
        &self,
        mut doc: Document,
        base_rev: Option<u64>,
        source: &str,
    ) -> Result<SharedDocState, DocError> {
        canonicalize_document(&mut doc);
        validate_document(&doc).map_err(DocError::validation)?;

        let (updated, annotations_changed) = {
            let mut guard = self.inner.write().expect("DocumentStore lock poisoned");
            if let Some(expected) = base_rev {
                if expected != guard.doc.rev {
                    return Err(DocError::Conflict {
                        expected_rev: expected,
                        current_rev: guard.doc.rev,
                    });
                }
            }
            doc.rev = guard.doc.rev.saturating_add(1);
            if !guard.path.trim().is_empty() {
                let text = export_json(&doc, true)?;
                atomic_write(Path::new(&guard.path), text.as_bytes())?;
            }
            let annotations_changed = guard.doc.annotations != doc.annotations;
            guard.doc = doc;
            (guard.clone(), annotations_changed)
        };
        self.push_snapshot(&updated.doc, source);
        self.publish_doc_event(annotations_changed, &updated.doc);

        if let Ok(cb_guard) = self.on_external_change.read() {
            if let Some(cb) = cb_guard.as_ref() {
                cb(updated.doc.clone(), updated.path.clone(), source.to_string());
            }
        }
        Ok(updated)
    }

    /// Capture the active document and its disk baseline before a cloud sync.
    pub fn prepare_ui_sync(&self, source: &Document) -> Result<(SharedDocState, Option<Vec<u8>>), DocError> {
        let baseline = self.snapshot();
        if baseline.doc.doc_id != source.doc_id || baseline.doc.rev > source.rev ||
            (baseline.doc.rev == source.rev && baseline.doc != *source) {
            return Err(DocError::Conflict { expected_rev: source.rev, current_rev: baseline.doc.rev });
        }
        let disk_baseline = if baseline.path.trim().is_empty() {
            None
        } else {
            match fs::read(&baseline.path) {
                Ok(bytes) => {
                    let disk: Document = serde_json::from_slice(&bytes)?;
                    if !disk_matches_baseline(&disk, &baseline.doc) && !disk_matches_baseline(&disk, source) {
                        return Err(DocError::Render("磁盘文档与当前文档不一致，请先处理保存冲突".into()));
                    }
                    Some(bytes)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            }
        };
        Ok((baseline, disk_baseline))
    }

    /// Commit a UI-initiated cloud sync only if the active document has not
    /// changed since sync began (or has caught up to the submitted UI state).
    pub fn save_synced_from_ui(
        &self,
        baseline: &SharedDocState,
        source: &Document,
        disk_baseline: Option<&[u8]>,
        mut doc: Document,
    ) -> Result<SharedDocState, DocError> {
        if baseline.doc.doc_id != source.doc_id || baseline.doc.rev > source.rev ||
            (baseline.doc.rev == source.rev && baseline.doc != *source) {
            return Err(DocError::Conflict { expected_rev: source.rev, current_rev: baseline.doc.rev });
        }
        if doc.doc_id != source.doc_id || doc.annotations != source.annotations {
            return Err(DocError::Render("同步结果更改了文档身份或批注".into()));
        }
        canonicalize_document(&mut doc);
        validate_document(&doc).map_err(DocError::validation)?;

        let (updated, annotations_changed) = {
            let mut guard = self.inner.write().expect("DocumentStore lock poisoned");
            if guard.path != baseline.path || guard.doc.doc_id != source.doc_id ||
                (guard.doc != baseline.doc && guard.doc != *source) {
                return Err(DocError::Render("同步期间活动文档已更改，请处理冲突后重试本地保存".into()));
            }
            doc.rev = guard.doc.rev.max(source.rev).saturating_add(1);
            if !guard.path.trim().is_empty() {
                let disk_unchanged = match fs::read(&guard.path) {
                    Ok(bytes) => Some(bytes.as_slice()) == disk_baseline ||
                        serde_json::from_slice::<Document>(&bytes).ok()
                            .map(|disk| disk_matches_baseline(&disk, source)).unwrap_or(false),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => disk_baseline.is_none(),
                    Err(error) => return Err(error.into()),
                };
                if !disk_unchanged {
                    return Err(DocError::Render("同步期间磁盘文档已更改，请处理冲突后重试本地保存".into()));
                }
                let text = export_json(&doc, true)?;
                atomic_write(Path::new(&guard.path), text.as_bytes())?;
            }
            let annotations_changed = guard.doc.annotations != doc.annotations;
            guard.doc = doc;
            (guard.clone(), annotations_changed)
        };
        self.push_snapshot(&updated.doc, "lark-sync");
        self.publish_doc_event(annotations_changed, &updated.doc);
        if let Ok(cb) = self.on_external_change.read() {
            if let Some(cb) = cb.as_ref() {
                cb(updated.doc.clone(), updated.path.clone(), "lark-sync".into());
            }
        }
        Ok(updated)
    }

    pub fn export_to_path(
        &self,
        format: &str,
        output_path: &Path,
        base_dir: &Path,
    ) -> Result<usize, DocError> {
        let state = self.snapshot();
        export_document_to_path(&state.doc, format, output_path, base_dir)
    }
}

fn export_document_to_path(doc: &Document, format: &str, output_path: &Path, base_dir: &Path) -> Result<usize, DocError> {
        let clean_doc = doc.without_annotations();
        let bytes: Vec<u8> = match format {
            "json" => export_json(&clean_doc, true)?.into_bytes(),
            "html" => render_html(
                &clean_doc,
                &HtmlRenderOptions {
                    mode: HtmlMode::Standalone,
                    embed_images: true,
                    base_dir: Some(base_dir.to_path_buf()),
                    theme: ThemeTokens::default_cn(),
                    ..Default::default()
                },
            )?
            .into_bytes(),
            "docx" => render_docx(
                &clean_doc,
                &DocxRenderOptions {
                    base_dir: Some(base_dir.to_path_buf()),
                    theme: ThemeTokens::default_cn(),
                    ..Default::default()
                },
            )?,
            other => return Err(DocError::Render(format!("不支持的导出格式: {other}"))),
        };
        if let Some(parent) = output_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let len = bytes.len();
        atomic_write(output_path, &bytes)?;
        Ok(len)
}

#[derive(Clone)]
struct ApiAppState {
    store: DocumentStore,
    base_dir: PathBuf,
    plugins: Arc<PluginHost>,
}

fn document_base_dir(path: &str, fallback: &Path) -> PathBuf {
    Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(fallback).to_path_buf()
}

#[derive(Serialize)]
struct OutlineBlockItem {
    id: String,
    #[serde(rename = "type")]
    block_type: &'static str,
    preview: String,
}

fn inlines_preview(inlines: &[Inline]) -> String {
    let mut s = String::new();
    for i in inlines {
        match i {
            Inline::Text { text, .. } => s.push_str(text),
            Inline::LineBreak => s.push(' '),
        }
    }
    s.chars().take(80).collect()
}

fn block_summary(block: &Block) -> OutlineBlockItem {
    let (block_type, preview) = match &block.kind {
        BlockKind::Heading { level, inlines } => {
            ("heading", format!("H{level}: {}", inlines_preview(inlines)))
        }
        BlockKind::Paragraph { inlines, .. } => ("paragraph", inlines_preview(inlines)),
        BlockKind::List { items, .. } => ("list", format!("{} 项", items.len())),
        BlockKind::Quote { inlines, .. } => ("quote", inlines_preview(inlines)),
        BlockKind::Callout { title, .. } => ("callout", title.clone().unwrap_or_default()),
        BlockKind::CodeBlock { language, .. } => {
            ("code_block", language.clone().unwrap_or_else(|| "code".into()))
        }
        BlockKind::Table { rows, .. } => ("table", format!("{} 行", rows.len())),
        BlockKind::Image { src, .. } => ("image", src.clone()),
        BlockKind::Divider => ("divider", "---".to_string()),
        BlockKind::PageBreak => ("page_break", "分页符".to_string()),
        BlockKind::Toc { title, .. } => ("toc", title.clone().unwrap_or_else(|| "目录".into())),
        BlockKind::Grid { columns } => ("grid", format!("{} 栏布局", columns.len())),
    };
    OutlineBlockItem {
        id: block.id.clone(),
        block_type,
        preview,
    }
}

fn error_response(err: DocError) -> Response {
    let status = match &err {
        DocError::Conflict { .. } => StatusCode::CONFLICT,
        DocError::NotFound(_) => StatusCode::NOT_FOUND,
        DocError::Validation(_) | DocError::Json(_) => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "error": err.to_string() }))).into_response()
}

async fn health_handler(State(state): State<ApiAppState>) -> impl IntoResponse {
    let snap = state.store.snapshot();
    Json(json!({
        "status": "ok",
        "rev": snap.doc.rev,
        "event_seq": state.store.current_event_seq(),
        "doc_path": snap.path,
        "endpoints": {
            "rest": "/api/doc",
            "outline": "/api/doc/outline",
            "annotations": "/api/doc/annotations",
            "events": "/api/events",
            "patch": "/api/doc/patch",
            "export": "/api/doc/export",
            "mcp": "/mcp"
        }
    }))
}

async fn get_doc_handler(State(state): State<ApiAppState>) -> impl IntoResponse {
    Json(state.store.snapshot())
}

fn filter_annotations<'a>(doc: &'a Document, status: &str) -> Result<Vec<&'a DocAnnotation>, DocError> {
    let filter = match status {
        "all" => None,
        "open" => Some(AnnotationStatus::Open),
        "resolved" => Some(AnnotationStatus::Resolved),
        _ => return Err(DocError::validation(vec![doc_core::ValidationIssue::new(
            "status", "status 必须为 open、resolved 或 all",
        )])),
    };
    Ok(doc.annotations.iter()
        .filter(|ann| filter.map_or(true, |s| ann.status == s))
        .collect())
}

fn annotations_response(store: &DocumentStore, doc: &Document, status: &str) -> Result<Value, DocError> {
    let annotations = filter_annotations(doc, status)?;
    let open_count = count_open_annotations(doc);
    Ok(json!({
        "event_seq": store.current_event_seq(),
        "rev": doc.rev,
        "count": annotations.len(),
        "open_count": open_count,
        "annotations": annotations
    }))
}

async fn get_annotations_handler(State(state): State<ApiAppState>) -> impl IntoResponse {
    // "all" is a valid built-in filter and cannot fail.
    let doc = state.store.snapshot().doc;
    Json(annotations_response(&state.store, &doc, "all").expect("valid status"))
}

struct MpscEventStream(mpsc::Receiver<Event>);

impl Stream for MpscEventStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx).map(|opt| opt.map(Ok))
    }
}

#[derive(Deserialize, Default)]
struct EventsQuery {
    #[serde(default)]
    since_seq: Option<u64>,
}

fn sse_from_store_event(ev: &StoreEvent) -> Option<Event> {
    let data = serde_json::to_string(ev).ok()?;
    Some(
        Event::default()
            .event(ev.kind.as_str())
            .id(ev.seq.to_string())
            .data(data),
    )
}

async fn sse_events_handler(
    State(state): State<ApiAppState>,
    Query(query): Query<EventsQuery>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (tx, rx) = mpsc::channel::<Event>(64);
    let store = state.store.clone();
    let since_seq = query.since_seq;

    // 先订阅再读快照，避免连接建立瞬间错过并发写入事件。
    let mut broadcast_rx = store.subscribe_events();
    let initial = store.snapshot_event();

    tokio::spawn(async move {
        if let Some(ev) = sse_from_store_event(&initial) {
            if tx.send(ev).await.is_err() {
                return;
            }
        }
        let mut last_sent_seq = initial.seq;
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                received = broadcast_rx.recv() => {
                    match received {
                        Ok(store_event) => {
                            if since_seq.is_some_and(|s| store_event.seq <= s) || store_event.seq <= last_sent_seq {
                                continue;
                            }
                            last_sent_seq = store_event.seq;
                            if let Some(ev) = sse_from_store_event(&store_event) {
                                if tx.send(ev).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            let snap = store.snapshot().doc;
                            let seq = store.current_event_seq();
                            let lagged_event = build_store_event(
                                seq,
                                StoreEventKind::Lagged,
                                &snap,
                                Some(format!("事件流滞后（跳过 {skipped} 条），请重新拉取全量文档与批注状态")),
                            );
                            if let Some(ev) = sse_from_store_event(&lagged_event) {
                                if tx.send(ev).await.is_err() {
                                    break;
                                }
                            }
                            let snapshot_event = build_store_event(seq, StoreEventKind::Snapshot, &snap, None);
                            last_sent_seq = seq;
                            if let Some(ev) = sse_from_store_event(&snapshot_event) {
                                if tx.send(ev).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    Sse::new(MpscEventStream(rx)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    )
}

async fn get_outline_handler(State(state): State<ApiAppState>) -> impl IntoResponse {
    let snap = state.store.snapshot();
    let blocks: Vec<OutlineBlockItem> = snap.doc.blocks.iter().map(block_summary).collect();
    Json(json!({
        "rev": snap.doc.rev,
        "title": snap.doc.meta.title,
        "path": snap.path,
        "blocks": blocks
    }))
}

#[derive(Deserialize)]
struct PatchRequest {
    #[serde(default)]
    base_rev: Option<u64>,
    ops: Vec<DocPatchOp>,
}

async fn patch_doc_handler(
    State(state): State<ApiAppState>,
    Json(req): Json<PatchRequest>,
) -> Response {
    match state
        .store
        .apply_agent_patch(req.base_rev, req.ops, "agent-rest")
    {
        Ok(updated) => Json(json!({
            "rev": updated.doc.rev,
            "path": updated.path,
            "doc": updated.doc
        }))
        .into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct ReplaceDocRequest {
    #[serde(default)]
    base_rev: Option<u64>,
    doc: Document,
}

async fn replace_doc_handler(
    State(state): State<ApiAppState>,
    Json(req): Json<ReplaceDocRequest>,
) -> Response {
    match state
        .store
        .replace_from_agent(req.doc, req.base_rev, "agent-rest")
    {
        Ok(updated) => Json(json!({
            "rev": updated.doc.rev,
            "path": updated.path,
            "doc": updated.doc
        }))
        .into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct ExportRequest {
    format: String,
    output_path: String,
}

async fn export_doc_handler(
    State(state): State<ApiAppState>,
    Json(req): Json<ExportRequest>,
) -> Response {
    let out_path = PathBuf::from(&req.output_path);
    let snap = state.store.snapshot();
    let mut clean_doc = snap.doc.without_annotations();
    if let Err(e) = state.plugins.run_before_export(&mut clean_doc, &req.format) {
        return error_response(e);
    }
    let base = document_base_dir(&snap.path, &state.base_dir);
    match export_document_to_path(&clean_doc, &req.format, &out_path, &base) {
        Ok(bytes) => Json(json!({
            "path": out_path.to_string_lossy(),
            "bytes": bytes
        }))
        .into_response(),
        Err(e) => error_response(e),
    }
}

async fn list_plugins_handler(State(state): State<ApiAppState>) -> impl IntoResponse {
    Json(json!({ "plugins": state.plugins.list_plugins() }))
}

async fn lint_plugins_handler(State(state): State<ApiAppState>) -> impl IntoResponse {
    let snap = state.store.snapshot();
    let diagnostics = state.plugins.run_lint_all(&snap.doc);
    Json(json!({
        "rev": snap.doc.rev,
        "count": diagnostics.len(),
        "diagnostics": diagnostics
    }))
}

async fn history_handler(State(state): State<ApiAppState>) -> impl IntoResponse {
    Json(json!({ "snapshots": state.store.list_history() }))
}

async fn history_diff_handler(
    State(state): State<ApiAppState>,
    AxumPath(rev): AxumPath<u64>,
) -> Response {
    match state.store.get_snapshot_diff(rev) {
        Ok(diff) => Json(diff).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct LarkImportReq {
    url: String,
}

async fn lark_import_handler(
    State(state): State<ApiAppState>,
    Json(req): Json<LarkImportReq>,
) -> Response {
    match fetch_document_from_lark(&req.url, &state.base_dir) {
        Ok(fetched) => {
            let safe_id: String = fetched
                .document_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            let file_stem = if safe_id.is_empty() {
                "lark-import".to_string()
            } else {
                safe_id
            };
            let import_path = state.base_dir.join(format!("target/imports/{file_stem}.json"));
            if let Some(parent) = import_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let path_str = import_path.to_string_lossy().into_owned();
            if let Err(e) = state.store.set_from_ui(fetched.doc.clone(), path_str.clone(), true) {
                return error_response(e);
            }
            Json(json!({
                "document_id": fetched.document_id,
                "url": fetched.url,
                "path": path_str,
                "warnings": fetched.warnings,
                "doc": fetched.doc
            }))
            .into_response()
        }
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct LarkSyncReq {
    #[serde(default)]
    force_create: bool,
}

async fn lark_sync_handler(
    State(state): State<ApiAppState>,
    body: Option<Json<LarkSyncReq>>,
) -> Response {
    let force_create = body.map(|b| b.force_create).unwrap_or(false);
    let snap = state.store.snapshot();
    let mut doc = snap.doc;
    match sync_document_to_lark(&mut doc, &state.base_dir, force_create) {
        Ok(res) => {
            let _ = state.store.replace_from_agent(doc, None, "lark-sync");
            Json(res).into_response()
        }
        Err(e) => error_response(e),
    }
}

// ==================== MCP JSON-RPC 2.0 over HTTP ====================

#[derive(Deserialize)]
struct McpRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

fn mcp_ok(id: Value, result: Value) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    }))
    .into_response()
}

fn mcp_err(id: Value, code: i32, message: impl Into<String>) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    }))
    .into_response()
}

fn mcp_tools_list() -> Value {
    let mut out = json!({
        "tools": [
            {
                "name": "get_document",
                "description": "获取当前工作台正在编辑的完整结构化文档 JSON（含 rev 与文件路径）",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "get_outline",
                "description": "获取当前文档的块级大纲（每个块的 block_id、类型与内容摘要），便于精准局部修改",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "patch_document",
                "description": "以乐观锁方式对文档执行局部原子修改（UpdateMeta / UpdateBlock / InsertBlockAfter / AppendBlock / DeleteBlock / AddAnnotation / UpdateAnnotation / ResolveAnnotation / DeleteAnnotation），修改后自动落盘并实时同步到桌面端界面",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "base_rev": { "type": "integer", "description": "可选：期望的当前文档版本号，防止覆盖人类刚做出的修改" },
                        "ops": { "type": "array", "items": { "type": "object" } }
                    },
                    "required": ["ops"]
                }
            },
            {
                "name": "list_annotations",
                "description": "列出当前文档批注，可按处理状态筛选，并返回 event_seq 与 open_count 供实时监听使用",
                "inputSchema": { "type": "object", "properties": { "status": { "type": "string", "enum": ["open", "resolved", "all"], "default": "all" } } }
            },
            {
                "name": "wait_for_annotation_updates",
                "description": "异步等待批注变更（新增、修改、解决或删除）；若已存在比 since_seq 更新的批注变更则立即返回，否则在超时前即时唤醒返回最新批注列表",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "since_seq": { "type": "integer", "description": "可选：上次收到的 event_seq；默认取调用时刻的当前序列号，传 0 可立即检查已有批注变更" },
                        "status": { "type": "string", "enum": ["open", "resolved", "all"], "default": "open" },
                        "timeout_sec": { "type": "integer", "minimum": 1, "maximum": 55, "default": 25, "description": "最长等待秒数（自动限制在 1..=55 秒）" }
                    }
                }
            },
            {
                "name": "resolve_annotation",
                "description": "将指定批注标记为已解决并可附解决说明",
                "inputSchema": { "type": "object", "properties": { "annotation_id": { "type": "string" }, "resolution": { "type": "string" }, "base_rev": { "type": "integer" } }, "required": ["annotation_id"] }
            },
            {
                "name": "delete_annotation",
                "description": "删除指定批注",
                "inputSchema": { "type": "object", "properties": { "annotation_id": { "type": "string" }, "base_rev": { "type": "integer" } }, "required": ["annotation_id"] }
            },
            {
                "name": "replace_document",
                "description": "整体替换当前文档内容并同步到桌面端界面",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "base_rev": { "type": "integer" },
                        "doc": { "type": "object" }
                    },
                    "required": ["doc"]
                }
            },
            {
                "name": "export_document",
                "description": "将当前文档导出为 html、docx 或 json 到指定路径",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "format": { "type": "string", "enum": ["html", "docx", "json"] },
                        "output_path": { "type": "string" }
                    },
                    "required": ["format", "output_path"]
                }
            },
            {
                "name": "run_plugins_lint",
                "description": "运行已挂载的质检插件，返回当前文档的排版与结构诊断列表",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "sync_to_lark",
                "description": "将当前文档编译为飞书原生 XML 并通过 lark-cli 自动创建或更新飞书云文档",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "force_create": { "type": "boolean" }
                    }
                }
            },
            {"name":"new_document", "description":"新建空白文档并在工作台打开新标签", "inputSchema":{"type":"object","properties":{"title":{"type":"string"}}}},
            {"name":"open_document", "description":"按本地路径打开 JSON 文档并切换工作台标签", "inputSchema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}},
            {"name":"save_document_as", "description":"将当前文档保存为指定 JSON 路径；已有文件默认不覆盖", "inputSchema":{"type":"object","properties":{"path":{"type":"string"},"base_rev":{"type":"integer"},"overwrite":{"type":"boolean"}},"required":["path","base_rev"]}},
            {"name":"list_templates", "description":"列出可用的文档结构模板", "inputSchema":{"type":"object","properties":{}}},
            {"name":"get_document_schema", "description":"获取统一文档模型的 JSON Schema，用于构造和编辑文档", "inputSchema":{"type":"object","properties":{}}},
            {"name":"create_from_template", "description":"从模板创建文档并打开新标签", "inputSchema":{"type":"object","properties":{"template_id":{"type":"string"}},"required":["template_id"]}},
            {"name":"list_history", "description":"列出当前工作台的本地历史快照", "inputSchema":{"type":"object","properties":{}}},
            {"name":"get_history_diff", "description":"读取本地历史快照的差异", "inputSchema":{"type":"object","properties":{"rev":{"type":"integer"}},"required":["rev"]}},
            {"name":"restore_history", "description":"恢复本地历史快照并同步界面", "inputSchema":{"type":"object","properties":{"rev":{"type":"integer"}},"required":["rev"]}},
            {"name":"list_plugins", "description":"列出文档插件", "inputSchema":{"type":"object","properties":{}}},
            {"name":"import_from_lark", "description":"从飞书链接导入文档并在工作台打开", "inputSchema":{"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}},
            {"name":"search_lark_documents", "description":"搜索飞书云文档", "inputSchema":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}},
            {"name":"list_lark_history", "description":"查询飞书云文档历史版本", "inputSchema":{"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}},
            {"name":"revert_lark_history", "description":"回滚飞书云文档到指定历史版本，并重新导入到新标签", "inputSchema":{"type":"object","properties":{"url":{"type":"string"},"history_version_id":{"type":"string"}},"required":["url","history_version_id"]}},
            {"name":"preview_document", "description":"返回当前文档的 HTML 预览", "inputSchema":{"type":"object","properties":{}}},
            {"name":"list_recent_documents", "description":"列出工作台最近打开的本地文档", "inputSchema":{"type":"object","properties":{}}},
            {"name":"remove_recent_document", "description":"从最近文档列表移除路径（不删除文件）", "inputSchema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}},
            {"name":"list_tabs", "description":"列出工作台窗口、标签及当前选中标签", "inputSchema":{"type":"object","properties":{}}},
            {"name":"select_tab", "description":"切换到指定工作台标签并等待界面确认", "inputSchema":{"type":"object","properties":{"window":{"type":"string"},"tab_id":{"type":"string"}},"required":["window","tab_id"]}},
            {"name":"close_tab", "description":"关闭指定标签并等待保存和界面确认；不会自动放弃未保存文档", "inputSchema":{"type":"object","properties":{"window":{"type":"string"},"tab_id":{"type":"string"}},"required":["window","tab_id"]}}
        ]
    });
    if let Some(arr) = out.get_mut("tools").and_then(Value::as_array_mut) {
        arr.extend(lark_extended_mcp_tools());
    }
    out
}

fn lark_extended_mcp_tools() -> Vec<Value> {
    vec![
        json!({"name":"lark_update_doc", "description":"通过 lark-cli docs +update 定向更新飞书云文档（str_replace/block_delete/block_insert_after/block_copy_insert_after/block_replace/block_move_after/overwrite/append）", "inputSchema":{"type":"object","properties":{"doc":{"type":"string"},"command":{"type":"string"},"doc_format":{"type":"string"},"content":{"type":"string"},"pattern":{"type":"string"},"block_id":{"type":"string"},"start_block_id":{"type":"string"},"end_block_id":{"type":"string"},"src_block_ids":{"type":"array","items":{"type":"string"}},"revision_id":{"type":"integer"},"dry_run":{"type":"boolean"}},"required":["doc","command"]}}),
        json!({"name":"lark_history_revert_status", "description":"查询飞书云文档历史回滚异步任务状态", "inputSchema":{"type":"object","properties":{"url":{"type":"string"},"task_id":{"type":"string"}},"required":["url","task_id"]}}),
        json!({"name":"lark_insert_media", "description":"在飞书云文档末尾插入本地图片或附件（docs +media-insert）", "inputSchema":{"type":"object","properties":{"doc":{"type":"string"},"file":{"type":"string"},"media_type":{"type":"string"},"align":{"type":"string"},"caption":{"type":"string"},"file_view":{"type":"string"},"width":{"type":"integer"},"height":{"type":"integer"},"dry_run":{"type":"boolean"}},"required":["doc","file"]}}),
        json!({"name":"lark_upload_media", "description":"上传本地图片或附件到飞书云文档块（docs +media-upload）", "inputSchema":{"type":"object","properties":{"doc_id":{"type":"string"},"parent_node":{"type":"string"},"parent_type":{"type":"string"},"file":{"type":"string"},"dry_run":{"type":"boolean"}},"required":["doc_id","parent_node","parent_type","file"]}}),
        json!({"name":"lark_preview_media", "description":"预览并下载飞书文档媒体或评论图片（docs +media-preview）", "inputSchema":{"type":"object","properties":{"token":{"type":"string"},"output":{"type":"string"},"overwrite":{"type":"boolean"}},"required":["token","output"]}}),
        json!({"name":"lark_download_media", "description":"下载飞书文档媒体或白板缩略图（docs +media-download）", "inputSchema":{"type":"object","properties":{"token":{"type":"string"},"output":{"type":"string"},"media_type":{"type":"string"},"overwrite":{"type":"boolean"}},"required":["token","output"]}}),
        json!({"name":"lark_download_cover", "description":"下载飞书云文档封面图（docs +resource-download --type cover）", "inputSchema":{"type":"object","properties":{"url":{"type":"string"},"output":{"type":"string"},"overwrite":{"type":"boolean"}},"required":["url","output"]}}),
        json!({"name":"lark_script", "description":"执行飞书文档草稿校验/统计或初始化工作区（docs +script）", "inputSchema":{"type":"object","properties":{"command":{"type":"string"},"content":{"type":"string"},"doc":{"type":"string"},"presentation_decision":{"type":"string"},"dry_run":{"type":"boolean"}},"required":["command"]}}),
        json!({"name":"lark_update_whiteboard", "description":"更新飞书云文档内已有画板（docs +whiteboard-update）", "inputSchema":{"type":"object","properties":{"whiteboard_token":{"type":"string"},"input_format":{"type":"string"},"source":{"type":"string"},"overwrite":{"type":"boolean"},"idempotent_token":{"type":"string"},"dry_run":{"type":"boolean"}},"required":["whiteboard_token","input_format","source"]}}),
        json!({"name":"lark_copy_file", "description":"复制飞书云文档/文件副本（drive +copy）", "inputSchema":{"type":"object","properties":{"token_or_url":{"type":"string"},"doc_type":{"type":"string"},"folder_token":{"type":"string"},"name":{"type":"string"},"dry_run":{"type":"boolean"}},"required":["token_or_url"]}}),
        json!({"name":"lark_copy_drive_file_raw", "description":"调用原生 API 复制飞书云盘文件副本（drive files copy）", "inputSchema":{"type":"object","properties":{"file_token":{"type":"string"},"folder_token":{"type":"string"},"name":{"type":"string"},"target_type":{"type":"string"}},"required":["file_token"]}}),
        json!({"name":"lark_update_title", "description":"重命名飞书文件/文件夹/在线文档/Wiki 节点（drive +update-title）", "inputSchema":{"type":"object","properties":{"token_or_url":{"type":"string"},"doc_type":{"type":"string"},"title":{"type":"string"},"on_extension_mismatch":{"type":"string"},"dry_run":{"type":"boolean"}},"required":["token_or_url","title"]}}),
        json!({"name":"lark_list_comments", "description":"查询飞书云文档独立评论列表（drive +list-comments）", "inputSchema":{"type":"object","properties":{"token_or_url":{"type":"string"},"doc_type":{"type":"string"},"comment_scope":{"type":"string"},"solved_status":{"type":"string"},"page_size":{"type":"integer"},"page_token":{"type":"string"},"need_reaction":{"type":"boolean"},"need_relation":{"type":"boolean"}},"required":["token_or_url"]}}),
        json!({"name":"lark_add_comment", "description":"向飞书云文档添加全文或块级评论（drive +add-comment）", "inputSchema":{"type":"object","properties":{"doc":{"type":"string"},"doc_type":{"type":"string"},"block_id":{"type":"string"},"full_comment":{"type":"boolean"},"elements":{"type":"array"},"dry_run":{"type":"boolean"}},"required":["doc","elements"]}}),
        json!({"name":"lark_add_reply", "description":"回复飞书云文档评论（drive +add-reply）", "inputSchema":{"type":"object","properties":{"token_or_url":{"type":"string"},"doc_type":{"type":"string"},"comment_id":{"type":"string"},"elements":{"type":"array"},"dry_run":{"type":"boolean"}},"required":["token_or_url","comment_id","elements"]}}),
        json!({"name":"lark_resolve_comment", "description":"将飞书云文档评论标记为已解决（drive +resolve-comment）", "inputSchema":{"type":"object","properties":{"target":{"type":"string"},"doc_type":{"type":"string"},"comment_id":{"type":"string"}},"required":["target","comment_id"]}}),
        json!({"name":"lark_restore_comment", "description":"重新打开已解决的飞书云文档评论（drive +restore-comment）", "inputSchema":{"type":"object","properties":{"target":{"type":"string"},"doc_type":{"type":"string"},"comment_id":{"type":"string"}},"required":["target","comment_id"]}}),
        json!({"name":"lark_update_reply", "description":"更新飞书云文档评论回复内容（drive +update-reply）", "inputSchema":{"type":"object","properties":{"token_or_url":{"type":"string"},"doc_type":{"type":"string"},"comment_id":{"type":"string"},"reply_id":{"type":"string"},"elements":{"type":"array"},"dry_run":{"type":"boolean"}},"required":["token_or_url","comment_id","reply_id","elements"]}}),
        json!({"name":"lark_react_reply", "description":"为飞书云文档评论回复添加/移除表情回应（drive +react-reply）", "inputSchema":{"type":"object","properties":{"token_or_url":{"type":"string"},"doc_type":{"type":"string"},"reply_id":{"type":"string"},"action":{"type":"string"},"emoji":{"type":"string"},"dry_run":{"type":"boolean"}},"required":["token_or_url","reply_id","action","emoji"]}}),
        json!({"name":"lark_get_permission_setting", "description":"获取飞书文档公开访问、分享、安全与评论权限设置", "inputSchema":{"type":"object","properties":{"target":{"type":"string"},"doc_type":{"type":"string"}},"required":["target"]}}),
        json!({"name":"lark_list_drive_files", "description":"列出飞书云盘根目录或指定文件夹下的文档链接与子文件夹（drive files list）", "inputSchema":{"type":"object","properties":{"folder_token":{"type":"string"},"page_size":{"type":"integer"},"page_token":{"type":"string"},"order_by":{"type":"string"},"direction":{"type":"string"}}}}),
        json!({"name":"lark_list_wiki_spaces", "description":"列出可访问的飞书知识空间（wiki +space-list）", "inputSchema":{"type":"object","properties":{"page_size":{"type":"integer"},"page_token":{"type":"string"},"page_all":{"type":"boolean"}}}}),
        json!({"name":"lark_list_wiki_nodes", "description":"列出飞书知识空间或父节点下的子节点（wiki +node-list）", "inputSchema":{"type":"object","properties":{"space_id":{"type":"string"},"parent_node_token":{"type":"string"},"page_size":{"type":"integer"},"page_token":{"type":"string"},"page_all":{"type":"boolean"}},"required":["space_id"]}}),
        json!({"name":"lark_get_wiki_node", "description":"获取飞书知识库节点详情（wiki +node-get）", "inputSchema":{"type":"object","properties":{"node_token":{"type":"string"},"space_id":{"type":"string"}},"required":["node_token"]}}),
    ]
}

fn execute_mcp_tool(state: &ApiAppState, name: &str, args: Value) -> Result<Value, DocError> {
    match name {
        "list_tabs" => {
            let windows: Vec<WorkspaceWindow> = state.store.workspace.read().map(|w| w.values().cloned().collect()).unwrap_or_default();
            Ok(serde_json::to_value(windows)?)
        }
        "select_tab" | "close_tab" => {
            let window = args.get("window").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 window".into()))?;
            let tab_id = args.get("tab_id").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 tab_id".into()))?;
            state.store.workspace_command(window, tab_id, name)
        }
        "new_document" => {
            let title = args.get("title").and_then(Value::as_str).unwrap_or("未命名文档");
            let doc = Document { schema_version: CURRENT_SCHEMA_VERSION.into(), doc_id: String::new(), rev: 1,
                meta: DocumentMeta { title: title.into(), ..Default::default() }, blocks: Vec::new(), annotations: Vec::new() };
            Ok(serde_json::to_value(state.store.open_from_agent(doc, String::new())?)?)
        }
        "open_document" => {
            let path = args.get("path").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 path".into()))?;
            let doc: Document = serde_json::from_slice(&fs::read(path)?)?;
            Ok(serde_json::to_value(state.store.open_from_agent(doc, path.into())?)?)
        }
        "save_document_as" => {
            let path = args.get("path").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 path".into()))?;
            let rev = args.get("base_rev").and_then(Value::as_u64).ok_or_else(|| DocError::Render("缺少 base_rev".into()))?;
            let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
            Ok(serde_json::to_value(state.store.save_as_from_agent(path.into(), overwrite, rev)?)?)
        }
        "list_templates" => Ok(serde_json::to_value(list_structural_templates())?),
        "get_document_schema" => Ok(generate_json_schema()),
        "create_from_template" => {
            let id = args.get("template_id").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 template_id".into()))?;
            let doc = build_structural_template(id).ok_or_else(|| DocError::NotFound(format!("未找到模板: {id}")))?;
            Ok(serde_json::to_value(state.store.open_from_agent(doc, String::new())?)?)
        }
        "list_history" => Ok(serde_json::to_value(state.store.list_history())?),
        "get_history_diff" => {
            let rev = args.get("rev").and_then(Value::as_u64).ok_or_else(|| DocError::Render("缺少 rev".into()))?;
            Ok(serde_json::to_value(state.store.get_snapshot_diff(rev)?)?)
        }
        "restore_history" => {
            let rev = args.get("rev").and_then(Value::as_u64).ok_or_else(|| DocError::Render("缺少 rev".into()))?;
            Ok(serde_json::to_value(state.store.restore_snapshot(rev)?)?)
        }
        "list_plugins" => Ok(serde_json::to_value(state.plugins.list_plugins())?),
        "list_recent_documents" => {
            let path = state.base_dir.join("target/recent-docs.json");
            match fs::read(path) {
                Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!([])),
                Err(e) => Err(e.into()),
            }
        }
        "remove_recent_document" => {
            let remove = args.get("path").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 path".into()))?;
            let path = state.base_dir.join("target/recent-docs.json");
            let mut entries: Vec<Value> = match fs::read(&path) {
                Ok(bytes) => serde_json::from_slice(&bytes)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => return Err(e.into()),
            };
            entries.retain(|entry| !entry.get("path").and_then(Value::as_str).map(|p| p.eq_ignore_ascii_case(remove)).unwrap_or(false));
            if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
            atomic_write(&path, &serde_json::to_vec_pretty(&entries)?)?;
            Ok(serde_json::to_value(entries)?)
        }
        "import_from_lark" => {
            let url = args.get("url").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 url".into()))?;
            let fetched = fetch_document_from_lark(url, &state.base_dir)?;
            let updated = state.store.open_from_agent(fetched.doc, String::new())?;
            Ok(json!({"document_id": fetched.document_id, "url": fetched.url, "warnings": fetched.warnings, "state": updated}))
        }
        "search_lark_documents" => {
            let query = args.get("query").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 query".into()))?;
            Ok(serde_json::to_value(search_lark_docs(query)?)?)
        }
        "list_lark_history" => {
            let url = args.get("url").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 url".into()))?;
            Ok(serde_json::to_value(list_lark_history(url)?)?)
        }
        "revert_lark_history" => {
            let url = args.get("url").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 url".into()))?;
            let version = args.get("history_version_id").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 history_version_id".into()))?;
            let result = revert_lark_history(url, version)?;
            match fetch_document_from_lark(url, &state.base_dir) {
                Ok(fetched) => {
                    let opened = state.store.open_from_agent(fetched.doc, String::new())?;
                    Ok(json!({"result": result, "state": opened, "warnings": fetched.warnings}))
                }
                Err(error) => Ok(json!({"result": result, "local_import_error": error.to_string()})),
            }
        }
        "lark_update_doc" => {
            let req: LarkUpdateRequest = serde_json::from_value(args)?;
            Ok(update_lark_doc(&req)?)
        }
        "lark_history_revert_status" => {
            let url = args.get("url").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 url".into()))?;
            let task_id = args.get("task_id").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 task_id".into()))?;
            Ok(serde_json::to_value(get_lark_history_revert_status(url, task_id)?)?)
        }
        "lark_insert_media" => {
            let req: LarkMediaInsertRequest = serde_json::from_value(args)?;
            Ok(insert_lark_media(&req)?)
        }
        "lark_upload_media" => {
            let req: LarkMediaUploadRequest = serde_json::from_value(args)?;
            Ok(upload_lark_media(&req)?)
        }
        "lark_preview_media" => {
            let token = args.get("token").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 token".into()))?;
            let output = args.get("output").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 output".into()))?;
            let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
            Ok(preview_lark_media(token, Path::new(output), overwrite)?)
        }
        "lark_download_media" => {
            let token = args.get("token").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 token".into()))?;
            let output = args.get("output").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 output".into()))?;
            let media_type = args.get("media_type").and_then(Value::as_str).unwrap_or("media");
            let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
            Ok(download_lark_media(token, Path::new(output), media_type, overwrite)?)
        }
        "lark_download_cover" => {
            let url = args.get("url").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 url".into()))?;
            let output = args.get("output").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 output".into()))?;
            let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
            Ok(download_lark_cover(url, Path::new(output), overwrite)?)
        }
        "lark_script" => {
            let req: LarkScriptRequest = serde_json::from_value(args)?;
            Ok(validate_lark_draft_script(&req)?)
        }
        "lark_update_whiteboard" => {
            let req: LarkWhiteboardUpdateRequest = serde_json::from_value(args)?;
            Ok(update_lark_whiteboard(&req)?)
        }
        "lark_copy_file" => {
            let req: LarkCopyRequest = serde_json::from_value(args)?;
            Ok(serde_json::to_value(copy_lark_file(&req)?)?)
        }
        "lark_copy_drive_file_raw" => {
            let file_token = args.get("file_token").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 file_token".into()))?;
            let folder_token = args.get("folder_token").and_then(Value::as_str);
            let name = args.get("name").and_then(Value::as_str);
            let target_type = args.get("target_type").and_then(Value::as_str);
            Ok(serde_json::to_value(copy_lark_drive_file_raw(file_token, folder_token, name, target_type)?)?)
        }
        "lark_update_title" => {
            let req: LarkUpdateTitleRequest = serde_json::from_value(args)?;
            Ok(update_lark_title(&req)?)
        }
        "lark_list_comments" => {
            let req: LarkListCommentsRequest = serde_json::from_value(args)?;
            Ok(serde_json::to_value(list_lark_comments(&req)?)?)
        }
        "lark_add_comment" => {
            let req: LarkAddCommentRequest = serde_json::from_value(args)?;
            Ok(add_lark_comment(&req)?)
        }
        "lark_add_reply" => {
            let req: LarkAddReplyRequest = serde_json::from_value(args)?;
            Ok(add_lark_reply(&req)?)
        }
        "lark_resolve_comment" => {
            let target = args.get("target").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 target".into()))?;
            let doc_type = args.get("doc_type").and_then(Value::as_str);
            let comment_id = args.get("comment_id").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 comment_id".into()))?;
            Ok(resolve_lark_comment(target, doc_type, comment_id)?)
        }
        "lark_restore_comment" => {
            let target = args.get("target").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 target".into()))?;
            let doc_type = args.get("doc_type").and_then(Value::as_str);
            let comment_id = args.get("comment_id").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 comment_id".into()))?;
            Ok(restore_lark_comment(target, doc_type, comment_id)?)
        }
        "lark_update_reply" => {
            let req: LarkUpdateReplyRequest = serde_json::from_value(args)?;
            Ok(update_lark_reply(&req)?)
        }
        "lark_react_reply" => {
            let req: LarkReactReplyRequest = serde_json::from_value(args)?;
            Ok(react_lark_reply(&req)?)
        }
        "lark_get_permission_setting" => {
            let target = args.get("target").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 target".into()))?;
            let doc_type = args.get("doc_type").and_then(Value::as_str);
            Ok(get_lark_permission_setting(target, doc_type)?)
        }
        "lark_list_drive_files" => {
            let folder_token = args.get("folder_token").and_then(Value::as_str);
            let page_size = args.get("page_size").and_then(Value::as_u64).unwrap_or(50) as u32;
            let page_token = args.get("page_token").and_then(Value::as_str);
            let order_by = args.get("order_by").and_then(Value::as_str);
            let direction = args.get("direction").and_then(Value::as_str);
            Ok(serde_json::to_value(list_lark_drive_files(folder_token, page_size, page_token, order_by, direction)?)?)
        }
        "lark_list_wiki_spaces" => {
            let page_size = args.get("page_size").and_then(Value::as_u64).unwrap_or(20) as u32;
            let page_token = args.get("page_token").and_then(Value::as_str);
            let page_all = args.get("page_all").and_then(Value::as_bool).unwrap_or(false);
            Ok(serde_json::to_value(list_lark_wiki_spaces(page_size, page_token, page_all)?)?)
        }
        "lark_list_wiki_nodes" => {
            let req: LarkWikiNodeListRequest = serde_json::from_value(args)?;
            Ok(serde_json::to_value(list_lark_wiki_nodes(&req)?)?)
        }
        "lark_get_wiki_node" => {
            let node_token = args.get("node_token").and_then(Value::as_str).ok_or_else(|| DocError::Render("缺少 node_token".into()))?;
            let space_id = args.get("space_id").and_then(Value::as_str);
            Ok(serde_json::to_value(get_lark_wiki_node(node_token, space_id)?)?)
        }
        "preview_document" => {
            let snap = state.store.snapshot();
            let html = render_html(&snap.doc, &HtmlRenderOptions { mode: HtmlMode::Standalone, embed_images: true,
                base_dir: Some(document_base_dir(&snap.path, &state.base_dir)), theme: ThemeTokens::default_cn(), ..Default::default() })?;
            Ok(json!({"html": html, "rev": snap.doc.rev}))
        }
        "get_document" => Ok(serde_json::to_value(state.store.snapshot())?),
        "list_annotations" => {
            let status = match args.get("status") {
                None => "all",
                Some(value) => value.as_str().ok_or_else(|| DocError::validation(vec![doc_core::ValidationIssue::new("status", "status 必须是字符串")]))?,
            };
            annotations_response(&state.store, &state.store.snapshot().doc, status)
        }
        "resolve_annotation" | "delete_annotation" => {
            let annotation_id = args.get("annotation_id").and_then(Value::as_str)
                .ok_or_else(|| DocError::validation(vec![doc_core::ValidationIssue::new("annotation_id", "缺少 annotation_id")]))?;
            let base_rev = match args.get("base_rev") {
                None => None,
                Some(value) => Some(value.as_u64().ok_or_else(|| DocError::validation(vec![doc_core::ValidationIssue::new("base_rev", "base_rev 必须是非负整数")]))?),
            };
            let op = if name == "resolve_annotation" {
                let resolution = match args.get("resolution") {
                    None => None,
                    Some(value) => Some(value.as_str().ok_or_else(|| DocError::validation(vec![doc_core::ValidationIssue::new("resolution", "resolution 必须是字符串")]))?.to_string()),
                };
                DocPatchOp::ResolveAnnotation { annotation_id: annotation_id.into(), resolution }
            } else {
                DocPatchOp::DeleteAnnotation { annotation_id: annotation_id.into() }
            };
            let updated = state.store.apply_agent_patch(base_rev, vec![op], "agent-mcp")?;
            Ok(json!({ "rev": updated.doc.rev, "path": updated.path }))
        }
        "get_outline" => {
            let snap = state.store.snapshot();
            let blocks: Vec<OutlineBlockItem> = snap.doc.blocks.iter().map(block_summary).collect();
            Ok(json!({
                "rev": snap.doc.rev,
                "title": snap.doc.meta.title,
                "path": snap.path,
                "blocks": blocks
            }))
        }
        "patch_document" => {
            let base_rev = args.get("base_rev").and_then(|v| v.as_u64());
            let ops_val = args.get("ops").cloned().unwrap_or_else(|| json!([]));
            let ops: Vec<DocPatchOp> = serde_json::from_value(ops_val)?;
            let updated = state.store.apply_agent_patch(base_rev, ops, "agent-mcp")?;
            Ok(json!({
                "rev": updated.doc.rev,
                "path": updated.path,
                "block_count": updated.doc.blocks.len()
            }))
        }
        "replace_document" => {
            let base_rev = args.get("base_rev").and_then(|v| v.as_u64());
            let doc_val = args.get("doc").cloned().unwrap_or(Value::Null);
            let doc: Document = serde_json::from_value(doc_val)?;
            let updated = state.store.replace_from_agent(doc, base_rev, "agent-mcp")?;
            Ok(json!({
                "rev": updated.doc.rev,
                "path": updated.path
            }))
        }
        "export_document" => {
            let format = args
                .get("format")
                .and_then(|v| v.as_str())
                .unwrap_or("docx");
            let output_path = args
                .get("output_path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| DocError::Render("缺少 output_path 参数".to_string()))?;
            let snap = state.store.snapshot();
            let mut doc = snap.doc.without_annotations();
            state.plugins.run_before_export(&mut doc, format)?;
            let base = document_base_dir(&snap.path, &state.base_dir);
            let bytes = export_document_to_path(&doc, format, Path::new(output_path), &base)?;
            Ok(json!({ "path": output_path, "bytes": bytes }))
        }
        "run_plugins_lint" => {
            let snap = state.store.snapshot();
            let diags = state.plugins.run_lint_all(&snap.doc);
            Ok(json!({ "count": diags.len(), "diagnostics": diags }))
        }
        "sync_to_lark" => {
            let force_create = args
                .get("force_create")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let snap = state.store.snapshot();
            let rev = snap.doc.rev;
            let mut doc = snap.doc;
            let res = sync_document_to_lark(&mut doc, &state.base_dir, force_create)?;
            let update = state.store.replace_from_agent(doc, Some(rev), "lark-sync");
            let mut value = serde_json::to_value(res)?;
            if let Err(error) = update { value["local_sync_error"] = json!(error.to_string()); }
            Ok(value)
        }
        unknown => Err(DocError::NotFound(format!("未知工具: {unknown}"))),
    }
}

async fn wait_for_annotation_updates(store: &DocumentStore, args: Value) -> Result<Value, DocError> {
    let status = match args.get("status") {
        None => "open",
        Some(value) => value.as_str().ok_or_else(|| DocError::validation(vec![
            doc_core::ValidationIssue::new("status", "status 必须是字符串"),
        ]))?,
    };
    // 提前校验 status，避免等到超时才报错。
    let _ = filter_annotations(&store.snapshot().doc, status)?;

    let since_seq = match args.get("since_seq") {
        None => store.current_event_seq(),
        Some(value) => value.as_u64().ok_or_else(|| DocError::validation(vec![
            doc_core::ValidationIssue::new("since_seq", "since_seq 必须是非负整数"),
        ]))?,
    };
    let timeout_sec = match args.get("timeout_sec") {
        None => 25u64,
        Some(value) => value.as_u64().ok_or_else(|| DocError::validation(vec![
            doc_core::ValidationIssue::new("timeout_sec", "timeout_sec 必须是非负整数"),
        ]))?,
    }
    .clamp(1, 55);

    let build_reply = |changed: bool| -> Result<Value, DocError> {
        let doc = store.snapshot().doc;
        let annotations = filter_annotations(&doc, status)?;
        Ok(json!({
            "changed": changed,
            "event_seq": store.current_event_seq(),
            "rev": doc.rev,
            "count": annotations.len(),
            "open_count": count_open_annotations(&doc),
            "annotations": annotations
        }))
    };

    // 先订阅再检查状态，彻底避免丢失唤醒。
    let mut rx = store.subscribe_events();
    if store.last_annotation_seq() > since_seq {
        return build_reply(true);
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_sec);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(event)) => {
                if event.kind == StoreEventKind::AnnotationChanged && event.seq > since_seq {
                    return build_reply(true);
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                if store.last_annotation_seq() > since_seq {
                    return build_reply(true);
                }
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                return build_reply(store.last_annotation_seq() > since_seq);
            }
            Err(_) => {
                return build_reply(store.last_annotation_seq() > since_seq);
            }
        }
    }
}

async fn execute_mcp_tool_async(state: &ApiAppState, name: &str, args: Value) -> Result<Value, DocError> {
    if name == "wait_for_annotation_updates" {
        return wait_for_annotation_updates(&state.store, args).await;
    }
    execute_mcp_tool(state, name, args)
}

async fn mcp_handler(State(state): State<ApiAppState>, Json(req): Json<McpRequest>) -> Response {
    let Some(id) = req.id else {
        // Notification（如 notifications/initialized）无 id
        return StatusCode::ACCEPTED.into_response();
    };

    match req.method.as_str() {
        "initialize" => mcp_ok(
            id,
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "json2docx-desktop",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "tools/list" => mcp_ok(id, mcp_tools_list()),
        "tools/call" => {
            let name = req.params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match execute_mcp_tool_async(&state, name, args).await {
                Ok(val) => {
                    let text = serde_json::to_string_pretty(&val).unwrap_or_default();
                    mcp_ok(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "isError": false
                        }),
                    )
                }
                Err(DocError::NotFound(msg)) => mcp_err(id, -32601, msg),
                Err(e) => mcp_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": e.to_string() }],
                        "isError": true
                    }),
                ),
            }
        }
        other => mcp_err(id, -32601, format!("不支持的 MCP 方法: {other}")),
    }
}

async fn agent_tool_handler(State(state): State<ApiAppState>, AxumPath(name): AxumPath<String>, Json(args): Json<Value>) -> Response {
    match execute_mcp_tool_async(&state, &name, args).await {
        Ok(value) => Json(value).into_response(),
        Err(error) => error_response(error),
    }
}

async fn agent_tools_handler() -> impl IntoResponse { Json(mcp_tools_list()) }

pub fn default_plugin_host(base_dir: &Path) -> Arc<PluginHost> {
    let mut host = PluginHost::with_builtins();
    host.load_external_dir(&base_dir.join("plugins"));
    Arc::new(host)
}

pub fn build_router(store: DocumentStore, base_dir: PathBuf) -> Router {
    let plugins = default_plugin_host(&base_dir);
    build_router_with_plugins(store, base_dir, plugins)
}

pub fn build_router_with_plugins(
    store: DocumentStore,
    base_dir: PathBuf,
    plugins: Arc<PluginHost>,
) -> Router {
    let state = ApiAppState {
        store: store.clone(),
        base_dir,
        plugins,
    };
    Router::new()
        .route("/health", get(health_handler))
        .route("/api/doc", get(get_doc_handler).put(replace_doc_handler))
        .route("/api/doc/outline", get(get_outline_handler))
        .route("/api/doc/annotations", get(get_annotations_handler))
        .route("/api/events", get(sse_events_handler))
        .route("/api/doc/history", get(history_handler))
        .route("/api/doc/history/{rev}/diff", get(history_diff_handler))
        .route("/api/doc/patch", post(patch_doc_handler))
        .route("/api/doc/export", post(export_doc_handler))
        .route("/api/plugins", get(list_plugins_handler))
        .route("/api/plugins/lint", post(lint_plugins_handler))
        .route("/api/plugins/lark/sync", post(lark_sync_handler))
        .route("/api/plugins/lark/import", post(lark_import_handler))
        .route("/api/tools", get(agent_tools_handler))
        .route("/api/tools/{name}", post(agent_tool_handler))
        .route("/mcp", post(mcp_handler))
        .layer(middleware::from_fn_with_state(store, require_api_token))
        .route("/api/pair", post(auth::pair_handler))
        .route("/api/pair/{pair_id}/poll", post(auth::poll_handler))
        .layer(middleware::from_fn(reject_browser_origins))
        .with_state(state)
}

async fn require_api_token(State(store): State<DocumentStore>, request: Request, next: Next) -> Response {
    let supplied = request.headers().get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !store.authenticate_agent(supplied) { return (StatusCode::UNAUTHORIZED, "Bearer token required").into_response(); }
    next.run(request).await
}

// The API is consumed by native clients. Reject browser-origin requests, including
// simple GET/form requests that do not require a CORS preflight.
async fn reject_browser_origins(request: Request, next: Next) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "Browser origins are not permitted").into_response();
    }
    next.run(request).await
}

/// 在 `127.0.0.1` 绑定首选端口（若被占用则顺延最多 20 个端口）并启动本地 HTTP + MCP 服务。
pub async fn bind_local_listener(preferred_port: u16) -> Result<(TcpListener, u16), std::io::Error> {
    for offset in 0..20u16 {
        let port = preferred_port.saturating_add(offset);
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        if let Ok(listener) = TcpListener::bind(addr).await {
            return Ok((listener, port));
        }
    }
    let fallback = SocketAddr::from(([127, 0, 0, 1], 0));
    let listener = TcpListener::bind(fallback).await?;
    let port = listener.local_addr()?.port();
    Ok((listener, port))
}

pub fn spawn_with_listener(
    listener: TcpListener,
    store: DocumentStore,
    base_dir: PathBuf,
) -> JoinHandle<()> {
    let app = build_router(store, base_dir);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use doc_core::{DocumentMeta, CURRENT_SCHEMA_VERSION};
    use std::io::{Cursor, Read};
    use tower::ServiceExt;

    const NOTE_SENTINEL: &str = "AGENT_SECRET_NOTE_42";

    fn test_annotation(id: &str, block_id: &str) -> DocAnnotation {
        DocAnnotation {
            id: id.into(), block_id: block_id.into(), quote: "selection".into(),
            prefix: Some("prefix".into()), suffix: Some("suffix".into()),
            comment: NOTE_SENTINEL.into(), status: AnnotationStatus::Open,
            resolution: None, created_at_ms: 10, updated_at_ms: 10,
        }
    }

    fn annotation_test_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
            .join(format!("annotation-test-{}", uuid::Uuid::new_v4().simple()))
    }

    fn assert_docx_has_no_note(bytes: &[u8]) {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut xml_count = 0;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            let name = entry.name().to_owned();
            let mut contents = Vec::new();
            entry.read_to_end(&mut contents).unwrap();
            assert!(!contents.windows(NOTE_SENTINEL.len()).any(|part| part == NOTE_SENTINEL.as_bytes()), "leaked in {name}");
            if name.ends_with(".xml") { xml_count += 1; }
        }
        assert!(xml_count > 0, "DOCX must contain XML entries");
    }

    async fn response_json(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    pub(super) fn make_store() -> DocumentStore {
        let doc = Document {
            schema_version: CURRENT_SCHEMA_VERSION.to_string(),
            doc_id: "api-test-doc".to_string(),
            rev: 1,
            annotations: Vec::new(),
            meta: DocumentMeta {
                title: "API 协同测试".to_string(),
                ..Default::default()
            },
            blocks: vec![Block::new(
                "b1",
                BlockKind::Heading {
                    level: 1,
                    inlines: vec![Inline::plain("第一章")],
                },
            )],
        };
        DocumentStore::new(doc, "")
    }

    #[test]
    fn annotations_survive_save_but_are_absent_from_all_exports_and_renderers() {
        let dir = annotation_test_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("saved.json");
        let mut doc = make_store().snapshot().doc;
        let mut ann = test_annotation(NOTE_SENTINEL, NOTE_SENTINEL);
        ann.quote = NOTE_SENTINEL.into();
        ann.prefix = Some(NOTE_SENTINEL.into());
        ann.suffix = Some(NOTE_SENTINEL.into());
        ann.resolution = Some(NOTE_SENTINEL.into());
        doc.annotations.push(ann);
        let store = DocumentStore::new(doc.clone(), path.to_string_lossy().to_string());
        store.save_ui_document(doc.clone(), path.to_string_lossy().to_string(), None).unwrap();
        let disk: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk.annotations, doc.annotations);
        assert!(fs::read_to_string(&path).unwrap().contains(NOTE_SENTINEL));

        for format in ["json", "html", "docx"] {
            let export = dir.join(format!("export.{format}"));
            export_document_to_path(&doc, format, &export, &dir).unwrap();
            let bytes = fs::read(export).unwrap();
            if format == "docx" { assert_docx_has_no_note(&bytes); }
            else {
                let text = String::from_utf8(bytes).unwrap();
                assert!(!text.contains(NOTE_SENTINEL), "leaked in {format}");
                if format == "json" { assert!(serde_json::from_str::<Value>(&text).unwrap().get("annotations").is_none()); }
            }
        }

        // Exercise the renderers directly as well as the stripping export wrapper.
        let html = render_html(&doc, &HtmlRenderOptions::default()).unwrap();
        assert_eq!(html, render_html(&doc.without_annotations(), &HtmlRenderOptions::default()).unwrap());
        assert!(!html.contains(NOTE_SENTINEL));
        assert_docx_has_no_note(&render_docx(&doc, &DocxRenderOptions::default()).unwrap());
        let lark = doc_plugin::document_to_lark_xml(&doc, &dir, &dir).unwrap();
        let clean_lark = doc_plugin::document_to_lark_xml(&doc.without_annotations(), &dir, &dir).unwrap();
        assert_eq!(lark, clean_lark);
        assert!(!lark.contains(NOTE_SENTINEL));
        assert_eq!(store.snapshot().doc.annotations, doc.annotations);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn annotation_diffs_include_added_modified_removed_and_readable_fields() {
        let mut old = make_store().snapshot().doc;
        old.annotations = vec![test_annotation("removed", "b1"), test_annotation("changed", "b1")];
        let mut current = old.clone();
        current.rev += 1;
        current.annotations.remove(0);
        current.annotations[0].status = AnnotationStatus::Resolved;
        current.annotations[0].resolution = Some("Corrected".into());
        current.annotations.push(test_annotation("added", "deleted-block"));
        let diff = compute_doc_diff(Some(&old), &current);
        assert_eq!((diff.added_count, diff.modified_count, diff.removed_count), (1, 1, 1));
        assert_eq!(diff.items.len(), 3);
        assert!(diff.items.iter().all(|i| i.kind == DiffKind::AnnotationChanged && i.block_type == "annotation" && i.label == "批注"));
        assert!(diff.items.iter().any(|i| i.before.is_some() && i.after.is_none()));
        assert!(diff.items.iter().any(|i| i.before.as_deref().unwrap_or("").contains("待处理") && i.after.as_deref().unwrap_or("").contains("Corrected")));
        assert!(diff.items.iter().any(|i| i.block_id == "deleted-block" && i.before.is_none() && i.after.is_some()));
        let summary = format_diff_summary(&diff);
        assert!(summary.contains(" / "));
        assert!(!summary.contains('·'));
        let store = DocumentStore::new(old, "");
        store.replace_from_agent(current, Some(1), "test").unwrap();
        assert_eq!(store.list_history()[0].modified_count, 1);
    }

    #[test]
    fn all_store_save_paths_preserve_annotations_and_legacy_baselines() {
        let dir = annotation_test_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let saved_as = dir.join("copy.json");
        let mut legacy = make_store().snapshot().doc;
        legacy.annotations = vec![test_annotation("", "b1"), test_annotation("same", "b1"), test_annotation("same", "deleted")];
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let store = DocumentStore::new(legacy, path.to_string_lossy().to_string());
        let baseline = store.snapshot().doc;
        store.save_ui_document(baseline.clone(), path.to_string_lossy().to_string(), Some(baseline.clone())).unwrap();
        let disk: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk.annotations, baseline.annotations);
        store.set_from_ui(baseline.clone(), path.to_string_lossy().to_string(), true).unwrap();
        let replacement = store.replace_from_agent(baseline, Some(1), "test").unwrap();
        let disk: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk.annotations, replacement.doc.annotations);
        store.save_as_from_agent(saved_as.to_string_lossy().to_string(), false, replacement.doc.rev).unwrap();
        let copy: Document = serde_json::from_slice(&fs::read(saved_as).unwrap()).unwrap();
        assert_eq!(copy.annotations, replacement.doc.annotations);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ui_cloud_sync_saves_annotations_and_rejects_concurrent_edits() {
        let dir = annotation_test_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sync.json");
        let mut doc = make_store().snapshot().doc;
        doc.annotations.push(test_annotation("a1", "b1"));
        let store = DocumentStore::new(doc.clone(), path.to_string_lossy().to_string());
        store.save_ui_document(doc.clone(), path.to_string_lossy().to_string(), None).unwrap();
        let (baseline, disk_baseline) = store.prepare_ui_sync(&doc).unwrap();
        let mut synced = doc.clone();
        synced.meta.custom.insert("lark_doc_token".into(), json!("cloud-token"));
        let saved = store.save_synced_from_ui(&baseline, &doc, disk_baseline.as_deref(), synced.clone()).unwrap();
        assert_eq!(saved.doc.rev, 2);
        assert_eq!(saved.doc.annotations, doc.annotations);
        let disk: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk, saved.doc);
        assert_eq!(disk.meta.custom["lark_doc_token"], "cloud-token");

        let failed = store.save_synced_from_ui(&baseline, &doc, disk_baseline.as_deref(), synced);
        assert!(failed.is_err());
        let disk_after: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk_after, disk);

        let current = store.snapshot();
        let before_concurrent = fs::read(&path).unwrap();
        let mut external = current.doc.clone();
        external.annotations[0].comment = "external change".into();
        fs::write(&path, serde_json::to_vec(&external).unwrap()).unwrap();
        assert!(store.prepare_ui_sync(&current.doc).is_err());
        assert!(store.save_synced_from_ui(&current, &current.doc, Some(&before_concurrent), current.doc.clone()).is_err());
        let external_after: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(external_after, external);

        fs::write(&path, &before_concurrent).unwrap();
        store.apply_agent_patch(Some(2), vec![DocPatchOp::ResolveAnnotation {
            annotation_id: "a1".into(), resolution: Some("new agent result".into()),
        }], "test").unwrap();
        assert!(store.save_synced_from_ui(&current, &current.doc, Some(&before_concurrent), current.doc.clone()).is_err());
        let after_agent: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(after_agent.annotations[0].resolution.as_deref(), Some("new agent result"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn annotation_tools_and_rest_endpoint_work_end_to_end() {
        let dir = annotation_test_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("active.json");
        let mut doc = make_store().snapshot().doc;
        doc.annotations = vec![test_annotation("a1", "b1"), test_annotation("a2", "b1")];
        let store = DocumentStore::new(doc.clone(), path.to_string_lossy().to_string());
        store.save_ui_document(doc, path.to_string_lossy().to_string(), None).unwrap();
        let auth = format!("Bearer {}", store.api_token());
        let app = build_router(store.clone(), dir.clone());
        let get = app.clone().oneshot(Request::get("/api/doc/annotations").header("authorization", &auth).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(get.status(), StatusCode::OK);
        let listed = response_json(get).await;
        assert_eq!(listed["count"], 2);
        assert_eq!(listed["rev"], 1);
        let tools = mcp_tools_list();
        for name in ["list_annotations", "resolve_annotation", "delete_annotation"] {
            assert!(tools["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == name));
        }
        let mcp = app.clone().oneshot(Request::post("/mcp").header("authorization", &auth)
            .header("content-type", "application/json").body(Body::from(json!({
                "jsonrpc":"2.0", "id":1, "method":"tools/call",
                "params":{"name":"list_annotations", "arguments":{"status":"open"}}
            }).to_string())).unwrap()).await.unwrap();
        let mcp = response_json(mcp).await;
        let mcp_result: Value = serde_json::from_str(mcp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(mcp_result["count"], 2);
        let updated_block = Block::new("b1", BlockKind::Heading { level: 1, inlines: vec![Inline::plain("Edited by agent")] });
        let patch = app.clone().oneshot(Request::post("/api/tools/patch_document").header("authorization", &auth)
            .header("content-type", "application/json").body(Body::from(json!({"base_rev":1, "ops":[
                {"op":"update_block", "block_id":"b1", "block":updated_block},
                {"op":"resolve_annotation", "annotation_id":"a1", "resolution":"Fixed with edit"}
            ]}).to_string())).unwrap()).await.unwrap();
        assert_eq!(patch.status(), StatusCode::OK);
        assert_eq!(response_json(patch).await["rev"], 2);
        let disk: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk.annotations[0].status, AnnotationStatus::Resolved);
        assert_eq!(disk.annotations[0].resolution.as_deref(), Some("Fixed with edit"));
        assert_eq!(block_readable_text(&disk.blocks[0]), "[H1] Edited by agent");
        let stale = app.clone().oneshot(Request::post("/api/tools/resolve_annotation").header("authorization", &auth)
            .header("content-type", "application/json").body(Body::from(json!({"annotation_id":"a2", "base_rev":1}).to_string())).unwrap()).await.unwrap();
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        assert_eq!(store.snapshot().doc.rev, 2);
        let resolve = app.clone().oneshot(Request::post("/api/tools/resolve_annotation").header("authorization", &auth)
            .header("content-type", "application/json").body(Body::from(json!({"annotation_id":"a2", "resolution":"Done", "base_rev":2}).to_string())).unwrap()).await.unwrap();
        assert_eq!(resolve.status(), StatusCode::OK);
        assert_eq!(response_json(resolve).await["rev"], 3);
        let filtered = app.clone().oneshot(Request::post("/api/tools/list_annotations").header("authorization", &auth)
            .header("content-type", "application/json").body(Body::from(json!({"status":"resolved"}).to_string())).unwrap()).await.unwrap();
        assert_eq!(response_json(filtered).await["count"], 2);
        let invalid = app.clone().oneshot(Request::post("/api/tools/list_annotations").header("authorization", &auth)
            .header("content-type", "application/json").body(Body::from(json!({"status":"invalid"}).to_string())).unwrap()).await.unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        let delete = app.oneshot(Request::post("/api/tools/delete_annotation").header("authorization", &auth)
            .header("content-type", "application/json").body(Body::from(json!({"annotation_id":"a1", "base_rev":3}).to_string())).unwrap()).await.unwrap();
        assert_eq!(delete.status(), StatusCode::OK);
        assert_eq!(response_json(delete).await["rev"], 4);
        let disk: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk.annotations.len(), 1);
        assert_eq!(disk.annotations[0].id, "a2");
        assert_eq!(disk.annotations[0].resolution.as_deref(), Some("Done"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn export_hooks_cannot_receive_or_export_annotations() {
        use doc_plugin::{DocPlugin, PluginCapability, PluginMeta};
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Hook(Arc<AtomicUsize>);
        impl DocPlugin for Hook {
            fn meta(&self) -> PluginMeta {
                PluginMeta { id: "check-clean-export".into(), name: "test".into(), version: "1".into(),
                    description: String::new(), capabilities: vec![PluginCapability::Transform], is_external: false }
            }
            fn before_export(&self, doc: &mut Document, _format: &str) -> Result<(), DocError> {
                assert!(doc.annotations.is_empty(), "export hook received private annotations");
                self.0.fetch_add(1, Ordering::SeqCst);
                // An annotation introduced by a hook must also stay out of JSON exports.
                doc.annotations.push(test_annotation("hook", "b1"));
                Ok(())
            }
        }
        let dir = annotation_test_dir();
        fs::create_dir_all(&dir).unwrap();
        let mut doc = make_store().snapshot().doc;
        doc.annotations.push(test_annotation("private", "b1"));
        let store = DocumentStore::new(doc, "");
        let auth = format!("Bearer {}", store.api_token());
        let calls = Arc::new(AtomicUsize::new(0));
        let mut host = PluginHost::default();
        host.register(Box::new(Hook(calls.clone())));
        let app = build_router_with_plugins(store.clone(), dir.clone(), Arc::new(host));
        for (route, name) in [("/api/doc/export", "rest.json"), ("/api/tools/export_document", "tool.json")] {
            let path = dir.join(name);
            let response = app.clone().oneshot(Request::post(route).header("authorization", &auth)
                .header("content-type", "application/json").body(Body::from(json!({"format":"json", "output_path":path}).to_string())).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let output = fs::read_to_string(path).unwrap();
            assert!(!output.contains(NOTE_SENTINEL));
            assert!(serde_json::from_str::<Value>(&output).unwrap().get("annotations").is_none());
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(store.snapshot().doc.annotations[0].comment, NOTE_SENTINEL);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn browser_origins_are_rejected_but_native_clients_work() {
        let store = make_store();
        let auth = format!("Bearer {}", store.api_token());
        let app = build_router(store, PathBuf::from("."));
        let browser = app.clone().oneshot(Request::get("/api/doc")
            .header("origin", "https://example.com").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(browser.status(), StatusCode::FORBIDDEN);
        let denied = app.clone().oneshot(Request::get("/api/doc").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        let wrong = app.clone().oneshot(Request::post("/api/doc/patch").header("authorization", "Bearer wrong").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        let native = app.oneshot(Request::get("/api/doc").header("authorization", auth).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(native.status(), StatusCode::OK);
    }

    #[test]
    fn background_save_does_not_replace_active_document_and_conflicts_are_rejected() {
        let store = make_store();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("save-test-{}-{}.json", std::process::id(), now_ms()));
        let path_str = path.to_string_lossy().to_string();
        let mut other = store.snapshot().doc;
        other.doc_id = "other-doc".into();
        other.meta.title = "Background".into();
        store.save_ui_document(other.clone(), path_str.clone(), None).unwrap();
        assert_eq!(store.snapshot().doc.doc_id, "api-test-doc");
        let active = store.snapshot().doc;
        store.set_from_ui(active.clone(), path_str.clone(), false).unwrap();
        let mut conflicting = active.clone();
        conflicting.meta.title = "Conflicting edit".into();
        assert!(matches!(store.save_ui_document(conflicting, path_str.clone(), Some(other)), Err(DocError::Conflict { .. })));
        assert_eq!(store.snapshot().doc, active);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn stale_background_tab_cannot_overwrite_newer_disk_document() {
        let store = make_store();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("cas-test-{}-{}.json", std::process::id(), now_ms()));
        let path_str = path.to_string_lossy().to_string();
        let base = store.snapshot().doc;
        atomic_write(&path, export_json(&base, true).unwrap().as_bytes()).unwrap();
        let mut newer = base.clone();
        newer.rev = 2;
        newer.meta.title = "Agent".into();
        store.save_ui_document(newer.clone(), path_str.clone(), Some(base.clone())).unwrap();
        let mut stale = base.clone();
        stale.rev = 50;
        stale.meta.title = "Old tab".into();
        assert!(matches!(store.activate_ui_document(stale.clone(), path_str.clone(), Some(base.clone())), Err(DocError::Conflict { .. })));
        assert!(matches!(store.save_ui_document(stale, path_str, Some(base)), Err(DocError::Conflict { .. })));
        let disk: Document = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk, newer);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn failed_atomic_replace_preserves_destination_and_removes_temporary_file() {
        let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("atomic-test-{}-{}", std::process::id(), now_ms()));
        fs::create_dir(&parent).unwrap();
        let destination = parent.join("existing-directory");
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("keep"), b"original").unwrap();
        assert!(atomic_write(&destination, b"new").is_err());
        assert_eq!(fs::read(destination.join("keep")).unwrap(), b"original");
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn simultaneous_tabs_with_same_baseline_cannot_both_commit() {
        let store = make_store();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("race-test-{}-{}.json", std::process::id(), now_ms()));
        let base = store.snapshot().doc;
        atomic_write(&path, export_json(&base, true).unwrap().as_bytes()).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut threads = Vec::new();
        for title in ["tab A", "tab B"] {
            let (store, base, path, barrier) = (store.clone(), base.clone(), path.clone(), barrier.clone());
            threads.push(std::thread::spawn(move || {
                let mut edited = base.clone();
                edited.rev += 1;
                edited.meta.title = title.into();
                barrier.wait();
                store.save_ui_document(edited, path.to_string_lossy().into_owned(), Some(base))
            }));
        }
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(results.iter().filter(|r| matches!(r, Err(DocError::Conflict { .. }))).count(), 1);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn legacy_missing_ids_match_the_canonicalized_baseline() {
        let mut disk = make_store().snapshot().doc;
        disk.doc_id.clear();
        disk.blocks[0].id.clear();
        let mut base = disk.clone();
        canonicalize_document(&mut base);
        assert!(disk_matches_baseline(&disk, &base));
        disk.meta.title = "changed externally".into();
        assert!(!disk_matches_baseline(&disk, &base));
    }

    #[test]
    fn workspace_commands_are_acknowledged_and_stale_registration_is_ignored() {
        let store = make_store();
        let tab = WorkspaceTab { id: "t1".into(), doc_id: "doc".into(), title: "Test".into(), path: String::new() };
        store.register_workspace("main".into(), 2, "t1".into(), vec![tab]);
        store.register_workspace("main".into(), 1, String::new(), vec![]);
        assert_eq!(store.workspace.read().unwrap()["main"].tabs.len(), 1);
        let responder = store.clone();
        store.set_workspace_callback(Arc::new(move |window, command| {
            assert_eq!(window, "main");
            responder.acknowledge_workspace_command(command["request_id"].as_str().unwrap(), Ok(json!({"ok": true})));
        }));
        assert_eq!(store.workspace_command("main", "t1", "select_tab").unwrap()["ok"], true);
        assert!(matches!(store.workspace_command("main", "missing", "select_tab"), Err(DocError::NotFound(_))));
    }

    #[tokio::test]
    async fn rest_and_mcp_share_document_management_tools() {
        let store = make_store();
        let auth = format!("Bearer {}", store.api_token());
        let app = build_router(store.clone(), PathBuf::from("."));
        let body = json!({"title": "Agent document"});
        let res = app.clone().oneshot(Request::post("/api/tools/new_document")
            .header("authorization", &auth).header("content-type", "application/json")
            .body(Body::from(body.to_string())).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(store.snapshot().doc.meta.title, "Agent document");
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("agent-test-{}-{}.json", std::process::id(), now_ms()));
        let args = json!({"path": path.to_string_lossy(), "base_rev": store.snapshot().doc.rev});
        let request = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":{"name":"save_document_as", "arguments":args}});
        let res = app.clone().oneshot(Request::post("/mcp").header("authorization", &auth)
            .header("content-type", "application/json").body(Body::from(request.to_string())).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(path.exists());
        assert_eq!(store.snapshot().path, path.to_string_lossy());
        let reject = execute_mcp_tool(&ApiAppState { store: store.clone(), base_dir: PathBuf::from("."), plugins: default_plugin_host(Path::new(".")) },
            "save_document_as", json!({"path":path.to_string_lossy(), "base_rev":store.snapshot().doc.rev}));
        assert!(reject.is_err());
        fs::remove_file(path).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn actual_loopback_http_serves_authenticated_rest_and_mcp() {
        use std::io::{Read, Write};
        let store = make_store();
        let token = store.api_token().to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = spawn_with_listener(listener, store, PathBuf::from("."));
        let results = tokio::task::spawn_blocking(move || {
            let send = |method: &str, path: &str, body: &str| {
                let mut stream = std::net::TcpStream::connect(address).unwrap();
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                let mut response = String::new();
                stream.read_to_string(&mut response).unwrap();
                response
            };
            let rest = send("GET", "/api/tools", "");
            let mcp = send("POST", "/mcp", r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#);
            (rest, mcp)
        }).await.unwrap();
        server.abort();
        assert!(results.0.starts_with("HTTP/1.1 200"));
        assert!(results.1.starts_with("HTTP/1.1 200"));
        for response in [&results.0, &results.1] {
            assert!(response.contains("new_document"));
            assert!(response.contains("select_tab"));
        }
    }

    #[tokio::test]
    async fn rest_patch_and_conflict_work() {
        let store = make_store();
        let app = build_router(store.clone(), PathBuf::from("."));

        // 1. GET /api/doc
        let res = app
            .clone()
            .oneshot(Request::get("/api/doc").header("authorization", format!("Bearer {}", store.api_token())).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // 2. POST /api/doc/patch
        let patch_body = json!({
            "base_rev": 1,
            "ops": [{
                "op": "append_block",
                "block": { "id": "b2", "type": "divider" }
            }]
        });
        let res = app
            .clone()
            .oneshot(
                Request::post("/api/doc/patch")
                    .header("authorization", format!("Bearer {}", store.api_token()))
                    .header("content-type", "application/json")
                    .body(Body::from(patch_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(store.snapshot().doc.rev, 2);

        // 3. 过期 base_rev 返回 409 Conflict
        let conflict_body = json!({
            "base_rev": 1,
            "ops": [{ "op": "delete_block", "block_id": "b2" }]
        });
        let res = app
            .oneshot(
                Request::post("/api/doc/patch")
                    .header("authorization", format!("Bearer {}", store.api_token()))
                    .header("content-type", "application/json")
                    .body(Body::from(conflict_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn mcp_initialize_list_and_call_work() {
        let store = make_store();
        let app = build_router(store.clone(), PathBuf::from("."));

        let list_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        });
        let res = app
            .clone()
            .oneshot(
                Request::post("/mcp")
                    .header("authorization", format!("Bearer {}", store.api_token()))
                    .header("content-type", "application/json")
                    .body(Body::from(list_req.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let call_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "patch_document",
                "arguments": {
                    "base_rev": 1,
                    "ops": [{
                        "op": "append_block",
                        "block": {
                            "id": "b_mcp",
                            "type": "paragraph",
                            "inlines": [{ "type": "text", "text": "MCP 写入" }]
                        }
                    }]
                }
            }
        });
        let res = app
            .oneshot(
                Request::post("/mcp")
                    .header("authorization", format!("Bearer {}", store.api_token()))
                    .header("content-type", "application/json")
                    .body(Body::from(call_req.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(store.snapshot().doc.rev, 2);
        assert_eq!(store.snapshot().doc.blocks.len(), 2);
    }

    #[test]
    fn history_snapshots_and_restore_work() {
        let store = make_store();
        assert_eq!(store.list_history().len(), 1);
        store
            .apply_agent_patch(
                Some(1),
                vec![DocPatchOp::AppendBlock {
                    block: Block::new("b2", BlockKind::Divider),
                }],
                "test-patch",
            )
            .unwrap();
        assert_eq!(store.list_history().len(), 2);
        assert_eq!(store.snapshot().doc.blocks.len(), 2);

        let restored = store.restore_snapshot(1).unwrap();
        assert_eq!(restored.doc.rev, 3);
        assert_eq!(restored.doc.blocks.len(), 1);
    }

    #[test]
    fn history_diff_tracks_changes_and_caps_at_30() {
        let store = make_store();
        for i in 1..=35u64 {
            let block = Block::new(
                format!("blk_{i}"),
                BlockKind::Paragraph {
                    align: doc_core::TextAlign::Left,
                    role: doc_core::ParagraphRole::Normal,
                    inlines: vec![Inline::plain(format!("第 {i} 段"))],
                },
            );
            store
                .apply_agent_patch(None, vec![DocPatchOp::AppendBlock { block }], "ui")
                .unwrap();
        }
        let list = store.list_history();
        assert_eq!(list.len(), 30);
        assert_eq!(list[0].added_count, 1);

        let latest_diff = store.get_snapshot_diff(list[0].rev).unwrap();
        assert_eq!(latest_diff.added_count, 1);
        assert_eq!(latest_diff.items.len(), 1);
        assert_eq!(latest_diff.items[0].kind, DiffKind::Added);
    }

    #[test]
    fn locked_block_rejects_agent_patch() {
        let store = make_store();
        let mut doc = store.snapshot().doc;
        doc.rev += 1;
        doc.annotations.push(test_annotation("locked-ann", "b1"));
        doc.meta
            .custom
            .insert("locked_blocks".to_string(), json!(["b1"]));
        store.set_from_ui(doc, String::new(), false).unwrap();

        let err = store
            .apply_agent_patch(
                None,
                vec![DocPatchOp::DeleteBlock {
                    block_id: "b1".to_string(),
                }],
                "agent-rest",
            )
            .unwrap_err();
        assert!(err.to_string().contains("已被人类锁定"));
        let resolved = store.apply_agent_patch(Some(2), vec![DocPatchOp::ResolveAnnotation {
            annotation_id: "locked-ann".into(), resolution: Some("reviewed".into()),
        }], "test").unwrap();
        assert_eq!(resolved.doc.annotations[0].status, AnnotationStatus::Resolved);
        let deleted = store.apply_agent_patch(Some(3), vec![DocPatchOp::DeleteAnnotation {
            annotation_id: "locked-ann".into(),
        }], "test").unwrap();
        assert!(deleted.doc.annotations.is_empty());
    }

    async fn read_next_sse_event(
        reader: &mut tokio::io::BufReader<tokio::io::ReadHalf<tokio::net::TcpStream>>,
    ) -> (String, String, Value) {
        use tokio::io::AsyncBufReadExt;
        let mut event_name = String::new();
        let mut event_id = String::new();
        let mut data = String::new();
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
                .await
                .expect("timed out waiting for SSE line")
                .expect("failed reading SSE line");
            assert!(n > 0, "SSE stream closed unexpectedly");
            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
            if trimmed.is_empty() {
                if !data.is_empty() {
                    let parsed: Value = serde_json::from_str(&data).expect("SSE data must be valid JSON");
                    return (event_name, event_id, parsed);
                }
                continue;
            }
            if trimmed.starts_with(':') {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("event:") {
                event_name = rest.trim().to_string();
            } else if let Some(rest) = trimmed.strip_prefix("id:") {
                event_id = rest.trim().to_string();
            } else if let Some(rest) = trimmed.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(rest.trim());
            }
        }
    }

    #[tokio::test]
    async fn sse_requires_auth_and_rejects_browser_origin() {
        let store = make_store();
        let app = build_router(store.clone(), PathBuf::from("."));

        let no_auth = app
            .clone()
            .oneshot(Request::get("/api/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

        let bad_auth = app
            .clone()
            .oneshot(
                Request::get("/api/events")
                    .header("authorization", "Bearer invalid")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_auth.status(), StatusCode::UNAUTHORIZED);

        let browser = app
            .oneshot(
                Request::get("/api/events")
                    .header("authorization", format!("Bearer {}", store.api_token()))
                    .header("origin", "https://example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(browser.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sse_streams_snapshot_annotation_changes_and_resolve_events() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

        let store = make_store();
        let token = store.api_token().to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = spawn_with_listener(listener, store.clone(), PathBuf::from("."));

        let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (read_half, mut write_half) = tokio::io::split(stream);
        write_half
            .write_all(
                format!(
                    "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nAccept: text/event-stream\r\nConnection: keep-alive\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();

        let mut reader = tokio::io::BufReader::new(read_half);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).await.unwrap();
        assert!(status_line.starts_with("HTTP/1.1 200"), "unexpected status: {status_line}");
        let mut has_event_stream = false;
        loop {
            let mut header_line = String::new();
            reader.read_line(&mut header_line).await.unwrap();
            if header_line == "\r\n" || header_line.is_empty() {
                break;
            }
            if header_line.to_ascii_lowercase().contains("text/event-stream") {
                has_event_stream = true;
            }
        }
        assert!(has_event_stream, "expected Content-Type: text/event-stream");

        let (name0, id0, ev0) = read_next_sse_event(&mut reader).await;
        assert_eq!(name0, "snapshot");
        assert_eq!(id0, "0");
        assert_eq!(ev0["kind"], "snapshot");
        assert_eq!(ev0["seq"], 0);
        assert_eq!(ev0["annotation_count"], 0);
        assert_eq!(ev0["open_annotation_count"], 0);

        store
            .apply_agent_patch(
                Some(1),
                vec![DocPatchOp::AddAnnotation {
                    annotation: test_annotation("sse-a1", "b1"),
                }],
                "ui-test",
            )
            .unwrap();
        let (name1, id1, ev1) = read_next_sse_event(&mut reader).await;
        assert_eq!(name1, "annotation_changed");
        assert_eq!(id1, "1");
        assert_eq!(ev1["kind"], "annotation_changed");
        assert_eq!(ev1["rev"], 2);
        assert_eq!(ev1["annotation_count"], 1);
        assert_eq!(ev1["open_annotation_count"], 1);

        store
            .apply_agent_patch(
                Some(2),
                vec![DocPatchOp::AppendBlock {
                    block: Block::new("b_extra", BlockKind::Divider),
                }],
                "agent-test",
            )
            .unwrap();
        let (name2, id2, ev2) = read_next_sse_event(&mut reader).await;
        assert_eq!(name2, "doc_updated");
        assert_eq!(id2, "2");
        assert_eq!(ev2["rev"], 3);
        assert_eq!(ev2["annotation_count"], 1);
        assert_eq!(ev2["open_annotation_count"], 1);

        store
            .apply_agent_patch(
                Some(3),
                vec![DocPatchOp::ResolveAnnotation {
                    annotation_id: "sse-a1".into(),
                    resolution: Some("已根据批注修改".into()),
                }],
                "agent-mcp",
            )
            .unwrap();
        let (name3, id3, ev3) = read_next_sse_event(&mut reader).await;
        assert_eq!(name3, "annotation_changed");
        assert_eq!(id3, "3");
        assert_eq!(ev3["rev"], 4);
        assert_eq!(ev3["annotation_count"], 1);
        assert_eq!(ev3["open_annotation_count"], 0);

        drop(reader);
        drop(write_half);
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wait_for_annotation_updates_immediate_wakeup_and_timeout() {
        let store = make_store();
        let auth = format!("Bearer {}", store.api_token());
        let app = build_router(store.clone(), PathBuf::from("."));

        // 工具清单包含 wait_for_annotation_updates
        let tools_res = app
            .clone()
            .oneshot(
                Request::get("/api/tools")
                    .header("authorization", &auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tools_res.status(), StatusCode::OK);
        let tools = response_json(tools_res).await;
        assert!(tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "wait_for_annotation_updates"));

        // list_annotations 返回 event_seq 与 open_count
        let list_res = app
            .clone()
            .oneshot(
                Request::post("/api/tools/list_annotations")
                    .header("authorization", &auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"status":"open"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let listed = response_json(list_res).await;
        assert_eq!(listed["event_seq"], 0);
        assert_eq!(listed["open_count"], 0);

        // 1. 无变更时超时返回 changed: false
        let timeout_res = app
            .clone()
            .oneshot(
                Request::post("/api/tools/wait_for_annotation_updates")
                    .header("authorization", &auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"since_seq":0, "timeout_sec":1}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(timeout_res.status(), StatusCode::OK);
        let timeout_body = response_json(timeout_res).await;
        assert_eq!(timeout_body["changed"], false);
        assert_eq!(timeout_body["event_seq"], 0);
        assert_eq!(timeout_body["open_count"], 0);

        // 2. 等待期间：纯文档变更不唤醒，随后新增批注立即唤醒
        let writer = store.clone();
        let trigger = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            writer
                .apply_agent_patch(
                    Some(1),
                    vec![DocPatchOp::AppendBlock {
                        block: Block::new("b_doc_only", BlockKind::Divider),
                    }],
                    "ui",
                )
                .unwrap();
            tokio::time::sleep(Duration::from_millis(40)).await;
            writer
                .apply_agent_patch(
                    Some(2),
                    vec![DocPatchOp::AddAnnotation {
                        annotation: test_annotation("w-a1", "b1"),
                    }],
                    "ui",
                )
                .unwrap();
        });
        let wakeup_res = app
            .clone()
            .oneshot(
                Request::post("/mcp")
                    .header("authorization", &auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "jsonrpc": "2.0",
                            "id": "wait-1",
                            "method": "tools/call",
                            "params": {
                                "name": "wait_for_annotation_updates",
                                "arguments": {"since_seq": 0, "status": "open", "timeout_sec": 5}
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        trigger.await.unwrap();
        assert_eq!(wakeup_res.status(), StatusCode::OK);
        let wakeup_rpc = response_json(wakeup_res).await;
        let wakeup_body: Value =
            serde_json::from_str(wakeup_rpc["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(wakeup_body["changed"], true);
        assert_eq!(wakeup_body["event_seq"], 2);
        assert_eq!(wakeup_body["count"], 1);
        assert_eq!(wakeup_body["open_count"], 1);

        // 3. 已存在比 since_seq 新的批注变更时立即返回
        let immediate_start = std::time::Instant::now();
        let immediate_res = app
            .clone()
            .oneshot(
                Request::post("/api/tools/wait_for_annotation_updates")
                    .header("authorization", &auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"since_seq":1, "timeout_sec":5}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(immediate_start.elapsed() < Duration::from_millis(500));
        let immediate_body = response_json(immediate_res).await;
        assert_eq!(immediate_body["changed"], true);
        assert_eq!(immediate_body["event_seq"], 2);

        // 4. resolve_annotation 后，等待 since_seq=2 立即返回更新后的 open_count=0
        let resolve_res = app
            .clone()
            .oneshot(
                Request::post("/api/tools/resolve_annotation")
                    .header("authorization", &auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"annotation_id":"w-a1", "resolution":"已完成", "base_rev":3}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resolve_res.status(), StatusCode::OK);

        let after_resolve = app
            .oneshot(
                Request::post("/api/tools/wait_for_annotation_updates")
                    .header("authorization", &auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"since_seq":2, "status":"all", "timeout_sec":5}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let after_body = response_json(after_resolve).await;
        assert_eq!(after_body["changed"], true);
        assert_eq!(after_body["event_seq"], 3);
        assert_eq!(after_body["open_count"], 0);
        assert_eq!(after_body["count"], 1);
        assert_eq!(after_body["annotations"][0]["status"], "resolved");
    }
}
