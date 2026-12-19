# 本地 Agent 接口

桌面程序启动后，在窗口底部点击“复制 Agent 连接配置”，将复制的 URL 和 Authorization 请求头填入 MCP 客户端。令牌每次启动都会重新生成；重启后需要重新复制配置。REST 接口使用同一个 `Authorization: Bearer <令牌>` 请求头。

也可以通过配对建立独立授权：客户端向 `POST /api/pair` 发送 `{"client_name":"我的 Agent"}`，使用返回的 `pair_id` 和 `poll_secret` 向 `POST /api/pair/{pair_id}/poll` 轮询。桌面右上角可选择“拒绝”“仅本次允许”或“信任并记住”；请求在 120 秒后过期。批准后的令牌只在首次成功轮询时返回一次，之后使用同样的 Bearer 请求头访问接口。仅本次授权随桌面程序退出而失效；记住的授权在重启后仍有效。

底部“管理 Agent”列出已信任及本次授权的 Agent，可逐个撤销。可信令牌保存在用户数据目录的 `trusted-agents.json`，桌面服务地址写入同目录 `runtime.json`，其中不包含令牌。Windows 默认目录为 `%LOCALAPPDATA%\Json2docx`；其他系统使用 `$XDG_DATA_HOME/Json2docx`，未设置时使用 `$HOME/.local/share/Json2docx`。请保护这些本地令牌文件。

对于只支持 stdio 的 MCP 客户端，可将配置中的程序路径改成 `json2docx-mcp` 可执行文件的实际位置，例如：

```json
{
  "mcpServers": {
    "json2docx": {
      "command": "C:\\path\\to\\json2docx-mcp.exe",
      "args": [],
      "env": { "JSON2DOCX_CLIENT_NAME": "我的 MCP 客户端" }
    }
  }
}
```

先启动桌面程序，再启动 MCP 客户端。桥接程序从 `runtime.json` 发现服务地址，找不到时使用 `http://127.0.0.1:17890`；可选环境变量 `JSON2DOCX_MCP_URL` 覆盖该地址。首次连接或授权被撤销后会自动发起配对；选择“信任并记住”时，客户端令牌按名称保存在同目录的 `mcp-client-token.json` 中。桥接程序将 JSON-RPC 消息写入标准输出，等待授权等诊断信息写入标准错误。

接口只监听本机地址，拒绝带有浏览器 Origin 的请求。不要把令牌粘贴到公开位置。

MCP 客户端使用 `tools/list` 查询工具；REST 客户端可使用 `GET /api/tools` 查询同一份清单，再用 `POST /api/tools/{工具名}` 提交 JSON 参数。已有 `/api/doc` 等 REST 路由仍可使用。

工具包括新建、打开、另存、模板、文档读取与修改、预览与导出、本地历史、飞书搜索/导入/同步/历史，以及工作台标签列表、切换和关闭。`save_document_as` 必须提供 `base_rev`，默认不覆盖已有文件。`select_tab` 和 `close_tab` 等待界面确认；存在未保存的未命名文档时不会替用户放弃内容。当前不能通过 Agent 关闭窗口的最后一个标签。

文档结构由统一 JSON 模型决定；编辑器中某些临时文字格式（例如字体、字号、颜色和上下标）目前尚未完整进入该模型，不能认为这些格式已经具备保存、导出和 Agent 控制的完整能力。

编辑器自动保存会核对该标签上一次确认的磁盘内容；如果其他标签、窗口或 Agent 已写入新内容，旧标签保存会报告冲突并保留本地编辑。请先导出本地内容，再重新打开磁盘版本进行处理。
