use crate::error::DocError;
use crate::model::{Block, BlockKind, Document};
use crate::validate::{canonicalize_document, validate_document};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

fn ensure_unique_explicit_ids(blocks: &[Block], seen: &mut HashSet<String>) -> Result<(), DocError> {
    for block in blocks {
        if !block.id.trim().is_empty() && !seen.insert(block.id.clone()) {
            return Err(DocError::validation(vec![crate::error::ValidationIssue::new(
                "blocks", format!("检测到重复的 Block id: '{}'", block.id),
            )]));
        }
        match &block.kind {
            BlockKind::List { items, .. } => for item in items { ensure_unique_explicit_ids(&item.children, seen)?; },
            BlockKind::Callout { blocks, .. } => ensure_unique_explicit_ids(blocks, seen)?,
            BlockKind::Grid { columns } => for column in columns { ensure_unique_explicit_ids(&column.blocks, seen)?; },
            _ => {}
        }
    }
    Ok(())
}

/// 局部精准修改原子操作（供 AI Agent 与协同引擎调用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DocPatchOp {
    UpdateMeta {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        subtitle: Option<Option<String>>,
        #[serde(default)]
        authors: Option<Vec<String>>,
        #[serde(default)]
        date: Option<Option<String>>,
        #[serde(default)]
        summary: Option<Option<String>>,
    },
    UpdateBlock {
        block_id: String,
        block: Block,
    },
    InsertBlockAfter {
        #[serde(default)]
        after_block_id: Option<String>,
        block: Block,
    },
    AppendBlock {
        block: Block,
    },
    DeleteBlock {
        block_id: String,
    },
}

/// 事务性应用一组局部 Patch：带 `base_rev` 乐观锁校验与失败自动回滚。
pub fn apply_patch(
    doc: &mut Document,
    base_rev: Option<u64>,
    ops: Vec<DocPatchOp>,
) -> Result<u64, DocError> {
    if let Some(expected) = base_rev {
        if expected != doc.rev {
            return Err(DocError::Conflict {
                expected_rev: expected,
                current_rev: doc.rev,
            });
        }
    }

    let mut candidate = doc.clone();

    for op in ops {
        match op {
            DocPatchOp::UpdateMeta {
                title,
                subtitle,
                authors,
                date,
                summary,
            } => {
                if let Some(t) = title {
                    candidate.meta.title = t;
                }
                if let Some(sub) = subtitle {
                    candidate.meta.subtitle = sub;
                }
                if let Some(auth) = authors {
                    candidate.meta.authors = auth;
                }
                if let Some(d) = date {
                    candidate.meta.date = d;
                }
                if let Some(sum) = summary {
                    candidate.meta.summary = sum;
                }
            }
            DocPatchOp::UpdateBlock { block_id, mut block } => {
                let pos = candidate.blocks.iter().position(|b| b.id == block_id)
                .ok_or_else(|| DocError::NotFound(format!("未找到 block_id: '{block_id}'")))?;
                if block.id.trim().is_empty() {
                    block.id = block_id;
                }
                candidate.blocks[pos] = block;
            }
            DocPatchOp::InsertBlockAfter {
                after_block_id,
                block,
            } => {
                if let Some(after_id) = after_block_id {
                    let pos = candidate.blocks.iter().position(|b| b.id == after_id)
                    .ok_or_else(|| {
                        DocError::NotFound(format!("未找到 after_block_id: '{after_id}'"))
                    })?;
                    candidate.blocks.insert(pos + 1, block);
                } else {
                    candidate.blocks.insert(0, block);
                }
            }
            DocPatchOp::AppendBlock { block } => {
                candidate.blocks.push(block);
            }
            DocPatchOp::DeleteBlock { block_id } => {
                let pos = candidate.blocks.iter().position(|b| b.id == block_id)
                .ok_or_else(|| DocError::NotFound(format!("未找到 block_id: '{block_id}'")))?;
                candidate.blocks.remove(pos);
            }
        }
        ensure_unique_explicit_ids(&candidate.blocks, &mut HashSet::new())?;
    }

    canonicalize_document(&mut candidate);
    validate_document(&candidate).map_err(DocError::validation)?;
    candidate.rev = doc.rev.saturating_add(1);
    *doc = candidate;
    Ok(doc.rev)
}
