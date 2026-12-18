import type { JSONContent } from "@tiptap/react";
import type {
  Block,
  DocumentModel,
  GridColumn,
  Inline,
  ListItem,
  ParagraphRole,
  TableCell,
  TableRow,
  TextAlign,
  TextMark,
} from "./types";

function uid(): string {
  return "blk_" + Math.random().toString(36).slice(2, 10);
}

function inlinesToTiptap(inlines: Inline[] | undefined): JSONContent[] {
  if (!inlines || inlines.length === 0) return [];
  const out: JSONContent[] = [];
  for (const item of inlines) {
    if (item.type === "line_break") {
      out.push({ type: "hardBreak" });
      continue;
    }
    if (!item.text) continue;
    const marks: NonNullable<JSONContent["marks"]> = [];
    for (const m of item.marks ?? []) {
      switch (m.type) {
        case "bold":
          marks.push({ type: "bold" });
          break;
        case "italic":
          marks.push({ type: "italic" });
          break;
        case "underline":
          marks.push({ type: "underline" });
          break;
        case "strike":
          marks.push({ type: "strike" });
          break;
        case "code":
          marks.push({ type: "code" });
          break;
        case "highlight":
          marks.push({ type: "highlight" });
          break;
        case "link":
          if (m.href && m.href.trim()) {
            marks.push({
              type: "link",
              attrs: { href: m.href, title: m.title ?? null },
            });
          }
          break;
      }
    }
    out.push({
      type: "text",
      text: item.text,
      ...(marks.length > 0 ? { marks } : {}),
    });
  }
  return out;
}

function tiptapToInlines(content: JSONContent[] | undefined): Inline[] {
  if (!content || content.length === 0) return [];
  const out: Inline[] = [];
  for (const node of content) {
    if (node.type === "hardBreak") {
      out.push({ type: "line_break" });
      continue;
    }
    if (node.type === "text" && typeof node.text === "string") {
      const marks: TextMark[] = [];
      for (const m of node.marks ?? []) {
        switch (m.type) {
          case "bold":
            marks.push({ type: "bold" });
            break;
          case "italic":
            marks.push({ type: "italic" });
            break;
          case "underline":
            marks.push({ type: "underline" });
            break;
          case "strike":
            marks.push({ type: "strike" });
            break;
          case "code":
            marks.push({ type: "code" });
            break;
          case "highlight":
            marks.push({ type: "highlight" });
            break;
          case "link": {
            const href = String(m.attrs?.href ?? "").trim();
            if (href && !/^javascript:/i.test(href) && !/^vbscript:/i.test(href)) {
              marks.push({
                type: "link",
                href,
                title: (m.attrs?.title as string | null) ?? null,
              });
            }
            break;
          }
        }
      }
      out.push({
        type: "text",
        text: node.text,
        ...(marks.length > 0 ? { marks } : {}),
      });
    }
  }
  return out;
}

function blockToTiptapNodes(block: Block): JSONContent[] {
  return renderBlock(block).map((node) => ({
    ...node,
    attrs: { ...node.attrs, blockId: block.id, sourceBlock: block },
  }));
}

function renderBlock(block: Block): JSONContent[] {
  switch (block.type) {
    case "heading":
      return [
        {
          type: "heading",
          attrs: { level: Math.min(6, Math.max(1, block.level)) },
          content: inlinesToTiptap(block.inlines),
        },
      ];
    case "paragraph":
      return [
        {
          type: "paragraph",
          attrs: { textAlign: block.align ?? "left", paragraphRole: block.role ?? "normal" },
          content: inlinesToTiptap(block.inlines),
        },
      ];
    case "list": {
      if (block.kind === "task") {
        return [
          {
            type: "taskList",
            content: block.items.map((item) => ({
              type: "taskItem",
              attrs: { checked: Boolean(item.checked) },
              content: [
                { type: "paragraph", content: inlinesToTiptap(item.inlines) },
                ...(item.children ?? []).flatMap(blockToTiptapNodes),
              ],
            })),
          },
        ];
      }
      return [
        {
          type: block.kind === "ordered" ? "orderedList" : "bulletList",
          content: block.items.map((item) => ({
            type: "listItem",
            content: [
              { type: "paragraph", content: inlinesToTiptap(item.inlines) },
              ...(item.children ?? []).flatMap(blockToTiptapNodes),
            ],
          })),
        },
      ];
    }
    case "quote": {
      const content = inlinesToTiptap(block.inlines);
      if (block.attribution) {
        content.push({ type: "hardBreak" });
        content.push({ type: "text", text: `— ${block.attribution}`, marks: [{ type: "italic" }] });
      }
      return [
        {
          type: "blockquote",
          content: [{ type: "paragraph", content }],
        },
      ];
    }
    case "callout": {
      const titleText = block.title ? `[${block.variant.toUpperCase()}] ${block.title}` : `[${block.variant.toUpperCase()}]`;
      const innerNodes: JSONContent[] = [
        {
          type: "paragraph",
          content: [{ type: "text", text: titleText, marks: [{ type: "bold" }] }],
        },
        ...block.blocks.flatMap(blockToTiptapNodes),
      ];
      return [{ type: "blockquote", attrs: { calloutVariant: block.variant }, content: innerNodes }];
    }
    case "code_block":
      return [
        {
          type: "codeBlock",
          attrs: { language: block.language ?? null, filename: block.filename ?? null },
          content: block.code ? [{ type: "text", text: block.code }] : [],
        },
      ];
    case "table": {
      const rows: JSONContent[] = [];
      const colWidths = block.col_widths ?? [];
      const alignments = block.alignments ?? [];
      for (const h of block.headers ?? []) {
        let colIdx = 0;
        rows.push({
          type: "tableRow",
          content: h.cells.map((c) => {
            const idx = colIdx;
            const colspan = c.colspan ?? 1;
            colIdx += colspan;
            return {
              type: "tableHeader",
              attrs: {
                colspan,
                rowspan: c.rowspan ?? 1,
                ...(colWidths[idx] ? { colwidth: [colWidths[idx]] } : {}),
                ...(alignments[idx] ? { cellAlign: alignments[idx] } : {}),
              },
              content: [{ type: "paragraph", content: inlinesToTiptap(c.inlines) }],
            };
          }),
        });
      }
      for (const r of block.rows) {
        let colIdx = 0;
        rows.push({
          type: "tableRow",
          content: r.cells.map((c) => {
            const idx = colIdx;
            const colspan = c.colspan ?? 1;
            colIdx += colspan;
            return {
              type: "tableCell",
              attrs: {
                colspan,
                rowspan: c.rowspan ?? 1,
                ...(colWidths[idx] ? { colwidth: [colWidths[idx]] } : {}),
                ...(alignments[idx] ? { cellAlign: alignments[idx] } : {}),
              },
              content: [{ type: "paragraph", content: inlinesToTiptap(c.inlines) }],
            };
          }),
        });
      }
      return rows.length > 0
        ? [
            {
              type: "table",
              attrs: { layout: "table", ...(block.caption ? { caption: block.caption } : {}) },
              content: rows,
            },
          ]
        : [];
    }
    case "image":
      return [
        {
          type: "image",
          attrs: {
            src: block.src,
            alt: block.alt ?? "",
            title: block.caption ?? "",
            widthPercent: block.width_percent ?? null,
            align: block.align ?? "center",
          },
        },
      ];
    case "divider":
      return [{ type: "horizontalRule" }];
    case "page_break":
      return [
        {
          type: "paragraph",
          attrs: { textAlign: "center", specialKind: "page_break" },
          content: [
            {
              type: "text",
              text: "=== 分页符 ===",
              marks: [{ type: "italic" }],
            },
          ],
        },
      ];
    case "toc":
      return [
        {
          type: "tocBlock",
          attrs: {
            title: block.title ?? "目录",
            maxDepth: block.max_depth ?? 3,
          },
        },
      ];
    case "grid": {
      if (block.columns.length === 0) return [];
      const totalRatio = block.columns.reduce((sum, col) => sum + Math.max(0.1, col.width_ratio || 1), 0) || 1;
      return [
        {
          type: "table",
          attrs: { layout: "grid" },
          content: [
            {
              type: "tableRow",
              content: block.columns.map((col) => {
                const cellNodes = col.blocks.flatMap(blockToTiptapNodes);
                const ratio = Math.max(0.1, col.width_ratio || 1);
                const gridWidthPercent = Number(((ratio / totalRatio) * 100).toFixed(2));
                return {
                  type: "tableCell",
                  attrs: { colspan: 1, rowspan: 1, gridWidthPercent },
                  content: cellNodes.length > 0 ? cellNodes : [{ type: "paragraph" }],
                };
              }),
            },
          ],
        },
      ];
    }
  }
}

export function docToTiptap(doc: DocumentModel): JSONContent {
  const content = doc.blocks.flatMap(blockToTiptapNodes);
  return {
    type: "doc",
    content: content.length > 0 ? content : [{ type: "paragraph" }],
  };
}

function collectParagraphInlinesFromCell(cellNode: JSONContent): Inline[] {
  const inlines: Inline[] = [];
  const paragraphs = cellNode.content ?? [];
  paragraphs.forEach((p, idx) => {
    inlines.push(...tiptapToInlines(p.content));
    if (idx < paragraphs.length - 1) {
      inlines.push({ type: "line_break" });
    }
  });
  return inlines;
}

function tiptapNodeToBlocks(node: JSONContent, reuseId?: string): Block[] {
  const source = node.attrs?.sourceBlock as Block | null | undefined;
  const id = reuseId || (typeof node.attrs?.blockId === "string" ? node.attrs.blockId : undefined);
  const converted = convertNode(node, id);
  if (!source || converted.length !== 1) return converted;
  const baselineNode = blockToTiptapNodes(source)[0];
  const baseline = baselineNode ? convertNode(baselineNode, id) : [];
  const withoutIds = (value: unknown): string => JSON.stringify(value, (key, v) => key === "id" ? undefined : v);
  if (withoutIds(converted) === withoutIds(baseline)) return [{ ...source, id: id || source.id }];
  const updated = converted[0];
  if (updated.type !== source.type) return converted;
  // Fields without an editor control remain attached when the editable content changes.
  if (updated.type === "code_block" && source.type === "code_block") updated.filename = source.filename;
  if (updated.type === "paragraph" && source.type === "paragraph") updated.role = source.role;
  if (updated.type === "quote" && source.type === "quote" && source.attribution) {
    const tail = updated.inlines[updated.inlines.length - 1];
    const separator = updated.inlines[updated.inlines.length - 2];
    if (tail?.type === "text" && tail.text === `— ${source.attribution}` && separator?.type === "line_break") {
      updated.inlines = updated.inlines.slice(0, -2);
      updated.attribution = source.attribution;
    }
  }
  if (updated.type === "grid" && source.type === "grid") {
    updated.columns.forEach((column, index) => {
      if (source.columns[index]) column.width_ratio = source.columns[index].width_ratio;
    });
  }
  if (updated.type === "table" && source.type === "table") {
    updated.caption = source.caption;
    updated.alignments = source.alignments;
  }
  return [updated];
}

function convertNode(node: JSONContent, reuseId?: string): Block[] {
  const id = reuseId || uid();
  switch (node.type) {
    case "heading":
      return [
        {
          id,
          type: "heading",
          level: Math.min(6, Math.max(1, Number(node.attrs?.level ?? 1))),
          inlines: tiptapToInlines(node.content),
        },
      ];
    case "paragraph": {
      const textOnly = (node.content ?? [])
        .map((c) => (typeof c.text === "string" ? c.text : ""))
        .join("");
      if (textOnly.startsWith("📑 ") && textOnly.includes("自动生成")) {
        return [{ id, type: "toc", title: "目录", max_depth: 3 }];
      }
      if (node.attrs?.specialKind === "page_break" || textOnly.trim() === "=== 分页符 ===") {
        return [{ id, type: "page_break" }];
      }
      const align = (node.attrs?.textAlign as TextAlign) || "left";
      const role = (node.attrs?.paragraphRole as ParagraphRole) || "normal";
      return [
        {
          id,
          type: "paragraph",
          align,
          role,
          inlines: tiptapToInlines(node.content),
        },
      ];
    }
    case "tocBlock":
      return [
        {
          id,
          type: "toc",
          title: (node.attrs?.title as string | null) || "目录",
          max_depth: Math.min(6, Math.max(1, Number(node.attrs?.maxDepth ?? 3))),
        },
      ];
    case "bulletList":
    case "orderedList":
    case "taskList": {
      const kind =
        node.type === "taskList"
          ? "task"
          : node.type === "orderedList"
            ? "ordered"
            : "unordered";
      const items: ListItem[] = (node.content ?? []).map((li) => {
        const childrenNodes = li.content ?? [];
        const firstPara = childrenNodes[0];
        const restNodes = childrenNodes.slice(1);
        return {
          checked: kind === "task" ? Boolean(li.attrs?.checked) : null,
          inlines: firstPara ? tiptapToInlines(firstPara.content) : [],
          children: restNodes.flatMap((child) => tiptapNodeToBlocks(child)),
        };
      });
      return [{ id, type: "list", kind, items }];
    }
    case "blockquote": {
      const children = node.content ?? [];
      const firstPara = children[0];
      const firstInlines = firstPara ? tiptapToInlines(firstPara.content) : [];
      const firstText = firstInlines
        .map((i) => (i.type === "text" ? i.text : ""))
        .join("")
        .trim();
      const calloutMatch = /^\[(INFO|TIP|WARNING|DANGER)\]\s*(.*)$/i.exec(firstText);
      if (calloutMatch) {
        const variant = calloutMatch[1].toLowerCase() as "info" | "tip" | "warning" | "danger";
        const title = calloutMatch[2].trim() || null;
        const innerBlocks = children.slice(1).flatMap((child) => tiptapNodeToBlocks(child));
        return [
          {
            id,
            type: "callout",
            variant,
            title,
            blocks: innerBlocks,
          },
        ];
      }
      if (children.length > 1 || (firstPara && firstPara.type !== "paragraph")) {
        const innerBlocks = children.flatMap((child) => tiptapNodeToBlocks(child));
        return [
          {
            id,
            type: "callout",
            variant: "info",
            title: null,
            blocks: innerBlocks,
          },
        ];
      }
      return [
        {
          id,
          type: "quote",
          inlines: firstInlines,
          attribution: null,
        },
      ];
    }
    case "codeBlock": {
      const code = (node.content ?? [])
        .map((c) => (typeof c.text === "string" ? c.text : ""))
        .join("");
      return [
        {
          id,
          type: "code_block",
          language: (node.attrs?.language as string | null) || null,
          filename: (node.attrs?.filename as string | null) || null,
          code,
        },
      ];
    }
    case "table": {
      if (node.attrs?.layout === "grid") {
        const firstRow = (node.content ?? [])[0];
        const rawCells = firstRow?.content ?? [];
        const ratio = rawCells.length > 0 ? Number((1 / rawCells.length).toFixed(2)) : 0.5;
        const columns: GridColumn[] = rawCells.map((cell) => ({
          width_ratio: ratio,
          blocks: (cell.content ?? []).flatMap((child) => tiptapNodeToBlocks(child)),
        }));
        return columns.length > 0 ? [{ id, type: "grid", columns }] : [];
      }
      const headers: TableRow[] = [];
      const rows: TableRow[] = [];
      const colWidths: number[] = [];
      for (const r of node.content ?? []) {
        const rawCells = r.content ?? [];
        if (rawCells.length === 0) continue;
        if (colWidths.length === 0) {
          for (const c of rawCells) {
            const cw = Array.isArray(c.attrs?.colwidth) ? Number(c.attrs.colwidth[0] ?? 0) : 0;
            if (cw > 0) colWidths.push(Math.round(cw));
          }
        }
        const isHeaderRow = rawCells.every((c) => c.type === "tableHeader");
        const cells: TableCell[] = rawCells.map((c) => ({
          inlines: collectParagraphInlinesFromCell(c),
          colspan: Math.max(1, Number(c.attrs?.colspan ?? 1)),
          rowspan: Math.max(1, Number(c.attrs?.rowspan ?? 1)),
        }));
        if (isHeaderRow && rows.length === 0) {
          headers.push({ cells });
        } else {
          rows.push({ cells });
        }
      }
      if (headers.length === 0 && rows.length === 0) return [];
      return [
        {
          id,
          type: "table",
          headers,
          rows,
          alignments: [],
          ...(colWidths.length > 0 ? { col_widths: colWidths } : {}),
          caption: (node.attrs?.caption as string | null) || null,
        },
      ];
    }
    case "image": {
      const src = String(node.attrs?.src ?? "").trim();
      if (!src) return [];
      const wpRaw = Number(node.attrs?.widthPercent ?? 0);
      const width_percent = wpRaw >= 1 && wpRaw <= 100 ? wpRaw : null;
      const align = (node.attrs?.align as TextAlign) || "center";
      return [
        {
          id,
          type: "image",
          src,
          alt: (node.attrs?.alt as string | null) || null,
          caption: (node.attrs?.title as string | null) || null,
          width_percent,
          align,
        },
      ];
    }
    case "horizontalRule":
      return [{ id, type: "divider" }];
    default:
      return [];
  }
}

function blockFingerprint(block: Block): string {
  switch (block.type) {
    case "heading":
      return `h${block.level}:${block.inlines.map((i) => (i.type === "text" ? i.text : "")).join("")}`;
    case "paragraph":
      return `p:${block.inlines.map((i) => (i.type === "text" ? i.text : "")).join("")}`;
    case "code_block":
      return `code:${block.code.slice(0, 64)}`;
    case "image":
      return `img:${block.src}`;
    case "quote":
      return `q:${block.inlines.map((i) => (i.type === "text" ? i.text : "")).join("")}`;
    case "list":
      return `list:${block.kind}:${block.items.length}:${block.items[0]?.inlines.map((i) => (i.type === "text" ? i.text : "")).join("") ?? ""}`;
    case "table":
      return `tbl:${block.headers?.length ?? 0}:${block.rows.length}`;
    default:
      return block.type;
  }
}

export function tiptapToBlocks(tiptapJson: JSONContent, prevBlocks: Block[]): Block[] {
  const nodes = tiptapJson.content ?? [];
  const fpMap = new Map<string, string[]>();
  const usedIds = new Set<string>();
  const reservedIds = new Set(nodes.map((node) => node.attrs?.blockId).filter((id): id is string => typeof id === "string"));

  for (const pb of prevBlocks) {
    const fp = blockFingerprint(pb);
    const list = fpMap.get(fp) ?? [];
    list.push(pb.id);
    fpMap.set(fp, list);
  }

  const result: Block[] = [];
  nodes.forEach((node, idx) => {
    const rawBlocks = tiptapNodeToBlocks(node);
    for (const blk of rawBlocks) {
      const fp = blockFingerprint(blk);
      const candidates = fpMap.get(fp);
      let matchedId = typeof node.attrs?.blockId === "string" && !usedIds.has(node.attrs.blockId)
        ? node.attrs.blockId : undefined;
      while (!matchedId && candidates?.length) {
        const candidate = candidates.shift();
        if (candidate && !usedIds.has(candidate) && !reservedIds.has(candidate)) matchedId = candidate;
      }
      if (!matchedId) {
        const posId = prevBlocks[idx]?.id;
        if (posId && !usedIds.has(posId) && !reservedIds.has(posId)) {
          matchedId = posId;
        }
      }
      if (matchedId) {
        blk.id = matchedId;
      } else if (usedIds.has(blk.id)) {
        blk.id = uid();
      }
      usedIds.add(blk.id);
      result.push(blk);
    }
  });
  return result;
}
