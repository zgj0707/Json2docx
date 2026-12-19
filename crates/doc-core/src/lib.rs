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
            annotations: Vec::new(),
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
            annotations: Vec::new(),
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

    fn annotation(id: &str, block_id: &str) -> DocAnnotation {
        DocAnnotation {
            id: id.into(), block_id: block_id.into(), quote: "selected text".into(),
            prefix: Some("before".into()), suffix: Some("after".into()),
            comment: "Review this".into(), status: AnnotationStatus::Open,
            resolution: None, created_at_ms: 0, updated_at_ms: 0,
        }
    }

    #[test]
    fn annotations_canonicalize_validate_and_allow_dangling_targets() {
        let mut doc = sample_doc();
        doc.annotations = vec![annotation("same", "b1"), annotation("same", "deleted"), annotation("", "deleted")];
        canonicalize_document(&mut doc);
        assert_eq!(doc.annotations[0].id, "same");
        for ann in &doc.annotations[1..] {
            assert_eq!(ann.id.len(), 16);
            assert!(ann.id.starts_with("ann_"));
            assert!(ann.id[4..].bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert_ne!(doc.annotations[1].id, doc.annotations[2].id);
        assert!(validate_document(&doc).is_ok(), "dangling annotations must be accepted");

        doc.annotations[0].id.clear();
        doc.annotations[0].block_id = "  ".into();
        doc.annotations[0].comment = " \n ".into();
        doc.annotations[2].id = doc.annotations[1].id.clone();
        let issues = validate_document(&doc).unwrap_err();
        for path in ["annotations[0].id", "annotations[0].block_id", "annotations[0].comment", "annotations[2].id"] {
            assert!(issues.iter().any(|issue| issue.path == path), "missing {path}");
        }
    }

    #[test]
    fn annotation_json_defaults_and_without_annotations_preserve_original() {
        let mut doc = sample_doc();
        let legacy = serde_json::to_value(&doc).unwrap();
        assert!(legacy.get("annotations").is_none());
        assert!(serde_json::from_value::<Document>(legacy).unwrap().annotations.is_empty());
        let minimal: DocAnnotation = serde_json::from_value(serde_json::json!({
            "block_id": "b1", "comment": "Review"
        })).unwrap();
        assert_eq!(minimal.status, AnnotationStatus::Open);
        assert_eq!(minimal.created_at_ms, 0);
        doc.annotations.push(annotation("a1", "b1"));
        let original = doc.clone();
        let clean = doc.without_annotations();
        assert_eq!(doc, original);
        assert!(clean.annotations.is_empty());
        assert_eq!(clean.blocks, original.blocks);
        assert_eq!(clean.meta, original.meta);
        assert!(serde_json::to_value(&clean).unwrap().get("annotations").is_none());
    }

    #[test]
    fn annotation_patch_crud_nullable_resolution_and_timestamps() {
        let mut doc = sample_doc();
        apply_patch(&mut doc, Some(1), vec![DocPatchOp::AddAnnotation { annotation: annotation("a1", "b1") }]).unwrap();
        assert_eq!(doc.rev, 2);
        assert!(doc.annotations[0].created_at_ms > 0);
        assert!(doc.annotations[0].updated_at_ms >= doc.annotations[0].created_at_ms);

        let update: DocPatchOp = serde_json::from_value(serde_json::json!({
            "op": "update_annotation", "annotation_id": "a1", "comment": "Revised",
            "status": "resolved", "resolution": "Fixed"
        })).unwrap();
        apply_patch(&mut doc, Some(2), vec![update]).unwrap();
        assert_eq!(doc.annotations[0].comment, "Revised");
        assert_eq!(doc.annotations[0].status, AnnotationStatus::Resolved);
        assert_eq!(doc.annotations[0].resolution.as_deref(), Some("Fixed"));
        let unchanged: DocPatchOp = serde_json::from_value(serde_json::json!({"op":"update_annotation", "annotation_id":"a1"})).unwrap();
        assert!(serde_json::to_value(&unchanged).unwrap().get("resolution").is_none());
        apply_patch(&mut doc, Some(3), vec![unchanged]).unwrap();
        assert_eq!(doc.annotations[0].resolution.as_deref(), Some("Fixed"));
        let clear: DocPatchOp = serde_json::from_value(serde_json::json!({"op":"update_annotation", "annotation_id":"a1", "resolution":null})).unwrap();
        assert!(serde_json::to_value(&clear).unwrap()["resolution"].is_null());
        apply_patch(&mut doc, Some(4), vec![clear]).unwrap();
        assert!(doc.annotations[0].resolution.is_none());
        apply_patch(&mut doc, Some(5), vec![
            DocPatchOp::DeleteBlock { block_id: "b1".into() },
            DocPatchOp::ResolveAnnotation { annotation_id: "a1".into(), resolution: Some("Done".into()) },
        ]).unwrap();
        assert_eq!(doc.annotations[0].resolution.as_deref(), Some("Done"));
        apply_patch(&mut doc, Some(6), vec![DocPatchOp::DeleteAnnotation { annotation_id: "a1".into() }]).unwrap();
        assert!(doc.annotations.is_empty());
        apply_patch(&mut doc, Some(7), vec![DocPatchOp::AddAnnotation { annotation: annotation("", "deleted") }]).unwrap();
        assert!(doc.annotations[0].id.starts_with("ann_"));
    }

    #[test]
    fn annotation_patch_rolls_back_on_duplicate_invalid_missing_or_stale_revision() {
        let mut doc = sample_doc();
        doc.annotations.push(annotation("a1", "b1"));
        let before = doc.clone();
        let duplicate = apply_patch(&mut doc, Some(1), vec![
            DocPatchOp::AddAnnotation { annotation: annotation("a1", "b2") },
            DocPatchOp::DeleteAnnotation { annotation_id: "a1".into() },
        ]);
        assert!(matches!(duplicate, Err(DocError::Validation(_))));
        assert_eq!(doc, before);
        let invalid = apply_patch(&mut doc, Some(1), vec![DocPatchOp::UpdateAnnotation {
            annotation_id: "a1".into(), comment: Some("  ".into()), status: None, resolution: None,
        }]);
        assert!(matches!(invalid, Err(DocError::Validation(_))));
        assert_eq!(doc, before);
        let missing = apply_patch(&mut doc, Some(1), vec![
            DocPatchOp::DeleteAnnotation { annotation_id: "a1".into() },
            DocPatchOp::ResolveAnnotation { annotation_id: "missing".into(), resolution: None },
        ]);
        assert!(matches!(missing, Err(DocError::NotFound(_))));
        assert_eq!(doc, before);
        let stale = apply_patch(&mut doc, Some(0), vec![DocPatchOp::DeleteAnnotation { annotation_id: "a1".into() }]);
        assert!(matches!(stale, Err(DocError::Conflict { .. })));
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
