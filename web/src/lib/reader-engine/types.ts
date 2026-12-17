import type { HighlightColor, TocItem } from '@/lib/api/client';

export type { HighlightColor, TocItem };

export type BilingualMode = 'original' | 'dual' | 'translated';
export type ReaderTheme = 'paper' | 'sepia' | 'sage' | 'night';
export type ReaderFont = 'serif' | 'sans' | 'kai';
export type ReaderLayout = 'scroll' | 'parallel';
export type ReaderMargin = 'narrow' | 'medium' | 'wide';

export interface TypographyPrefs {
  theme: ReaderTheme;
  font: ReaderFont;
  fontSize: number;
  lineHeight: number;
  layout: ReaderLayout;
  margin: ReaderMargin;
  bilingualFontScale: number;
  bilingualOpacity: number;
}

export interface ReaderLocator {
  anchor: string;
  spineHref: string;
  chapterTitle: string;
  sectionIndex: number;
  sectionCount: number;
  progression: number;
  totalProgression: number;
  printPage: string | null;
  printPageTotal: string | null;
  chapterTotalCount: number;
  chapterCountUnit: '词' | '字';
  chapterMinutesLeft: number | null;
}

export interface ChapterLoadMeta {
  spineHref: string;
  blockCount: number;
}

export interface ReaderHighlight {
  id: string;
  spine_href: string;
  anchor: string;
  block_index?: number | null;
  quoted_text: string;
  prefix_context: string;
  suffix_context: string;
  color: HighlightColor;
  note?: string;
}

export interface ViewportRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

export interface TextSelectionEvent {
  spineHref: string;
  chapterTitle: string;
  anchor: string;
  blockIndex: number | null;
  quotedText: string;
  prefixContext: string;
  suffixContext: string;
  sentenceContext: string;
  rect: ViewportRect;
}

export interface HighlightClickEvent {
  highlightId: string;
  rect: ViewportRect;
}

export interface FootnoteClickEvent {
  id: string;
  html: string;
  rect: ViewportRect;
}

export interface ImageClickEvent {
  src: string;
  alt: string;
}

export interface ReaderCallbacks {
  onRelocate?: (locator: ReaderLocator) => void;
  onChapterLoad?: (meta: ChapterLoadMeta) => void;
  onTextSelect?: (selection: TextSelectionEvent) => void;
  onHighlightClick?: (event: HighlightClickEvent) => void;
  onFootnoteClick?: (event: FootnoteClickEvent) => void;
  onImageClick?: (event: ImageClickEvent) => void;
  onInternalJump?: () => void;
  /** Plain tap on the reading canvas (no link, image or highlight hit). */
  onTapZone?: (info?: { toggledVeil?: boolean }) => void;
  /** Fired on user scroll frames with latest scroll metrics and delta since previous scroll/jump. */
  onScroll?: (info: { scrollTop: number; maxScroll: number; deltaY: number }) => void;
}

/** Mirrors Rust `normalize_rel_href` so `spine_href` matches backend 100%. */
export function normalizeRelHref(raw: string): string {
  let decoded = (raw.split('#')[0] ?? raw).trim();
  try {
    decoded = decodeURIComponent(decoded);
  } catch {
    /* keep raw */
  }
  const stack: string[] = [];
  for (const seg of decoded.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') stack.pop();
    else stack.push(seg);
  }
  return stack.join('/');
}
