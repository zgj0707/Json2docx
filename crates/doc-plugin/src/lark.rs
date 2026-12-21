use crate::{DocPlugin, PluginCapability, PluginMeta};
use base64::Engine;
use doc_core::{
    canonicalize_document, Block, BlockKind, CalloutVariant, DocError, Document, DocumentMeta,
    GridColumn, Inline, ListItem, ListKind, ParagraphRole, TableCell, TableRow, TextAlign,
    TextMark, CURRENT_SCHEMA_VERSION,
};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkSyncResult {
    pub document_id: String,
    pub url: String,
    pub revision_id: Option<u64>,
    pub created: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkFetchResult {
    pub document_id: String,
    pub url: String,
    pub revision_id: Option<u64>,
    pub doc: Document,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkSearchItem {
    pub doc_token: String,
    pub title: String,
    pub doc_type: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkHistoryEntry {
    pub history_version_id: String,
    pub revision_id: u64,
    pub edit_time: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkImportProgress {
    pub percent: u8,
    pub stage: String,
    pub detail: String,
}

fn xml_escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\n' => out.push_str("<br/>"),
            _ => out.push(ch),
        }
    }
    out
}

fn xml_escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn write_text_with_latex_xml(text: &str, out: &mut String) {
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(start) = rest.find('$') {
            if start > 0 {
                out.push_str(&xml_escape_text(&rest[..start]));
            }
            let after_first = &rest[start..];
            if let Some(inner_start) = after_first.strip_prefix("$$") {
                if let Some(end) = inner_start.find("$$") {
                    let formula = inner_start[..end].trim();
                    if !formula.is_empty() {
                        let _ = write!(out, "<latex>{}</latex>", xml_escape_text(formula));
                        rest = &inner_start[end + 2..];
                        continue;
                    }
                }
            } else if let Some(inner_start) = after_first.strip_prefix('$') {
                if let Some(end) = inner_start.find('$') {
                    let formula = inner_start[..end].trim();
                    if !formula.is_empty() && !formula.contains('\n') {
                        let _ = write!(out, "<latex>{}</latex>", xml_escape_text(formula));
                        rest = &inner_start[end + 1..];
                        continue;
                    }
                }
            }
            out.push('$');
            rest = &after_first[1..];
        } else {
            out.push_str(&xml_escape_text(rest));
            break;
        }
    }
}

fn write_inlines_xml(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::LineBreak => out.push_str("<br/>"),
            Inline::Text { text, marks } => {
                let mut link_href: Option<&str> = None;
                let mut is_code = false;
                for m in marks {
                    match m {
                        TextMark::Link { href, .. } if !href.trim().is_empty() => {
                            link_href = Some(href.as_str());
                        }
                        TextMark::Code => is_code = true,
                        _ => {}
                    }
                }
                if let Some(href) = link_href {
                    let _ = write!(
                        out,
                        "<a type=\"url-preview\" href=\"{}\">",
                        xml_escape_attr(href)
                    );
                }
                for m in marks {
                    match m {
                        TextMark::Bold => out.push_str("<b>"),
                        TextMark::Italic => out.push_str("<em>"),
                        TextMark::Underline => out.push_str("<u>"),
                        TextMark::Strike => out.push_str("<del>"),
                        TextMark::Code => out.push_str("<code>"),
                        TextMark::Highlight => {
                            out.push_str("<span background-color=\"light-yellow\">")
                        }
                        TextMark::Link { .. } => {}
                    }
                }

                if is_code {
                    out.push_str(&xml_escape_text(text));
                } else {
                    write_text_with_latex_xml(text, out);
                }

                for m in marks.iter().rev() {
                    match m {
                        TextMark::Bold => out.push_str("</b>"),
                        TextMark::Italic => out.push_str("</em>"),
                        TextMark::Underline => out.push_str("</u>"),
                        TextMark::Strike => out.push_str("</del>"),
                        TextMark::Code => out.push_str("</code>"),
                        TextMark::Highlight => out.push_str("</span>"),
                        TextMark::Link { .. } => {}
                    }
                }
                if link_href.is_some() {
                    out.push_str("</a>");
                }
            }
        }
    }
}

fn export_asset_image(
    src: &str,
    base_dir: &Path,
    assets_dir: &Path,
    counter: &mut usize,
) -> Option<String> {
    if src.starts_with("http://") || src.starts_with("https://") {
        return Some(format!("href=\"{}\"", xml_escape_attr(src)));
    }
    *counter += 1;
    let idx = *counter;

    if let Some(rest) = src.strip_prefix("data:image/") {
        if let Some((fmt, b64)) = rest.split_once(";base64,") {
            let ext = fmt.split(';').next().unwrap_or("png");
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                let filename = format!("img_{idx}.{ext}");
                if fs::write(assets_dir.join(&filename), bytes).is_ok() {
                    return Some(format!("path=\"@./assets/{filename}\""));
                }
            }
        }
        return None;
    }

    let src_path = if Path::new(src).is_absolute() {
        PathBuf::from(src)
    } else {
        base_dir.join(src)
    };
    if let Ok(bytes) = fs::read(&src_path) {
        let ext = src_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("png");
        let filename = format!("img_{idx}.{ext}");
        if fs::write(assets_dir.join(&filename), bytes).is_ok() {
            return Some(format!("path=\"@./assets/{filename}\""));
        }
    }
    None
}

fn write_table_rows_xml(rows: &[TableRow], is_header: bool, out: &mut String) {
    let tag = if is_header { "th" } else { "td" };
    for row in rows {
        out.push_str("<tr>");
        for cell in &row.cells {
            let _ = write!(out, "<{tag}");
            if is_header {
                out.push_str(" background-color=\"light-gray\"");
            }
            if cell.colspan > 1 {
                let _ = write!(out, " colspan=\"{}\"", cell.colspan);
            }
            if cell.rowspan > 1 {
                let _ = write!(out, " rowspan=\"{}\"", cell.rowspan);
            }
            out.push_str("><p>");
            write_inlines_xml(&cell.inlines, out);
            let _ = write!(out, "</p></{tag}>");
        }
        out.push_str("</tr>");
    }
}

struct XmlCtx<'a> {
    base_dir: &'a Path,
    assets_dir: &'a Path,
    img_counter: usize,
    last_heading_level: u8,
    auto_number_headings: bool,
}

fn export_attachment_file(
    src: &str,
    name: &str,
    base_dir: &Path,
    assets_dir: &Path,
    counter: &mut usize,
) -> Option<(String, String)> {
    let src_path = if Path::new(src).is_absolute() {
        PathBuf::from(src)
    } else {
        base_dir.join(src)
    };
    let bytes = fs::read(&src_path).ok()?;
    *counter += 1;
    let idx = *counter;
    let ext = src_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("bin");
    let filename = format!("file_{idx}.{ext}");
    fs::write(assets_dir.join(&filename), bytes).ok()?;
    let display_name = if name.trim().is_empty() {
        src_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&filename)
            .to_string()
    } else {
        name.trim().to_string()
    };
    Some((format!("@./assets/{filename}"), display_name))
}

fn is_valid_mermaid_source(code: &str) -> bool {
    let trimmed = code.trim_start();
    const KEYWORDS: &[&str] = &[
        "flowchart",
        "graph",
        "sequenceDiagram",
        "stateDiagram",
        "classDiagram",
        "erDiagram",
        "gantt",
        "pie",
        "mindmap",
        "journey",
        "gitGraph",
    ];
    KEYWORDS.iter().any(|kw| trimmed.starts_with(kw))
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    (end >= start).then_some(&raw[start..=end])
}

fn write_block_xml(block: &Block, ctx: &mut XmlCtx<'_>, out: &mut String) {
    match &block.kind {
        BlockKind::Heading { level, inlines } => {
            // 飞书 XML 要求标题层级连续不跳级
            let mut safe_lv = (*level).clamp(1, 6);
            if ctx.last_heading_level > 0 && safe_lv > ctx.last_heading_level + 1 {
                safe_lv = ctx.last_heading_level + 1;
            }
            ctx.last_heading_level = safe_lv;
            if ctx.auto_number_headings {
                let _ = write!(out, "<h{safe_lv} seq=\"auto\">");
            } else {
                let _ = write!(out, "<h{safe_lv}>");
            }
            write_inlines_xml(inlines, out);
            let _ = write!(out, "</h{safe_lv}>\n");
        }
        BlockKind::Paragraph { align, inlines, .. } => {
            // 识别本地附件链接段落（[附件: name](local_path)）并输出飞书原生 <source>
            if inlines.len() == 1 {
                if let Inline::Text { text, marks } = &inlines[0] {
                    if let Some(TextMark::Link { href, .. }) = marks
                        .iter()
                        .find(|m| matches!(m, TextMark::Link { .. }))
                    {
                        if !href.starts_with("http://")
                            && !href.starts_with("https://")
                            && text.starts_with("📎 ")
                        {
                            let clean_name = text.trim_start_matches("📎 ").trim();
                            if let Some((rel_path, display_name)) = export_attachment_file(
                                href,
                                clean_name,
                                ctx.base_dir,
                                ctx.assets_dir,
                                &mut ctx.img_counter,
                            ) {
                                let _ = writeln!(
                                    out,
                                    "<source path=\"{}\" name=\"{}\"/>",
                                    xml_escape_attr(&rel_path),
                                    xml_escape_attr(&display_name)
                                );
                                return;
                            }
                        }
                    }
                }
            }
            match align {
                TextAlign::Center => out.push_str("<p align=\"center\">"),
                TextAlign::Right => out.push_str("<p align=\"right\">"),
                TextAlign::Left | TextAlign::Justify => out.push_str("<p>"),
            }
            write_inlines_xml(inlines, out);
            out.push_str("</p>\n");
        }
        BlockKind::List { kind, items } => match kind {
            ListKind::Task => {
                for item in items {
                    let done = if item.checked.unwrap_or(false) {
                        "true"
                    } else {
                        "false"
                    };
                    let _ = write!(out, "<checkbox done=\"{done}\">");
                    write_inlines_xml(&item.inlines, out);
                    out.push_str("</checkbox>\n");
                }
            }
            ListKind::Unordered | ListKind::Ordered => {
                let tag = if matches!(kind, ListKind::Ordered) {
                    "ol"
                } else {
                    "ul"
                };
                let _ = write!(out, "<{tag}>\n");
                for item in items {
                    out.push_str("<li>");
                    write_inlines_xml(&item.inlines, out);
                    for child in &item.children {
                        write_block_xml(child, ctx, out);
                    }
                    out.push_str("</li>\n");
                }
                let _ = write!(out, "</{tag}>\n");
            }
        },
        BlockKind::Quote {
            inlines,
            attribution,
        } => {
            out.push_str("<blockquote><p>");
            write_inlines_xml(inlines, out);
            if let Some(attr) = attribution {
                let _ = write!(out, " — {}", xml_escape_text(attr));
            }
            out.push_str("</p></blockquote>\n");
        }
        BlockKind::Callout {
            variant,
            title,
            blocks,
        } => {
            let (emoji, bg, border) = match variant {
                CalloutVariant::Info => ("💡", "light-blue", "blue"),
                CalloutVariant::Tip => ("✅", "light-green", "green"),
                CalloutVariant::Warning => ("⚠️", "light-orange", "orange"),
                CalloutVariant::Danger => ("🚨", "light-red", "red"),
            };
            let _ = write!(
                out,
                "<callout emoji=\"{emoji}\" background-color=\"{bg}\" border-color=\"{border}\">\n"
            );
            if let Some(t) = title {
                let _ = writeln!(out, "<p><b>{}</b></p>", xml_escape_text(t));
            }
            for child in blocks {
                match &child.kind {
                    BlockKind::Paragraph { inlines, .. } => {
                        out.push_str("<p>");
                        write_inlines_xml(inlines, out);
                        out.push_str("</p>\n");
                    }
                    BlockKind::List { .. } => {
                        write_block_xml(child, ctx, out);
                    }
                    BlockKind::Heading { inlines, .. } => {
                        out.push_str("<p><b>");
                        write_inlines_xml(inlines, out);
                        out.push_str("</b></p>\n");
                    }
                    BlockKind::Quote { inlines, .. } => {
                        out.push_str("<p><em>");
                        write_inlines_xml(inlines, out);
                        out.push_str("</em></p>\n");
                    }
                    other => {
                        let summary = format!("{other:?}");
                        if !summary.trim().is_empty() {
                            let _ = writeln!(out, "<p>{}</p>", xml_escape_text(&summary));
                        }
                    }
                }
            }
            out.push_str("</callout>\n");
        }
        BlockKind::CodeBlock {
            language,
            filename,
            code,
        } => {
            let is_mermaid = language
                .as_deref()
                .map(|l| l.eq_ignore_ascii_case("mermaid"))
                .unwrap_or(false);
            let is_latex = language
                .as_deref()
                .map(|l| l.eq_ignore_ascii_case("latex") || l.eq_ignore_ascii_case("math"))
                .unwrap_or(false);
            if is_mermaid && is_valid_mermaid_source(code) {
                let _ = writeln!(
                    out,
                    "<whiteboard type=\"mermaid\">{}</whiteboard>",
                    xml_escape_text(code).replace("<br/>", "\n")
                );
            } else if is_latex && !code.trim().is_empty() {
                let _ = writeln!(
                    out,
                    "<p align=\"center\"><latex>{}</latex></p>",
                    xml_escape_text(code.trim()).replace("<br/>", " ")
                );
            } else {
                let lang = language.as_deref().unwrap_or("text");
                let cap_attr = filename
                    .as_deref()
                    .map(|f| format!(" caption=\"{}\"", xml_escape_attr(f)))
                    .unwrap_or_default();
                let _ = writeln!(
                    out,
                    "<pre lang=\"{}\"{cap_attr}><code>{}</code></pre>",
                    xml_escape_attr(lang),
                    xml_escape_text(code).replace("<br/>", "\n")
                );
            }
        }
        BlockKind::Table {
            headers,
            rows,
            col_widths,
            ..
        } => {
            out.push_str("<table>\n");
            if !col_widths.is_empty() {
                out.push_str("<colgroup>");
                for w in col_widths {
                    let _ = write!(out, "<col width=\"{}\"/>", (*w).max(40));
                }
                out.push_str("</colgroup>\n");
            }
            if !headers.is_empty() {
                out.push_str("<thead>\n");
                write_table_rows_xml(headers, true, out);
                out.push_str("\n</thead>\n");
            }
            if !rows.is_empty() {
                out.push_str("<tbody>\n");
                write_table_rows_xml(rows, false, out);
                out.push_str("\n</tbody>\n");
            }
            out.push_str("</table>\n");
        }
        BlockKind::Image {
            src,
            caption,
            width_percent,
            ..
        } => {
            if let Some(attr) =
                export_asset_image(src, ctx.base_dir, ctx.assets_dir, &mut ctx.img_counter)
            {
                let cap_attr = caption
                    .as_deref()
                    .map(|c| format!(" caption=\"{}\"", xml_escape_attr(c)))
                    .unwrap_or_default();
                let width_attr = width_percent
                    .filter(|w| *w > 0 && *w < 100)
                    .map(|w| format!(" width=\"{}\"", (820u32 * u32::from(w)) / 100))
                    .unwrap_or_default();
                let _ = writeln!(out, "<img {attr}{width_attr}{cap_attr}/>");
            }
        }
        BlockKind::Divider | BlockKind::PageBreak => {
            out.push_str("<hr/>\n");
        }
        BlockKind::Toc { .. } => {
            // 飞书文档右侧原生自带大纲导航，跳过冗余占位
        }
        BlockKind::Grid { columns } => {
            if !columns.is_empty() {
                let total: f32 = columns.iter().map(|c| c.width_ratio.max(0.05)).sum::<f32>().max(0.1);
                out.push_str("<grid>\n");
                for col in columns {
                    let ratio = (col.width_ratio.max(0.05) / total).clamp(0.05, 0.95);
                    let _ = writeln!(out, "<column width-ratio=\"{ratio:.2}\">");
                    for child in &col.blocks {
                        write_block_xml(child, ctx, out);
                    }
                    out.push_str("</column>\n");
                }
                out.push_str("</grid>\n");
            }
        }
    }
}

/// 将统一 Document 编译为严格符合飞书 `docs` 规范的 XML 字符串（并导出图片资源到 `work_dir/assets`）。
pub fn document_to_lark_xml(
    doc: &Document,
    base_dir: &Path,
    work_dir: &Path,
) -> Result<String, DocError> {
    let assets_dir = work_dir.join("assets");
    fs::create_dir_all(&assets_dir)?;

    let mut out = String::with_capacity(doc.blocks.len() * 256 + 512);
    let _ = writeln!(out, "<title>{}</title>", xml_escape_text(&doc.meta.title));
    if let Some(hdr) = doc
        .meta
        .custom
        .get("page_header")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        let _ = writeln!(
            out,
            "<p align=\"right\"><em>页眉：{}</em></p>",
            xml_escape_text(hdr.trim())
        );
    }
    if let Some(sub) = &doc.meta.subtitle {
        if !sub.trim().is_empty() {
            let _ = writeln!(out, "<p><em>{}</em></p>", xml_escape_text(sub));
        }
    }
    if let Some(sum) = &doc.meta.summary {
        if !sum.trim().is_empty() {
            let _ = writeln!(
                out,
                "<callout emoji=\"📌\" background-color=\"light-gray\" border-color=\"gray\"><p>{}</p></callout>",
                xml_escape_text(sum)
            );
        }
    }

    let auto_number_headings = doc
        .meta
        .custom
        .get("heading_auto_number")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut ctx = XmlCtx {
        base_dir,
        assets_dir: &assets_dir,
        img_counter: 0,
        last_heading_level: 0,
        auto_number_headings,
    };
    for block in &doc.blocks {
        write_block_xml(block, &mut ctx, &mut out);
    }
    if let Some(ftr) = doc
        .meta
        .custom
        .get("page_footer")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        let _ = writeln!(
            out,
            "<hr/>\n<p align=\"center\"><em>页脚：{}</em></p>",
            xml_escape_text(ftr.trim())
        );
    }
    Ok(out)
}

/// 调用本机 `lark-cli` 自动创建或原地更新飞书云文档（`sync_copy=true` 时绑定并原地更新固定副本 `lark_copy_token`）。
pub fn sync_document_to_lark_with_progress(
    doc: &mut Document,
    base_dir: &Path,
    sync_copy: bool,
    on_progress: impl Fn(LarkImportProgress) + Send + Sync,
) -> Result<LarkSyncResult, DocError> {
    on_progress(LarkImportProgress {
        percent: 10,
        stage: "编译飞书 XML".to_string(),
        detail: "正在编译文档为飞书 XML 并打包本地图片与附件...".to_string(),
    });
    let work_dir = base_dir.join("target/lark-sync");
    fs::create_dir_all(&work_dir)?;
    let xml = document_to_lark_xml(doc, base_dir, &work_dir)?;
    fs::write(work_dir.join("payload.xml"), xml)?;

    on_progress(LarkImportProgress {
        percent: 35,
        stage: "推送云端正文".to_string(),
        detail: "正在调用 lark-cli 写入飞书云文档...".to_string(),
    });

    let token_key = if sync_copy {
        "lark_copy_token"
    } else {
        "lark_doc_token"
    };
    let url_key = if sync_copy {
        "lark_copy_url"
    } else {
        "lark_doc_url"
    };
    let existing_token = doc
        .meta
        .custom
        .get(token_key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let (is_create, args): (bool, Vec<String>) = match existing_token {
        Some(token) => (
            false,
            vec![
                "docs".into(),
                "+update".into(),
                "--as".into(),
                "user".into(),
                "--doc".into(),
                token,
                "--command".into(),
                "overwrite".into(),
                "--doc-format".into(),
                "xml".into(),
                "--content".into(),
                "@./payload.xml".into(),
            ],
        ),
        None => (
            true,
            vec![
                "docs".into(),
                "+create".into(),
                "--as".into(),
                "user".into(),
                "--doc-format".into(),
                "xml".into(),
                "--content".into(),
                "@./payload.xml".into(),
            ],
        ),
    };

    let mut cmd = Command::new("cmd");
    cmd.arg("/C")
        .arg("lark-cli")
        .args(&args)
        .current_dir(&work_dir);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let output = cmd
        .output()
        .map_err(|e| DocError::Render(format!("调用 lark-cli 失败: {e}")))?;

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(DocError::Render(format!(
            "lark-cli 执行失败 (code={:?}): {} {}",
            output.status.code(),
            stderr_str.trim(),
            stdout_str.trim()
        )));
    }

    let json_slice = extract_json_object(&stdout_str).unwrap_or(stdout_str.as_ref());
    let parsed: Value = serde_json::from_str(json_slice).map_err(|e| {
        DocError::Render(format!(
            "解析 lark-cli 返回 JSON 失败: {e}; 原始输出: {stdout_str}"
        ))
    })?;

    if !parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err(DocError::Render(format!(
            "飞书接口返回失败: {stdout_str}"
        )));
    }

    let doc_node = &parsed["data"]["document"];
    let doc_id = doc_node["document_id"]
        .as_str()
        .or_else(|| doc.meta.custom.get(token_key).and_then(|v| v.as_str()))
        .unwrap_or_default()
        .to_string();
    let url = doc_node["url"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://feishu.cn/docx/{doc_id}"));
    let revision_id = doc_node["revision_id"].as_u64();
    let mut warnings: Vec<String> = parsed["data"]["warnings"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    if !doc_id.is_empty() {
        on_progress(LarkImportProgress {
            percent: 75,
            stage: "同步封面资源".to_string(),
            detail: "正文已同步，正在检查并同步封面图资源...".to_string(),
        });
        doc.meta
            .custom
            .insert(token_key.to_string(), Value::String(doc_id.clone()));
        doc.meta
            .custom
            .insert(url_key.to_string(), Value::String(url.clone()));

        // 多命令组合编排：同步封面图（docs +resource-update / +resource-delete）
        let cover_removed = doc
            .meta
            .custom
            .get("cover_removed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if cover_removed {
            let mut del_cmd = Command::new("cmd");
            del_cmd.arg("/C").arg("lark-cli").args([
                "docs",
                "+resource-delete",
                "--as",
                "user",
                "--doc",
                &doc_id,
                "--type",
                "cover",
            ]);
            #[cfg(windows)]
            del_cmd.creation_flags(0x0800_0000);
            if let Ok(out) = del_cmd.output() {
                if !out.status.success() {
                    warnings.push("飞书封面图移除未成功".to_string());
                }
            }
            doc.meta.custom.remove("cover_removed");
        } else if let Some(cover_val) = doc
            .meta
            .custom
            .get("cover_image")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        {
            let cover_file: Option<PathBuf> = if let Some(rest) = cover_val.strip_prefix("data:image/") {
                rest.split_once(";base64,").and_then(|(fmt, b64)| {
                    let ext = fmt.split(';').next().unwrap_or("png");
                    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
                    let target = work_dir.join(format!("assets/cover.{ext}"));
                    fs::write(&target, bytes).ok()?;
                    Some(target)
                })
            } else {
                let p = PathBuf::from(&cover_val);
                p.exists().then_some(p)
            };

            if let Some(cf) = cover_file {
                let mut cov_cmd = Command::new("cmd");
                cov_cmd.arg("/C").arg("lark-cli").args([
                    "docs",
                    "+resource-update",
                    "--as",
                    "user",
                    "--doc",
                    &doc_id,
                    "--type",
                    "cover",
                    "--file",
                    &cf.to_string_lossy(),
                ]);
                #[cfg(windows)]
                cov_cmd.creation_flags(0x0800_0000);
                if let Ok(out) = cov_cmd.output() {
                    if !out.status.success() {
                        warnings.push(format!(
                            "飞书封面图同步失败: {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        ));
                    }
                }
            }
        }
    }

    on_progress(LarkImportProgress {
        percent: 95,
        stage: "写回本地状态".to_string(),
        detail: "正在保存飞书绑定信息到本地 JSON...".to_string(),
    });

    Ok(LarkSyncResult {
        document_id: doc_id,
        url,
        revision_id,
        created: is_create,
        warnings,
    })
}

/// 调用本机 `lark-cli` 自动创建或原地更新飞书云文档（方案 B）。
pub fn sync_document_to_lark(
    doc: &mut Document,
    base_dir: &Path,
    force_create: bool,
) -> Result<LarkSyncResult, DocError> {
    sync_document_to_lark_with_progress(doc, base_dir, force_create, |_| {})
}

/// 内置插件：飞书云文档同步（方案 B：XML + lark-cli）。
pub struct LarkSyncPlugin;

impl DocPlugin for LarkSyncPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "builtin.lark-sync".to_string(),
            name: "飞书云文档直推 (lark-cli)".to_string(),
            version: "1.0.0".to_string(),
            description: "将文档编译为飞书原生 XML 并通过 lark-cli 自动创建或更新飞书 Docx。".to_string(),
            capabilities: vec![PluginCapability::Export, PluginCapability::Command],
            is_external: false,
        }
    }

    fn execute(&self, doc: &Document, action: &str, params: Value) -> Result<Value, DocError> {
        if action != "sync" {
            return Err(DocError::NotFound(format!("LarkSyncPlugin 不支持动作 '{action}'")));
        }
        let base_dir = params
            .get("base_dir")
            .and_then(|v| v.as_str())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let force_create = params
            .get("force_create")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut cloned = doc.clone();
        let res = sync_document_to_lark(&mut cloned, &base_dir, force_create)?;
        Ok(serde_json::to_value(res)?)
    }
}

// ==================== 飞书 XML 逆向解析与拉取导入 ====================

#[derive(Debug, Clone)]
enum XmlNode {
    Element {
        name: String,
        attrs: BTreeMap<String, String>,
        children: Vec<XmlNode>,
    },
    Text(String),
}

fn parse_xml_fragment(xml: &str) -> Result<Vec<XmlNode>, DocError> {
    let wrapped = format!("<lark-root>{xml}</lark-root>");
    let mut reader = Reader::from_str(&wrapped);
    reader.config_mut().trim_text(false);

    let mut stack: Vec<(String, BTreeMap<String, String>, Vec<XmlNode>)> = Vec::new();
    let mut roots: Vec<XmlNode> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref())
                    .to_ascii_lowercase();
                let mut attrs = BTreeMap::new();
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).to_ascii_lowercase();
                    let v = attr
                        .unescape_value()
                        .map(|s| s.into_owned())
                        .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned());
                    attrs.insert(k, v);
                }
                stack.push((name, attrs, Vec::new()));
            }
            Ok(Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref())
                    .to_ascii_lowercase();
                let mut attrs = BTreeMap::new();
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).to_ascii_lowercase();
                    let v = attr
                        .unescape_value()
                        .map(|s| s.into_owned())
                        .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned());
                    attrs.insert(k, v);
                }
                let node = XmlNode::Element {
                    name,
                    attrs,
                    children: Vec::new(),
                };
                if let Some((_, _, parent_children)) = stack.last_mut() {
                    parent_children.push(node);
                } else {
                    roots.push(node);
                }
            }
            Ok(Event::Text(e)) => {
                let text = e
                    .unescape()
                    .map(|s| s.into_owned())
                    .unwrap_or_else(|_| String::from_utf8_lossy(e.as_ref()).into_owned());
                if !text.is_empty() {
                    if let Some((_, _, parent_children)) = stack.last_mut() {
                        parent_children.push(XmlNode::Text(text));
                    }
                }
            }
            Ok(Event::CData(e)) => {
                let text = String::from_utf8_lossy(e.as_ref()).into_owned();
                if !text.is_empty() {
                    if let Some((_, _, parent_children)) = stack.last_mut() {
                        parent_children.push(XmlNode::Text(text));
                    }
                }
            }
            Ok(Event::End(_)) => {
                if let Some((name, attrs, children)) = stack.pop() {
                    if name == "lark-root" && stack.is_empty() {
                        roots = children;
                    } else {
                        let node = XmlNode::Element {
                            name,
                            attrs,
                            children,
                        };
                        if let Some((_, _, parent_children)) = stack.last_mut() {
                            parent_children.push(node);
                        } else {
                            roots.push(node);
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                return Err(DocError::Render(format!("解析飞书 XML 失败: {e}")));
            }
        }
    }

    Ok(roots)
}

fn collect_plain_text(nodes: &[XmlNode], out: &mut String) {
    for node in nodes {
        match node {
            XmlNode::Text(t) => out.push_str(t),
            XmlNode::Element { name, children, .. } => {
                if name == "br" {
                    out.push('\n');
                } else {
                    collect_plain_text(children, out);
                }
            }
        }
    }
}

fn parse_inlines_nodes(nodes: &[XmlNode], active_marks: &[TextMark], out: &mut Vec<Inline>) {
    for node in nodes {
        match node {
            XmlNode::Text(text) => {
                if !text.is_empty() {
                    out.push(Inline::with_marks(text.clone(), active_marks.to_vec()));
                }
            }
            XmlNode::Element {
                name,
                attrs,
                children,
            } => match name.as_str() {
                "br" => out.push(Inline::LineBreak),
                "b" | "strong" => {
                    let mut marks = active_marks.to_vec();
                    if !marks.iter().any(|m| matches!(m, TextMark::Bold)) {
                        marks.push(TextMark::Bold);
                    }
                    parse_inlines_nodes(children, &marks, out);
                }
                "em" | "i" => {
                    let mut marks = active_marks.to_vec();
                    if !marks.iter().any(|m| matches!(m, TextMark::Italic)) {
                        marks.push(TextMark::Italic);
                    }
                    parse_inlines_nodes(children, &marks, out);
                }
                "u" => {
                    let mut marks = active_marks.to_vec();
                    if !marks.iter().any(|m| matches!(m, TextMark::Underline)) {
                        marks.push(TextMark::Underline);
                    }
                    parse_inlines_nodes(children, &marks, out);
                }
                "del" | "s" => {
                    let mut marks = active_marks.to_vec();
                    if !marks.iter().any(|m| matches!(m, TextMark::Strike)) {
                        marks.push(TextMark::Strike);
                    }
                    parse_inlines_nodes(children, &marks, out);
                }
                "code" => {
                    let mut marks = active_marks.to_vec();
                    if !marks.iter().any(|m| matches!(m, TextMark::Code)) {
                        marks.push(TextMark::Code);
                    }
                    parse_inlines_nodes(children, &marks, out);
                }
                "span" | "mark" => {
                    let mut marks = active_marks.to_vec();
                    if name == "mark" || attrs.contains_key("background-color") {
                        if !marks.iter().any(|m| matches!(m, TextMark::Highlight)) {
                            marks.push(TextMark::Highlight);
                        }
                    }
                    parse_inlines_nodes(children, &marks, out);
                }
                "a" => {
                    let mut marks = active_marks.to_vec();
                    if let Some(href) = attrs.get("href").filter(|h| !h.trim().is_empty()) {
                        marks.push(TextMark::Link {
                            href: href.clone(),
                            title: None,
                        });
                    }
                    parse_inlines_nodes(children, &marks, out);
                }
                _ => {
                    parse_inlines_nodes(children, active_marks, out);
                }
            },
        }
    }
}

fn parse_align(attrs: &BTreeMap<String, String>) -> TextAlign {
    match attrs.get("align").map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("center") => TextAlign::Center,
        Some("right") => TextAlign::Right,
        Some("justify") => TextAlign::Justify,
        _ => TextAlign::Left,
    }
}

fn parse_list_element(
    kind: ListKind,
    children: &[XmlNode],
    warnings: &mut Vec<String>,
    image_resolver: &dyn Fn(&str) -> Option<String>,
    seq: &mut usize,
) -> Block {
    let mut items = Vec::new();
    for child in children {
        if let XmlNode::Element {
            name,
            children: li_children,
            ..
        } = child
        {
            if name == "li" {
                let mut inline_nodes = Vec::new();
                let mut nested_nodes = Vec::new();
                for lc in li_children {
                    match lc {
                        XmlNode::Element { name: cn, .. } if cn == "ul" || cn == "ol" => {
                            nested_nodes.push(lc.clone());
                        }
                        _ => inline_nodes.push(lc.clone()),
                    }
                }
                let mut inlines = Vec::new();
                parse_inlines_nodes(&inline_nodes, &[], &mut inlines);
                let nested_blocks =
                    xml_nodes_to_blocks(&nested_nodes, warnings, image_resolver, seq);
                items.push(ListItem {
                    checked: None,
                    inlines,
                    children: nested_blocks,
                });
            }
        }
    }
    *seq += 1;
    Block::new(format!("lark_blk_{seq}"), BlockKind::List { kind, items })
}

fn parse_table_rows(
    nodes: &[XmlNode],
    in_thead: bool,
    headers: &mut Vec<TableRow>,
    rows: &mut Vec<TableRow>,
) {
    for node in nodes {
        if let XmlNode::Element {
            name,
            attrs: _,
            children,
        } = node
        {
            match name.as_str() {
                "thead" => parse_table_rows(children, true, headers, rows),
                "tbody" => parse_table_rows(children, false, headers, rows),
                "tr" => {
                    let mut cells = Vec::new();
                    let mut row_has_th = in_thead;
                    let mut row_has_bg = false;
                    let is_first_row = headers.is_empty() && rows.is_empty();
                    for c in children {
                        if let XmlNode::Element {
                            name: cell_tag,
                            attrs: cell_attrs,
                            children: cell_children,
                        } = c
                        {
                            if cell_tag == "th" || cell_tag == "td" {
                                if cell_tag == "th" {
                                    row_has_th = true;
                                }
                                if cell_attrs.contains_key("background-color") {
                                    row_has_bg = true;
                                }
                                let mut inlines = Vec::new();
                                let p_nodes: Vec<&XmlNode> = cell_children
                                    .iter()
                                    .filter(|n| matches!(n, XmlNode::Element { name, .. } if name == "p"))
                                    .collect();
                                if p_nodes.len() > 1 {
                                    for (pi, pn) in p_nodes.iter().enumerate() {
                                        if let XmlNode::Element { children: pc, .. } = pn {
                                            parse_inlines_nodes(pc, &[], &mut inlines);
                                        }
                                        if pi + 1 < p_nodes.len() {
                                            inlines.push(Inline::LineBreak);
                                        }
                                    }
                                } else {
                                    parse_inlines_nodes(cell_children, &[], &mut inlines);
                                }
                                let colspan = cell_attrs
                                    .get("colspan")
                                    .and_then(|v| v.parse::<u32>().ok())
                                    .unwrap_or(1)
                                    .max(1);
                                let rowspan = cell_attrs
                                    .get("rowspan")
                                    .and_then(|v| v.parse::<u32>().ok())
                                    .unwrap_or(1)
                                    .max(1);
                                cells.push(TableCell {
                                    inlines,
                                    colspan,
                                    rowspan,
                                });
                            }
                        }
                    }
                    if !cells.is_empty() {
                        let all_bold = is_first_row
                            && cells.iter().all(|c| {
                                !c.inlines.is_empty()
                                    && c.inlines.iter().all(|i| match i {
                                        Inline::Text { marks, .. } => {
                                            marks.iter().any(|m| matches!(m, TextMark::Bold))
                                        }
                                        Inline::LineBreak => true,
                                    })
                            });
                        let is_header_row =
                            in_thead || row_has_th || (is_first_row && (row_has_bg || all_bold));
                        let tr = TableRow { cells };
                        if is_header_row {
                            headers.push(tr);
                        } else {
                            rows.push(tr);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn callout_variant_from_attrs(attrs: &BTreeMap<String, String>) -> CalloutVariant {
    let bg = attrs
        .get("background-color")
        .or_else(|| attrs.get("border-color"))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let emoji = attrs.get("emoji").map(String::as_str).unwrap_or("");
    if bg.contains("green") || emoji.contains('✅') {
        CalloutVariant::Tip
    } else if bg.contains("orange") || bg.contains("yellow") || emoji.contains('⚠') {
        CalloutVariant::Warning
    } else if bg.contains("red") || emoji.contains('🚨') {
        CalloutVariant::Danger
    } else {
        CalloutVariant::Info
    }
}

fn xml_nodes_to_blocks(
    nodes: &[XmlNode],
    warnings: &mut Vec<String>,
    image_resolver: &dyn Fn(&str) -> Option<String>,
    seq: &mut usize,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut pending_tasks: Vec<ListItem> = Vec::new();

    let flush_tasks = |blocks: &mut Vec<Block>, pending: &mut Vec<ListItem>, seq: &mut usize| {
        if !pending.is_empty() {
            *seq += 1;
            blocks.push(Block::new(
                format!("lark_blk_{seq}"),
                BlockKind::List {
                    kind: ListKind::Task,
                    items: std::mem::take(pending),
                },
            ));
        }
    };

    for node in nodes {
        match node {
            XmlNode::Text(t) => {
                if !t.trim().is_empty() {
                    flush_tasks(&mut blocks, &mut pending_tasks, seq);
                    *seq += 1;
                    blocks.push(Block::new(
                        format!("lark_blk_{seq}"),
                        BlockKind::Paragraph {
                            align: TextAlign::Left,
                            role: ParagraphRole::Normal,
                            inlines: vec![Inline::plain(t.trim().to_string())],
                        },
                    ));
                }
            }
            XmlNode::Element {
                name,
                attrs,
                children,
            } => {
                if name == "checkbox" {
                    let done = attrs
                        .get("done")
                        .map(|v| v.eq_ignore_ascii_case("true"))
                        .unwrap_or(false);
                    let mut inlines = Vec::new();
                    parse_inlines_nodes(children, &[], &mut inlines);
                    pending_tasks.push(ListItem {
                        checked: Some(done),
                        inlines,
                        children: Vec::new(),
                    });
                    continue;
                }

                flush_tasks(&mut blocks, &mut pending_tasks, seq);

                match name.as_str() {
                    "title" | "comment" | "comments" => {}
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        let level = name[1..].parse::<u8>().unwrap_or(1).clamp(1, 6);
                        let mut inlines = Vec::new();
                        parse_inlines_nodes(children, &[], &mut inlines);
                        *seq += 1;
                        blocks.push(Block::new(
                            format!("lark_blk_{seq}"),
                            BlockKind::Heading { level, inlines },
                        ));
                    }
                    "p" => {
                        let mut inlines = Vec::new();
                        parse_inlines_nodes(children, &[], &mut inlines);
                        *seq += 1;
                        blocks.push(Block::new(
                            format!("lark_blk_{seq}"),
                            BlockKind::Paragraph {
                                align: parse_align(attrs),
                                role: ParagraphRole::Normal,
                                inlines,
                            },
                        ));
                    }
                    "ul" => {
                        blocks.push(parse_list_element(
                            ListKind::Unordered,
                            children,
                            warnings,
                            image_resolver,
                            seq,
                        ));
                    }
                    "ol" => {
                        blocks.push(parse_list_element(
                            ListKind::Ordered,
                            children,
                            warnings,
                            image_resolver,
                            seq,
                        ));
                    }
                    "blockquote" => {
                        let mut inlines = Vec::new();
                        parse_inlines_nodes(children, &[], &mut inlines);
                        *seq += 1;
                        blocks.push(Block::new(
                            format!("lark_blk_{seq}"),
                            BlockKind::Quote {
                                inlines,
                                attribution: None,
                            },
                        ));
                    }
                    "callout" => {
                        let variant = callout_variant_from_attrs(attrs);
                        let inner_blocks =
                            xml_nodes_to_blocks(children, warnings, image_resolver, seq);
                        *seq += 1;
                        blocks.push(Block::new(
                            format!("lark_blk_{seq}"),
                            BlockKind::Callout {
                                variant,
                                title: None,
                                blocks: inner_blocks,
                            },
                        ));
                    }
                    "pre" => {
                        let language = attrs
                            .get("lang")
                            .or_else(|| attrs.get("language"))
                            .filter(|s| !s.trim().is_empty())
                            .cloned();
                        let filename = attrs
                            .get("caption")
                            .filter(|s| !s.trim().is_empty())
                            .cloned();
                        let mut code = String::new();
                        collect_plain_text(children, &mut code);
                        *seq += 1;
                        blocks.push(Block::new(
                            format!("lark_blk_{seq}"),
                            BlockKind::CodeBlock {
                                language,
                                filename,
                                code,
                            },
                        ));
                    }
                    "whiteboard" => {
                        let wb_type = attrs
                            .get("type")
                            .map(|s| s.to_ascii_lowercase())
                            .unwrap_or_default();
                        let mut code = String::new();
                        collect_plain_text(children, &mut code);
                        if wb_type == "mermaid" || is_valid_mermaid_source(&code) {
                            *seq += 1;
                            blocks.push(Block::new(
                                format!("lark_blk_{seq}"),
                                BlockKind::CodeBlock {
                                    language: Some("mermaid".to_string()),
                                    filename: None,
                                    code,
                                },
                            ));
                        } else {
                            warnings.push("画板非 Mermaid 内容，已降级为文本块".to_string());
                            *seq += 1;
                            blocks.push(Block::new(
                                format!("lark_blk_{seq}"),
                                BlockKind::Callout {
                                    variant: CalloutVariant::Info,
                                    title: Some("飞书画板占位".to_string()),
                                    blocks: vec![Block::new(
                                        format!("lark_blk_{seq}_p"),
                                        BlockKind::Paragraph {
                                            align: TextAlign::Left,
                                            role: ParagraphRole::Normal,
                                            inlines: vec![Inline::plain(code)],
                                        },
                                    )],
                                },
                            ));
                        }
                    }
                    "table" => {
                        let mut headers = Vec::new();
                        let mut rows = Vec::new();
                        let mut col_widths = Vec::new();
                        for child in children {
                            if let XmlNode::Element {
                                name: sub_name,
                                children: cg_children,
                                ..
                            } = child
                            {
                                if sub_name == "colgroup" {
                                    for col_node in cg_children {
                                        if let XmlNode::Element {
                                            name: cn,
                                            attrs: ca,
                                            ..
                                        } = col_node
                                        {
                                            if cn == "col" {
                                                if let Some(w) = ca
                                                    .get("width")
                                                    .and_then(|v| v.trim_end_matches("px").parse::<u32>().ok())
                                                {
                                                    let span = ca
                                                        .get("span")
                                                        .and_then(|v| v.parse::<usize>().ok())
                                                        .unwrap_or(1)
                                                        .max(1);
                                                    for _ in 0..span {
                                                        col_widths.push(w);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        parse_table_rows(children, false, &mut headers, &mut rows);
                        *seq += 1;
                        blocks.push(Block::new(
                            format!("lark_blk_{seq}"),
                            BlockKind::Table {
                                headers,
                                rows,
                                alignments: Vec::new(),
                                col_widths,
                                caption: None,
                            },
                        ));
                    }
                    "img" | "image" => {
                        let href = attrs
                            .get("href")
                            .or_else(|| attrs.get("src"))
                            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                            .cloned();
                        let resolved = href.or_else(|| {
                            attrs
                                .get("token")
                                .or_else(|| attrs.get("file-token"))
                                .or_else(|| attrs.get("src"))
                                .or_else(|| attrs.get("path"))
                                .and_then(|key| image_resolver(key))
                        });
                        if let Some(src) = resolved {
                            let caption = attrs
                                .get("caption")
                                .filter(|s| !s.trim().is_empty())
                                .cloned();
                            *seq += 1;
                            blocks.push(Block::new(
                                format!("lark_blk_{seq}"),
                                BlockKind::Image {
                                    src,
                                    alt: caption.clone(),
                                    caption,
                                    width_percent: None,
                                    align: TextAlign::Center,
                                },
                            ));
                        } else {
                            warnings.push("飞书文档中有图片未能下载到本地，已跳过".to_string());
                        }
                    }
                    "hr" => {
                        *seq += 1;
                        blocks.push(Block::new(format!("lark_blk_{seq}"), BlockKind::Divider));
                    }
                    "grid" => {
                        let mut cols = Vec::new();
                        for child in children {
                            if let XmlNode::Element {
                                name: cn,
                                attrs: ca,
                                children: col_children,
                            } = child
                            {
                                if cn == "column" {
                                    let width_ratio = ca
                                        .get("width-ratio")
                                        .and_then(|v| v.parse::<f32>().ok())
                                        .unwrap_or(0.5)
                                        .clamp(0.05, 0.95);
                                    let col_blocks = xml_nodes_to_blocks(
                                        col_children,
                                        warnings,
                                        image_resolver,
                                        seq,
                                    );
                                    cols.push(GridColumn {
                                        width_ratio,
                                        blocks: col_blocks,
                                    });
                                }
                            }
                        }
                        if cols.is_empty() {
                            let inner = xml_nodes_to_blocks(children, warnings, image_resolver, seq);
                            blocks.extend(inner);
                        } else {
                            *seq += 1;
                            blocks.push(Block::new(
                                format!("lark_blk_{seq}"),
                                BlockKind::Grid { columns: cols },
                            ));
                        }
                    }
                    "column" | "section" | "fragment" | "excerpt" | "div" => {
                        let inner = xml_nodes_to_blocks(children, warnings, image_resolver, seq);
                        blocks.extend(inner);
                    }
                    other => {
                        warnings.push(format!("飞书组件 <{other}> 已转为占位提示块"));
                        let mut fallback_text = String::new();
                        collect_plain_text(children, &mut fallback_text);
                        let summary = if fallback_text.trim().is_empty() {
                            format!("飞书组件 <{other}>")
                        } else {
                            fallback_text.trim().to_string()
                        };
                        *seq += 1;
                        blocks.push(Block::new(
                            format!("lark_blk_{seq}"),
                            BlockKind::Callout {
                                variant: CalloutVariant::Info,
                                title: Some(format!("飞书组件占位 ({other})")),
                                blocks: vec![Block::new(
                                    format!("lark_blk_{seq}_p"),
                                    BlockKind::Paragraph {
                                        align: TextAlign::Left,
                                        role: ParagraphRole::Normal,
                                        inlines: vec![Inline::plain(summary)],
                                    },
                                )],
                            },
                        ));
                    }
                }
            }
        }
    }

    flush_tasks(&mut blocks, &mut pending_tasks, seq);
    blocks
}

/// 将飞书 `docs +fetch --doc-format xml` 返回的 XML 逆向解析为统一 `Document` 模型。
pub fn lark_xml_to_document(
    xml: &str,
    doc_token: Option<&str>,
    url: Option<&str>,
    image_resolver: impl Fn(&str) -> Option<String>,
) -> Result<(Document, Vec<String>), DocError> {
    let nodes = parse_xml_fragment(xml)?;
    let mut title = String::new();
    for node in &nodes {
        if let XmlNode::Element { name, children, .. } = node {
            if name == "title" {
                collect_plain_text(children, &mut title);
                break;
            }
        }
    }
    if title.trim().is_empty() {
        title = "飞书导入文档".to_string();
    }

    let mut warnings = Vec::new();
    let mut seq = 0usize;
    let blocks = xml_nodes_to_blocks(&nodes, &mut warnings, &image_resolver, &mut seq);

    let mut custom = BTreeMap::new();
    if let Some(tok) = doc_token.map(str::trim).filter(|s| !s.is_empty()) {
        custom.insert("lark_doc_token".to_string(), Value::String(tok.to_string()));
    }
    if let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) {
        custom.insert("lark_doc_url".to_string(), Value::String(u.to_string()));
    }

    let mut doc = Document {
        schema_version: CURRENT_SCHEMA_VERSION.to_string(),
        doc_id: doc_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("lark_{s}"))
            .unwrap_or_default(),
        rev: 1,
        annotations: Vec::new(),
        meta: DocumentMeta {
            title: title.trim().to_string(),
            custom,
            ..Default::default()
        },
        blocks,
    };
    canonicalize_document(&mut doc);
    Ok((doc, warnings))
}

fn try_download_lark_media(token: &str, assets_dir: &Path) -> Option<String> {
    let clean: String = token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if clean.is_empty() {
        return None;
    }
    let out_file = assets_dir.join(format!("{clean}.png"));
    if out_file.exists() {
        return Some(out_file.to_string_lossy().into_owned());
    }
    let mut cmd = Command::new("cmd");
    cmd.arg("/C")
        .arg("lark-cli")
        .args([
            "docs",
            "+media-download",
            "--as",
            "user",
            "--token",
            token,
            "--output",
            &out_file.to_string_lossy(),
        ]);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    if let Ok(output) = cmd.output() {
        if output.status.success() && out_file.exists() {
            return Some(out_file.to_string_lossy().into_owned());
        }
    }
    None
}

fn collect_media_tokens_from_nodes(
    nodes: &[XmlNode],
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    for node in nodes {
        if let XmlNode::Element {
            name,
            attrs,
            children,
        } = node
        {
            if name == "img" || name == "image" {
                let is_http = attrs
                    .get("href")
                    .or_else(|| attrs.get("src"))
                    .map(|s| s.starts_with("http://") || s.starts_with("https://"))
                    .unwrap_or(false);
                if !is_http {
                    if let Some(key) = attrs
                        .get("token")
                        .or_else(|| attrs.get("file-token"))
                        .or_else(|| attrs.get("src"))
                        .or_else(|| attrs.get("path"))
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                    {
                        if seen.insert(key.to_string()) {
                            out.push(key.to_string());
                        }
                    }
                }
            }
            collect_media_tokens_from_nodes(children, seen, out);
        }
    }
}

/// 提取飞书 XML 中需要下载的本地媒体 token（去重且跳过 HTTP(S) 外链）。
pub fn collect_media_tokens_from_xml(xml: &str) -> Vec<String> {
    let Ok(nodes) = parse_xml_fragment(xml) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    collect_media_tokens_from_nodes(&nodes, &mut seen, &mut out);
    out
}

fn try_download_lark_cover(doc_id: &str, assets_dir: &Path) -> Option<String> {
    let cover_prefix = assets_dir.join(format!("{doc_id}_cover"));
    let mut cov_cmd = Command::new("cmd");
    cov_cmd.arg("/C").arg("lark-cli").args([
        "docs",
        "+resource-download",
        "--as",
        "user",
        "--doc",
        doc_id,
        "--type",
        "cover",
        "--output",
        &cover_prefix.to_string_lossy(),
        "--overwrite",
    ]);
    #[cfg(windows)]
    cov_cmd.creation_flags(0x0800_0000);
    if let Ok(cov_out) = cov_cmd.output() {
        if cov_out.status.success() {
            for ext in ["", ".png", ".jpg", ".jpeg", ".webp"] {
                let cand = PathBuf::from(format!("{}{}", cover_prefix.display(), ext));
                if cand.exists() {
                    return Some(cand.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

/// 通过 `lark-cli docs +fetch` 拉取飞书云文档（带进度回调与并发媒体下载优化）。
pub fn fetch_document_from_lark_with_progress(
    url_or_token: &str,
    base_dir: &Path,
    on_progress: impl Fn(LarkImportProgress) + Send + Sync,
) -> Result<LarkFetchResult, DocError> {
    let target = url_or_token.trim();
    if target.is_empty() {
        return Err(DocError::Render("飞书文档链接或 token 不能为空".to_string()));
    }

    on_progress(LarkImportProgress {
        percent: 10,
        stage: "拉取云端文档".to_string(),
        detail: "正在连接飞书读取文档结构...".to_string(),
    });

    let assets_dir = base_dir.join("target/imports/assets");
    let _ = fs::create_dir_all(&assets_dir);

    let mut cmd = Command::new("cmd");
    cmd.arg("/C").arg("lark-cli").args([
        "docs",
        "+fetch",
        "--as",
        "user",
        "--doc",
        target,
        "--doc-format",
        "xml",
        "--detail",
        "simple",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let output = cmd
        .output()
        .map_err(|e| DocError::Render(format!("调用 lark-cli 失败: {e}")))?;
    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(DocError::Render(format!(
            "lark-cli 拉取飞书文档失败 (code={:?}): {} {}",
            output.status.code(),
            stderr_str.trim(),
            stdout_str.trim()
        )));
    }

    let json_slice = extract_json_object(&stdout_str).unwrap_or(stdout_str.as_ref());
    let parsed: Value = serde_json::from_str(json_slice).map_err(|e| {
        DocError::Render(format!(
            "解析 lark-cli 返回 JSON 失败: {e}; 原始输出: {stdout_str}"
        ))
    })?;

    if !parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err(DocError::Render(format!("飞书接口返回失败: {stdout_str}")));
    }

    let doc_node = &parsed["data"]["document"];
    let doc_id = doc_node["document_id"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let revision_id = doc_node["revision_id"].as_u64();
    let xml_content = doc_node["content"]
        .as_str()
        .ok_or_else(|| DocError::Render("飞书返回数据缺少 document.content".to_string()))?;

    let final_url = if target.starts_with("http://") || target.starts_with("https://") {
        target.to_string()
    } else if !doc_id.is_empty() {
        format!("https://feishu.cn/docx/{doc_id}")
    } else {
        target.to_string()
    };

    on_progress(LarkImportProgress {
        percent: 35,
        stage: "扫描媒体资源".to_string(),
        detail: "已获取正文 XML，正在扫描内嵌图片与封面资源...".to_string(),
    });

    let media_tokens = collect_media_tokens_from_xml(xml_content);
    let has_cover_task = !doc_id.is_empty();
    let total_tasks = media_tokens.len() + usize::from(has_cover_task);

    #[derive(Clone)]
    enum DownloadTask {
        Media(String),
        Cover(String),
    }

    let mut queue = VecDeque::with_capacity(total_tasks);
    for tok in media_tokens {
        queue.push_back(DownloadTask::Media(tok));
    }
    if has_cover_task {
        queue.push_back(DownloadTask::Cover(doc_id.clone()));
    }

    let media_map: Mutex<HashMap<String, String>> = Mutex::new(HashMap::new());
    let cover_path: Mutex<Option<String>> = Mutex::new(None);

    if total_tasks == 0 {
        on_progress(LarkImportProgress {
            percent: 85,
            stage: "解析文档结构".to_string(),
            detail: "无额外媒体资源，正在构建本地 JSON...".to_string(),
        });
    } else {
        let queue_mutex = Mutex::new(queue);
        let done_counter = AtomicUsize::new(0);
        let workers = total_tasks.min(6);

        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| loop {
                    let task = {
                        let mut q = queue_mutex.lock().unwrap();
                        q.pop_front()
                    };
                    let Some(task) = task else { break };

                    match task {
                        DownloadTask::Media(tok) => {
                            if let Some(local_path) = try_download_lark_media(&tok, &assets_dir) {
                                media_map.lock().unwrap().insert(tok, local_path);
                            }
                        }
                        DownloadTask::Cover(did) => {
                            if let Some(cp) = try_download_lark_cover(&did, &assets_dir) {
                                *cover_path.lock().unwrap() = Some(cp);
                            }
                        }
                    }

                    let done = done_counter.fetch_add(1, Ordering::Relaxed) + 1;
                    let pct = (40 + (done * 45) / total_tasks).min(85) as u8;
                    on_progress(LarkImportProgress {
                        percent: pct,
                        stage: "并发下载素材".to_string(),
                        detail: format!("正在并发下载图片与封面 ({done}/{total_tasks})..."),
                    });
                });
            }
        });
    }

    on_progress(LarkImportProgress {
        percent: 90,
        stage: "生成本地 JSON".to_string(),
        detail: "正在映射为本地结构化 Document JSON...".to_string(),
    });

    let resolved_map = media_map.into_inner().unwrap_or_default();
    let (mut doc, warnings) = lark_xml_to_document(
        xml_content,
        (!doc_id.is_empty()).then_some(doc_id.as_str()),
        Some(final_url.as_str()),
        |key| resolved_map.get(key).cloned(),
    )?;

    if let Some(cp) = cover_path.into_inner().unwrap_or(None) {
        doc.meta
            .custom
            .insert("cover_image".to_string(), Value::String(cp));
    }

    on_progress(LarkImportProgress {
        percent: 96,
        stage: "写入本地文件".to_string(),
        detail: "即将完成导入并打开编辑标签...".to_string(),
    });

    Ok(LarkFetchResult {
        document_id: doc_id,
        url: final_url,
        revision_id,
        doc,
        warnings,
    })
}

/// 通过 `lark-cli docs +fetch` 拉取飞书云文档（支持 URL 或 token）并解析为本地 `Document`。
pub fn fetch_document_from_lark(
    url_or_token: &str,
    base_dir: &Path,
) -> Result<LarkFetchResult, DocError> {
    fetch_document_from_lark_with_progress(url_or_token, base_dir, |_| {})
}

fn run_lark_json(args: &[&str], op_name: &str) -> Result<Value, DocError> {
    let mut cmd = Command::new("cmd");
    cmd.arg("/C").arg("lark-cli").args(args);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let output = cmd
        .output()
        .map_err(|e| DocError::Render(format!("调用 lark-cli {op_name} 失败: {e}")))?;
    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(DocError::Render(format!(
            "lark-cli {op_name} 失败 (code={:?}): {} {}",
            output.status.code(),
            stderr_str.trim(),
            stdout_str.trim()
        )));
    }
    let json_slice = extract_json_object(&stdout_str).unwrap_or(stdout_str.as_ref());
    let parsed: Value = serde_json::from_str(json_slice)
        .map_err(|e| DocError::Render(format!("解析 {op_name} 返回 JSON 失败: {e}")))?;
    if !parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err(DocError::Render(format!("{op_name} 接口返回失败: {stdout_str}")));
    }
    Ok(parsed)
}

/// 搜索飞书云文档 / 知识库（`lark-cli docs +search`）。
pub fn search_lark_docs(query: &str) -> Result<Vec<LarkSearchItem>, DocError> {
    let q = query.trim();
    if q.is_empty() {
        return Err(DocError::Render("搜索关键词不能为空".to_string()));
    }
    let parsed = run_lark_json(
        &["docs", "+search", "--as", "user", "--query", q, "--page-size", "15"],
        "docs +search",
    )?;
    let arr = parsed["data"]["res_units"]
        .as_array()
        .or_else(|| parsed["data"]["items"].as_array())
        .or_else(|| parsed["data"]["docs_entities"].as_array())
        .cloned()
        .unwrap_or_default();

    let mut items = Vec::new();
    for item in arr {
        let token = item["docs_token"]
            .as_str()
            .or_else(|| item["token"].as_str())
            .or_else(|| item["obj_token"].as_str())
            .or_else(|| item["document_id"].as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let title = item["title"]
            .as_str()
            .or_else(|| item["name"].as_str())
            .unwrap_or("未命名飞书文档")
            .trim()
            .to_string();
        let doc_type = item["docs_type"]
            .as_str()
            .or_else(|| item["obj_type"].as_str())
            .or_else(|| item["type"].as_str())
            .unwrap_or("docx")
            .to_string();
        let url = item["url"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("https://feishu.cn/docx/{token}"));
        if !token.is_empty() || !url.is_empty() {
            items.push(LarkSearchItem {
                doc_token: token,
                title,
                doc_type,
                url,
            });
        }
    }
    Ok(items)
}

/// 查询飞书文档云端历史版本列表（`lark-cli docs +history-list`）。
pub fn list_lark_history(doc_or_url: &str) -> Result<Vec<LarkHistoryEntry>, DocError> {
    let target = doc_or_url.trim();
    if target.is_empty() {
        return Err(DocError::Render("未绑定飞书文档".to_string()));
    }
    let parsed = run_lark_json(
        &[
            "docs",
            "+history-list",
            "--as",
            "user",
            "--doc",
            target,
            "--page-size",
            "20",
        ],
        "docs +history-list",
    )?;
    let arr = parsed["data"]["entries"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    let entries = arr
        .into_iter()
        .filter_map(|e| {
            let h_id = e["history_version_id"]
                .as_str()
                .map(str::to_string)
                .or_else(|| e["history_version_id"].as_u64().map(|n| n.to_string()))?;
            Some(LarkHistoryEntry {
                history_version_id: h_id,
                revision_id: e["revision_id"].as_u64().unwrap_or(0),
                edit_time: e["edit_time"].as_str().unwrap_or("").to_string(),
                name: e["name"].as_str().unwrap_or("").to_string(),
                description: e["description"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect();
    Ok(entries)
}

/// 回滚飞书云文档到指定历史版本（`lark-cli docs +history-revert`）。
pub fn revert_lark_history(doc_or_url: &str, history_version_id: &str) -> Result<Value, DocError> {
    let target = doc_or_url.trim();
    let ver = history_version_id.trim();
    if target.is_empty() || ver.is_empty() {
        return Err(DocError::Render("缺少飞书文档或目标历史版本号".to_string()));
    }
    let parsed = run_lark_json(
        &[
            "docs",
            "+history-revert",
            "--as",
            "user",
            "--doc",
            target,
            "--history-version-id",
            ver,
        ],
        "docs +history-revert",
    )?;
    Ok(parsed["data"].clone())
}

// ==================== 通用安全校验、临时文件与参数构建 ====================

const VALID_DRIVE_TYPES: &[&str] = &[
    "doc", "docx", "sheet", "file", "mindnote", "slides", "bitable", "base", "wiki", "folder",
    "apps", "minutes",
];
const VALID_COMMENT_TYPES: &[&str] = &[
    "doc", "docx", "sheet", "file", "slides", "bitable", "base", "apps", "wiki",
];
const VALID_ADD_COMMENT_TYPES: &[&str] = &["doc", "docx", "file", "sheet", "slides", "bitable", "base"];
const VALID_MEDIA_PARENT_TYPES: &[&str] = &["docx_image", "docx_file", "whiteboard", "mindnote_image"];

struct TempWorkDir(PathBuf);

impl TempWorkDir {
    fn new(prefix: &str) -> Result<Self, DocError> {
        static COUNTER: AtomicUsize = AtomicUsize::new(1);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("json2docx_{prefix}_{pid}_{seq}_{ts}"));
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write_file(&self, filename: &str, content: &str) -> Result<String, DocError> {
        let target = self.0.join(filename);
        fs::write(&target, content)?;
        Ok(format!("@./{filename}"))
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn contains_cmd_metachars(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c, '\0' | '\r' | '\n' | '&' | '|' | '^' | '<' | '>' | '%' | '!' | '"'))
}

fn ensure_non_empty<'a>(val: &'a str, label: &str) -> Result<&'a str, DocError> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Err(DocError::Render(format!("{label} 不能为空")));
    }
    if trimmed.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
        return Err(DocError::Render(format!("{label} 包含非法换行或控制字符")));
    }
    Ok(trimmed)
}

fn ensure_safe_shell_arg<'a>(val: &'a str, label: &str) -> Result<&'a str, DocError> {
    let trimmed = ensure_non_empty(val, label)?;
    if contains_cmd_metachars(trimmed) {
        return Err(DocError::Render(format!(
            "{label} 包含不安全的命令元字符，已拦截"
        )));
    }
    Ok(trimmed)
}

fn is_http_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

fn ensure_safe_token_or_url<'a>(val: &'a str, label: &str) -> Result<&'a str, DocError> {
    let trimmed = ensure_non_empty(val, label)?;
    if is_http_url(trimmed) {
        if trimmed.contains("..") {
            // 仅拦截带路径穿越段的 URL，常规 URL 允许出现查询参数
            if trimmed.contains("/../") || trimmed.ends_with("/..") {
                return Err(DocError::Render(format!("{label} 包含非法路径穿越段")));
            }
        }
        if contains_cmd_metachars(trimmed) {
            return Err(DocError::Render(format!("{label} 包含不安全字符")));
        }
        return Ok(trimmed);
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
    {
        return Err(DocError::Render(format!("{label} 格式非法（仅允许字母、数字、_ - : .）")));
    }
    if trimmed.contains("..") {
        return Err(DocError::Render(format!("{label} 不允许包含 '..'")));
    }
    Ok(trimmed)
}

fn ensure_safe_local_path(path: &Path, label: &str) -> Result<String, DocError> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() {
        return Err(DocError::Render(format!("{label} 不能为空")));
    }
    if contains_cmd_metachars(&raw) {
        return Err(DocError::Render(format!("{label} 包含不安全字符")));
    }
    for comp in path.components() {
        if matches!(comp, std::path::Component::ParentDir) {
            return Err(DocError::Render(format!("{label} 不允许包含 '..' 路径穿越")));
        }
    }
    Ok(raw.into_owned())
}

fn ensure_safe_enum<'a>(val: &'a str, allowed: &[&str], label: &str) -> Result<&'a str, DocError> {
    let trimmed = val.trim();
    if allowed.contains(&trimmed) {
        Ok(trimmed)
    } else {
        Err(DocError::Render(format!(
            "{label} 取值无效: '{trimmed}'，允许值: {}",
            allowed.join(" | ")
        )))
    }
}

fn ensure_page_size(page_size: u32, min: u32, max: u32, label: &str) -> Result<u32, DocError> {
    if page_size < min || page_size > max {
        return Err(DocError::Render(format!(
            "{label} 超出范围（{min}..={max}），当前值: {page_size}"
        )));
    }
    Ok(page_size)
}

fn push_target_args(
    args: &mut Vec<String>,
    token_or_url: &str,
    doc_type: Option<&str>,
    allowed_types: &[&str],
) -> Result<(), DocError> {
    let target = ensure_safe_token_or_url(token_or_url, "文档 URL 或 token")?;
    if is_http_url(target) {
        args.push("--url".into());
        args.push(target.into());
        if let Some(t) = doc_type.map(str::trim).filter(|s| !s.is_empty()) {
            let safe_t = ensure_safe_enum(t, allowed_types, "doc_type")?;
            args.push("--type".into());
            args.push(safe_t.into());
        }
    } else {
        let t = doc_type
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DocError::Render("使用裸 token 时必须提供 doc_type".to_string()))?;
        let safe_t = ensure_safe_enum(t, allowed_types, "doc_type")?;
        args.push("--token".into());
        args.push(target.into());
        args.push("--type".into());
        args.push(safe_t.into());
    }
    Ok(())
}

fn run_lark_json_in_dir(
    args: &[String],
    work_dir: Option<&Path>,
    op_name: &str,
) -> Result<Value, DocError> {
    let mut cmd = Command::new("cmd");
    cmd.arg("/C").arg("lark-cli").args(args);
    if let Some(dir) = work_dir {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let output = cmd
        .output()
        .map_err(|e| DocError::Render(format!("调用 lark-cli {op_name} 失败: {e}")))?;
    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(DocError::Render(format!(
            "lark-cli {op_name} 失败 (code={:?}): {} {}",
            output.status.code(),
            stderr_str.trim(),
            stdout_str.trim()
        )));
    }
    let json_slice = extract_json_object(&stdout_str).unwrap_or(stdout_str.as_ref());
    let parsed: Value = serde_json::from_str(json_slice)
        .map_err(|e| DocError::Render(format!("解析 {op_name} 返回 JSON 失败: {e}")))?;
    if !parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err(DocError::Render(format!("{op_name} 接口返回失败: {stdout_str}")));
    }
    Ok(parsed)
}

fn extract_data_payload(parsed: &Value) -> Value {
    parsed.get("data").cloned().unwrap_or_else(|| parsed.clone())
}

// ==================== 新增数据结构 ====================

/// `docs +update` 支持的更新命令类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LarkUpdateCommand {
    StrReplace,
    BlockDelete,
    BlockInsertAfter,
    BlockCopyInsertAfter,
    BlockReplace,
    BlockMoveAfter,
    Overwrite,
    Append,
}

impl LarkUpdateCommand {
    pub fn as_cli_str(self) -> &'static str {
        match self {
            Self::StrReplace => "str_replace",
            Self::BlockDelete => "block_delete",
            Self::BlockInsertAfter => "block_insert_after",
            Self::BlockCopyInsertAfter => "block_copy_insert_after",
            Self::BlockReplace => "block_replace",
            Self::BlockMoveAfter => "block_move_after",
            Self::Overwrite => "overwrite",
            Self::Append => "append",
        }
    }
}

/// `docs +update` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkUpdateRequest {
    pub doc: String,
    pub command: LarkUpdateCommand,
    #[serde(default)]
    pub doc_format: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub pattern: Option<String>,
    #[serde(default)]
    pub block_id: Option<String>,
    #[serde(default)]
    pub start_block_id: Option<String>,
    #[serde(default)]
    pub end_block_id: Option<String>,
    #[serde(default)]
    pub src_block_ids: Vec<String>,
    #[serde(default)]
    pub revision_id: Option<i64>,
    #[serde(default)]
    pub dry_run: bool,
}

/// `docs +history-revert-status` 返回状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkHistoryRevertStatus {
    pub task_id: String,
    pub status: String,
    pub raw: Value,
}

/// `docs +media-insert` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkMediaInsertRequest {
    pub doc: String,
    pub file: PathBuf,
    #[serde(default)]
    pub media_type: Option<String>,
    #[serde(default)]
    pub align: Option<String>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub file_view: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub dry_run: bool,
}

/// `docs +media-upload` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkMediaUploadRequest {
    pub doc_id: String,
    pub parent_node: String,
    pub parent_type: String,
    pub file: PathBuf,
    #[serde(default)]
    pub dry_run: bool,
}

/// `docs +script` 请求参数（支持 `parse` / `init-draft`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkScriptRequest {
    pub command: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub doc: Option<String>,
    #[serde(default)]
    pub presentation_decision: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

/// `docs +whiteboard-update` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkWhiteboardUpdateRequest {
    pub whiteboard_token: String,
    pub input_format: String,
    pub source: String,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub idempotent_token: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

/// `drive +copy` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkCopyRequest {
    pub token_or_url: String,
    #[serde(default)]
    pub doc_type: Option<String>,
    #[serde(default)]
    pub folder_token: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub extra: Vec<(String, String)>,
    #[serde(default)]
    pub dry_run: bool,
}

/// `drive +copy` 返回结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkCopyResult {
    pub token: String,
    pub url: String,
    pub name: String,
    pub raw: Value,
}

/// `drive +update-title` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkUpdateTitleRequest {
    pub token_or_url: String,
    #[serde(default)]
    pub doc_type: Option<String>,
    pub title: String,
    #[serde(default)]
    pub on_extension_mismatch: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

/// 飞书评论内容元素（`reply_elements`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LarkReplyElement {
    Text {
        text: String,
    },
    MentionUser {
        open_id: String,
    },
    Link {
        href: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

/// `drive +list-comments` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkListCommentsRequest {
    pub token_or_url: String,
    #[serde(default)]
    pub doc_type: Option<String>,
    #[serde(default)]
    pub comment_scope: Option<String>,
    #[serde(default)]
    pub solved_status: Option<String>,
    #[serde(default)]
    pub page_size: Option<u32>,
    #[serde(default)]
    pub page_token: Option<String>,
    #[serde(default)]
    pub need_reaction: bool,
    #[serde(default)]
    pub need_relation: bool,
}

/// `drive +list-comments` 归一化条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkCommentEntry {
    pub comment_id: String,
    pub is_solved: bool,
    pub is_whole: bool,
    pub user_id: String,
    pub content_preview: String,
    pub raw: Value,
}

/// `drive +add-comment` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkAddCommentRequest {
    pub doc: String,
    #[serde(default)]
    pub doc_type: Option<String>,
    #[serde(default)]
    pub block_id: Option<String>,
    #[serde(default)]
    pub full_comment: bool,
    pub elements: Vec<LarkReplyElement>,
    #[serde(default)]
    pub dry_run: bool,
}

/// `drive +add-reply` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkAddReplyRequest {
    pub token_or_url: String,
    #[serde(default)]
    pub doc_type: Option<String>,
    pub comment_id: String,
    pub elements: Vec<LarkReplyElement>,
    #[serde(default)]
    pub dry_run: bool,
}

/// `drive +update-reply` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkUpdateReplyRequest {
    pub token_or_url: String,
    #[serde(default)]
    pub doc_type: Option<String>,
    pub comment_id: String,
    pub reply_id: String,
    pub elements: Vec<LarkReplyElement>,
    #[serde(default)]
    pub dry_run: bool,
}

/// `drive +react-reply` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkReactReplyRequest {
    pub token_or_url: String,
    #[serde(default)]
    pub doc_type: Option<String>,
    pub reply_id: String,
    pub action: String,
    pub emoji: String,
    #[serde(default)]
    pub dry_run: bool,
}

/// `wiki +space-list` 归一化条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkWikiSpace {
    pub space_id: String,
    pub name: String,
    pub description: String,
    pub space_type: String,
    pub visibility: String,
}

/// `wiki +node-list` 请求参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkWikiNodeListRequest {
    pub space_id: String,
    #[serde(default)]
    pub parent_node_token: Option<String>,
    #[serde(default)]
    pub page_size: Option<u32>,
    #[serde(default)]
    pub page_token: Option<String>,
    #[serde(default)]
    pub page_all: bool,
}

/// `wiki +node-list` / `+node-get` 归一化节点。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkWikiNode {
    pub space_id: String,
    pub node_token: String,
    pub obj_token: String,
    pub obj_type: String,
    pub title: String,
    pub parent_node_token: String,
    pub has_child: bool,
}

// ==================== 参数构造器（便于纯单元测试，不触发网络） ====================

fn validate_reply_elements(elements: &[LarkReplyElement]) -> Result<String, DocError> {
    if elements.is_empty() {
        return Err(DocError::Render("评论/回复内容 elements 不能为空".to_string()));
    }
    for el in elements {
        match el {
            LarkReplyElement::Text { text } => {
                if text.trim().is_empty() {
                    return Err(DocError::Render("文本评论元素不能为空".to_string()));
                }
            }
            LarkReplyElement::MentionUser { open_id } => {
                ensure_safe_token_or_url(open_id, "mention_user.open_id")?;
            }
            LarkReplyElement::Link { href, .. } => {
                let trimmed = ensure_non_empty(href, "link.href")?;
                if !is_http_url(trimmed) {
                    return Err(DocError::Render("link.href 必须以 http:// 或 https:// 开头".to_string()));
                }
            }
        }
    }
    serde_json::to_string(elements)
        .map_err(|e| DocError::Render(format!("序列化评论 elements 失败: {e}")))
}

fn build_docs_update_args(
    req: &LarkUpdateRequest,
    content_arg: Option<&str>,
) -> Result<Vec<String>, DocError> {
    let doc = ensure_safe_token_or_url(&req.doc, "doc")?;
    let format = ensure_safe_enum(
        req.doc_format.as_deref().unwrap_or("xml"),
        &["xml", "markdown"],
        "doc_format",
    )?;
    let has_block_id = req
        .block_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_start = req
        .start_block_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_end = req
        .end_block_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if has_start != has_end {
        return Err(DocError::Render(
            "start_block_id 与 end_block_id 必须成对提供".to_string(),
        ));
    }
    if has_block_id && has_start {
        return Err(DocError::Render(
            "block_id 与 start_block_id/end_block_id 不能同时使用".to_string(),
        ));
    }

    let mut args = vec![
        "docs".into(),
        "+update".into(),
        "--as".into(),
        "user".into(),
        "--doc".into(),
        doc.into(),
        "--command".into(),
        req.command.as_cli_str().into(),
        "--doc-format".into(),
        format.into(),
    ];

    match req.command {
        LarkUpdateCommand::StrReplace => {
            let pat = ensure_safe_shell_arg(req.pattern.as_deref().unwrap_or(""), "pattern")?;
            args.push("--pattern".into());
            args.push(pat.into());
            if let Some(c) = content_arg {
                args.push("--content".into());
                args.push(c.into());
            }
        }
        LarkUpdateCommand::BlockDelete => {
            if !has_block_id && !has_start {
                return Err(DocError::Render(
                    "block_delete 必须提供 block_id 或 start_block_id/end_block_id".to_string(),
                ));
            }
        }
        LarkUpdateCommand::BlockInsertAfter => {
            if !has_block_id {
                return Err(DocError::Render("block_insert_after 必须提供 block_id".to_string()));
            }
            let c = content_arg
                .ok_or_else(|| DocError::Render("block_insert_after 必须提供 content".to_string()))?;
            args.push("--content".into());
            args.push(c.into());
        }
        LarkUpdateCommand::BlockReplace => {
            if !has_block_id && !has_start {
                return Err(DocError::Render(
                    "block_replace 必须提供 block_id 或 start_block_id/end_block_id".to_string(),
                ));
            }
            let c = content_arg
                .ok_or_else(|| DocError::Render("block_replace 必须提供 content".to_string()))?;
            args.push("--content".into());
            args.push(c.into());
        }
        LarkUpdateCommand::BlockCopyInsertAfter | LarkUpdateCommand::BlockMoveAfter => {
            if !has_block_id {
                return Err(DocError::Render(format!(
                    "{} 必须提供 block_id",
                    req.command.as_cli_str()
                )));
            }
            if req.src_block_ids.is_empty() {
                return Err(DocError::Render(format!(
                    "{} 必须提供 src_block_ids",
                    req.command.as_cli_str()
                )));
            }
            let mut safe_ids = Vec::with_capacity(req.src_block_ids.len());
            for id in &req.src_block_ids {
                safe_ids.push(ensure_safe_token_or_url(id, "src_block_id")?.to_string());
            }
            args.push("--src-block-ids".into());
            args.push(safe_ids.join(","));
        }
        LarkUpdateCommand::Overwrite | LarkUpdateCommand::Append => {
            let c = content_arg.ok_or_else(|| {
                DocError::Render(format!("{} 必须提供 content", req.command.as_cli_str()))
            })?;
            args.push("--content".into());
            args.push(c.into());
        }
    }

    if let Some(bid) = req.block_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        for part in bid.split(',') {
            let clean = ensure_safe_token_or_url(part.trim(), "block_id")?;
            let _ = clean;
        }
        args.push("--block-id".into());
        args.push(bid.into());
    }
    if let (Some(s), Some(e)) = (
        req.start_block_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        req.end_block_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        args.push("--start-block-id".into());
        args.push(ensure_safe_token_or_url(s, "start_block_id")?.into());
        args.push("--end-block-id".into());
        args.push(ensure_safe_token_or_url(e, "end_block_id")?.into());
    }
    if let Some(rev) = req.revision_id {
        args.push("--revision-id".into());
        args.push(rev.to_string());
    }
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_history_revert_status_args(doc_or_url: &str, task_id: &str) -> Result<Vec<String>, DocError> {
    let doc = ensure_safe_token_or_url(doc_or_url, "doc")?;
    let tid = ensure_safe_token_or_url(task_id, "task_id")?;
    Ok(vec![
        "docs".into(),
        "+history-revert-status".into(),
        "--as".into(),
        "user".into(),
        "--doc".into(),
        doc.into(),
        "--task-id".into(),
        tid.into(),
    ])
}

fn build_media_insert_args(req: &LarkMediaInsertRequest) -> Result<Vec<String>, DocError> {
    let doc = ensure_safe_token_or_url(&req.doc, "doc")?;
    let file = ensure_safe_local_path(&req.file, "file")?;
    let media_type = ensure_safe_enum(
        req.media_type.as_deref().unwrap_or("image"),
        &["image", "file"],
        "media_type",
    )?;
    let mut args = vec![
        "docs".into(),
        "+media-insert".into(),
        "--as".into(),
        "user".into(),
        "--doc".into(),
        doc.into(),
        "--file".into(),
        file,
        "--type".into(),
        media_type.into(),
    ];
    if let Some(align) = req.align.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--align".into());
        args.push(ensure_safe_enum(align, &["left", "center", "right"], "align")?.into());
    }
    if let Some(cap) = req.caption.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--caption".into());
        args.push(ensure_safe_shell_arg(cap, "caption")?.into());
    }
    if let Some(fv) = req.file_view.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--file-view".into());
        args.push(ensure_safe_enum(fv, &["card", "preview", "inline"], "file_view")?.into());
    }
    if let Some(w) = req.width {
        if w == 0 {
            return Err(DocError::Render("width 必须大于 0".to_string()));
        }
        args.push("--width".into());
        args.push(w.to_string());
    }
    if let Some(h) = req.height {
        if h == 0 {
            return Err(DocError::Render("height 必须大于 0".to_string()));
        }
        args.push("--height".into());
        args.push(h.to_string());
    }
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_media_upload_args(req: &LarkMediaUploadRequest) -> Result<Vec<String>, DocError> {
    let doc_id = ensure_safe_token_or_url(&req.doc_id, "doc_id")?;
    let parent_node = ensure_safe_token_or_url(&req.parent_node, "parent_node")?;
    let parent_type = ensure_safe_enum(&req.parent_type, VALID_MEDIA_PARENT_TYPES, "parent_type")?;
    let file = ensure_safe_local_path(&req.file, "file")?;
    let mut args = vec![
        "docs".into(),
        "+media-upload".into(),
        "--as".into(),
        "user".into(),
        "--doc-id".into(),
        doc_id.into(),
        "--parent-node".into(),
        parent_node.into(),
        "--parent-type".into(),
        parent_type.into(),
        "--file".into(),
        file,
    ];
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_media_preview_args(
    token: &str,
    output: &Path,
    overwrite: bool,
) -> Result<Vec<String>, DocError> {
    let tok = ensure_safe_token_or_url(token, "token")?;
    let out = ensure_safe_local_path(output, "output")?;
    let mut args = vec![
        "docs".into(),
        "+media-preview".into(),
        "--as".into(),
        "user".into(),
        "--token".into(),
        tok.into(),
        "--output".into(),
        out,
    ];
    if overwrite {
        args.push("--overwrite".into());
    }
    Ok(args)
}

fn build_media_download_args(
    token: &str,
    output: &Path,
    media_type: &str,
    overwrite: bool,
) -> Result<Vec<String>, DocError> {
    let tok = ensure_safe_token_or_url(token, "token")?;
    let out = ensure_safe_local_path(output, "output")?;
    let mt = ensure_safe_enum(media_type, &["media", "whiteboard"], "type")?;
    let mut args = vec![
        "docs".into(),
        "+media-download".into(),
        "--as".into(),
        "user".into(),
        "--token".into(),
        tok.into(),
        "--type".into(),
        mt.into(),
        "--output".into(),
        out,
    ];
    if overwrite {
        args.push("--overwrite".into());
    }
    Ok(args)
}

fn build_resource_download_cover_args(
    doc_or_url: &str,
    output: &Path,
    overwrite: bool,
) -> Result<Vec<String>, DocError> {
    let doc = ensure_safe_token_or_url(doc_or_url, "doc")?;
    let out = ensure_safe_local_path(output, "output")?;
    let mut args = vec![
        "docs".into(),
        "+resource-download".into(),
        "--as".into(),
        "user".into(),
        "--doc".into(),
        doc.into(),
        "--type".into(),
        "cover".into(),
        "--output".into(),
        out,
    ];
    if overwrite {
        args.push("--overwrite".into());
    }
    Ok(args)
}

fn build_script_args(
    req: &LarkScriptRequest,
    content_arg: Option<&str>,
    pd_arg: Option<&str>,
) -> Result<Vec<String>, DocError> {
    let command = ensure_safe_enum(&req.command, &["init-draft", "parse"], "command")?;
    let mut args = vec![
        "docs".into(),
        "+script".into(),
        "--as".into(),
        "user".into(),
        "--command".into(),
        command.into(),
    ];
    match command {
        "parse" => {
            let has_doc = req.doc.as_deref().map(str::trim).is_some_and(|s| !s.is_empty());
            if has_doc && content_arg.is_some() {
                return Err(DocError::Render(
                    "docs +script parse 中 doc 与 content 互斥".to_string(),
                ));
            }
            if let Some(doc) = req.doc.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                args.push("--doc".into());
                args.push(ensure_safe_token_or_url(doc, "doc")?.into());
            } else if let Some(c) = content_arg {
                args.push("--content".into());
                args.push(c.into());
            } else {
                return Err(DocError::Render(
                    "docs +script parse 必须提供 doc 或 content".to_string(),
                ));
            }
        }
        "init-draft" => {
            let pd = pd_arg.ok_or_else(|| {
                DocError::Render("docs +script init-draft 必须提供 presentation_decision".to_string())
            })?;
            args.push("--presentation-decision".into());
            args.push(pd.into());
        }
        _ => {}
    }
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_whiteboard_update_args(
    req: &LarkWhiteboardUpdateRequest,
    source_arg: &str,
) -> Result<Vec<String>, DocError> {
    let token = ensure_safe_token_or_url(&req.whiteboard_token, "whiteboard_token")?;
    let fmt = ensure_safe_enum(&req.input_format, &["raw", "plantuml", "mermaid", "svg"], "input_format")?;
    let mut args = vec![
        "docs".into(),
        "+whiteboard-update".into(),
        "--as".into(),
        "user".into(),
        "--whiteboard-token".into(),
        token.into(),
        "--input_format".into(),
        fmt.into(),
        "--source".into(),
        source_arg.into(),
    ];
    if let Some(idem) = req
        .idempotent_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let safe = ensure_safe_token_or_url(idem, "idempotent_token")?;
        if safe.len() < 10 {
            return Err(DocError::Render("idempotent_token 长度至少为 10 个字符".to_string()));
        }
        args.push("--idempotent-token".into());
        args.push(safe.into());
    }
    if req.overwrite {
        args.push("--overwrite".into());
    }
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_drive_copy_args(req: &LarkCopyRequest) -> Result<Vec<String>, DocError> {
    let mut args = vec!["drive".into(), "+copy".into(), "--as".into(), "user".into()];
    push_target_args(
        &mut args,
        &req.token_or_url,
        req.doc_type.as_deref(),
        VALID_DRIVE_TYPES,
    )?;
    if let Some(folder) = req
        .folder_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--folder-token".into());
        args.push(ensure_safe_token_or_url(folder, "folder_token")?.into());
    }
    if let Some(name) = req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if name.len() > 256 {
            return Err(DocError::Render("副本名称长度不能超过 256 字节".to_string()));
        }
        args.push("--name".into());
        args.push(ensure_safe_shell_arg(name, "name")?.into());
    }
    for (k, v) in &req.extra {
        let sk = ensure_safe_token_or_url(k, "extra.key")?;
        let sv = ensure_safe_shell_arg(v, "extra.value")?;
        args.push("--extra".into());
        args.push(format!("{sk}={sv}"));
    }
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_update_title_args(req: &LarkUpdateTitleRequest) -> Result<Vec<String>, DocError> {
    let title = ensure_safe_shell_arg(&req.title, "title")?;
    let mut args = vec![
        "drive".into(),
        "+update-title".into(),
        "--as".into(),
        "user".into(),
        "--title".into(),
        title.into(),
    ];
    push_target_args(
        &mut args,
        &req.token_or_url,
        req.doc_type.as_deref(),
        VALID_DRIVE_TYPES,
    )?;
    if let Some(oem) = req
        .on_extension_mismatch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--on-extension-mismatch".into());
        args.push(ensure_safe_enum(oem, &["keep", "allow"], "on_extension_mismatch")?.into());
    }
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_list_comments_args(req: &LarkListCommentsRequest) -> Result<Vec<String>, DocError> {
    let mut args = vec![
        "drive".into(),
        "+list-comments".into(),
        "--as".into(),
        "user".into(),
    ];
    push_target_args(
        &mut args,
        &req.token_or_url,
        req.doc_type.as_deref(),
        VALID_COMMENT_TYPES,
    )?;
    if let Some(scope) = req
        .comment_scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--comment-scope".into());
        args.push(ensure_safe_enum(scope, &["all", "whole", "partial"], "comment_scope")?.into());
    }
    if let Some(solved) = req
        .solved_status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--solved-status".into());
        args.push(ensure_safe_enum(solved, &["false", "true", "all"], "solved_status")?.into());
    }
    if let Some(ps) = req.page_size {
        args.push("--page-size".into());
        args.push(ensure_page_size(ps, 1, 100, "page_size")?.to_string());
    }
    if let Some(pt) = req
        .page_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--page-token".into());
        args.push(ensure_safe_token_or_url(pt, "page_token")?.into());
    }
    if req.need_reaction {
        args.push("--need-reaction".into());
    }
    if req.need_relation {
        args.push("--need-relation".into());
    }
    Ok(args)
}

fn build_add_comment_args(
    req: &LarkAddCommentRequest,
    content_arg: &str,
) -> Result<Vec<String>, DocError> {
    let doc = ensure_safe_token_or_url(&req.doc, "doc")?;
    let mut args = vec![
        "drive".into(),
        "+add-comment".into(),
        "--as".into(),
        "user".into(),
        "--doc".into(),
        doc.into(),
        "--content".into(),
        content_arg.into(),
    ];
    if let Some(t) = req.doc_type.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--type".into());
        args.push(ensure_safe_enum(t, VALID_ADD_COMMENT_TYPES, "doc_type")?.into());
    } else if !is_http_url(doc) {
        return Err(DocError::Render(
            "drive +add-comment 使用裸 token 时必须提供 doc_type".to_string(),
        ));
    }
    if let Some(bid) = req.block_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--block-id".into());
        args.push(ensure_safe_token_or_url(bid, "block_id")?.into());
    }
    if req.full_comment {
        args.push("--full-comment".into());
    }
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_add_reply_args(
    req: &LarkAddReplyRequest,
    content_arg: &str,
) -> Result<Vec<String>, DocError> {
    let cid = ensure_safe_token_or_url(&req.comment_id, "comment_id")?;
    let mut args = vec![
        "drive".into(),
        "+add-reply".into(),
        "--as".into(),
        "user".into(),
        "--comment-id".into(),
        cid.into(),
        "--content".into(),
        content_arg.into(),
    ];
    push_target_args(
        &mut args,
        &req.token_or_url,
        req.doc_type.as_deref(),
        VALID_COMMENT_TYPES,
    )?;
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_comment_state_args(
    subcommand: &str,
    token_or_url: &str,
    doc_type: Option<&str>,
    comment_id: &str,
) -> Result<Vec<String>, DocError> {
    let cid = ensure_safe_token_or_url(comment_id, "comment_id")?;
    let mut args = vec![
        "drive".into(),
        subcommand.into(),
        "--as".into(),
        "user".into(),
        "--comment-id".into(),
        cid.into(),
    ];
    push_target_args(&mut args, token_or_url, doc_type, VALID_COMMENT_TYPES)?;
    Ok(args)
}

fn build_update_reply_args(
    req: &LarkUpdateReplyRequest,
    content_arg: &str,
) -> Result<Vec<String>, DocError> {
    let cid = ensure_safe_token_or_url(&req.comment_id, "comment_id")?;
    let rid = ensure_safe_token_or_url(&req.reply_id, "reply_id")?;
    let mut args = vec![
        "drive".into(),
        "+update-reply".into(),
        "--as".into(),
        "user".into(),
        "--comment-id".into(),
        cid.into(),
        "--reply-id".into(),
        rid.into(),
        "--content".into(),
        content_arg.into(),
    ];
    push_target_args(
        &mut args,
        &req.token_or_url,
        req.doc_type.as_deref(),
        VALID_COMMENT_TYPES,
    )?;
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_react_reply_args(req: &LarkReactReplyRequest) -> Result<Vec<String>, DocError> {
    let rid = ensure_safe_token_or_url(&req.reply_id, "reply_id")?;
    let action = ensure_safe_enum(&req.action, &["add", "delete"], "action")?;
    let emoji = ensure_non_empty(&req.emoji, "emoji")?;
    if !emoji
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(DocError::Render(
            "emoji 仅允许大写字母、数字和下划线（如 THUMBSUP、HEART、DONE）".to_string(),
        ));
    }
    let mut args = vec![
        "drive".into(),
        "+react-reply".into(),
        "--as".into(),
        "user".into(),
        "--reply-id".into(),
        rid.into(),
        "--action".into(),
        action.into(),
        "--emoji".into(),
        emoji.into(),
    ];
    push_target_args(
        &mut args,
        &req.token_or_url,
        req.doc_type.as_deref(),
        VALID_COMMENT_TYPES,
    )?;
    if req.dry_run {
        args.push("--dry-run".into());
    }
    Ok(args)
}

fn build_permission_get_setting_args(
    token_or_url: &str,
    doc_type: Option<&str>,
) -> Result<Vec<String>, DocError> {
    let target = ensure_safe_token_or_url(token_or_url, "token")?;
    let mut args = vec![
        "drive".into(),
        "+permission-get-setting".into(),
        "--as".into(),
        "user".into(),
        "--token".into(),
        target.into(),
    ];
    if let Some(t) = doc_type.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--type".into());
        args.push(ensure_safe_enum(t, VALID_DRIVE_TYPES, "doc_type")?.into());
    } else if !is_http_url(target) {
        return Err(DocError::Render(
            "drive +permission-get-setting 使用裸 token 时必须提供 doc_type".to_string(),
        ));
    }
    Ok(args)
}

fn build_wiki_space_list_args(
    page_size: u32,
    page_token: Option<&str>,
    page_all: bool,
) -> Result<Vec<String>, DocError> {
    let ps = ensure_page_size(page_size, 1, 50, "page_size")?;
    let mut args = vec![
        "wiki".into(),
        "+space-list".into(),
        "--as".into(),
        "user".into(),
        "--page-size".into(),
        ps.to_string(),
    ];
    if let Some(pt) = page_token.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--page-token".into());
        args.push(ensure_safe_token_or_url(pt, "page_token")?.into());
    } else if page_all {
        args.push("--page-all".into());
    }
    Ok(args)
}

fn build_wiki_node_list_args(req: &LarkWikiNodeListRequest) -> Result<Vec<String>, DocError> {
    let space_id = ensure_safe_token_or_url(&req.space_id, "space_id")?;
    let mut args = vec![
        "wiki".into(),
        "+node-list".into(),
        "--as".into(),
        "user".into(),
        "--space-id".into(),
        space_id.into(),
    ];
    if let Some(parent) = req
        .parent_node_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--parent-node-token".into());
        args.push(ensure_safe_token_or_url(parent, "parent_node_token")?.into());
    }
    if let Some(ps) = req.page_size {
        args.push("--page-size".into());
        args.push(ensure_page_size(ps, 1, 50, "page_size")?.to_string());
    }
    if let Some(pt) = req
        .page_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--page-token".into());
        args.push(ensure_safe_token_or_url(pt, "page_token")?.into());
    } else if req.page_all {
        args.push("--page-all".into());
    }
    Ok(args)
}

fn build_wiki_node_get_args(
    node_token_or_url: &str,
    space_id: Option<&str>,
) -> Result<Vec<String>, DocError> {
    let node = ensure_safe_token_or_url(node_token_or_url, "node_token")?;
    let mut args = vec![
        "wiki".into(),
        "+node-get".into(),
        "--as".into(),
        "user".into(),
        "--node-token".into(),
        node.into(),
    ];
    if let Some(sid) = space_id.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--space-id".into());
        args.push(ensure_safe_token_or_url(sid, "space_id")?.into());
    }
    Ok(args)
}

// ==================== 响应解析辅助（便于单元测试） ====================

fn parse_comment_entries(data: &Value) -> Vec<LarkCommentEntry> {
    let arr = data["items"]
        .as_array()
        .or_else(|| data["comments"].as_array())
        .cloned()
        .unwrap_or_default();
    arr.into_iter()
        .filter_map(|item| {
            let cid = item["comment_id"]
                .as_str()
                .map(str::to_string)
                .or_else(|| item["comment_id"].as_u64().map(|n| n.to_string()))?;
            let preview = item["reply_list"]["replies"]
                .as_array()
                .and_then(|rs| rs.first())
                .and_then(|r| r["content"]["elements"].as_array())
                .map(|els| {
                    els.iter()
                        .filter_map(|e| e["text_run"]["content"].as_str().or_else(|| e["text"].as_str()))
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default();
            Some(LarkCommentEntry {
                comment_id: cid,
                is_solved: item["is_solved"].as_bool().unwrap_or(false),
                is_whole: item["is_whole"].as_bool().unwrap_or(false),
                user_id: item["user_id"].as_str().unwrap_or("").to_string(),
                content_preview: preview,
                raw: item,
            })
        })
        .collect()
}

fn parse_copy_result(data: &Value) -> LarkCopyResult {
    let node = data.get("file").unwrap_or(data);
    let token = node["token"]
        .as_str()
        .or_else(|| data["token"].as_str())
        .unwrap_or("")
        .to_string();
    let url = node["url"]
        .as_str()
        .or_else(|| data["url"].as_str())
        .unwrap_or("")
        .to_string();
    let name = node["name"]
        .as_str()
        .or_else(|| data["name"].as_str())
        .unwrap_or("")
        .to_string();
    LarkCopyResult {
        token,
        url,
        name,
        raw: data.clone(),
    }
}

fn parse_wiki_spaces(data: &Value) -> Vec<LarkWikiSpace> {
    data["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let space_id = item["space_id"].as_str()?.to_string();
            Some(LarkWikiSpace {
                space_id,
                name: item["name"].as_str().unwrap_or("").to_string(),
                description: item["description"].as_str().unwrap_or("").to_string(),
                space_type: item["space_type"].as_str().unwrap_or("").to_string(),
                visibility: item["visibility"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect()
}

fn parse_wiki_node_value(item: &Value) -> Option<LarkWikiNode> {
    let node_token = item["node_token"].as_str()?.to_string();
    Some(LarkWikiNode {
        space_id: item["space_id"].as_str().unwrap_or("").to_string(),
        node_token,
        obj_token: item["obj_token"].as_str().unwrap_or("").to_string(),
        obj_type: item["obj_type"].as_str().unwrap_or("").to_string(),
        title: item["title"].as_str().unwrap_or("").to_string(),
        parent_node_token: item["parent_node_token"].as_str().unwrap_or("").to_string(),
        has_child: item["has_child"].as_bool().unwrap_or(false),
    })
}

// ==================== 公开 API：`docs` 域 ====================

/// 定向更新飞书云文档（`lark-cli docs +update`，内容通过临时文件 `@./` 安全传入）。
pub fn update_lark_doc(req: &LarkUpdateRequest) -> Result<Value, DocError> {
    let work = TempWorkDir::new("lark_upd")?;
    let content_arg = if let Some(c) = req.content.as_deref() {
        let ext = if req.doc_format.as_deref() == Some("markdown") {
            "md"
        } else {
            "xml"
        };
        Some(work.write_file(&format!("content.{ext}"), c)?)
    } else {
        None
    };
    let args = build_docs_update_args(req, content_arg.as_deref())?;
    let parsed = run_lark_json_in_dir(&args, Some(work.path()), "docs +update")?;
    Ok(extract_data_payload(&parsed))
}

/// 查询历史版本回滚任务状态（`lark-cli docs +history-revert-status`）。
pub fn get_lark_history_revert_status(
    doc_or_url: &str,
    task_id: &str,
) -> Result<LarkHistoryRevertStatus, DocError> {
    let args = build_history_revert_status_args(doc_or_url, task_id)?;
    let parsed = run_lark_json_in_dir(&args, None, "docs +history-revert-status")?;
    let data = extract_data_payload(&parsed);
    let status = data["status"]
        .as_str()
        .or_else(|| data["state"].as_str())
        .unwrap_or("unknown")
        .to_string();
    Ok(LarkHistoryRevertStatus {
        task_id: task_id.trim().to_string(),
        status,
        raw: data,
    })
}

/// 在飞书文档末尾插入本地图片或附件（`lark-cli docs +media-insert`）。
pub fn insert_lark_media(req: &LarkMediaInsertRequest) -> Result<Value, DocError> {
    let args = build_media_insert_args(req)?;
    let parsed = run_lark_json_in_dir(&args, None, "docs +media-insert")?;
    Ok(extract_data_payload(&parsed))
}

/// 上传图片或附件到飞书文档块（`lark-cli docs +media-upload`）。
pub fn upload_lark_media(req: &LarkMediaUploadRequest) -> Result<Value, DocError> {
    let args = build_media_upload_args(req)?;
    let parsed = run_lark_json_in_dir(&args, None, "docs +media-upload")?;
    Ok(extract_data_payload(&parsed))
}

/// 预览并下载文档媒体或评论图片（`lark-cli docs +media-preview`）。
pub fn preview_lark_media(
    token: &str,
    output: &Path,
    overwrite: bool,
) -> Result<Value, DocError> {
    let args = build_media_preview_args(token, output, overwrite)?;
    let parsed = run_lark_json_in_dir(&args, None, "docs +media-preview")?;
    Ok(extract_data_payload(&parsed))
}

/// 下载文档媒体或白板缩略图（`lark-cli docs +media-download`）。
pub fn download_lark_media(
    token: &str,
    output: &Path,
    media_type: &str,
    overwrite: bool,
) -> Result<Value, DocError> {
    let args = build_media_download_args(token, output, media_type, overwrite)?;
    let parsed = run_lark_json_in_dir(&args, None, "docs +media-download")?;
    Ok(extract_data_payload(&parsed))
}

/// 下载飞书文档封面图（`lark-cli docs +resource-download --type cover`）。
pub fn download_lark_cover(
    doc_or_url: &str,
    output: &Path,
    overwrite: bool,
) -> Result<Value, DocError> {
    let args = build_resource_download_cover_args(doc_or_url, output, overwrite)?;
    let parsed = run_lark_json_in_dir(&args, None, "docs +resource-download")?;
    Ok(extract_data_payload(&parsed))
}

/// 草稿校验/统计或初始化草稿工作区（`lark-cli docs +script`）。
pub fn validate_lark_draft_script(req: &LarkScriptRequest) -> Result<Value, DocError> {
    let work = TempWorkDir::new("lark_script")?;
    let content_arg = if let Some(c) = req.content.as_deref() {
        Some(work.write_file("draft.xml", c)?)
    } else {
        None
    };
    let pd_arg = if let Some(pd) = req.presentation_decision.as_deref() {
        Some(work.write_file("presentation_decision.json", pd)?)
    } else {
        None
    };
    let args = build_script_args(req, content_arg.as_deref(), pd_arg.as_deref())?;
    let parsed = run_lark_json_in_dir(&args, Some(work.path()), "docs +script")?;
    Ok(extract_data_payload(&parsed))
}

/// 更新飞书文档中的已有画板（`lark-cli docs +whiteboard-update`）。
pub fn update_lark_whiteboard(req: &LarkWhiteboardUpdateRequest) -> Result<Value, DocError> {
    let work = TempWorkDir::new("lark_wb")?;
    let source_arg = work.write_file("board.src", &req.source)?;
    let args = build_whiteboard_update_args(req, &source_arg)?;
    let parsed = run_lark_json_in_dir(&args, Some(work.path()), "docs +whiteboard-update")?;
    Ok(extract_data_payload(&parsed))
}

// ==================== 公开 API：`drive` 文档协作域 ====================

/// 复制飞书云文档/文件副本（推荐快捷命令 `lark-cli drive +copy`，自动解包 wiki URL）。
pub fn copy_lark_file(req: &LarkCopyRequest) -> Result<LarkCopyResult, DocError> {
    let args = build_drive_copy_args(req)?;
    let parsed = run_lark_json_in_dir(&args, None, "drive +copy")?;
    Ok(parse_copy_result(&extract_data_payload(&parsed)))
}

/// 原生 API 复制飞书云盘文件副本（`lark-cli drive files copy`）。
pub fn copy_lark_drive_file_raw(
    file_token: &str,
    folder_token: Option<&str>,
    name: Option<&str>,
    target_type: Option<&str>,
) -> Result<LarkCopyResult, DocError> {
    let ft = ensure_safe_token_or_url(file_token, "file_token")?;
    let mut body = serde_json::Map::new();
    if let Some(folder) = folder_token.map(str::trim).filter(|s| !s.is_empty()) {
        body.insert(
            "folder_token".into(),
            Value::String(ensure_safe_token_or_url(folder, "folder_token")?.into()),
        );
    }
    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        if n.len() > 256 {
            return Err(DocError::Render("副本名称长度不能超过 256 字节".to_string()));
        }
        body.insert("name".into(), Value::String(n.into()));
    }
    if let Some(tt) = target_type.map(str::trim).filter(|s| !s.is_empty()) {
        body.insert(
            "type".into(),
            Value::String(ensure_safe_enum(tt, VALID_DRIVE_TYPES, "target_type")?.into()),
        );
    }
    let work = TempWorkDir::new("lark_copy_raw")?;
    let data_arg = work.write_file("copy_body.json", &Value::Object(body).to_string())?;
    let args = vec![
        "drive".into(),
        "files".into(),
        "copy".into(),
        "--as".into(),
        "user".into(),
        "--file-token".into(),
        ft.into(),
        "--data".into(),
        data_arg,
    ];
    let parsed = run_lark_json_in_dir(&args, Some(work.path()), "drive files copy")?;
    Ok(parse_copy_result(&extract_data_payload(&parsed)))
}

/// 重命名飞书文件/文件夹/文档或知识库节点（`lark-cli drive +update-title`）。
pub fn update_lark_title(req: &LarkUpdateTitleRequest) -> Result<Value, DocError> {
    let args = build_update_title_args(req)?;
    let parsed = run_lark_json_in_dir(&args, None, "drive +update-title")?;
    Ok(extract_data_payload(&parsed))
}

/// 查询飞书文档评论原始 JSON（`lark-cli drive +list-comments`）。
pub fn list_lark_comments_raw(req: &LarkListCommentsRequest) -> Result<Value, DocError> {
    let args = build_list_comments_args(req)?;
    let parsed = run_lark_json_in_dir(&args, None, "drive +list-comments")?;
    Ok(extract_data_payload(&parsed))
}

/// 查询飞书文档评论列表（归一化结构体，`lark-cli drive +list-comments`）。
pub fn list_lark_comments(req: &LarkListCommentsRequest) -> Result<Vec<LarkCommentEntry>, DocError> {
    let data = list_lark_comments_raw(req)?;
    Ok(parse_comment_entries(&data))
}

/// 添加全文或块级锚点评论（`lark-cli drive +add-comment`）。
pub fn add_lark_comment(req: &LarkAddCommentRequest) -> Result<Value, DocError> {
    let json = validate_reply_elements(&req.elements)?;
    let work = TempWorkDir::new("lark_comment")?;
    let content_arg = work.write_file("comment.json", &json)?;
    let args = build_add_comment_args(req, &content_arg)?;
    let parsed = run_lark_json_in_dir(&args, Some(work.path()), "drive +add-comment")?;
    Ok(extract_data_payload(&parsed))
}

/// 回复已有评论（`lark-cli drive +add-reply`）。
pub fn add_lark_reply(req: &LarkAddReplyRequest) -> Result<Value, DocError> {
    let json = validate_reply_elements(&req.elements)?;
    let work = TempWorkDir::new("lark_reply")?;
    let content_arg = work.write_file("reply.json", &json)?;
    let args = build_add_reply_args(req, &content_arg)?;
    let parsed = run_lark_json_in_dir(&args, Some(work.path()), "drive +add-reply")?;
    Ok(extract_data_payload(&parsed))
}

/// 将评论标记为已解决（`lark-cli drive +resolve-comment`）。
pub fn resolve_lark_comment(
    token_or_url: &str,
    doc_type: Option<&str>,
    comment_id: &str,
) -> Result<Value, DocError> {
    let args = build_comment_state_args("+resolve-comment", token_or_url, doc_type, comment_id)?;
    let parsed = run_lark_json_in_dir(&args, None, "drive +resolve-comment")?;
    Ok(extract_data_payload(&parsed))
}

/// 重新打开已解决的评论（`lark-cli drive +restore-comment`）。
pub fn restore_lark_comment(
    token_or_url: &str,
    doc_type: Option<&str>,
    comment_id: &str,
) -> Result<Value, DocError> {
    let args = build_comment_state_args("+restore-comment", token_or_url, doc_type, comment_id)?;
    let parsed = run_lark_json_in_dir(&args, None, "drive +restore-comment")?;
    Ok(extract_data_payload(&parsed))
}

/// 更新评论回复内容（`lark-cli drive +update-reply`）。
pub fn update_lark_reply(req: &LarkUpdateReplyRequest) -> Result<Value, DocError> {
    let json = validate_reply_elements(&req.elements)?;
    let work = TempWorkDir::new("lark_upd_reply")?;
    let content_arg = work.write_file("reply.json", &json)?;
    let args = build_update_reply_args(req, &content_arg)?;
    let parsed = run_lark_json_in_dir(&args, Some(work.path()), "drive +update-reply")?;
    Ok(extract_data_payload(&parsed))
}

/// 为评论回复添加或移除表情回应（`lark-cli drive +react-reply`）。
pub fn react_lark_reply(req: &LarkReactReplyRequest) -> Result<Value, DocError> {
    let args = build_react_reply_args(req)?;
    let parsed = run_lark_json_in_dir(&args, None, "drive +react-reply")?;
    Ok(extract_data_payload(&parsed))
}

/// `drive files list` 归一化条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkDriveFileItem {
    pub token: String,
    pub name: String,
    pub doc_type: String,
    pub url: String,
    pub parent_token: String,
    pub created_time: String,
    pub modified_time: String,
}

/// `drive files list` 分页结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarkDriveFileListResult {
    pub files: Vec<LarkDriveFileItem>,
    pub next_page_token: Option<String>,
    pub has_more: bool,
}

fn build_drive_files_list_args(
    folder_token: Option<&str>,
    page_size: u32,
    page_token: Option<&str>,
    order_by: Option<&str>,
    direction: Option<&str>,
) -> Result<Vec<String>, DocError> {
    let mut args = vec![
        "drive".into(),
        "files".into(),
        "list".into(),
        "--as".into(),
        "user".into(),
    ];
    let has_folder = if let Some(folder) = folder_token.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--folder-token".into());
        args.push(ensure_safe_token_or_url(folder, "folder_token")?.into());
        true
    } else {
        false
    };
    if page_size > 0 {
        let clamped = page_size.clamp(1, 200);
        args.push("--page-size".into());
        args.push(clamped.to_string());
    }
    if has_folder {
        if let Some(pt) = page_token.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--page-token".into());
            args.push(ensure_safe_shell_arg(pt, "page_token")?.into());
        }
    }
    if let Some(ob) = order_by.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--order-by".into());
        args.push(ensure_safe_enum(ob, &["EditedTime", "CreatedTime"], "order_by")?.into());
    }
    if let Some(dir) = direction.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--direction".into());
        args.push(ensure_safe_enum(dir, &["ASC", "DESC"], "direction")?.into());
    }
    Ok(args)
}

fn parse_drive_files_list(data: &Value) -> LarkDriveFileListResult {
    let files = data["files"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let token = item["token"].as_str().unwrap_or("").trim().to_string();
            let doc_type = item["type"].as_str().unwrap_or("file").trim().to_string();
            let name = item["name"]
                .as_str()
                .unwrap_or("未命名文件")
                .trim()
                .to_string();
            let url = item["url"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if token.is_empty() {
                        String::new()
                    } else if doc_type == "folder" {
                        format!("https://feishu.cn/drive/folder/{token}")
                    } else {
                        format!("https://feishu.cn/{doc_type}/{token}")
                    }
                });
            if token.is_empty() && url.is_empty() {
                return None;
            }
            Some(LarkDriveFileItem {
                token,
                name,
                doc_type,
                url,
                parent_token: item["parent_token"].as_str().unwrap_or("").to_string(),
                created_time: item["created_time"].as_str().unwrap_or("").to_string(),
                modified_time: item["modified_time"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect();
    let next_page_token = data["next_page_token"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let has_more = data["has_more"].as_bool().unwrap_or(false);
    LarkDriveFileListResult {
        files,
        next_page_token,
        has_more,
    }
}

/// 列出飞书云盘根目录或指定文件夹下的文档与子文件夹（`lark-cli drive files list`）。
pub fn list_lark_drive_files(
    folder_token: Option<&str>,
    page_size: u32,
    page_token: Option<&str>,
    order_by: Option<&str>,
    direction: Option<&str>,
) -> Result<LarkDriveFileListResult, DocError> {
    let args = build_drive_files_list_args(folder_token, page_size, page_token, order_by, direction)?;
    let parsed = run_lark_json_in_dir(&args, None, "drive files list")?;
    Ok(parse_drive_files_list(&extract_data_payload(&parsed)))
}

/// 获取文档公开访问、分享、安全与评论权限设置（`lark-cli drive +permission-get-setting`）。
pub fn get_lark_permission_setting(
    token_or_url: &str,
    doc_type: Option<&str>,
) -> Result<Value, DocError> {
    let args = build_permission_get_setting_args(token_or_url, doc_type)?;
    let parsed = run_lark_json_in_dir(&args, None, "drive +permission-get-setting")?;
    Ok(extract_data_payload(&parsed))
}

// ==================== 公开 API：`wiki` 域 ====================

/// 查询可访问的飞书知识空间列表（`lark-cli wiki +space-list`）。
pub fn list_lark_wiki_spaces(
    page_size: u32,
    page_token: Option<&str>,
    page_all: bool,
) -> Result<Vec<LarkWikiSpace>, DocError> {
    let args = build_wiki_space_list_args(page_size, page_token, page_all)?;
    let parsed = run_lark_json_in_dir(&args, None, "wiki +space-list")?;
    Ok(parse_wiki_spaces(&extract_data_payload(&parsed)))
}

/// 查询知识空间或父节点下的子节点列表（`lark-cli wiki +node-list`）。
pub fn list_lark_wiki_nodes(req: &LarkWikiNodeListRequest) -> Result<Vec<LarkWikiNode>, DocError> {
    let args = build_wiki_node_list_args(req)?;
    let parsed = run_lark_json_in_dir(&args, None, "wiki +node-list")?;
    let data = extract_data_payload(&parsed);
    let nodes = data["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| parse_wiki_node_value(&v))
        .collect();
    Ok(nodes)
}

/// 获取单个知识库节点详情（`lark-cli wiki +node-get`）。
pub fn get_lark_wiki_node(
    node_token_or_url: &str,
    space_id: Option<&str>,
) -> Result<LarkWikiNode, DocError> {
    let args = build_wiki_node_get_args(node_token_or_url, space_id)?;
    let parsed = run_lark_json_in_dir(&args, None, "wiki +node-get")?;
    let data = extract_data_payload(&parsed);
    let node_val = data.get("node").unwrap_or(&data);
    parse_wiki_node_value(node_val)
        .ok_or_else(|| DocError::Render("wiki +node-get 返回缺少 node_token".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lark_xml_roundtrip_preserves_blocks_and_marks() {
        let mut src = Document {
            schema_version: CURRENT_SCHEMA_VERSION.to_string(),
            doc_id: "lark_roundtrip_test".to_string(),
            rev: 1,
            annotations: Vec::new(),
            meta: DocumentMeta {
                title: "飞书双向解析测试".to_string(),
                ..Default::default()
            },
            blocks: vec![
                Block::new(
                    "b1",
                    BlockKind::Heading {
                        level: 1,
                        inlines: vec![Inline::plain("一、核心结论")],
                    },
                ),
                Block::new(
                    "b2",
                    BlockKind::Paragraph {
                        align: TextAlign::Center,
                        role: ParagraphRole::Normal,
                        inlines: vec![
                            Inline::with_marks("加粗文本", vec![TextMark::Bold]),
                            Inline::plain(" 和 "),
                            Inline::with_marks(
                                "外部链接",
                                vec![TextMark::Link {
                                    href: "https://example.com".to_string(),
                                    title: None,
                                }],
                            ),
                        ],
                    },
                ),
                Block::new(
                    "b3",
                    BlockKind::List {
                        kind: ListKind::Task,
                        items: vec![
                            ListItem {
                                checked: Some(true),
                                inlines: vec![Inline::plain("完成解析")],
                                children: Vec::new(),
                            },
                            ListItem {
                                checked: Some(false),
                                inlines: vec![Inline::plain("待测试")],
                                children: Vec::new(),
                            },
                        ],
                    },
                ),
                Block::new(
                    "b4",
                    BlockKind::CodeBlock {
                        language: Some("mermaid".to_string()),
                        filename: None,
                        code: "flowchart LR\n  A --> B".to_string(),
                    },
                ),
                Block::new(
                    "b5",
                    BlockKind::Table {
                        headers: vec![TableRow {
                            cells: vec![TableCell::text("字段"), TableCell::text("说明")],
                        }],
                        rows: vec![TableRow {
                            cells: vec![
                                TableCell {
                                    inlines: vec![Inline::plain("合并单元格")],
                                    colspan: 2,
                                    rowspan: 1,
                                },
                            ],
                        }],
                        alignments: Vec::new(),
                        col_widths: Vec::new(),
                        caption: None,
                    },
                ),
                Block::new("b6", BlockKind::Divider),
            ],
        };
        canonicalize_document(&mut src);

        let temp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-lark-roundtrip");
        let xml = document_to_lark_xml(&src, &temp_dir, &temp_dir).unwrap();
        let (parsed, _warnings) = lark_xml_to_document(
            &xml,
            Some("DocToken123"),
            Some("https://feishu.cn/docx/DocToken123"),
            |_| None,
        )
        .unwrap();

        assert_eq!(parsed.meta.title, "飞书双向解析测试");
        assert_eq!(
            parsed.meta.custom.get("lark_doc_token").and_then(|v| v.as_str()),
            Some("DocToken123")
        );
        assert_eq!(parsed.blocks.len(), 6);
        assert!(matches!(parsed.blocks[0].kind, BlockKind::Heading { level: 1, .. }));
        assert!(matches!(
            parsed.blocks[2].kind,
            BlockKind::List {
                kind: ListKind::Task,
                ..
            }
        ));
        assert!(matches!(
            parsed.blocks[3].kind,
            BlockKind::CodeBlock {
                language: Some(ref l),
                ..
            } if l == "mermaid"
        ));
        if let BlockKind::Table { headers, rows, .. } = &parsed.blocks[4].kind {
            assert_eq!(headers.len(), 1);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].cells[0].colspan, 2);
        } else {
            panic!("expected table block");
        }
        assert!(matches!(parsed.blocks[5].kind, BlockKind::Divider));
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn collect_media_tokens_deduplicates_and_skips_http() {
        let xml = r#"
            <title>Test</title>
            <img token="tok_a"/>
            <img file-token="tok_b"/>
            <img token="tok_a"/>
            <img href="https://example.com/a.png"/>
        "#;
        let tokens = collect_media_tokens_from_xml(xml);
        assert_eq!(tokens, vec!["tok_a".to_string(), "tok_b".to_string()]);
    }

    #[test]
    fn lark_callout_with_list_and_table_header_never_drops_content() {
        let lark_xml = r#"
            <title>测试防丢</title>
            <callout emoji="💡">
                <p><b>核心结论速览</b></p>
                <ol>
                    <li><b>产品定位：</b>第一条</li>
                    <li><b>核心亮点：</b>第二条</li>
                </ol>
            </callout>
            <table>
                <tbody>
                    <tr><td background-color="light-gray"><p><b>项</b></p></td><td background-color="light-gray"><p><b>说明</b></p></td></tr>
                    <tr><td><p>名称</p></td><td><p>测试</p></td></tr>
                </tbody>
            </table>
        "#;
        let (doc, _) = lark_xml_to_document(lark_xml, Some("tok1"), None, |_| None).unwrap();
        let temp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-lark-callout-roundtrip");
        let out_xml = document_to_lark_xml(&doc, &temp_dir, &temp_dir).unwrap();
        assert!(out_xml.contains("核心结论速览"));
        assert!(out_xml.contains("<ol>"));
        assert!(out_xml.contains("第一条"));
        assert!(out_xml.contains("第二条"));
        assert!(out_xml.contains("<thead>"));
        assert!(out_xml.contains("<th background-color=\"light-gray\">"));
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn lark_grid_and_table_colgroup_roundtrip() {
        let mut src = Document {
            schema_version: CURRENT_SCHEMA_VERSION.to_string(),
            doc_id: "grid_test".to_string(),
            rev: 1,
            annotations: Vec::new(),
            meta: DocumentMeta {
                title: "并排图片与列宽".to_string(),
                ..Default::default()
            },
            blocks: vec![
                Block::new(
                    "g1",
                    BlockKind::Grid {
                        columns: vec![
                            GridColumn {
                                width_ratio: 0.5,
                                blocks: vec![Block::new(
                                    "img_l",
                                    BlockKind::Image {
                                        src: "https://example.com/1.png".to_string(),
                                        alt: None,
                                        caption: Some("左图".to_string()),
                                        width_percent: None,
                                        align: TextAlign::Center,
                                    },
                                )],
                            },
                            GridColumn {
                                width_ratio: 0.5,
                                blocks: vec![Block::new(
                                    "img_r",
                                    BlockKind::Image {
                                        src: "https://example.com/2.png".to_string(),
                                        alt: None,
                                        caption: Some("右图".to_string()),
                                        width_percent: None,
                                        align: TextAlign::Center,
                                    },
                                )],
                            },
                        ],
                    },
                ),
                Block::new(
                    "t1",
                    BlockKind::Table {
                        headers: vec![TableRow {
                            cells: vec![TableCell::text("A"), TableCell::text("B")],
                        }],
                        rows: vec![TableRow {
                            cells: vec![TableCell::text("1"), TableCell::text("2")],
                        }],
                        alignments: Vec::new(),
                        col_widths: vec![160, 320],
                        caption: None,
                    },
                ),
            ],
        };
        canonicalize_document(&mut src);

        let temp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-lark-grid-roundtrip");
        let xml = document_to_lark_xml(&src, &temp_dir, &temp_dir).unwrap();
        assert!(xml.contains("<grid>"));
        assert!(xml.contains("<colgroup><col width=\"160\"/><col width=\"320\"/></colgroup>"));

        let (parsed, _) = lark_xml_to_document(&xml, None, None, |_| None).unwrap();
        assert_eq!(parsed.blocks.len(), 2);
        assert!(matches!(parsed.blocks[0].kind, BlockKind::Grid { ref columns } if columns.len() == 2));
        if let BlockKind::Table { col_widths, .. } = &parsed.blocks[1].kind {
            assert_eq!(col_widths, &vec![160, 320]);
        } else {
            panic!("expected table");
        }
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn safety_validators_block_injection_and_traversal() {
        assert!(ensure_safe_shell_arg("正常标题", "title").is_ok());
        assert!(ensure_safe_shell_arg("a & whoami", "title").is_err());
        assert!(ensure_safe_shell_arg("a|b", "title").is_err());
        assert!(ensure_safe_shell_arg("a\nb", "title").is_err());

        assert!(ensure_safe_token_or_url("doxcnABC_123-xyz", "token").is_ok());
        assert!(ensure_safe_token_or_url("https://feishu.cn/docx/doxcn123", "token").is_ok());
        assert!(ensure_safe_token_or_url("../secret", "token").is_err());
        assert!(ensure_safe_token_or_url("tok;whoami", "token").is_err());
        assert!(ensure_safe_token_or_url("https://feishu.cn/docx/../evil", "token").is_err());

        assert!(ensure_safe_local_path(Path::new("assets/cover.png"), "output").is_ok());
        assert!(ensure_safe_local_path(Path::new("../escape.png"), "output").is_err());
        assert!(ensure_safe_local_path(Path::new("a&b.png"), "output").is_err());
    }

    #[test]
    fn build_docs_update_args_validates_command_matrix() {
        let ok_replace = LarkUpdateRequest {
            doc: "doxcn123".into(),
            command: LarkUpdateCommand::BlockReplace,
            doc_format: Some("xml".into()),
            content: Some("<p>new</p>".into()),
            pattern: None,
            block_id: Some("blk_1".into()),
            start_block_id: None,
            end_block_id: None,
            src_block_ids: vec![],
            revision_id: Some(-1),
            dry_run: true,
        };
        let args = build_docs_update_args(&ok_replace, Some("@./content.xml")).unwrap();
        assert!(args.contains(&"block_replace".to_string()));
        assert!(args.contains(&"@./content.xml".to_string()));
        assert!(args.contains(&"--dry-run".to_string()));

        // block_id 与 start/end 互斥
        let mut conflict = ok_replace.clone();
        conflict.start_block_id = Some("0".into());
        conflict.end_block_id = Some("-1".into());
        assert!(build_docs_update_args(&conflict, Some("@./content.xml")).is_err());

        // str_replace 缺 pattern
        let bad_str = LarkUpdateRequest {
            doc: "doxcn123".into(),
            command: LarkUpdateCommand::StrReplace,
            doc_format: None,
            content: Some("x".into()),
            pattern: None,
            block_id: None,
            start_block_id: None,
            end_block_id: None,
            src_block_ids: vec![],
            revision_id: None,
            dry_run: false,
        };
        assert!(build_docs_update_args(&bad_str, Some("@./content.xml")).is_err());

        // block_move_after 缺 src_block_ids
        let bad_move = LarkUpdateRequest {
            doc: "doxcn123".into(),
            command: LarkUpdateCommand::BlockMoveAfter,
            doc_format: None,
            content: None,
            pattern: None,
            block_id: Some("blk_1".into()),
            start_block_id: None,
            end_block_id: None,
            src_block_ids: vec![],
            revision_id: None,
            dry_run: false,
        };
        assert!(build_docs_update_args(&bad_move, None).is_err());
    }

    #[test]
    fn build_media_script_and_whiteboard_args_check_constraints() {
        let media_insert = LarkMediaInsertRequest {
            doc: "doxcn123".into(),
            file: PathBuf::from("assets/pic.png"),
            media_type: Some("image".into()),
            align: Some("center".into()),
            caption: Some("架构图".into()),
            file_view: None,
            width: Some(640),
            height: None,
            dry_run: true,
        };
        let args = build_media_insert_args(&media_insert).unwrap();
        assert!(args.contains(&"--width".to_string()));
        assert!(args.contains(&"640".to_string()));

        let media_upload = LarkMediaUploadRequest {
            doc_id: "doxcn123".into(),
            parent_node: "blk_9".into(),
            parent_type: "docx_image".into(),
            file: PathBuf::from("assets/pic.png"),
            dry_run: false,
        };
        assert!(build_media_upload_args(&media_upload).is_ok());

        let bad_script = LarkScriptRequest {
            command: "parse".into(),
            content: Some("<p>a</p>".into()),
            doc: Some("doxcn123".into()),
            presentation_decision: None,
            dry_run: false,
        };
        assert!(build_script_args(&bad_script, Some("@./draft.xml"), None).is_err());

        let ok_wb = LarkWhiteboardUpdateRequest {
            whiteboard_token: "wb_123".into(),
            input_format: "mermaid".into(),
            source: "flowchart LR\nA-->B".into(),
            overwrite: true,
            idempotent_token: Some("idem_123456".into()),
            dry_run: true,
        };
        let wb_args = build_whiteboard_update_args(&ok_wb, "@./board.src").unwrap();
        assert!(wb_args.contains(&"--input_format".to_string()));
        assert!(wb_args.contains(&"--idempotent-token".to_string()));

        let mut short_idem = ok_wb;
        short_idem.idempotent_token = Some("short".into());
        assert!(build_whiteboard_update_args(&short_idem, "@./board.src").is_err());
    }

    #[test]
    fn build_drive_comment_and_wiki_args_match_cli_schema() {
        // 裸 token 缺 doc_type 被拦截
        let bare_copy = LarkCopyRequest {
            token_or_url: "doxcn123".into(),
            doc_type: None,
            folder_token: None,
            name: Some("副本".into()),
            extra: vec![],
            dry_run: false,
        };
        assert!(build_drive_copy_args(&bare_copy).is_err());

        // URL 模式自动走 --url
        let url_copy = LarkCopyRequest {
            token_or_url: "https://feishu.cn/docx/doxcn123".into(),
            doc_type: None,
            folder_token: Some("my_space".into()),
            name: Some("测试副本".into()),
            extra: vec![],
            dry_run: true,
        };
        let c_args = build_drive_copy_args(&url_copy).unwrap();
        assert!(c_args.contains(&"--url".to_string()));
        assert!(c_args.contains(&"my_space".to_string()));

        // add-comment 使用 --doc
        let comment = LarkAddCommentRequest {
            doc: "https://feishu.cn/docx/doxcn123".into(),
            doc_type: None,
            block_id: Some("blk_1".into()),
            full_comment: false,
            elements: vec![LarkReplyElement::Text {
                text: "请核对这段".into(),
            }],
            dry_run: true,
        };
        let json = validate_reply_elements(&comment.elements).unwrap();
        assert!(json.contains("\"type\":\"text\""));
        let ac_args = build_add_comment_args(&comment, "@./comment.json").unwrap();
        assert!(ac_args.contains(&"--doc".to_string()));

        // react-reply 仅允许大写/数字/下划线 emoji
        let bad_react = LarkReactReplyRequest {
            token_or_url: "https://feishu.cn/docx/doxcn123".into(),
            doc_type: None,
            reply_id: "rep_1".into(),
            action: "add".into(),
            emoji: "thumbsup".into(),
            dry_run: false,
        };
        assert!(build_react_reply_args(&bad_react).is_err());

        // wiki 分页校验
        assert!(build_wiki_space_list_args(50, None, true).is_ok());
        assert!(build_wiki_space_list_args(51, None, false).is_err());
        let node_args = build_wiki_node_get_args("wikcn123", Some("space_1")).unwrap();
        assert!(node_args.contains(&"--node-token".to_string()));
    }

    #[test]
    fn response_parsers_normalize_comments_copy_and_wiki() {
        let comments_json = serde_json::json!({
            "items": [{
                "comment_id": "c_100",
                "is_solved": false,
                "is_whole": false,
                "user_id": "ou_abc",
                "reply_list": {
                    "replies": [{
                        "content": {
                            "elements": [
                                { "text_run": { "content": "第一句" } },
                                { "text_run": { "content": "第二句" } }
                            ]
                        }
                    }]
                }
            }]
        });
        let comments = parse_comment_entries(&comments_json);
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].comment_id, "c_100");
        assert_eq!(comments[0].content_preview, "第一句第二句");

        let copy_json = serde_json::json!({
            "file": {
                "token": "doxcn_new",
                "url": "https://feishu.cn/docx/doxcn_new",
                "name": "副本标题"
            }
        });
        let copy = parse_copy_result(&copy_json);
        assert_eq!(copy.token, "doxcn_new");
        assert_eq!(copy.name, "副本标题");

        let spaces_json = serde_json::json!({
            "items": [{
                "space_id": "sp_1",
                "name": "研发知识库",
                "description": "技术文档",
                "space_type": "team",
                "visibility": "private"
            }]
        });
        let spaces = parse_wiki_spaces(&spaces_json);
        assert_eq!(spaces.len(), 1);
        assert_eq!(spaces[0].space_id, "sp_1");

        let node_json = serde_json::json!({
            "space_id": "sp_1",
            "node_token": "wikcn_1",
            "obj_token": "doxcn_1",
            "obj_type": "docx",
            "title": "架构设计",
            "parent_node_token": "",
            "has_child": true
        });
        let node = parse_wiki_node_value(&node_json).unwrap();
        assert_eq!(node.obj_token, "doxcn_1");
        assert!(node.has_child);
    }

    #[test]
    fn drive_files_list_builds_args_and_parses_response() {
        let args = build_drive_files_list_args(None, 50, Some("ignored_on_root"), Some("EditedTime"), Some("DESC")).unwrap();
        assert!(!args.contains(&"--page-token".to_string()));
        assert!(args.contains(&"--order-by".to_string()));
        let sub_args = build_drive_files_list_args(Some("fld_123"), 20, Some("pt_1"), None, None).unwrap();
        assert!(sub_args.contains(&"--folder-token".to_string()));
        assert!(sub_args.contains(&"--page-token".to_string()));

        let payload = serde_json::json!({
            "files": [
                {
                    "token": "doxcn_demo_1",
                    "name": "示例云文档",
                    "type": "docx",
                    "url": "https://example.feishu.cn/docx/doxcn_demo_1",
                    "parent_token": "nodcn_root",
                    "created_time": "1700000001",
                    "modified_time": "1700000002"
                },
                {
                    "token": "fld_abc",
                    "name": "研发目录",
                    "type": "folder"
                }
            ],
            "has_more": true,
            "next_page_token": "tok_next"
        });
        let parsed = parse_drive_files_list(&payload);
        assert_eq!(parsed.files.len(), 2);
        assert_eq!(parsed.files[0].doc_type, "docx");
        assert!(parsed.files[1].url.ends_with("/drive/folder/fld_abc"));
        assert!(parsed.has_more);
        assert_eq!(parsed.next_page_token.as_deref(), Some("tok_next"));
    }
}
