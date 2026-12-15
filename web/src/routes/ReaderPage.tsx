import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useParams, useSearch } from '@tanstack/react-router';
import {
  ArrowLeft,
  ArrowRight,
  BookMarked,
  BookOpen,
  ChevronLeft,
  ChevronRight,
  Copy,
  Languages,
  List,
  Pencil,
  Plus,
  RotateCcw,
  ScrollText,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { GlossaryEditor } from '@/components/GlossaryEditor';
import { MarkdownExportModal } from '@/components/MarkdownExportModal';
import {
  COLOR_KEYS,
  HighlightsList,
  MODE_LABELS,
  TocTree,
} from '@/components/shared';
import {
  api,
  ApiError,
  type ActiveTranslationJobSummary,
  type GlossaryStatus,
  type HighlightDto,
  type ReaderPrefs,
  type TranslatedBlockDto,
} from '@/lib/api/client';
import { streamLookup } from '@/lib/api/sse';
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
// Constants & Compact Helpers
// ============================================================================

const MODE_OPTIONS: Array<{ id: BilingualMode; label: string; keyHint: string }> = [
  { id: 'original', label: '原文', keyHint: '1' },
  { id: 'dual', label: '双语', keyHint: '2' },
  { id: 'translated', label: '译文', keyHint: '3' },
];

const DEFAULT_PREFS: ReaderPrefs = {
  theme: 'paper',
  font: 'serif',
  font_size: 18,
  line_height: 1.75,
  layout: 'single',
  margin: 'medium',
  default_bilingual_mode: 'original',
};

const oneOf = <T extends string>(val: string | null | undefined, allowed: readonly T[], fallback: T): T =>
  val && (allowed as readonly string[]).includes(val) ? (val as T) : fallback;

const toBilingualMode = (raw: string | null | undefined): BilingualMode =>
  raw === 'mask' ? 'dual' : oneOf(raw, ['original', 'dual', 'translated'] as const, 'original');
const toReaderTheme = (raw?: string): ReaderTheme => oneOf(raw, ['paper', 'sepia', 'sage', 'night'] as const, 'paper');
const toReaderFont = (raw?: string): ReaderFont => oneOf(raw, ['serif', 'sans', 'kai'] as const, 'serif');
const toReaderLayout = (raw?: string): ReaderLayout => oneOf(raw, ['single', 'two-col', 'scroll'] as const, 'single');
const toReaderMargin = (raw?: string): ReaderMargin => oneOf(raw, ['narrow', 'medium', 'wide'] as const, 'medium');
const toHighlightColor = (raw?: string): HighlightColor => oneOf(raw, COLOR_KEYS, 'yellow');

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName.toLowerCase();
  return tag === 'input' || tag === 'textarea' || tag === 'select' || target.isContentEditable || Boolean(target.closest('[contenteditable="true"]'));
}

function isMissingAiKeyError(code?: string, message?: string): boolean {
  const c = (code ?? '').toUpperCase();
  if (['AI_NOT_CONFIGURED', 'NO_AI_CONFIG', 'MISSING_API_KEY', 'AI_KEY'].some((k) => c.includes(k)) || c === 'PRECONDITION_FAILED') return true;
  const m = (message ?? '').toLowerCase();
  return ['尚未配置', '未配置 ai', '未配置ai', 'api key', 'ai 接口'].some((k) => m.includes(k));
}

function renderMiniMarkdown(text: string): ReactNode {
  if (!text) return null;
  return text.split('\n').map((line, lineIdx) => {
    if (!line.trim()) return <div key={lineIdx} className="h-2" />;
    return (
      <div key={lineIdx} className="leading-[1.65]">
        {line.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((seg, i) =>
          seg.startsWith('**') && seg.endsWith('**') && seg.length > 4 ? (
            <strong key={i} className="font-semibold">{seg.slice(2, -2)}</strong>
          ) : seg.startsWith('`') && seg.endsWith('`') && seg.length > 2 ? (
            <code key={i} className="rounded bg-[var(--bg-subtle)] px-1 py-0.5 text-[12px]">{seg.slice(1, -1)}</code>
          ) : (
            <span key={i}>{seg}</span>
          ),
        )}
      </div>
    );
  });
}

function useIsMobile(): boolean {
  const [isMobile, setIsMobile] = useState(() => (typeof window !== 'undefined' ? window.innerWidth < 768 : false));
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

  const immersive = useReaderStore((s) => s.immersive);
  const bilingualMode = useReaderStore((s) => s.bilingualMode);
  const activeDrawer = useReaderStore((s) => s.activeDrawer);
  const glossaryDirty = useReaderStore((s) => s.glossaryDirty);
  const previousJumpLocator = useReaderStore((s) => s.previousJumpLocator);
  const chapterCacheStatus = useReaderStore((s) => s.chapterCacheStatus);
  const selection = useReaderStore((s) => s.selection);
  const currentLocator = useReaderStore((s) => s.currentLocator);
  const cachedSpineHrefs = useReaderStore((s) => s.cachedSpineHrefs);
  const showImmersiveFooter = useReaderStore((s) => s.showImmersiveFooter);

  const [bookLoading, setBookLoading] = useState(true);
  const [bookError, setBookError] = useState<string | null>(null);
  const [adapterToc, setAdapterToc] = useState<AdapterTocItem[]>([]);
  const [spineHrefs, setSpineHrefs] = useState<string[]>([]);
  const [prefs, setPrefs] = useState<ReaderPrefs>(DEFAULT_PREFS);
  const [trScale, setTrScale] = useState(0.91);
  const [trOpacity, setTrOpacity] = useState(0.88);
  const [scrubberDragging, setScrubberDragging] = useState(false);
  const [scrubberValue, setScrubberValue] = useState(0);
  const [exportModalOpen, setExportModalOpen] = useState(false);
  const [footerMetricMode, setFooterMetricMode] = useState<'page' | 'words' | 'book'>(() => {
    try {
      return oneOf(window.localStorage.getItem('lecto_reader_footer_metric'), ['page', 'words', 'book'] as const, 'page');
    } catch {
      return 'page';
    }
  });

  const cycleFooterMetric = useCallback(() => {
    setFooterMetricMode((prev) => {
      const next = prev === 'page' ? 'words' : prev === 'words' ? 'book' : 'page';
      try { window.localStorage.setItem('lecto_reader_footer_metric', next); } catch { /* ignore */ }
      return next;
    });
  }, []);

  // Refs for adapter lifecycle & debounced timers
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const adapterRef = useRef<FoliateAdapter | null>(null);
  const epubPreloadRef = useRef<{ bookId: string; controller: AbortController; promise: Promise<Blob> } | null>(null);
  const activeChapterMetaRef = useRef<ChapterLoadMeta | null>(null);
  const cacheFetchSeqRef = useRef(0);
  const lookupAbortRef = useRef<AbortController | null>(null);
  const progressSaveTimerRef = useRef<number | null>(null);
  const prefsSaveTimerRef = useRef<number | null>(null);
  const undoTimerRef = useRef<number | null>(null);
  const introHideTimerRef = useRef<number | null>(null);
  const prefsRef = useRef(prefs);
  prefsRef.current = prefs;

  // Queries
  const { data: authStatus } = useQuery({ queryKey: ['auth-status'], queryFn: () => api.authStatus() });
  const isAdmin = authStatus?.user?.role === 'admin';

  const { data: bookDetail } = useQuery({
    queryKey: ['book-detail', bookId],
    queryFn: () => api.getBookDetail(bookId),
    refetchInterval: (q) => {
      const st = q.state.data?.active_translation_job?.status;
      return st === 'running' || st === 'queued' ? 3000 : false;
    },
  });
  const { data: serverPrefs } = useQuery({ queryKey: ['reader-prefs'], queryFn: () => api.getReaderPrefs() });
  const { data: highlights = [], refetch: refetchHighlights } = useQuery({
    queryKey: ['book-highlights', bookId],
    queryFn: () => api.listHighlights(bookId),
  });
  const { data: glossary = [] } = useQuery({
    queryKey: ['book-glossary', bookId],
    queryFn: () => api.listGlossary(bookId),
  });

  const highlightsRef = useRef(highlights);
  highlightsRef.current = highlights;
  const bookTitleRef = useRef(bookDetail?.title);
  bookTitleRef.current = bookDetail?.title;

  useEffect(() => { if (serverPrefs) setPrefs(serverPrefs); }, [serverPrefs]);
  useEffect(() => {
    if (bookDetail?.cached_spine_hrefs) {
      useReaderStore.setState({ cachedSpineHrefs: bookDetail.cached_spine_hrefs.map(normalizeRelHref) });
    }
  }, [bookDetail?.cached_spine_hrefs]);

  const typographyPrefs: TypographyPrefs = useMemo(() => ({
    theme: toReaderTheme(prefs.theme),
    font: toReaderFont(prefs.font),
    fontSize: prefs.font_size || 18,
    lineHeight: prefs.line_height || 1.75,
    layout: toReaderLayout(prefs.layout),
    margin: toReaderMargin(prefs.margin),
    bilingualFontScale: trScale,
    bilingualOpacity: trOpacity,
  }), [prefs, trScale, trOpacity]);

  useEffect(() => { adapterRef.current?.setTypography(typographyPrefs); }, [typographyPrefs]);
  useEffect(() => { adapterRef.current?.setHighlights(highlights); }, [highlights]);

  // Persist reading state (debounced + page hide / unmount flush)
  const persistReadingState = useCallback((locator: AdapterLocator | null, modeOverride?: BilingualMode) => {
    if (!locator) return;
    api.upsertReadingState(bookId, {
      status: locator.totalProgression >= 0.985 ? 'finished' : 'reading',
      locator_cfi: locator.cfi || null,
      spine_href: locator.spineHref || null,
      progression: locator.progression,
      total_progression: locator.totalProgression,
      bilingual_mode: modeOverride ?? useReaderStore.getState().bilingualMode,
    }).catch(() => {});
  }, [bookId]);

  const scheduleProgressSync = useCallback((locator: AdapterLocator) => {
    if (progressSaveTimerRef.current !== null) window.clearTimeout(progressSaveTimerRef.current);
    progressSaveTimerRef.current = window.setTimeout(() => persistReadingState(locator), 900);
  }, [persistReadingState]);

  useEffect(() => {
    const onVisChange = () => {
      if (document.visibilityState === 'hidden') persistReadingState(useReaderStore.getState().currentLocator);
    };
    document.addEventListener('visibilitychange', onVisChange);
    return () => {
      document.removeEventListener('visibilitychange', onVisChange);
      if (progressSaveTimerRef.current !== null) window.clearTimeout(progressSaveTimerRef.current);
      if (prefsSaveTimerRef.current !== null) window.clearTimeout(prefsSaveTimerRef.current);
      persistReadingState(useReaderStore.getState().currentLocator);
    };
  }, [persistReadingState]);

  // Read-only chapter translation cache loader
  const loadCachedChapterTranslations = useCallback(async (spineHref: string, silentPoll = false) => {
    if (!spineHref) return;
    const normHref = normalizeRelHref(spineHref);
    const meta = activeChapterMetaRef.current;
    const expectedTotal = meta && normalizeRelHref(meta.spineHref) === normHref ? meta.blockCount : 0;
    const reqSeq = ++cacheFetchSeqRef.current;

    if (!silentPoll) {
      useReaderStore.setState({
        chapterCacheStatus: { spineHref: normHref, state: 'loading', cachedCount: 0, totalCount: expectedTotal, dismissed: false },
      });
    }

    try {
      const resp = await api.getChapterTranslations(bookId, normHref);
      if (cacheFetchSeqRef.current !== reqSeq) return;
      const cachedBlocks: TranslatedBlockDto[] = resp.blocks ?? [];
      const totalBlocks = expectedTotal > 0 ? expectedTotal : resp.total_blocks || cachedBlocks.length;
      if (cachedBlocks.length > 0) adapterRef.current?.applyChapterTranslations(normHref, cachedBlocks);

      const prev = useReaderStore.getState().chapterCacheStatus;
      const dismissed = silentPoll && prev?.spineHref === normHref && Boolean(prev.dismissed);

      if (totalBlocks === 0 || cachedBlocks.length >= totalBlocks) {
        if (cachedBlocks.length > 0) useReaderStore.getState().markSpineHrefCached(normHref);
        useReaderStore.setState({
          chapterCacheStatus: { spineHref: normHref, state: 'ready', cachedCount: cachedBlocks.length, totalCount: totalBlocks, dismissed: false },
        });
        if (silentPoll && cachedBlocks.length > 0) queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
      } else {
        useReaderStore.setState({
          chapterCacheStatus: {
            spineHref: normHref,
            state: cachedBlocks.length > 0 ? 'partial' : 'uncached',
            cachedCount: cachedBlocks.length,
            totalCount: totalBlocks,
            dismissed,
          },
        });
      }
    } catch {
      if (cacheFetchSeqRef.current !== reqSeq || silentPoll) return;
      useReaderStore.setState({
        chapterCacheStatus: { spineHref: normHref, state: 'uncached', cachedCount: 0, totalCount: expectedTotal, dismissed: false },
      });
    }
  }, [bookId, queryClient]);

  // Lightly poll chapter cache while a background translation job is active
  const activeJobStatus = bookDetail?.active_translation_job?.status;
  const isBgJobActive = activeJobStatus === 'running' || activeJobStatus === 'queued';
  const cacheState = chapterCacheStatus?.state;
  const cacheHref = chapterCacheStatus?.spineHref;

  useEffect(() => {
    if (bilingualMode === 'original' || !isBgJobActive) return;
    if (cacheState !== 'uncached' && cacheState !== 'partial') return;
    const timer = window.setInterval(() => {
      const href = cacheHref || activeChapterMetaRef.current?.spineHref || useReaderStore.getState().currentLocator?.spineHref;
      if (href) void loadCachedChapterTranslations(href, true);
    }, 3000);
    return () => window.clearInterval(timer);
  }, [bilingualMode, cacheHref, cacheState, isBgJobActive, loadCachedChapterTranslations]);

  // Mode switching & navigation
  const handleSetBilingualMode = useCallback(async (nextMode: BilingualMode) => {
    const store = useReaderStore.getState();
    if (store.bilingualMode === nextMode) return;
    useReaderStore.setState({ bilingualMode: nextMode });
    await adapterRef.current?.setBilingualMode(nextMode);
    persistReadingState(useReaderStore.getState().currentLocator, nextMode);
    if (nextMode === 'original') {
      useReaderStore.setState({ chapterCacheStatus: null });
    } else {
      const href = activeChapterMetaRef.current?.spineHref || useReaderStore.getState().currentLocator?.spineHref;
      if (href) void loadCachedChapterTranslations(href, false);
    }
  }, [loadCachedChapterTranslations, persistReadingState]);

  const recordUndoSnapshot = useCallback(() => {
    const cur = useReaderStore.getState().currentLocator;
    if (!cur || (!cur.cfi && !cur.spineHref)) return;
    useReaderStore.setState({
      previousJumpLocator: { cfi: cur.cfi, spineHref: cur.spineHref, chapterTitle: cur.chapterTitle, totalProgression: cur.totalProgression },
    });
    if (undoTimerRef.current !== null) window.clearTimeout(undoTimerRef.current);
    undoTimerRef.current = window.setTimeout(() => useReaderStore.setState({ previousJumpLocator: null }), 5000);
  }, []);

  const handleJumpWithUndo = useCallback(async (target: string | number | { fraction: number }) => {
    recordUndoSnapshot();
    await adapterRef.current?.goTo(target);
  }, [recordUndoSnapshot]);

  const handleUndoJump = useCallback(async () => {
    const snap = useReaderStore.getState().previousJumpLocator;
    if (!snap) return;
    useReaderStore.setState({ previousJumpLocator: null });
    if (undoTimerRef.current !== null) { window.clearTimeout(undoTimerRef.current); undoTimerRef.current = null; }
    await adapterRef.current?.goTo(snap.cfi || snap.spineHref);
  }, []);

  const closeSelection = useCallback(() => {
    lookupAbortRef.current?.abort();
    lookupAbortRef.current = null;
    useReaderStore.setState({ selection: null });
    adapterRef.current?.clearSelection();
  }, []);

  // Keyboard shortcuts (host + forwarded iframe events, input-protected)
  const handleShortcutKeyDown = useCallback((e: KeyboardEvent) => {
    if (e.metaKey || e.ctrlKey || e.altKey || isEditableTarget(e.target)) return;
    const store = useReaderStore.getState();
    const k = e.key;

    if (k === 'Escape') {
      if (exportModalOpen) { e.preventDefault(); setExportModalOpen(false); return; }
      if (store.selection) { e.preventDefault(); closeSelection(); return; }
      if (store.activeDrawer) { e.preventDefault(); useReaderStore.setState({ activeDrawer: null }); return; }
      if (!store.immersive) { e.preventDefault(); useReaderStore.setState({ immersive: true }); }
      return;
    }
    if (exportModalOpen || ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown'].includes(k)) return;

    const actions: Record<string, () => void> = {
      '1': () => void handleSetBilingualMode('original'),
      '2': () => void handleSetBilingualMode('dual'),
      '3': () => void handleSetBilingualMode('translated'),
      t: () => useReaderStore.setState((s) => ({ immersive: !s.immersive })),
      c: () => store.toggleDrawer('toc'),
      n: () => store.toggleDrawer('highlights'),
      g: () => store.toggleDrawer('glossary'),
      a: () => store.toggleDrawer('appearance'),
      k: () => void adapterRef.current?.prev(),
      j: () => void adapterRef.current?.next(),
      arrowleft: () => void (e.shiftKey ? adapterRef.current?.prevChapter() : adapterRef.current?.prev()),
      arrowright: () => void (e.shiftKey ? adapterRef.current?.nextChapter() : adapterRef.current?.next()),
    };
    const fn = actions[k.toLowerCase()];
    if (fn) { e.preventDefault(); fn(); }
  }, [closeSelection, exportModalOpen, handleSetBilingualMode]);

  const shortcutHandlerRef = useRef(handleShortcutKeyDown);
  shortcutHandlerRef.current = handleShortcutKeyDown;
  useEffect(() => {
    const fn = (e: KeyboardEvent) => shortcutHandlerRef.current(e);
    window.addEventListener('keydown', fn);
    return () => window.removeEventListener('keydown', fn);
  }, []);

  // Parallel EPUB preload concurrent with bookDetail
  useEffect(() => {
    const controller = new AbortController();
    const promise = fetch(`/api/v1/books/${encodeURIComponent(bookId)}/file`, {
      credentials: 'include',
      signal: controller.signal,
    }).then((res) => {
      if (!res.ok) throw new Error(`加载电子书文件失败 (${res.status})`);
      return res.blob();
    });
    promise.catch(() => {});
    epubPreloadRef.current = { bookId, controller, promise };
    return () => {
      controller.abort();
      if (epubPreloadRef.current?.controller === controller) epubPreloadRef.current = null;
    };
  }, [bookId]);

  // Mount & open FoliateAdapter
  const initialBookReadyRef = useRef<string | null>(null);
  useEffect(() => {
    if (!viewportRef.current || !bookDetail || initialBookReadyRef.current === bookId) return;
    initialBookReadyRef.current = bookId;

    const initialMode = toBilingualMode(bookDetail.state?.bilingual_mode || serverPrefs?.default_bilingual_mode);
    const initialTarget = search.cfi || search.href || bookDetail.state?.locator_cfi || bookDetail.state?.spine_href || null;

    useReaderStore.getState().resetForBook(initialMode, (bookDetail.cached_spine_hrefs ?? []).map(normalizeRelHref));
    let cancelled = false;
    setBookLoading(true);
    setBookError(null);

    const adapter = new FoliateAdapter(viewportRef.current, {
      onRelocate: (locator) => {
        useReaderStore.setState({ currentLocator: locator });
        setScrubberValue(Math.round(locator.totalProgression * 1000));
        scheduleProgressSync(locator);
      },
      onChapterLoad: (spineHref, meta) => {
        activeChapterMetaRef.current = meta;
        useReaderStore.setState({ selection: null });
        if (useReaderStore.getState().bilingualMode !== 'original') {
          void loadCachedChapterTranslations(spineHref, false);
        } else {
          useReaderStore.setState({ chapterCacheStatus: null });
        }
      },
      onTextSelect: (evt) => {
        if (!evt) return;
        useReaderStore.setState({
          selection: {
            ...evt,
            highlightId: null,
            color: 'yellow',
            panel: null,
            initialNote: '',
            aiText: '',
            aiKind: evt.quotedText.split(/\s+/).length <= 4 ? '语境释词' : '长难句拆解',
            aiStreaming: false,
            aiError: null,
            aiNoKey: false,
          },
        });
      },
      onHighlightClick: ({ highlightId, rect }) => {
        const found = highlightsRef.current.find((h) => h.id === highlightId);
        if (!found) return;
        useReaderStore.setState({
          selection: {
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
            initialNote: found.note || '',
            aiText: '',
            aiKind: 'AI 语境释义',
            aiStreaming: false,
            aiError: null,
            aiNoKey: false,
          },
        });
      },
      onTapZone: (zone) => {
        const st = useReaderStore.getState();
        if (st.selection) { closeSelection(); return; }
        if (st.activeDrawer) { useReaderStore.setState({ activeDrawer: null }); return; }
        const isScrolled = toReaderLayout(prefsRef.current.layout) === 'scroll';
        if (zone === 'left' && !isScrolled) void adapter.prev();
        else if (zone === 'right' && !isScrolled) void adapter.next();
        else useReaderStore.setState((s) => ({ immersive: !s.immersive }));
      },
      onKeyDown: (e) => shortcutHandlerRef.current(e),
    });
    adapterRef.current = adapter;

    const pre = epubPreloadRef.current;
    const bookSource: string | Promise<Blob> =
      pre && pre.bookId === bookId && !pre.controller.signal.aborted
        ? pre.promise
        : `/api/v1/books/${encodeURIComponent(bookId)}/file`;

    adapter.open(bookSource, initialTarget, initialMode, typographyPrefs)
      .then(({ toc, spineHrefs: hrefs }) => {
        if (cancelled) return;
        setAdapterToc(toc);
        setSpineHrefs(hrefs);
        adapter.setHighlights(highlightsRef.current);
        setBookLoading(false);
        introHideTimerRef.current = window.setTimeout(() => {
          const st = useReaderStore.getState();
          if (!st.activeDrawer && !st.selection) useReaderStore.setState({ immersive: true });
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
      if (introHideTimerRef.current !== null) { window.clearTimeout(introHideTimerRef.current); introHideTimerRef.current = null; }
      if (undoTimerRef.current !== null) { window.clearTimeout(undoTimerRef.current); undoTimerRef.current = null; }
      lookupAbortRef.current?.abort();
      adapter.destroy();
      adapterRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bookId, Boolean(bookDetail)]);

  // Highlight, Note, AI Lookup & Glossary Actions
  const saveHighlight = useCallback(async (opts: { color?: HighlightColor; note?: string; closeAfter?: boolean; toast?: string }) => {
    const sel = useReaderStore.getState().selection;
    if (!sel) return;
    const color = opts.color ?? sel.color;
    const note = opts.note !== undefined ? opts.note.trim() : undefined;
    try {
      if (sel.highlightId) {
        await api.updateHighlight(sel.highlightId, { color, ...(note !== undefined ? { note } : {}) });
        useReaderStore.getState().patchSelection({ color, ...(note !== undefined ? { initialNote: note } : {}) });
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
          note: note ?? '',
        });
        useReaderStore.getState().patchSelection({
          highlightId: created.id,
          color: toHighlightColor(created.color),
          initialNote: created.note,
        });
      }
      await refetchHighlights();
      queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
      if (opts.toast) pushToast(opts.toast, 'success');
      if (opts.closeAfter) closeSelection();
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '保存划线失败', 'error');
    }
  }, [bookId, closeSelection, pushToast, queryClient, refetchHighlights]);

  const handleDeleteHighlight = useCallback(async (id: string) => {
    try {
      await api.deleteHighlight(id);
      await refetchHighlights();
      queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
      if (useReaderStore.getState().selection?.highlightId === id) closeSelection();
      pushToast('已删除划线');
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '删除失败', 'error');
    }
  }, [bookId, closeSelection, pushToast, queryClient, refetchHighlights]);

  const handleTriggerAiLookup = useCallback(async () => {
    const sel = useReaderStore.getState().selection;
    if (!sel) return;
    lookupAbortRef.current?.abort();
    const controller = new AbortController();
    lookupAbortRef.current = controller;

    useReaderStore.getState().patchSelection({ panel: 'ai', aiText: '', aiStreaming: true, aiError: null, aiNoKey: false });
    try {
      await streamLookup(
        bookId,
        {
          selected_text: sel.quotedText,
          sentence_context: sel.sentenceContext || sel.quotedText,
          book_title: bookTitleRef.current,
          chapter_title: sel.chapterTitle,
        },
        {
          onDelta: ({ text }) => { if (!controller.signal.aborted) useReaderStore.getState().appendSelectionAiDelta(text); },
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
            useReaderStore.getState().patchSelection({
              aiStreaming: false,
              aiError: evt.message,
              aiNoKey: isMissingAiKeyError(evt.code, evt.message),
            });
          },
        },
        controller.signal,
      );
      if (!controller.signal.aborted) useReaderStore.getState().patchSelection({ aiStreaming: false });
    } catch (err) {
      if (controller.signal.aborted) return;
      const apiErr = err instanceof ApiError ? err : null;
      const msg = apiErr?.message || (err instanceof Error ? err.message : '释义请求失败');
      useReaderStore.getState().patchSelection({ aiStreaming: false, aiError: msg, aiNoKey: isMissingAiKeyError(apiErr?.code, msg) });
    } finally {
      if (lookupAbortRef.current === controller) lookupAbortRef.current = null;
    }
  }, [bookId]);

  const handleSaveSelectionGlossary = useCallback(async (draft: { source: string; target: string; status: GlossaryStatus }) => {
    const src = draft.source.trim();
    const tgt = draft.target.trim();
    if (!src || !tgt) { pushToast('请填写英文原词和中文译名', 'error'); return; }
    try {
      await api.createGlossaryTerm(bookId, { source_term: src, target_term: tgt, status: draft.status });
      queryClient.invalidateQueries({ queryKey: ['book-glossary', bookId] });
      queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
      useReaderStore.setState({ glossaryDirty: true });
      pushToast(`已加入术语表：${src} → ${tgt}（管理员可在后台重新翻译生效）`, 'success');
      closeSelection();
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '添加术语失败', 'error');
    }
  }, [bookId, closeSelection, pushToast, queryClient]);

  const updatePref = useCallback(<K extends keyof ReaderPrefs>(key: K, value: ReaderPrefs[K]) => {
    setPrefs((prev) => {
      const next = { ...prev, [key]: value };
      if (prefsSaveTimerRef.current !== null) window.clearTimeout(prefsSaveTimerRef.current);
      prefsSaveTimerRef.current = window.setTimeout(() => {
        api.updateReaderPrefs(next).then(() => queryClient.setQueryData(['reader-prefs'], next)).catch(() => {});
      }, 500);
      return next;
    });
  }, [queryClient]);

  // Derived theme tokens & progress readouts
  const t = READER_THEMES[toReaderTheme(prefs.theme)];
  const readerThemeStyle = useMemo(() => ({
    '--bg-canvas': t.bg,
    '--bg-surface': t.surface,
    '--bg-subtle': t.subtle,
    '--border-hairline': t.border,
    '--border-strong': t.border,
    '--ink-primary': t.ink,
    '--ink-secondary': t.tr,
    '--ink-muted': t.muted,
    '--accent': t.accent,
    '--accent-soft': t.accentSoft,
    '--btn-ink': t.accent,
    '--btn-ink-text': '#FAF8F4',
    '--r-chrome': t.chrome,
  } as CSSProperties), [t]);

  const tocItems = bookDetail?.toc?.length ? bookDetail.toc : adapterToc;
  const cachedHrefSet = useMemo(() => new Set(cachedSpineHrefs.map(normalizeRelHref)), [cachedSpineHrefs]);
  const currentSpineHref = normalizeRelHref(currentLocator?.spineHref ?? '');
  const isScrollLayout = toReaderLayout(prefs.layout) === 'scroll';
  const hasPrevChapter = (currentLocator?.sectionIndex ?? 0) > 0;
  const hasNextChapter = currentLocator != null && currentLocator.sectionIndex < currentLocator.sectionCount - 1;
  const showScrollChapterBar =
    isScrollLayout && !bookLoading && !bookError && (hasPrevChapter || hasNextChapter) &&
    ((currentLocator?.progression ?? 0) >= 0.85 || !immersive);

  const totalPct = Math.round((currentLocator?.totalProgression ?? 0) * 100);
  const chapterPct = Math.round((currentLocator?.progression ?? 0) * 100);
  const chapterPageText =
    currentLocator?.chapterPage != null && currentLocator?.chapterPages != null
      ? `第 ${currentLocator.chapterPage}/${currentLocator.chapterPages} 页`
      : `本章 ${chapterPct}%`;
  const printPageCompact = currentLocator?.printPage ? `p.${currentLocator.printPage}` : null;
  const printPageFull = currentLocator?.printPage
    ? /^\d+$/.test(currentLocator.printPage) && currentLocator.printPageTotal && /^\d+$/.test(currentLocator.printPageTotal)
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
  const footerMetaRight = [chapterWordsText ? `本章 ${chapterWordsText}` : null, chapterTimeText, locationText].filter(Boolean).join(' · ');
  const scrubberPct = Math.round(scrubberValue / 10);

  const scrubberPreviewChapter = useMemo(() => {
    if (!spineHrefs.length) return currentLocator?.chapterTitle || '';
    const idx = Math.min(spineHrefs.length - 1, Math.max(0, Math.floor((scrubberValue / 1000) * spineHrefs.length)));
    const href = spineHrefs[idx];
    const find = (list: AdapterTocItem[]): string | null => {
      for (const item of list) {
        if (normalizeRelHref(item.href) === href) return item.title;
        const nested = item.children?.length ? find(item.children) : null;
        if (nested) return nested;
      }
      return null;
    };
    return find(tocItems) || `第 ${idx + 1} / ${spineHrefs.length} 节`;
  }, [currentLocator?.chapterTitle, scrubberValue, spineHrefs, tocItems]);

  const goAdminBooks = () => {
    useReaderStore.setState({ activeDrawer: null });
    navigate({ to: '/admin', search: { tab: 'books' } });
  };

  return (
    <div
      className="relative flex h-full w-full flex-col overflow-hidden bg-[var(--bg-canvas)] text-[var(--ink-primary)] select-none"
      style={readerThemeStyle}
    >
      {/* Desktop Top Hover Strip (44px) to reveal chrome in immersive mode */}
      {!isMobile && immersive && (
        <div className="absolute inset-x-0 top-0 z-30 h-[44px]" onMouseEnter={() => useReaderStore.setState({ immersive: false })} />
      )}

      {/* Auto-Hiding Frosted Top Chrome */}
      <header
        className={`absolute inset-x-0 top-0 z-40 border-b border-[var(--border-hairline)] bg-[var(--r-chrome)] backdrop-blur-md transition-all duration-200 ${
          immersive ? 'pointer-events-none -translate-y-[105%] opacity-0' : 'translate-y-0 opacity-100'
        }`}
      >
        <div className="flex h-[52px] items-center justify-between gap-2 px-3 md:px-4">
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <button
              type="button"
              onClick={() => navigate({ to: '/' })}
              title="返回书库"
              className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[var(--ink-secondary)] transition-colors hover:bg-[var(--bg-subtle)]"
            >
              <ArrowLeft className="h-4 w-4" />
            </button>
            <div className="min-w-0">
              <div className="font-editorial truncate text-[13.5px] font-semibold leading-tight">
                {bookDetail?.title || '正在加载…'}
              </div>
              <div className="truncate text-[11px] leading-tight text-[var(--ink-muted)]">
                {currentLocator?.chapterTitle || bookDetail?.authors || ''}
              </div>
            </div>
          </div>

          {!isMobile && <BilingualTabs mode={bilingualMode} onSelect={(m) => void handleSetBilingualMode(m)} />}

          <div className="flex flex-1 items-center justify-end gap-0.5 md:gap-1">
            {(
              [
                { id: 'toc', icon: List, title: '目录 (C)', badge: null },
                { id: 'highlights', icon: BookMarked, title: '划线与笔记 (N)', badge: highlights.length || null },
                { id: 'glossary', icon: Languages, title: '本书术语表 (G)', badge: glossaryDirty ? '!' : glossary.length || null },
              ] as const
            ).map(({ id, icon: Icon, title, badge }) => {
              const active = activeDrawer === id;
              return (
                <button
                  key={id}
                  type="button"
                  title={title}
                  onClick={() => useReaderStore.getState().toggleDrawer(id)}
                  className={`relative inline-flex h-8 w-8 items-center justify-center rounded-lg transition-colors ${
                    active ? 'bg-[var(--accent-soft)] text-[var(--accent)]' : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]'
                  }`}
                >
                  <Icon className="h-4 w-4" />
                  {badge !== null && (
                    <span
                      className={`absolute -top-0.5 -right-0.5 flex h-3.5 min-w-[14px] items-center justify-center rounded-full px-1 text-[9px] font-semibold ${
                        badge === '!' ? 'bg-[var(--accent)] text-[#FAF8F4]' : 'bg-[var(--bg-subtle)] text-[var(--ink-secondary)]'
                      }`}
                    >
                      {badge}
                    </span>
                  )}
                </button>
              );
            })}

            <button
              type="button"
              title={isScrollLayout ? '当前连续滚动，点击切换分页模式' : '当前分页模式，点击切换连续滚动'}
              onClick={() => updatePref('layout', isScrollLayout ? 'single' : 'scroll')}
              className={`inline-flex h-8 items-center justify-center gap-1 rounded-lg px-2 text-[12px] font-medium transition-colors ${
                isScrollLayout ? 'bg-[var(--accent-soft)] text-[var(--accent)]' : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]'
              }`}
            >
              {isScrollLayout ? <ScrollText className="h-3.5 w-3.5" /> : <BookOpen className="h-3.5 w-3.5" />}
              {!isMobile && <span>{isScrollLayout ? '滚动' : '分页'}</span>}
            </button>

            <button
              type="button"
              title="排版与外观 (A)"
              onClick={() => useReaderStore.getState().toggleDrawer('appearance')}
              className={`font-editorial inline-flex h-8 w-8 items-center justify-center rounded-lg text-[13.5px] font-semibold transition-colors ${
                activeDrawer === 'appearance' ? 'bg-[var(--accent-soft)] text-[var(--accent)]' : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]'
              }`}
            >
              Aa
            </button>
          </div>
        </div>

        {isMobile && (
          <div className="px-3 pb-2">
            <BilingualTabs mode={bilingualMode} onSelect={(m) => void handleSetBilingualMode(m)} mobile />
          </div>
        )}
      </header>

      {/* Main Foliate-js Reading Canvas */}
      <main className="relative flex-1 overflow-hidden">
        <div ref={viewportRef} className="h-full w-full" />

        {/* Desktop Subtle Side Page Turn Buttons */}
        {!isMobile && !isScrollLayout && !bookLoading && !bookError &&
          ([
            { side: 'left-1', label: '上一页', icon: ChevronLeft, act: () => void adapterRef.current?.prev() },
            { side: 'right-1', label: '下一页', icon: ChevronRight, act: () => void adapterRef.current?.next() },
          ] as const).map(({ side, label, icon: Icon, act }) => (
            <button
              key={label}
              type="button"
              aria-label={label}
              onClick={act}
              className={`group absolute inset-y-16 ${side} z-20 flex w-10 items-center justify-center rounded-xl text-[var(--ink-muted)] opacity-0 transition-opacity hover:opacity-100 focus:opacity-100`}
            >
              <span className="flex h-9 w-9 items-center justify-center rounded-full border border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-sm">
                <Icon className="h-4 w-4" />
              </span>
            </button>
          ))}

        {/* Floating Chapter Switch Bar in Continuous Scroll Mode */}
        {showScrollChapterBar && (
          <div
            className="fixed left-1/2 z-36 flex -translate-x-1/2 items-center gap-1.5 rounded-full border border-[var(--border-hairline)] bg-[var(--r-chrome)] px-2 py-1 text-[12px] shadow-md backdrop-blur-md transition-all duration-200"
            style={{ bottom: immersive ? 26 : 64 }}
          >
            <button
              type="button"
              disabled={!hasPrevChapter}
              onClick={() => void adapterRef.current?.prevChapter()}
              className="inline-flex items-center gap-1 rounded-full px-2.5 py-1 font-medium text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] disabled:opacity-35"
            >
              <ChevronLeft className="h-3.5 w-3.5" /> 上一章
            </button>
            <span className="px-1 text-[11px] tabular-nums text-[var(--ink-muted)]">
              {(currentLocator?.sectionIndex ?? 0) + 1}/{currentLocator?.sectionCount ?? 1}
            </span>
            <button
              type="button"
              disabled={!hasNextChapter}
              onClick={() => void adapterRef.current?.nextChapter()}
              className={`inline-flex items-center gap-1 rounded-full px-2.5 py-1 font-medium disabled:opacity-35 ${
                hasNextChapter && (currentLocator?.progression ?? 0) >= 0.85
                  ? 'bg-[var(--accent)] text-[#FAF8F4]'
                  : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]'
              }`}
            >
              下一章 <ChevronRight className="h-3.5 w-3.5" />
            </button>
          </div>
        )}

        {bookLoading && (
          <div className="absolute inset-0 z-25 flex flex-col items-center justify-center gap-3 bg-[var(--bg-canvas)]">
            <div className="h-7 w-7 animate-spin rounded-full border-2 border-[var(--accent)] border-t-transparent" />
            <div className="text-[13px] text-[var(--ink-muted)]">正在打开《{bookDetail?.title || '电子书'}》…</div>
          </div>
        )}

        {bookError && (
          <div className="absolute inset-0 z-25 flex items-center justify-center bg-[var(--bg-canvas)] p-6">
            <div className="max-w-md rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 text-center shadow-sm">
              <div className="font-editorial text-[17px] font-semibold">无法渲染电子书</div>
              <p className="mt-2 text-[13px] text-[var(--ink-secondary)]">{bookError}</p>
              <button
                type="button"
                onClick={() => navigate({ to: '/' })}
                className="lecto-btn-ink mt-4 rounded-lg px-4 py-2 text-[13px] font-medium"
              >
                返回书库
              </button>
            </div>
          </div>
        )}
      </main>

      {/* Floating Read-Only Cache / Glossary Notice Pill */}
      <ChapterCacheNoticePill
        cacheStatus={chapterCacheStatus}
        activeJob={bookDetail?.active_translation_job ?? null}
        glossaryDirty={glossaryDirty}
        bilingualMode={bilingualMode}
        immersive={immersive}
        extraBottomOffset={showScrollChapterBar ? 44 : 0}
        isAdmin={isAdmin}
        onDismissCache={() =>
          useReaderStore.setState((s) => ({ chapterCacheStatus: s.chapterCacheStatus ? { ...s.chapterCacheStatus, dismissed: true } : null }))
        }
        onDismissGlossary={() => useReaderStore.setState({ glossaryDirty: false })}
        onGoAdminBooks={goAdminBooks}
      />

      {/* 5-Second Undo Jump Pill */}
      {previousJumpLocator && (
        <div
          className="fixed left-4 z-40 flex items-center gap-2.5 rounded-full bg-[#23201C] px-3.5 py-2 text-[12px] text-[#FAF8F4] shadow-lg transition-all"
          style={{ bottom: immersive ? 24 : 74 }}
        >
          <span className="opacity-80">已跳转位置</span>
          <button type="button" onClick={() => void handleUndoJump()} className="inline-flex items-center gap-1 font-semibold text-[#F5C396]">
            <RotateCcw className="h-3 w-3" /> 回到上一位置
          </button>
        </div>
      )}

      {/* Minimal Immersive Footer */}
      {showImmersiveFooter && (
        <div
          className={`pointer-events-none absolute inset-x-5 bottom-2 z-20 flex items-center justify-between gap-3 text-[11px] text-[var(--ink-muted)] transition-opacity duration-200 ${
            immersive ? 'opacity-80' : 'opacity-0'
          }`}
        >
          <span className="max-w-[52%] truncate">{currentLocator?.chapterTitle || bookDetail?.title || ''}</span>
          <button
            type="button"
            onClick={(e) => { e.stopPropagation(); cycleFooterMetric(); }}
            title="轻点切换：页码 / 字数与时长 / 全书位置"
            className={`shrink-0 rounded px-1 py-0.5 tabular-nums transition-opacity hover:opacity-100 ${immersive ? 'pointer-events-auto' : 'pointer-events-none'}`}
          >
            {immersiveRightLabel}
          </button>
        </div>
      )}

      {/* Auto-Hiding Bottom Progress Bar */}
      <footer
        className={`absolute inset-x-0 bottom-0 z-40 border-t border-[var(--border-hairline)] bg-[var(--r-chrome)] px-4 py-2.5 backdrop-blur-md transition-all duration-200 ${
          immersive ? 'pointer-events-none translate-y-[105%] opacity-0' : 'translate-y-0 opacity-100'
        }`}
      >
        <div className="mx-auto max-w-[780px]">
          <div className="mb-1.5 flex flex-wrap items-center justify-between gap-x-3 gap-y-0.5 text-[11px] tabular-nums text-[var(--ink-muted)]">
            <span className="min-w-0 truncate">
              {[currentLocator?.chapterTitle || bookDetail?.title || '', chapterPageText, printPageFull].filter(Boolean).join(' · ')}
            </span>
            {footerMetaRight && <span className="shrink-0">{footerMetaRight}</span>}
          </div>
          <div className="relative flex items-center gap-2.5">
            {scrubberDragging && (
              <div className="pointer-events-none absolute -top-12 left-1/2 -translate-x-1/2 whitespace-nowrap rounded-full border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1 text-[11.5px] shadow-md">
                {scrubberPreviewChapter} · <strong>{scrubberPct}%</strong>
              </div>
            )}
            <button
              type="button"
              onClick={() => void adapterRef.current?.prevChapter()}
              disabled={!hasPrevChapter}
              className="shrink-0 rounded-md px-2 py-1 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] disabled:opacity-35"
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
              onPointerUp={() => { setScrubberDragging(false); void handleJumpWithUndo({ fraction: scrubberValue / 1000 }); }}
              onKeyUp={() => void handleJumpWithUndo({ fraction: scrubberValue / 1000 })}
              className="h-1.5 flex-1 cursor-pointer accent-[var(--accent)]"
            />
            <span className="min-w-[44px] text-right text-[12px] tabular-nums text-[var(--ink-muted)]">
              {scrubberDragging ? scrubberPct : totalPct}%
            </span>
            <button
              type="button"
              onClick={() => void adapterRef.current?.nextChapter()}
              disabled={!hasNextChapter}
              className="shrink-0 rounded-md px-2 py-1 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] disabled:opacity-35"
            >
              下一章
            </button>
          </div>
        </div>
      </footer>

      {/* Selection Popover / Mobile Bottom Dock */}
      {selection && (
        <SelectionOverlay
          selection={selection}
          isMobile={isMobile}
          isAdmin={isAdmin}
          onApplyColor={(c, note) => void saveHighlight({ color: c, note })}
          onOpenPanel={(panel) => useReaderStore.getState().patchSelection({ panel })}
          onTriggerAi={() => void handleTriggerAiLookup()}
          onSaveNote={(note) => void saveHighlight({ note, closeAfter: true, toast: '已保存划线笔记' })}
          onSaveGlossary={(draft) => void handleSaveSelectionGlossary(draft)}
          onDeleteHighlight={(id) => void handleDeleteHighlight(id)}
          onCopy={(txt, label) => {
            navigator.clipboard?.writeText(txt).then(() => pushToast(label, 'success'), () => pushToast('复制失败', 'error'));
          }}
          onGoAiSettings={() => {
            closeSelection();
            navigate({ to: isAdmin ? '/admin' : '/settings', search: { tab: 'ai' } });
          }}
          onClose={closeSelection}
        />
      )}

      {/* Overlay Drawers */}
      {activeDrawer && (
        <div
          className="fixed inset-0 z-45 bg-[#161411]/25 transition-opacity"
          onClick={() => useReaderStore.setState({ activeDrawer: null })}
        />
      )}

      <aside
        aria-label="阅读器侧边面板"
        className={`fixed z-50 flex flex-col border-[var(--border-hairline)] bg-[var(--bg-surface)] text-[var(--ink-primary)] shadow-2xl transition-transform duration-200 ${
          isMobile
            ? `inset-x-0 bottom-0 h-[78vh] rounded-t-2xl border-t ${activeDrawer ? 'translate-y-0' : 'pointer-events-none translate-y-[104%]'}`
            : `inset-y-0 right-0 w-[364px] max-w-full border-l ${activeDrawer ? 'translate-x-0' : 'pointer-events-none translate-x-[104%]'}`
        }`}
      >
        {isMobile && <div className="mx-auto mt-2.5 h-1 w-10 rounded-full bg-[var(--border-hairline)]" />}
        <div className="flex items-center justify-between border-b border-[var(--border-hairline)] px-4 py-3.5">
          <span className="text-[14.5px] font-semibold">
            {activeDrawer === 'toc' && '章节目录'}
            {activeDrawer === 'highlights' && `划线与笔记 (${highlights.length})`}
            {activeDrawer === 'glossary' && `本书术语表 (${glossary.length})`}
            {activeDrawer === 'appearance' && '排版与外观'}
          </span>
          <button
            type="button"
            onClick={() => useReaderStore.setState({ activeDrawer: null })}
            className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-[var(--ink-muted)] hover:bg-[var(--bg-subtle)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex-1 overflow-y-auto px-4 py-3.5 select-text">
          {activeDrawer === 'toc' && (
            <div className="space-y-3">
              <div className="flex items-center gap-3 text-[11.5px] text-[var(--ink-muted)]">
                <span className="inline-flex items-center gap-1.5">
                  <span className="h-2 w-2 rounded-full bg-[var(--success)]" /> 已缓存译文（秒开）
                </span>
                <span>未标点为未译章节</span>
              </div>
              <TocTree
                items={tocItems}
                currentHref={currentSpineHref}
                cachedSet={cachedHrefSet}
                onSelect={(href) => {
                  void handleJumpWithUndo(href);
                  if (isMobile) useReaderStore.setState({ activeDrawer: null });
                }}
              />
            </div>
          )}

          {activeDrawer === 'highlights' && (
            <HighlightsList
              highlights={highlights}
              toc={tocItems}
              searchable
              onJump={(hl: HighlightDto) => {
                recordUndoSnapshot();
                void adapterRef.current?.goToHighlight(hl);
                if (isMobile) useReaderStore.setState({ activeDrawer: null });
              }}
              onUpdate={async (id, patch) => {
                try {
                  await api.updateHighlight(id, patch);
                  await refetchHighlights();
                  pushToast('笔记已更新', 'success');
                } catch (err) {
                  pushToast(err instanceof Error ? err.message : '更新失败', 'error');
                }
              }}
              onDelete={(id) => void handleDeleteHighlight(id)}
              onExport={() => setExportModalOpen(true)}
            />
          )}

          {activeDrawer === 'glossary' && (
            <div className="space-y-3">
              {glossaryDirty && (
                <div className="flex items-center justify-between gap-2 rounded-xl bg-[var(--accent-soft)] px-3 py-2.5 text-[12px] font-medium text-[var(--accent)]">
                  <span>术语已更新，管理员可在后台重新翻译生效</span>
                  {isAdmin && (
                    <button type="button" onClick={goAdminBooks} className="lecto-btn-ink inline-flex shrink-0 items-center gap-1 rounded-lg px-2.5 py-1 text-[11.5px]">
                      前往后台 <ArrowRight className="h-3 w-3" />
                    </button>
                  )}
                </div>
              )}
              <p className="text-[12px] leading-relaxed text-[var(--ink-muted)]">
                全站共享三态术语表：修改后自动作用于后续后台翻译；锁定词将在译后做确定性漂移校验。
              </p>
              <GlossaryEditor bookId={bookId} compact onChanged={() => useReaderStore.setState({ glossaryDirty: true })} />
            </div>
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
              onToggleFooter={(v) => useReaderStore.setState({ showImmersiveFooter: v })}
            />
          )}
        </div>
      </aside>

      {/* Shared Obsidian Markdown Export Modal (inherits active reader theme CSS variables) */}
      <MarkdownExportModal
        bookId={bookId}
        bookTitle={bookDetail?.title || 'lecto-notes'}
        open={exportModalOpen}
        onClose={() => setExportModalOpen(false)}
      />
    </div>
  );
}

// ============================================================================
// Compact Subcomponents
// ============================================================================

function BilingualTabs({ mode, onSelect, mobile = false }: { mode: BilingualMode; onSelect: (m: BilingualMode) => void; mobile?: boolean }) {
  return (
    <div
      className={
        mobile
          ? 'grid w-full grid-cols-3 gap-0.5 rounded-[9px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] p-[2.5px]'
          : 'inline-flex items-center gap-0.5 rounded-[10px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] p-[3px]'
      }
      role="tablist"
      aria-label="双语阅读模式"
    >
      {MODE_OPTIONS.map((opt) => {
        const active = mode === opt.id;
        return (
          <button
            key={opt.id}
            type="button"
            role="tab"
            aria-selected={active}
            title={`${opt.label} (快捷键 ${opt.keyHint})`}
            onClick={() => onSelect(opt.id)}
            className={`transition-all font-medium ${mobile ? 'rounded-[6px] py-1 text-[12px]' : 'rounded-[7px] px-3 py-1 text-[12.5px]'} ${
              active ? 'bg-[var(--bg-surface)] text-[var(--ink-primary)] shadow-xs' : 'text-[var(--ink-secondary)]'
            }`}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

function ChapterCacheNoticePill({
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
}: {
  cacheStatus: ChapterCacheStatus | null;
  activeJob: ActiveTranslationJobSummary | null;
  glossaryDirty: boolean;
  bilingualMode: BilingualMode;
  immersive: boolean;
  extraBottomOffset?: number;
  isAdmin: boolean;
  onDismissCache: () => void;
  onDismissGlossary: () => void;
  onGoAdminBooks: () => void;
}) {
  if (bilingualMode === 'original') return null;

  const jobActive = activeJob?.status === 'running' || activeJob?.status === 'queued';
  const needsCacheNotice = Boolean(
    cacheStatus && !cacheStatus.dismissed && (cacheStatus.state === 'uncached' || cacheStatus.state === 'partial'),
  );
  if (!needsCacheNotice && !glossaryDirty) return null;

  let content: ReactNode = null;
  let pulsing = false;
  let adminLabel: string | null = null;
  let onDismiss = onDismissGlossary;

  if (needsCacheNotice && cacheStatus) {
    onDismiss = onDismissCache;
    if (jobActive && activeJob) {
      pulsing = true;
      const activeJobHref = activeJob.current_chapter_href ? normalizeRelHref(activeJob.current_chapter_href) : '';
      const isThisChap = activeJob.status === 'running' && ((Boolean(activeJobHref) && activeJobHref === cacheStatus.spineHref) || cacheStatus.state === 'partial');
      const bookPct = activeJob.total_blocks ? Math.min(100, Math.round(((activeJob.completed_blocks ?? 0) / activeJob.total_blocks) * 100)) : null;
      const chapHint = activeJob.current_chapter_title ? ` · 正翻 ${activeJob.current_chapter_title}` : '';
      content = isThisChap && cacheStatus.totalCount > 0 ? (
        <>本章后台生成中（<strong className="tabular-nums">{cacheStatus.cachedCount}/{cacheStatus.totalCount}</strong> 段）</>
      ) : activeJob.status === 'running' && bookPct !== null ? (
        <>后台整书翻译中（<strong className="tabular-nums">{bookPct}%</strong>{chapHint}）</>
      ) : (
        <>{activeJob.status === 'queued' ? '后台翻译排队中' : '后台整书翻译中'}（<strong className="tabular-nums">{activeJob.completed_chapters}/{activeJob.total_chapters}</strong> 章{chapHint}）</>
      );
    } else {
      adminLabel = isAdmin ? '前往管理后台翻译' : null;
      content = isAdmin
        ? cacheStatus.state === 'partial'
          ? `本章仅有部分译文缓存（${cacheStatus.cachedCount}/${cacheStatus.totalCount} 段）`
          : '本章暂无译文缓存'
        : cacheStatus.state === 'partial'
          ? '本章译文尚未完整缓存，请联系管理员在后台翻译'
          : '本章暂无译文，请联系管理员在后台翻译';
    }
  } else {
    adminLabel = isAdmin ? '前往后台' : null;
    content = '术语已更新，管理员可在后台重新翻译生效';
  }

  return (
    <div
      className="fixed left-1/2 z-38 flex max-w-[calc(100vw-24px)] -translate-x-1/2 items-center gap-2.5 rounded-full border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3.5 py-1.5 text-[12.5px] shadow-md transition-all duration-200"
      style={{ bottom: (immersive ? 28 : 68) + extraBottomOffset }}
    >
      {pulsing && <span className="h-2 w-2 shrink-0 animate-pulse rounded-full bg-[var(--accent)]" />}
      <span className={`truncate ${pulsing ? '' : 'text-[var(--ink-secondary)]'}`}>{content}</span>
      {adminLabel && (
        <button
          type="button"
          onClick={onGoAdminBooks}
          className="inline-flex shrink-0 items-center gap-1 rounded-full bg-[var(--accent-soft)] px-2.5 py-0.5 text-[11.5px] font-medium text-[var(--accent)] hover:opacity-85"
        >
          {adminLabel} <ArrowRight className="h-3 w-3" />
        </button>
      )}
      <button type="button" onClick={onDismiss} title="暂时隐藏提示" className="text-[var(--ink-muted)] hover:text-[var(--ink-primary)]">
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

function SelectionOverlay({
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
}: {
  selection: ReaderSelectionState;
  isMobile: boolean;
  isAdmin: boolean;
  onApplyColor: (color: HighlightColor, noteDraft?: string) => void;
  onOpenPanel: (panel: ReaderSelectionState['panel']) => void;
  onTriggerAi: () => void;
  onSaveNote: (note: string) => void;
  onSaveGlossary: (draft: { source: string; target: string; status: GlossaryStatus }) => void;
  onDeleteHighlight: (id: string) => void;
  onCopy: (text: string, label: string) => void;
  onGoAiSettings: () => void;
  onClose: () => void;
}) {
  const [noteDraft, setNoteDraft] = useState(selection.initialNote);
  const [glossSrc, setGlossSrc] = useState(selection.quotedText.slice(0, 60));
  const [glossTgt, setGlossTgt] = useState('');
  const [glossLocked, setGlossLocked] = useState(false);

  // Sync local drafts when a new text selection or highlight is opened
  useEffect(() => {
    setNoteDraft(selection.initialNote);
    setGlossSrc(selection.quotedText.slice(0, 60));
    setGlossTgt('');
    setGlossLocked(false);
  }, [selection.cfi, selection.highlightId, selection.quotedText, selection.initialNote]);

  const desktopStyle = useMemo<CSSProperties>(() => {
    if (isMobile) return {};
    const panelWidth = selection.panel ? 364 : 340;
    const vw = typeof window !== 'undefined' ? window.innerWidth : 1200;
    const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
    const left = Math.max(12, Math.min(vw - panelWidth - 12, selection.rect.left + selection.rect.width / 2 - panelWidth / 2));
    const placeBelow = selection.rect.top < 96 || (Boolean(selection.panel) && selection.rect.top < 320);
    return placeBelow
      ? { left, top: Math.max(58, Math.min(vh - (selection.panel ? 340 : 64), selection.rect.bottom + 10)), width: panelWidth }
      : { left, bottom: Math.max(16, vh - selection.rect.top + 10), width: panelWidth };
  }, [isMobile, selection.panel, selection.rect]);

  const submitGlossary = () => onSaveGlossary({ source: glossSrc, target: glossTgt, status: glossLocked ? 'locked' : 'confirmed' });
  const panelCls = `${isMobile ? 'max-h-[48vh] p-4' : 'max-h-[340px] p-3.5'} overflow-y-auto border-t border-[var(--border-hairline)] bg-[var(--bg-surface)] text-[var(--ink-primary)] select-text`;

  return (
    <div
      className={`fixed z-60 overflow-hidden border border-white/12 bg-[#23201C] text-[#FAF8F4] shadow-2xl ${
        isMobile ? 'inset-x-0 bottom-0 rounded-t-2xl border-t' : 'rounded-xl'
      }`}
      style={desktopStyle}
      onClick={(e) => e.stopPropagation()}
    >
      {isMobile && <div className="mx-auto mt-2 h-1 w-9 rounded-full bg-white/25" />}

      {/* Compact Action Bar */}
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
                onClick={() => onApplyColor(ck, noteDraft)}
                className="h-5 w-5 rounded-full border-2 transition-transform hover:scale-110"
                style={{ backgroundColor: info.dot, borderColor: active ? '#FAF8F4' : 'transparent' }}
              />
            );
          })}
        </div>

        <div className="mx-1 h-4 w-px shrink-0 bg-white/15" />

        <div className="flex shrink-0 items-center gap-0.5">
          <button type="button" onClick={() => onOpenPanel(selection.panel === 'note' ? null : 'note')} className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[12px] font-medium text-[#EFEAE0] hover:bg-white/10">
            <Pencil className="h-3.5 w-3.5" /> 笔记
          </button>
          <button type="button" onClick={onTriggerAi} className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[12px] font-medium text-[#F5C396] hover:bg-white/10">
            <Sparkles className="h-3.5 w-3.5" /> AI 释义
          </button>
          <button type="button" onClick={() => onOpenPanel(selection.panel === 'glossary' ? null : 'glossary')} className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[12px] font-medium text-[#EFEAE0] hover:bg-white/10">
            <Plus className="h-3.5 w-3.5" /> 术语
          </button>
          <button type="button" onClick={() => { onCopy(selection.quotedText, '已复制选中原文'); onClose(); }} className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[12px] font-medium text-[#EFEAE0] hover:bg-white/10">
            <Copy className="h-3.5 w-3.5" /> 复制
          </button>
          {selection.highlightId && (
            <button type="button" title="删除划线" onClick={() => onDeleteHighlight(selection.highlightId!)} className="inline-flex items-center rounded-md px-1.5 py-1 text-[#F29B95] hover:bg-white/10">
              <Trash2 className="h-3.5 w-3.5" />
            </button>
          )}
          <button type="button" onClick={onClose} className="inline-flex items-center rounded-md p-1 text-white/65 hover:bg-white/10 hover:text-white">
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Expanded In-Place Panel */}
      {selection.panel === 'ai' && (
        <div className={panelCls}>
          <div className="mb-2 flex items-center justify-between">
            <span className="inline-flex items-center gap-1 rounded-full bg-[var(--accent-soft)] px-2 py-0.5 text-[11px] font-medium text-[var(--accent)]">
              <Sparkles className="h-3 w-3" /> {selection.aiKind || 'AI 语境释义'}
            </span>
            {selection.aiStreaming && <span className="text-[11px] text-[var(--ink-muted)]">流式解析中…</span>}
          </div>
          <div className="font-editorial mb-2.5 rounded-md border-l-2 border-l-[var(--accent)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[13px] text-[var(--ink-secondary)]">
            “{selection.quotedText.length > 100 ? `${selection.quotedText.slice(0, 100)}…` : selection.quotedText}”
          </div>
          {selection.aiNoKey ? (
            <div className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3 text-[12.5px]">
              <div>尚未配置 AI 划词释义接口。</div>
              <button type="button" onClick={onGoAiSettings} className="lecto-btn-ink mt-2 rounded-md px-3 py-1 text-[12px] font-medium">
                {isAdmin ? '前往管理后台配置全局 AI' : '前往个人设置配置 AI'}
              </button>
            </div>
          ) : selection.aiError ? (
            <div className="rounded-lg bg-red-500/10 p-2.5 text-[12.5px] text-red-600">
              {selection.aiError}
              <button type="button" onClick={onTriggerAi} className="ml-2 underline">重试</button>
            </div>
          ) : (
            <div className="mb-3 text-[13px]">
              {selection.aiText ? renderMiniMarkdown(selection.aiText) : <span className="text-[var(--ink-muted)]">正在结合上下文解析…</span>}
              {selection.aiStreaming && <span className="ml-0.5 inline-block animate-pulse opacity-60">▌</span>}
            </div>
          )}
          {selection.aiText && !selection.aiStreaming && (
            <div className="flex flex-wrap items-center gap-2 border-t border-[var(--border-hairline)] pt-2.5">
              <button type="button" onClick={() => onSaveNote(selection.aiText)} className="lecto-btn-ink rounded-md px-2.5 py-1 text-[12px] font-medium">存为划线笔记</button>
              <button type="button" onClick={() => onOpenPanel('glossary')} className="rounded-md border border-[var(--border-hairline)] px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--bg-subtle)]">加入术语表</button>
              <button type="button" onClick={() => onCopy(selection.aiText, '已复制 AI 释义')} className="rounded-md px-2 py-1 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]">复制释义</button>
            </div>
          )}
        </div>
      )}

      {selection.panel === 'note' && (
        <div className={panelCls}>
          <div className="mb-1.5 text-[12px] text-[var(--ink-muted)]">为所选片段添加批注（支持 Obsidian Markdown 导出）</div>
          <textarea
            autoFocus
            rows={3}
            value={noteDraft}
            onChange={(e) => setNoteDraft(e.target.value)}
            onKeyDown={(e: ReactKeyboardEvent<HTMLTextAreaElement>) => {
              if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') { e.preventDefault(); onSaveNote(noteDraft); }
            }}
            placeholder="写下你的批注、翻译商榷或思考…（⌘↵ 保存）"
            className="lecto-input resize-y py-2 text-[13px] leading-relaxed"
          />
          <div className="mt-2.5 flex items-center justify-end gap-2">
            <button type="button" onClick={onClose} className="rounded-md px-2.5 py-1 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]">取消</button>
            <button type="button" onClick={() => onSaveNote(noteDraft)} className="lecto-btn-ink rounded-md px-3 py-1 text-[12px] font-medium">保存笔记</button>
          </div>
        </div>
      )}

      {selection.panel === 'glossary' && (
        <div className={panelCls}>
          <div className="mb-2.5 text-[12.5px] font-semibold">加入本书术语表</div>
          <div className="space-y-2">
            <div>
              <label className="mb-1 block text-[11.5px] text-[var(--ink-muted)]">英文原词</label>
              <input type="text" value={glossSrc} onChange={(e) => setGlossSrc(e.target.value)} className="lecto-input py-1.5 text-[13px]" />
            </div>
            <div>
              <label className="mb-1 block text-[11.5px] text-[var(--ink-muted)]">统一中文译名</label>
              <input
                autoFocus
                type="text"
                placeholder="输入译名，回车保存"
                value={glossTgt}
                onChange={(e) => setGlossTgt(e.target.value)}
                onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); submitGlossary(); } }}
                className="lecto-input py-1.5 text-[13px]"
              />
            </div>
            <label className="flex cursor-pointer items-center gap-1.5 text-[12px]">
              <input type="checkbox" checked={glossLocked} onChange={(e) => setGlossLocked(e.target.checked)} className="accent-[var(--accent)]" />
              <span>🔒 锁定强校验（译后机械核查防漂移）</span>
            </label>
          </div>
          <div className="mt-3 flex items-center justify-end gap-2">
            <button type="button" onClick={onClose} className="rounded-md px-2.5 py-1 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]">取消</button>
            <button type="button" onClick={submitGlossary} className="lecto-btn-ink rounded-md px-3 py-1 text-[12px] font-medium">保存并应用</button>
          </div>
        </div>
      )}
    </div>
  );
}

function OptionGroup<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: string;
  options: ReadonlyArray<readonly [T, string]>;
  onChange: (v: T) => void;
}) {
  return (
    <div>
      <div className="mb-2 text-[12px] font-medium text-[var(--ink-muted)]">{label}</div>
      <div className="grid grid-cols-3 gap-1.5">
        {options.map(([id, text]) => (
          <button
            key={id}
            type="button"
            onClick={() => onChange(id)}
            className={`rounded-lg border py-1.5 text-[12px] font-medium transition-colors ${
              value === id
                ? 'border-[var(--accent)] bg-[var(--accent)] text-[#FAF8F4]'
                : 'border-[var(--border-hairline)] bg-[var(--bg-canvas)] text-[var(--ink-primary)]'
            }`}
          >
            {text}
          </button>
        ))}
      </div>
    </div>
  );
}

function SliderRow({
  label,
  display,
  min,
  max,
  step,
  value,
  onChange,
}: {
  label: string;
  display: string;
  min: number;
  max: number;
  step: number;
  value: number;
  onChange: (v: number) => void;
}) {
  return (
    <div>
      <div className="mb-1 flex items-center justify-between text-[12px]">
        <span className="text-[var(--ink-muted)]">{label}</span>
        <span className="font-medium tabular-nums">{display}</span>
      </div>
      <input type="range" min={min} max={max} step={step} value={value} onChange={(e) => onChange(Number(e.target.value))} className="w-full accent-[var(--accent)]" />
    </div>
  );
}

function AppearanceDrawerBody({
  prefs,
  isMobile,
  trScale,
  trOpacity,
  showImmersiveFooter,
  onUpdatePref,
  onChangeTrScale,
  onChangeTrOpacity,
  onToggleFooter,
}: {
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
  return (
    <div className="space-y-5">
      <div>
        <div className="mb-2 text-[12px] font-medium text-[var(--ink-muted)]">阅读主题</div>
        <div className="grid grid-cols-4 gap-2">
          {([['paper', '暖白', '#FAF8F4', '#211E1A'], ['sepia', '羊皮', '#F3EBD8', '#2F271E'], ['sage', '青绿', '#EDF2EC', '#1E2822'], ['night', '墨夜', '#161513', '#DDD7CC']] as const).map(
            ([id, label, bg, fg]) => (
              <button
                key={id}
                type="button"
                onClick={() => onUpdatePref('theme', id)}
                className={`rounded-xl border-2 py-2.5 text-center text-[12px] font-medium transition-all ${
                  prefs.theme === id ? 'border-[var(--accent)]' : 'border-[var(--border-hairline)]'
                }`}
                style={{ backgroundColor: bg, color: fg }}
              >
                {label}
              </button>
            ),
          )}
        </div>
      </div>

      <OptionGroup label="中英文字体配对" value={prefs.font} options={[['serif', '书卷衬线'], ['sans', '现代无衬线'], ['kai', '温润楷宋']]} onChange={(v) => onUpdatePref('font', v)} />
      <OptionGroup label={`版式布局${isMobile ? '（手机自动单栏）' : ''}`} value={prefs.layout} options={[['single', '分页单栏'], ['two-col', '分页双栏'], ['scroll', '连续滚动']]} onChange={(v) => onUpdatePref('layout', v)} />

      <div>
        <div className="mb-1.5 flex items-center justify-between text-[12px]">
          <span className="text-[var(--ink-muted)]">字号</span>
          <span className="font-medium tabular-nums">{prefs.font_size}px</span>
        </div>
        <div className="flex items-center gap-2">
          <button type="button" onClick={() => onUpdatePref('font_size', Math.max(14, prefs.font_size - 1))} className="rounded-md border border-[var(--border-hairline)] px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--bg-subtle)]">A-</button>
          <input type="range" min={14} max={28} step={1} value={prefs.font_size} onChange={(e) => onUpdatePref('font_size', Number(e.target.value))} className="flex-1 accent-[var(--accent)]" />
          <button type="button" onClick={() => onUpdatePref('font_size', Math.min(28, prefs.font_size + 1))} className="rounded-md border border-[var(--border-hairline)] px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--bg-subtle)]">A+</button>
        </div>
      </div>

      <SliderRow label="行距" display={prefs.line_height.toFixed(2)} min={1.4} max={2.2} step={0.05} value={prefs.line_height} onChange={(v) => onUpdatePref('line_height', v)} />
      <OptionGroup label="单栏页边距" value={prefs.margin} options={[['narrow', '宽正文'], ['medium', '适中'], ['wide', '大留白']]} onChange={(v) => onUpdatePref('margin', v)} />

      <div className="space-y-3 border-t border-[var(--border-hairline)] pt-4">
        <SliderRow label="双语译文相对字号" display={`${Math.round(trScale * 100)}%`} min={0.8} max={1.0} step={0.01} value={trScale} onChange={onChangeTrScale} />
        <SliderRow label="双语译文柔和度" display={`${Math.round(trOpacity * 100)}%`} min={0.55} max={1.0} step={0.02} value={trOpacity} onChange={onChangeTrOpacity} />
        <label className="flex cursor-pointer items-center justify-between pt-1 text-[12.5px]">
          <span className="text-[var(--ink-secondary)]">沉浸态显示底部极简页脚</span>
          <input type="checkbox" checked={showImmersiveFooter} onChange={(e) => onToggleFooter(e.target.checked)} className="accent-[var(--accent)]" />
        </label>
      </div>
    </div>
  );
}
