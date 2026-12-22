import type { HighlightColor, HighlightDto, TocItem } from '@/lib/api/client';

export type { HighlightColor, TocItem };

export type BilingualMode = 'original' | 'dual' | 'translated';
export type ReaderTheme = 'paper' | 'sepia' | 'sage' | 'night';
export type ReaderFont = 'serif' | 'sans' | 'kai';
export type ReaderLayout = 'scroll' | 'parallel';
export type ReaderMargin = 'narrow' | 'medium' | 'wide';

export type ReaderHighlight = Pick<
  HighlightDto,
  'id' | 'spine_href' | 'anchor' | 'block_index' | 'quoted_text' | 'prefix_context' | 'suffix_context' | 'color'
> & { note?: string };

export type ViewportRect = Pick<DOMRect, 'left' | 'top' | 'right' | 'bottom' | 'width' | 'height'>;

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

export interface FootnoteClickEvent {
  id: string;
  html: string;
  rect: ViewportRect;
}

export interface ImageClickEvent {
  src: string;
  alt: string;
}

/** Mirrors Rust `normalize_rel_href` so `spine_href` matches backend 100%. */
export function normalizeRelHref(raw: string): string {
  let decoded = (raw.split('#')[0] ?? raw).trim();
  try {
    decoded = decodeURIComponent(decoded);
  } catch { /* keep raw */ }
  const stack: string[] = [];
  for (const seg of decoded.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') stack.pop();
    else stack.push(seg);
  }
  return stack.join('/');
}
