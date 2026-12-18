# Json2docx

基于统一结构化 JSON 文档模型（`doc-core`）的本地桌面文档工作台与多格式渲染引擎，支持所见即所得富文本编辑、右侧实时导出预览、HTML5 / DOCX 导出、本地版本 Diff、飞书云文档导入与同步，以及面向 AI Agent 的本地 MCP / REST 协同接口。

## 核心特性

- **统一结构化文档模型（`doc-core`）**
  - 支持标题、段落角色（常规 / 导语 / 图注）、有序/无序/任务列表、引用块、4 种语义提示框（`info` / `tip` / `warning` / `danger`）、代码块（含文件名与语言栏）、表格（表头/对齐/列宽/表题）、图片与图注、多栏 `grid` 布局、目录 `toc`、分页符与 Mermaid 图表。
  - 提供 Schema 校验、增量 Patch、模板生成与本地历史快照 Diff。
- **桌面文档工作台（`apps/desktop` · Tauri 2 + React 19 + Tiptap 3）**
  - **精简双标签工具栏**：顶部仅保留「开始 / 插入」，将版本控制、左侧大纲与页面缩放整合到「开始」页。
  - **右侧可调宽度预览窗格**：支持通过右下角「预览窗格」按钮或 `Alt+P` 一键展开/收起，左侧保持编辑画布常驻，中间分隔条支持拖拽调整宽度，右侧实时防抖渲染 HTML 导出效果。
  - **所见即所得对齐**：支持本地相对路径图片自动解析与缓存、实时目录生成与点击跳转、多标签管理与自动保存。
- **多端渲染与云端协同**
  - `doc-html`：生成自包含单文件 HTML5 或片段（内嵌本地图片与主题 CSS）。
  - `doc-docx`：基于 `docx-rs` 导出原生 Word `.docx` 文档。
  - `doc-plugin`：支持飞书云文档搜索、导入为本地 JSON，以及创建副本 / 原地更新原件同步。
- **本地 Agent 协同接口（`doc-api`）**
  - 提供本地 MCP 与 REST API（`Authorization: Bearer <token>`），支持文档读写、Patch 修改、模板应用、预览导出与标签页控制，详情见 [docs/agent-api.md](docs/agent-api.md)。

## 仓库结构

```text
Json2docx/
├── crates/
│   ├── doc-core/        # 核心文档模型、Schema、校验、Patch 与主题令牌
│   ├── doc-html/        # HTML5 渲染器与内置样式表
│   ├── doc-docx/        # DOCX 导出器（基于 docx-rs）
│   ├── doc-api/         # 本地 MCP / REST 协同服务
│   └── doc-plugin/      # 插件宿主与飞书云文档同步集成
├── apps/
│   └── desktop/         # Tauri 2 + React 19 + Tiptap 3 桌面工作台
└── docs/                # Agent 接口文档、JSON Schema 与示例文档
```

## 快速开始

### 环境要求

- Rust 工具链（`cargo` / `rustc`）
- Node.js 与 `pnpm`

### 开发与测试

```bash
# 1. 安装前端依赖
pnpm --dir apps/desktop install

# 2. 运行前端单元测试与转换测试
pnpm --dir apps/desktop test
node --experimental-strip-types apps/desktop/tests/converter.test.ts

# 3. 运行 Rust 工作区测试
cargo test

# 4. 构建前端静态资源
pnpm --dir apps/desktop build

# 5. 编译 Release 版桌面应用
cargo build --release --manifest-path apps/desktop/src-tauri/Cargo.toml
```

## 开源协议

本项目基于 [MIT License](Cargo.toml) 开源。
