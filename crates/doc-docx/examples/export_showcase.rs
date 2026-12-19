use doc_core::*;
use doc_docx::{render_docx, DocxRenderOptions};
use doc_html::{render_html, HtmlMode, HtmlRenderOptions};
use image::{Rgba, RgbaImage};
use std::fs;
use std::path::Path;

fn generate_demo_chart_png(path: &Path) {
    let w = 720u32;
    let h = 360u32;
    let mut img = RgbaImage::from_pixel(w, h, Rgba([248, 250, 252, 255]));

    // 绘制坐标轴与 5 根柱状条
    for x in 60..660 {
        img.put_pixel(x, 300, Rgba([100, 116, 139, 255]));
    }
    for y in 50..301 {
        img.put_pixel(60, y, Rgba([100, 116, 139, 255]));
    }

    let bars = [
        (110u32, 160u32, Rgba([37, 99, 235, 255])),
        (220, 210, Rgba([59, 130, 246, 255])),
        (330, 130, Rgba([22, 163, 74, 255])),
        (440, 235, Rgba([37, 99, 235, 255])),
        (550, 195, Rgba([14, 165, 233, 255])),
    ];

    for (bx, bh, color) in bars {
        for x in bx..(bx + 60) {
            for y in (300 - bh)..300 {
                img.put_pixel(x, y, color);
            }
        }
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create chart dir");
    }
    img.save(path).expect("save demo-chart.png");
}

fn build_showcase_document() -> Document {
    let mut doc = Document {
        schema_version: CURRENT_SCHEMA_VERSION.to_string(),
        doc_id: "doc-showcase-001".to_string(),
        rev: 1,
        annotations: Vec::new(),
        meta: DocumentMeta {
            title: "AI 原生本地文档工作台 · 核心引擎阶段一验收样本".to_string(),
            subtitle: Some("Single Source of Truth: JSON → HTML / DOCX / JSON 三端同步映射".to_string()),
            authors: vec!["林鸢".to_string(), "Json2docx Engine".to_string()],
            date: Some("2026-12-18".to_string()),
            summary: Some(
                "本文件覆盖全部 11 种 Block 节点与全部 Inline 语义标记，用于验证中英文混排、表格跨行列合并、Callout 提示框、代码块、图片比例自适应与分页导出效果。"
                    .to_string(),
            ),
            ..Default::default()
        },
        blocks: vec![
            Block::new(
                "blk_toc",
                BlockKind::Toc {
                    title: Some("文档目录".to_string()),
                    max_depth: 3,
                },
            ),
            Block::new(
                "blk_h1_arch",
                BlockKind::Heading {
                    level: 1,
                    inlines: vec![Inline::plain("一、系统定位与协议设计")],
                },
            ),
            Block::new(
                "blk_lead",
                BlockKind::Paragraph {
                    align: TextAlign::Left,
                    role: ParagraphRole::Lead,
                    inlines: vec![Inline::plain(
                        "以结构化 JSON 作为唯一数据源（Single Source of Truth），彻底解耦文档内容与排版样式。",
                    )],
                },
            ),
            Block::new(
                "blk_p_marks",
                BlockKind::Paragraph {
                    align: TextAlign::Justify,
                    role: ParagraphRole::Normal,
                    inlines: vec![
                        Inline::plain("行内样式支持测试："),
                        Inline::with_marks("粗体强调", vec![TextMark::Bold]),
                        Inline::plain("、"),
                        Inline::with_marks("斜体文字", vec![TextMark::Italic]),
                        Inline::plain("、"),
                        Inline::with_marks("下划线", vec![TextMark::Underline]),
                        Inline::plain("、"),
                        Inline::with_marks("删除线", vec![TextMark::Strike]),
                        Inline::plain("、"),
                        Inline::with_marks("doc_core::Document", vec![TextMark::Code]),
                        Inline::plain("、"),
                        Inline::with_marks("重点高亮", vec![TextMark::Highlight]),
                        Inline::plain(" 以及 "),
                        Inline::with_marks(
                            "外部超链接",
                            vec![TextMark::Link {
                                href: "https://www.rust-lang.org".to_string(),
                                title: Some("Rust 官网".to_string()),
                            }],
                        ),
                        Inline::LineBreak,
                        Inline::plain("支持段内显式换行（LineBreak）与中英文混排间距控制。"),
                    ],
                },
            ),
            Block::new(
                "blk_quote",
                BlockKind::Quote {
                    inlines: vec![Inline::plain(
                        "好的文档工具应当让 AI 精准操作结构，让人类专注表达与审美。",
                    )],
                    attribution: Some("项目设计原则".to_string()),
                },
            ),
            Block::new(
                "blk_h2_list",
                BlockKind::Heading {
                    level: 2,
                    inlines: vec![Inline::plain("1.1 列表与提示框能力")],
                },
            ),
            Block::new(
                "blk_list_task",
                BlockKind::List {
                    kind: ListKind::Task,
                    items: vec![
                        ListItem {
                            checked: Some(true),
                            inlines: vec![Inline::plain("完成 doc-core AST 协议与 JSON Schema 导出")],
                            children: vec![],
                        },
                        ListItem {
                            checked: Some(true),
                            inlines: vec![Inline::plain("完成 doc-html 与 doc-docx 双端编译器")],
                            children: vec![Block::new(
                                "blk_sub_list",
                                BlockKind::List {
                                    kind: ListKind::Unordered,
                                    items: vec![
                                        ListItem {
                                            checked: None,
                                            inlines: vec![Inline::plain("支持 HTML5 Standalone 与 Fragment 双模式")],
                                            children: vec![],
                                        },
                                        ListItem {
                                            checked: None,
                                            inlines: vec![Inline::plain("支持 DOCX 东亚字体分离与图片比例自适应")],
                                            children: vec![],
                                        },
                                    ],
                                },
                            )],
                        },
                        ListItem {
                            checked: Some(false),
                            inlines: vec![Inline::plain("阶段二：接入外部自定义模板引擎")],
                            children: vec![],
                        },
                    ],
                },
            ),
            Block::new(
                "blk_callout_tip",
                BlockKind::Callout {
                    variant: CalloutVariant::Tip,
                    title: Some("工程最佳实践".to_string()),
                    blocks: vec![Block::new(
                        "blk_callout_p1",
                        BlockKind::Paragraph {
                            align: TextAlign::Left,
                            role: ParagraphRole::Normal,
                            inlines: vec![Inline::plain(
                                "每个 Block 均持有唯一稳定 id，便于后续阶段三桌面端与 AI Agent 进行局部 Patch 协同。",
                            )],
                        },
                    )],
                },
            ),
            Block::new(
                "blk_callout_warn",
                BlockKind::Callout {
                    variant: CalloutVariant::Warning,
                    title: Some("安全校验提示".to_string()),
                    blocks: vec![Block::new(
                        "blk_callout_p2",
                        BlockKind::Paragraph {
                            align: TextAlign::Left,
                            role: ParagraphRole::Normal,
                            inlines: vec![Inline::plain(
                                "所有超链接协议均经过安全过滤，严禁 javascript: / vbscript: 等危险 URI。",
                            )],
                        },
                    )],
                },
            ),
            Block::new("blk_div", BlockKind::Divider),
            Block::new(
                "blk_h1_data",
                BlockKind::Heading {
                    level: 1,
                    inlines: vec![Inline::plain("二、代码块、复杂表格与图表")],
                },
            ),
            Block::new(
                "blk_code",
                BlockKind::CodeBlock {
                    language: Some("rust".to_string()),
                    filename: Some("main.rs".to_string()),
                    code: "use doc_core::{canonicalize_document, export_json};\n\nfn main() {\n    println!(\"Json2docx Engine Ready!\");\n}".to_string(),
                },
            ),
            Block::new(
                "blk_table",
                BlockKind::Table {
                    headers: vec![TableRow {
                        cells: vec![
                            TableCell {
                                inlines: vec![Inline::plain("能力模块")],
                                colspan: 1,
                                rowspan: 1,
                            },
                            TableCell {
                                inlines: vec![Inline::plain("输出目标与状态")],
                                colspan: 2,
                                rowspan: 1,
                            },
                        ],
                    }],
                    rows: vec![
                        TableRow {
                            cells: vec![
                                TableCell {
                                    inlines: vec![Inline::plain("编译渲染层")],
                                    colspan: 1,
                                    rowspan: 2,
                                },
                                TableCell::text("HTML5 (Standalone/Fragment)"),
                                TableCell::text("已就绪"),
                            ],
                        },
                        TableRow {
                            cells: vec![
                                TableCell::text("DOCX (OOXML)"),
                                TableCell::text("已就绪"),
                            ],
                        },
                        TableRow {
                            cells: vec![
                                TableCell::text("协议校验层"),
                                TableCell::text("JSON Schema Draft-07 / 2020"),
                                TableCell::text("自动生成"),
                            ],
                        },
                    ],
                    alignments: vec![TextAlign::Left, TextAlign::Left, TextAlign::Center],
                    col_widths: Vec::new(),
                    caption: Some("表 1：阶段一核心模块能力矩阵（含 colspan/rowspan）".to_string()),
                },
            ),
            Block::new("blk_pb", BlockKind::PageBreak),
            Block::new(
                "blk_h2_chart",
                BlockKind::Heading {
                    level: 2,
                    inlines: vec![Inline::plain("2.1 嵌入式图表自适应展示")],
                },
            ),
            Block::new(
                "blk_img",
                BlockKind::Image {
                    src: "docs/examples/demo-chart.png".to_string(),
                    alt: Some("阶段性能指标示例图".to_string()),
                    caption: Some("图 1：本地 PNG 图表（HTML 自动内联 / DOCX 等比缩放）".to_string()),
                    width_percent: Some(78),
                    align: TextAlign::Center,
                },
            ),
        ],
    };

    canonicalize_document(&mut doc);
    doc
}

fn main() {
    let root = Path::new(".");
    let chart_path = root.join("docs/examples/demo-chart.png");
    generate_demo_chart_png(&chart_path);

    let doc = build_showcase_document();

    // 1. 导出 Schema
    let schema_path = root.join("docs/schema/document.schema.json");
    if let Some(parent) = schema_path.parent() {
        fs::create_dir_all(parent).expect("create schema dir");
    }
    let schema_json =
        serde_json::to_string_pretty(&generate_json_schema()).expect("serialize schema");
    fs::write(&schema_path, schema_json).expect("write schema");

    // 2. 导出标准 Showcase JSON
    let json_str = export_json(&doc, true).expect("export json");
    let showcase_json_path = root.join("docs/examples/showcase.json");
    fs::write(&showcase_json_path, &json_str).expect("write docs/examples/showcase.json");

    // 3. 导出三端产物到 target/showcase/
    let out_dir = root.join("target/showcase");
    fs::create_dir_all(&out_dir).expect("create target/showcase");
    fs::write(out_dir.join("showcase.json"), &json_str).expect("write target showcase.json");

    let html = render_html(
        &doc,
        &HtmlRenderOptions {
            mode: HtmlMode::Standalone,
            embed_images: true,
            base_dir: Some(root.to_path_buf()),
            theme: ThemeTokens::default_cn(),
            ..Default::default()
        },
    )
    .expect("render html");
    fs::write(out_dir.join("showcase.html"), html).expect("write target showcase.html");

    let docx = render_docx(
        &doc,
        &DocxRenderOptions {
            base_dir: Some(root.to_path_buf()),
            theme: ThemeTokens::default_cn(),
            ..Default::default()
        },
    )
    .expect("render docx");
    fs::write(out_dir.join("showcase.docx"), docx).expect("write target showcase.docx");

    println!("Showcase 导出完成:");
    println!("  - {}", schema_path.display());
    println!("  - {}", showcase_json_path.display());
    println!("  - {}/showcase.{{json,html,docx}}", out_dir.display());
}
