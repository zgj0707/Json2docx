import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Extension, Node, NodeViewWrapper, ReactNodeViewRenderer, type NodeViewProps } from "@tiptap/react";
import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import { Plugin, PluginKey } from "@tiptap/pm/state";
import { Decoration, DecorationSet } from "@tiptap/pm/view";
import StarterKit from "@tiptap/starter-kit";
import Image from "@tiptap/extension-image";
import { Table, TableCell, TableHeader } from "@tiptap/extension-table";
import type { DocAnnotation } from "./types";

export const ANNOTATION_PLUGIN_KEY = new PluginKey("docAnnotations");

interface TextPositions {
  text: string;
  starts: number[];
  ends: number[];
}

// Keep ProseMirror positions for every UTF-16 code unit, including text split by marks.
function textPositions(node: ProseMirrorNode, contentStart: number): TextPositions {
  let text = "";
  const starts: number[] = [];
  const ends: number[] = [];
  let previousEnd: number | null = null;
  node.descendants((child, offset) => {
    if (!child.isText || !child.text) return;
    const start = contentStart + offset;
    if (previousEnd !== null && start > previousEnd) {
      text += "\n";
      starts.push(previousEnd);
      ends.push(start);
    }
    text += child.text;
    for (let index = 0; index < child.text.length; index += 1) {
      starts.push(start + index);
      ends.push(start + index + 1);
    }
    previousEnd = start + child.text.length;
  });
  return { text, starts, ends };
}

export function findAnnotationBlock(doc: ProseMirrorNode, blockId: string): { node: ProseMirrorNode; pos: number } | null {
  let found: { node: ProseMirrorNode; pos: number } | null = null;
  doc.descendants((node, pos) => {
    if (!found && node.attrs.blockId === blockId) found = { node, pos };
    return !found;
  });
  return found;
}

function matchAnnotation(positions: TextPositions, annotation: DocAnnotation): { from: number; to: number } | null {
  const { text, starts, ends } = positions;
  const quote = annotation.quote;
  if (!quote) return null;
  let bestIndex = -1;
  let bestScore = -1;
  for (let index = text.indexOf(quote); index !== -1; index = text.indexOf(quote, index + 1)) {
    const before = text.slice(0, index);
    const after = text.slice(index + quote.length);
    const score = Number(Boolean(annotation.prefix) && before.endsWith(annotation.prefix!)) +
      Number(Boolean(annotation.suffix) && after.startsWith(annotation.suffix!));
    if (score > bestScore) {
      bestIndex = index;
      bestScore = score;
    }
  }
  if (bestIndex < 0) return null;
  const from = starts[bestIndex];
  const to = ends[bestIndex + quote.length - 1];
  return from !== undefined && to !== undefined && from < to ? { from, to } : null;
}

export function findAnnotationRange(doc: ProseMirrorNode, annotation: DocAnnotation): { from: number; to: number } | null {
  if (!annotation.quote) return null;
  const block = findAnnotationBlock(doc, annotation.block_id);
  return (block && matchAnnotation(textPositions(block.node, block.pos + 1), annotation)) ||
    matchAnnotation(textPositions(doc, 0), annotation);
}

export const AnnotationHighlight = Extension.create<{
  getAnnotations: () => DocAnnotation[];
  getActiveId: () => string | null;
}>({
  name: "annotationHighlight",
  addOptions() {
    return { getAnnotations: () => [], getActiveId: () => null };
  },
  addProseMirrorPlugins() {
    const { getAnnotations, getActiveId } = this.options;
    const decorations = (doc: ProseMirrorNode) => {
      const activeId = getActiveId();
      const marks = getAnnotations().flatMap((annotation) => {
        const range = findAnnotationRange(doc, annotation);
        if (!range) return [];
        const cls = ["doc-annotation-mark", annotation.status === "resolved" && "resolved", annotation.id === activeId && "active"].filter(Boolean).join(" ");
        return [Decoration.inline(range.from, range.to, { class: cls, "data-annotation-id": annotation.id })];
      });
      return DecorationSet.create(doc, marks);
    };
    return [new Plugin({
      key: ANNOTATION_PLUGIN_KEY,
      state: {
        init: (_, state) => decorations(state.doc),
        apply: (transaction, previous) => transaction.docChanged || transaction.getMeta(ANNOTATION_PLUGIN_KEY)
          ? decorations(transaction.doc)
          : previous,
      },
      props: { decorations: (state) => ANNOTATION_PLUGIN_KEY.getState(state) },
    })];
  },
});

const resolvedImageCache = new Map<string, string>();

export function clearImageCache(): void {
  resolvedImageCache.clear();
}

function isDirectImageSrc(src: string): boolean {
  return (
    src.startsWith("data:") ||
    src.startsWith("http://") ||
    src.startsWith("https://") ||
    src.startsWith("blob:")
  );
}

function ImageNodeView({ node, selected, extension }: NodeViewProps) {
  const src = String(node.attrs.src ?? "").trim();
  const alt = String(node.attrs.alt ?? "");
  const title = String(node.attrs.title ?? "");
  const widthPercent = node.attrs.widthPercent ? Number(node.attrs.widthPercent) : null;
  const align = String(node.attrs.align || "center");
  const getBasePath = (extension.options as { getBasePath?: () => string }).getBasePath;
  const basePath = getBasePath ? getBasePath() : "";

  const [resolvedSrc, setResolvedSrc] = useState<string>(() => {
    if (!src || isDirectImageSrc(src)) return src;
    return resolvedImageCache.get(`${basePath}::${src}`) ?? "";
  });
  const [loadFailed, setLoadFailed] = useState<boolean>(false);

  useEffect(() => {
    if (!src) {
      setResolvedSrc("");
      setLoadFailed(false);
      return;
    }
    if (isDirectImageSrc(src)) {
      setResolvedSrc(src);
      setLoadFailed(false);
      return;
    }
    const cacheKey = `${basePath}::${src}`;
    const cached = resolvedImageCache.get(cacheKey);
    if (cached) {
      setResolvedSrc(cached);
      setLoadFailed(false);
      return;
    }
    let cancelled = false;
    setLoadFailed(false);
    invoke<string>("read_local_image_data_uri", { path: src, basePath: basePath || null })
      .then((uri) => {
        if (cancelled) return;
        if (typeof uri === "string" && uri.length > 0) {
          resolvedImageCache.set(cacheKey, uri);
          setResolvedSrc(uri);
        } else {
          setLoadFailed(true);
        }
      })
      .catch(() => {
        if (!cancelled) setLoadFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [src, basePath]);

  return (
    <NodeViewWrapper
      as="figure"
      className={`editor-figure align-${align}${selected ? " ProseMirror-selectednode" : ""}`}
      data-align={align}
      data-drag-handle=""
    >
      {resolvedSrc && !loadFailed ? (
        <img
          src={resolvedSrc}
          alt={alt}
          title={title}
          style={widthPercent ? { width: `${widthPercent}%` } : undefined}
          onError={() => setLoadFailed(true)}
        />
      ) : (
        <div
          className="editor-figure-placeholder"
          style={widthPercent ? { width: `${widthPercent}%` } : undefined}
        >
          {loadFailed ? `图片加载失败: ${src}` : `正在加载图片: ${src}`}
        </div>
      )}
      {title && <figcaption className="editor-figcaption">{title}</figcaption>}
    </NodeViewWrapper>
  );
}

export const CustomImage = Image.extend<{ getBasePath: () => string }>({
  addOptions() {
    return {
      ...this.parent?.(),
      getBasePath: () => "",
    };
  },
  addAttributes() {
    return {
      ...this.parent?.(),
      widthPercent: {
        default: null,
        parseHTML: (el: HTMLElement) => {
          const w = el.getAttribute("data-width-percent");
          return w ? Number(w) : null;
        },
        renderHTML: (attrs: Record<string, unknown>) =>
          attrs.widthPercent
            ? {
                "data-width-percent": String(attrs.widthPercent),
                style: `width: ${attrs.widthPercent}%;`,
              }
            : {},
      },
      align: {
        default: "center",
        parseHTML: (el: HTMLElement) => el.getAttribute("data-align") || "center",
        renderHTML: (attrs: Record<string, unknown>) => ({
          "data-align": String(attrs.align || "center"),
        }),
      },
    };
  },
  addNodeView() {
    return ReactNodeViewRenderer(ImageNodeView);
  },
});

interface TocHeadingItem {
  pos: number;
  level: number;
  text: string;
}

function collectEditorHeadings(editor: NodeViewProps["editor"], maxDepth: number): TocHeadingItem[] {
  const items: TocHeadingItem[] = [];
  editor.state.doc.descendants((child, pos) => {
    if (child.type.name === "heading") {
      const level = Number(child.attrs.level ?? 1);
      if (level <= maxDepth) {
        items.push({
          pos,
          level,
          text: child.textContent.trim() || "(无标题)",
        });
      }
    }
  });
  return items;
}

function TocNodeView({ node, editor, selected }: NodeViewProps) {
  const title = String(node.attrs.title || "目录");
  const maxDepth = Math.min(6, Math.max(1, Number(node.attrs.maxDepth ?? 3)));
  const [headings, setHeadings] = useState<TocHeadingItem[]>(() =>
    collectEditorHeadings(editor, maxDepth)
  );

  useEffect(() => {
    const refresh = () => setHeadings(collectEditorHeadings(editor, maxDepth));
    refresh();
    editor.on("update", refresh);
    return () => {
      editor.off("update", refresh);
    };
  }, [editor, maxDepth]);

  const jumpToHeading = (pos: number) => {
    editor.chain().focus().setTextSelection(pos + 1).run();
    const dom = editor.view.nodeDOM(pos);
    if (dom instanceof HTMLElement && typeof dom.scrollIntoView === "function") {
      dom.scrollIntoView({ behavior: "smooth", block: "center" });
    }
  };

  return (
    <NodeViewWrapper
      as="nav"
      className={`editor-toc${selected ? " ProseMirror-selectednode" : ""}`}
      contentEditable={false}
    >
      <div className="editor-toc-title">{title}</div>
      {headings.length === 0 ? (
        <div className="editor-toc-empty">暂无标题，添加 H1–H{maxDepth} 后自动生成目录</div>
      ) : (
        <ul className="editor-toc-list">
          {headings.map((item, idx) => (
            <li
              key={`${item.pos}_${idx}`}
              style={{ paddingLeft: `${Math.max(0, item.level - 1) * 16}px` }}
            >
              <button
                type="button"
                className="editor-toc-link"
                onClick={() => jumpToHeading(item.pos)}
              >
                {item.text}
              </button>
            </li>
          ))}
        </ul>
      )}
    </NodeViewWrapper>
  );
}

export const TocBlock = Node.create({
  name: "tocBlock",
  group: "block",
  atom: true,
  selectable: true,
  draggable: true,
  addAttributes() {
    return {
      title: {
        default: "目录",
        parseHTML: (el: HTMLElement) => el.getAttribute("data-toc-title") || "目录",
        renderHTML: (attrs: Record<string, unknown>) => ({
          "data-toc-title": String(attrs.title || "目录"),
        }),
      },
      maxDepth: {
        default: 3,
        parseHTML: (el: HTMLElement) => Number(el.getAttribute("data-max-depth") || 3),
        renderHTML: (attrs: Record<string, unknown>) => ({
          "data-max-depth": String(attrs.maxDepth ?? 3),
        }),
      },
    };
  },
  parseHTML() {
    return [{ tag: 'nav[data-type="toc-block"]' }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["nav", { ...HTMLAttributes, "data-type": "toc-block" }, 0];
  },
  addNodeView() {
    return ReactNodeViewRenderer(TocNodeView);
  },
});

export const CustomTable = Table.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      layout: {
        default: "table",
        parseHTML: (el: HTMLElement) => el.getAttribute("data-layout") || "table",
        renderHTML: (attrs: Record<string, unknown>) =>
          attrs.layout === "grid" ? { "data-layout": "grid" } : {},
      },
      caption: {
        default: null,
        parseHTML: (el: HTMLElement) => el.getAttribute("data-caption") || null,
        renderHTML: (attrs: Record<string, unknown>) =>
          attrs.caption ? { "data-caption": String(attrs.caption) } : {},
      },
    };
  },
});

export const CustomTableHeader = TableHeader.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      cellAlign: {
        default: null,
        parseHTML: (el: HTMLElement) => el.style.textAlign || null,
        renderHTML: (attrs: Record<string, unknown>) =>
          attrs.cellAlign ? { style: `text-align: ${attrs.cellAlign};` } : {},
      },
    };
  },
});

export const CustomTableCell = TableCell.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      cellAlign: {
        default: null,
        parseHTML: (el: HTMLElement) => el.style.textAlign || null,
        renderHTML: (attrs: Record<string, unknown>) =>
          attrs.cellAlign ? { style: `text-align: ${attrs.cellAlign};` } : {},
      },
      gridWidthPercent: {
        default: null,
        parseHTML: (el: HTMLElement) => {
          const raw = el.getAttribute("data-grid-width");
          return raw ? Number(raw) : null;
        },
        renderHTML: (attrs: Record<string, unknown>) => {
          return attrs.gridWidthPercent
            ? { "data-grid-width": String(attrs.gridWidthPercent), style: `width: ${attrs.gridWidthPercent}%;` }
            : {};
        },
      },
    };
  },
});

export const DocumentAttributes = StarterKit.extend({
  addGlobalAttributes() {
    return [
      {
        types: [
          "heading",
          "paragraph",
          "bulletList",
          "orderedList",
          "taskList",
          "blockquote",
          "codeBlock",
          "table",
          "image",
          "horizontalRule",
          "tocBlock",
        ],
        attributes: {
          blockId: { default: null, rendered: false },
          sourceBlock: { default: null, rendered: false },
        },
      },
      {
        types: ["paragraph"],
        attributes: {
          paragraphRole: {
            default: "normal",
            parseHTML: (el: HTMLElement) => el.getAttribute("data-role") || "normal",
            renderHTML: (attrs: Record<string, unknown>) =>
              attrs.paragraphRole && attrs.paragraphRole !== "normal"
                ? { "data-role": String(attrs.paragraphRole) }
                : {},
          },
          specialKind: {
            default: null,
            parseHTML: (el: HTMLElement) => el.getAttribute("data-special-kind") || null,
            renderHTML: (attrs: Record<string, unknown>) =>
              attrs.specialKind ? { "data-special-kind": String(attrs.specialKind) } : {},
          },
        },
      },
      {
        types: ["blockquote"],
        attributes: {
          calloutVariant: {
            default: null,
            parseHTML: (el: HTMLElement) => el.getAttribute("data-callout-variant") || null,
            renderHTML: (attrs: Record<string, unknown>) =>
              attrs.calloutVariant ? { "data-callout-variant": String(attrs.calloutVariant) } : {},
          },
        },
      },
      {
        types: ["codeBlock"],
        attributes: {
          filename: {
            default: null,
            parseHTML: (el: HTMLElement) => el.getAttribute("data-filename") || null,
            renderHTML: (attrs: Record<string, unknown>) => {
              const filename = typeof attrs.filename === "string" ? attrs.filename.trim() : "";
              const language = typeof attrs.language === "string" ? attrs.language.trim() : "";
              const header =
                filename && language
                  ? `${filename}  ${language}`
                  : filename || language;
              return {
                ...(filename ? { "data-filename": filename } : {}),
                ...(header ? { "data-code-header": header } : {}),
              };
            },
          },
        },
      },
    ];
  },
});
