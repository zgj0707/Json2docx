use doc_core::ThemeTokens;

/// 根据 ThemeTokens 生成带 CSS Variables 的内嵌样式表。
pub fn build_stylesheet(theme: &ThemeTokens) -> String {
    format!(
        r#":root {{
  --doc-font-sans: "{font_sans}", "{font_east_asia}", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  --doc-font-mono: "{font_mono}", "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace;
  --doc-body-size: {body_size}pt;
  --doc-h1-size: {h1}pt;
  --doc-h2-size: {h2}pt;
  --doc-h3-size: {h3}pt;
  --doc-h4-size: {h4}pt;
  --doc-h5-size: {h5}pt;
  --doc-h6-size: {h6}pt;
  --doc-line-height: {line_height};
  --doc-text-color: {text_color};
  --doc-muted-color: {muted_color};
  --doc-accent-color: {accent_color};
  --doc-border-color: {border_color};
  --doc-code-bg: {code_bg};
  --doc-table-header-bg: {table_header_bg};
  --doc-table-stripe-bg: {table_stripe_bg};
  --doc-highlight-bg: {highlight_bg};
  --doc-page-margin: {page_margin}mm;
  --doc-callout-info-border: {info_b};
  --doc-callout-info-bg: {info_bg};
  --doc-callout-info-title: {info_t};
  --doc-callout-tip-border: {tip_b};
  --doc-callout-tip-bg: {tip_bg};
  --doc-callout-tip-title: {tip_t};
  --doc-callout-warning-border: {warn_b};
  --doc-callout-warning-bg: {warn_bg};
  --doc-callout-warning-title: {warn_t};
  --doc-callout-danger-border: {danger_b};
  --doc-callout-danger-bg: {danger_bg};
  --doc-callout-danger-title: {danger_t};
}}

*, *::before, *::after {{ box-sizing: border-box; }}

body {{
  margin: 0;
  padding: 32px 16px;
  background: #f8fafc;
  color: var(--doc-text-color);
  font-family: var(--doc-font-sans);
  font-size: var(--doc-body-size);
  line-height: var(--doc-line-height);
  -webkit-font-smoothing: antialiased;
}}

.doc-sheet {{
  max-width: 820px;
  margin: 0 auto;
  background: #ffffff;
  padding: 48px 56px;
  border-radius: 10px;
  box-shadow: 0 4px 24px rgba(15, 23, 42, 0.06);
}}

.doc-header {{
  border-bottom: 2px solid var(--doc-border-color);
  padding-bottom: 20px;
  margin-bottom: 28px;
}}

.doc-running-header {{
  font-size: 8.5pt;
  color: var(--doc-muted-color);
  border-bottom: 1px solid var(--doc-border-color);
  padding-bottom: 6px;
  margin-bottom: 18px;
  text-align: right;
}}

.doc-running-footer {{
  font-size: 8.5pt;
  color: var(--doc-muted-color);
  border-top: 1px solid var(--doc-border-color);
  padding-top: 8px;
  margin-top: 28px;
  text-align: center;
}}

.doc-title {{
  margin: 0 0 8px 0;
  font-size: 24pt;
  line-height: 1.25;
  color: #0f172a;
}}

.doc-subtitle {{
  margin: 0 0 12px 0;
  font-size: 13pt;
  font-weight: 400;
  color: var(--doc-muted-color);
}}

.doc-meta-line {{
  display: flex;
  flex-wrap: wrap;
  gap: 16px;
  font-size: 9.5pt;
  color: var(--doc-muted-color);
}}

.doc-summary {{
  margin-top: 14px;
  padding: 12px 16px;
  background: #f8fafc;
  border-left: 3px solid var(--doc-accent-color);
  border-radius: 0 6px 6px 0;
  color: #334155;
  font-size: 10pt;
}}

.doc-heading {{
  margin: 1.35em 0 0.55em 0;
  line-height: 1.3;
  color: #0f172a;
  font-weight: 700;
}}
.doc-h1 {{ font-size: var(--doc-h1-size); border-bottom: 1px solid var(--doc-border-color); padding-bottom: 6px; }}
.doc-h2 {{ font-size: var(--doc-h2-size); }}
.doc-h3 {{ font-size: var(--doc-h3-size); }}
.doc-h4 {{ font-size: var(--doc-h4-size); }}
.doc-h5 {{ font-size: var(--doc-h5-size); }}
.doc-h6 {{ font-size: var(--doc-h6-size); color: var(--doc-muted-color); }}

.doc-paragraph {{ margin: 0 0 0.85em 0; }}
.doc-role-lead {{ font-size: 1.12em; color: #334155; }}
.doc-role-caption {{ font-size: 0.88em; color: var(--doc-muted-color); font-style: italic; text-align: center; }}

.align-left {{ text-align: left; }}
.align-center {{ text-align: center; }}
.align-right {{ text-align: right; }}
.align-justify {{ text-align: justify; }}

.doc-list {{ margin: 0.4em 0 0.9em 0; padding-left: 1.6em; }}
.doc-list li {{ margin: 0.28em 0; }}
.doc-task-list {{ list-style: none; padding-left: 0.4em; }}
.doc-task-checkbox {{ margin-right: 8px; accent-color: var(--doc-accent-color); }}

.doc-quote {{
  margin: 1em 0;
  padding: 10px 16px;
  border-left: 4px solid var(--doc-border-color);
  color: #475569;
  background: #fafafa;
}}
.doc-quote-attr {{
  margin-top: 6px;
  font-size: 0.9em;
  color: var(--doc-muted-color);
  text-align: right;
}}

.doc-callout {{
  margin: 1em 0;
  padding: 12px 16px;
  border-left: 4px solid;
  border-radius: 0 6px 6px 0;
}}
.doc-callout-title {{
  font-weight: 700;
  margin-bottom: 6px;
}}
.doc-callout-info {{ border-color: var(--doc-callout-info-border); background: var(--doc-callout-info-bg); }}
.doc-callout-info .doc-callout-title {{ color: var(--doc-callout-info-title); }}
.doc-callout-tip {{ border-color: var(--doc-callout-tip-border); background: var(--doc-callout-tip-bg); }}
.doc-callout-tip .doc-callout-title {{ color: var(--doc-callout-tip-title); }}
.doc-callout-warning {{ border-color: var(--doc-callout-warning-border); background: var(--doc-callout-warning-bg); }}
.doc-callout-warning .doc-callout-title {{ color: var(--doc-callout-warning-title); }}
.doc-callout-danger {{ border-color: var(--doc-callout-danger-border); background: var(--doc-callout-danger-bg); }}
.doc-callout-danger .doc-callout-title {{ color: var(--doc-callout-danger-title); }}

.doc-code-block {{
  margin: 1em 0;
  border: 1px solid var(--doc-border-color);
  border-radius: 6px;
  overflow: hidden;
  background: var(--doc-code-bg);
}}
.doc-code-header {{
  display: flex;
  justify-content: space-between;
  padding: 6px 12px;
  font-family: var(--doc-font-mono);
  font-size: 8.5pt;
  color: var(--doc-muted-color);
  background: #e5e7eb;
}}
.doc-code-block pre {{
  margin: 0;
  padding: 12px 14px;
  overflow-x: auto;
  font-family: var(--doc-font-mono);
  font-size: 9.2pt;
  line-height: 1.5;
}}

.doc-table-wrap {{ margin: 1em 0; overflow-x: auto; }}
.doc-table {{
  width: 100%;
  border-collapse: collapse;
  font-size: 9.5pt;
}}
.doc-table th, .doc-table td {{
  border: 1px solid var(--doc-border-color);
  padding: 8px 10px;
  vertical-align: top;
}}
.doc-table thead th {{
  background: var(--doc-table-header-bg);
  font-weight: 700;
  color: #0f172a;
}}
.doc-table tbody tr:nth-child(even) {{ background: var(--doc-table-stripe-bg); }}
.doc-table-caption {{
  margin-top: 6px;
  font-size: 8.8pt;
  color: var(--doc-muted-color);
  text-align: center;
}}

.doc-figure {{ margin: 1.1em 0; }}
.doc-figure img {{ max-width: 100%; height: auto; border-radius: 4px; }}
.doc-figure figcaption {{
  margin-top: 6px;
  font-size: 8.8pt;
  color: var(--doc-muted-color);
}}

.doc-divider {{
  border: none;
  border-top: 1px solid var(--doc-border-color);
  margin: 1.5em 0;
}}

.doc-page-break {{
  border-top: 1px dashed #cbd5e1;
  margin: 1.5em 0;
  height: 0;
}}

.doc-toc {{
  margin: 1em 0 1.5em 0;
  padding: 14px 18px;
  background: #f8fafc;
  border: 1px solid var(--doc-border-color);
  border-radius: 6px;
}}
.doc-toc-title {{ font-weight: 700; margin-bottom: 8px; color: #0f172a; }}
.doc-toc ul {{ list-style: none; margin: 0; padding: 0; }}
.doc-toc li {{ margin: 4px 0; }}
.doc-toc a {{ color: var(--doc-accent-color); text-decoration: none; }}
.doc-toc a:hover {{ text-decoration: underline; }}

.doc-inline-code {{
  font-family: var(--doc-font-mono);
  font-size: 0.9em;
  background: var(--doc-code-bg);
  padding: 1px 5px;
  border-radius: 4px;
}}
.doc-highlight {{
  background: var(--doc-highlight-bg);
  padding: 0 2px;
  border-radius: 2px;
}}
a {{ color: var(--doc-accent-color); }}

@media print {{
  @page {{ size: A4; margin: var(--doc-page-margin); }}
  body {{ background: #ffffff; padding: 0; }}
  .doc-sheet {{ box-shadow: none; padding: 0; max-width: none; }}
  .doc-page-break {{ page-break-after: always; break-after: page; border: none; margin: 0; }}
}}"#,
        font_sans = html_escape::encode_double_quoted_attribute(&theme.font_sans),
        font_east_asia = html_escape::encode_double_quoted_attribute(&theme.font_east_asia),
        font_mono = html_escape::encode_double_quoted_attribute(&theme.font_mono),
        body_size = theme.body_font_size_pt,
        h1 = theme.heading_sizes_pt[0],
        h2 = theme.heading_sizes_pt[1],
        h3 = theme.heading_sizes_pt[2],
        h4 = theme.heading_sizes_pt[3],
        h5 = theme.heading_sizes_pt[4],
        h6 = theme.heading_sizes_pt[5],
        line_height = theme.line_height,
        text_color = theme.text_color,
        muted_color = theme.muted_color,
        accent_color = theme.accent_color,
        border_color = theme.border_color,
        code_bg = theme.code_bg_color,
        table_header_bg = theme.table_header_bg,
        table_stripe_bg = theme.table_stripe_bg,
        highlight_bg = theme.highlight_bg_color,
        page_margin = theme.page_margin_mm,
        info_b = theme.callout_info.border,
        info_bg = theme.callout_info.background,
        info_t = theme.callout_info.title,
        tip_b = theme.callout_tip.border,
        tip_bg = theme.callout_tip.background,
        tip_t = theme.callout_tip.title,
        warn_b = theme.callout_warning.border,
        warn_bg = theme.callout_warning.background,
        warn_t = theme.callout_warning.title,
        danger_b = theme.callout_danger.border,
        danger_bg = theme.callout_danger.background,
        danger_t = theme.callout_danger.title,
    )
}
