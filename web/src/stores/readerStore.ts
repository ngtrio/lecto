import { create } from 'zustand';
import type { BilingualMode, HighlightColor, ReaderLocator, TextSelectionEvent } from '@/lib/reader-engine';

export type ReaderDrawerTab = 'toc' | 'highlights' | 'glossary' | 'console';

/** Present only while the active chapter's translation cache is incomplete. */
export interface ChapterCacheStatus {
  spineHref: string;
  cachedCount: number;
  totalCount: number;
  dismissed: boolean;
}

export interface ReaderSelectionState extends TextSelectionEvent {
  highlightId: string | null;
  color: HighlightColor;
  initialNote: string;
  openNote?: boolean;
}

interface ReaderStoreState {
  bilingualMode: BilingualMode;
  activeDrawer: ReaderDrawerTab | null;
  glossaryDirty: boolean;
  previousJumpLocator: ReaderLocator | null;
  chapterCacheStatus: ChapterCacheStatus | null;
  selection: ReaderSelectionState | null;
  currentLocator: ReaderLocator | null;
  resetForBook: (initialMode: BilingualMode) => void;
  toggleDrawer: (drawer: ReaderDrawerTab) => void;
  patchSelection: (patch: Partial<ReaderSelectionState>) => void;
}

const INITIAL = {
  bilingualMode: 'dual' as BilingualMode,
  activeDrawer: null as ReaderDrawerTab | null,
  glossaryDirty: false,
  previousJumpLocator: null as ReaderLocator | null,
  chapterCacheStatus: null as ChapterCacheStatus | null,
  selection: null as ReaderSelectionState | null,
  currentLocator: null as ReaderLocator | null,
};

export const useReaderStore = create<ReaderStoreState>((set) => ({
  ...INITIAL,
  resetForBook: (bilingualMode) => set({ ...INITIAL, bilingualMode }),
  toggleDrawer: (drawer) => set((s) => ({ activeDrawer: s.activeDrawer === drawer ? null : drawer })),
  patchSelection: (patch) => set((s) => (s.selection ? { selection: { ...s.selection, ...patch } } : s)),
}));
