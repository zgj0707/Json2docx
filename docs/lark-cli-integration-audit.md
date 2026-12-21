# `lark-cli` 文档能力集成核查表

> 核查基线：本机 `lark-cli 1.0.97`（`docs` / `drive` / `wiki` 子命令 `--help` 实测）。  
> 安全原则：所有内容类参数（XML/Markdown/JSON/画板源码）统一通过临时目录 `@./file` 传递，并拦截 `..` 路径穿越与 Windows `cmd.exe` 命令元字符。

## 一、`docs` 域

| 命令名 | 功能说明 | 是否在 `lark.rs` 封装 | Rust 函数名 | Tauri/MCP 接线状态 | 测试状态与备注 |
| --- | --- | --- | --- | --- | --- |
| `docs +create` | 新建飞书云文档 | 是（已有） | `sync_document_to_lark` / `sync_document_to_lark_with_progress` | 已接入（`sync_to_lark`） | 已有 XML 编译与往返单测 |
| `docs +fetch` | 拉取飞书云文档 XML 并解析为本地 `Document` | 是（已有） | `fetch_document_from_lark` / `fetch_document_from_lark_with_progress` | 已接入（`import_from_lark`） | 已有 XML 解析往返单测 |
| `docs +search` | 搜索云文档/知识库/表格 | 是（已有） | `search_lark_docs` | 已接入（`search_lark_docs_cmd` / `search_lark_documents`） | 复用统一 JSON runner |
| `docs +history-list` | 查询云文档历史版本列表 | 是（已有） | `list_lark_history` | 已接入（`list_lark_history_cmd` / `list_lark_history`） | 复用统一 JSON runner |
| `docs +history-revert` | 回滚云文档至指定历史版本 | 是（已有） | `revert_lark_history` | 已接入（`revert_lark_history_cmd` / `revert_lark_history`） | 复用统一 JSON runner |
| `docs +update` | 块级/文本替换/追加/覆盖定向更新 | 是（新增完整封装） | `update_lark_doc` | 已接入 MCP/REST（`lark_update_doc`） | 已测命令互斥、必填项与 `@./content` 构造 |
| `docs +history-revert-status` | 查询历史回滚异步任务状态 | 是（新增） | `get_lark_history_revert_status` | 已接入 MCP/REST（`lark_history_revert_status`） | 复用统一 JSON runner，返回 `LarkHistoryRevertStatus` |
| `docs +media-insert` | 文档末尾插入本地图片或附件（含对齐/标题/尺寸/视图） | 是（新增） | `insert_lark_media` | 已接入 MCP/REST（`lark_insert_media`） | 已测参数校验与防路径穿越 |
| `docs +media-upload` | 上传图片/附件到指定文档块 | 是（新增） | `upload_lark_media` | 已接入 MCP/REST（`lark_upload_media`） | 已测 `parent_type` 白名单校验 |
| `docs +media-preview` | 预览/下载文档媒体或评论图片 | 是（新增） | `preview_lark_media` | 已接入 MCP/REST（`lark_preview_media`） | 防路径穿越 |
| `docs +media-download` | 下载文档媒体或白板缩略图 | 是（新增） | `download_lark_media` | 已接入 MCP/REST（`lark_download_media`） | 支持 `media` / `whiteboard` 类型 |
| `docs +resource-download` | 下载文档封面资源（`type=cover`） | 是（新增独立函数） | `download_lark_cover` | 已接入 MCP/REST（`lark_download_cover`） | 防路径穿越 |
| `docs +resource-update` | 上传更新文档封面 | 是（已有内部调用） | `sync_document_to_lark_with_progress`（内部） | 随 `sync_to_lark` 触发 | 无独立公开函数 |
| `docs +resource-delete` | 删除文档封面 | 是（已有内部调用） | `sync_document_to_lark_with_progress`（内部） | 随 `sync_to_lark` 触发 | 无独立公开函数 |
| `docs +script` | 草稿校验/统计（`parse`）与初始化工作区（`init-draft`） | 是（新增） | `validate_lark_draft_script` | 已接入 MCP/REST（`lark_script`） | 已测 `doc`/`content` 互斥校验，走临时文件 |
| `docs +whiteboard-update` | 更新文档内已有画板（raw/plantuml/mermaid/svg） | 是（新增） | `update_lark_whiteboard` | 已接入 MCP/REST（`lark_update_whiteboard`） | 已测 `idempotent_token >= 10` 校验，走临时文件 |

## 二、`drive` 文档协作域

| 命令名 | 功能说明 | 是否在 `lark.rs` 封装 | Rust 函数名 | Tauri/MCP 接线状态 | 测试状态与备注 |
| --- | --- | --- | --- | --- | --- |
| `drive +copy` | 复制云文档副本（支持 wiki URL 自动解包与 `my_space`） | 是（新增，推荐） | `copy_lark_file` | 已接入 MCP/REST（`lark_copy_file`） | 已测 URL/裸 token 校验与结果归一化 |
| `drive files copy` | 原生 API 复制文件副本 | 是（新增） | `copy_lark_drive_file_raw` | 已接入 MCP/REST（`lark_copy_drive_file_raw`） | 请求体经临时 JSON 文件传入 |
| `drive files list` | 列出云盘根目录或文件夹下的文档链接与子文件夹 | 是（新增） | `list_lark_drive_files` | 已接入 Tauri（`list_lark_drive_files_cmd`）/ MCP / REST（`lark_list_drive_files`） / 首页「我的云盘」 | 已测参数构造、响应解析与本机实测拉取 |
| `drive +update-title` | 重命名文件/文件夹/在线文档/Wiki 节点 | 是（新增） | `update_lark_title` | 已接入 MCP/REST（`lark_update_title`） | 校验非空标题与 `on_extension_mismatch` |
| `drive +list-comments` | 查询文档评论列表（支持范围/解决状态/分页/反应/关系） | 是（新增） | `list_lark_comments` / `list_lark_comments_raw` | 已接入 MCP/REST（`lark_list_comments`） | 已测响应归一化解析 |
| `drive +add-comment` | 添加全文或块级锚点评论 | 是（新增） | `add_lark_comment` | 已接入 MCP/REST（`lark_add_comment`） | 实测目标参数为 `--doc`（与其它评论命令不同） |
| `drive +add-reply` | 回复已有评论 | 是（新增） | `add_lark_reply` | 已接入 MCP/REST（`lark_add_reply`） | `reply_elements` 经临时 JSON 文件传入 |
| `drive +resolve-comment` | 将评论标记为已解决 | 是（新增） | `resolve_lark_comment` | 已接入 MCP/REST（`lark_resolve_comment`） | 校验 `comment_id` 与目标类型 |
| `drive +restore-comment` | 重新打开已解决的评论 | 是（新增） | `restore_lark_comment` | 已接入 MCP/REST（`lark_restore_comment`） | 校验 `comment_id` 与目标类型 |
| `drive +update-reply` | 全量更新某条评论回复内容 | 是（新增） | `update_lark_reply` | 已接入 MCP/REST（`lark_update_reply`） | `reply_elements` 经临时 JSON 文件传入 |
| `drive +react-reply` | 为评论回复添加/移除表情回应 | 是（新增） | `react_lark_reply` | 已接入 MCP/REST（`lark_react_reply`） | 已测 `emoji` 仅允许大写/数字/下划线 |
| `drive +permission-get-setting` | 获取公开访问、分享、协作者与评论权限设置 | 是（新增） | `get_lark_permission_setting` | 已接入 MCP/REST（`lark_get_permission_setting`） | 裸 token 强制要求 `doc_type` |

## 三、`wiki` 知识库域

| 命令名 | 功能说明 | 是否在 `lark.rs` 封装 | Rust 函数名 | Tauri/MCP 接线状态 | 测试状态与备注 |
| --- | --- | --- | --- | --- | --- |
| `wiki +space-list` | 列出可访问的知识空间 | 是（新增） | `list_lark_wiki_spaces` | 已接入 MCP/REST（`lark_list_wiki_spaces`） | 已测 `page_size` 1..=50 校验与归一化解析 |
| `wiki +node-list` | 列出空间根目录或父节点下的子节点 | 是（新增） | `list_lark_wiki_nodes` | 已接入 MCP/REST（`lark_list_wiki_nodes`） | 支持 `my_library` 与 `page_all` |
| `wiki +node-get` | 获取知识库节点详情（按 `node_token`/`obj_token`/URL） | 是（新增） | `get_lark_wiki_node` | 已接入 MCP/REST（`lark_get_wiki_node`） | 实测推荐参数为 `--node-token` |

## 四、本机 `lark-cli` 实测差异备注

1. `drive +add-comment` 目标参数为 `--doc`，而 `+list-comments`、`+add-reply`、`+resolve-comment`、`+restore-comment`、`+update-reply`、`+react-reply` 使用 `--url` 或 `--token` + `--type`。
2. `drive +add-comment` 裸 token 仅接受 `doc|docx|file|sheet|slides|bitable|base`（不含 `wiki`/`apps`）。
3. `drive +copy` 为官方推荐快捷命令（自动解包 wiki URL，支持 `--folder-token my_space`），同时已补充原生 `drive files copy` 封装。
4. `wiki +node-get` 推荐使用 `--node-token`（`--token` 仅为向后兼容别名）。
5. 所有写操作在单测阶段均未触发真实联网调用，未修改用户任何云端文档。
