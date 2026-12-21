export type TextAlign = "left" | "center" | "right" | "justify";
export type ParagraphRole = "normal" | "lead" | "caption";
export type ListKind = "unordered" | "ordered" | "task";
export type CalloutVariant = "info" | "tip" | "warning" | "danger";

export type TextMark =
  | { type: "bold" }
  | { type: "italic" }
  | { type: "underline" }
  | { type: "strike" }
  | { type: "code" }
  | { type: "highlight" }
  | { type: "link"; href: string; title?: string | null };

export type Inline =
  | { type: "text"; text: string; marks?: TextMark[] }
  | { type: "line_break" };

export interface ListItem {
  checked?: boolean | null;
  inlines: Inline[];
  children?: Block[];
}

export interface TableCell {
  inlines: Inline[];
  colspan?: number;
  rowspan?: number;
}

export interface TableRow {
  cells: TableCell[];
}

export interface GridColumn {
  width_ratio: number;
  blocks: Block[];
}

export type BlockKind =
  | { type: "heading"; level: number; inlines: Inline[] }
  | { type: "paragraph"; align?: TextAlign; role?: ParagraphRole; inlines: Inline[] }
  | { type: "list"; kind: ListKind; items: ListItem[] }
  | { type: "quote"; inlines: Inline[]; attribution?: string | null }
  | { type: "callout"; variant: CalloutVariant; title?: string | null; blocks: Block[] }
  | { type: "code_block"; language?: string | null; filename?: string | null; code: string }
  | {
      type: "table";
      headers?: TableRow[];
      rows: TableRow[];
      alignments?: TextAlign[];
      col_widths?: number[];
      caption?: string | null;
    }
  | {
      type: "image";
      src: string;
      alt?: string | null;
      caption?: string | null;
      width_percent?: number | null;
      align?: TextAlign;
    }
  | { type: "divider" }
  | { type: "page_break" }
  | { type: "toc"; title?: string | null; max_depth?: number }
  | { type: "grid"; columns: GridColumn[] };

export type Block = { id: string } & BlockKind;

export interface DocumentMeta {
  title: string;
  subtitle?: string | null;
  authors?: string[];
  date?: string | null;
  summary?: string | null;
  custom?: Record<string, unknown>;
}

export type AnnotationStatus = "open" | "resolved";

export interface DocAnnotation {
  id: string;
  block_id: string;
  quote: string;
  prefix?: string | null;
  suffix?: string | null;
  comment: string;
  status: AnnotationStatus;
  resolution?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface DocumentModel {
  schema_version: string;
  doc_id: string;
  rev: number;
  meta: DocumentMeta;
  blocks: Block[];
  annotations?: DocAnnotation[];
}

export interface AgentApiInfo {
  url: string;
  rest_url: string;
  mcp_url: string;
  token: string;
}

export interface PendingPairing {
  pair_id: string;
  client_name: string;
  created_at_ms: number;
  expires_at_ms: number;
}

export type PairingDecision = "allow_once" | "trust" | "deny";

export interface TrustedAgentInfo {
  id: string;
  client_name: string;
  created_at_ms: number;
  last_used_at_ms: number | null;
  remembered: boolean;
}

export interface ExternalDocUpdate {
  doc: DocumentModel;
  path: string;
  source: string;
}

export interface LoadedDocPayload {
  doc: DocumentModel;
  path: string;
}

export interface ExportResult {
  path: string;
  bytes: number;
}

export interface StructuralTemplateMeta {
  id: string;
  name: string;
  description: string;
}

export type DiffKind = "added" | "removed" | "modified" | "meta_changed" | "annotation_changed";

export interface BlockDiffItem {
  kind: DiffKind;
  block_id: string;
  block_type: string;
  label: string;
  before?: string | null;
  after?: string | null;
}

export interface DocDiff {
  from_rev?: number | null;
  to_rev: number;
  added_count: number;
  removed_count: number;
  modified_count: number;
  items: BlockDiffItem[];
}

export interface DocSnapshotSummary {
  rev: number;
  timestamp_ms: number;
  source: string;
  title: string;
  block_count: number;
  added_count: number;
  removed_count: number;
  modified_count: number;
  diff_summary: string;
}

export interface LarkSyncResult {
  document_id: string;
  url: string;
  revision_id?: number | null;
  created: boolean;
  warnings: string[];
}

export interface LarkSearchItem {
  doc_token: string;
  title: string;
  doc_type: string;
  url: string;
}

export interface LarkDriveFileItem {
  token: string;
  name: string;
  doc_type: string;
  url: string;
  parent_token: string;
  created_time: string;
  modified_time: string;
}

export interface LarkDriveFileListResult {
  files: LarkDriveFileItem[];
  next_page_token?: string | null;
  has_more: boolean;
}

export interface LarkHistoryEntry {
  history_version_id: string;
  revision_id: number;
  edit_time: string;
  name: string;
  description: string;
}

export interface LarkImportProgress {
  percent: number;
  stage: string;
  detail: string;
}

export interface RecentDocItem {
  path: string;
  title: string;
  opened_at_ms: number;
  is_lark: boolean;
  lark_url?: string | null;
}
