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
}
