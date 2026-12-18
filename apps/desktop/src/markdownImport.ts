import type { JSONContent } from "@tiptap/react";

function parseInlineMarkdown(text: string): JSONContent[] {
  const out: JSONContent[] = [];
  const tokenRegex = /(\*\*[^*]+\*\*|`[^`]+`|\[[^\]]+\]\([^)]+\)|\*[^*]+\*)/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;

  while ((match = tokenRegex.exec(text)) !== null) {
    if (match.index > lastIndex) {
      out.push({ type: "text", text: text.slice(lastIndex, match.index) });
    }
    const token = match[0];
    if (token.startsWith("**") && token.endsWith("**")) {
      out.push({ type: "text", text: token.slice(2, -2), marks: [{ type: "bold" }] });
    } else if (token.startsWith("`") && token.endsWith("`")) {
      out.push({ type: "text", text: token.slice(1, -1), marks: [{ type: "code" }] });
    } else if (token.startsWith("*") && token.endsWith("*")) {
      out.push({ type: "text", text: token.slice(1, -1), marks: [{ type: "italic" }] });
    } else if (token.startsWith("[")) {
      const m = /^\[([^\]]+)\]\(([^)]+)\)$/.exec(token);
      if (m) {
        out.push({
          type: "text",
          text: m[1],
          marks: [{ type: "link", attrs: { href: m[2] } }],
        });
      } else {
        out.push({ type: "text", text: token });
      }
    }
    lastIndex = match.index + token.length;
  }

  if (lastIndex < text.length) {
    out.push({ type: "text", text: text.slice(lastIndex) });
  }
  return out;
}

export function markdownToTiptapNodes(markdown: string): JSONContent[] {
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  const nodes: JSONContent[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i++;
      continue;
    }

    if (trimmed.startsWith("```")) {
      const lang = trimmed.slice(3).trim() || null;
      i++;
      const codeLines: string[] = [];
      while (i < lines.length && !lines[i].trim().startsWith("```")) {
        codeLines.push(lines[i]);
        i++;
      }
      i++;
      nodes.push({
        type: "codeBlock",
        attrs: { language: lang },
        content: [{ type: "text", text: codeLines.join("\n") }],
      });
      continue;
    }

    const headingMatch = /^(#{1,6})\s+(.*)$/.exec(trimmed);
    if (headingMatch) {
      nodes.push({
        type: "heading",
        attrs: { level: headingMatch[1].length },
        content: parseInlineMarkdown(headingMatch[2]),
      });
      i++;
      continue;
    }

    if (/^(-{3,}|\*{3,})$/.test(trimmed)) {
      nodes.push({ type: "horizontalRule" });
      i++;
      continue;
    }

    if (trimmed.startsWith("> ")) {
      nodes.push({
        type: "blockquote",
        content: [{ type: "paragraph", content: parseInlineMarkdown(trimmed.slice(2)) }],
      });
      i++;
      continue;
    }

    if (/^- \[[ xX]\]\s+/.test(trimmed)) {
      const items: JSONContent[] = [];
      while (i < lines.length && /^- \[[ xX]\]\s+/.test(lines[i].trim())) {
        const t = lines[i].trim();
        const checked = t.charAt(3).toLowerCase() === "x";
        items.push({
          type: "taskItem",
          attrs: { checked },
          content: [{ type: "paragraph", content: parseInlineMarkdown(t.slice(6)) }],
        });
        i++;
      }
      nodes.push({ type: "taskList", content: items });
      continue;
    }

    if (/^[-*+]\s+/.test(trimmed)) {
      const items: JSONContent[] = [];
      while (i < lines.length && /^[-*+]\s+/.test(lines[i].trim())) {
        items.push({
          type: "listItem",
          content: [
            { type: "paragraph", content: parseInlineMarkdown(lines[i].trim().replace(/^[-*+]\s+/, "")) },
          ],
        });
        i++;
      }
      nodes.push({ type: "bulletList", content: items });
      continue;
    }

    if (/^\d+\.\s+/.test(trimmed)) {
      const items: JSONContent[] = [];
      while (i < lines.length && /^\d+\.\s+/.test(lines[i].trim())) {
        items.push({
          type: "listItem",
          content: [
            { type: "paragraph", content: parseInlineMarkdown(lines[i].trim().replace(/^\d+\.\s+/, "")) },
          ],
        });
        i++;
      }
      nodes.push({ type: "orderedList", content: items });
      continue;
    }

    nodes.push({
      type: "paragraph",
      content: parseInlineMarkdown(trimmed),
    });
    i++;
  }

  return nodes;
}
