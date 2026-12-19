use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const CURRENT_SCHEMA_VERSION: &str = "1.0";

fn default_schema_version() -> String {
    CURRENT_SCHEMA_VERSION.to_string()
}

fn default_rev() -> u64 {
    1
}

fn default_span() -> u32 {
    1
}

fn default_toc_depth() -> u8 {
    3
}

fn default_grid_ratio() -> f32 {
    0.5
}

/// 统一文档模型（Single Source of Truth）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Document {
    #[serde(default = "default_schema_version")]
    pub schema_version: String,
    #[serde(default)]
    pub doc_id: String,
    #[serde(default = "default_rev")]
    pub rev: u64,
    pub meta: DocumentMeta,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<DocAnnotation>,
}

impl Document {
    /// Return a copy suitable for formats that must not include annotations.
    pub fn without_annotations(&self) -> Document {
        let mut doc = self.clone();
        doc.annotations.clear();
        doc
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationStatus {
    #[default]
    Open,
    Resolved,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DocAnnotation {
    #[serde(default)]
    pub id: String,
    pub block_id: String,
    #[serde(default)]
    pub quote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    pub comment: String,
    #[serde(default)]
    pub status: AnnotationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

/// 文档元信息。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct DocumentMeta {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub custom: BTreeMap<String, serde_json::Value>,
}

/// 块级节点包装，每个块携带稳定唯一 `id` 以支持双端协同与局部 Patch。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Block {
    #[serde(default)]
    pub id: String,
    #[serde(flatten)]
    pub kind: BlockKind,
}

impl Block {
    pub fn new(id: impl Into<String>, kind: BlockKind) -> Self {
        Self {
            id: id.into(),
            kind,
        }
    }
}

/// 块级节点类型。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockKind {
    Heading {
        level: u8,
        #[serde(default)]
        inlines: Vec<Inline>,
    },
    Paragraph {
        #[serde(default)]
        align: TextAlign,
        #[serde(default)]
        role: ParagraphRole,
        #[serde(default)]
        inlines: Vec<Inline>,
    },
    List {
        kind: ListKind,
        #[serde(default)]
        items: Vec<ListItem>,
    },
    Quote {
        #[serde(default)]
        inlines: Vec<Inline>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attribution: Option<String>,
    },
    Callout {
        variant: CalloutVariant,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default)]
        blocks: Vec<Block>,
    },
    CodeBlock {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filename: Option<String>,
        code: String,
    },
    Table {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        headers: Vec<TableRow>,
        #[serde(default)]
        rows: Vec<TableRow>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        alignments: Vec<TextAlign>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        col_widths: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    Image {
        src: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_percent: Option<u8>,
        #[serde(default)]
        align: TextAlign,
    },
    Divider,
    PageBreak,
    Toc {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default = "default_toc_depth")]
        max_depth: u8,
    },
    Grid {
        #[serde(default)]
        columns: Vec<GridColumn>,
    },
}

/// 分栏容器中的单列（支持图片并排、多列排版，原生映射飞书 `<grid><column>`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GridColumn {
    #[serde(default = "default_grid_ratio")]
    pub width_ratio: f32,
    #[serde(default)]
    pub blocks: Vec<Block>,
}

/// 文本对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

/// 段落语义角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParagraphRole {
    #[default]
    Normal,
    Lead,
    Caption,
}

/// 列表类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ListKind {
    Unordered,
    Ordered,
    Task,
}

/// 列表项，支持递归嵌套子块。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ListItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    #[serde(default)]
    pub inlines: Vec<Inline>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Block>,
}

/// 提示框变体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CalloutVariant {
    Info,
    Tip,
    Warning,
    Danger,
}

/// 表格行。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct TableRow {
    #[serde(default)]
    pub cells: Vec<TableCell>,
}

/// 表格单元格，支持跨列与跨行合并。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TableCell {
    #[serde(default)]
    pub inlines: Vec<Inline>,
    #[serde(default = "default_span")]
    pub colspan: u32,
    #[serde(default = "default_span")]
    pub rowspan: u32,
}

impl TableCell {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            inlines: vec![Inline::plain(text)],
            colspan: 1,
            rowspan: 1,
        }
    }
}

/// 行内节点。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Inline {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        marks: Vec<TextMark>,
    },
    LineBreak,
}

impl Inline {
    pub fn plain(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            marks: Vec::new(),
        }
    }

    pub fn with_marks(text: impl Into<String>, marks: Vec<TextMark>) -> Self {
        Self::Text {
            text: text.into(),
            marks,
        }
    }
}

/// 行内语义标记。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TextMark {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Highlight,
    Link {
        href: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
}
