import { strict as assert } from "node:assert";
import { docToTiptap, tiptapToBlocks } from "../src/converter.ts";
import type { Block, DocumentModel } from "../src/types.ts";

const blocks: Block[] = [
  { id: "intro", type: "paragraph", role: "lead", inlines: [{ type: "text", text: "Intro" }] },
  { id: "code", type: "code_block", filename: "main.rs", language: "rust", code: "fn main() {}" },
  { id: "toc", type: "toc", title: "Custom", max_depth: 5 },
  { id: "quote", type: "quote", inlines: [{ type: "text", text: "Words" }], attribution: "Author" },
  { id: "callout", type: "callout", variant: "tip", title: "Hint", blocks: [{ id: "child", type: "paragraph", inlines: [{ type: "text", text: "Nested" }] }] },
  { id: "img", type: "image", src: "docs/examples/demo-chart.png", alt: "Chart", caption: "Figure 1", width_percent: 80, align: "center" },
  {
    id: "tbl",
    type: "table",
    headers: [{ cells: [{ inlines: [{ type: "text", text: "Col A" }] }, { inlines: [{ type: "text", text: "Col B" }] }] }],
    rows: [{ cells: [{ inlines: [{ type: "text", text: "1" }] }, { inlines: [{ type: "text", text: "2" }] }] }],
    alignments: ["left", "right"],
    caption: "Summary Table",
  },
  {
    id: "grid",
    type: "grid",
    columns: [
      { width_ratio: 0.3, blocks: [{ id: "g1", type: "paragraph", inlines: [{ type: "text", text: "Left" }] }] },
      { width_ratio: 0.7, blocks: [{ id: "g2", type: "paragraph", inlines: [{ type: "text", text: "Right" }] }] },
    ],
  },
  { id: "pb", type: "page_break" },
];
const doc: DocumentModel = { schema_version: "1.0", doc_id: "doc", rev: 1, meta: { title: "Test" }, blocks };
const editor = docToTiptap(doc);
assert.equal(editor.content![2].type, "tocBlock");
assert.equal(editor.content![5].attrs?.src, "docs/examples/demo-chart.png");
assert.equal(editor.content![6].attrs?.caption, "Summary Table");
assert.equal(editor.content![8].attrs?.specialKind, "page_break");
assert.deepEqual(tiptapToBlocks(editor, blocks), blocks);
editor.content![0].content![0].text = "Edited";
const edited = tiptapToBlocks(editor, blocks);
assert.equal(edited[0].id, "intro");
assert.equal(edited[0].type === "paragraph" && edited[0].role, "lead");
assert.deepEqual(edited.slice(1), blocks.slice(1));
const quoteEditor = docToTiptap(doc);
quoteEditor.content![3].content![0].content![0].text = "Edited quote";
const quote = tiptapToBlocks(quoteEditor, blocks)[3];
assert.equal(quote.type === "quote" && quote.attribution, "Author");
const duplicated = docToTiptap(doc);
duplicated.content!.splice(1, 0, structuredClone(duplicated.content![0]));
const duplicateResult = tiptapToBlocks(duplicated, blocks);
assert.equal(new Set(duplicateResult.map((b) => b.id)).size, duplicateResult.length);
assert.equal(duplicateResult[2].id, "code");
console.log("converter round-trip and edit preservation: OK");

