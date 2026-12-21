# Json2docx 前端排版核验报告

## 核心结论速览

- **格式刷可靠性**：已彻底修复 `onSelectionUpdate` 提前消耗状态的硬伤，改为 `mouseup` / 键盘完成选区 `keyup` 时机应用，补齐 `code` / `superscript` / `subscript` / `link` 与段落级（标题级别、`textAlign`、`paragraphRole`）格式采集，支持单击单次、双击锁定连续刷、`Escape` 取消与刷子光标。
- **多栏布局与响应式**：主工作区三栏结构（左侧大纲 + Block ID 槽 + A4 纸 + 批注栏 / 右侧 dock）稳定无重叠；已统一预览窗格拖拽宽度上限（`60%` 且为编辑区保留最小宽度）并修复窄窗口下菜单栏与 Ribbon 横向滚动提示缺失。
- **编辑与预览对齐**：已补齐 `h4–h6` 标题层级、对齐段落间距与表格内边距/表头字色、修复任务清单复选框对齐与代码块顶栏圆角；`doc-core` 模型层尚未持久化的行内样式（颜色、字体、字号、上下标）列为遗留项。
- **弹窗与打印**：已为弹窗卡片增加 `max-height: 90vh` 滚动保护，并在 `@media print` 补全隐藏 Agent 卡片、Block 菜单、调色板与分页符实际换页规则。

---

## 一、格式刷改造要点

| 维度 | 改造前 | 改造后 |
|---|---|---|
| 状态结构 | `painterStyle` 扁平对象 | `{ mode: "once" \| "locked"; style: PainterStyle }` |
| 触发时机 | `onSelectionUpdate` 立即应用并清空（拖选 1 字符即中断） | `.tiptap-wrap` 的 `onMouseUp`（或键盘完成选区 `onKeyUp`）应用 |
| 行内格式 | 仅 `bold` / `italic` / `underline` / `strike` / `highlight` / `color` / `fontFamily` / `fontSize` | 补齐 `code`、`superscript`、`subscript`、`link`（含 `href` / `title`） |
| 段落格式 | 无 | 采集并应用 `blockType`（`heading` + `level` / `paragraph`）、`textAlign`、`paragraphRole` |
| 交互模式 | 仅单次，无退出提示 | 单击单次、双击锁定连续（`格式刷(连)`）、再点击或 `Escape` 退出、切标签页自动重置 |
| 视觉反馈 | 仅按钮 `active` 态 | 画布容器添加 `.format-painter-active`，设置内联 SVG 刷子光标 + `crosshair` 兜底，按钮展示 `aria-pressed` 与 `.locked` 态 |
| 空选区行为 | 无反应 | 仅同步段落级格式并提示「拖选文字可同步行内格式」 |

---

## 二、前端排版逐项核验清单

### 1. 工具栏（Menubar / Ribbon：开始、插入）

| 核验项 | 现状与问题 | 状态 |
|---|---|---|
| Ribbon 横向滚动 | 原 `.ribbon-card` 隐藏了滚动条（`scrollbar-width: none`），窄窗口下右侧「版本控制」「左侧大纲」「缩放」被裁切但无滚动提示 | 已修复（改为细滚动条 `scrollbar-width: thin`） |
| 大按钮换行/压缩 | `.ribbon-big-btn` 缺少 `white-space: nowrap; flex-shrink: 0;` | 已修复 |
| 字体/字号下拉框 | `.ribbon-select` 缺少 `flex-shrink: 0;` | 已修复 |
| Menubar 窄屏保护 | `.menubar` 在窄窗口下左中右三组可能互相挤压 | 已修复（增加 `overflow-x: auto`、`gap: 8px`、子组 `flex-shrink: 0`） |
| 格式刷锁定态 | 无 `.locked` 视觉区分及 `aria-pressed` | 已修复 |

### 2. 主工作区多栏布局

| 核验项 | 现状与问题 | 状态 |
|---|---|---|
| `paper-stage` 列结构 | `block-id-gutter (148px)` + `a4-paper (816px)` + `annotations-margin-rail (264px)` + 间距 `24px`，均设 `flex-shrink: 0`，`.canvas-scroll` 使用 `justify-content: safe center` 避免窄窗裁切左侧 | 通过 |
| 右侧 dock 拖拽上限 | JS `handleStartPreviewResize` 上限为 `innerWidth * 0.65`，CSS `.right-dock` 为 `max-width: 60%`，两者不一致且未给主画布留最小可用宽度 | 已修复（统一为 `min(60%, innerWidth - 360)`，最小 `300px`） |
| 批注栏与预览/版本切换 | 批注栏固定跟随纸张右侧，预览窗格与版本抽屉共享 `.right-dock`，互不重叠 | 通过 |
| `.canvas-column` 打印溢出 | `@media print` 未重置 `.canvas-column` 的 `height` / `overflow` | 已修复 |

### 3. 批注卡片定位与高亮样式

| 核验项 | 现状与问题 | 状态 |
|---|---|---|
| 缩放（75%–125%）坐标一致性 | A4 纸采用 CSS `zoom` 而非 `transform: scale`，`getBoundingClientRect()` 返回统一未缩放 stage 坐标，`measureBlockAnchors` 依赖 `zoomPercent` 并通过 `ResizeObserver` 重测 | 通过 |
| 卡片防重叠 | 按期望 `top` 排序后以 `Math.max(item.top, bottom + 10)` 顺序排布，最小高度实时更新 | 通过 |
| 高亮文本贴合度 | `.doc-annotation-mark` 缺少轻微圆角与左右留白 | 已修复（添加 `border-radius: 2px; padding: 0 1px;`） |

### 4. 编辑模式 vs 预览模式样式对齐（对照 `crates/doc-html/src/css.rs`）

| 核验项 | 现状与问题 | 状态 |
|---|---|---|
| 标题字号层级 | 预览定义 H1–H6，编辑模式仅定义 H1–H3，缺失 H4–H6 | 已修复（补齐 `.tiptap h4/h5/h6`） |
| 段落间距 | 预览 `0.85em`，编辑 `0.75em` | 已修复（统一为 `0.85em`） |
| 段落角色（lead / caption） | 编辑与预览样式一致 | 通过 |
| 列表与任务清单 | 编辑模式 `taskList` 缺少 `label` 与 `div > p` 对齐样式，复选框与首行文字存在偏移风险 | 已修复 |
| 引用 / Callout | info / tip / warning / danger 四色语义边框与背景对齐 | 通过 |
| 代码块顶栏 | 负 margin 伪元素缺少顶部圆角 | 已修复圆角；长代码横向滚动时伪元素跟随滚动问题列为遗留项 |
| 表格边框/斑马纹/表题 | 编辑模式单元格内边距 `7px 10px` 且表头缺 `#0f172a` 文字色，预览为 `8px 10px` | 已修复 |
| 图片 / 图注 / 目录 | `.editor-figure`、`.editor-figcaption`、`.editor-toc` 与预览风格一致 | 通过 |
| 分页符 | 编辑模式有虚线提示，但打印样式缺少真实换页 | 已修复（`@media print` 增加 `break-after: page` 并隐藏提示文案） |

### 5. 状态栏、弹窗与打印样式

| 核验项 | 现状与问题 | 状态 |
|---|---|---|
| 状态栏 | 已有 `white-space: nowrap; overflow-x: auto;` | 通过 |
| 弹窗（飞书导入 / Markdown 粘贴） | `.modal-card` 缺 `max-height: 90vh; overflow-y: auto;`，搜索结果多时可能溢出视口底部 | 已修复 |
| 打印样式 `@media print` | 遗漏隐藏 `.agent-pair-card`、`.agent-manager`、`.block-menu-backdrop`、`.block-action-menu`、`.color-popover`、`.detach-hint`；`.a4-paper` 的 `min-height: 1040px` 易产生空白尾页 | 已修复 |

---

## 三、遗留需后端 / 模型 / 架构配合项

1. **行内富文本持久化（`doc-core` + `converter.ts` + `doc-html` + `doc-docx`）**
   - 前端编辑器已接入 `TextStyleKit`（`color`、`fontFamily`、`fontSize`）及 `Superscript` / `Subscript`，格式刷也已完整采集与应用这些属性；但当前 `converter.ts` 与 `doc-core` 数据模型尚未定义对应 `TextMark`，保存重载后上述属性会丢失。
   - 建议：在 `doc-core` 扩展 `TextMark`（`Superscript`、`Subscript`、`Color`、`FontFamily`、`FontSize`），同步更新 `converter.ts`、`doc-html` 与 `doc-docx` 渲染器。
2. **代码块顶栏脱离横向滚动（`editorExtensions.tsx`）**
   - 当前代码块顶栏使用 `pre[data-code-header]::before` 负 margin 实现，代码行超出容器宽度横向滚动时，顶栏会随文本一起横向滚动。
   - 建议：后续为 `codeBlock` 封装 React `NodeView`，将语言/文件名顶栏与 `<pre>` 分离，并可附带一键复制按钮。
3. **预览窗格与编辑画布的 CSS 变量共享**
   - 编辑画布使用 `--paper-*` 变量，预览 HTML 使用 `--doc-*` 变量；当文档切换主题令牌时，建议通过前端读取主题配置动态注入 `--paper-*`，实现主题级所见即所得。
