pub mod error;
pub mod export;
pub mod model;
pub mod patch;
pub mod schema;
pub mod templates;
pub mod theme;
pub mod validate;

pub use error::{DocError, ValidationIssue};
pub use export::export_json;
pub use model::*;
pub use patch::{apply_patch, DocPatchOp};
pub use schema::generate_json_schema;
pub use templates::{build_structural_template, list_structural_templates, StructuralTemplateMeta};
pub use theme::{CalloutColorTokens, ThemeTokens};
pub use validate::{canonicalize_document, validate_document};

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_doc() -> Document {
        Document {
            schema_version: CURRENT_SCHEMA_VERSION.to_string(),
            doc_id: "doc-test-001".to_string(),
            rev: 1,
            meta: DocumentMeta {
                title: "测试文档".to_string(),
                ..Default::default()
            },
            blocks: vec![
                Block::new(
                    "b1",
                    BlockKind::Heading {
                        level: 1,
                        inlines: vec![Inline::plain("第一章")],
                    },
                ),
                Block::new(
                    "b2",
                    BlockKind::Paragraph {
                        align: TextAlign::Left,
                        role: ParagraphRole::Normal,
                        inlines: vec![Inline::with_marks(
                            "点击这里",
                            vec![TextMark::Link {
                                href: "https://example.com".to_string(),
                                title: None,
                            }],
                        )],
                    },
                ),
            ],
        }
    }

    #[test]
    fn canonicalize_fills_missing_ids_and_metadata() {
        let mut doc = Document {
            schema_version: String::new(),
            doc_id: String::new(),
            rev: 0,
            meta: DocumentMeta {
                title: "自动补全".to_string(),
                ..Default::default()
            },
            blocks: vec![
                Block::new(
                    "",
                    BlockKind::Callout {
                        variant: CalloutVariant::Info,
                        title: None,
                        blocks: vec![Block::new(
                            "",
                            BlockKind::Paragraph {
                                align: TextAlign::Left,
                                role: ParagraphRole::Normal,
                                inlines: vec![Inline::plain("嵌套块")],
                            },
                        )],
                    },
                ),
            ],
        };

        canonicalize_document(&mut doc);
        assert_eq!(doc.schema_version, "1.0");
        assert!(!doc.doc_id.is_empty());
        assert_eq!(doc.rev, 1);
        assert!(!doc.blocks[0].id.is_empty());
        if let BlockKind::Callout { blocks, .. } = &doc.blocks[0].kind {
            assert!(!blocks[0].id.is_empty());
            assert_ne!(blocks[0].id, doc.blocks[0].id);
        } else {
            panic!("unexpected block kind");
        }
        assert!(validate_document(&doc).is_ok());
    }

    #[test]
    fn validate_catches_duplicate_id_and_dangerous_link() {
        let mut doc = sample_doc();
        doc.blocks[1].id = "b1".to_string();
        if let BlockKind::Paragraph { inlines, .. } = &mut doc.blocks[1].kind {
            inlines.push(Inline::with_marks(
                "xss",
                vec![TextMark::Link {
                    href: "  JaVaScRiPt:alert(1)".to_string(),
                    title: None,
                }],
            ));
        }
        let err = validate_document(&doc).expect_err("should fail validation");
        assert!(err.iter().any(|i| i.path == "blocks[1].id"));
        assert!(err.iter().any(|i| i.path.contains("href")));
    }

    #[test]
    fn export_json_and_schema_work() {
        let doc = sample_doc();
        let json = export_json(&doc, true).expect("export json");
        assert!(json.contains("测试文档"));

        let schema = generate_json_schema();
        assert_eq!(schema["title"], "Document");
        assert!(schema["properties"]["blocks"].is_object());
        let schema_str = serde_json::to_string(&schema).expect("serialize schema");
        assert!(schema_str.contains("\"heading\""));
        assert!(schema_str.contains("\"paragraph\""));
    }

    #[test]
    fn apply_patch_supports_crud_optimistic_lock_and_rollback() {
        let mut doc = sample_doc();
        let rev2 = apply_patch(
            &mut doc,
            Some(1),
            vec![
                DocPatchOp::UpdateMeta {
                    title: Some("新标题".to_string()),
                    subtitle: None,
                    authors: None,
                    date: None,
                    summary: None,
                },
                DocPatchOp::AppendBlock {
                    block: Block::new("b3", BlockKind::Divider),
                },
                DocPatchOp::InsertBlockAfter {
                    after_block_id: Some("b1".to_string()),
                    block: Block::new(
                        "b1_5",
                        BlockKind::Paragraph {
                            align: TextAlign::Left,
                            role: ParagraphRole::Normal,
                            inlines: vec![Inline::plain("插入段落")],
                        },
                    ),
                },
            ],
        )
        .expect("patch should succeed");
        assert_eq!(rev2, 2);
        assert_eq!(doc.meta.title, "新标题");
        assert_eq!(doc.blocks.len(), 4);
        assert_eq!(doc.blocks[1].id, "b1_5");

        // 乐观锁冲突
        let conflict = apply_patch(
            &mut doc,
            Some(1),
            vec![DocPatchOp::DeleteBlock {
                block_id: "b3".to_string(),
            }],
        );
        assert!(matches!(conflict, Err(DocError::Conflict { .. })));
        assert_eq!(doc.blocks.len(), 4);

        // 事务回滚：第一条成功，第二条找不到目标块，整批回滚
        let rollback = apply_patch(
            &mut doc,
            Some(2),
            vec![
                DocPatchOp::DeleteBlock {
                    block_id: "b3".to_string(),
                },
                DocPatchOp::DeleteBlock {
                    block_id: "non_existent".to_string(),
                },
            ],
        );
        assert!(matches!(rollback, Err(DocError::NotFound(_))));
        assert_eq!(doc.blocks.len(), 4);
    }

    #[test]
    fn patch_renamed_id_cannot_be_used_by_later_operation() {
        let mut doc = sample_doc();
        let before = doc.clone();
        let result = apply_patch(&mut doc, Some(1), vec![
            DocPatchOp::UpdateBlock { block_id: "b1".into(), block: Block::new("renamed", BlockKind::Divider) },
            DocPatchOp::DeleteBlock { block_id: "b1".into() },
        ]);
        assert!(matches!(result, Err(DocError::NotFound(_))));
        assert_eq!(doc, before);
    }

    #[test]
    fn patch_rejects_duplicate_ids_before_following_operations() {
        let mut doc = sample_doc();
        let before = doc.clone();
        let result = apply_patch(&mut doc, Some(1), vec![
            DocPatchOp::AppendBlock { block: Block::new("b1", BlockKind::Divider) },
            DocPatchOp::DeleteBlock { block_id: "b1".into() },
        ]);
        assert!(matches!(result, Err(DocError::Validation(_))));
        assert_eq!(doc, before);
    }

    #[test]
    fn structural_templates_build_and_validate() {
        let list = list_structural_templates();
        assert_eq!(list.len(), 4);
        for item in list {
            let doc = build_structural_template(&item.id).expect("template exists");
            assert!(validate_document(&doc).is_ok(), "template {} invalid", item.id);
        }
    }
}
