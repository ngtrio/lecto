import { create } from 'zustand';
import type { AdapterLocator, BilingualMode, HighlightColor, ViewportRect } from '@/lib/foliate-adapter';

export type ReaderDrawerTab = 'toc' | 'highlights' | 'glossary' | 'appearance';
export type SelectionPanel = null | 'note' | 'ai' | 'glossary';

export interface ChapterCacheStatus {
  spineHref: string;
  state: 'loading' | 'ready' | 'partial' | 'uncached';
  cachedCount: number;
  totalCount: number;
  dismissed?: boolean;
}

export interface ReaderSelectionState {
  spineHref: string;
  chapterTitle: string;
  cfi: string;
  blockIndex: number | null;
  quotedText: string;
  prefixContext: string;
  suffixContext: string;
  sentenceContext: string;
  rect: ViewportRect;
  highlightId: string | null;
  color: HighlightColor;
  panel: SelectionPanel;
  initialNote: string;
  aiText: string;
  aiKind: string;
  aiStreaming: boolean;
  aiError: string | null;
  aiNoKey: boolean;
}

export interface JumpUndoSnapshot {
  cfi: string;
  spineHref: string;
  chapterTitle: string;
  totalProgression: number;
}

interface ReaderStoreData {
  immersive: boolean;
  bilingualMode: BilingualMode;
  activeDrawer: ReaderDrawerTab | null;
  glossaryDirty: boolean;
  previousJumpLocator: JumpUndoSnapshot | null;
  chapterCacheStatus: ChapterCacheStatus | null;
  selection: ReaderSelectionState | null;
  currentLocator: AdapterLocator | null;
  cachedSpineHrefs: string[];
  showImmersiveFooter: boolean;
}

interface ReaderStoreState extends ReaderStoreData {
  resetForBook: (initialMode?: BilingualMode, cachedHrefs?: string[]) => void;
  toggleDrawer: (drawer: ReaderDrawerTab) => void;
  patchSelection: (patch: Partial<ReaderSelectionState>) => void;
  appendSelectionAiDelta: (delta: string) => void;
  markSpineHrefCached: (href: string) => void;
}

const INITIAL: ReaderStoreData = {
  immersive: false,
  bilingualMode: 'original',
  activeDrawer: null,
  glossaryDirty: false,
  previousJumpLocator: null,
  chapterCacheStatus: null,
  selection: null,
  currentLocator: null,
  cachedSpineHrefs: [],
  showImmersiveFooter: true,
};

export const useReaderStore = create<ReaderStoreState>((set) => ({
  ...INITIAL,
  resetForBook: (initialMode = 'original', cachedHrefs = []) =>
    set({ ...INITIAL, bilingualMode: initialMode, cachedSpineHrefs: cachedHrefs }),
  toggleDrawer: (drawer) =>
    set((s) => ({
      activeDrawer: s.activeDrawer === drawer ? null : drawer,
      immersive: s.activeDrawer === drawer ? s.immersive : false,
    })),
  patchSelection: (patch) =>
    set((s) => (s.selection ? { selection: { ...s.selection, ...patch } } : s)),
  appendSelectionAiDelta: (delta) =>
    set((s) => (s.selection ? { selection: { ...s.selection, aiText: s.selection.aiText + delta } } : s)),
  markSpineHrefCached: (href) =>
    set((s) => (s.cachedSpineHrefs.includes(href) ? s : { cachedSpineHrefs: [...s.cachedSpineHrefs, href] })),
}));
