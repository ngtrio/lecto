import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useParams, useSearch } from '@tanstack/react-router';
import {
  ArrowLeft,
  ArrowRight,
  BookMarked,
  BookOpen,
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  FileText,
  Languages,
  List,
  Lock,
  Pencil,
  Plus,
  RotateCcw,
  ScrollText,
  Search,
  Sparkles,
  Trash2,
  Unlock,
  X,
} from 'lucide-react';
import {
  api,
  ApiError,
  type ActiveTranslationJobSummary,
  type GlossaryTermDto,
  type HighlightDto,
  type ReaderPrefs,
  type TocItem,
} from '@/lib/api/client';
import {
  streamLookup,
  type TranslatedBlockDto,
} from '@/lib/api/sse';
import {
  FoliateAdapter,
  HIGHLIGHT_COLORS,
  normalizeRelHref,
  READER_THEMES,
  type AdapterLocator,
  type AdapterTocItem,
  type BilingualMode,
  type ChapterLoadMeta,
  type HighlightColor,
  type ReaderFont,
  type ReaderLayout,
  type ReaderMargin,
  type ReaderTheme,
  type TypographyPrefs,
} from '@/lib/foliate-adapter';
import {
  useReaderStore,
  type ChapterCacheStatus,
  type ReaderSelectionState,
} from '@/stores/readerStore';
import { useUiStore } from '@/stores/uiStore';

// ============================================================================
// Constants & Helpers
// ============================================================================

const COLOR_KEYS: HighlightColor[] = ['yellow', 'green', 'blue', 'pink', 'purple'];

const MODE_OPTIONS: Array<{ id: BilingualMode; label: string; keyHint: string }> = [
  { id: 'original', label: '原文', keyHint: '1' },
  { id: 'dual', label: '双语', keyHint: '2' },
  { id: 'translated', label: '译文', keyHint: '3' },
];

const MODE_LABELS: Record<BilingualMode, string> = {
  original: '纯原文',
  dual: '逐段双语',
  translated: '纯译文',
};

const DEFAULT_PREFS: ReaderPrefs = {
  theme: 'paper',
  font: 'serif',
  font_size: 18,
  line_height: 1.75,
  layout: 'single',
  margin: 'medium',
  default_bilingual_mode: 'original',
};

function toBilingualMode(raw: string | null | undefined): BilingualMode {
  if (raw === 'dual' || raw === 'mask') return 'dual';
  if (raw === 'translated' || raw === 'original') {
    return raw;
  }
  return 'original';
}

function toReaderTheme(raw: string | undefined): ReaderTheme {
  if (raw === 'paper' || raw === 'sepia' || raw === 'sage' || raw === 'night') {
    return raw;
  }
  return 'paper';
}

function toReaderFont(raw: string | undefined): ReaderFont {
  if (raw === 'serif' || raw === 'sans' || raw === 'kai') return raw;
  return 'serif';
}

function toReaderLayout(raw: string | undefined): ReaderLayout {
  if (raw === 'single' || raw === 'two-col' || raw === 'scroll') return raw;
  return 'single';
}

function toReaderMargin(raw: string | undefined): ReaderMargin {
  if (raw === 'narrow' || raw === 'medium' || raw === 'wide') return raw;
  return 'medium';
}

function toHighlightColor(raw: string | undefined): HighlightColor {
  if (
    raw === 'yellow' ||
    raw === 'green' ||
    raw === 'blue' ||
    raw === 'pink' ||
    raw === 'purple'
  ) {
    return raw;
  }
  return 'yellow';
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!target || !(target instanceof HTMLElement)) return false;
  const tag = target.tagName.toLowerCase();
  if (tag === 'input' || tag === 'textarea' || tag === 'select') return true;
  if (target.isContentEditable) return true;
  return Boolean(target.closest('[contenteditable="true"]'));
}

function isMissingAiKeyError(code?: string, message?: string): boolean {
  const c = (code ?? '').toUpperCase();
  if (
    c.includes('AI_NOT_CONFIGURED') ||
    c.includes('NO_AI_CONFIG') ||
    c.includes('MISSING_API_KEY') ||
    c.includes('AI_KEY') ||
    c === 'PRECONDITION_FAILED'
  ) {
    return true;
  }
  const m = (message ?? '').toLowerCase();
  return (
    m.includes('尚未配置') ||
    m.includes('未配置 ai') ||
    m.includes('未配置ai') ||
    m.includes('api key') ||
    m.includes('ai 接口')
  );
}

function renderMiniMarkdownNodes(text: string): React.ReactNode {
  if (!text) return null;
  const lines = text.split('\n');
  return lines.map((line, lineIdx) => {
    const segments = line.split(/(\*\*[^*]+\*\*|`[^`]+`)/g);
    const rendered = segments.map((seg, i) => {
      if (seg.startsWith('**') && seg.endsWith('**') && seg.length > 4) {
        return (
          <strong key={i} className="font-semibold">
            {seg.slice(2, -2)}
          </strong>
        );
      }
      if (seg.startsWith('`') && seg.endsWith('`') && seg.length > 2) {
        return (
          <code
            key={i}
            className="rounded px-1 py-0.5 text-[12px]"
            style={{ background: 'var(--r-subtle)' }}
          >
            {seg.slice(1, -1)}
          </code>
        );
      }
      return <span key={i}>{seg}</span>;
    });

    if (line.trim() === '') {
      return <div key={lineIdx} className="h-2" />;
    }
    return (
      <div key={lineIdx} className="leading-[1.65]">
        {rendered}
      </div>
    );
  });
}

function normalizeTocItems(items: TocItem[]): AdapterTocItem[] {
  return items.map((item) => ({
    title: item.title,
    href: item.href,
    children: item.children?.length ? normalizeTocItems(item.children) : [],
  }));
}

function useIsMobile(): boolean {
  const [isMobile, setIsMobile] = useState(() =>
    typeof window !== 'undefined' ? window.innerWidth < 768 : false,
  );
  useEffect(() => {
    const mq = window.matchMedia('(max-width: 767px)');
    const update = () => setIsMobile(mq.matches);
    update();
    mq.addEventListener('change', update);
    return () => mq.removeEventListener('change', update);
  }, []);
  return isMobile;
}

// ============================================================================
// Main ReaderPage Component
// ============================================================================

export function ReaderPage() {
  const { bookId } = useParams({ from: '/read/$bookId' });
  const search = useSearch({ from: '/read/$bookId' });
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  const isMobile = useIsMobile();

  // Zustand store slices
  const immersive = useReaderStore((s) => s.immersive);
  const bilingualMode = useReaderStore((s) => s.bilingualMode);
  const activeDrawer = useReaderStore((s) => s.activeDrawer);
  const highlightColorFilter = useReaderStore((s) => s.highlightColorFilter);
  const highlightSearch = useReaderStore((s) => s.highlightSearch);
  const glossaryDirty = useReaderStore((s) => s.glossaryDirty);
  const previousJumpLocator = useReaderStore((s) => s.previousJumpLocator);
  const chapterCacheStatus = useReaderStore((s) => s.chapterCacheStatus);
  const selection = useReaderStore((s) => s.selection);
  const currentLocator = useReaderStore((s) => s.currentLocator);
  const cachedSpineHrefs = useReaderStore((s) => s.cachedSpineHrefs);
  const showImmersiveFooter = useReaderStore((s) => s.showImmersiveFooter);

  // Local UI state
  const [bookLoading, setBookLoading] = useState(true);
  const [bookError, setBookError] = useState<string | null>(null);
  const [adapterToc, setAdapterToc] = useState<AdapterTocItem[]>([]);
  const [spineHrefs, setSpineHrefs] = useState<string[]>([]);
  const [prefs, setPrefs] = useState<ReaderPrefs>(DEFAULT_PREFS);
  const [trScale, setTrScale] = useState(0.91);
  const [trOpacity, setTrOpacity] = useState(0.88);
  const [scrubberDragging, setScrubberDragging] = useState(false);
  const [scrubberValue, setScrubberValue] = useState(0);
  const [footerMetricMode, setFooterMetricMode] = useState<'page' | 'words' | 'book'>(() => {
    try {
      const saved = window.localStorage.getItem('lecto_reader_footer_metric');
      if (saved === 'page' || saved === 'words' || saved === 'book') return saved;
    } catch {
      // Ignore storage errors
    }
    return 'page';
  });
  const cycleFooterMetric = useCallback(() => {
    setFooterMetricMode((prev) => {
      const next = prev === 'page' ? 'words' : prev === 'words' ? 'book' : 'page';
      try {
        window.localStorage.setItem('lecto_reader_footer_metric', next);
      } catch {
        // Ignore storage errors
      }
      return next;
    });
  }, []);
  const [exportModalOpen, setExportModalOpen] = useState(false);
  const [exportMarkdown, setExportMarkdown] = useState('');
  const [exportLoading, setExportLoading] = useState(false);

  // Refs for stable access inside adapter callbacks & timers
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const adapterRef = useRef<FoliateAdapter | null>(null);
  const epubPreloadRef = useRef<{
    bookId: string;
    controller: AbortController;
    promise: Promise<Blob>;
  } | null>(null);
  const activeChapterMetaRef = useRef<ChapterLoadMeta | null>(null);
  const cacheFetchSeqRef = useRef(0);
  const lookupAbortRef = useRef<AbortController | null>(null);
  const progressSaveTimerRef = useRef<number | null>(null);
  const prefsSaveTimerRef = useRef<number | null>(null);
  const undoTimerRef = useRef<number | null>(null);
  const introHideTimerRef = useRef<number | null>(null);
  const latestLocatorRef = useRef<AdapterLocator | null>(null);
  const bilingualModeRef = useRef<BilingualMode>(bilingualMode);
  bilingualModeRef.current = bilingualMode;
  const prefsRef = useRef<ReaderPrefs>(prefs);
  prefsRef.current = prefs;

  // Queries
  const { data: authStatus } = useQuery({
    queryKey: ['auth-status'],
    queryFn: () => api.authStatus(),
  });
  const isAdmin = authStatus?.user?.role === 'admin';

  const { data: bookDetail } = useQuery({
    queryKey: ['book-detail', bookId],
    queryFn: () => api.getBookDetail(bookId),
    refetchInterval: (query) => {
      const st = query.state.data?.active_translation_job?.status;
      return st === 'running' || st === 'queued' ? 3000 : false;
    },
  });

  const { data: serverPrefs } = useQuery({
    queryKey: ['reader-prefs'],
    queryFn: () => api.getReaderPrefs(),
  });

  const { data: highlights = [], refetch: refetchHighlights } = useQuery({
    queryKey: ['book-highlights', bookId],
    queryFn: () => api.listHighlights(bookId),
  });

  const { data: glossary = [], refetch: refetchGlossary } = useQuery({
    queryKey: ['book-glossary', bookId],
    queryFn: () => api.listGlossary(bookId),
  });

  const highlightsRef = useRef<HighlightDto[]>(highlights);
  highlightsRef.current = highlights;
  const bookDetailRef = useRef(bookDetail);
  bookDetailRef.current = bookDetail;

  // Initialize prefs from server
  useEffect(() => {
    if (serverPrefs) {
      setPrefs(serverPrefs);
    }
  }, [serverPrefs]);

  // Sync cached chapters from bookDetail
  useEffect(() => {
    if (bookDetail?.cached_spine_hrefs) {
      useReaderStore
        .getState()
        .setCachedSpineHrefs(bookDetail.cached_spine_hrefs.map(normalizeRelHref));
    }
  }, [bookDetail?.cached_spine_hrefs]);

  // Sync typography to adapter whenever prefs / trScale / trOpacity change
  const typographyPrefs: TypographyPrefs = useMemo(
    () => ({
      theme: toReaderTheme(prefs.theme),
      font: toReaderFont(prefs.font),
      fontSize: prefs.font_size || 18,
      lineHeight: prefs.line_height || 1.75,
      layout: toReaderLayout(prefs.layout),
      margin: toReaderMargin(prefs.margin),
      bilingualFontScale: trScale,
      bilingualOpacity: trOpacity,
    }),
    [prefs, trScale, trOpacity],
  );

  useEffect(() => {
    adapterRef.current?.setTypography(typographyPrefs);
  }, [typographyPrefs]);

  // Sync highlights list to adapter SVG overlayer
  useEffect(() => {
    adapterRef.current?.setHighlights(highlights);
  }, [highlights]);

  // Helper: persist reading state to backend
  const persistReadingState = useCallback(
    (locator: AdapterLocator | null, modeOverride?: BilingualMode) => {
      if (!locator) return;
      const mode = modeOverride ?? bilingualModeRef.current;
      const status =
        locator.totalProgression >= 0.985 ? 'finished' : 'reading';
      api
        .upsertReadingState(bookId, {
          status,
          locator_cfi: locator.cfi || null,
          spine_href: locator.spineHref || null,
          progression: locator.progression,
          total_progression: locator.totalProgression,
          bilingual_mode: mode,
        })
        .catch(() => {
          // Non-fatal background sync failure
        });
    },
    [bookId],
  );

  const scheduleProgressSync = useCallback(
    (locator: AdapterLocator) => {
      if (progressSaveTimerRef.current !== null) {
        window.clearTimeout(progressSaveTimerRef.current);
      }
      progressSaveTimerRef.current = window.setTimeout(() => {
        persistReadingState(locator);
      }, 900);
    },
    [persistReadingState],
  );

  // Flush reading progress on page hide / unmount
  useEffect(() => {
    const onVisChange = () => {
      if (document.visibilityState === 'hidden' && latestLocatorRef.current) {
        persistReadingState(latestLocatorRef.current);
      }
    };
    document.addEventListener('visibilitychange', onVisChange);
    return () => {
      document.removeEventListener('visibilitychange', onVisChange);
      if (progressSaveTimerRef.current !== null) {
        window.clearTimeout(progressSaveTimerRef.current);
      }
      if (latestLocatorRef.current) {
        persistReadingState(latestLocatorRef.current);
      }
    };
  }, [persistReadingState]);

  // ==========================================================================
  // Read-Only Chapter Translation Cache Loader (Never Triggers Translation!)
  // ==========================================================================

  const loadCachedChapterTranslations = useCallback(
    async (spineHref: string, silentPoll = false) => {
      if (!spineHref) return;
      const normHref = normalizeRelHref(spineHref);
      const chapterMeta = activeChapterMetaRef.current;
      const expectedTotal =
        chapterMeta && normalizeRelHref(chapterMeta.spineHref) === normHref
          ? chapterMeta.blockCount
          : 0;

      const reqSeq = ++cacheFetchSeqRef.current;

      if (!silentPoll) {
        useReaderStore.getState().setChapterCacheStatus({
          spineHref: normHref,
          state: 'loading',
          cachedCount: 0,
          totalCount: expectedTotal,
          dismissed: false,
        });
      }

      try {
        const cachedResp = await api.getChapterTranslations(bookId, normHref);
        if (cacheFetchSeqRef.current !== reqSeq) return;

        const cachedBlocks: TranslatedBlockDto[] = Array.isArray(cachedResp)
          ? cachedResp
          : cachedResp.blocks ?? [];
        const totalBlocks =
          expectedTotal > 0
            ? expectedTotal
            : !Array.isArray(cachedResp) && cachedResp.total_blocks
              ? cachedResp.total_blocks
              : cachedBlocks.length;

        if (cachedBlocks.length > 0) {
          adapterRef.current?.applyChapterTranslations(normHref, cachedBlocks);
        }

        const prevStatus = useReaderStore.getState().chapterCacheStatus;
        const preserveDismissed =
          silentPoll && prevStatus?.spineHref === normHref && Boolean(prevStatus.dismissed);

        if (totalBlocks === 0 || cachedBlocks.length >= totalBlocks) {
          if (cachedBlocks.length > 0) {
            useReaderStore.getState().markSpineHrefCached(normHref);
          }
          useReaderStore.getState().setChapterCacheStatus({
            spineHref: normHref,
            state: 'ready',
            cachedCount: cachedBlocks.length,
            totalCount: totalBlocks,
            dismissed: false,
          });
          if (silentPoll && cachedBlocks.length > 0) {
            queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
          }
        } else if (cachedBlocks.length > 0) {
          useReaderStore.getState().setChapterCacheStatus({
            spineHref: normHref,
            state: 'partial',
            cachedCount: cachedBlocks.length,
            totalCount: totalBlocks,
            dismissed: preserveDismissed,
          });
        } else {
          useReaderStore.getState().setChapterCacheStatus({
            spineHref: normHref,
            state: 'uncached',
            cachedCount: 0,
            totalCount: totalBlocks,
            dismissed: preserveDismissed,
          });
        }
      } catch {
        if (cacheFetchSeqRef.current !== reqSeq) return;
        if (!silentPoll) {
          useReaderStore.getState().setChapterCacheStatus({
            spineHref: normHref,
            state: 'uncached',
            cachedCount: 0,
            totalCount: expectedTotal,
            dismissed: false,
          });
        }
      }
    },
    [bookId, queryClient],
  );

  // Lightly poll read-only cache while a background translation job is running/queued
  // so the current chapter renders automatically without reload as soon as Admin's job finishes it.
  const activeJobStatus = bookDetail?.active_translation_job?.status;
  const isBgJobActive = activeJobStatus === 'running' || activeJobStatus === 'queued';

  const cacheState = chapterCacheStatus?.state;
  const cacheHref = chapterCacheStatus?.spineHref;

  useEffect(() => {
    if (bilingualMode === 'original' || !isBgJobActive) return;
    if (cacheState !== 'uncached' && cacheState !== 'partial') return;

    const timer = window.setInterval(() => {
      const href =
        cacheHref ||
        activeChapterMetaRef.current?.spineHref ||
        latestLocatorRef.current?.spineHref;
      if (href) {
        void loadCachedChapterTranslations(href, true);
      }
    }, 3000);

    return () => window.clearInterval(timer);
  }, [bilingualMode, cacheHref, cacheState, isBgJobActive, loadCachedChapterTranslations]);

  // ==========================================================================
  // Mode Switch & Navigation Actions
  // ==========================================================================

  const handleSetBilingualMode = useCallback(
    async (nextMode: BilingualMode) => {
      const store = useReaderStore.getState();
      if (store.bilingualMode === nextMode) return;
      store.setBilingualMode(nextMode);
      bilingualModeRef.current = nextMode;

      await adapterRef.current?.setBilingualMode(nextMode);

      if (latestLocatorRef.current) {
        persistReadingState(latestLocatorRef.current, nextMode);
      }

      if (nextMode === 'original') {
        store.setChapterCacheStatus(null);
      } else {
        const href = activeChapterMetaRef.current?.spineHref || latestLocatorRef.current?.spineHref;
        if (href) {
          void loadCachedChapterTranslations(href, false);
        }
      }
    },
    [loadCachedChapterTranslations, persistReadingState],
  );

  const recordUndoSnapshot = useCallback(() => {
    const cur = latestLocatorRef.current;
    if (!cur || (!cur.cfi && !cur.spineHref)) return;
    useReaderStore.getState().setPreviousJumpLocator({
      cfi: cur.cfi,
      spineHref: cur.spineHref,
      chapterTitle: cur.chapterTitle,
      totalProgression: cur.totalProgression,
    });
    if (undoTimerRef.current !== null) {
      window.clearTimeout(undoTimerRef.current);
    }
    undoTimerRef.current = window.setTimeout(() => {
      useReaderStore.getState().setPreviousJumpLocator(null);
    }, 5000);
  }, []);

  const handleJumpWithUndo = useCallback(
    async (target: string | number | { fraction: number }) => {
      recordUndoSnapshot();
      await adapterRef.current?.goTo(target);
    },
    [recordUndoSnapshot],
  );

  const handleUndoJump = useCallback(async () => {
    const snap = useReaderStore.getState().previousJumpLocator;
    if (!snap) return;
    useReaderStore.getState().setPreviousJumpLocator(null);
    if (undoTimerRef.current !== null) {
      window.clearTimeout(undoTimerRef.current);
      undoTimerRef.current = null;
    }
    await adapterRef.current?.goTo(snap.cfi || snap.spineHref);
  }, []);

  const closeSelection = useCallback(() => {
    if (lookupAbortRef.current) {
      lookupAbortRef.current.abort();
      lookupAbortRef.current = null;
    }
    useReaderStore.getState().setSelection(null);
    adapterRef.current?.clearSelection();
  }, []);

  // ==========================================================================
  // Keyboard Shortcut Handler (Host + Forwarded Iframe Events, Input Protected)
  // ==========================================================================

  const handleShortcutKeyDown = useCallback(
    (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      if (isEditableTarget(e.target)) return;

      const store = useReaderStore.getState();
      const key = e.key;

      if (key === 'Escape') {
        if (exportModalOpen) {
          e.preventDefault();
          setExportModalOpen(false);
          return;
        }
        if (store.selection) {
          e.preventDefault();
          closeSelection();
          return;
        }
        if (store.activeDrawer) {
          e.preventDefault();
          store.setActiveDrawer(null);
          return;
        }
        if (!store.immersive) {
          e.preventDefault();
          store.setImmersive(true);
        }
        return;
      }

      // Never hijack native vertical scrolling keys (ArrowUp/ArrowDown/PageUp/PageDown)
      if (
        key === 'ArrowUp' ||
        key === 'ArrowDown' ||
        key === 'PageUp' ||
        key === 'PageDown'
      ) {
        return;
      }

      // Do not intercept navigation/mode keys when modal is open
      if (exportModalOpen) return;

      if (key === '1') {
        e.preventDefault();
        void handleSetBilingualMode('original');
      } else if (key === '2') {
        e.preventDefault();
        void handleSetBilingualMode('dual');
      } else if (key === '3') {
        e.preventDefault();
        void handleSetBilingualMode('translated');
      } else if (key === 't' || key === 'T') {
        e.preventDefault();
        store.toggleImmersive();
      } else if (key === 'c' || key === 'C') {
        e.preventDefault();
        store.toggleDrawer('toc');
      } else if (key === 'n' || key === 'N') {
        e.preventDefault();
        store.toggleDrawer('highlights');
      } else if (key === 'g' || key === 'G') {
        e.preventDefault();
        store.toggleDrawer('glossary');
      } else if (key === 'a' || key === 'A') {
        e.preventDefault();
        store.toggleDrawer('appearance');
      } else if (key === 'ArrowLeft') {
        e.preventDefault();
        if (e.shiftKey) void adapterRef.current?.prevChapter();
        else void adapterRef.current?.prev();
      } else if (key === 'ArrowRight') {
        e.preventDefault();
        if (e.shiftKey) void adapterRef.current?.nextChapter();
        else void adapterRef.current?.next();
      } else if (key === 'k' || key === 'K') {
        e.preventDefault();
        void adapterRef.current?.prev();
      } else if (key === 'j' || key === 'J') {
        e.preventDefault();
        void adapterRef.current?.next();
      }
    },
    [closeSelection, exportModalOpen, handleSetBilingualMode],
  );

  const shortcutHandlerRef = useRef(handleShortcutKeyDown);
  shortcutHandlerRef.current = handleShortcutKeyDown;

  useEffect(() => {
    const listener = (e: KeyboardEvent) => shortcutHandlerRef.current(e);
    window.addEventListener('keydown', listener);
    return () => window.removeEventListener('keydown', listener);
  }, []);

  // ==========================================================================
  // Parallel EPUB Preload (starts immediately on bookId, concurrent with bookDetail)
  // ==========================================================================

  useEffect(() => {
    const controller = new AbortController();
    const url = `/api/v1/books/${encodeURIComponent(bookId)}/file`;
    const promise = fetch(url, {
      credentials: 'include',
      signal: controller.signal,
    }).then((res) => {
      if (!res.ok) {
        throw new Error(`加载电子书文件失败 (${res.status})`);
      }
      return res.blob();
    });
    // Suppress unhandled rejection if unmounted before adapter consumes the promise
    promise.catch(() => {});

    epubPreloadRef.current = { bookId, controller, promise };
    return () => {
      controller.abort();
      if (epubPreloadRef.current?.controller === controller) {
        epubPreloadRef.current = null;
      }
    };
  }, [bookId]);

  // ==========================================================================
  // Mount & Open FoliateAdapter Lifecycle
  // ==========================================================================

  const initialBookReadyRef = useRef<string | null>(null);

  useEffect(() => {
    if (!viewportRef.current) return;
    // Wait until bookDetail (for saved Locator & bilingual_mode) is fetched or errored
    if (!bookDetail) return;
    if (initialBookReadyRef.current === bookId) return;
    initialBookReadyRef.current = bookId;

    const initialMode = toBilingualMode(
      bookDetail.state?.bilingual_mode || serverPrefs?.default_bilingual_mode,
    );
    const initialTarget =
      search.cfi ||
      search.href ||
      bookDetail.state?.locator_cfi ||
      bookDetail.state?.spine_href ||
      null;

    useReaderStore
      .getState()
      .resetForBook(
        bookId,
        initialMode,
        (bookDetail.cached_spine_hrefs ?? []).map(normalizeRelHref),
      );
    bilingualModeRef.current = initialMode;

    let cancelled = false;
    setBookLoading(true);
    setBookError(null);

    const adapter = new FoliateAdapter(viewportRef.current, {
      onRelocate: (locator) => {
        latestLocatorRef.current = locator;
        useReaderStore.getState().setCurrentLocator(locator);
        setScrubberValue(Math.round(locator.totalProgression * 1000));
        scheduleProgressSync(locator);
      },
      onChapterLoad: (spineHref, meta) => {
        activeChapterMetaRef.current = meta;
        useReaderStore.getState().setSelection(null);
        if (bilingualModeRef.current !== 'original') {
          void loadCachedChapterTranslations(spineHref, false);
        } else {
          useReaderStore.getState().setChapterCacheStatus(null);
        }
      },
      onTextSelect: (evt) => {
        if (!evt) return;
        useReaderStore.getState().setSelection({
          spineHref: evt.spineHref,
          chapterTitle: evt.chapterTitle,
          cfi: evt.cfi,
          blockIndex: evt.blockIndex,
          quotedText: evt.quotedText,
          prefixContext: evt.prefixContext,
          suffixContext: evt.suffixContext,
          sentenceContext: evt.sentenceContext,
          rect: evt.rect,
          highlightId: null,
          color: 'yellow',
          panel: null,
          noteDraft: '',
          aiText: '',
          aiKind: evt.quotedText.split(/\s+/).length <= 4 ? '语境释词' : '长难句拆解',
          aiStreaming: false,
          aiError: null,
          aiNoKey: false,
          glossarySourceDraft: evt.quotedText.slice(0, 60),
          glossaryTargetDraft: '',
          glossaryNoteDraft: '',
          glossaryStatusDraft: 'confirmed',
        });
      },
      onHighlightClick: ({ highlightId, rect }) => {
        const found = highlightsRef.current.find((h) => h.id === highlightId);
        if (!found) return;
        useReaderStore.getState().setSelection({
          spineHref: found.spine_href,
          chapterTitle: found.chapter_title,
          cfi: found.cfi,
          blockIndex: found.block_index ?? null,
          quotedText: found.quoted_text,
          prefixContext: found.prefix_context,
          suffixContext: found.suffix_context,
          sentenceContext: found.quoted_text,
          rect,
          highlightId: found.id,
          color: toHighlightColor(found.color),
          panel: found.note ? 'note' : null,
          noteDraft: found.note || '',
          aiText: '',
          aiKind: 'AI 语境释义',
          aiStreaming: false,
          aiError: null,
          aiNoKey: false,
          glossarySourceDraft: found.quoted_text.slice(0, 60),
          glossaryTargetDraft: '',
          glossaryNoteDraft: '',
          glossaryStatusDraft: 'confirmed',
        });
      },
      onTapZone: (zone) => {
        const st = useReaderStore.getState();
        if (st.selection) {
          closeSelection();
          return;
        }
        if (st.activeDrawer) {
          st.setActiveDrawer(null);
          return;
        }
        const isScrolled = toReaderLayout(prefsRef.current.layout) === 'scroll';
        if (zone === 'left' && !isScrolled) {
          void adapter.prev();
        } else if (zone === 'right' && !isScrolled) {
          void adapter.next();
        } else {
          st.toggleImmersive();
        }
      },
      onKeyDown: (e) => shortcutHandlerRef.current(e),
    });

    adapterRef.current = adapter;

    const preloaded = epubPreloadRef.current;
    const bookSource: string | Promise<Blob> =
      preloaded &&
      preloaded.bookId === bookId &&
      !preloaded.controller.signal.aborted
        ? preloaded.promise
        : `/api/v1/books/${encodeURIComponent(bookId)}/file`;

    adapter
      .open(
        bookSource,
        initialTarget,
        initialMode,
        typographyPrefs,
      )
      .then(({ toc, spineHrefs: hrefs }) => {
        if (cancelled) return;
        setAdapterToc(toc);
        setSpineHrefs(hrefs);
        adapter.setHighlights(highlightsRef.current);
        setBookLoading(false);

        // Gentle 1.8s intro chrome reveal then auto-hide into immersive reading
        introHideTimerRef.current = window.setTimeout(() => {
          const st = useReaderStore.getState();
          if (!st.activeDrawer && !st.selection) {
            st.setImmersive(true);
          }
        }, 1800);
      })
      .catch((err) => {
        if (cancelled) return;
        setBookError(err instanceof Error ? err.message : '无法打开该电子书');
        setBookLoading(false);
      });

    return () => {
      cancelled = true;
      initialBookReadyRef.current = null;
      if (introHideTimerRef.current !== null) {
        window.clearTimeout(introHideTimerRef.current);
        introHideTimerRef.current = null;
      }
      if (undoTimerRef.current !== null) {
        window.clearTimeout(undoTimerRef.current);
        undoTimerRef.current = null;
      }
      lookupAbortRef.current?.abort();
      adapter.destroy();
      adapterRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bookId, Boolean(bookDetail)]);

  // ==========================================================================
  // Highlight, Note, AI Lookup & Glossary Actions
  // ==========================================================================

  const handleApplyHighlightColor = useCallback(
    async (color: HighlightColor) => {
      const sel = useReaderStore.getState().selection;
      if (!sel) return;

      try {
        if (sel.highlightId) {
          await api.updateHighlight(sel.highlightId, { color });
          useReaderStore.getState().patchSelection({ color });
        } else {
          const created = await api.createHighlight(bookId, {
            spine_href: sel.spineHref,
            chapter_title: sel.chapterTitle,
            cfi: sel.cfi,
            block_index: sel.blockIndex,
            quoted_text: sel.quotedText,
            prefix_context: sel.prefixContext,
            suffix_context: sel.suffixContext,
            color,
            note: sel.noteDraft,
          });
          useReaderStore.getState().patchSelection({
            highlightId: created.id,
            color: toHighlightColor(created.color),
          });
        }
        await refetchHighlights();
        queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '保存划线失败', 'error');
      }
    },
    [bookId, pushToast, queryClient, refetchHighlights],
  );

  const handleSaveSelectionNote = useCallback(
    async (explicitNote?: string) => {
      const sel = useReaderStore.getState().selection;
      if (!sel) return;
      const noteText = (explicitNote ?? sel.noteDraft).trim();

      try {
        if (sel.highlightId) {
          await api.updateHighlight(sel.highlightId, {
            color: sel.color,
            note: noteText,
          });
        } else {
          const created = await api.createHighlight(bookId, {
            spine_href: sel.spineHref,
            chapter_title: sel.chapterTitle,
            cfi: sel.cfi,
            block_index: sel.blockIndex,
            quoted_text: sel.quotedText,
            prefix_context: sel.prefixContext,
            suffix_context: sel.suffixContext,
            color: sel.color,
            note: noteText,
          });
          useReaderStore.getState().patchSelection({ highlightId: created.id });
        }
        await refetchHighlights();
        queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
        pushToast('已保存划线笔记', 'success');
        closeSelection();
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '保存笔记失败', 'error');
      }
    },
    [bookId, closeSelection, pushToast, queryClient, refetchHighlights],
  );

  const handleDeleteHighlight = useCallback(
    async (id: string) => {
      try {
        await api.deleteHighlight(id);
        await refetchHighlights();
        queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
        if (useReaderStore.getState().selection?.highlightId === id) {
          closeSelection();
        }
        pushToast('已删除划线');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '删除失败', 'error');
      }
    },
    [bookId, closeSelection, pushToast, queryClient, refetchHighlights],
  );

  const handleTriggerAiLookup = useCallback(async () => {
    const sel = useReaderStore.getState().selection;
    if (!sel) return;

    if (lookupAbortRef.current) {
      lookupAbortRef.current.abort();
    }
    const controller = new AbortController();
    lookupAbortRef.current = controller;

    useReaderStore.getState().patchSelection({
      panel: 'ai',
      aiText: '',
      aiStreaming: true,
      aiError: null,
      aiNoKey: false,
    });

    try {
      await streamLookup(
        bookId,
        {
          selected_text: sel.quotedText,
          sentence_context: sel.sentenceContext || sel.quotedText,
          book_title: bookDetailRef.current?.title,
          chapter_title: sel.chapterTitle,
        },
        {
          onDelta: ({ text }) => {
            if (controller.signal.aborted) return;
            useReaderStore.getState().appendSelectionAiDelta(text);
          },
          onDone: (evt) => {
            if (controller.signal.aborted) return;
            const cur = useReaderStore.getState().selection;
            useReaderStore.getState().patchSelection({
              aiStreaming: false,
              aiText: evt.full_text || cur?.aiText || '',
              aiKind: evt.kind || cur?.aiKind || 'AI 语境释义',
            });
          },
          onError: (evt) => {
            if (controller.signal.aborted) return;
            const noKey = isMissingAiKeyError(evt.code, evt.message);
            useReaderStore.getState().patchSelection({
              aiStreaming: false,
              aiError: evt.message,
              aiNoKey: noKey,
            });
          },
        },
        controller.signal,
      );
      if (!controller.signal.aborted) {
        useReaderStore.getState().patchSelection({ aiStreaming: false });
      }
    } catch (err) {
      if (controller.signal.aborted) return;
      const apiErr = err instanceof ApiError ? err : null;
      const msg = apiErr?.message || (err instanceof Error ? err.message : '释义请求失败');
      useReaderStore.getState().patchSelection({
        aiStreaming: false,
        aiError: msg,
        aiNoKey: isMissingAiKeyError(apiErr?.code, msg),
      });
    } finally {
      if (lookupAbortRef.current === controller) {
        lookupAbortRef.current = null;
      }
    }
  }, [bookId]);

  const handleSaveSelectionGlossary = useCallback(async () => {
    const sel = useReaderStore.getState().selection;
    if (!sel) return;
    const src = sel.glossarySourceDraft.trim();
    const tgt = sel.glossaryTargetDraft.trim();
    if (!src || !tgt) {
      pushToast('请填写英文原词和中文译名', 'error');
      return;
    }
    try {
      await api.createGlossaryTerm(bookId, {
        source_term: src,
        target_term: tgt,
        note: sel.glossaryNoteDraft.trim() || undefined,
        status: sel.glossaryStatusDraft,
      });
      await refetchGlossary();
      queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
      useReaderStore.getState().setGlossaryDirty(true);
      pushToast(`已加入术语表：${src} → ${tgt}（管理员可在后台重新翻译生效）`, 'success');
      closeSelection();
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '添加术语失败', 'error');
    }
  }, [bookId, closeSelection, pushToast, queryClient, refetchGlossary]);

  // ==========================================================================
  // Preferences Persistence (debounced PUT /api/v1/settings/reader)
  // ==========================================================================

  const updatePref = useCallback(
    <K extends keyof ReaderPrefs>(key: K, value: ReaderPrefs[K]) => {
      setPrefs((prev) => {
        const next = { ...prev, [key]: value };
        if (prefsSaveTimerRef.current !== null) {
          window.clearTimeout(prefsSaveTimerRef.current);
        }
        prefsSaveTimerRef.current = window.setTimeout(() => {
          api
            .updateReaderPrefs(next)
            .then(() => {
              queryClient.setQueryData(['reader-prefs'], next);
            })
            .catch(() => {
              // ignore transient save errors
            });
        }, 500);
        return next;
      });
    },
    [queryClient],
  );

  // ==========================================================================
  // Export Obsidian Markdown Modal
  // ==========================================================================

  const handleOpenMarkdownExport = useCallback(async () => {
    setExportModalOpen(true);
    setExportLoading(true);
    try {
      const md = await api.exportHighlightsMarkdown(bookId);
      setExportMarkdown(md);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '导出 Markdown 失败', 'error');
      setExportModalOpen(false);
    } finally {
      setExportLoading(false);
    }
  }, [bookId, pushToast]);

  const handleDownloadMarkdown = useCallback(() => {
    const blob = new Blob([exportMarkdown], { type: 'text/markdown;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${(bookDetail?.title || 'lecto-notes').replace(/[\\/:*?"<>|]/g, '_')}-highlights.md`;
    a.click();
    URL.revokeObjectURL(url);
    pushToast('已下载 Markdown 笔记文件', 'success');
  }, [bookDetail?.title, exportMarkdown, pushToast]);

  // ==========================================================================
  // Derived Values & Theme Tokens
  // ==========================================================================

  const activeThemeTokens = READER_THEMES[toReaderTheme(prefs.theme)];
  const tocItems = useMemo(() => {
    if (bookDetail?.toc?.length) return normalizeTocItems(bookDetail.toc);
    return adapterToc;
  }, [adapterToc, bookDetail?.toc]);

  const cachedHrefSet = useMemo(
    () => new Set(cachedSpineHrefs.map(normalizeRelHref)),
    [cachedSpineHrefs],
  );

  const currentSpineHref = normalizeRelHref(currentLocator?.spineHref ?? '');
  const isScrollLayout = toReaderLayout(prefs.layout) === 'scroll';
  const hasPrevChapter = (currentLocator?.sectionIndex ?? 0) > 0;
  const hasNextChapter =
    currentLocator != null &&
    currentLocator.sectionIndex < currentLocator.sectionCount - 1;
  const showScrollChapterBar =
    isScrollLayout &&
    !bookLoading &&
    !bookError &&
    (hasPrevChapter || hasNextChapter) &&
    ((currentLocator?.progression ?? 0) >= 0.85 || !immersive);
  const totalPct = Math.round((currentLocator?.totalProgression ?? 0) * 100);
  const chapterPct = Math.round((currentLocator?.progression ?? 0) * 100);
  const chapterPageText =
    currentLocator?.chapterPage != null && currentLocator?.chapterPages != null
      ? `第 ${currentLocator.chapterPage}/${currentLocator.chapterPages} 页`
      : `本章 ${chapterPct}%`;
  const printPageCompact = currentLocator?.printPage ? `p.${currentLocator.printPage}` : null;
  const printPageFull = currentLocator?.printPage
    ? /^\d+$/.test(currentLocator.printPage) &&
      currentLocator.printPageTotal &&
      /^\d+$/.test(currentLocator.printPageTotal)
      ? `纸书 p.${currentLocator.printPage}/${currentLocator.printPageTotal}`
      : `纸书 p.${currentLocator.printPage}`
    : null;
  const chapterWordsText =
    currentLocator && currentLocator.chapterTotalCount > 0
      ? `${currentLocator.chapterReadCount.toLocaleString()}/${currentLocator.chapterTotalCount.toLocaleString()} ${currentLocator.chapterCountUnit}`
      : null;
  const chapterTimeText =
    currentLocator?.chapterMinutesLeft === 0
      ? '本章已读完'
      : currentLocator?.chapterMinutesLeft != null
        ? `约剩 ${currentLocator.chapterMinutesLeft} 分钟`
        : null;
  const locationText =
    currentLocator?.locationCurrent != null && currentLocator?.locationTotal != null
      ? `位置 ${currentLocator.locationCurrent}/${currentLocator.locationTotal}`
      : null;
  const immersiveRightLabel =
    footerMetricMode === 'words' && chapterWordsText
      ? [chapterWordsText, chapterTimeText].filter(Boolean).join(' · ')
      : footerMetricMode === 'book'
        ? [MODE_LABELS[bilingualMode], locationText, `${totalPct}%`].filter(Boolean).join(' · ')
        : [chapterPageText, printPageCompact, `${totalPct}%`].filter(Boolean).join(' · ');
  const footerMetaRight = [
    chapterWordsText ? `本章 ${chapterWordsText}` : null,
    chapterTimeText,
    locationText,
  ]
    .filter(Boolean)
    .join(' · ');
  const scrubberPct = Math.round(scrubberValue / 10);
  const scrubberPreviewChapter = useMemo(() => {
    if (!spineHrefs.length) return currentLocator?.chapterTitle || '';
    const idx = Math.min(
      spineHrefs.length - 1,
      Math.max(0, Math.floor((scrubberValue / 1000) * spineHrefs.length)),
    );
    const href = spineHrefs[idx];
    const findInToc = (list: AdapterTocItem[]): string | null => {
      for (const item of list) {
        if (normalizeRelHref(item.href) === href) return item.title;
        if (item.children.length) {
          const nested = findInToc(item.children);
          if (nested) return nested;
        }
      }
      return null;
    };
    return findInToc(tocItems) || `第 ${idx + 1} / ${spineHrefs.length} 节`;
  }, [currentLocator?.chapterTitle, scrubberValue, spineHrefs, tocItems]);

  const readerThemeStyle = {
    '--r-bg': activeThemeTokens.bg,
    '--r-chrome': activeThemeTokens.chrome,
    '--r-surface': activeThemeTokens.surface,
    '--r-subtle': activeThemeTokens.subtle,
    '--r-border': activeThemeTokens.border,
    '--r-ink': activeThemeTokens.ink,
    '--r-tr': activeThemeTokens.tr,
    '--r-muted': activeThemeTokens.muted,
    '--r-accent': activeThemeTokens.accent,
    '--r-accent-soft': activeThemeTokens.accentSoft,
  } as React.CSSProperties;

  // ==========================================================================
  // Render
  // ==========================================================================

  return (
    <div
      className="relative flex h-full w-full flex-col overflow-hidden select-none"
      style={{
        ...readerThemeStyle,
        backgroundColor: 'var(--r-bg)',
        color: 'var(--r-ink)',
      }}
    >
      {/* Desktop Top Hover Strip (44px) to reveal chrome in immersive mode */}
      {!isMobile && immersive && (
        <div
          className="absolute inset-x-0 top-0 z-30 h-[44px]"
          onMouseEnter={() => useReaderStore.getState().setImmersive(false)}
        />
      )}

      {/* ================================================================
          AUTO-HIDING FROSTED TOP CHROME
         ================================================================ */}
      <header
        className="absolute inset-x-0 top-0 z-40 border-b backdrop-blur-md transition-all duration-200"
        style={{
          backgroundColor: 'var(--r-chrome)',
          borderColor: 'var(--r-border)',
          transform: immersive ? 'translateY(-105%)' : 'translateY(0)',
          opacity: immersive ? 0 : 1,
          pointerEvents: immersive ? 'none' : 'auto',
        }}
      >
        <div className="flex h-[52px] items-center justify-between gap-2 px-3 md:px-4">
          {/* Left: Back + Title / Chapter */}
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <button
              type="button"
              onClick={() => navigate({ to: '/' })}
              title="返回书库"
              className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg transition-colors hover:bg-[var(--r-subtle)]"
              style={{ color: 'var(--r-tr)' }}
            >
              <ArrowLeft className="h-4 w-4" />
            </button>
            <div className="min-w-0">
              <div className="font-editorial truncate text-[13.5px] font-semibold leading-tight">
                {bookDetail?.title || '正在加载…'}
              </div>
              <div
                className="truncate text-[11px] leading-tight"
                style={{ color: 'var(--r-muted)' }}
              >
                {currentLocator?.chapterTitle || bookDetail?.authors || ''}
              </div>
            </div>
          </div>

          {/* Center (Desktop): 3-Mode Bilingual Segmented Control */}
          {!isMobile && (
            <div className="flex items-center gap-2">
              <div
                className="inline-flex items-center gap-0.5 rounded-[10px] border p-[3px]"
                style={{
                  backgroundColor: 'var(--r-subtle)',
                  borderColor: 'var(--r-border)',
                }}
                role="tablist"
                aria-label="双语阅读模式"
              >
                {MODE_OPTIONS.map((opt) => {
                  const active = bilingualMode === opt.id;
                  return (
                    <button
                      key={opt.id}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      title={`${opt.label} (快捷键 ${opt.keyHint})`}
                      onClick={() => void handleSetBilingualMode(opt.id)}
                      className="rounded-[7px] px-3 py-1 text-[12.5px] font-medium transition-all"
                      style={{
                        backgroundColor: active ? 'var(--r-surface)' : 'transparent',
                        color: active ? 'var(--r-ink)' : 'var(--r-tr)',
                        boxShadow: active ? '0 1px 3px rgba(0,0,0,0.09)' : 'none',
                      }}
                    >
                      {opt.label}
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {/* Right: 4 Drawer Icon Buttons */}
          <div className="flex flex-1 items-center justify-end gap-0.5 md:gap-1">
            {(
              [
                { id: 'toc', icon: List, title: '目录 (C)', badge: null },
                {
                  id: 'highlights',
                  icon: BookMarked,
                  title: '划线与笔记 (N)',
                  badge: highlights.length > 0 ? highlights.length : null,
                },
                {
                  id: 'glossary',
                  icon: Languages,
                  title: '本书术语表 (G)',
                  badge: glossaryDirty ? '!' : glossary.length > 0 ? glossary.length : null,
                },
              ] as const
            ).map((btn) => {
              const Icon = btn.icon;
              const active = activeDrawer === btn.id;
              return (
                <button
                  key={btn.id}
                  type="button"
                  title={btn.title}
                  onClick={() => useReaderStore.getState().toggleDrawer(btn.id)}
                  className="relative inline-flex h-8 w-8 items-center justify-center rounded-lg transition-colors"
                  style={{
                    backgroundColor: active ? 'var(--r-accent-soft)' : 'transparent',
                    color: active ? 'var(--r-accent)' : 'var(--r-tr)',
                  }}
                >
                  <Icon className="h-4 w-4" />
                  {btn.badge !== null && (
                    <span
                      className="absolute -top-0.5 -right-0.5 flex h-3.5 min-w-[14px] items-center justify-center rounded-full px-1 text-[9px] font-semibold"
                      style={{
                        backgroundColor:
                          btn.badge === '!' ? 'var(--r-accent)' : 'var(--r-subtle)',
                        color: btn.badge === '!' ? '#FAF8F4' : 'var(--r-tr)',
                      }}
                    >
                      {btn.badge}
                    </span>
                  )}
                </button>
              );
            })}

            <button
              type="button"
              title={
                isScrollLayout
                  ? '当前连续滚动，点击切换分页模式'
                  : '当前分页模式，点击切换连续滚动'
              }
              onClick={() => updatePref('layout', isScrollLayout ? 'single' : 'scroll')}
              className="inline-flex h-8 items-center justify-center gap-1 rounded-lg px-2 text-[12px] font-medium transition-colors hover:bg-[var(--r-subtle)]"
              style={{
                backgroundColor: isScrollLayout ? 'var(--r-accent-soft)' : 'transparent',
                color: isScrollLayout ? 'var(--r-accent)' : 'var(--r-tr)',
              }}
            >
              {isScrollLayout ? (
                <ScrollText className="h-3.5 w-3.5" />
              ) : (
                <BookOpen className="h-3.5 w-3.5" />
              )}
              {!isMobile && <span>{isScrollLayout ? '滚动' : '分页'}</span>}
            </button>

            <button
              type="button"
              title="排版与外观 (A)"
              onClick={() => useReaderStore.getState().toggleDrawer('appearance')}
              className="font-editorial inline-flex h-8 w-8 items-center justify-center rounded-lg text-[13.5px] font-semibold transition-colors"
              style={{
                backgroundColor:
                  activeDrawer === 'appearance' ? 'var(--r-accent-soft)' : 'transparent',
                color:
                  activeDrawer === 'appearance' ? 'var(--r-accent)' : 'var(--r-tr)',
              }}
            >
              Aa
            </button>
          </div>
        </div>

        {/* Mobile Second Row: Full-Width 3-Mode Segmented Control */}
        {isMobile && (
          <div className="flex items-center gap-1.5 px-3 pb-2">
            <div
              className="grid flex-1 grid-cols-3 gap-0.5 rounded-[9px] border p-[2.5px]"
              style={{
                backgroundColor: 'var(--r-subtle)',
                borderColor: 'var(--r-border)',
              }}
              role="tablist"
              aria-label="双语阅读模式"
            >
              {MODE_OPTIONS.map((opt) => {
                const active = bilingualMode === opt.id;
                return (
                  <button
                    key={opt.id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    onClick={() => void handleSetBilingualMode(opt.id)}
                    className="rounded-[6px] py-1 text-center text-[12px] font-medium transition-all"
                    style={{
                      backgroundColor: active ? 'var(--r-surface)' : 'transparent',
                      color: active ? 'var(--r-ink)' : 'var(--r-tr)',
                      boxShadow: active ? '0 1px 2px rgba(0,0,0,0.08)' : 'none',
                    }}
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>
          </div>
        )}
      </header>

      {/* ================================================================
          MAIN FOLIATE-JS READING CANVAS (NEVER SQUISHED BY DRAWERS)
         ================================================================ */}
      <main className="relative flex-1 overflow-hidden">
        <div ref={viewportRef} className="h-full w-full" />

        {/* Desktop Subtle Side Page Turn Buttons (Paginated mode only) */}
        {!isMobile && toReaderLayout(prefs.layout) !== 'scroll' && !bookLoading && !bookError && (
          <>
            <button
              type="button"
              aria-label="上一页"
              onClick={() => void adapterRef.current?.prev()}
              className="group absolute inset-y-16 left-1 z-20 flex w-10 items-center justify-center rounded-xl opacity-0 transition-opacity hover:opacity-100 focus:opacity-100"
              style={{ color: 'var(--r-muted)' }}
            >
              <span
                className="flex h-9 w-9 items-center justify-center rounded-full border shadow-sm"
                style={{
                  backgroundColor: 'var(--r-surface)',
                  borderColor: 'var(--r-border)',
                }}
              >
                <ChevronLeft className="h-4 w-4" />
              </span>
            </button>
            <button
              type="button"
              aria-label="下一页"
              onClick={() => void adapterRef.current?.next()}
              className="group absolute inset-y-16 right-1 z-20 flex w-10 items-center justify-center rounded-xl opacity-0 transition-opacity hover:opacity-100 focus:opacity-100"
              style={{ color: 'var(--r-muted)' }}
            >
              <span
                className="flex h-9 w-9 items-center justify-center rounded-full border shadow-sm"
                style={{
                  backgroundColor: 'var(--r-surface)',
                  borderColor: 'var(--r-border)',
                }}
              >
                <ChevronRight className="h-4 w-4" />
              </span>
            </button>
          </>
        )}

        {/* Subtle Floating Chapter Switch Bar in Continuous Scroll Mode */}
        {showScrollChapterBar && (
          <div
            className="fixed left-1/2 z-36 flex -translate-x-1/2 items-center gap-1.5 rounded-full border px-2 py-1 text-[12px] shadow-md backdrop-blur-md transition-all duration-200"
            style={{
              bottom: immersive ? 26 : 64,
              backgroundColor: 'var(--r-chrome)',
              borderColor: 'var(--r-border)',
              color: 'var(--r-ink)',
            }}
          >
            <button
              type="button"
              disabled={!hasPrevChapter}
              onClick={() => void adapterRef.current?.prevChapter()}
              className="inline-flex items-center gap-1 rounded-full px-2.5 py-1 font-medium transition-colors hover:bg-[var(--r-subtle)] disabled:opacity-35"
              style={{ color: 'var(--r-tr)' }}
            >
              <ChevronLeft className="h-3.5 w-3.5" />
              上一章
            </button>
            <span
              className="px-1 text-[11px] tabular-nums"
              style={{ color: 'var(--r-muted)' }}
            >
              {(currentLocator?.sectionIndex ?? 0) + 1}/{currentLocator?.sectionCount ?? 1}
            </span>
            <button
              type="button"
              disabled={!hasNextChapter}
              onClick={() => void adapterRef.current?.nextChapter()}
              className="inline-flex items-center gap-1 rounded-full px-2.5 py-1 font-medium transition-colors disabled:opacity-35"
              style={
                hasNextChapter && (currentLocator?.progression ?? 0) >= 0.85
                  ? { backgroundColor: 'var(--r-accent)', color: '#FAF8F4' }
                  : { color: 'var(--r-tr)' }
              }
            >
              下一章
              <ChevronRight className="h-3.5 w-3.5" />
            </button>
          </div>
        )}

        {/* Loading Overlay */}
        {bookLoading && (
          <div
            className="absolute inset-0 z-25 flex flex-col items-center justify-center gap-3"
            style={{ backgroundColor: 'var(--r-bg)' }}
          >
            <div
              className="h-7 w-7 animate-spin rounded-full border-2 border-t-transparent"
              style={{ borderColor: 'var(--r-accent)', borderTopColor: 'transparent' }}
            />
            <div className="text-[13px]" style={{ color: 'var(--r-muted)' }}>
              正在打开《{bookDetail?.title || '电子书'}》…
            </div>
          </div>
        )}

        {/* Error State */}
        {bookError && (
          <div
            className="absolute inset-0 z-25 flex items-center justify-center p-6"
            style={{ backgroundColor: 'var(--r-bg)' }}
          >
            <div
              className="max-w-md rounded-2xl border p-6 text-center shadow-sm"
              style={{
                backgroundColor: 'var(--r-surface)',
                borderColor: 'var(--r-border)',
              }}
            >
              <div className="font-editorial text-[17px] font-semibold">无法渲染电子书</div>
              <p className="mt-2 text-[13px]" style={{ color: 'var(--r-tr)' }}>
                {bookError}
              </p>
              <button
                type="button"
                onClick={() => navigate({ to: '/' })}
                className="mt-4 rounded-lg px-4 py-2 text-[13px] font-medium"
                style={{
                  backgroundColor: 'var(--r-accent)',
                  color: '#FAF8F4',
                }}
              >
                返回书库
              </button>
            </div>
          </div>
        )}
      </main>

      {/* ================================================================
          FLOATING READ-ONLY TRANSLATION CACHE / GLOSSARY STATUS PILL
         ================================================================ */}
      <ChapterCacheNoticePill
        cacheStatus={chapterCacheStatus}
        activeJob={bookDetail?.active_translation_job ?? null}
        glossaryDirty={glossaryDirty}
        bilingualMode={bilingualMode}
        immersive={immersive}
        extraBottomOffset={showScrollChapterBar ? 44 : 0}
        isAdmin={isAdmin}
        onDismissCache={() => useReaderStore.getState().dismissChapterCacheNotice()}
        onDismissGlossary={() => useReaderStore.getState().setGlossaryDirty(false)}
        onGoAdminBooks={() =>
          navigate({
            to: '/admin',
            search: { tab: 'books' },
          })
        }
      />

      {/* ================================================================
          5-SECOND UNDO JUMP PILL
         ================================================================ */}
      {previousJumpLocator && (
        <div
          className="fixed left-4 z-40 flex items-center gap-2.5 rounded-full px-3.5 py-2 text-[12px] shadow-lg transition-all"
          style={{
            bottom: immersive ? 24 : 74,
            backgroundColor: '#23201C',
            color: '#FAF8F4',
          }}
        >
          <span className="opacity-80">已跳转位置</span>
          <button
            type="button"
            onClick={() => void handleUndoJump()}
            className="inline-flex items-center gap-1 font-semibold"
            style={{ color: '#F5C396' }}
          >
            <RotateCcw className="h-3 w-3" />
            回到上一位置
          </button>
        </div>
      )}

      {/* ================================================================
          MINIMAL SUBTLE FOOTER IN IMMERSIVE MODE (tap right readout to cycle)
         ================================================================ */}
      {showImmersiveFooter && (
        <div
          className="pointer-events-none absolute inset-x-5 bottom-2 z-20 flex items-center justify-between gap-3 text-[11px] transition-opacity duration-200"
          style={{
            color: 'var(--r-muted)',
            opacity: immersive ? 0.78 : 0,
          }}
        >
          <span className="max-w-[52%] truncate">
            {currentLocator?.chapterTitle || bookDetail?.title || ''}
          </span>
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              cycleFooterMetric();
            }}
            title="轻点切换：页码 / 字数与时长 / 全书位置"
            className="shrink-0 rounded px-1 py-0.5 tabular-nums transition-opacity hover:opacity-100"
            style={{
              color: 'var(--r-muted)',
              pointerEvents: immersive ? 'auto' : 'none',
            }}
          >
            {immersiveRightLabel}
          </button>
        </div>
      )}

      {/* ================================================================
          AUTO-HIDING BOTTOM PROGRESS BAR
         ================================================================ */}
      <footer
        className="absolute inset-x-0 bottom-0 z-40 border-t px-4 py-2.5 backdrop-blur-md transition-all duration-200"
        style={{
          backgroundColor: 'var(--r-chrome)',
          borderColor: 'var(--r-border)',
          transform: immersive ? 'translateY(105%)' : 'translateY(0)',
          opacity: immersive ? 0 : 1,
          pointerEvents: immersive ? 'none' : 'auto',
        }}
      >
        <div className="mx-auto max-w-[780px]">
          <div
            className="mb-1.5 flex flex-wrap items-center justify-between gap-x-3 gap-y-0.5 text-[11px] tabular-nums"
            style={{ color: 'var(--r-muted)' }}
          >
            <span className="min-w-0 truncate">
              {[currentLocator?.chapterTitle || bookDetail?.title || '', chapterPageText, printPageFull]
                .filter(Boolean)
                .join(' · ')}
            </span>
            {footerMetaRight && <span className="shrink-0">{footerMetaRight}</span>}
          </div>
          <div className="relative flex items-center gap-2.5">
            {/* Scrubber Live Preview Bubble */}
            {scrubberDragging && (
              <div
                className="pointer-events-none absolute -top-12 left-1/2 -translate-x-1/2 whitespace-nowrap rounded-full border px-3 py-1 text-[11.5px] shadow-md"
                style={{
                  backgroundColor: 'var(--r-surface)',
                  borderColor: 'var(--r-border)',
                  color: 'var(--r-ink)',
                }}
              >
                {scrubberPreviewChapter} · <strong>{scrubberPct}%</strong>
              </div>
            )}

            <button
              type="button"
              onClick={() => void adapterRef.current?.prevChapter()}
              disabled={(currentLocator?.sectionIndex ?? 0) <= 0}
              className="shrink-0 rounded-md px-2 py-1 text-[12px] transition-colors hover:bg-[var(--r-subtle)] disabled:opacity-35"
              style={{ color: 'var(--r-tr)' }}
            >
              上一章
            </button>

            <input
              type="range"
              min={0}
              max={1000}
              value={scrubberValue}
              aria-label="全书阅读进度"
              onPointerDown={() => setScrubberDragging(true)}
              onChange={(e) => setScrubberValue(Number(e.target.value))}
              onPointerUp={() => {
                setScrubberDragging(false);
                void handleJumpWithUndo({ fraction: scrubberValue / 1000 });
              }}
              onKeyUp={() => {
                void handleJumpWithUndo({ fraction: scrubberValue / 1000 });
              }}
              className="h-1.5 flex-1 cursor-pointer accent-[var(--r-accent)]"
            />

            <span
              className="min-w-[44px] text-right text-[12px] tabular-nums"
              style={{ color: 'var(--r-muted)' }}
            >
              {scrubberDragging ? scrubberPct : totalPct}%
            </span>

            <button
              type="button"
              onClick={() => void adapterRef.current?.nextChapter()}
              disabled={
                currentLocator != null &&
                currentLocator.sectionIndex >= currentLocator.sectionCount - 1
              }
              className="shrink-0 rounded-md px-2 py-1 text-[12px] transition-colors hover:bg-[var(--r-subtle)] disabled:opacity-35"
              style={{ color: 'var(--r-tr)' }}
            >
              下一章
            </button>
          </div>
        </div>
      </footer>

      {/* ================================================================
          SELECTION POPOVER (Desktop Anchored) / MOBILE BOTTOM DOCK + HALF-SHEET
         ================================================================ */}
      {selection && (
        <SelectionOverlay
          selection={selection}
          isMobile={isMobile}
          isAdmin={isAdmin}
          onApplyColor={(c) => void handleApplyHighlightColor(c)}
          onOpenPanel={(panel) => useReaderStore.getState().patchSelection({ panel })}
          onTriggerAi={() => void handleTriggerAiLookup()}
          onSaveNote={(note) => void handleSaveSelectionNote(note)}
          onSaveGlossary={() => void handleSaveSelectionGlossary()}
          onDeleteHighlight={(id) => void handleDeleteHighlight(id)}
          onCopy={(txt, label) => {
            navigator.clipboard?.writeText(txt).then(
              () => pushToast(label, 'success'),
              () => pushToast('复制失败', 'error'),
            );
          }}
          onGoAiSettings={() => {
            closeSelection();
            navigate({
              to: isAdmin ? '/admin' : '/settings',
              search: { tab: 'ai' },
            });
          }}
          onClose={closeSelection}
        />
      )}

      {/* ================================================================
          OVERLAY DRAWERS (Desktop Right 364px / Mobile 78vh Bottom Sheet)
         ================================================================ */}
      {activeDrawer && (
        <div
          className="fixed inset-0 z-45 transition-opacity"
          style={{ backgroundColor: 'rgba(22, 20, 17, 0.22)' }}
          onClick={() => useReaderStore.getState().setActiveDrawer(null)}
        />
      )}

      <aside
        aria-label="阅读器侧边面板"
        className={
          isMobile
            ? 'fixed inset-x-0 bottom-0 z-50 flex h-[78vh] flex-col rounded-t-2xl border-t shadow-2xl transition-transform duration-200'
            : 'fixed inset-y-0 right-0 z-50 flex w-[364px] max-w-full flex-col border-l shadow-2xl transition-transform duration-200'
        }
        style={{
          backgroundColor: 'var(--r-surface)',
          borderColor: 'var(--r-border)',
          color: 'var(--r-ink)',
          transform: activeDrawer
            ? 'translate3d(0,0,0)'
            : isMobile
              ? 'translate3d(0,104%,0)'
              : 'translate3d(104%,0,0)',
          pointerEvents: activeDrawer ? 'auto' : 'none',
        }}
      >
        {isMobile && (
          <div
            className="mx-auto mt-2.5 h-1 w-10 rounded-full"
            style={{ backgroundColor: 'var(--r-border)' }}
          />
        )}

        <div
          className="flex items-center justify-between border-b px-4 py-3.5"
          style={{ borderColor: 'var(--r-border)' }}
        >
          <span className="text-[14.5px] font-semibold">
            {activeDrawer === 'toc' && '章节目录'}
            {activeDrawer === 'highlights' && `划线与笔记 (${highlights.length})`}
            {activeDrawer === 'glossary' && `本书术语表 (${glossary.length})`}
            {activeDrawer === 'appearance' && '排版与外观'}
          </span>
          <button
            type="button"
            onClick={() => useReaderStore.getState().setActiveDrawer(null)}
            className="inline-flex h-7 w-7 items-center justify-center rounded-lg hover:bg-[var(--r-subtle)]"
            style={{ color: 'var(--r-muted)' }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex-1 overflow-y-auto px-4 py-3.5 select-text">
          {activeDrawer === 'toc' && (
            <TocDrawerBody
              items={tocItems}
              currentHref={currentSpineHref}
              cachedHrefs={cachedHrefSet}
              onSelect={(href) => {
                void handleJumpWithUndo(href);
                if (isMobile) useReaderStore.getState().setActiveDrawer(null);
              }}
            />
          )}

          {activeDrawer === 'highlights' && (
            <HighlightsDrawerBody
              highlights={highlights}
              colorFilter={highlightColorFilter}
              searchQuery={highlightSearch}
              onFilterColor={(c) => useReaderStore.getState().setHighlightColorFilter(c)}
              onSearchChange={(q) => useReaderStore.getState().setHighlightSearch(q)}
              onJump={(hl) => {
                recordUndoSnapshot();
                void adapterRef.current?.goToHighlight(hl);
                if (isMobile) useReaderStore.getState().setActiveDrawer(null);
              }}
              onEditNote={async (id, note, color) => {
                try {
                  await api.updateHighlight(id, { note, color });
                  await refetchHighlights();
                  pushToast('笔记已更新', 'success');
                } catch (err) {
                  pushToast(err instanceof Error ? err.message : '更新失败', 'error');
                }
              }}
              onDelete={(id) => void handleDeleteHighlight(id)}
              onExportMarkdown={() => void handleOpenMarkdownExport()}
            />
          )}

          {activeDrawer === 'glossary' && (
            <GlossaryDrawerBody
              entries={glossary}
              glossaryDirty={glossaryDirty}
              isAdmin={isAdmin}
              onAdd={async (source, target, locked) => {
                try {
                  await api.createGlossaryTerm(bookId, {
                    source_term: source,
                    target_term: target,
                    status: locked ? 'locked' : 'confirmed',
                  });
                  await refetchGlossary();
                  queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
                  useReaderStore.getState().setGlossaryDirty(true);
                  pushToast(`已添加术语：${source} → ${target}（管理员可在后台重新翻译生效）`, 'success');
                } catch (err) {
                  pushToast(err instanceof Error ? err.message : '添加失败', 'error');
                }
              }}
              onUpdate={async (entryId, patch) => {
                try {
                  await api.updateGlossaryTerm(bookId, entryId, patch);
                  await refetchGlossary();
                  useReaderStore.getState().setGlossaryDirty(true);
                } catch (err) {
                  pushToast(err instanceof Error ? err.message : '更新术语失败', 'error');
                }
              }}
              onDelete={async (entryId) => {
                try {
                  await api.deleteGlossaryTerm(bookId, entryId);
                  await refetchGlossary();
                  queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
                  useReaderStore.getState().setGlossaryDirty(true);
                  pushToast('已删除术语');
                } catch (err) {
                  pushToast(err instanceof Error ? err.message : '删除失败', 'error');
                }
              }}
              onGoAdminBooks={() => {
                useReaderStore.getState().setActiveDrawer(null);
                navigate({ to: '/admin', search: { tab: 'books' } });
              }}
            />
          )}

          {activeDrawer === 'appearance' && (
            <AppearanceDrawerBody
              prefs={prefs}
              isMobile={isMobile}
              trScale={trScale}
              trOpacity={trOpacity}
              showImmersiveFooter={showImmersiveFooter}
              onUpdatePref={updatePref}
              onChangeTrScale={setTrScale}
              onChangeTrOpacity={setTrOpacity}
              onToggleFooter={(v) => useReaderStore.getState().setShowImmersiveFooter(v)}
            />
          )}
        </div>
      </aside>

      {/* ================================================================
          OBSIDIAN MARKDOWN EXPORT PREVIEW MODAL
         ================================================================ */}
      {exportModalOpen && (
        <div
          className="fixed inset-0 z-70 flex items-center justify-center p-4 backdrop-blur-xs"
          style={{ backgroundColor: 'rgba(20, 18, 15, 0.48)' }}
          onClick={() => setExportModalOpen(false)}
        >
          <div
            className="flex max-h-[82vh] w-full max-w-[580px] flex-col overflow-hidden rounded-2xl border shadow-2xl"
            style={{
              backgroundColor: 'var(--r-surface)',
              borderColor: 'var(--r-border)',
              color: 'var(--r-ink)',
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <div
              className="flex items-center justify-between border-b px-5 py-3.5"
              style={{ borderColor: 'var(--r-border)' }}
            >
              <div className="flex items-center gap-2 text-[14.5px] font-semibold">
                <FileText className="h-4 w-4" style={{ color: 'var(--r-accent)' }} />
                导出 Obsidian Markdown 笔记
              </div>
              <button
                type="button"
                onClick={() => setExportModalOpen(false)}
                className="inline-flex h-7 w-7 items-center justify-center rounded-lg hover:bg-[var(--r-subtle)]"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <div className="flex-1 overflow-y-auto p-4 select-text">
              {exportLoading ? (
                <div className="py-12 text-center text-[13px]" style={{ color: 'var(--r-muted)' }}>
                  正在生成 Obsidian Markdown…
                </div>
              ) : (
                <pre
                  className="overflow-x-auto whitespace-pre-wrap rounded-xl border p-3.5 font-mono text-[12px] leading-relaxed"
                  style={{
                    backgroundColor: 'var(--r-bg)',
                    borderColor: 'var(--r-border)',
                  }}
                >
                  {exportMarkdown}
                </pre>
              )}
            </div>

            <div
              className="flex items-center justify-end gap-2 border-t px-5 py-3"
              style={{
                borderColor: 'var(--r-border)',
                backgroundColor: 'var(--r-bg)',
              }}
            >
              <button
                type="button"
                disabled={exportLoading || !exportMarkdown}
                onClick={() => {
                  navigator.clipboard?.writeText(exportMarkdown).then(
                    () => pushToast('已复制 Obsidian Markdown 到剪贴板', 'success'),
                    () => pushToast('复制失败', 'error'),
                  );
                }}
                className="inline-flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-[12.5px] font-medium hover:bg-[var(--r-subtle)] disabled:opacity-40"
                style={{
                  backgroundColor: 'var(--r-surface)',
                  borderColor: 'var(--r-border)',
                }}
              >
                <Copy className="h-3.5 w-3.5" />
                复制 Markdown
              </button>
              <button
                type="button"
                disabled={exportLoading || !exportMarkdown}
                onClick={handleDownloadMarkdown}
                className="inline-flex items-center gap-1.5 rounded-lg px-3.5 py-1.5 text-[12.5px] font-medium disabled:opacity-40"
                style={{
                  backgroundColor: 'var(--r-accent)',
                  color: '#FAF8F4',
                }}
              >
                <Download className="h-3.5 w-3.5" />
                下载 .md 文件
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

// ============================================================================
// Subcomponent: Floating Read-Only Translation Cache & Glossary Notice Pill
// ============================================================================

type ReaderActiveJob = ActiveTranslationJobSummary & {
  total_blocks?: number | null;
  completed_blocks?: number | null;
  current_chapter_href?: string | null;
  current_chapter_title?: string | null;
};

function ChapterCacheNoticePill(props: {
  cacheStatus: ChapterCacheStatus | null;
  activeJob: ReaderActiveJob | null;
  glossaryDirty: boolean;
  bilingualMode: BilingualMode;
  immersive: boolean;
  extraBottomOffset?: number;
  isAdmin: boolean;
  onDismissCache: () => void;
  onDismissGlossary: () => void;
  onGoAdminBooks: () => void;
}) {
  const {
    cacheStatus,
    activeJob,
    glossaryDirty,
    bilingualMode,
    immersive,
    extraBottomOffset = 0,
    isAdmin,
    onDismissCache,
    onDismissGlossary,
    onGoAdminBooks,
  } = props;

  if (bilingualMode === 'original') return null;

  const bottomOffset = (immersive ? 28 : 68) + extraBottomOffset;
  const jobActive = activeJob?.status === 'running' || activeJob?.status === 'queued';
  const needsCacheNotice =
    cacheStatus &&
    !cacheStatus.dismissed &&
    (cacheStatus.state === 'uncached' || cacheStatus.state === 'partial');

  if (needsCacheNotice) {
    if (jobActive && activeJob) {
      const activeJobHref = activeJob.current_chapter_href
        ? normalizeRelHref(activeJob.current_chapter_href)
        : '';
      const isCurrentChapterTranslating =
        activeJob.status === 'running' &&
        ((Boolean(activeJobHref) && activeJobHref === cacheStatus.spineHref) ||
          cacheStatus.state === 'partial');
      const totalBookBlocks = activeJob.total_blocks ?? 0;
      const completedBookBlocks = activeJob.completed_blocks ?? 0;
      const bookPct =
        totalBookBlocks > 0
          ? Math.min(100, Math.round((completedBookBlocks / totalBookBlocks) * 100))
          : null;

      return (
        <div
          className="fixed left-1/2 z-38 flex max-w-[calc(100vw-24px)] -translate-x-1/2 items-center gap-2.5 rounded-full border px-3.5 py-1.5 text-[12.5px] shadow-md transition-all duration-200"
          style={{
            bottom: bottomOffset,
            backgroundColor: 'var(--r-surface)',
            borderColor: 'var(--r-border)',
          }}
        >
          <span
            className="h-2 w-2 shrink-0 animate-pulse rounded-full"
            style={{ backgroundColor: 'var(--r-accent)' }}
          />
          <span className="truncate">
            {isCurrentChapterTranslating && cacheStatus.totalCount > 0 ? (
              <>
                本章后台生成中（
                <strong className="tabular-nums">
                  {cacheStatus.cachedCount}/{cacheStatus.totalCount}
                </strong>{' '}
                段）
              </>
            ) : activeJob.status === 'running' && bookPct !== null ? (
              <>
                后台整书翻译中（<strong className="tabular-nums">{bookPct}%</strong>
                {activeJob.current_chapter_title
                  ? ` · 正翻 ${activeJob.current_chapter_title}`
                  : ''}
                ）
              </>
            ) : (
              <>
                {activeJob.status === 'queued' ? '后台翻译排队中' : '后台整书翻译中'}（
                <strong className="tabular-nums">
                  {activeJob.completed_chapters}/{activeJob.total_chapters}
                </strong>{' '}
                章
                {activeJob.current_chapter_title
                  ? ` · 正翻 ${activeJob.current_chapter_title}`
                  : ''}
                ）
              </>
            )}
          </span>
          <button
            type="button"
            onClick={onDismissCache}
            title="暂时隐藏提示"
            style={{ color: 'var(--r-muted)' }}
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      );
    }

    return (
      <div
        className="fixed left-1/2 z-38 flex max-w-[calc(100vw-24px)] -translate-x-1/2 items-center gap-2.5 rounded-full border px-3.5 py-1.5 text-[12.5px] shadow-md transition-all duration-200"
        style={{
          bottom: bottomOffset,
          backgroundColor: 'var(--r-surface)',
          borderColor: 'var(--r-border)',
        }}
      >
        <span className="truncate" style={{ color: 'var(--r-tr)' }}>
          {isAdmin
            ? cacheStatus.state === 'partial'
              ? `本章仅有部分译文缓存（${cacheStatus.cachedCount}/${cacheStatus.totalCount} 段）`
              : '本章暂无译文缓存'
            : cacheStatus.state === 'partial'
              ? '本章译文尚未完整缓存，请联系管理员在后台翻译'
              : '本章暂无译文，请联系管理员在后台翻译'}
        </span>
        {isAdmin && (
          <button
            type="button"
            onClick={onGoAdminBooks}
            className="inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-0.5 text-[11.5px] font-medium transition-opacity hover:opacity-85"
            style={{
              backgroundColor: 'var(--r-accent-soft)',
              color: 'var(--r-accent)',
            }}
          >
            前往管理后台翻译
            <ArrowRight className="h-3 w-3" />
          </button>
        )}
        <button
          type="button"
          onClick={onDismissCache}
          style={{ color: 'var(--r-muted)' }}
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>
    );
  }

  if (glossaryDirty) {
    return (
      <div
        className="fixed left-1/2 z-38 flex max-w-[calc(100vw-24px)] -translate-x-1/2 items-center gap-2.5 rounded-full border px-3.5 py-1.5 text-[12.5px] shadow-md transition-all"
        style={{
          bottom: bottomOffset,
          backgroundColor: 'var(--r-surface)',
          borderColor: 'var(--r-border)',
        }}
      >
        <span className="truncate" style={{ color: 'var(--r-tr)' }}>
          术语已更新，管理员可在后台重新翻译生效
        </span>
        {isAdmin && (
          <button
            type="button"
            onClick={onGoAdminBooks}
            className="inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-0.5 text-[11.5px] font-medium transition-opacity hover:opacity-85"
            style={{
              backgroundColor: 'var(--r-accent-soft)',
              color: 'var(--r-accent)',
            }}
          >
            前往后台
            <ArrowRight className="h-3 w-3" />
          </button>
        )}
        <button
          type="button"
          onClick={onDismissGlossary}
          style={{ color: 'var(--r-muted)' }}
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>
    );
  }

  return null;
}

// ============================================================================
// Subcomponent: Selection Overlay (Desktop Popover / Mobile Dock + Half-Sheet)
// ============================================================================

function SelectionOverlay(props: {
  selection: ReaderSelectionState;
  isMobile: boolean;
  isAdmin: boolean;
  onApplyColor: (color: HighlightColor) => void;
  onOpenPanel: (panel: ReaderSelectionState['panel']) => void;
  onTriggerAi: () => void;
  onSaveNote: (note?: string) => void;
  onSaveGlossary: () => void;
  onDeleteHighlight: (id: string) => void;
  onCopy: (text: string, label: string) => void;
  onGoAiSettings: () => void;
  onClose: () => void;
}) {
  const {
    selection,
    isMobile,
    isAdmin,
    onApplyColor,
    onOpenPanel,
    onTriggerAi,
    onSaveNote,
    onSaveGlossary,
    onDeleteHighlight,
    onCopy,
    onGoAiSettings,
    onClose,
  } = props;

  // Compute clamped desktop popover coordinates (never overflows viewport)
  const desktopStyle = useMemo<React.CSSProperties>(() => {
    if (isMobile) return {};
    const panelWidth = selection.panel ? 364 : 340;
    const vw = typeof window !== 'undefined' ? window.innerWidth : 1200;
    const vh = typeof window !== 'undefined' ? window.innerHeight : 800;

    const centerX = selection.rect.left + selection.rect.width / 2;
    const left = Math.max(12, Math.min(vw - panelWidth - 12, centerX - panelWidth / 2));

    const placeBelow = selection.rect.top < 96 || (Boolean(selection.panel) && selection.rect.top < 320);
    if (placeBelow) {
      const top = Math.min(vh - (selection.panel ? 340 : 64), selection.rect.bottom + 10);
      return { left, top: Math.max(58, top), width: panelWidth };
    }
    const bottom = Math.max(16, vh - selection.rect.top + 10);
    return { left, bottom, width: panelWidth };
  }, [isMobile, selection.panel, selection.rect]);

  const handleNoteKeyDown = (e: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
      e.preventDefault();
      onSaveNote();
    }
  };

  return (
    <div
      className={
        isMobile
          ? 'fixed inset-x-0 bottom-0 z-60 overflow-hidden rounded-t-2xl border-t shadow-2xl'
          : 'fixed z-60 overflow-hidden rounded-xl border shadow-2xl'
      }
      style={{
        ...desktopStyle,
        backgroundColor: '#23201C',
        color: '#FAF8F4',
        borderColor: 'rgba(255,255,255,0.12)',
      }}
      onClick={(e) => e.stopPropagation()}
    >
      {isMobile && (
        <div className="mx-auto mt-2 h-1 w-9 rounded-full bg-white/25" />
      )}

      {/* Action Bar (56px mobile dock / compact desktop bar) */}
      <div className="flex items-center justify-between gap-1 overflow-x-auto px-2.5 py-2">
        <div className="flex shrink-0 items-center gap-1.5">
          {COLOR_KEYS.map((ck) => {
            const info = HIGHLIGHT_COLORS[ck];
            const active = Boolean(selection.highlightId) && selection.color === ck;
            return (
              <button
                key={ck}
                type="button"
                title={`高亮：${info.label}`}
                onClick={() => onApplyColor(ck)}
                className="h-5 w-5 rounded-full border-2 transition-transform hover:scale-110"
                style={{
                  backgroundColor: info.dot,
                  borderColor: active ? '#FAF8F4' : 'transparent',
                }}
              />
            );
          })}
        </div>

        <div className="mx-1 h-4 w-px shrink-0 bg-white/15" />

        <div className="flex shrink-0 items-center gap-0.5">
          <button
            type="button"
            onClick={() => onOpenPanel(selection.panel === 'note' ? null : 'note')}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[12px] font-medium text-[#EFEAE0] hover:bg-white/10"
          >
            <Pencil className="h-3.5 w-3.5" />
            笔记
          </button>

          <button
            type="button"
            onClick={onTriggerAi}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[12px] font-medium text-[#F5C396] hover:bg-white/10"
          >
            <Sparkles className="h-3.5 w-3.5" />
            AI 释义
          </button>

          <button
            type="button"
            onClick={() =>
              onOpenPanel(selection.panel === 'glossary' ? null : 'glossary')
            }
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[12px] font-medium text-[#EFEAE0] hover:bg-white/10"
          >
            <Plus className="h-3.5 w-3.5" />
            术语
          </button>

          <button
            type="button"
            onClick={() => {
              onCopy(selection.quotedText, '已复制选中原文');
              onClose();
            }}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[12px] font-medium text-[#EFEAE0] hover:bg-white/10"
          >
            <Copy className="h-3.5 w-3.5" />
            复制
          </button>

          {selection.highlightId && (
            <button
              type="button"
              title="删除划线"
              onClick={() => onDeleteHighlight(selection.highlightId!)}
              className="inline-flex items-center rounded-md px-1.5 py-1 text-[12px] text-[#F29B95] hover:bg-white/10"
            >
              <Trash2 className="h-3.5 w-3.5" />
            </button>
          )}

          <button
            type="button"
            onClick={onClose}
            className="inline-flex items-center rounded-md p-1 text-white/65 hover:bg-white/10 hover:text-white"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Expanded In-Place Panel: AI Contextual Lookup */}
      {selection.panel === 'ai' && (
        <div
          className={
            isMobile
              ? 'max-h-[48vh] overflow-y-auto border-t p-4 select-text'
              : 'max-h-[340px] overflow-y-auto border-t p-3.5 select-text'
          }
          style={{
            backgroundColor: 'var(--r-surface)',
            color: 'var(--r-ink)',
            borderColor: 'var(--r-border)',
          }}
        >
          <div className="mb-2 flex items-center justify-between">
            <span
              className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium"
              style={{
                backgroundColor: 'var(--r-accent-soft)',
                color: 'var(--r-accent)',
              }}
            >
              <Sparkles className="h-3 w-3" />
              {selection.aiKind || 'AI 语境释义'}
            </span>
            {selection.aiStreaming && (
              <span className="text-[11px]" style={{ color: 'var(--r-muted)' }}>
                流式解析中…
              </span>
            )}
          </div>

          <div
            className="font-editorial mb-2.5 rounded-md border-l-2 px-2.5 py-1.5 text-[13px]"
            style={{
              backgroundColor: 'var(--r-bg)',
              borderLeftColor: 'var(--r-accent)',
              color: 'var(--r-tr)',
            }}
          >
            “
            {selection.quotedText.length > 100
              ? `${selection.quotedText.slice(0, 100)}…`
              : selection.quotedText}
            ”
          </div>

          {selection.aiNoKey ? (
            <div
              className="rounded-lg border p-3 text-[12.5px]"
              style={{
                backgroundColor: 'var(--r-bg)',
                borderColor: 'var(--r-border)',
              }}
            >
              <div>尚未配置 AI 划词释义接口。</div>
              <button
                type="button"
                onClick={onGoAiSettings}
                className="mt-2 rounded-md px-3 py-1 text-[12px] font-medium"
                style={{ backgroundColor: 'var(--r-accent)', color: '#FAF8F4' }}
              >
                {isAdmin ? '前往管理后台配置全局 AI' : '前往个人设置配置 AI'}
              </button>
            </div>
          ) : selection.aiError ? (
            <div className="rounded-lg bg-red-500/10 p-2.5 text-[12.5px] text-red-600">
              {selection.aiError}
              <button
                type="button"
                onClick={onTriggerAi}
                className="ml-2 underline"
              >
                重试
              </button>
            </div>
          ) : (
            <div className="mb-3 text-[13px]">
              {selection.aiText ? (
                renderMiniMarkdownNodes(selection.aiText)
              ) : (
                <span style={{ color: 'var(--r-muted)' }}>正在结合上下文解析…</span>
              )}
              {selection.aiStreaming && (
                <span className="ml-0.5 inline-block animate-pulse opacity-60">▌</span>
              )}
            </div>
          )}

          {selection.aiText && !selection.aiStreaming && (
            <div
              className="flex flex-wrap items-center gap-2 border-t pt-2.5"
              style={{ borderColor: 'var(--r-border)' }}
            >
              <button
                type="button"
                onClick={() => onSaveNote(selection.aiText)}
                className="rounded-md px-2.5 py-1 text-[12px] font-medium"
                style={{ backgroundColor: 'var(--r-accent)', color: '#FAF8F4' }}
              >
                存为划线笔记
              </button>
              <button
                type="button"
                onClick={() => onOpenPanel('glossary')}
                className="rounded-md border px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--r-subtle)]"
                style={{ borderColor: 'var(--r-border)' }}
              >
                加入术语表
              </button>
              <button
                type="button"
                onClick={() => onCopy(selection.aiText, '已复制 AI 释义')}
                className="rounded-md px-2 py-1 text-[12px] hover:bg-[var(--r-subtle)]"
                style={{ color: 'var(--r-tr)' }}
              >
                复制释义
              </button>
            </div>
          )}
        </div>
      )}

      {/* Expanded In-Place Panel: Highlight Note Editor */}
      {selection.panel === 'note' && (
        <div
          className={
            isMobile
              ? 'max-h-[48vh] overflow-y-auto border-t p-4 select-text'
              : 'border-t p-3.5 select-text'
          }
          style={{
            backgroundColor: 'var(--r-surface)',
            color: 'var(--r-ink)',
            borderColor: 'var(--r-border)',
          }}
        >
          <div className="mb-1.5 text-[12px]" style={{ color: 'var(--r-muted)' }}>
            为所选片段添加批注（支持 Obsidian Markdown 导出）
          </div>
          <textarea
            autoFocus
            value={selection.noteDraft}
            onChange={(e) =>
              useReaderStore.getState().patchSelection({ noteDraft: e.target.value })
            }
            onKeyDown={handleNoteKeyDown}
            rows={3}
            placeholder="写下你的批注、翻译商榷或思考…（⌘↵ 保存）"
            className="w-full resize-y rounded-lg border px-2.5 py-2 text-[13px] leading-relaxed outline-none focus:border-[var(--r-accent)]"
            style={{
              backgroundColor: 'var(--r-bg)',
              borderColor: 'var(--r-border)',
              color: 'var(--r-ink)',
            }}
          />
          <div className="mt-2.5 flex items-center justify-end gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-md px-2.5 py-1 text-[12px] hover:bg-[var(--r-subtle)]"
              style={{ color: 'var(--r-tr)' }}
            >
              取消
            </button>
            <button
              type="button"
              onClick={() => onSaveNote()}
              className="rounded-md px-3 py-1 text-[12px] font-medium"
              style={{ backgroundColor: 'var(--r-accent)', color: '#FAF8F4' }}
            >
              保存笔记
            </button>
          </div>
        </div>
      )}

      {/* Expanded In-Place Panel: Quick Glossary Entry */}
      {selection.panel === 'glossary' && (
        <div
          className={
            isMobile
              ? 'max-h-[48vh] overflow-y-auto border-t p-4 select-text'
              : 'border-t p-3.5 select-text'
          }
          style={{
            backgroundColor: 'var(--r-surface)',
            color: 'var(--r-ink)',
            borderColor: 'var(--r-border)',
          }}
        >
          <div className="mb-2.5 text-[12.5px] font-semibold">加入本书术语表</div>
          <div className="space-y-2">
            <div>
              <label
                className="mb-1 block text-[11.5px]"
                style={{ color: 'var(--r-muted)' }}
              >
                英文原词
              </label>
              <input
                type="text"
                value={selection.glossarySourceDraft}
                onChange={(e) =>
                  useReaderStore
                    .getState()
                    .patchSelection({ glossarySourceDraft: e.target.value })
                }
                className="w-full rounded-md border px-2.5 py-1.5 text-[13px] outline-none focus:border-[var(--r-accent)]"
                style={{
                  backgroundColor: 'var(--r-bg)',
                  borderColor: 'var(--r-border)',
                }}
              />
            </div>
            <div>
              <label
                className="mb-1 block text-[11.5px]"
                style={{ color: 'var(--r-muted)' }}
              >
                统一中文译名
              </label>
              <input
                autoFocus
                type="text"
                placeholder="输入译名，回车保存"
                value={selection.glossaryTargetDraft}
                onChange={(e) =>
                  useReaderStore
                    .getState()
                    .patchSelection({ glossaryTargetDraft: e.target.value })
                }
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    onSaveGlossary();
                  }
                }}
                className="w-full rounded-md border px-2.5 py-1.5 text-[13px] outline-none focus:border-[var(--r-accent)]"
                style={{
                  backgroundColor: 'var(--r-bg)',
                  borderColor: 'var(--r-border)',
                }}
              />
            </div>
            <label className="flex cursor-pointer items-center gap-1.5 text-[12px]">
              <input
                type="checkbox"
                checked={selection.glossaryStatusDraft === 'locked'}
                onChange={(e) =>
                  useReaderStore.getState().patchSelection({
                    glossaryStatusDraft: e.target.checked ? 'locked' : 'confirmed',
                  })
                }
                className="accent-[var(--r-accent)]"
              />
              <span>🔒 锁定强校验（译后机械核查防漂移）</span>
            </label>
          </div>
          <div className="mt-3 flex items-center justify-end gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-md px-2.5 py-1 text-[12px] hover:bg-[var(--r-subtle)]"
              style={{ color: 'var(--r-tr)' }}
            >
              取消
            </button>
            <button
              type="button"
              onClick={onSaveGlossary}
              className="rounded-md px-3 py-1 text-[12px] font-medium"
              style={{ backgroundColor: 'var(--r-accent)', color: '#FAF8F4' }}
            >
              保存并应用
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

// ============================================================================
// Drawer Bodies: TOC, Highlights, Glossary, Appearance
// ============================================================================

function TocDrawerBody(props: {
  items: AdapterTocItem[];
  currentHref: string;
  cachedHrefs: Set<string>;
  onSelect: (href: string) => void;
}) {
  const { items, currentHref, cachedHrefs, onSelect } = props;

  const renderTree = (list: AdapterTocItem[], depth = 0): React.ReactNode =>
    list.map((item, idx) => {
      const norm = normalizeRelHref(item.href);
      const isCurrent = Boolean(norm) && norm === currentHref;
      const isCached = Boolean(norm) && cachedHrefs.has(norm);
      return (
        <div key={`${item.href}-${idx}`}>
          <button
            type="button"
            onClick={() => item.href && onSelect(item.href)}
            className="flex w-full items-center justify-between gap-2 rounded-lg py-2 pr-2.5 text-left text-[13px] transition-colors hover:bg-[var(--r-subtle)]"
            style={{
              paddingLeft: `${10 + depth * 14}px`,
              backgroundColor: isCurrent ? 'var(--r-accent-soft)' : undefined,
              color: isCurrent ? 'var(--r-accent)' : 'var(--r-ink)',
              fontWeight: isCurrent ? 600 : 400,
            }}
          >
            <span className="truncate">{item.title}</span>
            {norm && (
              <span
                className="inline-flex shrink-0 items-center gap-1 text-[11px]"
                style={{ color: 'var(--r-muted)' }}
                title={isCached ? '已缓存译文（秒开）' : '尚未缓存译文（由管理员在后台翻译）'}
              >
                <span
                  className="inline-block h-2 w-2 rounded-full"
                  style={
                    isCached
                      ? { backgroundColor: 'var(--r-accent)' }
                      : { border: '1.5px solid var(--r-muted)' }
                  }
                />
              </span>
            )}
          </button>
          {item.children.length > 0 && renderTree(item.children, depth + 1)}
        </div>
      );
    });

  return (
    <div>
      <div
        className="mb-3 flex items-center gap-3 text-[11.5px]"
        style={{ color: 'var(--r-muted)' }}
      >
        <span className="inline-flex items-center gap-1.5">
          <span
            className="inline-block h-2 w-2 rounded-full"
            style={{ backgroundColor: 'var(--r-accent)' }}
          />
          已缓存译文
        </span>
        <span className="inline-flex items-center gap-1.5">
          <span
            className="inline-block h-2 w-2 rounded-full"
            style={{ border: '1.5px solid var(--r-muted)' }}
          />
          未译（后台翻译）
        </span>
      </div>
      {items.length === 0 ? (
        <div className="py-10 text-center text-[13px]" style={{ color: 'var(--r-muted)' }}>
          本书暂无目录项
        </div>
      ) : (
        <div className="space-y-0.5">{renderTree(items)}</div>
      )}
    </div>
  );
}

function HighlightsDrawerBody(props: {
  highlights: HighlightDto[];
  colorFilter: 'all' | HighlightColor;
  searchQuery: string;
  onFilterColor: (c: 'all' | HighlightColor) => void;
  onSearchChange: (q: string) => void;
  onJump: (hl: HighlightDto) => void;
  onEditNote: (id: string, note: string, color: string) => Promise<void>;
  onDelete: (id: string) => void;
  onExportMarkdown: () => void;
}) {
  const {
    highlights,
    colorFilter,
    searchQuery,
    onFilterColor,
    onSearchChange,
    onJump,
    onEditNote,
    onDelete,
    onExportMarkdown,
  } = props;

  const [editingId, setEditingId] = useState<string | null>(null);
  const [editDraft, setEditDraft] = useState('');

  const filtered = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return highlights.filter((h) => {
      if (colorFilter !== 'all' && h.color !== colorFilter) return false;
      if (
        q &&
        !h.quoted_text.toLowerCase().includes(q) &&
        !h.note.toLowerCase().includes(q) &&
        !h.chapter_title.toLowerCase().includes(q)
      ) {
        return false;
      }
      return true;
    });
  }, [colorFilter, highlights, searchQuery]);

  // Group by chapter_title / spine_href preserving order
  const groups = useMemo(() => {
    const map = new Map<string, { title: string; items: HighlightDto[] }>();
    for (const h of filtered) {
      const key = normalizeRelHref(h.spine_href) || h.chapter_title || '未分章节';
      const existing = map.get(key);
      if (existing) {
        existing.items.push(h);
      } else {
        map.set(key, {
          title: h.chapter_title || key,
          items: [h],
        });
      }
    }
    return Array.from(map.values());
  }, [filtered]);

  return (
    <div className="flex h-full flex-col">
      {/* Filter & Export Controls */}
      <div className="mb-3 space-y-2.5">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => onFilterColor('all')}
              className="rounded-full px-2.5 py-0.5 text-[11.5px] font-medium"
              style={{
                backgroundColor:
                  colorFilter === 'all' ? 'var(--r-accent-soft)' : 'var(--r-subtle)',
                color: colorFilter === 'all' ? 'var(--r-accent)' : 'var(--r-tr)',
              }}
            >
              全部
            </button>
            {COLOR_KEYS.map((ck) => {
              const info = HIGHLIGHT_COLORS[ck];
              const active = colorFilter === ck;
              return (
                <button
                  key={ck}
                  type="button"
                  title={info.label}
                  onClick={() => onFilterColor(active ? 'all' : ck)}
                  className="h-4 w-4 rounded-full border-2 transition-transform hover:scale-110"
                  style={{
                    backgroundColor: info.dot,
                    borderColor: active ? 'var(--r-ink)' : 'transparent',
                  }}
                />
              );
            })}
          </div>

          <button
            type="button"
            onClick={onExportMarkdown}
            className="inline-flex items-center gap-1 rounded-md border px-2.5 py-1 text-[11.5px] font-medium hover:bg-[var(--r-subtle)]"
            style={{ borderColor: 'var(--r-border)' }}
          >
            <Download className="h-3 w-3" />
            导出 MD
          </button>
        </div>

        <div className="relative">
          <Search
            className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2"
            style={{ color: 'var(--r-muted)' }}
          />
          <input
            type="text"
            value={searchQuery}
            onChange={(e) => onSearchChange(e.target.value)}
            placeholder="搜索划线或批注…"
            className="w-full rounded-lg border py-1.5 pr-3 pl-8 text-[12.5px] outline-none focus:border-[var(--r-accent)]"
            style={{
              backgroundColor: 'var(--r-bg)',
              borderColor: 'var(--r-border)',
            }}
          />
        </div>
      </div>

      {groups.length === 0 ? (
        <div
          className="py-12 text-center text-[13px]"
          style={{ color: 'var(--r-muted)' }}
        >
          拖动选中原文即可划线、记笔记或调用 AI 释义
        </div>
      ) : (
        <div className="space-y-4">
          {groups.map((grp) => (
            <div key={grp.title}>
              <div
                className="mb-1.5 text-[11.5px] font-semibold"
                style={{ color: 'var(--r-muted)' }}
              >
                {grp.title}
              </div>
              <div className="space-y-2">
                {grp.items.map((hl) => {
                  const palette = HIGHLIGHT_COLORS[hl.color] ?? HIGHLIGHT_COLORS.yellow;
                  const isEditing = editingId === hl.id;
                  return (
                    <div
                      key={hl.id}
                      className="rounded-lg border p-3"
                      style={{
                        backgroundColor: 'var(--r-bg)',
                        borderColor: 'var(--r-border)',
                        borderLeftWidth: 3.5,
                        borderLeftColor: palette.bar,
                      }}
                    >
                      <button
                        type="button"
                        onClick={() => onJump(hl)}
                        className="font-editorial block w-full text-left text-[13.5px] leading-relaxed hover:opacity-80"
                      >
                        “{hl.quoted_text}”
                      </button>

                      {isEditing ? (
                        <div className="mt-2 space-y-2">
                          <textarea
                            autoFocus
                            rows={2}
                            value={editDraft}
                            onChange={(e) => setEditDraft(e.target.value)}
                            className="w-full rounded-md border p-2 text-[12.5px] outline-none focus:border-[var(--r-accent)]"
                            style={{
                              backgroundColor: 'var(--r-surface)',
                              borderColor: 'var(--r-border)',
                            }}
                          />
                          <div className="flex justify-end gap-1.5">
                            <button
                              type="button"
                              onClick={() => setEditingId(null)}
                              className="rounded px-2 py-0.5 text-[11.5px]"
                              style={{ color: 'var(--r-muted)' }}
                            >
                              取消
                            </button>
                            <button
                              type="button"
                              onClick={async () => {
                                await onEditNote(hl.id, editDraft, hl.color);
                                setEditingId(null);
                              }}
                              className="rounded px-2.5 py-0.5 text-[11.5px] font-medium"
                              style={{
                                backgroundColor: 'var(--r-accent)',
                                color: '#FAF8F4',
                              }}
                            >
                              保存
                            </button>
                          </div>
                        </div>
                      ) : (
                        hl.note && (
                          <div
                            className="mt-2 border-t border-dashed pt-2 text-[12.5px] leading-relaxed"
                            style={{
                              borderColor: 'var(--r-border)',
                              color: 'var(--r-tr)',
                            }}
                          >
                            {hl.note}
                          </div>
                        )
                      )}

                      <div
                        className="mt-2 flex items-center justify-end gap-2.5 text-[11px]"
                        style={{ color: 'var(--r-muted)' }}
                      >
                        <button
                          type="button"
                          onClick={() => {
                            setEditingId(hl.id);
                            setEditDraft(hl.note || '');
                          }}
                          className="hover:underline"
                        >
                          {hl.note ? '编辑笔记' : '添加笔记'}
                        </button>
                        <button
                          type="button"
                          onClick={() => onDelete(hl.id)}
                          className="hover:text-red-500"
                        >
                          删除
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function GlossaryDrawerBody(props: {
  entries: GlossaryTermDto[];
  glossaryDirty: boolean;
  isAdmin: boolean;
  onAdd: (source: string, target: string, locked: boolean) => Promise<void>;
  onUpdate: (
    id: string,
    patch: { target_term?: string; status?: string },
  ) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
  onGoAdminBooks: () => void;
}) {
  const {
    entries,
    glossaryDirty,
    isAdmin,
    onAdd,
    onUpdate,
    onDelete,
    onGoAdminBooks,
  } = props;

  const [newSource, setNewSource] = useState('');
  const [newTarget, setNewTarget] = useState('');
  const [newLocked, setNewLocked] = useState(false);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newSource.trim() || !newTarget.trim()) return;
    await onAdd(newSource.trim(), newTarget.trim(), newLocked);
    setNewSource('');
    setNewTarget('');
    setNewLocked(false);
  };

  return (
    <div className="space-y-3">
      {glossaryDirty && (
        <div
          className="flex items-center justify-between gap-2 rounded-xl px-3 py-2.5"
          style={{ backgroundColor: 'var(--r-accent-soft)' }}
        >
          <span
            className="text-[12px] leading-snug font-medium"
            style={{ color: 'var(--r-accent)' }}
          >
            术语已更新，管理员可在后台重新翻译生效
          </span>
          {isAdmin && (
            <button
              type="button"
              onClick={onGoAdminBooks}
              className="inline-flex shrink-0 items-center gap-1 rounded-lg px-2.5 py-1 text-[11.5px] font-medium"
              style={{ backgroundColor: 'var(--r-accent)', color: '#FAF8F4' }}
            >
              前往后台
              <ArrowRight className="h-3 w-3" />
            </button>
          )}
        </div>
      )}

      <p className="text-[12px] leading-relaxed" style={{ color: 'var(--r-muted)' }}>
        全站共享三态术语表：修改后自动作用于后续后台翻译；锁定词将在译后进行确定性漂移校验。
      </p>

      <form onSubmit={handleSubmit} className="space-y-2">
        <div className="grid grid-cols-2 gap-1.5">
          <input
            type="text"
            value={newSource}
            onChange={(e) => setNewSource(e.target.value)}
            placeholder="英文原词"
            className="rounded-lg border px-2.5 py-1.5 text-[12.5px] outline-none focus:border-[var(--r-accent)]"
            style={{
              backgroundColor: 'var(--r-bg)',
              borderColor: 'var(--r-border)',
            }}
          />
          <input
            type="text"
            value={newTarget}
            onChange={(e) => setNewTarget(e.target.value)}
            placeholder="中文译名"
            className="rounded-lg border px-2.5 py-1.5 text-[12.5px] outline-none focus:border-[var(--r-accent)]"
            style={{
              backgroundColor: 'var(--r-bg)',
              borderColor: 'var(--r-border)',
            }}
          />
        </div>
        <div className="flex items-center justify-between">
          <label className="flex cursor-pointer items-center gap-1.5 text-[11.5px]">
            <input
              type="checkbox"
              checked={newLocked}
              onChange={(e) => setNewLocked(e.target.checked)}
              className="accent-[var(--r-accent)]"
            />
            <span>锁定强校验</span>
          </label>
          <button
            type="submit"
            disabled={!newSource.trim() || !newTarget.trim()}
            className="inline-flex items-center gap-1 rounded-lg px-3 py-1 text-[12px] font-medium disabled:opacity-40"
            style={{ backgroundColor: 'var(--r-accent)', color: '#FAF8F4' }}
          >
            <Plus className="h-3.5 w-3.5" />
            添加术语
          </button>
        </div>
      </form>

      {entries.length === 0 ? (
        <div
          className="py-8 text-center text-[13px]"
          style={{ color: 'var(--r-muted)' }}
        >
          本书尚未添加术语条目
        </div>
      ) : (
        <div className="space-y-2">
          {entries.map((g) => (
            <GlossaryItemRow
              key={g.id}
              entry={g}
              onUpdate={onUpdate}
              onDelete={onDelete}
            />
          ))}
        </div>
      )}
    </div>
  );
}

function GlossaryItemRow(props: {
  entry: GlossaryTermDto;
  onUpdate: (
    id: string,
    patch: { target_term?: string; status?: string },
  ) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
}) {
  const { entry, onUpdate, onDelete } = props;
  const [targetVal, setTargetVal] = useState(entry.target_term);

  useEffect(() => {
    setTargetVal(entry.target_term);
  }, [entry.target_term]);

  const isLocked = entry.status === 'locked';
  const isProposed = entry.status === 'proposed';

  return (
    <div
      className="rounded-lg border p-2.5"
      style={{
        backgroundColor: 'var(--r-bg)',
        borderColor: 'var(--r-border)',
      }}
    >
      <div className="flex items-center justify-between gap-2">
        <strong className="truncate text-[13px]">{entry.source_term}</strong>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            title="点击切换锁定 / 确认状态"
            onClick={() =>
              void onUpdate(entry.id, {
                status: isLocked ? 'confirmed' : 'locked',
              })
            }
            className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10.5px] font-medium"
            style={{
              backgroundColor: isLocked
                ? 'var(--r-accent-soft)'
                : 'var(--r-subtle)',
              color: isLocked ? 'var(--r-accent)' : 'var(--r-tr)',
            }}
          >
            {isLocked ? (
              <>
                <Lock className="h-2.5 w-2.5" />
                锁定
              </>
            ) : isProposed ? (
              <>
                <Unlock className="h-2.5 w-2.5" />
                候选
              </>
            ) : (
              <>
                <Check className="h-2.5 w-2.5" />
                已确认
              </>
            )}
          </button>
          <button
            type="button"
            onClick={() => void onDelete(entry.id)}
            className="text-[11px] hover:text-red-500"
            style={{ color: 'var(--r-muted)' }}
          >
            删
          </button>
        </div>
      </div>

      <div className="mt-1.5 flex items-center gap-1.5">
        <span className="text-[12px]" style={{ color: 'var(--r-accent)' }}>
          →
        </span>
        <input
          type="text"
          value={targetVal}
          onChange={(e) => setTargetVal(e.target.value)}
          onBlur={() => {
            if (targetVal.trim() && targetVal.trim() !== entry.target_term) {
              void onUpdate(entry.id, { target_term: targetVal.trim() });
            }
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              (e.target as HTMLInputElement).blur();
            }
          }}
          className="flex-1 rounded-md border px-2 py-1 text-[12.5px] outline-none focus:border-[var(--r-accent)]"
          style={{
            backgroundColor: 'var(--r-surface)',
            borderColor: 'var(--r-border)',
          }}
        />
      </div>
    </div>
  );
}

function AppearanceDrawerBody(props: {
  prefs: ReaderPrefs;
  isMobile: boolean;
  trScale: number;
  trOpacity: number;
  showImmersiveFooter: boolean;
  onUpdatePref: <K extends keyof ReaderPrefs>(key: K, value: ReaderPrefs[K]) => void;
  onChangeTrScale: (v: number) => void;
  onChangeTrOpacity: (v: number) => void;
  onToggleFooter: (v: boolean) => void;
}) {
  const {
    prefs,
    isMobile,
    trScale,
    trOpacity,
    showImmersiveFooter,
    onUpdatePref,
    onChangeTrScale,
    onChangeTrOpacity,
    onToggleFooter,
  } = props;

  return (
    <div className="space-y-5">
      {/* 4 Paper Reading Themes */}
      <div>
        <div
          className="mb-2 text-[12px] font-medium"
          style={{ color: 'var(--r-muted)' }}
        >
          阅读主题
        </div>
        <div className="grid grid-cols-4 gap-2">
          {(
            [
              ['paper', '暖白', '#FAF8F4', '#211E1A'],
              ['sepia', '羊皮', '#F3EBD8', '#2F271E'],
              ['sage', '青绿', '#EDF2EC', '#1E2822'],
              ['night', '墨夜', '#161513', '#DDD7CC'],
            ] as const
          ).map(([id, label, bg, fg]) => {
            const active = prefs.theme === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => onUpdatePref('theme', id)}
                className="rounded-xl border-2 py-2.5 text-center text-[12px] font-medium transition-all"
                style={{
                  backgroundColor: bg,
                  color: fg,
                  borderColor: active ? 'var(--r-accent)' : 'var(--r-border)',
                }}
              >
                {label}
              </button>
            );
          })}
        </div>
      </div>

      {/* 3 Font Pairings */}
      <div>
        <div
          className="mb-2 text-[12px] font-medium"
          style={{ color: 'var(--r-muted)' }}
        >
          中英文字体配对
        </div>
        <div className="grid grid-cols-3 gap-1.5">
          {(
            [
              ['serif', '书卷衬线'],
              ['sans', '现代无衬线'],
              ['kai', '温润楷宋'],
            ] as const
          ).map(([id, label]) => {
            const active = prefs.font === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => onUpdatePref('font', id)}
                className="rounded-lg border py-1.5 text-[12px] font-medium transition-colors"
                style={{
                  backgroundColor: active ? 'var(--r-accent)' : 'var(--r-bg)',
                  borderColor: active ? 'var(--r-accent)' : 'var(--r-border)',
                  color: active ? '#FAF8F4' : 'var(--r-ink)',
                }}
              >
                {label}
              </button>
            );
          })}
        </div>
      </div>

      {/* Layout Mode */}
      <div>
        <div
          className="mb-2 text-[12px] font-medium"
          style={{ color: 'var(--r-muted)' }}
        >
          版式布局{isMobile ? '（手机自动单栏）' : ''}
        </div>
        <div className="grid grid-cols-3 gap-1.5">
          {(
            [
              ['single', '分页单栏'],
              ['two-col', '分页双栏'],
              ['scroll', '连续滚动'],
            ] as const
          ).map(([id, label]) => {
            const active = prefs.layout === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => onUpdatePref('layout', id)}
                className="rounded-lg border py-1.5 text-[12px] font-medium transition-colors"
                style={{
                  backgroundColor: active ? 'var(--r-accent)' : 'var(--r-bg)',
                  borderColor: active ? 'var(--r-accent)' : 'var(--r-border)',
                  color: active ? '#FAF8F4' : 'var(--r-ink)',
                }}
              >
                {label}
              </button>
            );
          })}
        </div>
      </div>

      {/* Font Size A- / Slider / A+ */}
      <div>
        <div className="mb-1.5 flex items-center justify-between text-[12px]">
          <span style={{ color: 'var(--r-muted)' }}>字号</span>
          <span className="font-medium tabular-nums">{prefs.font_size}px</span>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() =>
              onUpdatePref('font_size', Math.max(14, prefs.font_size - 1))
            }
            className="rounded-md border px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--r-subtle)]"
            style={{ borderColor: 'var(--r-border)' }}
          >
            A-
          </button>
          <input
            type="range"
            min={14}
            max={28}
            step={1}
            value={prefs.font_size}
            onChange={(e) => onUpdatePref('font_size', Number(e.target.value))}
            className="flex-1 accent-[var(--r-accent)]"
          />
          <button
            type="button"
            onClick={() =>
              onUpdatePref('font_size', Math.min(28, prefs.font_size + 1))
            }
            className="rounded-md border px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--r-subtle)]"
            style={{ borderColor: 'var(--r-border)' }}
          >
            A+
          </button>
        </div>
      </div>

      {/* Line Height */}
      <div>
        <div className="mb-1.5 flex items-center justify-between text-[12px]">
          <span style={{ color: 'var(--r-muted)' }}>行距</span>
          <span className="font-medium tabular-nums">
            {prefs.line_height.toFixed(2)}
          </span>
        </div>
        <input
          type="range"
          min={1.4}
          max={2.2}
          step={0.05}
          value={prefs.line_height}
          onChange={(e) => onUpdatePref('line_height', Number(e.target.value))}
          className="w-full accent-[var(--r-accent)]"
        />
      </div>

      {/* Page Margin */}
      <div>
        <div
          className="mb-2 text-[12px] font-medium"
          style={{ color: 'var(--r-muted)' }}
        >
          单栏页边距
        </div>
        <div className="grid grid-cols-3 gap-1.5">
          {(
            [
              ['narrow', '宽正文'],
              ['medium', '适中'],
              ['wide', '大留白'],
            ] as const
          ).map(([id, label]) => {
            const active = prefs.margin === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => onUpdatePref('margin', id)}
                className="rounded-lg border py-1.5 text-[12px] font-medium transition-colors"
                style={{
                  backgroundColor: active ? 'var(--r-accent)' : 'var(--r-bg)',
                  borderColor: active ? 'var(--r-accent)' : 'var(--r-border)',
                  color: active ? '#FAF8F4' : 'var(--r-ink)',
                }}
              >
                {label}
              </button>
            );
          })}
        </div>
      </div>

      {/* Bilingual Fine-Tuning */}
      <div
        className="space-y-3 border-t pt-4"
        style={{ borderColor: 'var(--r-border)' }}
      >
        <div>
          <div className="mb-1 flex items-center justify-between text-[12px]">
            <span style={{ color: 'var(--r-muted)' }}>双语译文相对字号</span>
            <span className="tabular-nums">{Math.round(trScale * 100)}%</span>
          </div>
          <input
            type="range"
            min={0.8}
            max={1.0}
            step={0.01}
            value={trScale}
            onChange={(e) => onChangeTrScale(Number(e.target.value))}
            className="w-full accent-[var(--r-accent)]"
          />
        </div>

        <div>
          <div className="mb-1 flex items-center justify-between text-[12px]">
            <span style={{ color: 'var(--r-muted)' }}>双语译文柔和度</span>
            <span className="tabular-nums">{Math.round(trOpacity * 100)}%</span>
          </div>
          <input
            type="range"
            min={0.55}
            max={1.0}
            step={0.02}
            value={trOpacity}
            onChange={(e) => onChangeTrOpacity(Number(e.target.value))}
            className="w-full accent-[var(--r-accent)]"
          />
        </div>

        <label className="flex cursor-pointer items-center justify-between pt-1 text-[12.5px]">
          <span style={{ color: 'var(--r-tr)' }}>沉浸态显示底部极简页脚</span>
          <input
            type="checkbox"
            checked={showImmersiveFooter}
            onChange={(e) => onToggleFooter(e.target.checked)}
            className="accent-[var(--r-accent)]"
          />
        </label>
      </div>
    </div>
  );
}
