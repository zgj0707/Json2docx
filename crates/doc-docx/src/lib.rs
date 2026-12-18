use base64::Engine;
use doc_core::{
    validate_document, Block, BlockKind, CalloutVariant, DocError, Document, Inline, ListKind,
    ParagraphRole, TableRow as DocTableRow, TextAlign, TextMark, ThemeTokens,
};
use docx_rs::{
    AlignmentType, BorderType, BreakType, Docx, Footer, Header, Hyperlink, HyperlinkType,
    LineSpacing, PageMargin, Paragraph, Pic, Run, RunFonts, Shading, Table, TableBorders,
    TableCell, TableCellBorder, TableCellBorderPosition, TableCellMargins, TableRow, VMergeType,
};
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// DOCX 渲染选项。
#[derive(Debug, Clone)]
pub struct DocxRenderOptions {
    pub base_dir: Option<PathBuf>,
    pub theme: ThemeTokens,
    pub header_text: Option<String>,
    pub footer_text: Option<String>,
}

impl Default for DocxRenderOptions {
    fn default() -> Self {
        Self {
            base_dir: None,
            theme: ThemeTokens::default_cn(),
            header_text: None,
            footer_text: None,
        }
    }
}

const TWIPS_PER_MM: f32 = 56.692_913;
const EMU_PER_MM: f64 = 36_000.0;
const A4_WIDTH_MM: f32 = 210.0;
const A4_HEIGHT_MM: f32 = 297.0;

fn mm_to_twips(mm: f32) -> i32 {
    (mm * TWIPS_PER_MM).round() as i32
}

fn pt_to_half_pt(pt: f32) -> usize {
    (pt * 2.0).round().max(2.0) as usize
}

fn pt_to_twips(pt: f32) -> i32 {
    (pt * 20.0).round() as i32
}

fn strip_hash(hex: &str) -> &str {
    hex.trim().trim_start_matches('#')
}

fn body_fonts(theme: &ThemeTokens) -> RunFonts {
    RunFonts::new()
        .ascii(&theme.font_sans)
        .hi_ansi(&theme.font_sans)
        .east_asia(&theme.font_east_asia)
}

fn mono_fonts(theme: &ThemeTokens) -> RunFonts {
    RunFonts::new()
        .ascii(&theme.font_mono)
        .hi_ansi(&theme.font_mono)
        .east_asia(&theme.font_east_asia)
}

fn to_alignment(align: TextAlign) -> AlignmentType {
    match align {
        TextAlign::Left => AlignmentType::Left,
        TextAlign::Center => AlignmentType::Center,
        TextAlign::Right => AlignmentType::Right,
        TextAlign::Justify => AlignmentType::Both,
    }
}

fn make_styled_run(
    text: &str,
    marks: &[TextMark],
    base_size_pt: f32,
    base_color: &str,
    force_italic: bool,
    theme: &ThemeTokens,
) -> Run {
    let mut is_bold = false;
    let mut is_italic = force_italic;
    let mut is_underline = false;
    let mut is_strike = false;
    let mut is_code = false;
    let mut is_highlight = false;
    let mut is_link = false;

    for m in marks {
        match m {
            TextMark::Bold => is_bold = true,
            TextMark::Italic => is_italic = true,
            TextMark::Underline => is_underline = true,
            TextMark::Strike => is_strike = true,
            TextMark::Code => is_code = true,
            TextMark::Highlight => is_highlight = true,
            TextMark::Link { .. } => is_link = true,
        }
    }

    let mut run = Run::new()
        .add_text(text)
        .size(pt_to_half_pt(if is_code {
            (base_size_pt - 0.5).max(8.0)
        } else {
            base_size_pt
        }))
        .fonts(if is_code {
            mono_fonts(theme)
        } else {
            body_fonts(theme)
        })
        .color(if is_link {
            strip_hash(&theme.accent_color)
        } else {
            strip_hash(base_color)
        });

    if is_bold {
        run = run.bold();
    }
    if is_italic {
        run = run.italic();
    }
    if is_underline || is_link {
        run = run.underline("single");
    }
    if is_strike {
        run = run.strike();
    }
    if is_highlight {
        run = run.highlight("yellow");
    } else if is_code {
        run = run.shading(Shading::new().fill(strip_hash(&theme.code_bg_color)));
    }
    run
}

fn append_inlines(
    mut p: Paragraph,
    inlines: &[Inline],
    base_size_pt: f32,
    base_color: &str,
    force_bold: bool,
    force_italic: bool,
    theme: &ThemeTokens,
) -> Paragraph {
    for inline in inlines {
        match inline {
            Inline::LineBreak => {
                p = p.add_run(Run::new().add_break(BreakType::TextWrapping));
            }
            Inline::Text { text, marks } => {
                let mut effective_marks = marks.clone();
                if force_bold && !effective_marks.contains(&TextMark::Bold) {
                    effective_marks.push(TextMark::Bold);
                }

                let link_href = effective_marks.iter().find_map(|m| match m {
                    TextMark::Link { href, .. } => Some(href.as_str()),
                    _ => None,
                });

                let run = make_styled_run(
                    text,
                    &effective_marks,
                    base_size_pt,
                    base_color,
                    force_italic,
                    theme,
                );

                if let Some(href) = link_href {
                    let link = Hyperlink::new(href, HyperlinkType::External).add_run(run);
                    p = p.add_hyperlink(link);
                } else {
                    p = p.add_run(run);
                }
            }
        }
    }
    p
}

fn base_paragraph(theme: &ThemeTokens) -> Paragraph {
    let line_240 = (theme.line_height * 240.0).round() as i32;
    Paragraph::new().line_spacing(
        LineSpacing::new()
            .line(line_240)
            .after(pt_to_twips(6.0) as u32),
    )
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

fn collect_toc_headings(blocks: &[Block], max_depth: u8, out: &mut Vec<(u8, String)>) {
    for block in blocks {
        match &block.kind {
            BlockKind::Heading { level, inlines } if *level <= max_depth => {
                out.push((*level, collect_inlines_plain_text(inlines)));
            }
            BlockKind::List { items, .. } => {
                for item in items {
                    collect_toc_headings(&item.children, max_depth, out);
                }
            }
            BlockKind::Callout { blocks, .. } => {
                collect_toc_headings(blocks, max_depth, out);
            }
            _ => {}
        }
    }
}

fn render_meta_header(mut docx: Docx, doc: &Document, theme: &ThemeTokens) -> Docx {
    let title_p = Paragraph::new()
        .line_spacing(LineSpacing::new().after(pt_to_twips(6.0) as u32))
        .add_run(
            Run::new()
                .add_text(&doc.meta.title)
                .bold()
                .size(pt_to_half_pt(24.0))
                .fonts(body_fonts(theme))
                .color("0F172A"),
        );
    docx = docx.add_paragraph(title_p);

    if let Some(sub) = &doc.meta.subtitle {
        let sub_p = Paragraph::new()
            .line_spacing(LineSpacing::new().after(pt_to_twips(6.0) as u32))
            .add_run(
                Run::new()
                    .add_text(sub)
                    .size(pt_to_half_pt(13.0))
                    .fonts(body_fonts(theme))
                    .color(strip_hash(&theme.muted_color)),
            );
        docx = docx.add_paragraph(sub_p);
    }

    if !doc.meta.authors.is_empty() || doc.meta.date.is_some() {
        let mut parts = Vec::new();
        if !doc.meta.authors.is_empty() {
            parts.push(format!("作者：{}", doc.meta.authors.join("、")));
        }
        if let Some(date) = &doc.meta.date {
            parts.push(format!("日期：{date}"));
        }
        let meta_p = Paragraph::new()
            .line_spacing(LineSpacing::new().after(pt_to_twips(8.0) as u32))
            .add_run(
                Run::new()
                    .add_text(parts.join("    |    "))
                    .size(pt_to_half_pt(9.5))
                    .fonts(body_fonts(theme))
                    .color(strip_hash(&theme.muted_color)),
            );
        docx = docx.add_paragraph(meta_p);
    }

    if let Some(summary) = &doc.meta.summary {
        let cell = TableCell::new()
            .shading(Shading::new().fill("F8FAFC"))
            .set_border(
                TableCellBorder::new(TableCellBorderPosition::Left)
                    .border_type(BorderType::Single)
                    .size(18)
                    .color(strip_hash(&theme.accent_color)),
            )
            .set_border(TableCellBorder::new(TableCellBorderPosition::Top).border_type(BorderType::None))
            .set_border(TableCellBorder::new(TableCellBorderPosition::Right).border_type(BorderType::None))
            .set_border(TableCellBorder::new(TableCellBorderPosition::Bottom).border_type(BorderType::None))
            .add_paragraph(
                Paragraph::new()
                    .line_spacing(LineSpacing::new().line(360))
                    .add_run(
                        Run::new()
                            .add_text(summary)
                            .size(pt_to_half_pt(10.0))
                            .fonts(body_fonts(theme))
                            .color("334155"),
                    ),
            );
        let table = Table::new(vec![TableRow::new(vec![cell])])
            .margins(TableCellMargins::new().margin(120, 180, 120, 180));
        docx = docx.add_table(table);
    }

    docx = docx.add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().after(120)));
    docx
}

fn load_image_bytes(src: &str, base_dir: Option<&Path>) -> Result<Vec<u8>, DocError> {
    if let Some(rest) = src.strip_prefix("data:") {
        let (_, b64) = rest
            .split_once(";base64,")
            .ok_or_else(|| DocError::Render(format!("不支持的 Data URI 格式: {src}")))?;
        return base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| DocError::Render(format!("Data URI Base64 解码失败: {e}")));
    }

    let path = match base_dir {
        Some(base) if !Path::new(src).is_absolute() => base.join(src),
        _ => PathBuf::from(src),
    };
    std::fs::read(&path).map_err(|e| {
        DocError::Render(format!("读取图片 '{}' 失败: {e}", path.display()))
    })
}

fn build_left_accent_box(
    border_hex: &str,
    bg_hex: &str,
    paragraphs: Vec<Paragraph>,
) -> Table {
    let mut cell = TableCell::new()
        .shading(Shading::new().fill(strip_hash(bg_hex)))
        .set_border(
            TableCellBorder::new(TableCellBorderPosition::Left)
                .border_type(BorderType::Single)
                .size(24)
                .color(strip_hash(border_hex)),
        )
        .set_border(TableCellBorder::new(TableCellBorderPosition::Top).border_type(BorderType::None))
        .set_border(TableCellBorder::new(TableCellBorderPosition::Right).border_type(BorderType::None))
        .set_border(TableCellBorder::new(TableCellBorderPosition::Bottom).border_type(BorderType::None));

    for p in paragraphs {
        cell = cell.add_paragraph(p);
    }

    Table::new(vec![TableRow::new(vec![cell])])
        .margins(TableCellMargins::new().margin(120, 180, 120, 180))
}

fn build_table_block(
    headers: &[DocTableRow],
    rows: &[DocTableRow],
    alignments: &[TextAlign],
    theme: &ThemeTokens,
) -> Table {
    // 组合全部行以统一处理 colspan / rowspan 占位
    let mut all_rows: Vec<(bool, &DocTableRow)> = Vec::new();
    for h in headers {
        all_rows.push((true, h));
    }
    for r in rows {
        all_rows.push((false, r));
    }

    let total_rows = all_rows.len();
    let max_cols = all_rows
        .iter()
        .map(|(_, r)| r.cells.iter().map(|c| c.colspan as usize).sum::<usize>())
        .max()
        .unwrap_or(1)
        .max(1);

    // 占用矩阵：occupied[r][c] = Some((colspan, is_header)) 表示已被上方 rowspan 占用
    let mut occupied: Vec<Vec<Option<(u32, bool)>>> = vec![vec![None; max_cols]; total_rows];
    let mut docx_rows = Vec::with_capacity(total_rows);

    for (r_idx, (is_header, row)) in all_rows.iter().enumerate() {
        let mut docx_cells = Vec::new();
        let mut c_idx = 0usize;
        let mut src_iter = row.cells.iter().peekable();

        while c_idx < max_cols {
            if let Some((span, hdr)) = occupied[r_idx][c_idx] {
                let mut cont_cell = TableCell::new()
                    .vertical_merge(VMergeType::Continue)
                    .add_paragraph(Paragraph::new());
                if span > 1 {
                    cont_cell = cont_cell.grid_span(span as usize);
                }
                if hdr {
                    cont_cell = cont_cell.shading(Shading::new().fill(strip_hash(&theme.table_header_bg)));
                }
                docx_cells.push(cont_cell);
                c_idx += span as usize;
                continue;
            }

            if let Some(cell) = src_iter.next() {
                let align = alignments.get(c_idx).copied().unwrap_or(TextAlign::Left);
                let p = Paragraph::new()
                    .align(to_alignment(align))
                    .line_spacing(LineSpacing::new().line(300));
                let p = append_inlines(
                    p,
                    &cell.inlines,
                    (theme.body_font_size_pt - 0.5).max(8.5),
                    &theme.text_color,
                    *is_header,
                    false,
                    theme,
                );

                let mut dc = TableCell::new().add_paragraph(p);
                if cell.colspan > 1 {
                    dc = dc.grid_span(cell.colspan as usize);
                }
                if cell.rowspan > 1 {
                    dc = dc.vertical_merge(VMergeType::Restart);
                    for dr in 1..(cell.rowspan as usize) {
                        if r_idx + dr < total_rows && c_idx < max_cols {
                            occupied[r_idx + dr][c_idx] = Some((cell.colspan, *is_header));
                        }
                    }
                }
                if *is_header {
                    dc = dc.shading(Shading::new().fill(strip_hash(&theme.table_header_bg)));
                } else if r_idx % 2 == 1 {
                    dc = dc.shading(Shading::new().fill(strip_hash(&theme.table_stripe_bg)));
                }
                docx_cells.push(dc);
                c_idx += cell.colspan as usize;
            } else {
                docx_cells.push(TableCell::new().add_paragraph(Paragraph::new()));
                c_idx += 1;
            }
        }

        docx_rows.push(TableRow::new(docx_cells));
    }

    Table::new(docx_rows)
        .margins(TableCellMargins::new().margin(90, 130, 90, 130))
        .set_borders(TableBorders::new())
}

fn render_block(
    mut docx: Docx,
    block: &Block,
    all_blocks: &[Block],
    options: &DocxRenderOptions,
    list_depth: usize,
) -> Result<Docx, DocError> {
    let theme = &options.theme;
    match &block.kind {
        BlockKind::Heading { level, inlines } => {
            let idx = (*level as usize).saturating_sub(1).min(5);
            let size_pt = theme.heading_sizes_pt[idx];
            let p = Paragraph::new()
                .outline_lvl(idx)
                .line_spacing(
                    LineSpacing::new()
                        .before(pt_to_twips(12.0) as u32)
                        .after(pt_to_twips(5.0) as u32),
                );
            let p = append_inlines(p, inlines, size_pt, "0F172A", true, false, theme);
            docx = docx.add_paragraph(p);
        }
        BlockKind::Paragraph {
            align,
            role,
            inlines,
        } => {
            let (size_pt, color, italic, eff_align) = match role {
                ParagraphRole::Normal => (theme.body_font_size_pt, theme.text_color.as_str(), false, *align),
                ParagraphRole::Lead => (theme.body_font_size_pt + 1.5, "334155", false, *align),
                ParagraphRole::Caption => (
                    (theme.body_font_size_pt - 1.5).max(8.5),
                    theme.muted_color.as_str(),
                    true,
                    TextAlign::Center,
                ),
            };
            let p = base_paragraph(theme).align(to_alignment(eff_align));
            let p = append_inlines(p, inlines, size_pt, color, false, italic, theme);
            docx = docx.add_paragraph(p);
        }
        BlockKind::List { kind, items } => {
            let indent_twips = (list_depth as i32 + 1) * 360;
            for (i_idx, item) in items.iter().enumerate() {
                let prefix = match kind {
                    ListKind::Unordered => "•  ".to_string(),
                    ListKind::Ordered => format!("{}.  ", i_idx + 1),
                    ListKind::Task => {
                        if item.checked.unwrap_or(false) {
                            "☑  ".to_string()
                        } else {
                            "☐  ".to_string()
                        }
                    }
                };
                let p = base_paragraph(theme)
                    .indent(Some(indent_twips), None, None, None)
                    .add_run(
                        Run::new()
                            .add_text(prefix)
                            .fonts(body_fonts(theme))
                            .size(pt_to_half_pt(theme.body_font_size_pt))
                            .color(strip_hash(&theme.accent_color)),
                    );
                let p = append_inlines(
                    p,
                    &item.inlines,
                    theme.body_font_size_pt,
                    &theme.text_color,
                    false,
                    false,
                    theme,
                );
                docx = docx.add_paragraph(p);

                for child in &item.children {
                    docx = render_block(docx, child, all_blocks, options, list_depth + 1)?;
                }
            }
        }
        BlockKind::Quote {
            inlines,
            attribution,
        } => {
            let mut ps = Vec::new();
            let p = append_inlines(
                Paragraph::new().line_spacing(LineSpacing::new().line(340)),
                inlines,
                theme.body_font_size_pt,
                "475569",
                false,
                true,
                theme,
            );
            ps.push(p);
            if let Some(attr) = attribution {
                ps.push(
                    Paragraph::new()
                        .align(AlignmentType::Right)
                        .add_run(
                            Run::new()
                                .add_text(format!("— {attr}"))
                                .size(pt_to_half_pt((theme.body_font_size_pt - 1.0).max(8.5)))
                                .fonts(body_fonts(theme))
                                .color(strip_hash(&theme.muted_color)),
                        ),
                );
            }
            docx = docx.add_table(build_left_accent_box(&theme.border_color, "FAFAFA", ps));
            docx = docx.add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().after(80)));
        }
        BlockKind::Callout {
            variant,
            title,
            blocks,
        } => {
            let (tokens, default_title) = match variant {
                CalloutVariant::Info => (&theme.callout_info, "提示"),
                CalloutVariant::Tip => (&theme.callout_tip, "建议"),
                CalloutVariant::Warning => (&theme.callout_warning, "注意"),
                CalloutVariant::Danger => (&theme.callout_danger, "警告"),
            };
            let mut ps = Vec::new();
            let title_text = title.as_deref().unwrap_or(default_title);
            ps.push(
                Paragraph::new()
                    .line_spacing(LineSpacing::new().after(80))
                    .add_run(
                        Run::new()
                            .add_text(title_text)
                            .bold()
                            .size(pt_to_half_pt(theme.body_font_size_pt))
                            .fonts(body_fonts(theme))
                            .color(strip_hash(&tokens.title)),
                    ),
            );
            for child in blocks {
                match &child.kind {
                    BlockKind::Paragraph { inlines, .. } => {
                        ps.push(append_inlines(
                            Paragraph::new().line_spacing(LineSpacing::new().line(320)),
                            inlines,
                            theme.body_font_size_pt,
                            &theme.text_color,
                            false,
                            false,
                            theme,
                        ));
                    }
                    _ => {
                        // 复杂子块回退到外层顺序渲染，保证不丢失内容
                        let text = serde_json::to_string(&child.kind).unwrap_or_default();
                        ps.push(Paragraph::new().add_run(Run::new().add_text(text)));
                    }
                }
            }
            docx = docx.add_table(build_left_accent_box(&tokens.border, &tokens.background, ps));
            docx = docx.add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().after(80)));
        }
        BlockKind::CodeBlock {
            language,
            filename,
            code,
        } => {
            let mut cell = TableCell::new().shading(Shading::new().fill(strip_hash(&theme.code_bg_color)));
            if language
                .as_deref()
                .map(|l| l.eq_ignore_ascii_case("mermaid"))
                .unwrap_or(false)
            {
                cell = cell.add_paragraph(
                    Paragraph::new()
                        .line_spacing(LineSpacing::new().after(80))
                        .add_run(
                            Run::new()
                                .add_text("[Mermaid 图表定义]")
                                .bold()
                                .size(pt_to_half_pt(8.5))
                                .fonts(body_fonts(theme))
                                .color(strip_hash(&theme.accent_color)),
                        ),
                );
            } else if language.is_some() || filename.is_some() {
                let header = format!(
                    "{}{}",
                    filename.as_deref().unwrap_or(""),
                    language
                        .as_deref()
                        .map(|l| format!(" [{l}]"))
                        .unwrap_or_default()
                );
                cell = cell.add_paragraph(
                    Paragraph::new()
                        .line_spacing(LineSpacing::new().after(80))
                        .add_run(
                            Run::new()
                                .add_text(header.trim())
                                .bold()
                                .size(pt_to_half_pt(8.5))
                                .fonts(mono_fonts(theme))
                                .color(strip_hash(&theme.muted_color)),
                        ),
                );
            }
            for line in code.lines() {
                cell = cell.add_paragraph(
                    Paragraph::new()
                        .line_spacing(LineSpacing::new().line(280))
                        .add_run(
                            Run::new()
                                .add_text(if line.is_empty() { " " } else { line })
                                .size(pt_to_half_pt(9.0))
                                .fonts(mono_fonts(theme))
                                .color("111827"),
                        ),
                );
            }
            let table = Table::new(vec![TableRow::new(vec![cell])])
                .margins(TableCellMargins::new().margin(100, 140, 100, 140))
                .set_borders(TableBorders::new());
            docx = docx.add_table(table);
            docx = docx.add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().after(80)));
        }
        BlockKind::Table {
            headers,
            rows,
            alignments,
            col_widths,
            caption,
        } => {
            let mut tbl = build_table_block(headers, rows, alignments, theme);
            if !col_widths.is_empty() {
                let total_px: u32 = col_widths.iter().sum::<u32>().max(1);
                let usable_twips =
                    mm_to_twips((A4_WIDTH_MM - theme.page_margin_mm * 2.0).max(80.0)) as usize;
                let grid: Vec<usize> = col_widths
                    .iter()
                    .map(|w| ((*w as usize) * usable_twips / (total_px as usize)).max(400))
                    .collect();
                tbl = tbl.set_grid(grid);
            }
            docx = docx.add_table(tbl);
            if let Some(cap) = caption {
                docx = docx.add_paragraph(
                    Paragraph::new()
                        .align(AlignmentType::Center)
                        .line_spacing(LineSpacing::new().before(60).after(120))
                        .add_run(
                            Run::new()
                                .add_text(cap)
                                .italic()
                                .size(pt_to_half_pt((theme.body_font_size_pt - 1.5).max(8.5)))
                                .fonts(body_fonts(theme))
                                .color(strip_hash(&theme.muted_color)),
                        ),
                );
            } else {
                docx = docx.add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().after(80)));
            }
        }
        BlockKind::Image {
            src,
            caption,
            width_percent,
            align,
            ..
        } => {
            let bytes = load_image_bytes(src, options.base_dir.as_deref())?;
            let (orig_w, orig_h) = image::ImageReader::new(Cursor::new(&bytes))
                .with_guessed_format()
                .ok()
                .and_then(|r| r.into_dimensions().ok())
                .map(|(w, h)| (w.max(1), h.max(1)))
                .unwrap_or((800, 450));

            let usable_width_mm = (A4_WIDTH_MM - theme.page_margin_mm * 2.0).max(60.0) as f64;
            let pct = width_percent.unwrap_or(85).clamp(1, 100) as f64 / 100.0;
            let target_w_emu = (usable_width_mm * pct * EMU_PER_MM).round() as u32;
            let target_h_emu = ((target_w_emu as f64) * (orig_h as f64) / (orig_w as f64)).round() as u32;

            let pic = Pic::new(&bytes).size(target_w_emu, target_h_emu);
            let p = Paragraph::new()
                .align(to_alignment(*align))
                .add_run(Run::new().add_image(pic));
            docx = docx.add_paragraph(p);

            if let Some(cap) = caption {
                docx = docx.add_paragraph(
                    Paragraph::new()
                        .align(to_alignment(*align))
                        .line_spacing(LineSpacing::new().after(120))
                        .add_run(
                            Run::new()
                                .add_text(cap)
                                .italic()
                                .size(pt_to_half_pt((theme.body_font_size_pt - 1.5).max(8.5)))
                                .fonts(body_fonts(theme))
                                .color(strip_hash(&theme.muted_color)),
                        ),
                );
            }
        }
        BlockKind::Divider => {
            let cell = TableCell::new()
                .set_border(
                    TableCellBorder::new(TableCellBorderPosition::Bottom)
                        .border_type(BorderType::Single)
                        .size(8)
                        .color(strip_hash(&theme.border_color)),
                )
                .set_border(TableCellBorder::new(TableCellBorderPosition::Top).border_type(BorderType::None))
                .set_border(TableCellBorder::new(TableCellBorderPosition::Left).border_type(BorderType::None))
                .set_border(TableCellBorder::new(TableCellBorderPosition::Right).border_type(BorderType::None))
                .add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().line(100)));
            docx = docx.add_table(Table::new(vec![TableRow::new(vec![cell])]));
            docx = docx.add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().after(80)));
        }
        BlockKind::PageBreak => {
            docx = docx.add_paragraph(
                Paragraph::new().add_run(Run::new().add_break(BreakType::Page)),
            );
        }
        BlockKind::Toc { title, max_depth } => {
            let toc_title = title.as_deref().unwrap_or("目录");
            docx = docx.add_paragraph(
                Paragraph::new()
                    .line_spacing(LineSpacing::new().after(80))
                    .add_run(
                        Run::new()
                            .add_text(toc_title)
                            .bold()
                            .size(pt_to_half_pt(13.0))
                            .fonts(body_fonts(theme))
                            .color("0F172A"),
                    ),
            );
            let mut headings = Vec::new();
            collect_toc_headings(all_blocks, *max_depth, &mut headings);
            for (lvl, text) in headings {
                let indent = (lvl.saturating_sub(1) as i32) * 320;
                docx = docx.add_paragraph(
                    Paragraph::new()
                        .indent(Some(indent), None, None, None)
                        .line_spacing(LineSpacing::new().after(40))
                        .add_run(
                            Run::new()
                                .add_text(text)
                                .size(pt_to_half_pt(theme.body_font_size_pt))
                                .fonts(body_fonts(theme))
                                .color(strip_hash(&theme.accent_color)),
                        ),
                );
            }
            docx = docx.add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().after(100)));
        }
        BlockKind::Grid { columns } => {
            let usable_mm = (A4_WIDTH_MM - theme.page_margin_mm * 2.0).max(80.0);
            let total_ratio: f32 = columns.iter().map(|c| c.width_ratio.max(0.05)).sum::<f32>().max(0.1);
            let mut row_cells = Vec::with_capacity(columns.len());
            let mut grid_twips = Vec::with_capacity(columns.len());

            for col in columns {
                let ratio = col.width_ratio.max(0.05) / total_ratio;
                let col_mm = (usable_mm * ratio).max(20.0);
                grid_twips.push(mm_to_twips(col_mm) as usize);

                let mut cell = TableCell::new()
                    .set_border(TableCellBorder::new(TableCellBorderPosition::Top).border_type(BorderType::None))
                    .set_border(TableCellBorder::new(TableCellBorderPosition::Bottom).border_type(BorderType::None))
                    .set_border(TableCellBorder::new(TableCellBorderPosition::Left).border_type(BorderType::None))
                    .set_border(TableCellBorder::new(TableCellBorderPosition::Right).border_type(BorderType::None));

                for child in &col.blocks {
                    match &child.kind {
                        BlockKind::Image { src, caption, .. } => {
                            if let Ok(bytes) = load_image_bytes(src, options.base_dir.as_deref()) {
                                let (ow, oh) = image::ImageReader::new(Cursor::new(&bytes))
                                    .with_guessed_format()
                                    .ok()
                                    .and_then(|r| r.into_dimensions().ok())
                                    .map(|(w, h)| (w.max(1), h.max(1)))
                                    .unwrap_or((800, 450));
                                let w_emu = ((col_mm as f64 - 4.0).max(16.0) * EMU_PER_MM).round() as u32;
                                let h_emu = ((w_emu as f64) * (oh as f64) / (ow as f64)).round() as u32;
                                let pic = Pic::new(&bytes).size(w_emu, h_emu);
                                cell = cell.add_paragraph(
                                    Paragraph::new()
                                        .align(AlignmentType::Center)
                                        .add_run(Run::new().add_image(pic)),
                                );
                                if let Some(cap) = caption {
                                    cell = cell.add_paragraph(
                                        Paragraph::new().align(AlignmentType::Center).add_run(
                                            Run::new()
                                                .add_text(cap)
                                                .italic()
                                                .size(pt_to_half_pt(8.5))
                                                .fonts(body_fonts(theme))
                                                .color(strip_hash(&theme.muted_color)),
                                        ),
                                    );
                                }
                            }
                        }
                        BlockKind::Paragraph { align, inlines, .. } => {
                            let p = append_inlines(
                                Paragraph::new().align(to_alignment(*align)),
                                inlines,
                                theme.body_font_size_pt,
                                &theme.text_color,
                                false,
                                false,
                                theme,
                            );
                            cell = cell.add_paragraph(p);
                        }
                        BlockKind::Heading { inlines, .. } => {
                            let p = append_inlines(
                                Paragraph::new(),
                                inlines,
                                theme.body_font_size_pt + 1.5,
                                "0F172A",
                                true,
                                false,
                                theme,
                            );
                            cell = cell.add_paragraph(p);
                        }
                        _ => {}
                    }
                }
                row_cells.push(cell);
            }

            if !row_cells.is_empty() {
                let tbl = Table::new(vec![TableRow::new(row_cells)])
                    .set_grid(grid_twips)
                    .set_borders(TableBorders::new());
                docx = docx.add_table(tbl);
                docx = docx.add_paragraph(Paragraph::new().line_spacing(LineSpacing::new().after(80)));
            }
        }
    }
    Ok(docx)
}

/// 将结构化 Document 编译为 DOCX 字节流（OOXML zip）。
pub fn render_docx(doc: &Document, options: &DocxRenderOptions) -> Result<Vec<u8>, DocError> {
    validate_document(doc).map_err(DocError::validation)?;

    let margin_mm = match doc
        .meta
        .custom
        .get("page_margins")
        .and_then(|v| v.as_str())
    {
        Some("narrow") => 12.7,
        Some("wide") => 31.8,
        Some("normal") => 25.4,
        _ => options.theme.page_margin_mm,
    };
    let margin = mm_to_twips(margin_mm);
    let mut docx = Docx::new()
        .page_size(mm_to_twips(A4_WIDTH_MM) as u32, mm_to_twips(A4_HEIGHT_MM) as u32)
        .page_margin(
            PageMargin::new()
                .top(margin)
                .bottom(margin)
                .left(margin)
                .right(margin),
        );

    let effective_header = options.header_text.clone().or_else(|| {
        doc.meta
            .custom
            .get("page_header")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    if let Some(hdr) = &effective_header {
        if !hdr.trim().is_empty() {
            let header = Header::new().add_paragraph(
                Paragraph::new().align(AlignmentType::Right).add_run(
                    Run::new()
                        .add_text(hdr)
                        .size(pt_to_half_pt(8.5))
                        .fonts(body_fonts(&options.theme))
                        .color(strip_hash(&options.theme.muted_color)),
                ),
            );
            docx = docx.header(header);
        }
    }

    let effective_footer = options.footer_text.clone().or_else(|| {
        doc.meta
            .custom
            .get("page_footer")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    if let Some(ftr) = &effective_footer {
        if !ftr.trim().is_empty() {
            let footer = Footer::new().add_paragraph(
                Paragraph::new().align(AlignmentType::Center).add_run(
                    Run::new()
                        .add_text(ftr)
                        .size(pt_to_half_pt(8.5))
                        .fonts(body_fonts(&options.theme))
                        .color(strip_hash(&options.theme.muted_color)),
                ),
            );
            docx = docx.footer(footer);
        }
    }

    docx = render_meta_header(docx, doc, &options.theme);
    for block in &doc.blocks {
        docx = render_block(docx, block, &doc.blocks, options, 0)?;
    }

    let mut buf = Cursor::new(Vec::new());
    docx.build()
        .pack(&mut buf)
        .map_err(|e| DocError::Render(format!("DOCX 打包失败: {e}")))?;
    Ok(buf.into_inner())
}
