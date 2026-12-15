import type { HighlightColor, TocItem, TranslatedBlockDto } from '@/lib/api/client';

export type { HighlightColor, TocItem };
export type TranslatedBlockInput = TranslatedBlockDto;
export type AdapterTocItem = TocItem;

export type BilingualMode = 'original' | 'dual' | 'translated';
export type ReaderTheme = 'paper' | 'sepia' | 'sage' | 'night';
export type ReaderFont = 'serif' | 'sans' | 'kai';
export type ReaderLayout = 'single' | 'two-col' | 'scroll';
export type ReaderMargin = 'narrow' | 'medium' | 'wide';

export interface TypographyPrefs {
  theme: ReaderTheme;
  font: ReaderFont;
  fontSize: number;
  lineHeight: number;
  layout: ReaderLayout;
  margin: ReaderMargin;
  bilingualFontScale?: number;
  bilingualOpacity?: number;
}

export interface ExtractedBlock {
  blockIndex: number;
  sourceHash: string;
  text: string;
  element: Element;
}

export interface PlainTranslatableBlock {
  block_index: number;
  source_hash: string;
  text: string;
}

export interface AdapterLocator {
  cfi: string;
  spineHref: string;
  chapterTitle: string;
  sectionIndex: number;
  sectionCount: number;
  progression: number;
  totalProgression: number;
  chapterPage: number | null;
  chapterPages: number | null;
  printPage: string | null;
  printPageTotal: string | null;
  chapterReadCount: number;
  chapterTotalCount: number;
  chapterCountUnit: '词' | '字';
  chapterMinutesLeft: number | null;
  locationCurrent: number | null;
  locationTotal: number | null;
}

export interface ChapterLoadMeta {
  spineHref: string;
  blockCount: number;
}

export interface AdapterHighlight {
  id: string;
  spine_href: string;
  cfi: string;
  block_index?: number | null;
  quoted_text: string;
  prefix_context: string;
  suffix_context: string;
  color: string;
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
  cfi: string;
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

export interface AdapterCallbacks {
  onRelocate?: (locator: AdapterLocator) => void;
  onChapterLoad?: (spineHref: string, meta: ChapterLoadMeta) => void;
  onTextSelect?: (selection: TextSelectionEvent | null) => void;
  onHighlightClick?: (event: HighlightClickEvent) => void;
  onTapZone?: (zone: 'left' | 'center' | 'right') => void;
  onKeyDown?: (event: KeyboardEvent) => void;
}
