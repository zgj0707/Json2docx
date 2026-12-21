// @vitest-environment jsdom
import React from "react";
import { readFileSync } from "node:fs";
import { afterEach, expect, test, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { clearImageCache } from "../src/editorExtensions";

const windowActions = vi.hoisted(() => ({ drag: vi.fn(async () => {}), maximize: vi.fn(async () => {}) }));
const bridge = vi.hoisted(() => ({ listeners: new Map<string, (event: any) => unknown>() }));
const editorAccess = vi.hoisted(() => ({ current: null as any }));

vi.mock("@tiptap/react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@tiptap/react")>();
  return {
    ...actual,
    useEditor: (...args: Parameters<typeof actual.useEditor>) => {
      const editor = actual.useEditor(...args);
      editorAccess.current = editor;
      return editor;
    },
  };
});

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
  editorAccess.current = null;
  vi.unstubAllGlobals();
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

test("pairing card and agent manager handle decisions, events, and revocation", async () => {
  type Pair = { pair_id: string; client_name: string; created_at_ms: number; expires_at_ms: number };
  type Agent = { id: string; client_name: string; created_at_ms: number; last_used_at_ms: number | null; remembered: boolean };
  let pending: Pair[] = [{ pair_id: "pair-1", client_name: "测试 Agent", created_at_ms: Date.now(), expires_at_ms: Date.now() + 120000 }];
  let agents: Agent[] = [];
  vi.mocked(invoke).mockImplementation(async (name: string, args?: any) => {
    if (name === "load_initial_doc") return { doc: initialDoc, path: "" };
    if (name === "get_agent_api_info") return { url: "http://127.0.0.1:17890", rest_url: "", mcp_url: "mcp", token: "test" };
    if (name === "list_pending_pairings") return [...pending];
    if (name === "list_trusted_agents") return [...agents];
    if (name === "decide_pairing") {
      const pair = pending.find((item) => item.pair_id === args.pairId)!;
      pending = pending.filter((item) => item.pair_id !== args.pairId);
      if (args.decision !== "deny") agents.push({ id: args.pairId, client_name: pair.client_name, created_at_ms: Date.now(), last_used_at_ms: null, remembered: args.decision === "trust" });
      return null;
    }
    if (name === "revoke_trusted_agent") { agents = agents.filter((agent) => agent.id !== args.id); return null; }
    if (["list_doc_history", "list_recent_docs", "list_structural_templates"].includes(name)) return [];
    return null;
  });
  render(<App />);
  const card = await screen.findByRole("dialog", { name: "Agent 连接请求" });
  expect(within(card).getByText("测试 Agent")).toBeTruthy();
  expect(within(card).getByRole("button", { name: "拒绝" })).toBeTruthy();
  expect(within(card).getByRole("button", { name: "仅本次允许" })).toBeTruthy();
  fireEvent.click(within(card).getByRole("button", { name: "信任并记住（永久）" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Agent 连接请求" })).toBeNull());
  expect(vi.mocked(invoke)).toHaveBeenCalledWith("decide_pairing", { pairId: "pair-1", decision: "trust" });

  await screen.findByRole("button", { name: "Agent 配置" });
  fireEvent.click(screen.getByRole("button", { name: "管理 Agent" }));
  const manager = screen.getByRole("dialog", { name: "Agent 连接管理" });
  expect(within(manager).getByRole("button", { name: "复制永久 Agent 连接配置" })).toBeTruthy();
  expect(within(manager).getByText("测试 Agent")).toBeTruthy();
  expect(within(manager).getByText("已信任")).toBeTruthy();
  fireEvent.click(within(manager).getByRole("button", { name: "撤销 测试 Agent" }));
  await within(manager).findByText("暂无已授权 Agent");
  expect(vi.mocked(invoke)).toHaveBeenCalledWith("revoke_trusted_agent", { id: "pair-1" });

  await waitFor(() => expect(bridge.listeners.has("agent:pair-request")).toBe(true));
  pending = [{ pair_id: "pair-2", client_name: "临时 Agent", created_at_ms: Date.now(), expires_at_ms: Date.now() + 120000 }];
  await act(async () => { await bridge.listeners.get("agent:pair-request")!({ payload: null }); });
  const onceCard = await screen.findByRole("dialog", { name: "Agent 连接请求" });
  fireEvent.click(within(onceCard).getByRole("button", { name: "仅本次允许" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Agent 连接请求" })).toBeNull());
  expect(within(manager).getByText("本次")).toBeTruthy();
  expect(vi.mocked(invoke)).toHaveBeenCalledWith("decide_pairing", { pairId: "pair-2", decision: "allow_once" });

  pending = [{ pair_id: "pair-3", client_name: "被拒 Agent", created_at_ms: Date.now(), expires_at_ms: Date.now() + 120000 }];
  await act(async () => { await bridge.listeners.get("agent:pair-request")!({ payload: null }); });
  const denyCard = await screen.findByRole("dialog", { name: "Agent 连接请求" });
  fireEvent.click(within(denyCard).getByRole("button", { name: "拒绝" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Agent 连接请求" })).toBeNull());
  expect(vi.mocked(invoke)).toHaveBeenCalledWith("decide_pairing", { pairId: "pair-3", decision: "deny" });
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

function mockDocument(doc: any, options: { path?: string; saveError?: boolean } = {}) {
  vi.mocked(invoke).mockClear();
  vi.mocked(invoke).mockImplementation(async (name: string) => {
    if (name === "load_initial_doc") return { doc, path: options.path ?? "" };
    if (name === "get_agent_api_info") return { url: "http://127.0.0.1:17890", rest_url: "", mcp_url: "mcp", token: "test" };
    if (options.saveError && name === "save_doc_to_file") throw new Error("disk unavailable");
    if (name === "render_preview_html") return "<html><body>预览</body></html>";
    if (["list_doc_history", "list_recent_docs", "list_structural_templates"].includes(name)) return [];
    return null;
  });
}

const openAnnotation = {
  id: "a-open", block_id: "original", quote: "原始", comment: "请调整措辞",
  status: "open", created_at_ms: 1, updated_at_ms: 1,
};
const resolvedAnnotation = {
  id: "a-resolved", block_id: "original", quote: "内容", comment: "检查内容",
  status: "resolved", resolution: "已经检查", created_at_ms: 1, updated_at_ms: 2,
};

test("annotation rail copies, filters, resolves, reopens and deletes independently of the dock", async () => {
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("isSecureContext", true);
  vi.stubGlobal("navigator", new Proxy(navigator, {
    get(target, property) {
      if (property === "clipboard") return { writeText };
      const value = Reflect.get(target, property, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  }));
  mockDocument({ ...initialDoc, annotations: [openAnnotation, resolvedAnnotation] });
  render(<App />);
  await screen.findByText("请调整措辞");

  const dock = document.querySelector(".annotations-margin-rail") as HTMLElement;
  const paper = document.querySelector(".a4-paper") as HTMLElement;
  expect(dock.parentElement).toBe(paper.parentElement);
  expect(paper.nextElementSibling).toBe(dock);
  expect(dock.closest(".canvas-scroll")).toBeTruthy();
  expect(dock.closest(".right-dock")).toBeNull();
  expect(document.querySelector(".right-dock")).toBeNull();
  expect(within(dock).getByText("原始")).toBeTruthy();
  expect(within(dock).queryByText("检查内容")).toBeNull();
  const status = document.querySelector(".statusbar") as HTMLElement;
  expect(within(status).getByRole("button", { name: "批注" }).textContent).toContain("1");

  fireEvent.click(within(dock).getByText("复制批注"));
  await waitFor(() => expect(writeText).toHaveBeenCalled());
  expect(JSON.parse(writeText.mock.calls[0][0])).toEqual([{ id: "a-open", block_id: "original", quote: "原始", comment: "请调整措辞" }]);

  fireEvent.click(within(dock).getByRole("button", { name: "已解决" }));
  expect(within(status).getByRole("button", { name: "批注" }).textContent).toBe("批注");
  fireEvent.click(within(dock).getByRole("button", { name: /已解决 2/ }));
  expect(within(dock).getByText("已经检查")).toBeTruthy();
  const reopenedCard = within(dock).getByText("请调整措辞").closest("article")!;
  fireEvent.click(within(reopenedCard).getByRole("button", { name: "重开" }));
  expect(within(status).getByRole("button", { name: "批注" }).textContent).toContain("1");
  fireEvent.click(within(dock).getByRole("button", { name: /待处理 1/ }));
  fireEvent.click(within(dock).getByRole("button", { name: "删除" }));
  expect(within(dock).queryByText("请调整措辞")).toBeNull();
  expect(within(status).getByRole("button", { name: "批注" }).textContent).toBe("批注");

  fireEvent.click(screen.getByText("版本控制"));
  expect(document.querySelector(".history-drawer")?.closest(".right-dock")).toBeTruthy();
  expect(screen.queryByRole("tab", { name: "批注" })).toBeNull();
  expect(document.querySelector(".annotations-margin-rail")).toBe(dock);
  fireEvent.click(screen.getByRole("tab", { name: "预览" }));
  expect(screen.getByTitle("export-preview")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "关闭右侧面板" }));
  expect(document.querySelector(".right-dock")).toBeNull();
  expect(document.querySelector(".annotations-margin-rail")).toBe(dock);
});

test("block controls are visible and clickable in their own paper-stage column", async () => {
  const css = document.createElement("style");
  css.textContent = readFileSync("src/styles.css", "utf8");
  document.head.appendChild(css);
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("isSecureContext", true);
  vi.stubGlobal("navigator", new Proxy(navigator, {
    get(target, property) {
      if (property === "clipboard") return { writeText };
      const value = Reflect.get(target, property, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  }));
  try {
    mockDocument(initialDoc);
    render(<App />);
    const button = await screen.findByTitle("点击复制 Block 编号 (original / paragraph)");
    const pill = button.closest(".block-id-pill") as HTMLElement;
    const gutter = pill.closest(".block-id-gutter") as HTMLElement;
    const paper = document.querySelector(".a4-paper") as HTMLElement;
    const stage = document.querySelector(".paper-stage") as HTMLElement;
    expect(gutter.parentElement).toBe(stage);
    expect(gutter.nextElementSibling).toBe(paper);
    expect(paper.contains(gutter)).toBe(false);
    expect(getComputedStyle(pill).opacity).toBe("0.72");
    expect(getComputedStyle(pill).pointerEvents).toBe("auto");
    expect(getComputedStyle(gutter).pointerEvents).toBe("auto");
    fireEvent.click(button);
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("original"));
  } finally {
    css.remove();
  }
});

test("empty annotation rail remains visible when the dock opens and closes", async () => {
  mockDocument(initialDoc);
  render(<App />);
  await screen.findByText("原始内容");
  const rail = document.querySelector(".annotations-margin-rail") as HTMLElement;
  expect(within(rail).getByText("选中正文即可添加批注")).toBeTruthy();
  expect(within(rail).queryByText("复制批注")).toBeNull();
  expect(rail.querySelector(".annotations-cards-layer")?.classList.contains("anchored")).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "预览窗格" }));
  expect(document.querySelector(".preview-pane")).toBeTruthy();
  expect(document.querySelector(".annotations-margin-rail")).toBe(rail);
  fireEvent.click(screen.getByRole("button", { name: "关闭右侧面板" }));
  expect(document.querySelector(".right-dock")).toBeNull();
  expect(document.querySelector(".annotations-margin-rail")).toBe(rail);
  const scrollIntoView = vi.fn();
  Object.defineProperty(rail, "scrollIntoView", { value: scrollIntoView });
  fireEvent.click(within(document.querySelector(".statusbar") as HTMLElement).getByRole("button", { name: "批注" }));
  expect(scrollIntoView).toHaveBeenCalled();
  expect(document.querySelector(".annotations-margin-rail")).toBe(rail);
});

test("clicking an annotation mark reveals its filtered card and clicking the card selects its text", async () => {
  mockDocument({ ...initialDoc, annotations: [openAnnotation, resolvedAnnotation] });
  render(<App />);
  await screen.findByText("请调整措辞");
  const rail = document.querySelector(".annotations-margin-rail") as HTMLElement;
  const mark = await waitFor(() => {
    const element = document.querySelector('[data-annotation-id="a-resolved"]');
    expect(element).toBeTruthy();
    return element!;
  });
  expect(within(rail).queryByText("检查内容")).toBeNull();
  fireEvent.click(mark);
  const card = within(rail).getByText("检查内容").closest(".annotation-card") as HTMLElement;
  expect(card.classList.contains("active")).toBe(true);
  expect(within(rail).getByRole("button", { name: /已解决 1/ }).getAttribute("aria-pressed")).toBe("true");
  await waitFor(() => expect(document.querySelector('[data-annotation-id="a-resolved"].active')).toBeTruthy());
  fireEvent.click(card);
  const { from, to } = editorAccess.current.state.selection;
  expect(editorAccess.current.state.doc.textBetween(from, to)).toBe("内容");
  const statusButton = within(document.querySelector(".statusbar") as HTMLElement).getByRole("button", { name: "批注" });
  fireEvent.click(statusButton);
  expect(within(rail).getByText("请调整措辞")).toBeTruthy();
  expect(within(rail).queryByText("检查内容")).toBeNull();
});

test("annotation cards follow anchors, avoid collisions and remeasure for resize and zoom", async () => {
  const callbacks = new Set<ResizeObserverCallback>();
  class FakeResizeObserver {
    constructor(private callback: ResizeObserverCallback) { callbacks.add(callback); }
    observe() {}
    unobserve() {}
    disconnect() { callbacks.delete(this.callback); }
  }
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  let fallbackHeight = 130;
  const rect = (top: number, width: number, height: number): DOMRect => ({
    x: 0, y: top, left: 0, right: width, top, bottom: top + height, width, height, toJSON() {},
  });
  const measure = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const scale = Number((document.querySelector(".a4-paper") as HTMLElement | null)?.style.zoom) || 1;
    if (this.classList.contains("paper-stage")) return rect(100, 1300, 1200);
    if (this.classList.contains("a4-paper")) return rect(100, 816 * scale, 1040 * scale);
    if (this.classList.contains("annotations-cards-layer")) return rect(170, 264, 0);
    if (this.classList.contains("annotation-card")) return rect(0, 264, this.textContent?.includes("找不到原文") ? fallbackHeight : 120);
    if (this.getAttribute("data-annotation-id") === "a-open") return rect(100 + 350 * scale, 60, 20);
    if (this.matches(".tiptap > p")) return rect(100 + 300 * scale, 400, 40);
    return rect(0, 0, 0);
  });
  try {
    mockDocument({ ...initialDoc, annotations: [
      openAnnotation,
      { ...openAnnotation, id: "a-fallback", quote: "不在正文", comment: "找不到原文" },
    ] });
    render(<App />);
    const fallback = (await screen.findByText("找不到原文")).closest(".annotation-card") as HTMLElement;
    const anchored = screen.getByText("请调整措辞").closest(".annotation-card") as HTMLElement;
    const layer = document.querySelector(".annotations-cards-layer") as HTMLElement;
    await waitFor(() => {
      expect(layer.classList.contains("anchored")).toBe(true);
      expect(fallback.style.top).toBe("230px");
      expect(anchored.style.top).toBe("370px");
      expect(layer.style.minHeight).toBe("490px");
    });
    fallbackHeight = 210;
    act(() => callbacks.forEach((callback) => callback([], {} as ResizeObserver)));
    await waitFor(() => expect(anchored.style.top).toBe("450px"));
    fireEvent.change(screen.getByDisplayValue("100%"), { target: { value: "125" } });
    await waitFor(() => {
      expect(fallback.style.top).toBe("305px");
      expect(anchored.style.top).toBe("525px");
      expect(layer.style.minHeight).toBe("645px");
      expect((document.querySelector(".block-id-pill") as HTMLElement).style.top).toBe("375px");
    });
  } finally {
    measure.mockRestore();
  }
});

test("locating uses surrounding context, activates the decoration, and does not change document content", async () => {
  const annotatedDoc = {
    ...initialDoc,
    blocks: [{ id: "original", type: "paragraph", inlines: [
      { type: "text", text: "甲重复 乙" },
      { type: "text", text: "重", marks: [{ type: "bold" }] },
      { type: "text", text: "复尾" },
    ] }],
    annotations: [{ ...openAnnotation, quote: "重复", prefix: "乙", suffix: "尾" }],
  };
  mockDocument(annotatedDoc);
  render(<App />);
  await screen.findByText("请调整措辞");
  await waitFor(() => expect(document.querySelectorAll('[data-annotation-id="a-open"]').length).toBeGreaterThan(0));
  const marks = Array.from(document.querySelectorAll('[data-annotation-id="a-open"]'));
  expect(marks.map((node) => node.textContent).join("")).toBe("重复");
  expect(marks[0].previousSibling?.textContent ?? marks[0].parentElement?.previousSibling?.textContent).toContain("乙");
  const before = JSON.stringify(editorAccess.current.getJSON());
  fireEvent.click(screen.getByRole("button", { name: "定位" }));
  await waitFor(() => expect(document.querySelector('[data-annotation-id="a-open"].active')).toBeTruthy());
  const { from, to } = editorAccess.current.state.selection;
  expect(editorAccess.current.state.doc.textBetween(from, to)).toBe("重复");
  expect(JSON.stringify(editorAccess.current.getJSON())).toBe(before);
});

test("selected text can be annotated with context and saved through the existing command", async () => {
  mockDocument(initialDoc);
  render(<App />);
  await screen.findByText("原始内容");
  const rail = document.querySelector(".annotations-margin-rail") as HTMLElement;
  fireEvent.click(within(rail).getByRole("button", { name: "已解决" }));
  act(() => { editorAccess.current.commands.setTextSelection({ from: 2, to: 4 }); });
  const bubble = await waitFor(() => document.querySelector(".annotation-bubble") as HTMLElement);
  expect(bubble).toBeTruthy();
  fireEvent.mouseDown(bubble);
  fireEvent.click(bubble);
  const input = screen.getByPlaceholderText("写给 Agent 的修改意见") as HTMLTextAreaElement;
  expect(document.activeElement).toBe(input);
  fireEvent.change(input, { target: { value: "请改写" } });
  fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
  expect(screen.getByRole("dialog", { name: "添加批注" })).toBeTruthy();
  fireEvent.keyDown(input, { key: "Enter" });
  await screen.findByText("请改写");
  expect(within(rail).getByRole("button", { name: /待处理 1/ }).getAttribute("aria-pressed")).toBe("true");
  expect(within(rail).getByText("请改写").closest(".annotation-card")?.classList.contains("active")).toBe(true);
  expect(document.querySelector(".right-dock")).toBeNull();
  expect(document.querySelector(".doc-annotation-mark.active")?.textContent).toBe("始内");
  await waitFor(() => {
    const call = vi.mocked(invoke).mock.calls.find(([name, args]) => name === "sync_active_tab" && (args as any)?.doc?.annotations?.some((item: any) => item.comment === "请改写"));
    expect(call).toBeTruthy();
    const saved = (call![1] as any).doc;
    expect(saved.rev).toBe(2);
    expect(saved.blocks).toEqual(initialDoc.blocks);
    expect(saved.annotations[0]).toMatchObject({ block_id: "original", quote: "始内", prefix: "原", suffix: "容", comment: "请改写", status: "open" });
  });
});

test("annotation matching falls back to another block when its original block no longer contains the quote", async () => {
  mockDocument({ ...initialDoc, blocks: [
    { id: "original", type: "paragraph", inlines: [{ type: "text", text: "已修改" }] },
    { id: "other", type: "paragraph", inlines: [{ type: "text", text: "目标内容在此" }] },
  ], annotations: [{ ...openAnnotation, quote: "目标内容" }] });
  render(<App />);
  await screen.findByText("请调整措辞");
  await waitFor(() => expect(document.querySelector('[data-annotation-id="a-open"]')?.textContent).toBe("目标内容"));
  fireEvent.click(screen.getByRole("button", { name: "定位" }));
  expect(editorAccess.current.state.doc.textBetween(editorAccess.current.state.selection.from, editorAccess.current.state.selection.to)).toBe("目标内容");
});

test("table alignment survives without grid width and context controls stack with find", async () => {
  mockDocument({ ...initialDoc, blocks: [{
    id: "table", type: "table", alignments: ["right"], rows: [{ cells: [{ inlines: [{ type: "text", text: "单元格" }] }] }],
  }] });
  render(<App />);
  await screen.findByText("单元格");
  const cell = document.querySelector(".tiptap td") as HTMLTableCellElement;
  expect(cell.style.textAlign).toBe("right");
  expect(cell.hasAttribute("data-grid-width")).toBe(false);
  act(() => { editorAccess.current.commands.setTextSelection(4); });
  fireEvent.keyDown(window, { key: "f", ctrlKey: true });
  const layer = document.querySelector(".context-bars-layer") as HTMLElement;
  await waitFor(() => expect(layer.querySelector(".table-context-bar")).toBeTruthy());
  expect(layer.querySelector(".find-bar")).toBeTruthy();
  expect((within(layer).getByRole("button", { name: "合并单元格" }) as HTMLButtonElement).disabled).toBe(true);
  expect((within(layer).getByRole("button", { name: "拆分单元格" }) as HTMLButtonElement).disabled).toBe(true);
  act(() => { editorAccess.current.commands.updateAttributes("tableCell", { cellAlign: "center", gridWidthPercent: 35 }); });
  await waitFor(() => {
    const updated = document.querySelector(".tiptap td") as HTMLTableCellElement;
    expect(updated.style.textAlign).toBe("center");
    expect(updated.style.width).toBe("35%");
    expect(updated.getAttribute("data-grid-width")).toBe("35");
  });
});

test("color palette is positioned relative to its button", async () => {
  mockDocument(initialDoc);
  render(<App />);
  await screen.findByText("原始内容");
  const button = screen.getByTitle("文字颜色");
  vi.spyOn(button, "getBoundingClientRect").mockReturnValue({ left: 140, right: 166, top: 210, bottom: 236, width: 26, height: 26, x: 140, y: 210, toJSON() {} });
  fireEvent.click(button);
  const popover = document.querySelector(".color-popover") as HTMLElement;
  expect(popover.style.left).toBe("140px");
  expect(popover.style.top).toBe("242px");
});

test("failed autosave shows the error pill", async () => {
  mockDocument({ ...initialDoc, annotations: [openAnnotation] }, { path: "C:\\work\\doc.json", saveError: true });
  render(<App />);
  await screen.findByText("请调整措辞");
  fireEvent.click(within(document.querySelector(".annotation-card") as HTMLElement).getByRole("button", { name: "已解决" }));
  await waitFor(() => expect(document.querySelector(".autosave-pill.error")?.textContent).toContain("保存失败"));
});

test("replace all visits nested lists, callouts, table headers and cells, and grid columns", async () => {
  const inlines = [{ type: "text", text: "旧词" }];
  const nestedDoc = { ...initialDoc, blocks: [
    { id: "list", type: "list", kind: "unordered", items: [{ inlines, children: [{ id: "child", type: "paragraph", inlines }] }] },
    { id: "callout", type: "callout", variant: "tip", blocks: [{ id: "callout-child", type: "paragraph", inlines }] },
    { id: "table", type: "table", headers: [{ cells: [{ inlines }] }], rows: [{ cells: [{ inlines }] }] },
    { id: "grid", type: "grid", columns: [{ width_ratio: 1, blocks: [{ id: "grid-child", type: "paragraph", inlines }] }] },
  ] };
  mockDocument(nestedDoc);
  render(<App />);
  await screen.findByText("原文档");
  fireEvent.keyDown(window, { key: "f", ctrlKey: true });
  fireEvent.change(screen.getByPlaceholderText("查找内容..."), { target: { value: "旧词" } });
  fireEvent.change(screen.getByPlaceholderText("替换为..."), { target: { value: "新词" } });
  fireEvent.click(screen.getByRole("button", { name: "全部替换" }));
  await screen.findByText("已替换 6 处「旧词」");
  await waitFor(() => {
    const call = vi.mocked(invoke).mock.calls.find(([name, args]) => name === "sync_active_tab" && (args as any)?.doc?.rev === 2);
    expect(call).toBeTruthy();
    const saved = (call![1] as any).doc.blocks;
    expect(JSON.stringify(saved)).not.toContain("旧词");
    expect(JSON.stringify(saved).match(/新词/g)).toHaveLength(6);
  });
});

test("rendered workspace and dock contain no middle dot", async () => {
  mockDocument({ ...initialDoc, annotations: [openAnnotation] });
  render(<App />);
  await screen.findByText("请调整措辞");
  expect(document.body.textContent).not.toContain("·");
  fireEvent.click(screen.getByText("版本控制"));
  expect(document.body.textContent).not.toContain("·");
  fireEvent.click(screen.getByRole("tab", { name: "预览" }));
  expect(document.body.textContent).not.toContain("·");
});

test("format painter waits for mouseup, supports inline+paragraph styles, double-click lock, and Escape cancel", async () => {
  const painterDoc = {
    ...initialDoc,
    blocks: [
      {
        id: "src-h",
        type: "heading",
        level: 2,
        inlines: [
          {
            type: "text",
            text: "源标题",
            marks: [{ type: "bold" }, { type: "italic" }, { type: "link", href: "https://example.com", title: "示例" }],
          },
        ],
      },
      {
        id: "src-code",
        type: "paragraph",
        align: "left",
        inlines: [{ type: "text", text: "源行内代码", marks: [{ type: "code" }] }],
      },
      { id: "dst-1", type: "paragraph", align: "left", inlines: [{ type: "text", text: "第一段目标文字" }] },
      { id: "dst-2", type: "paragraph", align: "left", inlines: [{ type: "text", text: "第二段目标文字" }] },
    ],
  };
  const origRangeClientRects = Range.prototype.getClientRects;
  const origRangeBoundingRect = Range.prototype.getBoundingClientRect;
  const origTextClientRects = (Text.prototype as any).getClientRects;
  const zeroRect = { x: 0, y: 0, left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON() {} };
  Range.prototype.getClientRects = (() => [zeroRect]) as any;
  Range.prototype.getBoundingClientRect = (() => zeroRect) as any;
  (Text.prototype as any).getClientRects = () => [zeroRect];
  try {
  mockDocument(painterDoc);
  render(<App />);
  await screen.findByText("第一段目标文字");

  const findTextPos = (needle: string): number => {
    let found = -1;
    editorAccess.current.state.doc.descendants((node: any, pos: number) => {
      if (found === -1 && node.isText && typeof node.text === "string") {
        const idx = node.text.indexOf(needle);
        if (idx >= 0) found = pos + idx;
      }
    });
    return found;
  };

  // 把光标放到源标题里并设置居中对齐
  const srcPos = findTextPos("源标题");
  expect(srcPos).toBeGreaterThan(0);
  act(() => {
    editorAccess.current.chain().setTextSelection({ from: srcPos, to: srcPos + 2 }).setTextAlign("center").run();
  });

  const painterBtn = screen.getByRole("button", { name: "格式刷" });
  const wrap = document.querySelector(".tiptap-wrap") as HTMLElement;

  // 1) 单击进入单次模式
  fireEvent.click(painterBtn, { detail: 1 });
  expect(painterBtn.classList.contains("active")).toBe(true);
  expect(painterBtn.getAttribute("aria-pressed")).toBe("true");
  expect(wrap.classList.contains("format-painter-active")).toBe(true);

  // 2) 仅触发 selectionUpdate（模拟拖动过程中未松开鼠标）：不应提前应用或退出格式刷
  const dst1Pos = findTextPos("第一段目标文字");
  expect(dst1Pos).toBeGreaterThan(0);
  act(() => {
    editorAccess.current.commands.setTextSelection({ from: dst1Pos, to: dst1Pos + 3 });
  });
  expect(painterBtn.classList.contains("active")).toBe(true);
  expect(wrap.classList.contains("format-painter-active")).toBe(true);
  expect(editorAccess.current.isActive("bold")).toBe(false);

  // 3) 松开鼠标 mouseup 后才真正应用（含行内 + 段落），且单次模式自动退出
  fireEvent.mouseUp(wrap);
  await waitFor(() => {
    expect(wrap.classList.contains("format-painter-active")).toBe(false);
  });
  expect(painterBtn.getAttribute("aria-pressed")).toBe("false");
  expect(editorAccess.current.isActive("bold")).toBe(true);
  expect(editorAccess.current.isActive("italic")).toBe(true);
  expect(editorAccess.current.isActive("link")).toBe(true);
  expect(editorAccess.current.getAttributes("link").href).toBe("https://example.com");
  expect(editorAccess.current.isActive("heading", { level: 2 })).toBe(true);
  expect(editorAccess.current.isActive({ textAlign: "center" })).toBe(true);

  // 3b) 单独验证行内 code 格式采集与应用
  const codeSrcPos = findTextPos("源行内代码");
  act(() => {
    editorAccess.current.commands.setTextSelection({ from: codeSrcPos, to: codeSrcPos + 2 });
  });
  fireEvent.click(painterBtn, { detail: 1 });
  const dst1CodePos = findTextPos("目标文字");
  expect(dst1CodePos).toBeGreaterThan(0);
  act(() => {
    editorAccess.current.commands.setTextSelection({ from: dst1CodePos, to: dst1CodePos + 2 });
  });
  fireEvent.mouseUp(wrap);
  await waitFor(() => {
    expect(editorAccess.current.isActive("code")).toBe(true);
  });

  // 回到源标题以便双击锁定连续刷
  const srcPosAgain = findTextPos("源标题");
  act(() => {
    editorAccess.current.commands.setTextSelection({ from: srcPosAgain, to: srcPosAgain + 2 });
  });

  // 4) 双击锁定连续模式：可连续应用多处
  fireEvent.doubleClick(painterBtn);
  await waitFor(() => {
    expect(screen.getByRole("button", { name: "格式刷(连)" })).toBeTruthy();
  });
  const lockedBtn = screen.getByRole("button", { name: "格式刷(连)" });
  expect(lockedBtn.classList.contains("locked")).toBe(true);
  expect(wrap.classList.contains("format-painter-active")).toBe(true);

  const dst2Pos = findTextPos("第二段目标文字");
  expect(dst2Pos).toBeGreaterThan(0);
  act(() => {
    editorAccess.current.commands.setTextSelection({ from: dst2Pos, to: dst2Pos + 3 });
  });
  fireEvent.mouseUp(wrap);
  await waitFor(() => {
    expect(editorAccess.current.isActive("bold")).toBe(true);
  });
  // 连续模式下不会自动退出
  expect(screen.getByRole("button", { name: "格式刷(连)" })).toBeTruthy();
  expect(wrap.classList.contains("format-painter-active")).toBe(true);

  // 5) Escape 键取消
  fireEvent.keyDown(window, { key: "Escape" });
  await waitFor(() => {
    expect(wrap.classList.contains("format-painter-active")).toBe(false);
  });
  expect(screen.getByRole("button", { name: "格式刷" }).getAttribute("aria-pressed")).toBe("false");
  } finally {
    Range.prototype.getClientRects = origRangeClientRects;
    Range.prototype.getBoundingClientRect = origRangeBoundingRect;
    if (origTextClientRects) (Text.prototype as any).getClientRects = origTextClientRects;
    else delete (Text.prototype as any).getClientRects;
  }
});

test("file menu opens cleanly and home view groups, filters, and opens recent docs", async () => {
  const now = Date.now();
  const recentItems = [
    { path: "E:\\docs\\today.json", title: "今日评审纪要", opened_at_ms: now, is_lark: false, lark_url: null },
    { path: "E:\\docs\\lark-week.json", title: "飞书周报同步稿", opened_at_ms: now - 3 * 86_400_000, is_lark: true, lark_url: "https://feishu.cn/docx/abc" },
  ];
  vi.mocked(invoke).mockImplementation(async (name: string) => {
    if (name === "load_initial_doc") return { doc: initialDoc, path: "" };
    if (name === "get_agent_api_info") return { url: "http://127.0.0.1:17890", rest_url: "", mcp_url: "http://127.0.0.1:17890/mcp", token: "temp" };
    if (name === "issue_permanent_agent_config") return { url: "http://127.0.0.1:17890", rest_url: "", mcp_url: "http://127.0.0.1:17890/mcp", token: "perm-tok" };
    if (name === "list_recent_docs") return recentItems;
    if (name === "open_recent_doc") return { doc: { ...initialDoc, doc_id: "today", meta: { title: "今日评审纪要", authors: [] }, blocks: [{ id: "t1", type: "paragraph", inlines: [{ type: "text", text: "纪要正文" }] }] }, path: "E:\\docs\\today.json" };
    if (["list_doc_history", "list_structural_templates", "list_pending_pairings", "list_trusted_agents"].includes(name)) return [];
    return null;
  });

  render(<App />);
  await screen.findByText("原始内容");

  fireEvent.click(screen.getByRole("button", { name: "文件" }));
  expect(screen.getByRole("button", { name: /返回首页/ })).toBeTruthy();
  expect(screen.getByRole("button", { name: /打开 JSON 文档/ })).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: /返回首页/ }));
  const home = await screen.findByRole("region", { name: "文档首页" });
  expect(within(home).getByText("今天")).toBeTruthy();
  expect(within(home).getByText("7天内")).toBeTruthy();
  expect(within(home).getByText("今日评审纪要")).toBeTruthy();
  expect(within(home).getByText("飞书周报同步稿")).toBeTruthy();

  fireEvent.change(within(home).getByPlaceholderText("搜索文档标题或路径..."), { target: { value: "飞书" } });
  expect(within(home).queryByText("今日评审纪要")).toBeNull();
  expect(within(home).getByText("飞书周报同步稿")).toBeTruthy();

  fireEvent.change(within(home).getByPlaceholderText("搜索文档标题或路径..."), { target: { value: "" } });
  fireEvent.click(within(home).getByText("今日评审纪要"));
  await screen.findByText("纪要正文");

  const writeText = vi.fn(async () => {});
  Object.defineProperty(window, "isSecureContext", { configurable: true, value: true });
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  fireEvent.click(screen.getByRole("button", { name: "Agent 配置" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("issue_permanent_agent_config", { clientName: null }));
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringContaining("perm-tok")));
});

test("home lark drive lists cloud files, drills into folders, and imports docx", async () => {
  vi.mocked(invoke).mockImplementation(async (name: string, args?: any) => {
    if (name === "load_initial_doc") return { doc: initialDoc, path: "" };
    if (name === "get_agent_api_info") return { url: "http://127.0.0.1:17890", rest_url: "", mcp_url: "http://127.0.0.1:17890/mcp", token: "temp" };
    if (name === "list_lark_drive_files_cmd") {
      if (args?.folderToken === "fld_1") {
        return {
          files: [{ token: "dox_sub", name: "子目录评审稿", doc_type: "docx", url: "https://example.feishu.cn/docx/dox_sub", parent_token: "fld_1", created_time: "1700000001", modified_time: "1700000002" }],
          has_more: false,
        };
      }
      return {
        files: [
          { token: "fld_1", name: "项目文档", doc_type: "folder", url: "https://example.feishu.cn/drive/folder/fld_1", parent_token: "", created_time: "1700000001", modified_time: "1700000002" },
          { token: "dox_root", name: "示例云文档", doc_type: "docx", url: "https://example.feishu.cn/docx/dox_root", parent_token: "", created_time: "1700000001", modified_time: "1700000002" },
        ],
        has_more: false,
      };
    }
    if (name === "import_from_lark") {
      return { doc: { ...initialDoc, doc_id: "imported", meta: { title: "子目录评审稿", authors: [] }, blocks: [{ id: "imp1", type: "paragraph", inlines: [{ type: "text", text: "来自飞书的正文" }] }] }, path: "E:\\imports\\dox_sub.json" };
    }
    if (["list_doc_history", "list_recent_docs", "list_structural_templates", "list_pending_pairings", "list_trusted_agents"].includes(name)) return [];
    return null;
  });

  render(<App />);
  await screen.findByText("原始内容");
  fireEvent.click(screen.getByRole("button", { name: "首页" }));
  const home = await screen.findByRole("region", { name: "文档首页" });
  fireEvent.click(within(home).getByRole("button", { name: "飞书文档" }));

  await within(home).findByText("示例云文档");
  expect(within(home).getByText("项目文档")).toBeTruthy();

  fireEvent.click(within(home).getByText("项目文档"));
  await within(home).findByText("子目录评审稿");
  expect(within(home).getByRole("button", { name: "项目文档" })).toBeTruthy();

  fireEvent.click(within(home).getByText("子目录评审稿"));
  await screen.findByText("来自飞书的正文");
  expect(invoke).toHaveBeenCalledWith("import_from_lark", { url: "https://example.feishu.cn/docx/dox_sub" });
});
