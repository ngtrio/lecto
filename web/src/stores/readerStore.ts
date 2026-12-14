import { create } from 'zustand';
import type {
  AdapterLocator,
  BilingualMode,
  HighlightColor,
  ViewportRect,
} from '@/lib/foliate-adapter';

export type ReaderDrawerTab = 'toc' | 'highlights' | 'glossary' | 'appearance';
export type SelectionPanel = null | 'note' | 'ai' | 'glossary';

/**
 * Read-only chapter translation cache status observed by the foreground reader.
 * Translation jobs are exclusively triggered from Admin; the reader never triggers
 * chapter/book translation on its own.
 */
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
  noteDraft: string;
  aiText: string;
  aiKind: string;
  aiStreaming: boolean;
  aiError: string | null;
  aiNoKey: boolean;
  glossarySourceDraft: string;
  glossaryTargetDraft: string;
  glossaryNoteDraft: string;
  glossaryStatusDraft: 'confirmed' | 'locked';
}

export interface JumpUndoSnapshot {
  cfi: string;
  spineHref: string;
  chapterTitle: string;
  totalProgression: number;
}

interface ReaderStoreState {
  bookId: string | null;
  immersive: boolean;
  bilingualMode: BilingualMode;
  maskRevealAll: boolean;
  activeDrawer: ReaderDrawerTab | null;
  highlightColorFilter: 'all' | HighlightColor;
  highlightSearch: string;
  glossaryDirty: boolean;
  previousJumpLocator: JumpUndoSnapshot | null;
  chapterCacheStatus: ChapterCacheStatus | null;
  selection: ReaderSelectionState | null;
  currentLocator: AdapterLocator | null;
  cachedSpineHrefs: string[];
  showImmersiveFooter: boolean;

  resetForBook: (bookId: string, initialMode?: BilingualMode, cachedHrefs?: string[]) => void;
  setImmersive: (immersive: boolean) => void;
  toggleImmersive: () => void;
  setBilingualMode: (mode: BilingualMode) => void;
  setMaskRevealAll: (reveal: boolean) => void;
  toggleMaskRevealAll: () => void;
  setActiveDrawer: (drawer: ReaderDrawerTab | null) => void;
  toggleDrawer: (drawer: ReaderDrawerTab) => void;
  setHighlightColorFilter: (color: 'all' | HighlightColor) => void;
  setHighlightSearch: (q: string) => void;
  setGlossaryDirty: (dirty: boolean) => void;
  setPreviousJumpLocator: (snap: JumpUndoSnapshot | null) => void;
  setChapterCacheStatus: (status: ChapterCacheStatus | null) => void;
  dismissChapterCacheNotice: () => void;
  setSelection: (selection: ReaderSelectionState | null) => void;
  patchSelection: (patch: Partial<ReaderSelectionState>) => void;
  appendSelectionAiDelta: (delta: string) => void;
  setCurrentLocator: (locator: AdapterLocator | null) => void;
  setCachedSpineHrefs: (hrefs: string[]) => void;
  markSpineHrefCached: (href: string) => void;
  setShowImmersiveFooter: (show: boolean) => void;
}

export const useReaderStore = create<ReaderStoreState>((set) => ({
  bookId: null,
  immersive: false,
  bilingualMode: 'original',
  maskRevealAll: false,
  activeDrawer: null,
  highlightColorFilter: 'all',
  highlightSearch: '',
  glossaryDirty: false,
  previousJumpLocator: null,
  chapterCacheStatus: null,
  selection: null,
  currentLocator: null,
  cachedSpineHrefs: [],
  showImmersiveFooter: true,

  resetForBook: (bookId, initialMode = 'original', cachedHrefs = []) =>
    set({
      bookId,
      immersive: false,
      bilingualMode: initialMode,
      maskRevealAll: false,
      activeDrawer: null,
      highlightColorFilter: 'all',
      highlightSearch: '',
      glossaryDirty: false,
      previousJumpLocator: null,
      chapterCacheStatus: null,
      selection: null,
      currentLocator: null,
      cachedSpineHrefs: cachedHrefs,
    }),

  setImmersive: (immersive) => set({ immersive }),
  toggleImmersive: () => set((s) => ({ immersive: !s.immersive })),
  setBilingualMode: (bilingualMode) =>
    set((s) => ({
      bilingualMode,
      maskRevealAll: bilingualMode === 'mask' ? s.maskRevealAll : false,
    })),
  setMaskRevealAll: (maskRevealAll) => set({ maskRevealAll }),
  toggleMaskRevealAll: () => set((s) => ({ maskRevealAll: !s.maskRevealAll })),
  setActiveDrawer: (activeDrawer) => set({ activeDrawer }),
  toggleDrawer: (drawer) =>
    set((s) => ({
      activeDrawer: s.activeDrawer === drawer ? null : drawer,
      immersive: s.activeDrawer === drawer ? s.immersive : false,
    })),
  setHighlightColorFilter: (highlightColorFilter) => set({ highlightColorFilter }),
  setHighlightSearch: (highlightSearch) => set({ highlightSearch }),
  setGlossaryDirty: (glossaryDirty) => set({ glossaryDirty }),
  setPreviousJumpLocator: (previousJumpLocator) => set({ previousJumpLocator }),
  setChapterCacheStatus: (chapterCacheStatus) => set({ chapterCacheStatus }),
  dismissChapterCacheNotice: () =>
    set((s) =>
      s.chapterCacheStatus
        ? { chapterCacheStatus: { ...s.chapterCacheStatus, dismissed: true } }
        : s,
    ),
  setSelection: (selection) => set({ selection }),
  patchSelection: (patch) =>
    set((s) => (s.selection ? { selection: { ...s.selection, ...patch } } : s)),
  appendSelectionAiDelta: (delta) =>
    set((s) =>
      s.selection ? { selection: { ...s.selection, aiText: s.selection.aiText + delta } } : s,
    ),
  setCurrentLocator: (currentLocator) => set({ currentLocator }),
  setCachedSpineHrefs: (cachedSpineHrefs) => set({ cachedSpineHrefs }),
  markSpineHrefCached: (href) =>
    set((s) =>
      s.cachedSpineHrefs.includes(href)
        ? s
        : { cachedSpineHrefs: [...s.cachedSpineHrefs, href] },
    ),
  setShowImmersiveFooter: (showImmersiveFooter) => set({ showImmersiveFooter }),
}));
