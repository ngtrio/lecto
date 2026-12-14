export type BilingualMode = 'original' | 'dual' | 'mask' | 'translated';
export type ReaderTheme = 'paper' | 'sepia' | 'sage' | 'night';
export type ReaderFont = 'serif' | 'sans' | 'kai';
export type ReaderLayout = 'single' | 'two-col' | 'scroll';
export type ReaderMargin = 'narrow' | 'medium' | 'wide';
export type HighlightColor = 'yellow' | 'green' | 'blue' | 'pink' | 'purple';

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

export interface TranslatedBlockInput {
  block_index: number;
  source_hash: string;
  translated_text: string;
}

export interface AdapterLocator {
  cfi: string;
  spineHref: string;
  chapterTitle: string;
  sectionIndex: number;
  sectionCount: number;
  progression: number;
  totalProgression: number;
}

export interface ChapterLoadMeta {
  spineHref: string;
  sectionIndex: number;
  chapterTitle: string;
  blockCount: number;
  blocks: PlainTranslatableBlock[];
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

export interface AdapterTocItem {
  title: string;
  href: string;
  children: AdapterTocItem[];
}

export interface AdapterCallbacks {
  onRelocate?: (locator: AdapterLocator) => void;
  onChapterLoad?: (spineHref: string, meta: ChapterLoadMeta) => void;
  onTextSelect?: (selection: TextSelectionEvent | null) => void;
  onHighlightClick?: (event: HighlightClickEvent) => void;
  onTapZone?: (zone: 'left' | 'center' | 'right') => void;
  onKeyDown?: (event: KeyboardEvent) => void;
}
