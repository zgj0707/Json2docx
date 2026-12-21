import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { EditorContent, useEditor } from "@tiptap/react";
import Underline from "@tiptap/extension-underline";
import Highlight from "@tiptap/extension-highlight";
import Link from "@tiptap/extension-link";
import TextAlign from "@tiptap/extension-text-align";
import { TableRow } from "@tiptap/extension-table";
import TaskList from "@tiptap/extension-task-list";
import TaskItem from "@tiptap/extension-task-item";
import Placeholder from "@tiptap/extension-placeholder";
import { TextStyleKit } from "@tiptap/extension-text-style";
import Subscript from "@tiptap/extension-subscript";
import Superscript from "@tiptap/extension-superscript";
import mermaid from "mermaid";
import {
  AlignCenter,
  AlignJustify,
  AlignLeft,
  AlignRight,
  AlertCircle,
  AppWindow,
  ArrowDown,
  ArrowUp,
  Bold,
  CheckCircle2,
  CheckSquare,
  ChevronDown,
  CloudDownload,
  CloudUpload,
  Code,
  Columns2,
  Copy,
  Eraser,
  ExternalLink,
  Eye,
  FileDown,
  FilePlus2,
  FileText,
  FolderOpen,
  GitBranch,
  Highlighter,
  History,
  Home,
  ImagePlus,
  Italic,
  Link2,
  List,
  ListOrdered,
  Lock,
  Maximize2,
  Menu,
  MessageSquareWarning,
  Minus,
  Paintbrush,
  Palette,
  PanelLeft,
  Paperclip,
  Plus,
  Printer,
  Quote,
  Redo2,
  RotateCcw,
  Save,
  ScissorsLineDashed,
  Search,
  Sigma,
  SlidersHorizontal,
  Sparkles,
  Square,
  Strikethrough,
  Subscript as SubscriptIcon,
  Superscript as SuperscriptIcon,
  Table as TableIcon,
  TerminalSquare,
  Trash2,
  Underline as UnderlineIcon,
  Undo2,
  Unlock,
  X,
} from "lucide-react";
import { docToTiptap, tiptapToBlocks } from "./converter";
import {
  ANNOTATION_PLUGIN_KEY,
  AnnotationHighlight,
  CustomImage,
  CustomTable,
  CustomTableCell,
  CustomTableHeader,
  DocumentAttributes,
  findAnnotationBlock,
  findAnnotationRange,
  TocBlock,
} from "./editorExtensions";
import { markdownToTiptapNodes } from "./markdownImport";
import type {
  AgentApiInfo,
  Block,
  DocAnnotation,
  DocDiff,
  DocSnapshotSummary,
  DocumentModel,
  ExportResult,
  ExternalDocUpdate,
  Inline,
  LarkDriveFileItem,
  LarkDriveFileListResult,
  LarkHistoryEntry,
  LarkImportProgress,
  LarkSearchItem,
  LarkSyncResult,
  LoadedDocPayload,
  PairingDecision,
  PendingPairing,
  RecentDocItem,
  StructuralTemplateMeta,
  TrustedAgentInfo,
} from "./types";

type RibbonTab = "home" | "insert";
type SaveState = "saved" | "saving" | "error";
type RightPanel = "preview" | "history" | null;

interface AnnotationSelection {
  tabId: string;
  blockId: string;
  quote: string;
  prefix: string;
  suffix: string;
  top: number;
  left: number;
}

interface PainterStyle {
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
  highlight: boolean;
  code: boolean;
  superscript: boolean;
  subscript: boolean;
  color?: string;
  fontFamily?: string;
  fontSize?: string;
  link?: { href: string; title?: string | null } | null;
  blockType: "heading" | "paragraph" | "other";
  headingLevel?: 1 | 2 | 3 | 4 | 5 | 6;
  textAlign?: "left" | "center" | "right" | "justify";
  paragraphRole?: string;
}

interface FormatPainterState {
  mode: "once" | "locked";
  style: PainterStyle;
}

interface TabEntry {
  id: string;
  doc: DocumentModel;
  path: string;
}

mermaid.initialize({ startOnLoad: false, theme: "default", securityLevel: "strict" });

const FONT_OPTIONS = [
  { label: "默认字体", value: "" },
  { label: "微软雅黑", value: "Microsoft YaHei" },
  { label: "宋体", value: "SimSun" },
  { label: "黑体", value: "SimHei" },
  { label: "楷体", value: "KaiTi" },
  { label: "Georgia", value: "Georgia" },
  { label: "Consolas", value: "Consolas" },
];

const SIZE_OPTIONS = ["10.5pt", "12pt", "14pt", "16pt", "18pt", "22pt"];

const TEXT_COLORS = [
  "#0F172A",
  "#334155",
  "#64748B",
  "#2563EB",
  "#0F766E",
  "#16A34A",
  "#D97706",
  "#DC2626",
  "#7C3AED",
  "#DB2777",
  "#0284C7",
  "#000000",
];

function makeTabId(): string {
  return "tab_" + Math.random().toString(36).slice(2, 10);
}

function makeBlankDoc(seqTitle = "未命名文档"): DocumentModel {
  return {
    schema_version: "1.0",
    doc_id: crypto.randomUUID(),
    rev: 1,
    meta: { title: seqTitle, subtitle: null, authors: [], date: null, summary: null },
    blocks: [],
  };
}

export default function App() {
  const [tabs, setTabs] = useState<TabEntry[]>([]);
  const [activeTabId, setActiveTabId] = useState<string>("");
  const [ribbonTab, setRibbonTab] = useState<RibbonTab>("home");
  const [rightPanel, setRightPanel] = useState<RightPanel>(null);
  const previewOpen = rightPanel === "preview";
  const [annotationFilter, setAnnotationFilter] = useState<"open" | "resolved">("open");
  const [activeAnnotationId, setActiveAnnotationId] = useState<string | null>(null);
  const [annotationSelection, setAnnotationSelection] = useState<AnnotationSelection | null>(null);
  const [annotationDraft, setAnnotationDraft] = useState<AnnotationSelection | null>(null);
  const [annotationComment, setAnnotationComment] = useState("");
  const [previewWidth, setPreviewWidth] = useState<number>(() => Math.min(400, Math.max(300, Math.round(window.innerWidth * 0.4))));
  const [resizingPreview, setResizingPreview] = useState<boolean>(false);
  const [fileMenuOpen, setFileMenuOpen] = useState<boolean>(false);
  const [homeOpen, setHomeOpen] = useState<boolean>(false);
  const [homeSection, setHomeSection] = useState<"recent" | "lark" | "templates">("recent");
  const [homeSearch, setHomeSearch] = useState<string>("");
  const [homeTypeFilter, setHomeTypeFilter] = useState<"all" | "local" | "lark">("all");
  const [larkHomeTab, setLarkHomeTab] = useState<"cloud" | "local">("cloud");
  const [larkDriveFiles, setLarkDriveFiles] = useState<LarkDriveFileItem[]>([]);
  const [larkDriveBusy, setLarkDriveBusy] = useState<boolean>(false);
  const [larkDriveError, setLarkDriveError] = useState<string>("");
  const [larkDriveTypeFilter, setLarkDriveTypeFilter] = useState<"all" | "docx" | "folder">("all");
  const [larkFolderStack, setLarkFolderStack] = useState<{ token: string; name: string }[]>([]);
  const [larkDriveLoadedOnce, setLarkDriveLoadedOnce] = useState<boolean>(false);
  const [sidebarOpen, setSidebarOpen] = useState<boolean>(true);
  const [historyList, setHistoryList] = useState<DocSnapshotSummary[]>([]);
  const [recentDocs, setRecentDocs] = useState<RecentDocItem[]>([]);
  const [structuralTemplates, setStructuralTemplates] = useState<StructuralTemplateMeta[]>([]);
  const [agentApi, setAgentApi] = useState<AgentApiInfo | null>(null);
  const [pendingPairings, setPendingPairings] = useState<PendingPairing[]>([]);
  const [trustedAgents, setTrustedAgents] = useState<TrustedAgentInfo[]>([]);
  const [agentManagerOpen, setAgentManagerOpen] = useState(false);
  const [pairingBusy, setPairingBusy] = useState(false);
  const [revokingAgentId, setRevokingAgentId] = useState<string | null>(null);
  const agentRefreshSeq = useRef(0);
  const [previewHtml, setPreviewHtml] = useState<string>("");
  const [saveState, setSaveState] = useState<SaveState>("saved");
  const [zoomPercent, setZoomPercent] = useState<number>(100);
  const [colorOpen, setColorOpen] = useState<boolean>(false);
  const [colorPosition, setColorPosition] = useState({ top: 0, left: 0 });
  const [findOpen, setFindOpen] = useState<boolean>(false);
  const [findText, setFindText] = useState<string>("");
  const [replaceText, setReplaceText] = useState<string>("");
  const [slashOpen, setSlashOpen] = useState<boolean>(false);
  const [larkBusy, setLarkBusy] = useState<boolean>(false);
  const [larkSyncProgress, setLarkSyncProgress] = useState<LarkImportProgress | null>(null);
  const [blockMenu, setBlockMenu] = useState<{
    index: number;
    id: string;
    x: number;
    y: number;
  } | null>(null);
  const [larkImportOpen, setLarkImportOpen] = useState<boolean>(false);
  const [larkImportUrl, setLarkImportUrl] = useState<string>("");
  const [larkImportBusy, setLarkImportBusy] = useState<boolean>(false);
  const [larkProgress, setLarkProgress] = useState<LarkImportProgress | null>(null);
  const [larkSearchQuery, setLarkSearchQuery] = useState<string>("");
  const [larkSearchBusy, setLarkSearchBusy] = useState<boolean>(false);
  const [larkSearchResults, setLarkSearchResults] = useState<LarkSearchItem[]>([]);
  const [historyTab, setHistoryTab] = useState<"local" | "lark">("local");
  const [larkHistory, setLarkHistory] = useState<LarkHistoryEntry[]>([]);
  const [larkHistoryBusy, setLarkHistoryBusy] = useState<boolean>(false);
  const [expandedDiffRev, setExpandedDiffRev] = useState<number | null>(null);
  const [diffMap, setDiffMap] = useState<Record<number, DocDiff>>({});
  const [selectionChars, setSelectionChars] = useState<number>(0);
  const [imageTick, setImageTick] = useState<number>(0);
  const [painterState, setPainterState] = useState<FormatPainterState | null>(null);
  const [mdPasteOpen, setMdPasteOpen] = useState<boolean>(false);
  const [mdPasteText, setMdPasteText] = useState<string>("");
  const [coverDataUri, setCoverDataUri] = useState<string>("");
  const [blockAnchors, setBlockAnchors] = useState<
    { id: string; index: number; top: number; type: string }[]
  >([]);
  const [annotationLayout, setAnnotationLayout] = useState<{
    positions: Record<string, number>;
    minHeight: number;
  } | null>(null);
  const [mermaidSvgs, setMermaidSvgs] = useState<{ id: string; svg: string }[]>([]);
  const [dragState, setDragState] = useState<{
    tabId: string;
    detaching: boolean;
    x: number;
    y: number;
  } | null>(null);
  const [toast, setToast] = useState<{ msg: string; isError?: boolean; openPath?: string } | null>(
    null
  );

  const tabsRef = useRef<TabEntry[]>([]);
  const activeTabIdRef = useRef<string>("");
  const saveTimersRef = useRef(new Map<string, number>());
  const saveQueuesRef = useRef(new Map<string, Promise<void>>());
  const saveBasesRef = useRef(new Map<string, DocumentModel>());
  const suppressUpdateRef = useRef<boolean>(false);
  const tabElementsRef = useRef<Map<string, HTMLDivElement>>(new Map());
  const paperRef = useRef<HTMLDivElement | null>(null);
  const paperStageRef = useRef<HTMLDivElement | null>(null);
  const annotationsRailRef = useRef<HTMLElement | null>(null);
  const annotationLayerRef = useRef<HTMLDivElement | null>(null);
  const annotationCardRefs = useRef(new Map<string, HTMLElement>());
  const mergeTimerRef = useRef<number | null>(null);
  const justInitRef = useRef<boolean>(true);
  const closingWindowRef = useRef(false);
  const workspaceSeqRef = useRef(0);
  const locatingAnnotationRef = useRef(false);
  const annotationsRef = useRef<DocAnnotation[]>([]);
  const activeAnnotationIdRef = useRef<string | null>(null);

  tabsRef.current = tabs;
  activeTabIdRef.current = activeTabId;

  const activeTab = useMemo(
    () => tabs.find((t) => t.id === activeTabId) ?? tabs[0] ?? null,
    [tabs, activeTabId]
  );
  const doc = activeTab?.doc ?? null;
  annotationsRef.current = doc?.annotations ?? [];
  activeAnnotationIdRef.current = activeAnnotationId;
  const docPath = activeTab?.path ?? "";
  const docPathRef = useRef<string>("");
  docPathRef.current = docPath;
  const coverImageRaw =
    typeof doc?.meta.custom?.cover_image === "string" ? doc.meta.custom.cover_image : "";

  const refreshHistory = useCallback(() => {
    invoke<DocSnapshotSummary[]>("list_doc_history")
      .then((list) => setHistoryList(list))
      .catch(() => {});
  }, []);

  const refreshRecentDocs = useCallback(() => {
    invoke<RecentDocItem[]>("list_recent_docs")
      .then((list) => setRecentDocs(list))
      .catch(() => {});
  }, []);

  const loadLarkDriveFiles = useCallback(
    async (folderToken?: string) => {
      setLarkDriveBusy(true);
      setLarkDriveError("");
      try {
        const res = await invoke<LarkDriveFileListResult | null>("list_lark_drive_files_cmd", {
          folderToken: folderToken || null,
          pageSize: 100,
          pageToken: null,
        });
        setLarkDriveFiles(res?.files ?? []);
        setLarkDriveLoadedOnce(true);
      } catch (err) {
        setLarkDriveError(String(err));
        setLarkDriveLoadedOnce(true);
      } finally {
        setLarkDriveBusy(false);
      }
    },
    []
  );

  const scheduleAutoSave = useCallback(
    (nextDoc: DocumentModel, targetPath: string) => {
      const tabId = activeTabIdRef.current;
      const tab = tabsRef.current.find((t) => t.id === tabId);
      if (tab && !saveBasesRef.current.has(tabId)) saveBasesRef.current.set(tabId, tab.doc);
      setSaveState("saving");
      const previousTimer = saveTimersRef.current.get(tabId);
      if (previousTimer !== undefined) window.clearTimeout(previousTimer);
      const timer = window.setTimeout(() => {
        saveTimersRef.current.delete(tabId);
        if (!targetPath) {
          if (activeTabIdRef.current === tabId) {
            invoke("sync_active_tab", { doc: nextDoc, path: "" })
              .then(() => setSaveState("saved"))
              .catch((err) => { setSaveState("error"); setToast({ msg: `同步失败: ${String(err)}`, isError: true }); });
          }
          return;
        }
        const previous = saveQueuesRef.current.get(tabId) ?? Promise.resolve();
        const queued = previous.catch(() => {}).then(() => invoke<number>("save_doc_to_file", { doc: nextDoc, path: targetPath, baseDoc: saveBasesRef.current.get(tabId) ?? null }))
          .then(() => {
            saveBasesRef.current.set(tabId, nextDoc);
            if (activeTabIdRef.current === tabId) setSaveState("saved");
            refreshHistory();
          })
          .catch((err) => {
            setSaveState("error");
            setToast({ msg: `自动保存失败: ${String(err)}`, isError: true });
          });
        saveQueuesRef.current.set(tabId, queued);
      }, 450);
      saveTimersRef.current.set(tabId, timer);
    },
    [refreshHistory]
  );

  const painterStateRef = useRef<FormatPainterState | null>(painterState);
  painterStateRef.current = painterState;

  const editor = useEditor({
    extensions: [
      DocumentAttributes.configure({ link: false, underline: false }),
      Underline,
      Highlight,
      Link.configure({ openOnClick: false }),
      TextAlign.configure({ types: ["heading", "paragraph"] }),
      CustomTable.configure({ resizable: true }),
      TableRow,
      CustomTableHeader,
      CustomTableCell,
      TaskList,
      TaskItem.configure({ nested: true }),
      CustomImage.configure({ getBasePath: () => docPathRef.current }),
      TocBlock,
      TextStyleKit,
      Subscript,
      Superscript,
      Placeholder.configure({ placeholder: "在此处直接输入正文，输入 / 唤起快捷插入..." }),
      AnnotationHighlight.configure({
        getAnnotations: () => annotationsRef.current,
        getActiveId: () => activeAnnotationIdRef.current,
      }),
    ],
    content: "",
    onSelectionUpdate: ({ editor: ed }) => {
      setImageTick((v) => v + 1);
      const { from, to } = ed.state.selection;
      if (to > from) {
        setSelectionChars(ed.state.doc.textBetween(from, to, "").replace(/\s+/g, "").length);
        const quote = ed.state.doc.textBetween(from, to, "\n", "\n");
        if (quote.trim() && !locatingAnnotationRef.current) {
          const { $from } = ed.state.selection;
          let depth = $from.depth;
          while (depth > 0 && !$from.node(depth).attrs.blockId) depth -= 1;
          const start = depth > 0 ? $from.start(depth) : 0;
          const end = depth > 0 ? $from.end(depth) : ed.state.doc.content.size;
          const blockId = (depth > 0 ? $from.node(depth).attrs.blockId : null) ||
            tabsRef.current.find((tab) => tab.id === activeTabIdRef.current)?.doc.blocks[0]?.id || "doc";
          let left = 8;
          let top = 8;
          try {
            const rect = ed.view.coordsAtPos(to);
            left = Math.max(8, Math.min(window.innerWidth - 110, rect.left - 40));
            top = Math.max(8, Math.min(window.innerHeight - 42, rect.bottom + 8));
          } catch {
            const rect = ed.view.dom.getBoundingClientRect();
            left = Math.max(8, Math.min(window.innerWidth - 110, rect.left));
            top = Math.max(8, Math.min(window.innerHeight - 42, rect.top));
          }
          setAnnotationSelection({
            tabId: activeTabIdRef.current,
            blockId: String(blockId),
            quote,
            prefix: ed.state.doc.textBetween(start, from, "\n", "\n").slice(-16),
            suffix: to <= end ? ed.state.doc.textBetween(to, end, "\n", "\n").slice(0, 16) : "",
            top,
            left,
          });
        } else {
          setAnnotationSelection(null);
        }
      } else {
        setSelectionChars(0);
        setAnnotationSelection(null);
      }
    },
    onUpdate: ({ editor: ed }) => {
      if (suppressUpdateRef.current) return;
      const curTab = tabsRef.current.find((t) => t.id === activeTabIdRef.current);
      if (!curTab) return;

      const { from } = ed.state.selection;
      const charBefore = ed.state.doc.textBetween(Math.max(0, from - 1), from, "");
      setSlashOpen(charBefore === "/");

      const nextBlocks = tiptapToBlocks(ed.getJSON(), curTab.doc.blocks);
      const nextDoc: DocumentModel = {
        ...curTab.doc,
        rev: curTab.doc.rev + 1,
        blocks: nextBlocks,
      };
      setTabs((prev) =>
        prev.map((t) => (t.id === curTab.id ? { ...t, doc: nextDoc } : t))
      );
      scheduleAutoSave(nextDoc, curTab.path);
    },
  });

  useEffect(() => {
    if (editor && !editor.isDestroyed) {
      editor.view.dispatch(editor.state.tr.setMeta(ANNOTATION_PLUGIN_KEY, Date.now()));
    }
  }, [editor, doc?.annotations, activeAnnotationId, activeTabId]);

  useEffect(() => {
    setActiveAnnotationId(null);
    setAnnotationSelection(null);
    setAnnotationDraft(null);
    setPainterState(null);
  }, [activeTabId]);

  const setEditorDocSilently = useCallback(
    (targetDoc: DocumentModel) => {
      if (!editor) return;
      suppressUpdateRef.current = true;
      editor.commands.setContent(docToTiptap(targetDoc));
      suppressUpdateRef.current = false;
    },
    [editor]
  );

  const openPayloadInTab = useCallback(
    (payload: LoadedDocPayload, inNewTab = true) => {
      const existing = tabsRef.current.find(
        (t) => payload.path && t.path.toLowerCase() === payload.path.toLowerCase()
      );
      if (existing) {
        const base = saveBasesRef.current.get(existing.id);
        if (saveTimersRef.current.has(existing.id) || (base && JSON.stringify(base) !== JSON.stringify(existing.doc))) {
          setActiveTabId(existing.id);
          setEditorDocSilently(existing.doc);
          setToast({ msg: "该文档有未保存的编辑，已保留本地内容", isError: true });
          return;
        }
        saveBasesRef.current.set(existing.id, payload.doc);
        setActiveTabId(existing.id);
        setTabs((prev) =>
          prev.map((t) => (t.id === existing.id ? { ...t, doc: payload.doc } : t))
        );
        setEditorDocSilently(payload.doc);
        invoke("sync_active_tab", { doc: payload.doc, path: payload.path }).catch(() => {});
        return;
      }

      if (inNewTab || tabsRef.current.length === 0) {
        const id = makeTabId();
        setTabs((prev) => [...prev, { id, doc: payload.doc, path: payload.path }]);
        setActiveTabId(id);
      } else {
        const curId = activeTabIdRef.current;
        const current = tabsRef.current.find((t) => t.id === curId);
        const base = saveBasesRef.current.get(curId);
        if (current && (saveTimersRef.current.has(curId) || (base && JSON.stringify(base) !== JSON.stringify(current.doc)))) {
          setToast({ msg: "当前文档有未保存的编辑，请先保存或另存", isError: true });
          return;
        }
        saveBasesRef.current.set(curId, payload.doc);
        setTabs((prev) =>
          prev.map((t) =>
            t.id === curId ? { ...t, doc: payload.doc, path: payload.path } : t
          )
        );
        setEditorDocSilently(payload.doc);
      }
      invoke("sync_active_tab", { doc: payload.doc, path: payload.path }).catch(() => {});
      refreshHistory();
      refreshRecentDocs();
    },
    [setEditorDocSilently, refreshHistory, refreshRecentDocs]
  );

  const switchToTab = useCallback(
    (tabId: string) => {
      const target = tabsRef.current.find((t) => t.id === tabId);
      if (!target) return;
      setActiveTabId(tabId);
      setEditorDocSilently(target.doc);
      invoke("sync_active_tab", { doc: target.doc, path: target.path, baseDoc: saveBasesRef.current.get(tabId) ?? target.doc })
        .catch((err) => { setSaveState("error"); setToast({ msg: `切换文档同步失败: ${String(err)}`, isError: true }); });
    },
    [setEditorDocSilently]
  );

  const closeTab = useCallback(
    async (tabId: string) => {
      const list = tabsRef.current;
      const closing = list.find((tab) => tab.id === tabId);
      const closingBase = saveBasesRef.current.get(tabId);
      if (list.length > 1 && closing && !closing.path && closingBase &&
          JSON.stringify(closingBase) !== JSON.stringify(closing.doc) &&
          !window.confirm(`“${closing.doc.meta.title || "未命名文档"}”尚未保存。放弃这些编辑并关闭吗？`)) return false;
      const pendingTimer = saveTimersRef.current.get(tabId);
      if (pendingTimer !== undefined) {
        window.clearTimeout(pendingTimer);
        saveTimersRef.current.delete(tabId);
      }
      if (closing?.path) {
        try {
          await saveQueuesRef.current.get(tabId);
          const current = tabsRef.current.find((t) => t.id === tabId) ?? closing;
          await invoke("save_doc_to_file", { doc: current.doc, path: current.path, baseDoc: saveBasesRef.current.get(tabId) ?? current.doc });
          saveBasesRef.current.set(tabId, current.doc);
          const latest = tabsRef.current.find((t) => t.id === tabId);
          if (latest && JSON.stringify(latest.doc) !== JSON.stringify(current.doc)) throw new Error("保存期间文档发生了新编辑，请再次关闭");
        } catch (err) {
          setSaveState("error");
          setToast({ msg: `关闭前保存失败: ${String(err)}`, isError: true });
          return false;
        }
      }
      const latestList = tabsRef.current;
      if (latestList.length <= 1) {
        getCurrentWindow().close();
        return true;
      }
      const idx = latestList.findIndex((t) => t.id === tabId);
      const remaining = latestList.filter((t) => t.id !== tabId);
      saveBasesRef.current.delete(tabId);
      setTabs(remaining);
      if (activeTabIdRef.current === tabId) {
        const nextTab = remaining[Math.max(0, idx - 1)] ?? remaining[0];
        if (nextTab) {
          setActiveTabId(nextTab.id);
          setEditorDocSilently(nextTab.doc);
          invoke("sync_active_tab", { doc: nextTab.doc, path: nextTab.path }).catch(() => {});
        }
      }
      return true;
    },
    [setEditorDocSilently]
  );

  useEffect(() => {
    invoke("register_workspace", {
      seq: ++workspaceSeqRef.current,
      activeTabId,
      tabs: tabs.map((tab) => ({ id: tab.id, doc_id: tab.doc.doc_id, title: tab.doc.meta.title, path: tab.path })),
    }).catch(() => {});
  }, [tabs, activeTabId]);

  useEffect(() => {
    const unlisten = listen<{ request_id: string; action: string; tab_id: string }>("agent:workspace-command", async (event) => {
      const { request_id: requestId, action, tab_id: tabId } = event.payload;
      try {
        const tab = tabsRef.current.find((t) => t.id === tabId);
        if (!tab) throw new Error("标签不存在");
        if (action === "select_tab") {
          await invoke("sync_active_tab", { doc: tab.doc, path: tab.path, baseDoc: saveBasesRef.current.get(tabId) ?? tab.doc });
          setActiveTabId(tabId);
          setEditorDocSilently(tab.doc);
        } else if (action === "close_tab") {
          if (tabsRef.current.length <= 1) throw new Error("不能通过 Agent 关闭窗口中的最后一个标签");
          const base = saveBasesRef.current.get(tabId);
          if (!tab.path && base && JSON.stringify(base) !== JSON.stringify(tab.doc)) throw new Error("未命名文档含未保存内容");
          if (!await closeTab(tabId)) throw new Error("标签关闭被取消或保存失败");
        } else {
          throw new Error("未知工作台操作");
        }
        await invoke("acknowledge_workspace_command", { requestId, ok: true, message: null });
      } catch (err) {
        await invoke("acknowledge_workspace_command", { requestId, ok: false, message: String(err) }).catch(() => {});
      }
    });
    return () => { unlisten.then((stop) => stop()); };
  }, [closeTab, setEditorDocSilently]);

  useEffect(() => {
    const unlisten = getCurrentWindow().onCloseRequested(async (event) => {
      event.preventDefault();
      if (closingWindowRef.current) return;
      closingWindowRef.current = true;
      try {
        for (const tab of tabsRef.current) {
          const timer = saveTimersRef.current.get(tab.id);
          if (timer !== undefined) window.clearTimeout(timer);
          saveTimersRef.current.delete(tab.id);
          await saveQueuesRef.current.get(tab.id);
          const current = tabsRef.current.find((t) => t.id === tab.id);
          if (!current) continue;
          const base = saveBasesRef.current.get(tab.id);
          const dirty = base && JSON.stringify(base) !== JSON.stringify(current.doc);
          if (!current.path) {
            if (dirty && !window.confirm(`“${current.doc.meta.title || "未命名文档"}”尚未保存。放弃这些编辑并关闭吗？`)) {
              throw new Error("请先导出未命名文档");
            }
            continue;
          }
          if (dirty) {
            await invoke("save_doc_to_file", { doc: current.doc, path: current.path, baseDoc: base });
            saveBasesRef.current.set(tab.id, current.doc);
            const latest = tabsRef.current.find((t) => t.id === tab.id);
            if (latest && JSON.stringify(latest.doc) !== JSON.stringify(current.doc)) {
              throw new Error("保存期间文档发生了新编辑，请再次关闭");
            }
          }
        }
        await getCurrentWindow().destroy();
      } catch (err) {
        setSaveState("error");
        setToast({ msg: `未关闭窗口：${String(err)}`, isError: true });
      } finally {
        closingWindowRef.current = false;
      }
    });
    return () => { unlisten.then((stop) => stop()); };
  }, []);

  useEffect(() => {
    if (!editor) return;
    let cancelled = false;
    Promise.all([
      invoke<LoadedDocPayload>("load_initial_doc"),
      invoke<AgentApiInfo>("get_agent_api_info"),
      invoke<StructuralTemplateMeta[]>("list_structural_templates"),
    ])
      .then(([loaded, apiInfo, tplList]) => {
        if (cancelled) return;
        setAgentApi(apiInfo);
        setStructuralTemplates(tplList);
        const id = makeTabId();
        setTabs([{ id, doc: loaded.doc, path: loaded.path }]);
        setActiveTabId(id);
        setEditorDocSilently(loaded.doc);
        refreshHistory();
        refreshRecentDocs();
        window.setTimeout(() => {
          justInitRef.current = false;
        }, 800);
      })
      .catch((err) => {
        if (cancelled) return;
        setToast({ msg: `初始化失败: ${String(err)}`, isError: true });
      });
    return () => { cancelled = true; };
  }, [editor, setEditorDocSilently, refreshHistory]);

  const refreshAgentState = useCallback(async () => {
    const seq = ++agentRefreshSeq.current;
    const [pending, agents] = await Promise.all([
      invoke<PendingPairing[]>("list_pending_pairings"),
      invoke<TrustedAgentInfo[]>("list_trusted_agents"),
    ]);
    if (seq === agentRefreshSeq.current) {
      setPendingPairings(Array.isArray(pending) ? pending : []);
      setTrustedAgents(Array.isArray(agents) ? agents : []);
    }
  }, []);

  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    const refresh = () => { void refreshAgentState().catch(() => {}); };
    refresh();
    listen("agent:pair-request", refresh).then((unlisten) => {
      if (!active) unlisten();
      else { stop = unlisten; refresh(); }
    }).catch(() => {});
    return () => { active = false; agentRefreshSeq.current++; stop?.(); };
  }, [refreshAgentState]);

  useEffect(() => {
    if (!pendingPairings.length) return;
    const expiresAt = Math.min(...pendingPairings.map((pairing) => pairing.expires_at_ms));
    const timer = window.setTimeout(() => { void refreshAgentState().catch(() => {}); }, Math.max(100, expiresAt - Date.now() + 100));
    return () => window.clearTimeout(timer);
  }, [pendingPairings, refreshAgentState]);

  const decideAgentPairing = async (pairId: string, decision: PairingDecision) => {
    setPairingBusy(true);
    try {
      await invoke("decide_pairing", { pairId, decision });
      await refreshAgentState();
    } catch (err) {
      setToast({ msg: `处理连接请求失败: ${String(err)}`, isError: true });
      void refreshAgentState().catch(() => {});
    } finally { setPairingBusy(false); }
  };

  const revokeAgent = async (id: string) => {
    setRevokingAgentId(id);
    try {
      await invoke("revoke_trusted_agent", { id });
      await refreshAgentState();
    } catch (err) {
      setToast({ msg: `撤销 Agent 失败: ${String(err)}`, isError: true });
    } finally { setRevokingAgentId(null); }
  };

  // Apply a tab's content only after React has committed the active tab.
  // Checking editor.isEmpty here can restore the previous document when a blank
  // tab is created and the editor update arrives before the tab state update.
  useLayoutEffect(() => {
    const target = tabsRef.current.find((t) => t.id === activeTabId);
    if (target) setEditorDocSilently(target.doc);
  }, [activeTabId, editor, setEditorDocSilently]);

  useEffect(() => {
    if (!toast || toast.isError || toast.openPath) return;
    const timer = window.setTimeout(() => {
      setToast(null);
    }, 3500);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const measureBlockAnchors = useCallback(() => {
    const paperEl = paperRef.current;
    const stageEl = paperStageRef.current;
    if (!doc || !paperEl || !stageEl) {
      setBlockAnchors((prev) => prev.length === 0 ? prev : []);
      setAnnotationLayout((prev) => prev === null ? prev : null);
      return;
    }
    const tiptapEl = paperEl.querySelector(".tiptap");
    if (!tiptapEl) return;

    const stageRect = stageEl.getBoundingClientRect();
    const children = Array.from(tiptapEl.children) as HTMLElement[];
    const blockPositions = new Map<string, number>();
    const blockIndexes = new Map(doc.blocks.map((block, index) => [block.id, index]));
    editor?.state.doc.descendants((node, position) => {
      if (typeof node.attrs.blockId === "string" && !blockPositions.has(node.attrs.blockId)) {
        blockPositions.set(node.attrs.blockId, position);
      }
    });
    const blockElement = (blockId: string): HTMLElement | null => {
      const position = blockPositions.get(blockId);
      const node = position === undefined ? null : editor?.view.nodeDOM(position);
      if (node instanceof HTMLElement && paperEl.contains(node)) return node;
      const index = blockIndexes.get(blockId);
      return index === undefined ? null : children[index] ?? null;
    };

    const next: { id: string; index: number; top: number; type: string }[] = [];
    let minNextTop = 0;
    doc.blocks.forEach((blk, idx) => {
      const child = blockElement(blk.id);
      if (!child) return;
      // CSS zoom changes the paper's layout size, so both rects are already in
      // the same unscaled stage coordinates used by the two margin rails.
      const rawTop = child.getBoundingClientRect().top - stageRect.top - stageEl.clientTop;
      const top = Math.max(rawTop, minNextTop);
      minNextTop = top + 24;
      next.push({ id: blk.id, index: idx, top, type: blk.type });
    });
    setBlockAnchors((prev) => prev.length === next.length && prev.every((item, i) =>
      item.id === next[i].id && item.index === next[i].index && item.top === next[i].top && item.type === next[i].type
    ) ? prev : next);

    const layer = annotationLayerRef.current;
    // jsdom and other layoutless environments return zero rects. In that case
    // leave cards in normal flex flow instead of placing them on top of one another.
    if (!layer || !stageRect.width || !paperEl.getBoundingClientRect().width || !layer.getBoundingClientRect().width) {
      setAnnotationLayout((prev) => prev === null ? prev : null);
      return;
    }
    const layerRect = layer.getBoundingClientRect();
    const marks = Array.from(paperEl.querySelectorAll<HTMLElement>(".doc-annotation-mark[data-annotation-id]"));
    const desired = (doc.annotations ?? [])
      .filter((annotation) => annotation.status === annotationFilter)
      .map((annotation, index) => {
        const mark = marks.find((element) => element.dataset.annotationId === annotation.id);
        const anchor = mark ?? blockElement(annotation.block_id);
        return {
          id: annotation.id,
          index,
          top: anchor ? Math.max(0, anchor.getBoundingClientRect().top - layerRect.top - layer.clientTop) : 0,
        };
      })
      .sort((a, b) => a.top - b.top || a.index - b.index);
    let bottom = -10;
    const positions: Record<string, number> = {};
    for (const item of desired) {
      const top = Math.max(item.top, bottom + 10);
      const height = annotationCardRefs.current.get(item.id)?.getBoundingClientRect().height || 110;
      positions[item.id] = top;
      bottom = top + height;
    }
    const minHeight = Math.max(0, bottom);
    setAnnotationLayout((prev) => prev && prev.minHeight === minHeight &&
      Object.keys(prev.positions).length === desired.length &&
      desired.every((item) => prev.positions[item.id] === positions[item.id])
      ? prev : { positions, minHeight });
  }, [doc, editor, annotationFilter, zoomPercent]);

  useLayoutEffect(() => {
    measureBlockAnchors();
    const raf = window.requestAnimationFrame(() => measureBlockAnchors());
    const paperEl = paperRef.current;
    const tiptapEl = paperEl?.querySelector(".tiptap");
    const ro =
      typeof ResizeObserver !== "undefined" && (paperEl || tiptapEl)
        ? new ResizeObserver(() => measureBlockAnchors())
        : null;
    if (ro && paperEl) ro.observe(paperEl);
    if (ro && tiptapEl) ro.observe(tiptapEl);
    if (ro && paperStageRef.current) ro.observe(paperStageRef.current);
    if (ro && annotationsRailRef.current) ro.observe(annotationsRailRef.current);
    if (ro && tiptapEl) Array.from(tiptapEl.children).forEach((child) => ro.observe(child));
    if (ro && paperEl) paperEl.querySelectorAll("img").forEach((image) => ro.observe(image));
    if (ro) annotationCardRefs.current.forEach((card) => ro.observe(card));
    window.addEventListener("resize", measureBlockAnchors);
    return () => {
      window.cancelAnimationFrame(raf);
      ro?.disconnect();
      window.removeEventListener("resize", measureBlockAnchors);
    };
  }, [measureBlockAnchors, sidebarOpen, rightPanel, previewWidth, coverDataUri]);

  // 监听快捷键
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        setFindOpen((v) => !v);
      } else if (e.altKey && !e.ctrlKey && !e.metaKey && e.key.toLowerCase() === "p") {
        e.preventDefault();
        setRightPanel((panel) => panel === "preview" ? null : "preview");
      } else if (e.key === "Escape") {
        setSlashOpen(false);
        setFileMenuOpen(false);
        setBlockMenu(null);
        setAnnotationDraft(null);
        setAnnotationSelection(null);
        if (painterStateRef.current) {
          setPainterState(null);
          setToast({ msg: "已取消格式刷" });
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // 监听 Agent 外部更新 & 其他窗口拖入合并事件
  useEffect(() => {
    const u1 = listen<ExternalDocUpdate>("doc:external-updated", (event) => {
      const payload = event.payload;
      if (payload.source === "agent-open") {
        openPayloadInTab({ doc: payload.doc, path: payload.path }, true);
        return;
      }
      if (payload.source === "agent-save-as") {
        const sameDoc = tabsRef.current.filter((t) => t.doc.doc_id === payload.doc.doc_id);
        for (const tab of sameDoc) {
          const base = saveBasesRef.current.get(tab.id);
          if (saveTimersRef.current.has(tab.id) || (base && JSON.stringify(base) !== JSON.stringify(tab.doc))) {
            setToast({ msg: "Agent 已另存文档；本地未保存的编辑仍保留在原标签", isError: true });
            continue;
          }
          saveBasesRef.current.set(tab.id, payload.doc);
          setTabs((prev) => prev.map((t) => t.id === tab.id ? { ...t, path: payload.path, doc: payload.doc } : t));
        }
        return;
      }
      const matching = tabsRef.current.filter((t) => t.doc.doc_id === payload.doc.doc_id && t.path === payload.path);
      const current = matching.find((t) => t.id === activeTabIdRef.current);
      const safeIds = new Set<string>();
      for (const tab of matching) {
        const base = saveBasesRef.current.get(tab.id);
        const dirty = saveTimersRef.current.has(tab.id) || (base && JSON.stringify(base) !== JSON.stringify(tab.doc));
        if (dirty) {
          setSaveState("error");
          setToast({ msg: "文档已被外部修改，本地未保存内容已保留；请另存或处理冲突", isError: true });
        } else {
          safeIds.add(tab.id);
          saveBasesRef.current.set(tab.id, payload.doc);
        }
      }
      setTabs((prev) =>
        prev.map((t) =>
          safeIds.has(t.id) ? { ...t, doc: payload.doc, path: payload.path } : t
        )
      );
      if (current && safeIds.has(current.id)) setEditorDocSilently(payload.doc);
      refreshHistory();
      if (safeIds.size > 0) setToast({ msg: "文档已更新" });
    });

    const u2 = listen<LoadedDocPayload[]>("tabs:merge-incoming", (event) => {
      const incoming = event.payload ?? [];
      if (incoming.length === 0) return;
      const added: TabEntry[] = incoming.map((p) => ({
        id: makeTabId(),
        doc: p.doc,
        path: p.path,
      }));
      setTabs((prev) => [...prev, ...added]);
      const last = added[added.length - 1];
      setActiveTabId(last.id);
      setEditorDocSilently(last.doc);
      invoke("sync_active_tab", { doc: last.doc, path: last.path }).catch(() => {});
      setToast({ msg: `已将拖入窗口合并为 ${added.length} 个标签页` });
    });

    const u3 = listen<LarkImportProgress>("lark:import-progress", (event) => {
      setLarkProgress(event.payload);
    });

    const u4 = listen<LarkImportProgress>("lark:sync-progress", (event) => {
      setLarkSyncProgress(event.payload);
    });

    return () => {
      u1.then((fn) => fn());
      u2.then((fn) => fn());
      u3.then((fn) => fn());
      u4.then((fn) => fn());
    };
  }, [openPayloadInTab, setEditorDocSilently, refreshHistory]);

  // 监听窗口移动结束，若拖动到其他窗口顶栏则自动合并为目标窗口的标签页
  useEffect(() => {
    const win = getCurrentWindow();
    const unlistenMove = win.onMoved(() => {
      if (justInitRef.current) return;
      if (mergeTimerRef.current !== null) {
        window.clearTimeout(mergeTimerRef.current);
      }
      mergeTimerRef.current = window.setTimeout(() => {
        const curTabs = tabsRef.current.map((t) => ({ doc: t.doc, path: t.path }));
        if (curTabs.length === 0) return;
        invoke<boolean>("try_merge_window_into_other", { tabs: curTabs }).catch(() => {});
      }, 280);
    });
    return () => {
      unlistenMove.then((fn) => fn());
    };
  }, []);

  useEffect(() => {
    if (!previewOpen || !doc) return;
    let cancelled = false;
    const renderPreview = () => {
      invoke<string>("render_preview_html", {
        doc,
        basePath: docPath || null,
      })
        .then((html) => {
          if (!cancelled) setPreviewHtml(html);
        })
        .catch((err) => {
          if (!cancelled) setToast({ msg: `预览渲染失败: ${String(err)}`, isError: true });
        });
    };
    if (!previewHtml) {
      renderPreview();
      return () => {
        cancelled = true;
      };
    }
    const timer = window.setTimeout(renderPreview, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [previewOpen, doc, docPath]);

  const handleStartPreviewResize = useCallback((e: ReactMouseEvent<HTMLDivElement>) => {
    e.preventDefault();
    setResizingPreview(true);
    const onMove = (moveEvent: MouseEvent) => {
      const maxW = Math.max(300, Math.min(Math.floor(window.innerWidth * 0.6), window.innerWidth - 360));
      const nextWidth = Math.min(maxW, Math.max(300, window.innerWidth - moveEvent.clientX));
      setPreviewWidth(nextWidth);
    };
    const onUp = () => {
      setResizingPreview(false);
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  }, []);

  useEffect(() => {
    if (!coverImageRaw) {
      setCoverDataUri("");
      return;
    }
    if (coverImageRaw.startsWith("data:") || coverImageRaw.startsWith("http")) {
      setCoverDataUri(coverImageRaw);
      return;
    }
    invoke<string>("read_local_image_data_uri", { path: coverImageRaw, basePath: docPath || null })
      .then((uri) => setCoverDataUri(uri))
      .catch(() => setCoverDataUri(""));
  }, [coverImageRaw, docPath]);

  // Mermaid SVG 渲染
  useEffect(() => {
    if (!doc) return;
    const mermaidBlocks = doc.blocks.filter(
      (b): b is Extract<typeof b, { type: "code_block" }> =>
        b.type === "code_block" &&
        (b.language ?? "").toLowerCase() === "mermaid" &&
        b.code.trim().length > 0
    );
    if (mermaidBlocks.length === 0) {
      setMermaidSvgs((prev) => prev.length === 0 ? prev : []);
      return;
    }
    let cancelled = false;
    Promise.all(
      mermaidBlocks.map(async (b, idx) => {
        try {
          const { svg } = await mermaid.render(`mmd_${b.id}_${idx}`, b.code);
          return { id: b.id, svg };
        } catch {
          return {
            id: b.id,
            svg: `<pre style="color:#dc2626;text-align:left">Mermaid 语法预览错误</pre>`,
          };
        }
      })
    ).then((list) => {
      if (!cancelled) setMermaidSvgs(list);
    });
    return () => {
      cancelled = true;
    };
  }, [doc]);

  // 标签页 Pointer 拖拽：水平重排顺序 + 垂直拖出成新窗口
  const startTabPointerDrag = (tabId: string, startEvent: React.PointerEvent) => {
    if (startEvent.button !== 0) return;
    const target = startEvent.target as HTMLElement;
    if (target.closest("button")) return;

    const startX = startEvent.clientX;
    const startY = startEvent.clientY;
    let dragging = false;

    const onMove = (e: PointerEvent) => {
      const dx = e.clientX - startX;
      const dy = e.clientY - startY;
      if (!dragging && Math.hypot(dx, dy) < 8) return;
      dragging = true;

      const detaching = Math.abs(dy) > 54 && tabsRef.current.length > 1;
      setDragState({ tabId, detaching, x: e.clientX, y: e.clientY });

      if (!detaching) {
        const list = tabsRef.current;
        const curIdx = list.findIndex((t) => t.id === tabId);
        if (curIdx === -1) return;
        for (let i = 0; i < list.length; i++) {
          if (i === curIdx) continue;
          const el = tabElementsRef.current.get(list[i].id);
          if (!el) continue;
          const rect = el.getBoundingClientRect();
          const mid = rect.left + rect.width / 2;
          if ((i < curIdx && e.clientX < mid) || (i > curIdx && e.clientX > mid)) {
            setTabs((prev) => {
              const copy = [...prev];
              const [moved] = copy.splice(curIdx, 1);
              copy.splice(i, 0, moved);
              return copy;
            });
            break;
          }
        }
      }
    };

    const onUp = (e: PointerEvent) => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      if (dragging) {
        const dy = e.clientY - startY;
        if (Math.abs(dy) > 54 && tabsRef.current.length > 1) {
          const tab = tabsRef.current.find((t) => t.id === tabId);
          if (tab) {
            invoke("create_new_window", {
              doc: tab.doc,
              path: tab.path,
              x: e.screenX - 180,
              y: e.screenY - 22,
            })
              .then(() => closeTab(tabId))
              .catch((err) => setToast({ msg: `拆出窗口失败: ${String(err)}`, isError: true }));
          }
        }
      }
      setDragState(null);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  const updateMeta = (patch: Partial<DocumentModel["meta"]>) => {
    if (!activeTab) return;
    const nextDoc: DocumentModel = {
      ...activeTab.doc,
      rev: activeTab.doc.rev + 1,
      meta: { ...activeTab.doc.meta, ...patch },
    };
    setTabs((prev) => prev.map((t) => (t.id === activeTab.id ? { ...t, doc: nextDoc } : t)));
    scheduleAutoSave(nextDoc, activeTab.path);
  };

  const copyTextToClipboard = async (text: string) => {
    if (navigator.clipboard && window.isSecureContext) {
      try {
        await navigator.clipboard.writeText(text);
        return;
      } catch {
        // fallback
      }
    }
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    try {
      ta.select();
      if (!document.execCommand("copy")) throw new Error("剪贴板不可用");
    } finally {
      document.body.removeChild(ta);
    }
  };

  const changeAnnotations = (update: (annotations: DocAnnotation[]) => DocAnnotation[]) => {
    const tab = tabsRef.current.find((entry) => entry.id === activeTabIdRef.current);
    if (!tab) return;
    const nextDoc = { ...tab.doc, rev: tab.doc.rev + 1, annotations: update(tab.doc.annotations ?? []) };
    scheduleAutoSave(nextDoc, tab.path);
    const nextTabs = tabsRef.current.map((entry) => entry.id === tab.id ? { ...entry, doc: nextDoc } : entry);
    tabsRef.current = nextTabs;
    setTabs(nextTabs);
  };

  const createAnnotation = () => {
    const comment = annotationComment.trim();
    if (!annotationDraft || !comment || annotationDraft.tabId !== activeTabIdRef.current) return;
    const now = Date.now();
    const annotation: DocAnnotation = {
      id: crypto.randomUUID(),
      block_id: annotationDraft.blockId,
      quote: annotationDraft.quote,
      prefix: annotationDraft.prefix || null,
      suffix: annotationDraft.suffix || null,
      comment,
      status: "open",
      created_at_ms: now,
      updated_at_ms: now,
    };
    changeAnnotations((annotations) => [...annotations, annotation]);
    setActiveAnnotationId(annotation.id);
    setAnnotationDraft(null);
    setAnnotationSelection(null);
    setAnnotationComment("");
    setAnnotationFilter("open");
    window.requestAnimationFrame(() => annotationCardRefs.current.get(annotation.id)?.scrollIntoView?.({
      behavior: "smooth", block: "nearest", inline: "nearest",
    }));
    setToast({ msg: "已添加批注" });
  };

  const activateAnnotationMark = (event: ReactMouseEvent<HTMLDivElement>) => {
    const target = event.target;
    if (!(target instanceof Element)) return;
    const mark = target.closest<HTMLElement>(".doc-annotation-mark[data-annotation-id]");
    if (!mark || !event.currentTarget.contains(mark)) return;
    const annotation = annotationsRef.current.find((item) => item.id === mark.dataset.annotationId);
    if (!annotation) return;
    setActiveAnnotationId(annotation.id);
    setAnnotationFilter(annotation.status);
    setAnnotationSelection(null);
    window.requestAnimationFrame(() => annotationCardRefs.current.get(annotation.id)?.scrollIntoView?.({
      behavior: "smooth", block: "nearest", inline: "nearest",
    }));
  };

  const locateAnnotation = (annotation: DocAnnotation) => {
    if (!editor) return;
    const range = findAnnotationRange(editor.state.doc, annotation);
    const block = findAnnotationBlock(editor.state.doc, annotation.block_id);
    setActiveAnnotationId(annotation.id);
    setAnnotationSelection(null);
    if (range) {
      locatingAnnotationRef.current = true;
      editor.commands.setTextSelection(range);
      locatingAnnotationRef.current = false;
      const dom = editor.view.domAtPos(range.from).node;
      const element = dom instanceof HTMLElement ? dom : dom.parentElement;
      element?.scrollIntoView?.({ behavior: "smooth", block: "center" });
      editor.view.focus();
    } else if (block) {
      const dom = editor.view.nodeDOM(block.pos);
      if (dom instanceof HTMLElement) dom.scrollIntoView?.({ behavior: "smooth", block: "center" });
    } else {
      setToast({ msg: "未找到批注位置", isError: true });
    }
  };

  const copyAnnotations = async () => {
    const open = annotationsRef.current.filter((annotation) => annotation.status === "open")
      .map(({ id, block_id, quote, comment }) => ({ id, block_id, quote, comment }));
    try {
      await copyTextToClipboard(JSON.stringify(open, null, 2));
      setToast({ msg: "已复制批注" });
    } catch (err) {
      setToast({ msg: `复制失败: ${String(err)}`, isError: true });
    }
  };

  const handleCopyPath = async (pathToCopy: string) => {
    if (!pathToCopy) {
      setToast({ msg: "当前标签文档尚未保存到本地磁盘", isError: true });
      return;
    }
    await copyTextToClipboard(pathToCopy);
    setToast({ msg: "已复制路径" });
  };

  const handleCopyBlockId = async (blockId: string) => {
    await copyTextToClipboard(blockId);
    setToast({ msg: `已复制 Block 编号: ${blockId}` });
  };

  const handleOpenRecent = async (path: string) => {
    setFileMenuOpen(false);
    setHomeOpen(false);
    try {
      const res = await invoke<LoadedDocPayload>("open_recent_doc", { path });
      openPayloadInTab(res, true);
      refreshRecentDocs();
    } catch (err) {
      setToast({ msg: `打开最近文档失败: ${String(err)}`, isError: true });
    }
  };

  const handleRemoveRecent = async (path: string) => {
    try {
      const list = await invoke<RecentDocItem[]>("remove_recent_doc", { path });
      setRecentDocs(list);
    } catch {
      // ignore
    }
  };

  const handleOpenJson = async () => {
    setFileMenuOpen(false);
    try {
      const res = await invoke<LoadedDocPayload | null>("open_json_dialog");
      if (!res) return;
      setHomeOpen(false);
      openPayloadInTab(res, true);
      setToast({ msg: "已打开文档" });
    } catch (err) {
      setToast({ msg: `打开失败: ${String(err)}`, isError: true });
    }
  };

  const handleNewBlankTab = () => {
    setFileMenuOpen(false);
    setHomeOpen(false);
    const id = makeTabId();
    const blank = makeBlankDoc(`未命名文档 ${tabs.length + 1}`);
    setTabs((prev) => [...prev, { id, doc: blank, path: "" }]);
    setActiveTabId(id);
    invoke("sync_active_tab", { doc: blank, path: "" }).catch(() => {});
  };

  const handleNewWindow = async () => {
    setFileMenuOpen(false);
    try {
      await invoke("create_new_window", { doc: null, path: null, x: null, y: null });
    } catch (err) {
      setToast({ msg: `新建窗口失败: ${String(err)}`, isError: true });
    }
  };

  const handleApplyStructuralTemplate = async (templateId: string) => {
    setFileMenuOpen(false);
    if (!templateId) return;
    try {
      const res = await invoke<LoadedDocPayload>("apply_structural_template", { templateId });
      setHomeOpen(false);
      openPayloadInTab(res, true);
      setToast({ msg: "已新建文档" });
    } catch (err) {
      setToast({ msg: `创建失败: ${String(err)}`, isError: true });
    }
  };

  const handleRestoreHistory = async (targetRev: number) => {
    try {
      const res = await invoke<LoadedDocPayload>("restore_doc_history", { targetRev });
      openPayloadInTab(res, false);
      setToast({ msg: `已恢复至版本 rev ${targetRev}` });
    } catch (err) {
      setToast({ msg: `恢复失败: ${String(err)}`, isError: true });
    }
  };

  const handleSyncToLark = async (syncCopy: boolean) => {
    if (!activeTab) return;
    const hasCopyOrigin = Boolean(
      typeof activeTab.doc.meta.custom?.lark_copy_token === "string" &&
        activeTab.doc.meta.custom.lark_copy_token.trim()
    );
    setLarkBusy(true);
    setLarkSyncProgress({
      percent: 5,
      stage: syncCopy ? "同步为副本" : "同步原件",
      detail: syncCopy
        ? hasCopyOrigin
          ? "正在原地更新固定飞书副本..."
          : "正在创建固定飞书副本..."
        : "正在准备原地更新飞书云文档原件...",
    });
    try {
      const res = await invoke<LarkSyncResult>("sync_to_lark", {
        doc: activeTab.doc,
        forceCreate: syncCopy,
      });
      const tokenField = syncCopy ? "lark_copy_token" : "lark_doc_token";
      const urlField = syncCopy ? "lark_copy_url" : "lark_doc_url";
      setTabs((prev) =>
        prev.map((t) =>
          t.id === activeTab.id
            ? {
                ...t,
                doc: {
                  ...t.doc,
                  meta: {
                    ...t.doc.meta,
                    custom: {
                      ...(t.doc.meta.custom ?? {}),
                      [tokenField]: res.document_id,
                      [urlField]: res.url,
                    },
                  },
                },
              }
            : t
        )
      );
      refreshHistory();
      window.setTimeout(() => setLarkSyncProgress(null), 400);
      setToast(
        syncCopy
          ? { msg: res.created ? "已创建固定副本" : "已更新副本", openPath: res.url }
          : { msg: "已更新" }
      );
    } catch (err) {
      setLarkSyncProgress(null);
      setToast({ msg: `飞书同步失败: ${String(err)}`, isError: true });
    } finally {
      setLarkBusy(false);
    }
  };

  const extractBlockInlines = (block: Block): Inline[] => {
    switch (block.type) {
      case "heading":
      case "paragraph":
      case "quote":
        return block.inlines.length > 0 ? block.inlines : [{ type: "text", text: "" }];
      case "list":
        return block.items.length > 0
          ? block.items.flatMap((it, idx) =>
              idx > 0 ? [{ type: "line_break" as const }, ...it.inlines] : it.inlines
            )
          : [{ type: "text", text: "" }];
      case "callout":
        return block.blocks.flatMap((b) => extractBlockInlines(b));
      case "code_block":
        return [{ type: "text", text: block.code }];
      case "table":
        return [
          {
            type: "text",
            text: [...(block.headers ?? []), ...block.rows]
              .map((r) =>
                r.cells
                  .map((c) => c.inlines.map((i) => (i.type === "text" ? i.text : " ")).join(""))
                  .join(" | ")
              )
              .join("\n"),
          },
        ];
      default:
        return [{ type: "text", text: "" }];
    }
  };

  const extractBlockPlainText = (block: Block): string =>
    extractBlockInlines(block)
      .map((i) => (i.type === "text" ? i.text : "\n"))
      .join("");

  const convertBlockToType = (block: Block, target: string): Block => {
    const inlines = extractBlockInlines(block);
    const plain = extractBlockPlainText(block);
    const lines = plain
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    const listItems = (lines.length > 0 ? lines : [""]).map((line) => ({
      checked: target === "task" ? false : null,
      inlines: [{ type: "text" as const, text: line }],
      children: [],
    }));

    switch (target) {
      case "h1":
        return { id: block.id, type: "heading", level: 1, inlines };
      case "h2":
        return { id: block.id, type: "heading", level: 2, inlines };
      case "h3":
        return { id: block.id, type: "heading", level: 3, inlines };
      case "ul":
        return { id: block.id, type: "list", kind: "unordered", items: listItems };
      case "ol":
        return { id: block.id, type: "list", kind: "ordered", items: listItems };
      case "task":
        return { id: block.id, type: "list", kind: "task", items: listItems };
      case "quote":
        return { id: block.id, type: "quote", inlines, attribution: null };
      case "callout_info":
      case "callout_tip":
      case "callout_warning": {
        const variant =
          target === "callout_tip"
            ? "tip"
            : target === "callout_warning"
              ? "warning"
              : "info";
        return {
          id: block.id,
          type: "callout",
          variant,
          title: null,
          blocks: [{ id: `${block.id}_p`, type: "paragraph", align: "left", role: "normal", inlines }],
        };
      }
      case "code":
        return { id: block.id, type: "code_block", language: "text", filename: null, code: plain };
      case "mermaid":
        return {
          id: block.id,
          type: "code_block",
          language: "mermaid",
          filename: null,
          code: plain.trim() || "flowchart LR\n  A[开始] --> B[完成]",
        };
      case "latex":
        return {
          id: block.id,
          type: "code_block",
          language: "latex",
          filename: null,
          code: plain.trim() || "E = mc^2",
        };
      case "divider":
        return { id: block.id, type: "divider" };
      case "paragraph":
      default:
        return { id: block.id, type: "paragraph", align: "left", role: "normal", inlines };
    }
  };

  const handleTransformBlock = (index: number, targetType: string) => {
    if (!activeTab) return;
    const target = activeTab.doc.blocks[index];
    if (!target) return;
    if (lockedBlocks.includes(target.id)) {
      setToast({ msg: `Block ${target.id} 已锁定，请先解锁后再更改格式`, isError: true });
      return;
    }
    const nextBlocks = activeTab.doc.blocks.map((b, i) =>
      i === index ? convertBlockToType(b, targetType) : b
    );
    const nextDoc: DocumentModel = {
      ...activeTab.doc,
      rev: activeTab.doc.rev + 1,
      blocks: nextBlocks,
    };
    setTabs((prev) => prev.map((t) => (t.id === activeTab.id ? { ...t, doc: nextDoc } : t)));
    setEditorDocSilently(nextDoc);
    scheduleAutoSave(nextDoc, activeTab.path);
    setBlockMenu(null);
    setToast({ msg: `已转换 ${target.id} 格式` });
  };

  const handleDeleteBlock = (index: number) => {
    if (!activeTab) return;
    const target = activeTab.doc.blocks[index];
    if (!target) return;
    if (lockedBlocks.includes(target.id)) {
      setToast({ msg: `Block ${target.id} 已锁定，请先解锁后再删除`, isError: true });
      return;
    }
    let nextBlocks = activeTab.doc.blocks.filter((_, i) => i !== index);
    if (nextBlocks.length === 0) {
      nextBlocks = [
        {
          id: "blk_empty_1",
          type: "paragraph",
          align: "left",
          role: "normal",
          inlines: [],
        },
      ];
    }
    const nextDoc: DocumentModel = {
      ...activeTab.doc,
      rev: activeTab.doc.rev + 1,
      blocks: nextBlocks,
    };
    setTabs((prev) => prev.map((t) => (t.id === activeTab.id ? { ...t, doc: nextDoc } : t)));
    setEditorDocSilently(nextDoc);
    scheduleAutoSave(nextDoc, activeTab.path);
    setBlockMenu(null);
    setToast({ msg: `已删除 Block ${target.id}` });
  };

  const handleMoveBlock = (index: number, delta: -1 | 1) => {
    if (!activeTab) return;
    const nextIdx = index + delta;
    if (nextIdx < 0 || nextIdx >= activeTab.doc.blocks.length) return;
    const copy = [...activeTab.doc.blocks];
    const [item] = copy.splice(index, 1);
    copy.splice(nextIdx, 0, item);
    const nextDoc: DocumentModel = {
      ...activeTab.doc,
      rev: activeTab.doc.rev + 1,
      blocks: copy,
    };
    setTabs((prev) => prev.map((t) => (t.id === activeTab.id ? { ...t, doc: nextDoc } : t)));
    setEditorDocSilently(nextDoc);
    scheduleAutoSave(nextDoc, activeTab.path);
    setBlockMenu(null);
  };

  const handleImportFromLark = async (overrideUrl?: string) => {
    const trimmed = (overrideUrl ?? larkImportUrl).trim();
    if (!trimmed) {
      setToast({ msg: "请输入飞书云文档链接或 token", isError: true });
      return;
    }
    setLarkImportBusy(true);
    setLarkProgress({
      percent: 5,
      stage: "准备导入",
      detail: "正在初始化飞书导入任务...",
    });
    try {
      const res = await invoke<LoadedDocPayload>("import_from_lark", { url: trimmed });
      setHomeOpen(false);
      openPayloadInTab(res, true);
      window.setTimeout(() => {
        setLarkImportOpen(false);
        setLarkImportUrl("");
        setLarkProgress(null);
      }, 300);
      setToast({ msg: "已从飞书导入" });
    } catch (err) {
      setLarkProgress(null);
      setToast({ msg: `飞书导入失败: ${String(err)}`, isError: true });
    } finally {
      setLarkImportBusy(false);
    }
  };

  const handleSearchLarkDocs = async () => {
    const q = larkSearchQuery.trim();
    if (!q) {
      setToast({ msg: "请输入搜索关键词", isError: true });
      return;
    }
    setLarkSearchBusy(true);
    try {
      const list = await invoke<LarkSearchItem[]>("search_lark_docs_cmd", { query: q });
      setLarkSearchResults(list);
      if (list.length === 0) {
        setToast({ msg: `未找到包含「${q}」的飞书文档` });
      }
    } catch (err) {
      setToast({ msg: `飞书搜索失败: ${String(err)}`, isError: true });
    } finally {
      setLarkSearchBusy(false);
    }
  };

  const handleLoadLarkHistory = async () => {
    const target =
      (typeof doc?.meta.custom?.lark_doc_token === "string" && doc.meta.custom.lark_doc_token) ||
      (typeof doc?.meta.custom?.lark_doc_url === "string" && doc.meta.custom.lark_doc_url) ||
      "";
    if (!target) {
      setLarkHistory([]);
      return;
    }
    setLarkHistoryBusy(true);
    try {
      const list = await invoke<LarkHistoryEntry[]>("list_lark_history_cmd", {
        docOrUrl: target,
      });
      setLarkHistory(list);
    } catch (err) {
      setToast({ msg: `读取飞书云端历史失败: ${String(err)}`, isError: true });
    } finally {
      setLarkHistoryBusy(false);
    }
  };

  const handleRevertLarkHistory = async (historyVersionId: string) => {
    const target =
      (typeof doc?.meta.custom?.lark_doc_token === "string" && doc.meta.custom.lark_doc_token) ||
      (typeof doc?.meta.custom?.lark_doc_url === "string" && doc.meta.custom.lark_doc_url) ||
      "";
    if (!target) return;
    setLarkHistoryBusy(true);
    try {
      const res = await invoke<LoadedDocPayload>("revert_lark_history_cmd", {
        docOrUrl: target,
        historyVersionId,
      });
      openPayloadInTab(res, false);
      setToast({ msg: `飞书云端已回滚到版本 ${historyVersionId} 并同步到本地` });
      handleLoadLarkHistory();
    } catch (err) {
      setToast({ msg: `飞书回滚失败: ${String(err)}`, isError: true });
    } finally {
      setLarkHistoryBusy(false);
    }
  };

  const updateCustomMeta = (patch: Record<string, unknown>) => {
    if (!activeTab) return;
    const nextCustom = { ...(activeTab.doc.meta.custom ?? {}), ...patch };
    for (const k of Object.keys(nextCustom)) {
      if (nextCustom[k] === undefined || nextCustom[k] === null || nextCustom[k] === "") {
        delete nextCustom[k];
      }
    }
    updateMeta({ custom: nextCustom });
  };

  const handleToggleLockBlock = (blockId: string) => {
    if (!activeTab) return;
    const current = Array.isArray(activeTab.doc.meta.custom?.locked_blocks)
      ? (activeTab.doc.meta.custom?.locked_blocks as string[])
      : [];
    const exists = current.includes(blockId);
    const next = exists ? current.filter((id) => id !== blockId) : [...current, blockId];
    updateCustomMeta({ locked_blocks: next.length > 0 ? next : null });
    setToast({
      msg: exists ? `已解锁 Block ${blockId}` : `已锁定 Block ${blockId}（Agent 无法修改）`,
    });
  };

  const collectPainterStyle = useCallback((): PainterStyle | null => {
    if (!editor) return null;
    const ts = editor.getAttributes("textStyle");
    const linkAttrs = editor.isActive("link") ? editor.getAttributes("link") : null;
    const linkHref = typeof linkAttrs?.href === "string" ? linkAttrs.href.trim() : "";

    let blockType: PainterStyle["blockType"] = "other";
    let headingLevel: PainterStyle["headingLevel"];
    let textAlign: PainterStyle["textAlign"];
    let paragraphRole: string | undefined;

    if (editor.isActive("heading")) {
      blockType = "heading";
      const hAttrs = editor.getAttributes("heading");
      const rawLevel = Number(hAttrs.level ?? 1);
      headingLevel = Math.min(6, Math.max(1, Number.isFinite(rawLevel) ? rawLevel : 1)) as PainterStyle["headingLevel"];
      if (["left", "center", "right", "justify"].includes(String(hAttrs.textAlign))) {
        textAlign = hAttrs.textAlign as PainterStyle["textAlign"];
      }
    } else if (editor.isActive("paragraph")) {
      blockType = "paragraph";
      const pAttrs = editor.getAttributes("paragraph");
      if (["left", "center", "right", "justify"].includes(String(pAttrs.textAlign))) {
        textAlign = pAttrs.textAlign as PainterStyle["textAlign"];
      }
      paragraphRole = typeof pAttrs.paragraphRole === "string" ? pAttrs.paragraphRole : "normal";
    }

    return {
      bold: editor.isActive("bold"),
      italic: editor.isActive("italic"),
      underline: editor.isActive("underline"),
      strike: editor.isActive("strike"),
      highlight: editor.isActive("highlight"),
      code: editor.isActive("code"),
      superscript: editor.isActive("superscript"),
      subscript: editor.isActive("subscript"),
      color: typeof ts.color === "string" ? ts.color : undefined,
      fontFamily: typeof ts.fontFamily === "string" ? ts.fontFamily : undefined,
      fontSize: typeof ts.fontSize === "string" ? ts.fontSize : undefined,
      link: linkHref
        ? { href: linkHref, title: typeof linkAttrs?.title === "string" ? linkAttrs.title : null }
        : null,
      blockType,
      headingLevel,
      textAlign,
      paragraphRole,
    };
  }, [editor]);

  const applyFormatPainter = useCallback(() => {
    const active = painterStateRef.current;
    if (!editor || !active) return;
    const { style: ps, mode } = active;
    const { from, to } = editor.state.selection;
    const hasTextSelection = to > from;

    let chain = editor.chain().focus(undefined, { scrollIntoView: false });

    // 段落级格式：空选区与非空选区均同步
    if (ps.blockType === "heading" && ps.headingLevel) {
      chain = chain.setHeading({ level: ps.headingLevel });
    } else if (ps.blockType === "paragraph") {
      chain = chain.setParagraph();
      if (ps.paragraphRole) {
        chain = chain.updateAttributes("paragraph", { paragraphRole: ps.paragraphRole });
      }
    }
    if (ps.textAlign) {
      chain = chain.setTextAlign(ps.textAlign);
    }

    // 行内格式：仅在拖选了非空文字时应用
    if (hasTextSelection) {
      chain = chain.unsetAllMarks();
      chain = ps.bold ? chain.setBold() : chain.unsetBold();
      chain = ps.italic ? chain.setItalic() : chain.unsetItalic();
      chain = ps.underline ? chain.setUnderline() : chain.unsetUnderline();
      chain = ps.strike ? chain.setStrike() : chain.unsetStrike();
      chain = ps.highlight ? chain.setHighlight() : chain.unsetHighlight();
      chain = ps.code ? chain.setCode() : chain.unsetCode();
      if (ps.superscript) chain = chain.setSuperscript();
      else if (ps.subscript) chain = chain.setSubscript();
      if (ps.color) chain = chain.setColor(ps.color);
      if (ps.fontFamily) chain = chain.setFontFamily(ps.fontFamily);
      if (ps.fontSize) chain = chain.setFontSize(ps.fontSize);
      if (ps.link?.href) {
        chain = chain.setLink({
          href: ps.link.href,
          ...(ps.link.title ? { title: ps.link.title } : {}),
        });
      }
    }

    chain.run();

    if (hasTextSelection) {
      if (mode === "once") {
        setPainterState(null);
        setToast({ msg: "格式刷已应用到选区" });
      } else {
        setToast({ msg: "已应用格式（连续模式，按 Esc 退出）" });
      }
    } else if (ps.blockType !== "other" || ps.textAlign) {
      if (mode === "once") {
        setPainterState(null);
        setToast({ msg: "已应用段落格式（拖选文字可同步行内格式）" });
      } else {
        setToast({ msg: "已应用段落格式（连续模式，拖选文字可刷行内格式）" });
      }
    } else {
      setToast({ msg: "请拖动选中目标文字以应用格式" });
    }
  }, [editor]);

  const handleFormatPainterClick = (e: ReactMouseEvent<HTMLButtonElement>) => {
    if (!editor || e.detail >= 2) return;
    if (painterState) {
      setPainterState(null);
      setToast({ msg: "已退出格式刷" });
      return;
    }
    const collected = collectPainterStyle();
    if (!collected) return;
    setPainterState({ mode: "once", style: collected });
    setToast({ msg: "已采集格式：拖选目标文字应用（双击锁定连续刷，Esc 取消）" });
  };

  const handleFormatPainterDoubleClick = () => {
    if (!editor) return;
    const collected = painterState?.style ?? collectPainterStyle();
    if (!collected) return;
    setPainterState({ mode: "locked", style: collected });
    setToast({ msg: "格式刷已锁定连续模式：可多次刷取，按 Esc 或再次点击退出" });
  };

  const handleInsertCallout = (variant: "INFO" | "TIP" | "WARNING" | "DANGER") => {
    if (!editor) return;
    editor
      .chain()
      .focus()
      .insertContent({
        type: "blockquote",
        attrs: { calloutVariant: variant.toLowerCase() },
        content: [
          {
            type: "paragraph",
            content: [{ type: "text", text: `[${variant}] 提示标题`, marks: [{ type: "bold" }] }],
          },
          {
            type: "paragraph",
            content: [{ type: "text", text: "在此输入提示框正文内容..." }],
          },
        ],
      })
      .run();
  };

  const handleInsertLatex = () => {
    if (!editor) return;
    editor
      .chain()
      .focus()
      .insertContent({
        type: "codeBlock",
        attrs: { language: "latex" },
        content: [{ type: "text", text: "E = mc^2" }],
      })
      .run();
  };

  const handleInsertAttachment = async () => {
    if (!editor) return;
    try {
      const picked = await invoke<{ name: string; path: string } | null>("pick_attachment_dialog");
      if (!picked) return;
      editor
        .chain()
        .focus()
        .insertContent({
          type: "paragraph",
          content: [
            {
              type: "text",
              text: `📎 ${picked.name}`,
              marks: [{ type: "link", attrs: { href: picked.path } }],
            },
          ],
        })
        .run();
      setToast({ msg: "已插入附件" });
    } catch (err) {
      setToast({ msg: `插入附件失败: ${String(err)}`, isError: true });
    }
  };

  const handleInsertPageBreak = () => {
    if (!editor) return;
    editor
      .chain()
      .focus()
      .insertContent({
        type: "paragraph",
        attrs: { textAlign: "center", specialKind: "page_break" },
        content: [{ type: "text", text: "=== 分页符 ===", marks: [{ type: "italic" }] }],
      })
      .run();
  };

  const handleInsertMarkdown = () => {
    if (!editor || !mdPasteText.trim()) return;
    const nodes = markdownToTiptapNodes(mdPasteText);
    if (nodes.length > 0) {
      editor.chain().focus().insertContent(nodes).run();
    }
    setMdPasteOpen(false);
    setMdPasteText("");
    setToast({ msg: `已解析并插入 ${nodes.length} 个 Markdown 结构块` });
  };

  const handleToggleDiff = async (rev: number) => {
    if (expandedDiffRev === rev) {
      setExpandedDiffRev(null);
      return;
    }
    if (!diffMap[rev]) {
      try {
        const diff = await invoke<DocDiff>("get_doc_history_diff", { targetRev: rev });
        setDiffMap((prev) => ({ ...prev, [rev]: diff }));
      } catch (err) {
        setToast({ msg: `获取 Diff 失败: ${String(err)}`, isError: true });
        return;
      }
    }
    setExpandedDiffRev(rev);
  };

  const handleCopyPermanentAgentConfig = useCallback(async () => {
    if (!agentApi) return;
    try {
      const issued = await invoke<AgentApiInfo | null>("issue_permanent_agent_config", { clientName: null });
      const target = issued && issued.token ? issued : agentApi;
      const config = JSON.stringify(
        { url: target.mcp_url, headers: { Authorization: `Bearer ${target.token}` } },
        null,
        2
      );
      await copyTextToClipboard(config);
      void refreshAgentState().catch(() => {});
      setToast({
        msg: issued && issued.token
          ? "已复制永久 Agent 配置（已加入已授权列表，重启不失效）"
          : "已复制 Agent 配置",
      });
    } catch (err) {
      setToast({ msg: `复制失败: ${String(err)}`, isError: true });
    }
  }, [agentApi, refreshAgentState]);

  const homeGroupedDocs = useMemo(() => {
    const q = homeSearch.trim().toLowerCase();
    const filtered = recentDocs.filter((item) => {
      if (homeSection === "lark" && !item.is_lark) return false;
      if (homeSection === "recent") {
        if (homeTypeFilter === "lark" && !item.is_lark) return false;
        if (homeTypeFilter === "local" && item.is_lark) return false;
      }
      if (!q) return true;
      return item.title.toLowerCase().includes(q) || item.path.toLowerCase().includes(q);
    });

    const now = new Date();
    const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    const dayMs = 86_400_000;
    const groups: { label: string; items: RecentDocItem[] }[] = [
      { label: "今天", items: [] },
      { label: "7天内", items: [] },
      { label: "1个月内", items: [] },
      { label: "更早", items: [] },
    ];
    for (const item of filtered) {
      const ts = item.opened_at_ms || 0;
      if (ts >= startOfToday) groups[0].items.push(item);
      else if (ts >= startOfToday - 7 * dayMs) groups[1].items.push(item);
      else if (ts >= startOfToday - 30 * dayMs) groups[2].items.push(item);
      else groups[3].items.push(item);
    }
    return groups.filter((g) => g.items.length > 0);
  }, [recentDocs, homeSearch, homeSection, homeTypeFilter]);

  const formatRecentDate = (ms: number) => {
    if (!ms) return "";
    const d = new Date(ms);
    const y = d.getFullYear();
    const m = String(d.getMonth() + 1).padStart(2, "0");
    const day = String(d.getDate()).padStart(2, "0");
    return `${y}-${m}-${day}`;
  };

  const formatUnixSecDate = (raw: string) => {
    const sec = Number(raw);
    if (!Number.isFinite(sec) || sec <= 0) return "";
    return formatRecentDate(sec * 1000);
  };

  const filteredLarkDriveFiles = useMemo(() => {
    const q = homeSearch.trim().toLowerCase();
    return larkDriveFiles.filter((f) => {
      if (larkDriveTypeFilter === "docx" && f.doc_type !== "docx" && f.doc_type !== "doc") return false;
      if (larkDriveTypeFilter === "folder" && f.doc_type !== "folder") return false;
      if (!q) return true;
      return f.name.toLowerCase().includes(q) || f.url.toLowerCase().includes(q) || f.token.toLowerCase().includes(q);
    });
  }, [larkDriveFiles, homeSearch, larkDriveTypeFilter]);

  const larkTypeLabel = (t: string) => {
    switch (t) {
      case "docx": return "云文档";
      case "doc": return "旧版文档";
      case "folder": return "文件夹";
      case "sheet": return "电子表格";
      case "bitable": return "多维表格";
      case "slides": return "幻灯片";
      default: return t || "文件";
    }
  };

  const larkTypeBadgeText = (t: string) => {
    switch (t) {
      case "docx":
      case "doc": return "W";
      case "folder": return "F";
      case "sheet": return "S";
      case "bitable": return "B";
      case "slides": return "P";
      default: return "L";
    }
  };

  const handleOpenLarkDriveItem = (item: LarkDriveFileItem) => {
    if (item.doc_type === "folder") {
      setLarkFolderStack((prev) => [...prev, { token: item.token, name: item.name }]);
      void loadLarkDriveFiles(item.token);
      return;
    }
    if (item.doc_type === "docx" || item.doc_type === "doc") {
      void handleImportFromLark(item.url);
      return;
    }
    if (item.url) {
      void invoke("open_path_in_system", { path: item.url });
    }
  };

  const handleExport = async (format: "html" | "docx") => {
    setFileMenuOpen(false);
    if (!doc) return;
    try {
      const res = await invoke<ExportResult | null>("export_document_dialog", {
        doc,
        format,
        basePath: docPath || null,
      });
      if (!res) return;
      setToast({
        msg: `已导出 ${format.toUpperCase()}`,
        openPath: res.path,
      });
    } catch (err) {
      setToast({ msg: `导出失败: ${String(err)}`, isError: true });
    }
  };

  const handleInsertImage = async () => {
    if (!editor) return;
    try {
      const dataUri = await invoke<string | null>("pick_image_dialog");
      if (!dataUri) return;
      editor.chain().focus().setImage({ src: dataUri }).run();
    } catch (err) {
      setToast({ msg: `插图失败: ${String(err)}`, isError: true });
    }
  };

  const handleInsertSideBySideImages = async () => {
    if (!editor) return;
    try {
      const leftImg = await invoke<string | null>("pick_image_dialog");
      if (!leftImg) return;
      const rightImg = await invoke<string | null>("pick_image_dialog");
      editor
        .chain()
        .focus()
        .insertContent({
          type: "table",
          attrs: { layout: "grid" },
          content: [
            {
              type: "tableRow",
              content: [
                {
                  type: "tableCell",
                  content: [{ type: "image", attrs: { src: leftImg, align: "center" } }],
                },
                {
                  type: "tableCell",
                  content: rightImg
                    ? [{ type: "image", attrs: { src: rightImg, align: "center" } }]
                    : [{ type: "paragraph", content: [{ type: "text", text: "（右侧可继续插图或文字）" }] }],
                },
              ],
            },
          ],
        })
        .run();
      setToast({ msg: "已插入并排图片" });
    } catch (err) {
      setToast({ msg: `插入并排图片失败: ${String(err)}`, isError: true });
    }
  };

  const handleMakeSelectedImageSideBySide = async () => {
    if (!editor || !editor.isActive("image")) return;
    const attrs = editor.getAttributes("image");
    const leftSrc = String(attrs.src || "");
    if (!leftSrc) return;
    try {
      const rightImg = await invoke<string | null>("pick_image_dialog");
      if (!rightImg) return;
      editor
        .chain()
        .focus()
        .deleteSelection()
        .insertContent({
          type: "table",
          attrs: { layout: "grid" },
          content: [
            {
              type: "tableRow",
              content: [
                {
                  type: "tableCell",
                  content: [
                    {
                      type: "image",
                      attrs: {
                        src: leftSrc,
                        title: attrs.title || "",
                        alt: attrs.alt || "",
                        align: "center",
                      },
                    },
                  ],
                },
                {
                  type: "tableCell",
                  content: [{ type: "image", attrs: { src: rightImg, align: "center" } }],
                },
              ],
            },
          ],
        })
        .run();
      setToast({ msg: "已将选中图片转为并排双图" });
    } catch (err) {
      setToast({ msg: `并排设置失败: ${String(err)}`, isError: true });
    }
  };

  const handleResetTableWidths = () => {
    if (!editor || !activeTab) return;
    const nextBlocks = activeTab.doc.blocks.map((b) =>
      b.type === "table" ? { ...b, col_widths: [] } : b
    );
    const nextDoc: DocumentModel = {
      ...activeTab.doc,
      rev: activeTab.doc.rev + 1,
      blocks: nextBlocks,
    };
    setTabs((prev) => prev.map((t) => (t.id === activeTab.id ? { ...t, doc: nextDoc } : t)));
    setEditorDocSilently(nextDoc);
    scheduleAutoSave(nextDoc, activeTab.path);
    setToast({ msg: "已重置表格列宽为自适应等宽" });
  };

  const handleInsertMermaid = () => {
    if (!editor) return;
    editor
      .chain()
      .focus()
      .insertContent({
        type: "codeBlock",
        attrs: { language: "mermaid" },
        content: [
          {
            type: "text",
            text: "flowchart LR\n  Start[开始] --> Process[处理节点]\n  Process --> Done[完成]",
          },
        ],
      })
      .run();
  };

  const runSlashAction = (action: () => void) => {
    if (!editor) return;
    const { from } = editor.state.selection;
    const charBefore = editor.state.doc.textBetween(Math.max(0, from - 1), from, "");
    if (charBefore === "/") {
      editor.chain().focus().deleteRange({ from: from - 1, to: from }).run();
    }
    action();
    setSlashOpen(false);
  };

  const handleToggleLink = () => {
    if (!editor) return;
    const prev = editor.getAttributes("link").href as string | undefined;
    const url = window.prompt("输入链接地址 (https://...)", prev || "https://");
    if (url === null) return;
    if (url.trim() === "") {
      editor.chain().focus().extendMarkRange("link").unsetLink().run();
      return;
    }
    editor.chain().focus().extendMarkRange("link").setLink({ href: url.trim() }).run();
  };

  const handleReplaceAll = () => {
    if (!editor || !activeTab || !findText) return;
    let count = 0;
    const replaceInlines = (inlines: Inline[]): Inline[] => inlines.map((inline) => {
      if (inline.type !== "text") return inline;
      const parts = inline.text.split(findText);
      count += parts.length - 1;
      return parts.length > 1 ? { ...inline, text: parts.join(replaceText) } : inline;
    });
    const replaceBlocks = (blocks: Block[]): Block[] => blocks.map((block): Block => {
      switch (block.type) {
        case "heading":
        case "paragraph":
        case "quote":
          return { ...block, inlines: replaceInlines(block.inlines) };
        case "list":
          return { ...block, items: block.items.map((item) => ({
            ...item,
            inlines: replaceInlines(item.inlines),
            ...(item.children ? { children: replaceBlocks(item.children) } : {}),
          })) };
        case "callout":
          return { ...block, blocks: replaceBlocks(block.blocks) };
        case "table": {
          const replaceRows = (rows: typeof block.rows) => rows.map((row) => ({
            ...row, cells: row.cells.map((cell) => ({ ...cell, inlines: replaceInlines(cell.inlines) })),
          }));
          return { ...block, ...(block.headers ? { headers: replaceRows(block.headers) } : {}), rows: replaceRows(block.rows) };
        }
        case "grid":
          return { ...block, columns: block.columns.map((column) => ({ ...column, blocks: replaceBlocks(column.blocks) })) };
        default:
          return block;
      }
    });
    const nextBlocks = replaceBlocks(activeTab.doc.blocks);
    if (!count) {
      setToast({ msg: `未找到「${findText}」` });
      return;
    }

    const nextDoc: DocumentModel = {
      ...activeTab.doc,
      rev: activeTab.doc.rev + 1,
      blocks: nextBlocks,
    };
    setTabs((prev) => prev.map((t) => (t.id === activeTab.id ? { ...t, doc: nextDoc } : t)));
    setEditorDocSilently(nextDoc);
    scheduleAutoSave(nextDoc, activeTab.path);
    setToast({ msg: count > 0 ? `已替换 ${count} 处「${findText}」` : `未找到「${findText}」` });
  };

  const outlineItems = useMemo(() => {
    if (!doc) return [];
    return doc.blocks
      .filter((b): b is Extract<typeof b, { type: "heading" }> => b.type === "heading")
      .map((b, idx) => ({
        index: idx,
        level: b.level,
        text: b.inlines.map((i) => (i.type === "text" ? i.text : " ")).join("") || "(空标题)",
      }));
  }, [doc]);

  const docStats = useMemo(() => {
    const text = editor ? editor.getText() : "";
    const chars = text.replace(/\s+/g, "").length;
    return { chars };
  }, [editor, doc]);

  const scrollToHeading = (headingIndex: number) => {
    const headings = document.querySelectorAll(".tiptap h1, .tiptap h2, .tiptap h3, .tiptap h4");
    headings[headingIndex]?.scrollIntoView({ behavior: "smooth", block: "center" });
  };

  if (!doc) {
    return (
      <div className="app-shell" style={{ justifyContent: "center", alignItems: "center" }}>
        <div>正在加载 Json2docx 工作台...</div>
      </div>
    );
  }

  const inTable = editor?.isActive("table") ?? false;
  const inGridLayout = inTable && editor?.getAttributes("table").layout === "grid";
  const inImage = Boolean(imageTick >= 0 && editor?.isActive("image"));
  const activeImgAttrs = inImage && editor ? editor.getAttributes("image") : null;
  const larkUrl =
    typeof doc.meta.custom?.lark_doc_url === "string" ? doc.meta.custom.lark_doc_url : "";
  const larkCopyUrl =
    typeof doc.meta.custom?.lark_copy_url === "string" ? doc.meta.custom.lark_copy_url : "";
  const lockedBlocks = Array.isArray(doc.meta.custom?.locked_blocks)
    ? (doc.meta.custom?.locked_blocks as string[])
    : [];
  const annotations = doc.annotations ?? [];
  const openAnnotationCount = annotations.filter((annotation) => annotation.status === "open").length;
  const resolvedAnnotationCount = annotations.length - openAnnotationCount;
  const pageHeader =
    typeof doc.meta.custom?.page_header === "string" ? doc.meta.custom.page_header : "";
  const pageFooter =
    typeof doc.meta.custom?.page_footer === "string" ? doc.meta.custom.page_footer : "";
  const pageMargins =
    typeof doc.meta.custom?.page_margins === "string" ? doc.meta.custom.page_margins : "normal";
  const lineHeight =
    typeof doc.meta.custom?.line_height === "string" ? doc.meta.custom.line_height : "1.72";
  const firstLineIndent = Boolean(doc.meta.custom?.first_line_indent);
  const headingAutoNumber = Boolean(doc.meta.custom?.heading_auto_number);
  const win = getCurrentWindow();
  const handleTitlebarMouseDown = (event: ReactMouseEvent<HTMLElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    const action = event.detail === 2 ? win.toggleMaximize() : win.startDragging();
    action.catch((err) => setToast({ msg: `窗口操作失败: ${String(err)}`, isError: true }));
  };

  return (
    <div className="app-shell">
      {/* ==================== 第 1 层：WPS 365 风格标签标题栏 ==================== */}
      <div className="titlebar" onMouseDown={(event) => { if (event.target === event.currentTarget) handleTitlebarMouseDown(event); }}>
        <div
          className="titlebar-brand"
          onMouseDown={handleTitlebarMouseDown}
          title="拖动窗口；双击最大化或还原"
        >
          <img className="brand-dot" src="/app-icon.png" alt="" draggable={false} />
          <span>Json2docx</span>
        </div>

        <div className="tabs-strip" onMouseDown={(event) => { if (event.target === event.currentTarget) handleTitlebarMouseDown(event); }}>
          <button
            type="button"
            className={`home-tab-btn ${homeOpen ? "active" : ""}`}
            title="首页（最近打开与新建）"
            onClick={() => {
              setHomeOpen(true);
              refreshRecentDocs();
            }}
          >
            <Home size={14} />
            <span>首页</span>
          </button>
          {tabs.map((tab) => {
            const label = tab.path
              ? tab.path.split(/[\\/]/).pop() || tab.doc.meta.title
              : tab.doc.meta.title || "未命名文档";
            const isActive = !homeOpen && tab.id === activeTab?.id;
            return (
              <div
                key={tab.id}
                ref={(el) => {
                  if (el) tabElementsRef.current.set(tab.id, el);
                  else tabElementsRef.current.delete(tab.id);
                }}
                className={`doc-tab ${isActive ? "active" : ""} ${
                  dragState?.tabId === tab.id ? "dragging" : ""
                }`}
                onClick={() => {
                  setHomeOpen(false);
                  switchToTab(tab.id);
                }}
                onPointerDown={(e) => startTabPointerDrag(tab.id, e)}
                title={tab.path ? `${tab.path}\n拖拽可排序，垂直拖出拆分为独立窗口` : label}
              >
                <FileText size={14} color="#2563eb" style={{ flexShrink: 0 }} />
                <span className="tab-title">{label}</span>
                {tab.path && (
                  <button
                    className="tab-icon-btn"
                    title="点击复制 JSON 完整路径"
                    onClick={(e) => {
                      e.stopPropagation();
                      handleCopyPath(tab.path);
                    }}
                  >
                    <Copy size={11} />
                  </button>
                )}
                <button
                  className="tab-icon-btn"
                  title="关闭标签"
                  onClick={(e) => {
                    e.stopPropagation();
                    closeTab(tab.id);
                  }}
                >
                  <X size={12} />
                </button>
              </div>
            );
          })}

          <button className="tab-add-btn" title="新建空白标签页" onClick={handleNewBlankTab}>
            <Plus size={15} />
          </button>

          <div
            className="titlebar-drag-spacer"
            onMouseDown={handleTitlebarMouseDown}
            title="拖动窗口；双击最大化或还原"
          />
        </div>

        <div className="window-controls">
          <button
            className="win-ctrl-btn"
            title="新建独立窗口"
            onClick={handleNewWindow}
          >
            <AppWindow size={14} />
          </button>
          <button className="win-ctrl-btn" title="最小化" onClick={() => win.minimize()}>
            <Minus size={14} />
          </button>
          <button className="win-ctrl-btn" title="最大化/还原" onClick={() => win.toggleMaximize()}>
            <Square size={12} />
          </button>
          <button className="win-ctrl-btn close" title="关闭" onClick={() => win.close()}>
            <X size={15} />
          </button>
        </div>
      </div>

      {dragState?.detaching && (
        <div className="detach-hint" style={{ left: dragState.x + 14, top: dragState.y + 14 }}>
          松手拆分为独立窗口
        </div>
      )}

      {/* ==================== 第 2 层：WPS 菜单导航栏 ==================== */}
      <div className="menubar">
        <div className="menubar-left">
          <div className="file-menu-wrap">
            <button className="file-menu-btn" onClick={() => setFileMenuOpen((v) => !v)}>
              <Menu size={14} />
              <span>文件</span>
              <ChevronDown size={12} />
            </button>
            {fileMenuOpen && (
              <div className="dropdown-panel" onMouseLeave={() => setFileMenuOpen(false)}>
                <button
                  className="dropdown-item"
                  onClick={() => {
                    setFileMenuOpen(false);
                    setHomeOpen(true);
                    refreshRecentDocs();
                  }}
                >
                  <Home size={14} /> 返回首页
                </button>
                <div className="dropdown-divider" />
                <button className="dropdown-item" onClick={handleOpenJson}>
                  <FolderOpen size={14} /> 打开 JSON 文档...
                </button>
                <button
                  className="dropdown-item"
                  onClick={() => {
                    setFileMenuOpen(false);
                    setLarkImportOpen(true);
                  }}
                >
                  <CloudDownload size={14} /> 从飞书链接导入...
                </button>
                <button className="dropdown-item" onClick={handleNewBlankTab}>
                  <FilePlus2 size={14} /> 新建空白标签页
                </button>
                <button className="dropdown-item" onClick={handleNewWindow}>
                  <AppWindow size={14} /> 新建独立窗口
                </button>
                <div className="dropdown-divider" />
                {structuralTemplates.map((t) => (
                  <button
                    key={t.id}
                    className="dropdown-item"
                    onClick={() => handleApplyStructuralTemplate(t.id)}
                  >
                    <Sparkles size={14} /> 骨架：{t.name}
                  </button>
                ))}
                <div className="dropdown-divider" />
                <button className="dropdown-item" onClick={() => handleExport("docx")}>
                  <FileDown size={14} /> 导出为 DOCX
                </button>
                <button className="dropdown-item" onClick={() => handleExport("html")}>
                  <FileDown size={14} /> 导出为 HTML
                </button>
                {recentDocs.length > 0 && (
                  <>
                    <div className="dropdown-divider" />
                    <div className="dropdown-section-label">最近打开</div>
                    {recentDocs.slice(0, 6).map((item) => (
                      <button
                        key={item.path}
                        className="dropdown-item"
                        title={item.path}
                        onClick={() => handleOpenRecent(item.path)}
                      >
                        <FileText size={13} color={item.is_lark ? "#2563eb" : "#64748b"} />
                        <span className="recent-menu-title">{item.title}</span>
                      </button>
                    ))}
                  </>
                )}
              </div>
            )}
          </div>

          <span className={`autosave-pill ${saveState}`}>
            {saveState === "error" ? <AlertCircle size={12} /> : <CheckCircle2 size={12} />}
            {saveState === "error" ? "保存失败" : saveState === "saving" ? "保存中" : "已保存"}
          </span>

          <button
            className="icon-btn"
            title="立即保存"
            onClick={() => scheduleAutoSave(doc, docPath)}
          >
            <Save size={14} />
          </button>
          <button
            className="icon-btn"
            title="撤销"
            onClick={() => editor?.chain().focus().undo().run()}
          >
            <Undo2 size={14} />
          </button>
          <button
            className="icon-btn"
            title="重做"
            onClick={() => editor?.chain().focus().redo().run()}
          >
            <Redo2 size={14} />
          </button>
          <button className="icon-btn" title="打印" onClick={() => window.print()}>
            <Printer size={14} />
          </button>
        </div>

        <div className="menubar-center">
          {(
            [
              ["home", "开始"],
              ["insert", "插入"],
            ] as [RibbonTab, string][]
          ).map(([key, label]) => (
            <button
              key={key}
              className={`menu-tab ${ribbonTab === key ? "active" : ""}`}
              onClick={() => setRibbonTab(key)}
            >
              {label}
            </button>
          ))}
          <button
            className={`icon-btn ${findOpen ? "is-active" : ""}`}
            title="查找与替换 (Ctrl+F)"
            onClick={() => setFindOpen((v) => !v)}
          >
            <Search size={14} />
          </button>
        </div>

        <div className="menubar-right">
          <button
            className="share-lark-copy-btn"
            disabled={larkBusy}
            title={
              larkCopyUrl
                ? `原地更新固定飞书副本: ${larkCopyUrl}`
                : "首次创建固定飞书副本（后续点击均更新此副本）"
            }
            onClick={() => handleSyncToLark(true)}
          >
            <Copy size={13} />
            {larkBusy ? "同步中..." : larkCopyUrl ? "更新副本" : "创建副本"}
          </button>
          {larkCopyUrl && (
            <button
              className="icon-btn"
              title={`打开飞书副本: ${larkCopyUrl}`}
              onClick={() => invoke("open_path_in_system", { path: larkCopyUrl })}
            >
              <ExternalLink size={13} />
            </button>
          )}
          <button
            className="share-lark-btn"
            disabled={larkBusy || !larkUrl}
            title={
              larkUrl
                ? `原地覆盖更新飞书原件: ${larkUrl}`
                : "当前文档尚未绑定飞书原件，请先点击「创建副本」或从飞书导入"
            }
            onClick={() => handleSyncToLark(false)}
          >
            <CloudUpload size={14} />
            {larkBusy ? "同步中..." : "更新原件"}
          </button>
          {larkUrl && (
            <button
              className="icon-btn"
              title={`打开飞书文档: ${larkUrl}`}
              onClick={() => invoke("open_path_in_system", { path: larkUrl })}
            >
              <ExternalLink size={14} />
            </button>
          )}
        </div>
      </div>

      {/* ==================== 第 3 层：WPS 白色圆角分组 Ribbon 卡片 ==================== */}
      {!homeOpen && editor && (
        <div className="ribbon-card-wrap">
          <div className="ribbon-card">
            {ribbonTab === "home" && (
              <>
                <div className="ribbon-group">
                  <button
                    className={`ribbon-big-btn ${painterState ? "active" : ""} ${painterState?.mode === "locked" ? "locked" : ""}`}
                    aria-pressed={Boolean(painterState)}
                    title={
                      painterState?.mode === "locked"
                        ? "格式刷连续模式已锁定：可反复刷多处，再次点击或按 Esc 退出"
                        : painterState?.mode === "once"
                          ? "格式刷单次模式：拖选目标文字应用，双击锁定连续刷，按 Esc 取消"
                          : "格式刷：单击刷一次，双击锁定连续刷"
                    }
                    onClick={handleFormatPainterClick}
                    onDoubleClick={handleFormatPainterDoubleClick}
                  >
                    <Paintbrush size={18} color={painterState ? "#2563eb" : "#d97706"} />
                    <span>{painterState?.mode === "locked" ? "格式刷(连)" : "格式刷"}</span>
                  </button>
                  <button
                    className="ribbon-big-btn"
                    title="清除选区格式"
                    onClick={() => editor.chain().focus().unsetAllMarks().run()}
                  >
                    <Eraser size={18} color="#64748b" />
                    <span>清格式</span>
                  </button>
                </div>

                <div className="ribbon-divider" />

                <div className="ribbon-group">
                  <div className="ribbon-col">
                    <div className="ribbon-row">
                      <select
                        className="ribbon-select"
                        style={{ width: 102 }}
                        value={editor.getAttributes("textStyle").fontFamily || ""}
                        onChange={(e) => {
                          const val = e.target.value;
                          if (!val) editor.chain().focus().unsetFontFamily().run();
                          else editor.chain().focus().setFontFamily(val).run();
                        }}
                      >
                        {FONT_OPTIONS.map((f) => (
                          <option key={f.label} value={f.value}>
                            {f.label}
                          </option>
                        ))}
                      </select>
                      <select
                        className="ribbon-select"
                        style={{ width: 72 }}
                        value={editor.getAttributes("textStyle").fontSize || ""}
                        onChange={(e) => {
                          const val = e.target.value;
                          if (!val) editor.chain().focus().unsetFontSize().run();
                          else editor.chain().focus().setFontSize(val).run();
                        }}
                      >
                        <option value="">字号</option>
                        {SIZE_OPTIONS.map((sz) => (
                          <option key={sz} value={sz}>
                            {sz}
                          </option>
                        ))}
                      </select>
                    </div>
                    <div className="ribbon-row">
                      <button
                        className={`icon-btn ${editor.isActive("bold") ? "is-active" : ""}`}
                        title="加粗"
                        onClick={() => editor.chain().focus().toggleBold().run()}
                      >
                        <Bold size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("italic") ? "is-active" : ""}`}
                        title="斜体"
                        onClick={() => editor.chain().focus().toggleItalic().run()}
                      >
                        <Italic size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("underline") ? "is-active" : ""}`}
                        title="下划线"
                        onClick={() => editor.chain().focus().toggleUnderline().run()}
                      >
                        <UnderlineIcon size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("strike") ? "is-active" : ""}`}
                        title="删除线"
                        onClick={() => editor.chain().focus().toggleStrike().run()}
                      >
                        <Strikethrough size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("superscript") ? "is-active" : ""}`}
                        title="上标"
                        onClick={() => editor.chain().focus().toggleSuperscript().run()}
                      >
                        <SuperscriptIcon size={13} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("subscript") ? "is-active" : ""}`}
                        title="下标"
                        onClick={() => editor.chain().focus().toggleSubscript().run()}
                      >
                        <SubscriptIcon size={13} />
                      </button>
                      <div className="color-palette-wrap">
                        <button
                          className="icon-btn"
                          title="文字颜色"
                          onClick={(event) => {
                            const rect = event.currentTarget.getBoundingClientRect();
                            setColorPosition({
                              top: Math.max(8, Math.min(window.innerHeight - 90, rect.bottom + 6)),
                              left: Math.max(8, Math.min(window.innerWidth - 174, rect.left)),
                            });
                            setColorOpen((v) => !v);
                          }}
                        >
                          <Palette size={14} />
                        </button>
                        {colorOpen && (
                          <div className="color-popover" style={colorPosition} onMouseLeave={() => setColorOpen(false)}>
                            {TEXT_COLORS.map((c) => (
                              <button
                                key={c}
                                className="color-swatch"
                                style={{ background: c }}
                                onClick={() => {
                                  editor.chain().focus().setColor(c).run();
                                  setColorOpen(false);
                                }}
                              />
                            ))}
                          </div>
                        )}
                      </div>
                      <button
                        className={`icon-btn ${editor.isActive("highlight") ? "is-active" : ""}`}
                        title="高亮"
                        onClick={() => editor.chain().focus().toggleHighlight().run()}
                      >
                        <Highlighter size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("code") ? "is-active" : ""}`}
                        title="行内代码"
                        onClick={() => editor.chain().focus().toggleCode().run()}
                      >
                        <Code size={14} />
                      </button>
                    </div>
                  </div>
                </div>

                <div className="ribbon-divider" />

                <div className="ribbon-group">
                  <div className="ribbon-col">
                    <div className="ribbon-row">
                      <button
                        className={`icon-btn ${editor.isActive("bulletList") ? "is-active" : ""}`}
                        title="无序列表"
                        onClick={() => editor.chain().focus().toggleBulletList().run()}
                      >
                        <List size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("orderedList") ? "is-active" : ""}`}
                        title="有序列表"
                        onClick={() => editor.chain().focus().toggleOrderedList().run()}
                      >
                        <ListOrdered size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("taskList") ? "is-active" : ""}`}
                        title="任务清单"
                        onClick={() => editor.chain().focus().toggleTaskList().run()}
                      >
                        <CheckSquare size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive("blockquote") ? "is-active" : ""}`}
                        title="引用"
                        onClick={() => editor.chain().focus().toggleBlockquote().run()}
                      >
                        <Quote size={14} />
                      </button>
                    </div>
                    <div className="ribbon-row">
                      <button
                        className={`icon-btn ${editor.isActive({ textAlign: "left" }) ? "is-active" : ""}`}
                        title="左对齐"
                        onClick={() => editor.chain().focus().setTextAlign("left").run()}
                      >
                        <AlignLeft size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive({ textAlign: "center" }) ? "is-active" : ""}`}
                        title="居中"
                        onClick={() => editor.chain().focus().setTextAlign("center").run()}
                      >
                        <AlignCenter size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive({ textAlign: "right" }) ? "is-active" : ""}`}
                        title="右对齐"
                        onClick={() => editor.chain().focus().setTextAlign("right").run()}
                      >
                        <AlignRight size={14} />
                      </button>
                      <button
                        className={`icon-btn ${editor.isActive({ textAlign: "justify" }) ? "is-active" : ""}`}
                        title="两端对齐"
                        onClick={() => editor.chain().focus().setTextAlign("justify").run()}
                      >
                        <AlignJustify size={14} />
                      </button>
                    </div>
                  </div>
                </div>

                <div className="ribbon-divider" />

                {/* WPS 标志性样式预览卡片组 */}
                <div className="style-gallery">
                  <button
                    className={`style-card-btn ${editor.isActive("paragraph") ? "active" : ""}`}
                    onClick={() => editor.chain().focus().setParagraph().run()}
                  >
                    <span style={{ fontSize: 13 }}>正文</span>
                  </button>
                  <button
                    className={`style-card-btn ${editor.isActive("heading", { level: 1 }) ? "active" : ""}`}
                    onClick={() => editor.chain().focus().toggleHeading({ level: 1 }).run()}
                  >
                    <span style={{ fontSize: 15, fontWeight: 700 }}>标题 1</span>
                  </button>
                  <button
                    className={`style-card-btn ${editor.isActive("heading", { level: 2 }) ? "active" : ""}`}
                    onClick={() => editor.chain().focus().toggleHeading({ level: 2 }).run()}
                  >
                    <span style={{ fontSize: 13.5, fontWeight: 700 }}>标题 2</span>
                  </button>
                  <button
                    className={`style-card-btn ${editor.isActive("heading", { level: 3 }) ? "active" : ""}`}
                    onClick={() => editor.chain().focus().toggleHeading({ level: 3 }).run()}
                  >
                    <span style={{ fontSize: 12.5, fontWeight: 600 }}>标题 3</span>
                  </button>
                </div>

                <div className="ribbon-divider" />

                <div className="ribbon-group">
                  <button
                    className={`ribbon-big-btn ${rightPanel === "history" ? "active" : ""}`}
                    onClick={() => {
                      refreshHistory();
                      setRightPanel((panel) => panel === "history" ? null : "history");
                    }}
                  >
                    <History size={18} color="#2563eb" />
                    <span>版本控制</span>
                  </button>
                </div>

                <div className="ribbon-divider" />

                <div className="ribbon-group">
                  <button
                    className={`ribbon-big-btn ${sidebarOpen ? "active" : ""}`}
                    onClick={() => setSidebarOpen((v) => !v)}
                  >
                    <PanelLeft size={18} />
                    <span>左侧大纲</span>
                  </button>
                  <div style={{ display: "flex", alignItems: "center", gap: 6, padding: "0 8px" }}>
                    <span>缩放：</span>
                    <select
                      className="ui-select"
                      value={zoomPercent}
                      onChange={(e) => setZoomPercent(Number(e.target.value))}
                    >
                      {[75, 90, 100, 115, 125].map((z) => (
                        <option key={z} value={z}>
                          {z}%
                        </option>
                      ))}
                    </select>
                  </div>
                </div>
              </>
            )}

            {ribbonTab === "insert" && (
              <div className="ribbon-group">
                <button
                  className="ribbon-big-btn"
                  onClick={() =>
                    editor.chain().focus().insertTable({ rows: 3, cols: 3, withHeaderRow: true }).run()
                  }
                >
                  <TableIcon size={18} color="#2563eb" />
                  <span>表格</span>
                </button>
                <button className="ribbon-big-btn" onClick={handleInsertImage}>
                  <ImagePlus size={18} color="#16a34a" />
                  <span>本地图片</span>
                </button>
                <button className="ribbon-big-btn" onClick={handleInsertSideBySideImages}>
                  <Columns2 size={18} color="#0284c7" />
                  <span>并排双图</span>
                </button>
                <button className="ribbon-big-btn" onClick={handleInsertMermaid}>
                  <GitBranch size={18} color="#0284c7" />
                  <span>Mermaid 图</span>
                </button>
                <button
                  className="ribbon-big-btn"
                  onClick={() => editor.chain().focus().toggleCodeBlock().run()}
                >
                  <TerminalSquare size={18} color="#334155" />
                  <span>代码块</span>
                </button>
                <button
                  className="ribbon-big-btn"
                  onClick={() => editor.chain().focus().toggleTaskList().run()}
                >
                  <CheckSquare size={18} color="#0f766e" />
                  <span>任务清单</span>
                </button>
                <button
                  className="ribbon-big-btn"
                  onClick={() => editor.chain().focus().toggleBlockquote().run()}
                >
                  <Quote size={18} color="#64748b" />
                  <span>引用块</span>
                </button>
                <button className="ribbon-big-btn" onClick={handleToggleLink}>
                  <Link2 size={18} color="#2563eb" />
                  <span>超链接</span>
                </button>
                <button
                  className="ribbon-big-btn"
                  onClick={() => editor.chain().focus().setHorizontalRule().run()}
                >
                  <Minus size={18} color="#64748b" />
                  <span>分割线</span>
                </button>
                <div className="ribbon-divider" />
                <button className="ribbon-big-btn" onClick={() => handleInsertCallout("INFO")}>
                  <MessageSquareWarning size={18} color="#2563eb" />
                  <span>提示框</span>
                </button>
                <button className="ribbon-big-btn" onClick={handleInsertLatex}>
                  <Sigma size={18} color="#7c3aed" />
                  <span>LaTeX 公式</span>
                </button>
                <button className="ribbon-big-btn" onClick={handleInsertAttachment}>
                  <Paperclip size={18} color="#0f766e" />
                  <span>本地附件</span>
                </button>
                <button className="ribbon-big-btn" onClick={handleInsertPageBreak}>
                  <ScissorsLineDashed size={18} color="#64748b" />
                  <span>分页符</span>
                </button>
                <button className="ribbon-big-btn" onClick={() => setMdPasteOpen(true)}>
                  <FileText size={18} color="#16a34a" />
                  <span>贴 Markdown</span>
                </button>
              </div>
            )}
          </div>
        </div>
      )}

      {slashOpen && editor && (
        <div className="slash-menu">
          <strong style={{ fontSize: 12, color: "#64748b" }}>/ 快捷插入：</strong>
          <button
            className="slash-item"
            onClick={() => runSlashAction(() => editor.chain().focus().toggleHeading({ level: 1 }).run())}
          >
            H1 标题
          </button>
          <button
            className="slash-item"
            onClick={() => runSlashAction(() => editor.chain().focus().toggleHeading({ level: 2 }).run())}
          >
            H2 标题
          </button>
          <button
            className="slash-item"
            onClick={() =>
              runSlashAction(() =>
                editor.chain().focus().insertTable({ rows: 3, cols: 3, withHeaderRow: true }).run()
              )
            }
          >
            3×3 表格
          </button>
          <button className="slash-item" onClick={() => runSlashAction(handleInsertMermaid)}>
            Mermaid 流程图
          </button>
          <button
            className="slash-item"
            onClick={() => runSlashAction(() => editor.chain().focus().toggleTaskList().run())}
          >
            任务列表
          </button>
          <button
            className="slash-item"
            onClick={() => runSlashAction(() => editor.chain().focus().toggleCodeBlock().run())}
          >
            代码块
          </button>
          <button
            className="slash-item"
            onClick={() => runSlashAction(() => editor.chain().focus().toggleBlockquote().run())}
          >
            引用块
          </button>
          <button className="slash-item" onClick={() => runSlashAction(handleInsertImage)}>
            本地图片
          </button>
          <button
            className="slash-item"
            onClick={() => runSlashAction(() => editor.chain().focus().setHorizontalRule().run())}
          >
            分割线
          </button>
          <button className="icon-btn" onClick={() => setSlashOpen(false)}>
            <X size={13} />
          </button>
        </div>
      )}

      {toast && (
        <div className={`toast-banner ${toast.isError ? "error" : ""}`}>
          <span>{toast.msg}</span>
          <div style={{ display: "flex", gap: 6 }}>
            {toast.openPath && (
              <button
                className="ui-btn"
                onClick={() => invoke("open_path_in_system", { path: toast.openPath })}
              >
                打开
              </button>
            )}
            <button className="ui-btn" onClick={() => setToast(null)}>
              关闭
            </button>
          </div>
        </div>
      )}

      <main className="main-area">
            {homeOpen ? (
              <section className="home-shell" aria-label="文档首页">
                <aside className="home-sidebar">
                  <button type="button" className="home-primary-btn" onClick={handleNewBlankTab}>
                    <Plus size={15} />
                    <span>新建</span>
                  </button>
                  <button type="button" className="home-secondary-btn" onClick={handleOpenJson}>
                    <FolderOpen size={15} />
                    <span>打开</span>
                  </button>

                  <nav className="home-nav" aria-label="首页导航">
                    <button
                      type="button"
                      className={`home-nav-item ${homeSection === "recent" ? "active" : ""}`}
                      onClick={() => setHomeSection("recent")}
                    >
                      <History size={15} />
                      <span>最近</span>
                    </button>
                    <button
                      type="button"
                      className={`home-nav-item ${homeSection === "lark" ? "active" : ""}`}
                      onClick={() => {
                        setHomeSection("lark");
                        if (!larkDriveLoadedOnce && !larkDriveBusy) {
                          void loadLarkDriveFiles(larkFolderStack[larkFolderStack.length - 1]?.token);
                        }
                      }}
                    >
                      <CloudDownload size={15} />
                      <span>飞书文档</span>
                    </button>
                    <button
                      type="button"
                      className={`home-nav-item ${homeSection === "templates" ? "active" : ""}`}
                      onClick={() => setHomeSection("templates")}
                    >
                      <Sparkles size={15} />
                      <span>结构模板</span>
                    </button>
                  </nav>

                  <div className="home-storage-card">
                    <div className="home-storage-title">历史记录持久化</div>
                    <div className="home-storage-desc">
                      已记住 {recentDocs.length} 份文档，随用户目录保存，更新版本不会丢失。
                    </div>
                  </div>
                </aside>

                <div className="home-main">
                  <div className="home-topbar">
                    <div className="home-heading-wrap">
                      <h2 className="home-heading">
                        {homeSection === "recent" ? "最近" : homeSection === "lark" ? "飞书文档" : "结构模板"}
                      </h2>
                      <button
                        type="button"
                        className="icon-btn"
                        title="刷新列表"
                        onClick={() => {
                          if (homeSection === "lark" && larkHomeTab === "cloud") {
                            void loadLarkDriveFiles(larkFolderStack[larkFolderStack.length - 1]?.token);
                          } else {
                            refreshRecentDocs();
                          }
                        }}
                      >
                        <RotateCcw size={14} />
                      </button>
                    </div>
                    <div className="home-search-wrap">
                      <Search size={14} color="#94a3b8" />
                      <input
                        className="home-search-input"
                        placeholder="搜索文档标题或路径..."
                        value={homeSearch}
                        onChange={(e) => setHomeSearch(e.target.value)}
                      />
                    </div>
                    {homeSection === "lark" && (
                      <button
                        type="button"
                        className="ui-btn ui-btn-primary"
                        onClick={() => setLarkImportOpen(true)}
                      >
                        <CloudDownload size={14} /> 从飞书导入
                      </button>
                    )}
                  </div>

                  {homeSection === "templates" ? (
                    <div className="home-template-grid">
                      {structuralTemplates.length === 0 ? (
                        <div className="home-empty">暂无可用结构模板</div>
                      ) : (
                        structuralTemplates.map((tpl) => (
                          <button
                            key={tpl.id}
                            type="button"
                            className="home-template-card"
                            onClick={() => handleApplyStructuralTemplate(tpl.id)}
                          >
                            <div className="home-template-icon">
                              <Sparkles size={18} color="#2563eb" />
                            </div>
                            <div className="home-template-name">{tpl.name}</div>
                            <div className="home-template-desc">{tpl.description}</div>
                          </button>
                        ))
                      )}
                    </div>
                  ) : homeSection === "lark" ? (
                    <>
                      <div className="home-filter-bar">
                        <div className="home-lark-controls">
                          <div className="home-subtabs" role="tablist" aria-label="飞书列表视图">
                            <button
                              type="button"
                              role="tab"
                              aria-selected={larkHomeTab === "cloud"}
                              className={`home-subtab ${larkHomeTab === "cloud" ? "active" : ""}`}
                              onClick={() => {
                                setLarkHomeTab("cloud");
                                if (!larkDriveLoadedOnce && !larkDriveBusy) {
                                  void loadLarkDriveFiles(larkFolderStack[larkFolderStack.length - 1]?.token);
                                }
                              }}
                            >
                              我的云盘
                            </button>
                            <button
                              type="button"
                              role="tab"
                              aria-selected={larkHomeTab === "local"}
                              className={`home-subtab ${larkHomeTab === "local" ? "active" : ""}`}
                              onClick={() => setLarkHomeTab("local")}
                            >
                              已导入本地
                            </button>
                          </div>
                          {larkHomeTab === "cloud" && (
                            <select
                              className="home-filter-select"
                              aria-label="云盘类型筛选"
                              value={larkDriveTypeFilter}
                              onChange={(e) => setLarkDriveTypeFilter(e.target.value as "all" | "docx" | "folder")}
                            >
                              <option value="all">全部类型</option>
                              <option value="docx">云文档 (docx)</option>
                              <option value="folder">文件夹</option>
                            </select>
                          )}
                        </div>
                        <span className="home-filter-meta">
                          {larkHomeTab === "cloud" ? "直连 lark-cli 云盘列表" : "本地已关联飞书的文档"}
                        </span>
                      </div>

                      {larkHomeTab === "cloud" ? (
                        <div className="home-list-scroll">
                          {larkFolderStack.length > 0 && (
                            <div className="home-breadcrumb">
                              <button
                                type="button"
                                className="home-breadcrumb-btn"
                                onClick={() => {
                                  setLarkFolderStack([]);
                                  void loadLarkDriveFiles(undefined);
                                }}
                              >
                                我的云盘
                              </button>
                              {larkFolderStack.map((folder, idx) => (
                                <span key={folder.token} className="home-breadcrumb-seg">
                                  <span>/</span>
                                  <button
                                    type="button"
                                    className="home-breadcrumb-btn"
                                    onClick={() => {
                                      const next = larkFolderStack.slice(0, idx + 1);
                                      setLarkFolderStack(next);
                                      void loadLarkDriveFiles(folder.token);
                                    }}
                                  >
                                    {folder.name}
                                  </button>
                                </span>
                              ))}
                            </div>
                          )}

                          {larkDriveBusy ? (
                            <div className="home-empty">正在通过 lark-cli 拉取飞书云盘文档列表...</div>
                          ) : larkDriveError ? (
                            <div className="home-empty home-error">
                              拉取失败：{larkDriveError}
                            </div>
                          ) : filteredLarkDriveFiles.length === 0 ? (
                            <div className="home-empty">
                              {homeSearch.trim() ? "没有匹配的云盘文档" : "当前目录暂无文档"}
                            </div>
                          ) : (
                            filteredLarkDriveFiles.map((item) => {
                              const importable = item.doc_type === "docx" || item.doc_type === "doc";
                              const isFolder = item.doc_type === "folder";
                              return (
                                <div
                                  key={`${item.doc_type}_${item.token}`}
                                  className="home-row"
                                  onClick={() => handleOpenLarkDriveItem(item)}
                                  title={item.url || item.name}
                                >
                                  <div className="home-row-main">
                                    <span className={`home-doc-badge type-${item.doc_type}`}>
                                      {larkTypeBadgeText(item.doc_type)}
                                    </span>
                                    <div className="home-row-text">
                                      <span className="home-row-title">{item.name}</span>
                                      <span className="home-row-path">{item.url || item.token}</span>
                                    </div>
                                  </div>
                                  <span className="home-row-source">{larkTypeLabel(item.doc_type)}</span>
                                  <span className="home-row-date">{formatUnixSecDate(item.modified_time)}</span>
                                  <div className="home-row-actions home-row-actions-wide" onClick={(e) => e.stopPropagation()}>
                                    {importable && (
                                      <button
                                        type="button"
                                        className="icon-btn"
                                        title="导入到本地编辑"
                                        onClick={() => void handleImportFromLark(item.url)}
                                      >
                                        <CloudDownload size={13} />
                                      </button>
                                    )}
                                    {!isFolder && item.url && (
                                      <>
                                        <button
                                          type="button"
                                          className="icon-btn"
                                          title="复制飞书链接"
                                          onClick={() => {
                                            copyTextToClipboard(item.url)
                                              .then(() => setToast({ msg: "已复制飞书链接" }))
                                              .catch((err) => setToast({ msg: `复制失败: ${String(err)}`, isError: true }));
                                          }}
                                        >
                                          <Copy size={13} />
                                        </button>
                                        <button
                                          type="button"
                                          className="icon-btn"
                                          title="在浏览器打开"
                                          onClick={() => void invoke("open_path_in_system", { path: item.url })}
                                        >
                                          <ExternalLink size={13} />
                                        </button>
                                      </>
                                    )}
                                  </div>
                                </div>
                              );
                            })
                          )}
                        </div>
                      ) : (
                        <div className="home-list-scroll">
                          {homeGroupedDocs.length === 0 ? (
                            <div className="home-empty">
                              {homeSearch.trim() ? "没有匹配的本地飞书文档" : "暂无已导入本地的飞书文档"}
                            </div>
                          ) : (
                            homeGroupedDocs.map((group) => (
                              <div key={group.label} className="home-group">
                                <div className="home-group-title">{group.label}</div>
                                {group.items.map((item) => (
                                  <div
                                    key={item.path}
                                    className="home-row"
                                    onClick={() => void handleOpenRecent(item.path)}
                                    title={item.path}
                                  >
                                    <div className="home-row-main">
                                      <span className="home-doc-badge lark">L</span>
                                      <div className="home-row-text">
                                        <span className="home-row-title">{item.title}</span>
                                        <span className="home-row-path">{item.path}</span>
                                      </div>
                                    </div>
                                    <span className="home-row-source">飞书云文档</span>
                                    <span className="home-row-date">{formatRecentDate(item.opened_at_ms)}</span>
                                    <div className="home-row-actions" onClick={(e) => e.stopPropagation()}>
                                      <button
                                        type="button"
                                        className="icon-btn"
                                        title="复制路径"
                                        onClick={() => handleCopyPath(item.path)}
                                      >
                                        <Copy size={13} />
                                      </button>
                                      <button
                                        type="button"
                                        className="icon-btn"
                                        title="从最近列表移除（不删文件）"
                                        onClick={() => void handleRemoveRecent(item.path)}
                                      >
                                        <Trash2 size={13} />
                                      </button>
                                    </div>
                                  </div>
                                ))}
                              </div>
                            ))
                          )}
                        </div>
                      )}
                    </>
                  ) : (
                    <>
                      <div className="home-filter-bar">
                        {homeSection === "recent" ? (
                          <select
                            className="home-filter-select"
                            aria-label="文档类型筛选"
                            value={homeTypeFilter}
                            onChange={(e) => setHomeTypeFilter(e.target.value as "all" | "local" | "lark")}
                          >
                            <option value="all">全部类型</option>
                            <option value="local">本地 JSON</option>
                            <option value="lark">飞书文档</option>
                          </select>
                        ) : (
                          <span className="home-filter-label">仅显示已关联飞书的本地文档</span>
                        )}
                        <span className="home-filter-meta">名称 / 位置 / 最近打开</span>
                      </div>

                      <div className="home-list-scroll">
                        {homeGroupedDocs.length === 0 ? (
                          <div className="home-empty">
                            {homeSearch.trim() ? "没有匹配的文档记录" : "暂无最近打开文档，点击左上角「新建」或「打开」开始"}
                          </div>
                        ) : (
                          homeGroupedDocs.map((group) => (
                            <div key={group.label} className="home-group">
                              <div className="home-group-title">{group.label}</div>
                              {group.items.map((item) => (
                                <div
                                  key={item.path}
                                  className="home-row"
                                  onClick={() => void handleOpenRecent(item.path)}
                                  title={item.path}
                                >
                                  <div className="home-row-main">
                                    <span className={`home-doc-badge ${item.is_lark ? "lark" : "local"}`}>
                                      {item.is_lark ? "L" : "J"}
                                    </span>
                                    <div className="home-row-text">
                                      <span className="home-row-title">{item.title}</span>
                                      <span className="home-row-path">{item.path}</span>
                                    </div>
                                  </div>
                                  <span className="home-row-source">{item.is_lark ? "飞书云文档" : "我的电脑"}</span>
                                  <span className="home-row-date">{formatRecentDate(item.opened_at_ms)}</span>
                                  <div className="home-row-actions" onClick={(e) => e.stopPropagation()}>
                                    <button
                                      type="button"
                                      className="icon-btn"
                                      title="复制路径"
                                      onClick={() => handleCopyPath(item.path)}
                                    >
                                      <Copy size={13} />
                                    </button>
                                    <button
                                      type="button"
                                      className="icon-btn"
                                      title="从最近列表移除（不删文件）"
                                      onClick={() => void handleRemoveRecent(item.path)}
                                    >
                                      <Trash2 size={13} />
                                    </button>
                                  </div>
                                </div>
                              ))}
                            </div>
                          ))
                        )}
                      </div>
                    </>
                  )}
                </div>
              </section>
            ) : (
            <>
            {sidebarOpen && (
              <aside className="sidebar">
                <div className="sidebar-section">
                  <div className="sidebar-title">文档大纲</div>
                  {outlineItems.length === 0 ? (
                    <div style={{ fontSize: 12, color: "#94a3b8" }}>暂无标题，输入 H1-H3 自动生成</div>
                  ) : (
                    outlineItems.map((item) => (
                      <button
                        key={item.index}
                        className="outline-item"
                        style={{ paddingLeft: 8 + (item.level - 1) * 12 }}
                        onClick={() => scrollToHeading(item.index)}
                      >
                        {item.text}
                      </button>
                    ))
                  )}
                </div>

                <div className="sidebar-section">
                  <div className="sidebar-title">最近打开 ({recentDocs.length})</div>
                  {recentDocs.length === 0 ? (
                    <div style={{ fontSize: 12, color: "#94a3b8" }}>暂无最近打开的文档</div>
                  ) : (
                    <div className="recent-list">
                      {recentDocs.slice(0, 8).map((item) => {
                        const fileName = item.path.split(/[\\/]/).pop() || item.path;
                        const isCurrent =
                          docPath && item.path.toLowerCase() === docPath.toLowerCase();
                        return (
                          <div
                            key={item.path}
                            className={`recent-item ${isCurrent ? "active" : ""}`}
                          >
                            <button
                              type="button"
                              className="recent-item-btn"
                              title={item.path}
                              onClick={() => handleOpenRecent(item.path)}
                            >
                              <div className="recent-title-row">
                                <span className="recent-title">{item.title}</span>
                                {item.is_lark && <span className="recent-lark-tag">飞书</span>}
                              </div>
                              <div className="recent-sub">{fileName}</div>
                            </button>
                            <button
                              type="button"
                              className="recent-remove-btn"
                              title="从最近列表移除"
                              onClick={() => handleRemoveRecent(item.path)}
                            >
                              <X size={11} />
                            </button>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>

                <div className="sidebar-section">
                  <div className="sidebar-title">文档属性</div>
                  <div className="meta-field">
                    <label>作者（逗号分隔）</label>
                    <input
                      className="meta-input"
                      value={(doc.meta.authors ?? []).join(", ")}
                      onChange={(e) =>
                        updateMeta({
                          authors: e.target.value
                            .split(/[,，、]/)
                            .map((s) => s.trim())
                            .filter(Boolean),
                        })
                      }
                    />
                  </div>
                  <div className="meta-field">
                    <label>日期</label>
                    <input
                      className="meta-input"
                      value={doc.meta.date ?? ""}
                      onChange={(e) => updateMeta({ date: e.target.value || null })}
                    />
                  </div>
                  <div className="meta-field">
                    <label>摘要</label>
                    <textarea
                      className="meta-input meta-textarea-summary"
                      rows={6}
                      value={doc.meta.summary ?? ""}
                      onChange={(e) => updateMeta({ summary: e.target.value || null })}
                    />
                  </div>
                </div>
              </aside>
            )}

            <div className="canvas-column">
              <div className="context-bars-layer">
                {editor && inImage && activeImgAttrs && (
                  <div className="image-context-bar">
                    <strong>图片：</strong>
                    {[25, 50, 75, 100].map((wp) => (
                      <button
                        key={wp}
                        className={`table-ctx-btn ${
                          Number(activeImgAttrs.widthPercent) === wp ? "active" : ""
                        }`}
                        onClick={() =>
                          editor.chain().focus().updateAttributes("image", { widthPercent: wp }).run()
                        }
                      >
                        {wp}%
                      </button>
                    ))}
                    <span className="ctx-sep" />
                    {(
                      [
                        ["left", "左"],
                        ["center", "中"],
                        ["right", "右"],
                      ] as const
                    ).map(([al, lbl]) => (
                      <button
                        key={al}
                        className={`table-ctx-btn ${
                          (activeImgAttrs.align || "center") === al ? "active" : ""
                        }`}
                        onClick={() =>
                          editor.chain().focus().updateAttributes("image", { align: al }).run()
                        }
                      >
                        {lbl}
                      </button>
                    ))}
                    <span className="ctx-sep" />
                    <input
                      className="img-caption-input"
                      placeholder="输入图片标注/图注..."
                      value={String(activeImgAttrs.title || "")}
                      onChange={(e) =>
                        editor.chain().updateAttributes("image", { title: e.target.value }).run()
                      }
                    />
                    <button
                      className="table-ctx-btn"
                      title="与右侧新选图片并排显示"
                      onClick={handleMakeSelectedImageSideBySide}
                    >
                      <Columns2 size={12} /> 并排右图
                    </button>
                  </div>
                )}

                {/* 表格上下文工具条 */}
                {editor && inTable && (
                  <div className="table-context-bar">
                    <strong>{inGridLayout ? "并排分栏：" : "表格操作："}</strong>
                    <button className="table-ctx-btn" onClick={() => editor.chain().focus().addRowBefore().run()}>
                      上方插行
                    </button>
                    <button className="table-ctx-btn" onClick={() => editor.chain().focus().addRowAfter().run()}>
                      下方插行
                    </button>
                    <button className="table-ctx-btn" onClick={() => editor.chain().focus().addColumnBefore().run()}>
                      左侧插列
                    </button>
                    <button className="table-ctx-btn" onClick={() => editor.chain().focus().addColumnAfter().run()}>
                      右侧插列
                    </button>
                    <button className="table-ctx-btn" disabled={!editor.can().mergeCells()} onClick={() => editor.chain().focus().mergeCells().run()}>
                      合并单元格
                    </button>
                    <button className="table-ctx-btn" disabled={!editor.can().splitCell()} onClick={() => editor.chain().focus().splitCell().run()}>
                      拆分单元格
                    </button>
                    {!inGridLayout && (
                      <button
                        className="table-ctx-btn"
                        title="清空手动拖拽的列宽"
                        onClick={handleResetTableWidths}
                      >
                        重置等宽
                      </button>
                    )}
                    <button className="table-ctx-btn danger" onClick={() => editor.chain().focus().deleteRow().run()}>
                      删除行
                    </button>
                    <button className="table-ctx-btn danger" onClick={() => editor.chain().focus().deleteColumn().run()}>
                      删除列
                    </button>
                    <button className="table-ctx-btn danger" onClick={() => editor.chain().focus().deleteTable().run()}>
                      {inGridLayout ? "删除分栏" : "删除表格"}
                    </button>
                  </div>
                )}

                {findOpen && (
                  <div className="find-bar">
                    <input
                      className="find-input"
                      placeholder="查找内容..."
                      value={findText}
                      onChange={(e) => setFindText(e.target.value)}
                    />
                    <input
                      className="find-input"
                      placeholder="替换为..."
                      value={replaceText}
                      onChange={(e) => setReplaceText(e.target.value)}
                    />
                    <button className="ui-btn ui-btn-primary" onClick={handleReplaceAll}>
                      全部替换
                    </button>
                    <button className="icon-btn" onClick={() => setFindOpen(false)}>
                      <X size={14} />
                    </button>
                  </div>
                )}
              </div>

            <section className="canvas-scroll">
              <div className="paper-stage" ref={paperStageRef}>
                  <div className="block-id-gutter" aria-label="Block 编号列表">
                    {blockAnchors.map((item) => {
                      const isLocked = lockedBlocks.includes(item.id);
                      return (
                        <div
                          key={`${item.id}_${item.index}`}
                          className={`block-id-pill ${isLocked ? "locked" : ""}`}
                          style={{ top: item.top }}
                        >
                          <button
                            type="button"
                            className="block-id-copy-area"
                            title={`点击复制 Block 编号 (${item.id} / ${item.type})`}
                            onClick={() => handleCopyBlockId(item.id)}
                          >
                            <span className="block-id-text">{item.id}</span>
                            <Copy size={10} style={{ flexShrink: 0 }} />
                          </button>
                          <button
                            type="button"
                            className="block-lock-btn"
                            title="更改格式 / 移动 / 删除此 Block"
                            onClick={(e) => {
                              e.stopPropagation();
                              const rect = e.currentTarget.getBoundingClientRect();
                              setBlockMenu((prev) =>
                                prev?.index === item.index
                                  ? null
                                  : {
                                      index: item.index,
                                      id: item.id,
                                      x: Math.min(rect.right + 8, window.innerWidth - 260),
                                      y: Math.min(rect.top, window.innerHeight - 340),
                                    }
                              );
                            }}
                          >
                            <SlidersHorizontal size={10} />
                          </button>
                          <button
                            type="button"
                            className="block-lock-btn"
                            title={
                              isLocked
                                ? "已锁定：Agent 不可修改此块（点击解锁）"
                                : "点击锁定此块，防止 Agent 覆盖"
                            }
                            onClick={() => handleToggleLockBlock(item.id)}
                          >
                            {isLocked ? <Lock size={10} /> : <Unlock size={10} />}
                          </button>
                          <button
                            type="button"
                            className="block-lock-btn danger"
                            title="删除此 Block"
                            onClick={() => handleDeleteBlock(item.index)}
                          >
                            <Trash2 size={10} />
                          </button>
                        </div>
                      );
                    })}
                  </div>
                <div
                  ref={paperRef}
                  className={`a4-paper ${firstLineIndent ? "first-indent" : ""} ${
                    headingAutoNumber ? "auto-number" : ""
                  }`}
                  style={{
                    zoom: zoomPercent / 100,
                    padding:
                      pageMargins === "narrow"
                        ? "34px 40px 42px 40px"
                        : pageMargins === "wide"
                          ? "62px 86px 68px 86px"
                          : "52px 68px 60px 68px",
                    lineHeight,
                  }}
                >
                {coverDataUri && (
                  <div className="paper-cover-wrap">
                    <img src={coverDataUri} alt="文档封面" className="paper-cover-img" />
                  </div>
                )}
                {pageHeader && <div className="paper-header-preview">{pageHeader}</div>}
                <input
                  className="doc-title-input"
                  placeholder="输入文档标题..."
                  value={doc.meta.title}
                  onChange={(e) => updateMeta({ title: e.target.value })}
                />
                <input
                  className="doc-subtitle-input"
                  placeholder="输入副标题（可选）..."
                  value={doc.meta.subtitle ?? ""}
                  onChange={(e) => updateMeta({ subtitle: e.target.value || null })}
                />

                <div
                  className={`tiptap-wrap ${painterState ? "format-painter-active" : ""}`}
                  onClick={activateAnnotationMark}
                  onMouseUp={() => {
                    if (painterStateRef.current) applyFormatPainter();
                  }}
                  onKeyUp={(e) => {
                    if (
                      painterStateRef.current &&
                      editor &&
                      (e.shiftKey || ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(e.key)) &&
                      editor.state.selection.to > editor.state.selection.from
                    ) {
                      applyFormatPainter();
                    }
                  }}
                >
                  <EditorContent editor={editor} />
                </div>

                {mermaidSvgs.length > 0 && (
                  <div className="mermaid-gallery">
                    {mermaidSvgs.map((item, idx) => (
                      <div key={item.id} className="mermaid-card">
                        <div className="mermaid-card-title">Mermaid 实时图表预览 #{idx + 1}</div>
                        <div
                          className="mermaid-svg-box"
                          dangerouslySetInnerHTML={{ __html: item.svg }}
                        />
                      </div>
                    ))}
                  </div>
                )}
                {pageFooter && <div className="paper-footer-preview">{pageFooter}</div>}
              </div>
              <aside ref={annotationsRailRef} className="annotations-margin-rail annotations-pane" aria-label="批注">
                <div className="annotations-toolbar">
                  <div className="annotations-heading">
                    <strong>批注</strong>
                    {openAnnotationCount > 0 && <button className="annotation-copy-btn" onClick={copyAnnotations}><Copy size={13} />复制批注</button>}
                  </div>
                  <div className="annotation-filters" aria-label="批注状态">
                    <button className={annotationFilter === "open" ? "active" : ""} aria-pressed={annotationFilter === "open"} onClick={() => setAnnotationFilter("open")}>待处理{openAnnotationCount > 0 && <span> {openAnnotationCount}</span>}</button>
                    <button className={annotationFilter === "resolved" ? "active" : ""} aria-pressed={annotationFilter === "resolved"} onClick={() => setAnnotationFilter("resolved")}>已解决{resolvedAnnotationCount > 0 && <span> {resolvedAnnotationCount}</span>}</button>
                  </div>
                </div>
                <div ref={annotationLayerRef} className={`annotations-cards-layer ${annotationLayout ? "anchored" : ""}`}
                  style={annotationLayout ? { minHeight: annotationLayout.minHeight } : undefined}>
                  {annotations.filter((annotation) => annotation.status === annotationFilter).length === 0 ? (
                    <div className="annotations-empty">选中正文即可添加批注</div>
                  ) : annotations.filter((annotation) => annotation.status === annotationFilter).map((annotation) => (
                    <article key={annotation.id} ref={(element) => {
                      if (element) annotationCardRefs.current.set(annotation.id, element);
                      else annotationCardRefs.current.delete(annotation.id);
                    }}
                      className={`annotation-card ${activeAnnotationId === annotation.id ? "active" : ""}`}
                      style={annotationLayout && annotationLayout.positions[annotation.id] !== undefined ? { top: annotationLayout.positions[annotation.id] } : undefined}
                      tabIndex={0}
                      onClick={(event) => {
                        if (!(event.target instanceof Element) || !event.target.closest("button")) locateAnnotation(annotation);
                      }}
                      onKeyDown={(event) => {
                        if (event.target === event.currentTarget && (event.key === "Enter" || event.key === " ")) {
                          event.preventDefault();
                          locateAnnotation(annotation);
                        }
                      }}>
                      <blockquote className="annotation-quote">{annotation.quote}</blockquote>
                      <div className="annotation-comment">{annotation.comment}</div>
                      {annotation.status === "resolved" && annotation.resolution && <div className="annotation-resolution">{annotation.resolution}</div>}
                      <div className="annotation-actions">
                        <button onClick={() => locateAnnotation(annotation)}>定位</button>
                        <button onClick={() => changeAnnotations((items) => items.map((item) => item.id === annotation.id ? {
                          ...item, status: item.status === "open" ? "resolved" : "open", updated_at_ms: Date.now(),
                        } : item))}>{annotation.status === "open" ? "已解决" : "重开"}</button>
                        <button className="danger" onClick={() => {
                          changeAnnotations((items) => items.filter((item) => item.id !== annotation.id));
                          if (activeAnnotationId === annotation.id) setActiveAnnotationId(null);
                        }}>删除</button>
                      </div>
                    </article>
                  ))}
                </div>
              </aside>
              </div>
            </section>
            </div>

        {rightPanel && (
          <>
            <div
              className={`preview-resizer ${resizingPreview ? "dragging" : ""}`}
              role="separator"
              aria-orientation="vertical"
              aria-label={rightPanel === "preview" ? "调整预览窗格宽度" : "调整右侧面板宽度"}
              onMouseDown={handleStartPreviewResize}
            />
            <aside className={`right-dock ${rightPanel === "preview" ? "preview-pane" : ""}`} style={{ width: previewWidth }}>
              <div className="right-dock-header">
                <div className="right-dock-tabs" role="tablist" aria-label="右侧面板">
                  {([ ["preview", "预览"], ["history", "版本"] ] as const).map(([panel, label]) => (
                    <button
                      key={panel}
                      role="tab"
                      aria-selected={rightPanel === panel}
                      className={`right-dock-tab ${rightPanel === panel ? "active" : ""}`}
                      onClick={() => { setRightPanel(panel); if (panel === "history") refreshHistory(); }}
                    >{label}</button>
                  ))}
                </div>
                <button className="icon-btn" aria-label="关闭右侧面板" onClick={() => setRightPanel(null)}><X size={14} /></button>
              </div>
              {rightPanel === "preview" && (
                <iframe className="preview-pane-iframe" title="export-preview" srcDoc={previewHtml}
                  style={resizingPreview ? { pointerEvents: "none" } : undefined} />
              )}
              {rightPanel === "history" && (
              <div className="history-drawer">
                <div className="history-tabs">
                  <button
                    className={`history-tab-btn ${historyTab === "local" ? "active" : ""}`}
                    onClick={() => setHistoryTab("local")}
                  >
                    本地 Diff ({historyList.length}/30)
                  </button>
                  <button
                    className={`history-tab-btn ${historyTab === "lark" ? "active" : ""}`}
                    onClick={() => {
                      setHistoryTab("lark");
                      handleLoadLarkHistory();
                    }}
                  >
                    飞书云端历史
                  </button>
                </div>
                {historyTab === "local" &&
                  historyList.map((snap) => {
                    const isExpanded = expandedDiffRev === snap.rev;
                    const diff = diffMap[snap.rev];
                    const timeStr = new Date(snap.timestamp_ms).toLocaleTimeString([], {
                      hour: "2-digit",
                      minute: "2-digit",
                      second: "2-digit",
                    });
                    return (
                      <div key={`${snap.rev}_${snap.timestamp_ms}`} className="history-item">
                        <div className="history-meta">
                          <span className="history-rev-tag">rev {snap.rev}</span>
                          <span>
                            {snap.source} / {timeStr}
                          </span>
                        </div>
                        <div style={{ fontSize: 12, fontWeight: 600, color: "#1e293b" }}>
                          {snap.title || "无标题"}
                        </div>
                        <div className="diff-badges">
                          {snap.added_count > 0 && (
                            <span className="diff-badge add">+{snap.added_count}</span>
                          )}
                          {snap.modified_count > 0 && (
                            <span className="diff-badge mod">~{snap.modified_count}</span>
                          )}
                          {snap.removed_count > 0 && (
                            <span className="diff-badge del">-{snap.removed_count}</span>
                          )}
                          {snap.added_count === 0 &&
                            snap.modified_count === 0 &&
                            snap.removed_count === 0 && (
                              <span className="diff-badge neutral">{snap.diff_summary}</span>
                            )}
                        </div>
                        <div className="history-meta" style={{ marginTop: 2 }}>
                          <span>{snap.block_count} 块</span>
                          <div style={{ display: "flex", gap: 6 }}>
                            <button
                              className="ui-btn"
                              style={{ padding: "2px 7px", fontSize: 11 }}
                              onClick={() => handleToggleDiff(snap.rev)}
                            >
                              {isExpanded ? "收起 Diff" : "查看 Diff"}
                            </button>
                            <button
                              className="ui-btn"
                              style={{ padding: "2px 7px", fontSize: 11 }}
                              onClick={() => handleRestoreHistory(snap.rev)}
                            >
                              <RotateCcw size={11} /> 恢复
                            </button>
                          </div>
                        </div>
                        {isExpanded && diff && (
                          <div className="diff-panel">
                            {diff.items.length === 0 ? (
                              <div style={{ fontSize: 11, color: "#64748b", padding: "4px 0" }}>
                                {diff.from_rev == null ? "初始基线版本" : "与上一版本无内容差异"}
                              </div>
                            ) : (
                              diff.items.map((item, idx) => (
                                <div key={`${item.block_id}_${idx}`} className="diff-card">
                                  <div className="diff-card-head">
                                    <span>{item.label}</span>
                                    <span style={{ color: "#94a3b8" }}>{item.block_id}</span>
                                  </div>
                                  {item.before !== undefined && item.before !== null && (
                                    <div className="diff-line-del">- {item.before || "(空)"}</div>
                                  )}
                                  {item.after !== undefined && item.after !== null && (
                                    <div className="diff-line-add">+ {item.after || "(空)"}</div>
                                  )}
                                </div>
                              ))
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })}
                {historyTab === "lark" && (
                  <div style={{ padding: 12, display: "flex", flexDirection: "column", gap: 8 }}>
                    {!larkUrl ? (
                      <div style={{ fontSize: 12, color: "#64748b" }}>
                        当前文档尚未绑定飞书云文档。点击右上角「创建副本」或从飞书导入后，即可查看云端历史版本并回滚。
                      </div>
                    ) : larkHistoryBusy ? (
                      <div style={{ fontSize: 12, color: "#64748b" }}>正在拉取飞书云端历史...</div>
                    ) : larkHistory.length === 0 ? (
                      <div style={{ fontSize: 12, color: "#64748b" }}>
                        暂无云端历史版本记录
                        <button
                          className="ui-btn"
                          style={{ marginLeft: 8, padding: "2px 8px", fontSize: 11 }}
                          onClick={handleLoadLarkHistory}
                        >
                          刷新
                        </button>
                      </div>
                    ) : (
                      larkHistory.map((h) => (
                        <div key={h.history_version_id} className="history-item">
                          <div className="history-meta">
                            <span className="history-rev-tag">rev {h.revision_id}</span>
                            <span>{h.edit_time}</span>
                          </div>
                          <div style={{ fontSize: 12, fontWeight: 600, color: "#1e293b" }}>
                            {h.name || `版本 #${h.history_version_id}`}
                          </div>
                          {h.description && (
                            <div style={{ fontSize: 11, color: "#64748b" }}>{h.description}</div>
                          )}
                          <div className="history-meta">
                            <span>id: {h.history_version_id}</span>
                            <button
                              className="ui-btn"
                              style={{ padding: "2px 8px", fontSize: 11 }}
                              onClick={() => handleRevertLarkHistory(h.history_version_id)}
                            >
                              <RotateCcw size={11} /> 回滚并同步本地
                            </button>
                          </div>
                        </div>
                      ))
                    )}
                  </div>
                )}
              </div>
              )}
            </aside>
          </>
        )}
            </>
            )}
      </main>

      {annotationSelection && !annotationDraft && (
        <button className="annotation-bubble" style={{ top: annotationSelection.top, left: annotationSelection.left }}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => { setAnnotationDraft(annotationSelection); setAnnotationComment(""); }}>
          批注
        </button>
      )}
      {annotationDraft && (
        <div className="annotation-popover" role="dialog" aria-label="添加批注" style={{
          top: Math.max(8, Math.min(window.innerHeight - 220, annotationDraft.top + 34)),
          left: Math.max(8, Math.min(window.innerWidth - 300, annotationDraft.left)),
        }}>
          <blockquote className="annotation-quote">{annotationDraft.quote}</blockquote>
          <textarea autoFocus placeholder="写给 Agent 的修改意见" value={annotationComment}
            onChange={(event) => setAnnotationComment(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                createAnnotation();
              } else if (event.key === "Escape") {
                event.stopPropagation();
                setAnnotationDraft(null);
                setAnnotationSelection(null);
              }
            }} />
          <div className="annotation-popover-actions">
            <button className="ui-btn" onClick={() => { setAnnotationDraft(null); setAnnotationSelection(null); }}>取消</button>
            <button className="ui-btn ui-btn-primary" disabled={!annotationComment.trim()} onClick={createAnnotation}>添加</button>
          </div>
        </div>
      )}

      {pendingPairings.length > 0 && (
        <section className="agent-pair-card" role="dialog" aria-label="Agent 连接请求" aria-live="polite">
          <div className="agent-card-heading">Agent 连接请求</div>
          <div className="agent-pair-name">{pendingPairings[0].client_name}</div>
          <div className="agent-pair-actions">
            <button type="button" className="agent-primary" autoFocus disabled={pairingBusy} onClick={() => void decideAgentPairing(pendingPairings[0].pair_id, "trust")}>信任并记住（永久）</button>
            <button type="button" disabled={pairingBusy} onClick={() => void decideAgentPairing(pendingPairings[0].pair_id, "allow_once")}>仅本次允许</button>
            <button type="button" disabled={pairingBusy} onClick={() => void decideAgentPairing(pendingPairings[0].pair_id, "deny")}>拒绝</button>
          </div>
        </section>
      )}

      {agentManagerOpen && agentApi && (
        <section className="agent-manager" role="dialog" aria-label="Agent 连接管理">
          <div className="agent-manager-heading">
            <strong>Agent 连接</strong>
            <button type="button" className="icon-btn" aria-label="关闭 Agent 管理" onClick={() => setAgentManagerOpen(false)}><X size={14} /></button>
          </div>
          <button type="button" className="agent-copy" onClick={() => void handleCopyPermanentAgentConfig()}>复制永久 Agent 连接配置</button>
          <div className="agent-list-heading">已授权 Agent</div>
          {trustedAgents.length === 0 ? <div className="agent-empty">暂无已授权 Agent</div> : (
            <ul className="agent-list">
              {trustedAgents.map((agent) => (
                <li key={agent.id}>
                  <div className="agent-list-name"><strong>{agent.client_name}</strong><span>{agent.remembered ? "已信任" : "本次"}</span></div>
                  <button type="button" disabled={revokingAgentId !== null} aria-label={`撤销 ${agent.client_name}`} onClick={() => void revokeAgent(agent.id)}>撤销</button>
                </li>
              ))}
            </ul>
          )}
        </section>
      )}

      <footer className="statusbar">
        <div className="statusbar-group">
          <span>字数 {docStats.chars}</span>
          {selectionChars > 0 && <span>已选 {selectionChars}</span>}
          {agentApi && <button className="statusbar-toggle-btn" title="复制永久 Agent 连接配置（重启不失效，可在「管理 Agent」中撤销）" onClick={() => void handleCopyPermanentAgentConfig()}>Agent 配置</button>}
          {agentApi && <button type="button" className={`statusbar-toggle-btn ${agentManagerOpen ? "active" : ""}`} onClick={() => {
            setAgentManagerOpen((open) => !open);
            void refreshAgentState().catch(() => {});
          }}>管理 Agent</button>}
        </div>
        <div className="statusbar-group">
        <button type="button" aria-label="批注" className="statusbar-toggle-btn"
          onClick={() => {
            if (openAnnotationCount > 0) setAnnotationFilter("open");
            annotationsRailRef.current?.scrollIntoView?.({ behavior: "smooth", block: "nearest", inline: "nearest" });
          }}>
          <span>批注</span>{openAnnotationCount > 0 && <span className="annotation-count">{openAnnotationCount}</span>}
        </button>
        <button
          type="button"
          className={`statusbar-toggle-btn ${previewOpen ? "active" : ""}`}
          title="显示或隐藏右侧预览窗格 (Alt+P)"
          onClick={() => setRightPanel((panel) => panel === "preview" ? null : "preview")}
        >
          <Eye size={13} />
          <span>预览窗格</span>
        </button>
        </div>
      </footer>

      {larkImportOpen && (
        <div className="modal-backdrop" onClick={() => !larkImportBusy && setLarkImportOpen(false)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <span>从飞书导入或搜索云文档</span>
              <button
                className="icon-btn"
                disabled={larkImportBusy}
                onClick={() => setLarkImportOpen(false)}
              >
                <X size={14} />
              </button>
            </div>
            <p className="modal-desc">
              粘贴飞书云文档链接（/docx/、/wiki/）或直接搜索你的飞书云文档一键导入编辑。
            </p>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="meta-input"
                autoFocus
                placeholder="https://xxx.feishu.cn/docx/..."
                value={larkImportUrl}
                onChange={(e) => setLarkImportUrl(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !larkImportBusy) {
                    handleImportFromLark();
                  }
                }}
              />
              <button
                className="ui-btn ui-btn-primary"
                style={{ flexShrink: 0 }}
                disabled={larkImportBusy}
                onClick={() => handleImportFromLark()}
              >
                {larkImportBusy ? "导入中..." : "导入"}
              </button>
            </div>
            {larkProgress && (
              <div className="import-progress-box">
                <div className="import-progress-head">
                  <span>{larkProgress.stage}</span>
                  <span>{larkProgress.percent}%</span>
                </div>
                <div className="import-progress-track">
                  <div
                    className="import-progress-fill"
                    style={{ width: `${larkProgress.percent}%` }}
                  />
                </div>
                <div className="import-progress-detail">{larkProgress.detail}</div>
              </div>
            )}
            <div className="dropdown-divider" />
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="meta-input"
                placeholder="搜索飞书云文档关键词..."
                value={larkSearchQuery}
                onChange={(e) => setLarkSearchQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !larkSearchBusy) {
                    handleSearchLarkDocs();
                  }
                }}
              />
              <button
                className="ui-btn"
                style={{ flexShrink: 0 }}
                disabled={larkSearchBusy}
                onClick={handleSearchLarkDocs}
              >
                <Search size={13} /> {larkSearchBusy ? "搜索中..." : "搜索"}
              </button>
            </div>
            {larkSearchResults.length > 0 && (
              <div className="lark-search-list">
                {larkSearchResults.map((item) => (
                  <button
                    key={item.doc_token || item.url}
                    className="lark-search-item"
                    disabled={larkImportBusy}
                    onClick={() => handleImportFromLark(item.url || item.doc_token)}
                  >
                    <span className="lark-search-title">{item.title}</span>
                    <span className="lark-search-meta">{item.doc_type}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        </div>
      )}

      {mdPasteOpen && (
        <div className="modal-backdrop" onClick={() => setMdPasteOpen(false)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <span>粘贴 Markdown 转为结构化文档块</span>
              <button className="icon-btn" onClick={() => setMdPasteOpen(false)}>
                <X size={14} />
              </button>
            </div>
            <textarea
              className="meta-input"
              rows={8}
              autoFocus
              placeholder="# 标题&#10;- 列表项&#10;- [x] 任务项&#10;```rust&#10;fn main() {}&#10;```"
              value={mdPasteText}
              onChange={(e) => setMdPasteText(e.target.value)}
            />
            <div className="modal-actions">
              <button className="ui-btn" onClick={() => setMdPasteOpen(false)}>
                取消
              </button>
              <button className="ui-btn ui-btn-primary" onClick={handleInsertMarkdown}>
                解析并插入
              </button>
            </div>
          </div>
        </div>
      )}

      {blockMenu && (
        <div className="block-menu-backdrop" onClick={() => setBlockMenu(null)}>
          <div
            className="block-action-menu"
            style={{ left: blockMenu.x, top: blockMenu.y }}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="block-menu-title">
              <span>Block {blockMenu.id}</span>
              <div style={{ display: "flex", gap: 4 }}>
                <button
                  className="icon-btn"
                  title="上移一段"
                  disabled={blockMenu.index === 0}
                  onClick={() => handleMoveBlock(blockMenu.index, -1)}
                >
                  <ArrowUp size={12} />
                </button>
                <button
                  className="icon-btn"
                  title="下移一段"
                  disabled={blockMenu.index >= doc.blocks.length - 1}
                  onClick={() => handleMoveBlock(blockMenu.index, 1)}
                >
                  <ArrowDown size={12} />
                </button>
              </div>
            </div>
            <div className="block-menu-subtitle">转换格式</div>
            <div className="block-menu-grid">
              {[
                ["paragraph", "正文段落"],
                ["h1", "标题 H1"],
                ["h2", "标题 H2"],
                ["h3", "标题 H3"],
                ["ul", "无序列表"],
                ["ol", "有序列表"],
                ["task", "任务清单"],
                ["quote", "引用块"],
                ["callout_info", "信息提示框"],
                ["callout_tip", "成功提示框"],
                ["callout_warning", "警告提示框"],
                ["code", "代码块"],
                ["mermaid", "Mermaid 图"],
                ["latex", "LaTeX 公式"],
                ["divider", "分割线"],
              ].map(([key, label]) => (
                <button
                  key={key}
                  className="block-menu-btn"
                  onClick={() => handleTransformBlock(blockMenu.index, key)}
                >
                  {label}
                </button>
              ))}
            </div>
            <div className="dropdown-divider" />
            <button
              className="block-menu-btn danger"
              style={{ width: "100%", justifyContent: "center" }}
              onClick={() => handleDeleteBlock(blockMenu.index)}
            >
              <Trash2 size={12} /> 删除此 Block
            </button>
          </div>
        </div>
      )}

      {larkSyncProgress && (
        <div className="sync-progress-floating">
          <div className="import-progress-head">
            <span>{larkSyncProgress.stage}</span>
            <span>{larkSyncProgress.percent}%</span>
          </div>
          <div className="import-progress-track">
            <div
              className="import-progress-fill"
              style={{ width: `${larkSyncProgress.percent}%` }}
            />
          </div>
          <div className="import-progress-detail">{larkSyncProgress.detail}</div>
        </div>
      )}
    </div>
  );
}
