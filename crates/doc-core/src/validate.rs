use crate::error::ValidationIssue;
use crate::model::{Block, BlockKind, Document, Inline, TextMark, CURRENT_SCHEMA_VERSION};
use std::collections::HashSet;
use uuid::Uuid;

fn new_short_id() -> String {
    let raw = Uuid::new_v4().simple().to_string();
    format!("blk_{}", &raw[..12])
}

fn canonicalize_blocks(blocks: &mut [Block], seen: &mut HashSet<String>) {
    for block in blocks {
        if block.id.trim().is_empty() || seen.contains(&block.id) {
            let mut candidate = new_short_id();
            while seen.contains(&candidate) {
                candidate = new_short_id();
            }
            block.id = candidate;
        }
        seen.insert(block.id.clone());

        match &mut block.kind {
            BlockKind::List { items, .. } => {
                for item in items {
                    canonicalize_blocks(&mut item.children, seen);
                }
            }
            BlockKind::Callout { blocks, .. } => {
                canonicalize_blocks(blocks, seen);
            }
            BlockKind::Grid { columns } => {
                for col in columns {
                    canonicalize_blocks(&mut col.blocks, seen);
                }
            }
            _ => {}
        }
    }
}

/// 规范化文档：自动补全缺失的元信息和唯一的块与批注 ID。
pub fn canonicalize_document(doc: &mut Document) {
    if doc.schema_version.trim().is_empty() {
        doc.schema_version = CURRENT_SCHEMA_VERSION.to_string();
    }
    if doc.doc_id.trim().is_empty() {
        doc.doc_id = Uuid::new_v4().to_string();
    }
    if doc.rev == 0 {
        doc.rev = 1;
    }
    let mut seen = HashSet::new();
    canonicalize_blocks(&mut doc.blocks, &mut seen);

    // Reserve explicit IDs, including those appearing later, before generating IDs.
    let reserved: HashSet<String> = doc.annotations.iter()
        .filter(|ann| !ann.id.trim().is_empty())
        .map(|ann| ann.id.clone())
        .collect();
    let mut seen = HashSet::new();
    for ann in &mut doc.annotations {
        if ann.id.trim().is_empty() || seen.contains(&ann.id) {
            loop {
                let raw = Uuid::new_v4().simple().to_string();
                let candidate = format!("ann_{}", &raw[..12]);
                if !reserved.contains(&candidate) && !seen.contains(&candidate) {
                    ann.id = candidate;
                    break;
                }
            }
        }
        seen.insert(ann.id.clone());
    }
}

fn is_dangerous_uri(href: &str) -> bool {
    let trimmed = href.trim_start().to_ascii_lowercase();
    trimmed.starts_with("javascript:") || trimmed.starts_with("vbscript:")
}

fn validate_inlines(inlines: &[Inline], base_path: &str, issues: &mut Vec<ValidationIssue>) {
    for (idx, inline) in inlines.iter().enumerate() {
        if let Inline::Text { marks, .. } = inline {
            for (m_idx, mark) in marks.iter().enumerate() {
                if let TextMark::Link { href, .. } = mark {
                    let link_path = format!("{base_path}[{idx}].marks[{m_idx}].href");
                    if href.trim().is_empty() {
                        issues.push(ValidationIssue::new(link_path, "超链接 href 不能为空"));
                    } else if is_dangerous_uri(href) {
                        issues.push(ValidationIssue::new(
                            link_path,
                            "超链接不允许使用 javascript: 或 vbscript: 协议",
                        ));
                    }
                }
            }
        }
    }
}

fn validate_blocks(
    blocks: &[Block],
    base_path: &str,
    seen_ids: &mut HashSet<String>,
    issues: &mut Vec<ValidationIssue>,
) {
    for (idx, block) in blocks.iter().enumerate() {
        let block_path = format!("{base_path}[{idx}]");
        if block.id.trim().is_empty() {
            issues.push(ValidationIssue::new(
                format!("{block_path}.id"),
                "Block id 不能为空",
            ));
        } else if !seen_ids.insert(block.id.clone()) {
            issues.push(ValidationIssue::new(
                format!("{block_path}.id"),
                format!("检测到重复的 Block id: '{}'", block.id),
            ));
        }

        match &block.kind {
            BlockKind::Heading { level, inlines } => {
                if !(1..=6).contains(level) {
                    issues.push(ValidationIssue::new(
                        format!("{block_path}.level"),
                        format!("标题级别必须在 1..=6 之间，当前为 {level}"),
                    ));
                }
                validate_inlines(inlines, &format!("{block_path}.inlines"), issues);
            }
            BlockKind::Paragraph { inlines, .. } => {
                validate_inlines(inlines, &format!("{block_path}.inlines"), issues);
            }
            BlockKind::List { items, .. } => {
                for (i_idx, item) in items.iter().enumerate() {
                    let item_path = format!("{block_path}.items[{i_idx}]");
                    validate_inlines(&item.inlines, &format!("{item_path}.inlines"), issues);
                    validate_blocks(
                        &item.children,
                        &format!("{item_path}.children"),
                        seen_ids,
                        issues,
                    );
                }
            }
            BlockKind::Quote { inlines, .. } => {
                validate_inlines(inlines, &format!("{block_path}.inlines"), issues);
            }
            BlockKind::Callout { blocks, .. } => {
                validate_blocks(blocks, &format!("{block_path}.blocks"), seen_ids, issues);
            }
            BlockKind::CodeBlock { .. } => {}
            BlockKind::Table { headers, rows, .. } => {
                for (r_idx, row) in headers.iter().enumerate() {
                    let row_path = format!("{block_path}.headers[{r_idx}]");
                    if row.cells.is_empty() {
                        issues.push(ValidationIssue::new(
                            format!("{row_path}.cells"),
                            "表头行不能为空",
                        ));
                    }
                    for (c_idx, cell) in row.cells.iter().enumerate() {
                        let cell_path = format!("{row_path}.cells[{c_idx}]");
                        if cell.colspan < 1 || cell.rowspan < 1 {
                            issues.push(ValidationIssue::new(
                                &cell_path,
                                "单元格 colspan 与 rowspan 必须 >= 1",
                            ));
                        }
                        validate_inlines(&cell.inlines, &format!("{cell_path}.inlines"), issues);
                    }
                }
                for (r_idx, row) in rows.iter().enumerate() {
                    let row_path = format!("{block_path}.rows[{r_idx}]");
                    if row.cells.is_empty() {
                        issues.push(ValidationIssue::new(
                            format!("{row_path}.cells"),
                            "表格数据行不能为空",
                        ));
                    }
                    for (c_idx, cell) in row.cells.iter().enumerate() {
                        let cell_path = format!("{row_path}.cells[{c_idx}]");
                        if cell.colspan < 1 || cell.rowspan < 1 {
                            issues.push(ValidationIssue::new(
                                &cell_path,
                                "单元格 colspan 与 rowspan 必须 >= 1",
                            ));
                        }
                        validate_inlines(&cell.inlines, &format!("{cell_path}.inlines"), issues);
                    }
                }
            }
            BlockKind::Image {
                src, width_percent, ..
            } => {
                if src.trim().is_empty() {
                    issues.push(ValidationIssue::new(
                        format!("{block_path}.src"),
                        "图片 src 不能为空",
                    ));
                }
                if let Some(wp) = width_percent {
                    if !(1..=100).contains(wp) {
                        issues.push(ValidationIssue::new(
                            format!("{block_path}.width_percent"),
                            format!("图片宽度百分比必须在 1..=100 之间，当前为 {wp}"),
                        ));
                    }
                }
            }
            BlockKind::Divider | BlockKind::PageBreak => {}
            BlockKind::Toc { max_depth, .. } => {
                if !(1..=6).contains(max_depth) {
                    issues.push(ValidationIssue::new(
                        format!("{block_path}.max_depth"),
                        format!("目录最大层级必须在 1..=6 之间，当前为 {max_depth}"),
                    ));
                }
            }
            BlockKind::Grid { columns } => {
                for (c_idx, col) in columns.iter().enumerate() {
                    validate_blocks(
                        &col.blocks,
                        &format!("{block_path}.columns[{c_idx}].blocks"),
                        seen_ids,
                        issues,
                    );
                }
            }
        }
    }
}

/// 校验文档协议合法性，返回精确路径错误列表。
pub fn validate_document(doc: &Document) -> Result<(), Vec<ValidationIssue>> {
    let mut issues = Vec::new();
    if doc.schema_version != CURRENT_SCHEMA_VERSION {
        issues.push(ValidationIssue::new(
            "schema_version",
            format!(
                "不支持的 schema_version: '{}'，当前仅支持 '{}'",
                doc.schema_version, CURRENT_SCHEMA_VERSION
            ),
        ));
    }

    let mut seen_ids = HashSet::new();
    validate_blocks(&doc.blocks, "blocks", &mut seen_ids, &mut issues);

    let mut annotation_ids = HashSet::new();
    for (idx, ann) in doc.annotations.iter().enumerate() {
        let path = format!("annotations[{idx}]");
        if ann.id.trim().is_empty() {
            issues.push(ValidationIssue::new(format!("{path}.id"), "批注 id 不能为空"));
        } else if !annotation_ids.insert(&ann.id) {
            issues.push(ValidationIssue::new(format!("{path}.id"), format!("检测到重复的批注 id: '{}'", ann.id)));
        }
        if ann.block_id.trim().is_empty() {
            issues.push(ValidationIssue::new(format!("{path}.block_id"), "批注 block_id 不能为空"));
        }
        if ann.comment.trim().is_empty() {
            issues.push(ValidationIssue::new(format!("{path}.comment"), "批注内容不能为空"));
        }
        // A deleted block can leave an annotation behind; it remains editable.
    }

    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}
