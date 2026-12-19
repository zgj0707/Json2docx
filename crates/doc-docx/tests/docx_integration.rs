use base64::Engine;
use doc_core::*;
use doc_docx::{render_docx, DocxRenderOptions};
use std::io::{Cursor, Read};
use zip::ZipArchive;

fn minimal_png_data_uri() -> String {
    let mut img = image::RgbaImage::new(64, 32);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = if (x + y) % 2 == 0 {
            image::Rgba([37, 99, 235, 255])
        } else {
            image::Rgba([239, 246, 255, 255])
        };
    }
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .expect("encode png");
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    format!("data:image/png;base64,{b64}")
}

#[test]
fn docx_contains_chinese_fonts_spans_image_and_page_break() {
    let doc = Document {
        schema_version: CURRENT_SCHEMA_VERSION.to_string(),
        doc_id: "doc-int-001".to_string(),
        rev: 1,
        annotations: Vec::new(),
        meta: DocumentMeta {
            title: "DOCX 集成验收测试".to_string(),
            subtitle: Some("中英文混排与 OOXML 结构验证".to_string()),
            authors: vec!["林鸢".to_string()],
            date: Some("2026-12-18".to_string()),
            summary: Some("验证中文东亚字体、合并单元格、图片嵌入与分页符。".to_string()),
            ..Default::default()
        },
        blocks: vec![
            Block::new(
                "toc",
                BlockKind::Toc {
                    title: Some("目录".to_string()),
                    max_depth: 3,
                },
            ),
            Block::new(
                "h1",
                BlockKind::Heading {
                    level: 1,
                    inlines: vec![Inline::plain("一、核心能力验证")],
                },
            ),
            Block::new(
                "p1",
                BlockKind::Paragraph {
                    align: TextAlign::Left,
                    role: ParagraphRole::Normal,
                    inlines: vec![
                        Inline::plain("常规正文 "),
                        Inline::with_marks("加粗", vec![TextMark::Bold]),
                        Inline::with_marks("高亮", vec![TextMark::Highlight]),
                        Inline::with_marks(
                            "外链",
                            vec![TextMark::Link {
                                href: "https://example.com".to_string(),
                                title: None,
                            }],
                        ),
                    ],
                },
            ),
            Block::new(
                "tbl",
                BlockKind::Table {
                    headers: vec![TableRow {
                        cells: vec![
                            TableCell {
                                inlines: vec![Inline::plain("合并表头")],
                                colspan: 2,
                                rowspan: 1,
                            },
                            TableCell::text("指标"),
                        ],
                    }],
                    rows: vec![
                        TableRow {
                            cells: vec![
                                TableCell {
                                    inlines: vec![Inline::plain("跨两行")],
                                    colspan: 1,
                                    rowspan: 2,
                                },
                                TableCell::text("A1"),
                                TableCell::text("100%"),
                            ],
                        },
                        TableRow {
                            cells: vec![TableCell::text("A2"), TableCell::text("99%")],
                        },
                    ],
                    alignments: vec![TextAlign::Center, TextAlign::Left, TextAlign::Right],
                    col_widths: Vec::new(),
                    caption: Some("跨行列合并测试表".to_string()),
                },
            ),
            Block::new(
                "img",
                BlockKind::Image {
                    src: minimal_png_data_uri(),
                    alt: Some("测试图".to_string()),
                    caption: Some("内嵌 PNG 图片".to_string()),
                    width_percent: Some(50),
                    align: TextAlign::Center,
                },
            ),
            Block::new("pb", BlockKind::PageBreak),
        ],
    };

    let bytes = render_docx(&doc, &DocxRenderOptions::default()).expect("render docx");
    assert!(!bytes.is_empty());

    let mut archive = ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
    let mut has_media = false;
    let mut doc_xml = String::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).expect("zip entry");
        let name = file.name().to_string();
        if name.starts_with("word/media/") {
            has_media = true;
        }
        if name == "word/document.xml" {
            file.read_to_string(&mut doc_xml).expect("read document.xml");
        }
    }

    assert!(has_media, "DOCX 应包含 word/media/ 图片文件");
    assert!(doc_xml.contains("DOCX 集成验收测试"));
    assert!(doc_xml.contains("Microsoft YaHei"));
    assert!(doc_xml.contains("gridSpan"));
    assert!(doc_xml.contains("vMerge"));
    assert!(doc_xml.contains("type=\"page\"") || doc_xml.contains("w:type=\"page\""));
}
