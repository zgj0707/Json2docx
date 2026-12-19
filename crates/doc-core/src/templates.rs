use crate::model::{
    Block, BlockKind, CalloutVariant, Document, DocumentMeta, Inline, ListItem, ListKind,
    ParagraphRole, TableCell, TableRow, TextAlign, TextMark, CURRENT_SCHEMA_VERSION,
};
use crate::validate::canonicalize_document;
use serde::{Deserialize, Serialize};

/// 文档级结构骨架元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuralTemplateMeta {
    pub id: String,
    pub name: String,
    pub description: String,
}

pub fn list_structural_templates() -> Vec<StructuralTemplateMeta> {
    vec![
        StructuralTemplateMeta {
            id: "weekly-report".to_string(),
            name: "研发/产品周报".to_string(),
            description: "核心进展、任务完成清单、关键指标表、风险提示与下周计划".to_string(),
        },
        StructuralTemplateMeta {
            id: "tech-rfc".to_string(),
            name: "技术方案评审 (RFC)".to_string(),
            description: "背景目标、Mermaid 架构流程图、接口示例与风险评估".to_string(),
        },
        StructuralTemplateMeta {
            id: "project-proposal".to_string(),
            name: "项目立项书".to_string(),
            description: "立项结论、里程碑排期表、资源预算与预期收益".to_string(),
        },
        StructuralTemplateMeta {
            id: "postmortem".to_string(),
            name: "故障/项目复盘报告".to_string(),
            description: "事件概览、时间线表、根因分析与改进 Action 清单".to_string(),
        },
    ]
}

fn h(level: u8, text: &str) -> Block {
    Block::new(
        "",
        BlockKind::Heading {
            level,
            inlines: vec![Inline::plain(text)],
        },
    )
}

fn p(text: &str) -> Block {
    Block::new(
        "",
        BlockKind::Paragraph {
            align: TextAlign::Left,
            role: ParagraphRole::Normal,
            inlines: vec![Inline::plain(text)],
        },
    )
}

pub fn build_structural_template(id: &str) -> Option<Document> {
    let (meta, blocks) = match id {
        "weekly-report" => (
            DocumentMeta {
                title: "产品与研发周报（2026年第51周）".to_string(),
                subtitle: Some("核心里程碑、指标监控与下周计划".to_string()),
                authors: vec!["项目负责人".to_string()],
                date: Some("2026-12-18".to_string()),
                summary: Some("本周主干功能按期交付，关键性能指标达标，下周进入联调与灰度验收阶段。".to_string()),
                ..Default::default()
            },
            vec![
                h(1, "一、本周核心进展"),
                p("请概括本周最重要的交付成果与业务进展。"),
                Block::new(
                    "",
                    BlockKind::List {
                        kind: ListKind::Task,
                        items: vec![
                            ListItem {
                                checked: Some(true),
                                inlines: vec![Inline::plain("完成核心模块开发与单元测试验收")],
                                children: vec![],
                            },
                            ListItem {
                                checked: Some(false),
                                inlines: vec![Inline::plain("推进跨端联调与文档同步归档")],
                                children: vec![],
                            },
                        ],
                    },
                ),
                h(1, "二、关键数据指标"),
                Block::new(
                    "",
                    BlockKind::Table {
                        headers: vec![TableRow {
                            cells: vec![
                                TableCell::text("指标项"),
                                TableCell::text("本周值"),
                                TableCell::text("环比变化"),
                            ],
                        }],
                        rows: vec![
                            TableRow {
                                cells: vec![
                                    TableCell::text("核心链路耗时"),
                                    TableCell::text("42 ms"),
                                    TableCell::text("-18%"),
                                ],
                            },
                            TableRow {
                                cells: vec![
                                    TableCell::text("自动化测试覆盖"),
                                    TableCell::text("100%"),
                                    TableCell::text("持平"),
                                ],
                            },
                        ],
                        alignments: vec![TextAlign::Left, TextAlign::Center, TextAlign::Center],
                        col_widths: Vec::new(),
                        caption: Some("表 1：周度核心指标看板".to_string()),
                    },
                ),
                h(1, "三、风险与阻塞项"),
                Block::new(
                    "",
                    BlockKind::Callout {
                        variant: CalloutVariant::Warning,
                        title: Some("需关注风险".to_string()),
                        blocks: vec![p("请在此处补充依赖方排期或资源风险说明。")],
                    },
                ),
                h(1, "四、下周计划"),
                p("1. 完成全链路集成测试；2. 发布正式版本并收集反馈。"),
            ],
        ),
        "tech-rfc" => (
            DocumentMeta {
                title: "技术方案评审 (RFC)：系统架构升级".to_string(),
                subtitle: Some("Single Source of Truth 驱动的协同架构设计".to_string()),
                authors: vec!["架构组".to_string()],
                date: Some("2026-12-18".to_string()),
                summary: Some("本文档阐述背景动机、系统拓扑流程、关键接口协议及上线回滚预案。".to_string()),
                ..Default::default()
            },
            vec![
                h(1, "一、背景与目标"),
                p("说明当前痛点、业务诉求与本方案需要达成的量化目标。"),
                h(1, "二、整体架构与数据流"),
                Block::new(
                    "",
                    BlockKind::CodeBlock {
                        language: Some("mermaid".to_string()),
                        filename: Some("architecture.mmd".to_string()),
                        code: "flowchart LR\n  User[可视化编辑器] --> Store[(唯一数据源 SSOT)]\n  Agent[AI Agent / MCP] --> Store\n  Store --> HTML[HTML5 渲染]\n  Store --> DOCX[DOCX 导出]\n  Store --> Lark[飞书云文档同步]".to_string(),
                    },
                ),
                h(1, "三、核心接口契约"),
                Block::new(
                    "",
                    BlockKind::CodeBlock {
                        language: Some("json".to_string()),
                        filename: Some("patch-contract.json".to_string()),
                        code: "{\n  \"base_rev\": 1,\n  \"ops\": [\n    { \"op\": \"append_block\", \"block\": { \"type\": \"divider\" } }\n  ]\n}".to_string(),
                    },
                ),
                h(1, "四、风险评估与回滚策略"),
                Block::new(
                    "",
                    BlockKind::Callout {
                        variant: CalloutVariant::Info,
                        title: Some("兼容性说明".to_string()),
                        blocks: vec![p("所有变更均支持乐观锁版本校验与快照一键回滚。")],
                    },
                ),
            ],
        ),
        "project-proposal" => (
            DocumentMeta {
                title: "项目立项书：AI 原生本地文档工作台".to_string(),
                subtitle: Some("立项依据、排期里程碑与资源评估".to_string()),
                authors: vec!["产品与研发团队".to_string()],
                date: Some("2026-12-18".to_string()),
                ..Default::default()
            },
            vec![
                h(1, "一、核心结论与立项背景"),
                Block::new(
                    "",
                    BlockKind::Paragraph {
                        align: TextAlign::Left,
                        role: ParagraphRole::Lead,
                        inlines: vec![Inline::with_marks(
                            "以结构化 JSON 打通人机协同与多端无损输出，显著降低排版与同步成本。",
                            vec![TextMark::Bold],
                        )],
                    },
                ),
                h(1, "二、里程碑排期"),
                Block::new(
                    "",
                    BlockKind::Table {
                        headers: vec![TableRow {
                            cells: vec![
                                TableCell::text("阶段"),
                                TableCell::text("核心交付"),
                                TableCell::text("状态"),
                            ],
                        }],
                        rows: vec![
                            TableRow {
                                cells: vec![
                                    TableCell::text("M1 核心引擎"),
                                    TableCell::text("JSON → HTML / DOCX 编译"),
                                    TableCell::text("已完成"),
                                ],
                            },
                            TableRow {
                                cells: vec![
                                    TableCell::text("M2 协同工作台"),
                                    TableCell::text("Office 编辑 + MCP + 飞书直推"),
                                    TableCell::text("进行中"),
                                ],
                            },
                        ],
                        alignments: vec![TextAlign::Left, TextAlign::Left, TextAlign::Center],
                        col_widths: Vec::new(),
                        caption: None,
                    },
                ),
                h(1, "三、资源预算与预期收益"),
                p("请补充人力投入评估、算力/工具成本及效率提升预期。"),
            ],
        ),
        "postmortem" => (
            DocumentMeta {
                title: "事件复盘报告（Postmortem）".to_string(),
                subtitle: Some("时间线回溯、根因定位与长效改进项".to_string()),
                authors: vec!["稳定性小组".to_string()],
                date: Some("2026-12-18".to_string()),
                ..Default::default()
            },
            vec![
                h(1, "一、事件概览"),
                p("简述影响范围、持续时长、恢复方式与业务影响面。"),
                h(1, "二、关键时间线"),
                Block::new(
                    "",
                    BlockKind::Table {
                        headers: vec![TableRow {
                            cells: vec![TableCell::text("时间"), TableCell::text("关键动作")],
                        }],
                        rows: vec![
                            TableRow {
                                cells: vec![TableCell::text("10:00"), TableCell::text("监控触发告警")],
                            },
                            TableRow {
                                cells: vec![TableCell::text("10:12"), TableCell::text("完成定位并回滚恢复")],
                            },
                        ],
                        alignments: vec![TextAlign::Center, TextAlign::Left],
                        col_widths: Vec::new(),
                        caption: None,
                    },
                ),
                h(1, "三、根因分析"),
                p("从代码实现、测试覆盖、监控告警三个维度拆解根本原因。"),
                h(1, "四、改进 Action 清单"),
                Block::new(
                    "",
                    BlockKind::List {
                        kind: ListKind::Task,
                        items: vec![
                            ListItem {
                                checked: Some(false),
                                inlines: vec![Inline::plain("补全边界条件自动化回归测试")],
                                children: vec![],
                            },
                            ListItem {
                                checked: Some(false),
                                inlines: vec![Inline::plain("增加发布前自动化质检卡点")],
                                children: vec![],
                            },
                        ],
                    },
                ),
            ],
        ),
        _ => return None,
    };

    let mut doc = Document {
        schema_version: CURRENT_SCHEMA_VERSION.to_string(),
        doc_id: String::new(),
        rev: 1,
        annotations: Vec::new(),
        meta,
        blocks,
    };
    canonicalize_document(&mut doc);
    Some(doc)
}
