import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Node, NodeViewWrapper, ReactNodeViewRenderer, type NodeViewProps } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import Image from "@tiptap/extension-image";
import { Table, TableCell, TableHeader } from "@tiptap/extension-table";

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
        renderHTML: () => ({}),
      },
      gridWidthPercent: {
        default: null,
        parseHTML: (el: HTMLElement) => {
          const raw = el.getAttribute("data-grid-width");
          return raw ? Number(raw) : null;
        },
        renderHTML: (attrs: Record<string, unknown>) => {
          const styles: string[] = [];
          if (attrs.cellAlign) styles.push(`text-align: ${attrs.cellAlign}`);
          if (attrs.gridWidthPercent) styles.push(`width: ${attrs.gridWidthPercent}%`);
          return {
            ...(attrs.gridWidthPercent
              ? { "data-grid-width": String(attrs.gridWidthPercent) }
              : {}),
            ...(styles.length > 0 ? { style: `${styles.join("; ")};` } : {}),
          };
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
                  ? `${filename} · ${language}`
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
