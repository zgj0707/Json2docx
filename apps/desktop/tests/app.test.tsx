// @vitest-environment jsdom
import React from "react";
import { afterEach, expect, test, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { clearImageCache } from "../src/editorExtensions";

const windowActions = vi.hoisted(() => ({ drag: vi.fn(async () => {}), maximize: vi.fn(async () => {}) }));
const bridge = vi.hoisted(() => ({ listeners: new Map<string, (event: any) => unknown>() }));

const initialDoc = {
  schema_version: "1.0", doc_id: "initial", rev: 1,
  meta: { title: "原文档", authors: [] },
  blocks: [{ id: "original", type: "paragraph", inlines: [{ type: "text", text: "原始内容" }] }],
};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (name: string) => {
    if (name === "load_initial_doc") return { doc: initialDoc, path: "" };
    if (name === "get_agent_api_info") return { url: "http://127.0.0.1:17890", rest_url: "", mcp_url: "", token: "test" };
    if (["list_doc_history", "list_recent_docs", "list_structural_templates"].includes(name)) return [];
    return null;
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async (name: string, callback: (event: any) => unknown) => {
  bridge.listeners.set(name, callback);
  return () => { if (bridge.listeners.get(name) === callback) bridge.listeners.delete(name); };
}) }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    onCloseRequested: async () => () => {}, onMoved: async () => () => {},
    startDragging: windowActions.drag, toggleMaximize: windowActions.maximize,
    minimize: async () => {}, close: async () => {}, destroy: async () => {},
  }),
}));
vi.mock("mermaid", () => ({ default: { initialize: () => {}, render: async () => ({ svg: "" }) } }));

import App from "../src/App";

afterEach(() => {
  cleanup();
  clearImageCache();
});

test("new blank tab remains responsive and preserves the previous document", async () => {
  render(<App />);
  await screen.findByText("原始内容");
  fireEvent.click(screen.getByTitle("新建空白标签页"));
  await screen.findByText("未命名文档 2");
  expect(document.querySelector(".tiptap")?.textContent).not.toContain("原始内容");
  fireEvent.click(screen.getByText("原文档"));
  await waitFor(() => expect(document.querySelector(".tiptap")?.textContent).toContain("原始内容"));
  fireEvent.click(screen.getByText("未命名文档 2"));
  await waitFor(() => expect(document.querySelector(".tiptap")?.textContent).not.toContain("原始内容"));
});

test("titlebar drag and double-click map to distinct window actions", async () => {
  windowActions.drag.mockClear();
  windowActions.maximize.mockClear();
  render(<App />);
  await screen.findByText("原始内容");
  const brand = screen.getAllByTitle("拖动窗口；双击最大化或还原")[0];
  fireEvent.mouseDown(brand, { button: 0, detail: 1 });
  fireEvent.mouseDown(brand, { button: 0, detail: 2 });
  fireEvent.mouseDown(brand, { button: 2, detail: 1 });
  expect(windowActions.drag).toHaveBeenCalledTimes(1);
  expect(windowActions.maximize).toHaveBeenCalledTimes(1);
});

test("agent can select and close a tab with an acknowledgement", async () => {
  vi.mocked(invoke).mockClear();
  render(<App />);
  await screen.findByText("原始内容");
  fireEvent.click(screen.getByTitle("新建空白标签页"));
  await screen.findByText("未命名文档 2");
  await waitFor(() => expect(bridge.listeners.has("agent:workspace-command")).toBe(true));
  await waitFor(() => expect(vi.mocked(invoke).mock.calls.some(([name, args]) => name === "register_workspace" && (args as any)?.tabs?.length === 2)).toBe(true));
  const registrations = vi.mocked(invoke).mock.calls.filter(([name]) => name === "register_workspace");
  const tabs = (registrations[registrations.length - 1][1] as any).tabs;
  const handler = bridge.listeners.get("agent:workspace-command")!;
  await act(async () => { await handler({ payload: { request_id: "select-1", action: "select_tab", tab_id: tabs[0].id } }); });
  await waitFor(() => expect(document.querySelector(".tiptap")?.textContent).toContain("原始内容"));
  await act(async () => { await handler({ payload: { request_id: "close-1", action: "close_tab", tab_id: tabs[1].id } }); });
  await waitFor(() => expect(screen.queryByText("未命名文档 2")).toBeNull());
  expect(vi.mocked(invoke).mock.calls.some(([name, args]) => name === "acknowledge_workspace_command" && (args as any)?.requestId === "select-1" && (args as any)?.ok)).toBe(true);
  expect(vi.mocked(invoke).mock.calls.some(([name, args]) => name === "acknowledge_workspace_command" && (args as any)?.requestId === "close-1" && (args as any)?.ok)).toBe(true);
});

test("agent-open creates a visible tab without replacing the existing tab", async () => {
  render(<App />);
  await screen.findByText("原始内容");
  await waitFor(() => expect(bridge.listeners.has("doc:external-updated")).toBe(true));
  const doc = { ...initialDoc, doc_id: "agent-doc", meta: { title: "Agent 新文档", authors: [] }, blocks: [] };
  await act(async () => { await bridge.listeners.get("doc:external-updated")!({ payload: { doc, path: "", source: "agent-open" } }); });
  await screen.findByText("Agent 新文档");
  expect(screen.getByText("原文档")).toBeTruthy();
  expect(document.querySelector(".tiptap")?.textContent).not.toContain("原始内容");
});

test("editor renders local images via data URI, live toc, callout variant, and page break", async () => {
  const richDoc = {
    schema_version: "1.0",
    doc_id: "rich-doc",
    rev: 1,
    meta: { title: "富文本对齐测试", authors: [] },
    blocks: [
      { id: "toc-1", type: "toc", title: "文档目录", max_depth: 3 },
      { id: "h-1", type: "heading", level: 1, inlines: [{ type: "text", text: "第一章 总览" }] },
      { id: "img-1", type: "image", src: "docs/examples/demo-chart.png", alt: "图表", caption: "架构图", width_percent: 60, align: "center" },
      { id: "cal-1", type: "callout", variant: "warning", title: "注意", blocks: [{ id: "cal-p", type: "paragraph", inlines: [{ type: "text", text: "提示正文" }] }] },
      { id: "pb-1", type: "page_break" },
    ],
  };
  vi.mocked(invoke).mockImplementation(async (name: string, args?: any) => {
    if (name === "load_initial_doc") return { doc: richDoc, path: "E:\\aigc\\Rust\\Json2docx\\docs\\examples\\demo-report.json" };
    if (name === "get_agent_api_info") return { url: "http://127.0.0.1:17890", rest_url: "", mcp_url: "", token: "test" };
    if (name === "read_local_image_data_uri") return `data:image/png;base64,MOCK(${args?.path})`;
    if (["list_doc_history", "list_recent_docs", "list_structural_templates"].includes(name)) return [];
    return null;
  });

  render(<App />);
  await screen.findByText("文档目录");
  await waitFor(() => {
    const img = document.querySelector(".editor-figure img") as HTMLImageElement | null;
    expect(img?.getAttribute("src")).toBe("data:image/png;base64,MOCK(docs/examples/demo-chart.png)");
  });
  expect(screen.getByText("架构图")).toBeTruthy();
  expect(document.querySelector(".editor-toc-link")?.textContent).toBe("第一章 总览");
  expect(document.querySelector('blockquote[data-callout-variant="warning"]')).toBeTruthy();
  expect(document.querySelector('p[data-special-kind="page_break"]')).toBeTruthy();
});

test("toolbar keeps only home/insert tabs and merges review/view controls into home", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "开始" });
  expect(screen.getByRole("button", { name: "插入" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "页面" })).toBeNull();
  expect(screen.queryByRole("button", { name: "审阅" })).toBeNull();
  expect(screen.queryByRole("button", { name: "视图" })).toBeNull();
  expect(screen.queryByText("排版质检")).toBeNull();
  expect(screen.queryByText("编辑模式")).toBeNull();
  expect(screen.queryByText(/拖动标签可排序/)).toBeNull();
  expect(screen.getByText("版本控制")).toBeTruthy();
  const previewBtn = screen.getByRole("button", { name: "预览窗格" });
  expect(previewBtn.closest(".statusbar")).toBeTruthy();
  expect(screen.getByText("左侧大纲")).toBeTruthy();
  expect(screen.getByDisplayValue("100%")).toBeTruthy();
});

test("preview pane toggles on the right while keeping editor visible and supports Alt+P", async () => {
  vi.mocked(invoke).mockImplementation(async (name: string) => {
    if (name === "load_initial_doc") return { doc: initialDoc, path: "" };
    if (name === "get_agent_api_info") return { url: "http://127.0.0.1:17890", rest_url: "", mcp_url: "", token: "test" };
    if (name === "render_preview_html") return "<html><body><article>预览内容</article></body></html>";
    if (["list_doc_history", "list_recent_docs", "list_structural_templates"].includes(name)) return [];
    return null;
  });

  render(<App />);
  await screen.findByText("原始内容");
  expect(document.querySelector(".preview-pane")).toBeNull();

  fireEvent.click(screen.getByText("预览窗格"));
  await waitFor(() => expect(document.querySelector(".preview-pane")).toBeTruthy());
  expect(document.querySelector(".tiptap")?.textContent).toContain("原始内容");
  expect(screen.getByRole("separator", { name: "调整预览窗格宽度" })).toBeTruthy();
  await waitFor(() => {
    const iframe = screen.getByTitle("export-preview") as HTMLIFrameElement;
    expect(iframe.getAttribute("srcdoc")).toContain("预览内容");
  });

  fireEvent.keyDown(window, { key: "p", altKey: true });
  await waitFor(() => expect(document.querySelector(".preview-pane")).toBeNull());
});
