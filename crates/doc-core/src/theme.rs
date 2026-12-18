use serde::{Deserialize, Serialize};

/// 单类 Callout 配色令牌。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalloutColorTokens {
    pub border: String,
    pub background: String,
    pub title: String,
}

/// 统一样式令牌（Design Tokens），阶段二将由外部模板包动态填充。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeTokens {
    pub name: String,
    /// 西文字体族（用于 CSS 与 DOCX ascii/hAnsi）
    pub font_sans: String,
    /// 东亚/中文字体（用于 CSS fallback 与 DOCX eastAsia）
    pub font_east_asia: String,
    /// 等宽字体（用于代码块与行内代码）
    pub font_mono: String,
    /// 正文字号（pt）
    pub body_font_size_pt: f32,
    /// H1~H6 字号阶梯（pt）
    pub heading_sizes_pt: [f32; 6],
    /// 正文行高倍数
    pub line_height: f32,
    /// 正文主色（#RRGGBB）
    pub text_color: String,
    /// 次要说明文字颜色
    pub muted_color: String,
    /// 主题强调色
    pub accent_color: String,
    /// 边框/分割线颜色
    pub border_color: String,
    /// 代码块背景色
    pub code_bg_color: String,
    /// 表头背景色
    pub table_header_bg: String,
    /// 斑马纹背景色
    pub table_stripe_bg: String,
    /// 高亮标记背景色
    pub highlight_bg_color: String,
    /// 页边距（mm）
    pub page_margin_mm: f32,
    pub callout_info: CalloutColorTokens,
    pub callout_tip: CalloutColorTokens,
    pub callout_warning: CalloutColorTokens,
    pub callout_danger: CalloutColorTokens,
}

impl Default for ThemeTokens {
    fn default() -> Self {
        Self::default_cn()
    }
}

impl ThemeTokens {
    /// 内置默认中英文混排现代商务主题。
    pub fn default_cn() -> Self {
        Self {
            name: "default-cn".to_string(),
            font_sans: "Inter".to_string(),
            font_east_asia: "Microsoft YaHei".to_string(),
            font_mono: "Consolas".to_string(),
            body_font_size_pt: 10.5,
            heading_sizes_pt: [22.0, 17.0, 14.0, 12.0, 11.0, 10.5],
            line_height: 1.65,
            text_color: "#1F2937".to_string(),
            muted_color: "#6B7280".to_string(),
            accent_color: "#2563EB".to_string(),
            border_color: "#E5E7EB".to_string(),
            code_bg_color: "#F3F4F6".to_string(),
            table_header_bg: "#EFF6FF".to_string(),
            table_stripe_bg: "#F9FAFB".to_string(),
            highlight_bg_color: "#FEF08A".to_string(),
            page_margin_mm: 22.0,
            callout_info: CalloutColorTokens {
                border: "#2563EB".to_string(),
                background: "#EFF6FF".to_string(),
                title: "#1E40AF".to_string(),
            },
            callout_tip: CalloutColorTokens {
                border: "#16A34A".to_string(),
                background: "#F0FDF4".to_string(),
                title: "#166534".to_string(),
            },
            callout_warning: CalloutColorTokens {
                border: "#D97706".to_string(),
                background: "#FFFBEB".to_string(),
                title: "#92400E".to_string(),
            },
            callout_danger: CalloutColorTokens {
                border: "#DC2626".to_string(),
                background: "#FEF2F2".to_string(),
                title: "#991B1B".to_string(),
            },
        }
    }
}
