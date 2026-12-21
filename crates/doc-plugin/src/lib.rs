pub mod lark;

use doc_core::{Block, BlockKind, DocError, Document, Inline};
pub use lark::{
    add_lark_comment, add_lark_reply, copy_lark_drive_file_raw, copy_lark_file,
    document_to_lark_xml, download_lark_cover, download_lark_media, fetch_document_from_lark,
    fetch_document_from_lark_with_progress, get_lark_history_revert_status,
    get_lark_permission_setting, get_lark_wiki_node, insert_lark_media, lark_xml_to_document,
    list_lark_comments, list_lark_comments_raw, list_lark_drive_files, list_lark_history, list_lark_wiki_nodes,
    list_lark_wiki_spaces, preview_lark_media, react_lark_reply, resolve_lark_comment,
    restore_lark_comment, revert_lark_history, search_lark_docs, sync_document_to_lark,
    sync_document_to_lark_with_progress, update_lark_doc, update_lark_reply, update_lark_title,
    update_lark_whiteboard, upload_lark_media, validate_lark_draft_script, LarkAddCommentRequest,
    LarkAddReplyRequest, LarkCommentEntry, LarkCopyRequest, LarkCopyResult, LarkDriveFileItem,
    LarkDriveFileListResult, LarkFetchResult,
    LarkHistoryEntry, LarkHistoryRevertStatus, LarkImportProgress, LarkListCommentsRequest,
    LarkMediaInsertRequest, LarkMediaUploadRequest, LarkReactReplyRequest, LarkReplyElement,
    LarkScriptRequest, LarkSearchItem, LarkSyncPlugin, LarkSyncResult, LarkUpdateCommand,
    LarkUpdateRequest, LarkUpdateTitleRequest, LarkUpdateReplyRequest, LarkWhiteboardUpdateRequest,
    LarkWikiNode, LarkWikiNodeListRequest, LarkWikiSpace,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// 插件能力声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCapability {
    Lint,
    Transform,
    Export,
    Command,
}

/// 插件元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginMeta {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub capabilities: Vec<PluginCapability>,
    pub is_external: bool,
}

/// 诊断严重级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

/// 插件质检/校验诊断结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDiagnostic {
    pub plugin_id: String,
    pub severity: DiagnosticSeverity,
    pub block_id: Option<String>,
    pub message: String,
}

/// 标准化插件接口（不侵入核心引擎，支持内置 Rust 插件与外部进程插件热插拔）。
pub trait DocPlugin: Send + Sync {
    fn meta(&self) -> PluginMeta;

    /// 文档质检钩子。
    fn lint(&self, _doc: &Document) -> Vec<PluginDiagnostic> {
        Vec::new()
    }

    /// 导出前变换钩子（如自动补全、图表预处理等）。
    fn before_export(&self, _doc: &mut Document, _format: &str) -> Result<(), DocError> {
        Ok(())
    }

    /// 自定义动作执行入口（如直推飞书 / Google Docs 等）。
    fn execute(&self, _doc: &Document, action: &str, _params: Value) -> Result<Value, DocError> {
        Err(DocError::NotFound(format!(
            "插件 '{}' 未实现动作 '{action}'",
            self.meta().id
        )))
    }
}

/// 外部插件清单（`plugins/<name>/plugin.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalPluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_ver")]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub capabilities: Vec<PluginCapability>,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

fn default_ver() -> String {
    "1.0.0".to_string()
}

/// 基于子进程 stdin/stdout JSON 协议的跨语言外部插件适配器。
pub struct ExternalProcessPlugin {
    manifest: ExternalPluginManifest,
}

impl ExternalProcessPlugin {
    pub fn from_manifest_file(path: &Path) -> Result<Self, DocError> {
        let raw = std::fs::read_to_string(path)?;
        let manifest: ExternalPluginManifest = serde_json::from_str(&raw)?;
        if manifest.id.trim().is_empty() || manifest.command.trim().is_empty() {
            return Err(DocError::Render("外部插件清单缺少 id 或 command".to_string()));
        }
        Ok(Self { manifest })
    }

    fn call_process(&self, hook: &str, payload: Value) -> Result<Value, DocError> {
        let mut child = Command::new(&self.manifest.command)
            .args(&self.manifest.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        if let Some(mut stdin) = child.stdin.take() {
            let req = serde_json::json!({ "hook": hook, "payload": payload });
            let _ = stdin.write_all(req.to_string().as_bytes());
        }

        let output = child.wait_with_output()?;
        if !output.status.success() {
            let err_text = String::from_utf8_lossy(&output.stderr);
            return Err(DocError::Render(format!(
                "外部插件 '{}' 执行失败: {err_text}",
                self.manifest.id
            )));
        }
        let val: Value = serde_json::from_slice(&output.stdout)?;
        Ok(val)
    }
}

impl DocPlugin for ExternalProcessPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: self.manifest.id.clone(),
            name: self.manifest.name.clone(),
            version: self.manifest.version.clone(),
            description: self.manifest.description.clone(),
            capabilities: self.manifest.capabilities.clone(),
            is_external: true,
        }
    }

    fn lint(&self, doc: &Document) -> Vec<PluginDiagnostic> {
        if !self.manifest.capabilities.contains(&PluginCapability::Lint) {
            return Vec::new();
        }
        let Ok(payload) = serde_json::to_value(doc) else {
            return Vec::new();
        };
        match self.call_process("lint", payload) {
            Ok(val) => serde_json::from_value(val).unwrap_or_default(),
            Err(e) => vec![PluginDiagnostic {
                plugin_id: self.manifest.id.clone(),
                severity: DiagnosticSeverity::Error,
                block_id: None,
                message: e.to_string(),
            }],
        }
    }

    fn execute(&self, doc: &Document, action: &str, params: Value) -> Result<Value, DocError> {
        self.call_process(
            "execute",
            serde_json::json!({ "action": action, "params": params, "doc": doc }),
        )
    }
}

fn plain_text(inlines: &[Inline]) -> String {
    let mut s = String::new();
    for i in inlines {
        match i {
            Inline::Text { text, .. } => s.push_str(text),
            Inline::LineBreak => s.push(' '),
        }
    }
    s
}

/// 内置插件：中文排版与结构质检。
pub struct TypographyLintPlugin;

impl DocPlugin for TypographyLintPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "builtin.typography-lint".to_string(),
            name: "中文排版与结构质检".to_string(),
            version: "1.0.0".to_string(),
            description: "检查空标题、标题层级跳跃、超长段落与空列表等常见问题。".to_string(),
            capabilities: vec![PluginCapability::Lint],
            is_external: false,
        }
    }

    fn lint(&self, doc: &Document) -> Vec<PluginDiagnostic> {
        let mut out = Vec::new();
        if doc.meta.title.trim().is_empty() {
            out.push(PluginDiagnostic {
                plugin_id: "builtin.typography-lint".to_string(),
                severity: DiagnosticSeverity::Warning,
                block_id: None,
                message: "文档主标题为空，建议补充标题。".to_string(),
            });
        }

        let mut last_heading_level: Option<u8> = None;
        self.lint_blocks(&doc.blocks, &mut last_heading_level, &mut out);
        out
    }
}

impl TypographyLintPlugin {
    fn lint_blocks(
        &self,
        blocks: &[Block],
        last_heading_level: &mut Option<u8>,
        out: &mut Vec<PluginDiagnostic>,
    ) {
        for block in blocks {
            match &block.kind {
                BlockKind::Heading { level, inlines } => {
                    let text = plain_text(inlines);
                    if text.trim().is_empty() {
                        out.push(PluginDiagnostic {
                            plugin_id: "builtin.typography-lint".to_string(),
                            severity: DiagnosticSeverity::Warning,
                            block_id: Some(block.id.clone()),
                            message: format!("H{level} 标题内容为空。"),
                        });
                    }
                    if let Some(prev) = *last_heading_level {
                        if *level > prev + 1 {
                            out.push(PluginDiagnostic {
                                plugin_id: "builtin.typography-lint".to_string(),
                                severity: DiagnosticSeverity::Info,
                                block_id: Some(block.id.clone()),
                                message: format!("标题层级由 H{prev} 跳跃到 H{level}，建议保持连续层级。"),
                            });
                        }
                    }
                    *last_heading_level = Some(*level);
                }
                BlockKind::Paragraph { inlines, .. } => {
                    let text = plain_text(inlines);
                    if text.chars().count() > 350 {
                        out.push(PluginDiagnostic {
                            plugin_id: "builtin.typography-lint".to_string(),
                            severity: DiagnosticSeverity::Info,
                            block_id: Some(block.id.clone()),
                            message: "段落超过 350 字，建议拆分为短段落以提升阅读体验。".to_string(),
                        });
                    }
                }
                BlockKind::List { items, .. } => {
                    if items.is_empty() {
                        out.push(PluginDiagnostic {
                            plugin_id: "builtin.typography-lint".to_string(),
                            severity: DiagnosticSeverity::Warning,
                            block_id: Some(block.id.clone()),
                            message: "检测到空列表块，建议补充条目或删除。".to_string(),
                        });
                    }
                }
                BlockKind::Callout { blocks, .. } => {
                    self.lint_blocks(blocks, last_heading_level, out);
                }
                _ => {}
            }
        }
    }
}

/// 插件宿主：负责插件注册、外部目录发现与生命周期钩子调度。
#[derive(Default)]
pub struct PluginHost {
    plugins: Vec<Box<dyn DocPlugin>>,
}

impl PluginHost {
    pub fn with_builtins() -> Self {
        let mut host = Self::default();
        host.register(Box::new(TypographyLintPlugin));
        host.register(Box::new(LarkSyncPlugin));
        host
    }

    pub fn register(&mut self, plugin: Box<dyn DocPlugin>) {
        self.plugins.push(plugin);
    }

    /// 扫描 `<dir>/*/plugin.json` 并热挂载外部插件。
    pub fn load_external_dir(&mut self, dir: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut count = 0;
        for entry in entries.flatten() {
            let manifest_path = entry.path().join("plugin.json");
            if manifest_path.is_file() {
                if let Ok(ext) = ExternalProcessPlugin::from_manifest_file(&manifest_path) {
                    self.register(Box::new(ext));
                    count += 1;
                }
            }
        }
        count
    }

    pub fn list_plugins(&self) -> Vec<PluginMeta> {
        self.plugins.iter().map(|p| p.meta()).collect()
    }

    pub fn run_lint_all(&self, doc: &Document) -> Vec<PluginDiagnostic> {
        let mut all = Vec::new();
        for p in &self.plugins {
            all.extend(p.lint(doc));
        }
        all
    }

    pub fn run_before_export(&self, doc: &mut Document, format: &str) -> Result<(), DocError> {
        for p in &self.plugins {
            p.before_export(doc, format)?;
        }
        Ok(())
    }

    pub fn invoke(
        &self,
        plugin_id: &str,
        action: &str,
        doc: &Document,
        params: Value,
    ) -> Result<Value, DocError> {
        let plugin = self
            .plugins
            .iter()
            .find(|p| p.meta().id == plugin_id)
            .ok_or_else(|| DocError::NotFound(format!("未找到插件: '{plugin_id}'")))?;
        plugin.execute(doc, action, params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_core::{DocumentMeta, ListKind, ParagraphRole, TextAlign, CURRENT_SCHEMA_VERSION};
    use std::path::PathBuf;

    #[test]
    fn typography_lint_detects_heading_jump_and_long_paragraph() {
        let host = PluginHost::with_builtins();
        assert_eq!(host.list_plugins().len(), 2);

        let long_text = "测".repeat(360);
        let doc = Document {
            schema_version: CURRENT_SCHEMA_VERSION.to_string(),
            doc_id: "lint-test".to_string(),
            rev: 1,
            annotations: Vec::new(),
            meta: DocumentMeta {
                title: "质检测试".to_string(),
                ..Default::default()
            },
            blocks: vec![
                Block::new(
                    "h1",
                    BlockKind::Heading {
                        level: 1,
                        inlines: vec![Inline::plain("一")],
                    },
                ),
                Block::new(
                    "h3",
                    BlockKind::Heading {
                        level: 3,
                        inlines: vec![Inline::plain("跳级")],
                    },
                ),
                Block::new(
                    "p_long",
                    BlockKind::Paragraph {
                        align: TextAlign::Left,
                        role: ParagraphRole::Normal,
                        inlines: vec![Inline::plain(long_text)],
                    },
                ),
                Block::new(
                    "empty_list",
                    BlockKind::List {
                        kind: ListKind::Unordered,
                        items: vec![],
                    },
                ),
            ],
        };

        let diags = host.run_lint_all(&doc);
        assert_eq!(diags.len(), 3);
        assert!(diags.iter().any(|d| d.block_id.as_deref() == Some("h3")));
        assert!(diags.iter().any(|d| d.block_id.as_deref() == Some("p_long")));
        assert!(diags.iter().any(|d| d.block_id.as_deref() == Some("empty_list")));
    }

    #[test]
    fn before_export_hook_runs_cleanly() {
        let host = PluginHost::with_builtins();
        let mut doc = Document {
            schema_version: CURRENT_SCHEMA_VERSION.to_string(),
            doc_id: "hook-test".to_string(),
            rev: 1,
            annotations: Vec::new(),
            meta: DocumentMeta {
                title: "钩子测试".to_string(),
                ..Default::default()
            },
            blocks: vec![],
        };
        assert!(host.run_before_export(&mut doc, "docx").is_ok());
    }

    #[test]
    fn lark_xml_maps_mermaid_callout_checkbox_and_escapes() {
        let doc = Document {
            schema_version: CURRENT_SCHEMA_VERSION.to_string(),
            doc_id: "lark-xml-test".to_string(),
            rev: 1,
            annotations: Vec::new(),
            meta: DocumentMeta {
                title: "A & B <飞书测试>".to_string(),
                ..Default::default()
            },
            blocks: vec![
                Block::new(
                    "h1",
                    BlockKind::Heading {
                        level: 1,
                        inlines: vec![Inline::plain("一、总览")],
                    },
                ),
                Block::new(
                    "h3_jump",
                    BlockKind::Heading {
                        level: 3,
                        inlines: vec![Inline::plain("自动降为二级")],
                    },
                ),
                Block::new(
                    "mmd",
                    BlockKind::CodeBlock {
                        language: Some("mermaid".to_string()),
                        filename: None,
                        code: "flowchart LR\n  A --> B".to_string(),
                    },
                ),
                Block::new(
                    "todo",
                    BlockKind::List {
                        kind: ListKind::Task,
                        items: vec![doc_core::ListItem {
                            checked: Some(true),
                            inlines: vec![Inline::plain("已完成项")],
                            children: vec![],
                        }],
                    },
                ),
            ],
        };
        let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp-lark-test");
        let xml = document_to_lark_xml(&doc, Path::new("."), &work).unwrap();
        let _ = std::fs::remove_dir_all(&work);

        assert!(xml.contains("<title>A &amp; B &lt;飞书测试&gt;</title>"));
        assert!(xml.contains("<h2>自动降为二级</h2>"));
        assert!(xml.contains("<whiteboard type=\"mermaid\">flowchart LR\n  A --&gt; B</whiteboard>"));
        assert!(xml.contains("<checkbox done=\"true\">已完成项</checkbox>"));
    }
}
