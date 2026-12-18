use crate::css::build_stylesheet;
use base64::Engine;
use doc_core::{
    validate_document, Block, BlockKind, CalloutVariant, DocError, Document, Inline, ListKind,
    ParagraphRole, TableRow, TextAlign, TextMark, ThemeTokens,
};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// HTML 导出模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HtmlMode {
    /// 完整单文件自包含 HTML（含 `<!DOCTYPE html>` 与内嵌样式表）。
    #[default]
    Standalone,
    /// 仅输出 `<article class="doc-sheet">...</article>` 片段。
    Fragment,
}

/// HTML 渲染选项。
#[derive(Debug, Clone)]
pub struct HtmlRenderOptions {
    pub mode: HtmlMode,
    pub embed_images: bool,
    pub base_dir: Option<PathBuf>,
    pub theme: ThemeTokens,
    pub header_text: Option<String>,
    pub footer_text: Option<String>,
}

impl Default for HtmlRenderOptions {
    fn default() -> Self {
        Self {
            mode: HtmlMode::Standalone,
            embed_images: true,
            base_dir: None,
            theme: ThemeTokens::default_cn(),
            header_text: None,
            footer_text: None,
        }
    }
}

struct TocEntry {
    id: String,
    level: u8,
    text: String,
}

fn collect_inlines_plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::LineBreak => out.push(' '),
        }
    }
    out
}

fn collect_toc_entries(blocks: &[Block], max_depth: u8, out: &mut Vec<TocEntry>) {
    for block in blocks {
        match &block.kind {
            BlockKind::Heading { level, inlines } if *level <= max_depth => {
                out.push(TocEntry {
                    id: format!("blk-{}", block.id),
                    level: *level,
                    text: collect_inlines_plain_text(inlines),
                });
            }
            BlockKind::List { items, .. } => {
                for item in items {
                    collect_toc_entries(&item.children, max_depth, out);
                }
            }
            BlockKind::Callout { blocks, .. } => {
                collect_toc_entries(blocks, max_depth, out);
            }
            _ => {}
        }
    }
}

fn align_class(align: TextAlign) -> &'static str {
    match align {
        TextAlign::Left => "align-left",
        TextAlign::Center => "align-center",
        TextAlign::Right => "align-right",
        TextAlign::Justify => "align-justify",
    }
}

fn render_inlines(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::LineBreak => out.push_str("<br>"),
            Inline::Text { text, marks } => {
                let mut link_mark: Option<(&str, Option<&str>)> = None;
                for mark in marks {
                    if let TextMark::Link { href, title } = mark {
                        link_mark = Some((href.as_str(), title.as_deref()));
                    }
                }

                if let Some((href, title)) = link_mark {
                    let safe_href = html_escape::encode_double_quoted_attribute(href);
                    if let Some(t) = title {
                        let safe_title = html_escape::encode_double_quoted_attribute(t);
                        let _ = write!(
                            out,
                            "<a href=\"{safe_href}\" title=\"{safe_title}\" target=\"_blank\" rel=\"noopener noreferrer\">"
                        );
                    } else {
                        let _ = write!(
                            out,
                            "<a href=\"{safe_href}\" target=\"_blank\" rel=\"noopener noreferrer\">"
                        );
                    }
                }

                for mark in marks {
                    match mark {
                        TextMark::Bold => out.push_str("<strong>"),
                        TextMark::Italic => out.push_str("<em>"),
                        TextMark::Underline => out.push_str("<u>"),
                        TextMark::Strike => out.push_str("<s>"),
                        TextMark::Code => out.push_str("<code class=\"doc-inline-code\">"),
                        TextMark::Highlight => out.push_str("<mark class=\"doc-highlight\">"),
                        TextMark::Link { .. } => {}
                    }
                }

                out.push_str(&html_escape::encode_text(text));

                for mark in marks.iter().rev() {
                    match mark {
                        TextMark::Bold => out.push_str("</strong>"),
                        TextMark::Italic => out.push_str("</em>"),
                        TextMark::Underline => out.push_str("</u>"),
                        TextMark::Strike => out.push_str("</s>"),
                        TextMark::Code => out.push_str("</code>"),
                        TextMark::Highlight => out.push_str("</mark>"),
                        TextMark::Link { .. } => {}
                    }
                }

                if link_mark.is_some() {
                    out.push_str("</a>");
                }
            }
        }
    }
}

fn guess_mime(path: &Path) -> &'static str {
    match path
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
        _ => "application/octet-stream",
    }
}

fn resolve_image_src(src: &str, options: &HtmlRenderOptions) -> String {
    if !options.embed_images
        || src.starts_with("data:")
        || src.starts_with("http://")
        || src.starts_with("https://")
    {
        return src.to_string();
    }

    let path = match &options.base_dir {
        Some(base) if !Path::new(src).is_absolute() => base.join(src),
        _ => PathBuf::from(src),
    };

    if let Ok(bytes) = std::fs::read(&path) {
        let mime = guess_mime(&path);
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        format!("data:{mime};base64,{b64}")
    } else {
        src.to_string()
    }
}

fn render_table_rows(
    rows: &[TableRow],
    alignments: &[TextAlign],
    is_header: bool,
    out: &mut String,
) {
    let cell_tag = if is_header { "th" } else { "td" };
    for row in rows {
        out.push_str("<tr>");
        let mut col_idx = 0usize;
        for cell in &row.cells {
            let align = alignments.get(col_idx).copied().unwrap_or(TextAlign::Left);
            let _ = write!(out, "<{cell_tag} class=\"{}\"", align_class(align));
            if cell.colspan > 1 {
                let _ = write!(out, " colspan=\"{}\"", cell.colspan);
            }
            if cell.rowspan > 1 {
                let _ = write!(out, " rowspan=\"{}\"", cell.rowspan);
            }
            out.push('>');
            render_inlines(&cell.inlines, out);
            let _ = write!(out, "</{cell_tag}>");
            col_idx += cell.colspan as usize;
        }
        out.push_str("</tr>");
    }
}

fn render_block(
    block: &Block,
    all_blocks: &[Block],
    options: &HtmlRenderOptions,
    out: &mut String,
) {
    let safe_id = html_escape::encode_double_quoted_attribute(&block.id);
    match &block.kind {
        BlockKind::Heading { level, inlines } => {
            let _ = write!(
                out,
                "<h{level} id=\"blk-{safe_id}\" class=\"doc-heading doc-h{level}\">"
            );
            render_inlines(inlines, out);
            let _ = write!(out, "</h{level}>");
        }
        BlockKind::Paragraph {
            align,
            role,
            inlines,
        } => {
            let role_cls = match role {
                ParagraphRole::Normal => "",
                ParagraphRole::Lead => " doc-role-lead",
                ParagraphRole::Caption => " doc-role-caption",
            };
            let _ = write!(
                out,
                "<p data-block-id=\"{safe_id}\" class=\"doc-paragraph {}{role_cls}\">",
                align_class(*align)
            );
            render_inlines(inlines, out);
            out.push_str("</p>");
        }
        BlockKind::List { kind, items } => {
            let (tag, cls) = match kind {
                ListKind::Unordered => ("ul", "doc-list"),
                ListKind::Ordered => ("ol", "doc-list"),
                ListKind::Task => ("ul", "doc-list doc-task-list"),
            };
            let _ = write!(out, "<{tag} data-block-id=\"{safe_id}\" class=\"{cls}\">");
            for item in items {
                out.push_str("<li>");
                if matches!(kind, ListKind::Task) {
                    let checked_attr = if item.checked.unwrap_or(false) {
                        " checked"
                    } else {
                        ""
                    };
                    let _ = write!(
                        out,
                        "<input type=\"checkbox\" class=\"doc-task-checkbox\" disabled{checked_attr}>"
                    );
                }
                render_inlines(&item.inlines, out);
                for child in &item.children {
                    render_block(child, all_blocks, options, out);
                }
                out.push_str("</li>");
            }
            let _ = write!(out, "</{tag}>");
        }
        BlockKind::Quote {
            inlines,
            attribution,
        } => {
            let _ = write!(out, "<blockquote data-block-id=\"{safe_id}\" class=\"doc-quote\">");
            render_inlines(inlines, out);
            if let Some(attr) = attribution {
                let _ = write!(
                    out,
                    "<div class=\"doc-quote-attr\">— {}</div>",
                    html_escape::encode_text(attr)
                );
            }
            out.push_str("</blockquote>");
        }
        BlockKind::Callout {
            variant,
            title,
            blocks,
        } => {
            let (cls, default_title) = match variant {
                CalloutVariant::Info => ("doc-callout-info", "提示"),
                CalloutVariant::Tip => ("doc-callout-tip", "建议"),
                CalloutVariant::Warning => ("doc-callout-warning", "注意"),
                CalloutVariant::Danger => ("doc-callout-danger", "警告"),
            };
            let _ = write!(
                out,
                "<aside data-block-id=\"{safe_id}\" class=\"doc-callout {cls}\">"
            );
            let display_title = title.as_deref().unwrap_or(default_title);
            let _ = write!(
                out,
                "<div class=\"doc-callout-title\">{}</div>",
                html_escape::encode_text(display_title)
            );
            for child in blocks {
                render_block(child, all_blocks, options, out);
            }
            out.push_str("</aside>");
        }
        BlockKind::CodeBlock {
            language,
            filename,
            code,
        } => {
            if language
                .as_deref()
                .map(|l| l.eq_ignore_ascii_case("mermaid"))
                .unwrap_or(false)
            {
                let _ = write!(
                    out,
                    "<div data-block-id=\"{safe_id}\" class=\"doc-code-block doc-mermaid-block\"><div class=\"doc-code-header\"><span>Mermaid 图表</span><span>mermaid</span></div><pre class=\"mermaid\">{}</pre></div>",
                    html_escape::encode_text(code)
                );
            } else {
                let _ = write!(
                    out,
                    "<div data-block-id=\"{safe_id}\" class=\"doc-code-block\">"
                );
                if language.is_some() || filename.is_some() {
                    let file_text = filename
                        .as_deref()
                        .map(|f| html_escape::encode_text(f).into_owned())
                        .unwrap_or_default();
                    let lang_text = language
                        .as_deref()
                        .map(|l| html_escape::encode_text(l).into_owned())
                        .unwrap_or_default();
                    let _ = write!(
                        out,
                        "<div class=\"doc-code-header\"><span>{file_text}</span><span>{lang_text}</span></div>"
                    );
                }
                let _ = write!(
                    out,
                    "<pre><code>{}</code></pre></div>",
                    html_escape::encode_text(code)
                );
            }
        }
        BlockKind::Table {
            headers,
            rows,
            alignments,
            col_widths,
            caption,
        } => {
            let _ = write!(
                out,
                "<div data-block-id=\"{safe_id}\" class=\"doc-table-wrap\"><table class=\"doc-table\">"
            );
            if !col_widths.is_empty() {
                out.push_str("<colgroup>");
                for w in col_widths {
                    let _ = write!(out, "<col style=\"width:{w}px\">");
                }
                out.push_str("</colgroup>");
            }
            if !headers.is_empty() {
                out.push_str("<thead>");
                render_table_rows(headers, alignments, true, out);
                out.push_str("</thead>");
            }
            if !rows.is_empty() {
                out.push_str("<tbody>");
                render_table_rows(rows, alignments, false, out);
                out.push_str("</tbody>");
            }
            out.push_str("</table>");
            if let Some(cap) = caption {
                let _ = write!(
                    out,
                    "<div class=\"doc-table-caption\">{}</div>",
                    html_escape::encode_text(cap)
                );
            }
            out.push_str("</div>");
        }
        BlockKind::Image {
            src,
            alt,
            caption,
            width_percent,
            align,
        } => {
            let resolved_src = resolve_image_src(src, options);
            let safe_src = html_escape::encode_double_quoted_attribute(&resolved_src);
            let safe_alt = html_escape::encode_double_quoted_attribute(alt.as_deref().unwrap_or(""));
            let width_style = width_percent
                .map(|w| format!(" style=\"width: {w}%;\""))
                .unwrap_or_default();
            let _ = write!(
                out,
                "<figure data-block-id=\"{safe_id}\" class=\"doc-figure {}\"><img src=\"{safe_src}\" alt=\"{safe_alt}\"{width_style}>",
                align_class(*align)
            );
            if let Some(cap) = caption {
                let _ = write!(
                    out,
                    "<figcaption>{}</figcaption>",
                    html_escape::encode_text(cap)
                );
            }
            out.push_str("</figure>");
        }
        BlockKind::Divider => {
            let _ = write!(out, "<hr data-block-id=\"{safe_id}\" class=\"doc-divider\">");
        }
        BlockKind::PageBreak => {
            let _ = write!(
                out,
                "<div data-block-id=\"{safe_id}\" class=\"doc-page-break\" aria-label=\"分页符\"></div>"
            );
        }
        BlockKind::Toc { title, max_depth } => {
            let mut entries = Vec::new();
            collect_toc_entries(all_blocks, *max_depth, &mut entries);
            let toc_title = title.as_deref().unwrap_or("目录");
            let _ = write!(
                out,
                "<nav data-block-id=\"{safe_id}\" class=\"doc-toc\"><div class=\"doc-toc-title\">{}</div><ul>",
                html_escape::encode_text(toc_title)
            );
            for entry in entries {
                let indent_px = (entry.level.saturating_sub(1)) as usize * 16;
                let safe_anchor = html_escape::encode_double_quoted_attribute(&entry.id);
                let _ = write!(
                    out,
                    "<li style=\"padding-left: {indent_px}px;\"><a href=\"#{safe_anchor}\">{}</a></li>",
                    html_escape::encode_text(&entry.text)
                );
            }
            out.push_str("</ul></nav>");
        }
        BlockKind::Grid { columns } => {
            let tpl_cols = if columns.is_empty() {
                "1fr".to_string()
            } else {
                columns
                    .iter()
                    .map(|c| format!("{}fr", c.width_ratio.max(0.1)))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let _ = write!(
                out,
                "<div data-block-id=\"{safe_id}\" class=\"doc-grid\" style=\"display:grid;grid-template-columns:{tpl_cols};gap:14px;margin:1em 0;\">"
            );
            for col in columns {
                out.push_str("<div class=\"doc-grid-col\">");
                for child in &col.blocks {
                    render_block(child, all_blocks, options, out);
                }
                out.push_str("</div>");
            }
            out.push_str("</div>");
        }
    }
}

fn render_header(doc: &Document, out: &mut String) {
    out.push_str("<header class=\"doc-header\">");
    let _ = write!(
        out,
        "<h1 class=\"doc-title\">{}</h1>",
        html_escape::encode_text(&doc.meta.title)
    );
    if let Some(sub) = &doc.meta.subtitle {
        let _ = write!(
            out,
            "<div class=\"doc-subtitle\">{}</div>",
            html_escape::encode_text(sub)
        );
    }
    if !doc.meta.authors.is_empty() || doc.meta.date.is_some() {
        out.push_str("<div class=\"doc-meta-line\">");
        if !doc.meta.authors.is_empty() {
            let _ = write!(
                out,
                "<span>作者：{}</span>",
                html_escape::encode_text(&doc.meta.authors.join("、"))
            );
        }
        if let Some(date) = &doc.meta.date {
            let _ = write!(
                out,
                "<span>日期：{}</span>",
                html_escape::encode_text(date)
            );
        }
        out.push_str("</div>");
    }
    if let Some(summary) = &doc.meta.summary {
        let _ = write!(
            out,
            "<div class=\"doc-summary\">{}</div>",
            html_escape::encode_text(summary)
        );
    }
    out.push_str("</header>");
}

/// 将结构化 Document 渲染为 HTML5 字符串。
pub fn render_html(doc: &Document, options: &HtmlRenderOptions) -> Result<String, DocError> {
    validate_document(doc).map_err(DocError::validation)?;

    let mut body = String::with_capacity(doc.blocks.len() * 256 + 2048);
    body.push_str("<article class=\"doc-sheet\">");
    if let Some(hdr) = &options.header_text {
        if !hdr.trim().is_empty() {
            let _ = write!(
                body,
                "<div class=\"doc-running-header\">{}</div>",
                html_escape::encode_text(hdr)
            );
        }
    }
    render_header(doc, &mut body);
    for block in &doc.blocks {
        render_block(block, &doc.blocks, options, &mut body);
    }
    if let Some(ftr) = &options.footer_text {
        if !ftr.trim().is_empty() {
            let _ = write!(
                body,
                "<div class=\"doc-running-footer\">{}</div>",
                html_escape::encode_text(ftr)
            );
        }
    }
    body.push_str("</article>");

    match options.mode {
        HtmlMode::Fragment => Ok(body),
        HtmlMode::Standalone => {
            let css = build_stylesheet(&options.theme);
            let title = html_escape::encode_text(&doc.meta.title);
            Ok(format!(
                "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n<title>{title}</title>\n<style>\n{css}\n</style>\n</head>\n<body>\n{body}\n</body>\n</html>\n"
            ))
        }
    }
}
