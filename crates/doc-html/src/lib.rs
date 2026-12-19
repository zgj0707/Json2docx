pub mod css;
pub mod render;

pub use render::{render_html, HtmlMode, HtmlRenderOptions};

#[cfg(test)]
mod tests {
    use super::*;
    use doc_core::*;

    fn sample_doc_with_xss_and_toc() -> Document {
        Document {
            schema_version: CURRENT_SCHEMA_VERSION.to_string(),
            doc_id: "doc-html-001".to_string(),
            rev: 1,
            annotations: Vec::new(),
            meta: DocumentMeta {
                title: "HTML 渲染测试 <script>alert(1)</script>".to_string(),
                subtitle: Some("副标题".to_string()),
                authors: vec!["林鸢".to_string()],
                date: Some("2026-12-18".to_string()),
                summary: Some("摘要内容".to_string()),
                ..Default::default()
            },
            blocks: vec![
                Block::new(
                    "toc1",
                    BlockKind::Toc {
                        title: Some("目录".to_string()),
                        max_depth: 3,
                    },
                ),
                Block::new(
                    "h1",
                    BlockKind::Heading {
                        level: 1,
                        inlines: vec![Inline::plain("第一章：核心架构")],
                    },
                ),
                Block::new(
                    "p1",
                    BlockKind::Paragraph {
                        align: TextAlign::Left,
                        role: ParagraphRole::Normal,
                        inlines: vec![Inline::with_marks(
                            "<b>不该执行</b>",
                            vec![TextMark::Bold, TextMark::Highlight],
                        )],
                    },
                ),
            ],
        }
    }

    #[test]
    fn standalone_escapes_xss_and_renders_toc() {
        let doc = sample_doc_with_xss_and_toc();
        let html = render_html(&doc, &HtmlRenderOptions::default()).expect("render standalone");
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("&lt;b&gt;不该执行&lt;/b&gt;"));
        assert!(html.contains("href=\"#blk-h1\""));
        assert!(html.contains("id=\"blk-h1\""));
    }

    #[test]
    fn fragment_mode_omits_doctype() {
        let doc = sample_doc_with_xss_and_toc();
        let opts = HtmlRenderOptions {
            mode: HtmlMode::Fragment,
            ..Default::default()
        };
        let frag = render_html(&doc, &opts).expect("render fragment");
        assert!(frag.starts_with("<article class=\"doc-sheet\">"));
        assert!(!frag.contains("<!DOCTYPE html>"));
    }
}
