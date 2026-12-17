import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useParams, useSearch } from '@tanstack/react-router';
import {
  ArrowLeft,
  ArrowRight,
  ChevronLeft,
  ChevronRight,
  List,
  Moon,
  RotateCcw,
  Search,
  SlidersHorizontal,
  StickyNote,
  Sun,
  Trash2,
  X,
} from 'lucide-react';
import { GlossaryEditor } from '@/components/GlossaryEditor';
import { MarkdownExportModal } from '@/components/MarkdownExportModal';
import { APP_THEME_COLORS, HighlightsList, jobProgress, setDocumentThemeColor, useToastMutation } from '@/components/shared';
import {
  api,
  type ActiveTranslationJobSummary,
  type HighlightDto,
  type ManifestSpineItemDto,
  type ReaderPrefs,
} from '@/lib/api/client';
import { streamLookup } from '@/lib/api/sse';
import {
  HIGHLIGHT_COLOR_KEYS,
  HIGHLIGHT_COLORS,
  LectoReaderEngine,
  normalizeRelHref,
  READER_FONT_PAIRS,
  READER_THEME_LIST,
  READER_THEMES,
  readerThemeVars,
  type BilingualMode,
  type ChapterLoadMeta,
  type FootnoteClickEvent,
  type HighlightColor,
  type ImageClickEvent,
  type ReaderLocator,
  type TextSelectionEvent,
  type TocItem,
  type TypographyPrefs,
  type ViewportRect,
} from '@/lib/reader-engine';
import {
  useReaderStore,
  type ChapterCacheStatus,
  type ReaderSelectionState,
} from '@/stores/readerStore';
import { useUiStore } from '@/stores/uiStore';

/** Matches backend `ReaderPrefs::default()` (fallback only while `/settings/reader` loads). */
const DEFAULT_PREFS: ReaderPrefs = {
  theme: 'paper',
  font: 'serif',
  font_size: 18,
  line_height: 1.78,
  layout: 'scroll',
  margin: 'medium',
  default_bilingual_mode: 'dual',
  veil: true,
  spotlight: true,
  show_inline_notes: true,
  tr_scale: 0.89,
  tr_opacity: 0.9,
};

const VERNIER_TICKS = Array.from({ length: 41 }, (_, i) => i);
const BILINGUAL_MODES = [
  ['original', 'EN', '1'],
  ['dual', '双语', '2'],
  ['translated', '中', '3'],
] as const;

const oneOf = <T extends string>(val: string | null | undefined, allowed: readonly T[], fallback: T): T =>
  val && (allowed as readonly string[]).includes(val) ? (val as T) : fallback;

const toBilingualMode = (raw?: string | null): BilingualMode =>
  oneOf(raw, ['original', 'dual', 'translated'] as const, 'dual');

const isMissingAiKeyError = (msg?: string | null): boolean =>
  Boolean(msg && (msg.includes('AI_NOT_CONFIGURED') || msg.includes('尚未配置')));

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName.toLowerCase();
  return (
    tag === 'input' ||
    tag === 'textarea' ||
    tag === 'select' ||
    target.isContentEditable ||
    Boolean(target.closest('[contenteditable="true"]'))
  );
}

function makeSelection(
  base: TextSelectionEvent,
  opts?: Partial<Pick<ReaderSelectionState, 'highlightId' | 'color' | 'initialNote' | 'openNote'>>,
): ReaderSelectionState {
  return { highlightId: null, color: 'yellow', initialNote: '', ...base, ...opts };
}

function floatingCardStyle(
  rect: ViewportRect,
  width: number,
  opts: { placeBelow: boolean; minTop?: number; bottomReserve: number; gap: number },
): CSSProperties {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const safeWidth = Math.min(width, Math.max(240, vw - 32));
  const rightMargin = vw >= 900 ? 84 : 16;
  const left = Math.max(16, Math.min(vw - safeWidth - rightMargin, rect.left + rect.width / 2 - safeWidth / 2));
  return opts.placeBelow
    ? { left, top: Math.max(opts.minTop ?? 0, Math.min(vh - opts.bottomReserve, rect.bottom + opts.gap)), width: safeWidth }
    : { left, bottom: Math.max(24, vh - rect.top + opts.gap), width: safeWidth };
}

function flattenToc(items: TocItem[], depth = 0): Array<{ item: TocItem; depth: number }> {
  const out: Array<{ item: TocItem; depth: number }> = [];
  for (const item of items) {
    out.push({ item, depth });
    if (item.children?.length) out.push(...flattenToc(item.children, depth + 1));
  }
  return out;
}

function renderMiniMarkdown(text: string): ReactNode {
  if (!text) return null;
  return text.split('\n').map((line, lineIdx) =>
    !line.trim() ? (
      <div key={lineIdx} className="h-2" />
    ) : (
      <div key={lineIdx} className="leading-[1.7]">
        {line.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((seg, i) =>
          seg.startsWith('**') && seg.endsWith('**') && seg.length > 4 ? (
            <strong key={i} className="font-semibold text-[var(--r-ink)]">{seg.slice(2, -2)}</strong>
          ) : seg.startsWith('`') && seg.endsWith('`') && seg.length > 2 ? (
            <code key={i} className="font-r-mono border-b border-[var(--r-hairline-strong)] px-0.5 text-[12px] text-[var(--r-ink)]">
              {seg.slice(1, -1)}
            </code>
          ) : (
            <span key={i}>{seg}</span>
          ),
        )}
      </div>
    ),
  );
}

function useIsMobile(): boolean {
  const [isMobile, setIsMobile] = useState(() => (typeof window !== 'undefined' ? window.innerWidth < 768 : false));
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(max-width: 767px)');
    const update = () => setIsMobile(mq.matches);
    update();
    mq.addEventListener('change', update);
    return () => mq.removeEventListener('change', update);
  }, []);
  return isMobile;
}

/** Tracks soft-keyboard overlap via VisualViewport so fixed bottom sheets stay visible on mobile. */
function useKeyboardInset(active: boolean): number {
  const [inset, setInset] = useState(0);
  useEffect(() => {
    const vv = active ? window.visualViewport : null;
    if (!vv) {
      setInset(0);
      return;
    }
    const update = () => {
      const offset = Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop));
      setInset(offset > 80 ? offset : 0);
    };
    update();
    vv.addEventListener('resize', update);
    vv.addEventListener('scroll', update);
    return () => {
      vv.removeEventListener('resize', update);
      vv.removeEventListener('scroll', update);
    };
  }, [active]);
  return inset;
}

function ToolBtn({
  active,
  dot,
  title,
  onClick,
  className = '',
  children,
}: {
  active?: boolean;
  dot?: boolean;
  title: string;
  onClick: (e: ReactMouseEvent<HTMLButtonElement>) => void;
  className?: string;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={onClick}
      className={`inline-flex shrink-0 items-center gap-1 whitespace-nowrap border px-2 py-1 text-[11px] transition md:px-2.5 ${
        active
          ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] text-[var(--r-accent)]'
          : 'border-[var(--r-hairline)] text-[var(--r-muted)] hover:border-[var(--r-hairline-strong)] hover:text-[var(--r-ink)]'
      } ${className}`}
    >
      {dot && (
        <span
          className={`h-1.5 w-1.5 rounded-full transition ${
            active ? 'bg-[var(--r-accent)] shadow-[0_0_8px_var(--r-accent)]' : 'bg-[var(--r-muted)] opacity-40'
          }`}
        />
      )}
      {children}
    </button>
  );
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

  const {
    bilingualMode,
    activeDrawer,
    glossaryDirty,
    previousJumpLocator,
    chapterCacheStatus,
    selection,
    currentLocator,
    toggleDrawer,
  } = useReaderStore();

  const [bookLoading, setBookLoading] = useState(true);
  const [bookError, setBookError] = useState<string | null>(null);
  const [manifestToc, setManifestToc] = useState<TocItem[]>([]);
  const [spineItems, setSpineItems] = useState<ManifestSpineItemDto[]>([]);
  const [localPrefs, setLocalPrefs] = useState<ReaderPrefs | null>(null);
  const [slots, setSlots] = useState<{ header: HTMLDivElement; footer: HTMLDivElement } | null>(null);
  const [highlightMarks, setHighlightMarks] = useState<Array<{ highlight: HighlightDto; ratio: number }>>([]);
  const [layoutTick, setLayoutTick] = useState(0);
  const [exportModalOpen, setExportModalOpen] = useState(false);
  const [activeFootnote, setActiveFootnote] = useState<FootnoteClickEvent | null>(null);
  const [lightboxImage, setLightboxImage] = useState<ImageClickEvent | null>(null);
  const [chromeVisible, setChromeVisible] = useState(true);

  const activeFootnoteRef = useRef<FootnoteClickEvent | null>(null);
  activeFootnoteRef.current = activeFootnote;
  const isMobileRef = useRef(isMobile);
  isMobileRef.current = isMobile;
  const downScrollAccumRef = useRef(0);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const engineRef = useRef<LectoReaderEngine | null>(null);
  const activeChapterMetaRef = useRef<ChapterLoadMeta | null>(null);
  const cacheFetchSeqRef = useRef(0);
  const progressSaveTimerRef = useRef<number | null>(null);
  const prefsSaveTimerRef = useRef<number | null>(null);
  const undoTimerRef = useRef<number | null>(null);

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
  const { data: serverPrefs, isError: prefsError } = useQuery({
    queryKey: ['reader-prefs'],
    queryFn: () => api.getReaderPrefs(),
  });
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

  const prefs = localPrefs ?? serverPrefs ?? DEFAULT_PREFS;
  const prefsReady = Boolean(serverPrefs) || prefsError;

  const updatePref = useCallback(
    <K extends keyof ReaderPrefs>(key: K, value: ReaderPrefs[K]) => {
      setLocalPrefs((prev) => {
        const next = { ...(prev ?? serverPrefs ?? DEFAULT_PREFS), [key]: value };
        if (prefsSaveTimerRef.current !== null) window.clearTimeout(prefsSaveTimerRef.current);
        prefsSaveTimerRef.current = window.setTimeout(() => {
          api.updateReaderPrefs(next).then(() => queryClient.setQueryData(['reader-prefs'], next)).catch(() => {});
        }, 450);
        return next;
      });
    },
    [queryClient, serverPrefs],
  );

  const typography: TypographyPrefs = useMemo(
    () => ({
      theme: oneOf(prefs.theme, ['paper', 'sepia', 'sage', 'night'] as const, 'paper'),
      font: oneOf(prefs.font, ['serif', 'sans', 'kai'] as const, 'serif'),
      fontSize: prefs.font_size,
      lineHeight: prefs.line_height,
      layout: oneOf(prefs.layout, ['scroll', 'parallel'] as const, 'scroll'),
      margin: oneOf(prefs.margin, ['narrow', 'medium', 'wide'] as const, 'medium'),
      bilingualFontScale: prefs.tr_scale,
      bilingualOpacity: prefs.tr_opacity,
    }),
    [prefs],
  );

  useEffect(() => { engineRef.current?.setTypography(typography); }, [typography]);
  useEffect(() => {
    engineRef.current?.setReadingAssists({
      veil: prefs.veil,
      spotlight: prefs.spotlight,
      showInlineNotes: prefs.show_inline_notes,
    });
  }, [prefs.veil, prefs.spotlight, prefs.show_inline_notes]);
  useEffect(() => { engineRef.current?.setHighlights(highlights); }, [highlights]);
  useEffect(() => {
    if (!isMobile || activeDrawer) {
      downScrollAccumRef.current = 0;
      setChromeVisible(true);
    }
  }, [isMobile, activeDrawer]);
  useEffect(() => {
    setDocumentThemeColor(READER_THEMES[typography.theme].bg);
    return () => setDocumentThemeColor(APP_THEME_COLORS[useUiStore.getState().theme]);
  }, [typography.theme]);

  useEffect(() => {
    const onResize = () => setLayoutTick((n) => n + 1);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  useEffect(() => {
    const raf = requestAnimationFrame(() => {
      const engine = engineRef.current;
      if (!engine) return setHighlightMarks([]);
      const byId = new Map(highlights.map((h) => [h.id, h]));
      const next: Array<{ highlight: HighlightDto; ratio: number }> = [];
      for (const item of engine.getChapterHighlightPositions()) {
        const hl = byId.get(item.id);
        if (hl) next.push({ highlight: hl, ratio: item.ratio });
      }
      setHighlightMarks(next);
    });
    return () => cancelAnimationFrame(raf);
  }, [highlights, currentLocator?.spineHref, bilingualMode, typography, prefs.show_inline_notes, layoutTick]);

  const persistReadingState = useCallback(
    (locator: ReaderLocator | null, modeOverride?: BilingualMode) => {
      if (!locator) return;
      api
        .upsertReadingState(bookId, {
          status: locator.totalProgression >= 0.985 ? 'finished' : 'reading',
          anchor: locator.anchor || null,
          spine_href: locator.spineHref || null,
          progression: locator.progression,
          total_progression: locator.totalProgression,
          bilingual_mode: modeOverride ?? useReaderStore.getState().bilingualMode,
        })
        .catch(() => {});
    },
    [bookId],
  );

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

  // Read-only chapter translation cache loader (single block-count source from engine chapter meta)
  const loadCachedChapterTranslations = useCallback(
    async (spineHref: string, silentPoll = false) => {
      if (!spineHref) return;
      const normHref = normalizeRelHref(spineHref);
      const meta = activeChapterMetaRef.current;
      const totalCount = meta && normalizeRelHref(meta.spineHref) === normHref ? meta.blockCount : 0;
      if (totalCount === 0) {
        useReaderStore.setState({ chapterCacheStatus: null });
        return;
      }
      const reqSeq = ++cacheFetchSeqRef.current;
      try {
        const { blocks } = await api.getChapterTranslations(bookId, normHref);
        if (cacheFetchSeqRef.current !== reqSeq) return;
        if (blocks.length > 0) {
          engineRef.current?.applyChapterTranslations(normHref, blocks);
          setLayoutTick((n) => n + 1);
        }
        const prev = useReaderStore.getState().chapterCacheStatus;
        const dismissed = silentPoll && prev?.spineHref === normHref && prev.dismissed;
        if (blocks.length >= totalCount) {
          useReaderStore.setState({ chapterCacheStatus: null });
          if (silentPoll) queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
        } else {
          useReaderStore.setState({
            chapterCacheStatus: { spineHref: normHref, cachedCount: blocks.length, totalCount, dismissed },
          });
        }
      } catch {
        if (cacheFetchSeqRef.current !== reqSeq || silentPoll) return;
        useReaderStore.setState({
          chapterCacheStatus: { spineHref: normHref, cachedCount: 0, totalCount, dismissed: false },
        });
      }
    },
    [bookId, queryClient],
  );

  // Re-pull active chapter translations whenever book-detail's 3s poll reports new translated blocks/chapters
  useEffect(() => {
    if (bilingualMode === 'original') return;
    const st = useReaderStore.getState().chapterCacheStatus;
    if (st) void loadCachedChapterTranslations(st.spineHref, true);
  }, [
    bilingualMode,
    bookDetail?.active_translation_job?.completed_blocks,
    bookDetail?.active_translation_job?.status,
    bookDetail?.cached_chapters_count,
    loadCachedChapterTranslations,
  ]);

  const handleSetBilingualMode = (nextMode: BilingualMode) => {
    if (useReaderStore.getState().bilingualMode === nextMode) return;
    useReaderStore.setState({ bilingualMode: nextMode });
    engineRef.current?.setBilingualMode(nextMode);
    persistReadingState(useReaderStore.getState().currentLocator, nextMode);
    if (nextMode === 'original') {
      useReaderStore.setState({ chapterCacheStatus: null });
    } else {
      const href = activeChapterMetaRef.current?.spineHref || useReaderStore.getState().currentLocator?.spineHref;
      if (href) void loadCachedChapterTranslations(href, false);
    }
  };

  const recordUndoSnapshot = useCallback(() => {
    const cur = useReaderStore.getState().currentLocator;
    if (!cur?.spineHref) return;
    useReaderStore.setState({ previousJumpLocator: cur });
    if (undoTimerRef.current !== null) window.clearTimeout(undoTimerRef.current);
    undoTimerRef.current = window.setTimeout(() => useReaderStore.setState({ previousJumpLocator: null }), 5000);
  }, []);

  const jumpToHighlight = (hl: HighlightDto) => {
    recordUndoSnapshot();
    void engineRef.current?.goToHighlight(hl);
  };

  const handleUndoJump = async () => {
    const snap = useReaderStore.getState().previousJumpLocator;
    if (!snap) return;
    useReaderStore.setState({ previousJumpLocator: null });
    if (undoTimerRef.current !== null) {
      window.clearTimeout(undoTimerRef.current);
      undoTimerRef.current = null;
    }
    await engineRef.current?.goTo({ spineHref: snap.spineHref, anchor: snap.anchor || null, progression: snap.progression });
  };

  const closeSelection = useCallback(() => {
    useReaderStore.setState({ selection: null });
    engineRef.current?.clearSelection();
  }, []);

  const shortcutHandlerRef = useRef<(e: KeyboardEvent) => void>(() => {});
  shortcutHandlerRef.current = (e: KeyboardEvent) => {
    if (exportModalOpen || e.metaKey || e.ctrlKey || e.altKey || isEditableTarget(e.target)) return;
    const store = useReaderStore.getState();
    const k = e.key;

    if (k === 'Escape') {
      if (lightboxImage) { e.preventDefault(); setLightboxImage(null); return; }
      if (activeFootnote) { e.preventDefault(); setActiveFootnote(null); return; }
      if (store.selection) { e.preventDefault(); closeSelection(); return; }
      if (store.activeDrawer) { e.preventDefault(); useReaderStore.setState({ activeDrawer: null }); }
      return;
    }
    if (lightboxImage || ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown'].includes(k)) return;

    if (k === ' ') {
      e.preventDefault();
      void (e.shiftKey ? engineRef.current?.prev() : engineRef.current?.next());
      return;
    }

    const actions: Record<string, () => void> = {
      '1': () => handleSetBilingualMode('original'),
      '2': () => handleSetBilingualMode('dual'),
      '3': () => handleSetBilingualMode('translated'),
      v: () => updatePref('veil', !prefs.veil),
      f: () => updatePref('spotlight', !prefs.spotlight),
      c: () => store.toggleDrawer('toc'),
      n: () => store.toggleDrawer('highlights'),
      g: () => store.toggleDrawer('glossary'),
      a: () => store.toggleDrawer('console'),
      k: () => void engineRef.current?.prev(),
      j: () => void engineRef.current?.next(),
      arrowleft: () => void (e.shiftKey ? engineRef.current?.prevChapter() : engineRef.current?.prev()),
      arrowright: () => void (e.shiftKey ? engineRef.current?.nextChapter() : engineRef.current?.next()),
    };
    const fn = actions[k.toLowerCase()];
    if (fn) {
      e.preventDefault();
      fn();
    }
  };

  useEffect(() => {
    const fn = (e: KeyboardEvent) => shortcutHandlerRef.current(e);
    window.addEventListener('keydown', fn);
    return () => window.removeEventListener('keydown', fn);
  }, []);

  // Mount & open LectoReaderEngine once both bookDetail and serverPrefs have resolved
  const initialBookReadyRef = useRef<string | null>(null);
  useEffect(() => {
    if (!viewportRef.current || !bookDetail || !prefsReady || initialBookReadyRef.current === bookId) return;
    initialBookReadyRef.current = bookId;

    const initialMode = toBilingualMode(bookDetail.state?.bilingual_mode || prefs.default_bilingual_mode);
    const initialTarget = {
      spineHref: search.href || bookDetail.state?.spine_href || null,
      anchor: search.anchor || bookDetail.state?.anchor || null,
      progression: search.href || search.anchor ? 0 : (bookDetail.state?.progression ?? 0),
    };

    useReaderStore.getState().resetForBook(initialMode);
    let cancelled = false;
    setBookLoading(true);
    setBookError(null);
    setActiveFootnote(null);
    setLightboxImage(null);

    const engine = new LectoReaderEngine(
      viewportRef.current,
      {
        typography,
        assists: { veil: prefs.veil, spotlight: prefs.spotlight, showInlineNotes: prefs.show_inline_notes },
        mode: initialMode,
      },
      {
        onRelocate: (locator) => {
          useReaderStore.setState({ currentLocator: locator });
          if (progressSaveTimerRef.current !== null) window.clearTimeout(progressSaveTimerRef.current);
          progressSaveTimerRef.current = window.setTimeout(() => persistReadingState(locator), 900);
        },
        onChapterLoad: (meta) => {
          activeChapterMetaRef.current = meta;
          downScrollAccumRef.current = 0;
          setChromeVisible(true);
          setActiveFootnote(null);
          useReaderStore.setState({ selection: null });
          if (useReaderStore.getState().bilingualMode !== 'original') {
            void loadCachedChapterTranslations(meta.spineHref, false);
          } else {
            useReaderStore.setState({ chapterCacheStatus: null });
          }
        },
        onTextSelect: (evt) => {
          setActiveFootnote(null);
          useReaderStore.setState({ selection: makeSelection(evt) });
        },
        onHighlightClick: ({ highlightId, rect }) => {
          const found = highlightsRef.current.find((h) => h.id === highlightId);
          if (!found) return;
          setActiveFootnote(null);
          useReaderStore.setState({
            selection: makeSelection(
              {
                spineHref: found.spine_href,
                chapterTitle: found.chapter_title,
                anchor: found.anchor,
                blockIndex: found.block_index ?? null,
                quotedText: found.quoted_text,
                prefixContext: found.prefix_context,
                suffixContext: found.suffix_context,
                sentenceContext: found.quoted_text,
                rect,
              },
              {
                highlightId: found.id,
                color: found.color,
                initialNote: found.note || '',
                openNote: Boolean(found.note),
              },
            ),
          });
        },
        onFootnoteClick: (fnEvt) => {
          useReaderStore.setState({ selection: null });
          setActiveFootnote(fnEvt);
        },
        onImageClick: setLightboxImage,
        onInternalJump: recordUndoSnapshot,
        onTapZone: (info) => {
          if (activeFootnoteRef.current) return setActiveFootnote(null);
          const st = useReaderStore.getState();
          if (st.selection) return closeSelection();
          if (st.activeDrawer === 'console') return useReaderStore.setState({ activeDrawer: null });
          if (info?.toggledVeil) return;
          if (isMobileRef.current) {
            downScrollAccumRef.current = 0;
            setChromeVisible((v) => !v);
          }
        },
        onScroll: ({ scrollTop, maxScroll, deltaY }) => {
          if (!isMobileRef.current) return;
          const st = useReaderStore.getState();
          if (st.activeDrawer || st.selection || activeFootnoteRef.current) return;
          if (maxScroll < 160 || scrollTop <= 24 || maxScroll - scrollTop <= 48) {
            downScrollAccumRef.current = 0;
            setChromeVisible(true);
          } else if (deltaY > 0) {
            downScrollAccumRef.current += deltaY;
            if (downScrollAccumRef.current > 96) setChromeVisible(false);
          } else if (deltaY < 0) {
            downScrollAccumRef.current = 0;
          }
        },
      },
    );
    engineRef.current = engine;
    setSlots({ header: engine.getHeaderSlot(), footer: engine.getFooterSlot() });

    engine
      .open(bookId, initialTarget)
      .then(({ toc, spine }) => {
        if (cancelled) return;
        setManifestToc(toc);
        setSpineItems(spine);
        engine.setHighlights(highlightsRef.current);
        setBookLoading(false);
        setLayoutTick((n) => n + 1);
      })
      .catch((err) => {
        if (cancelled) return;
        setBookError(err instanceof Error ? err.message : '无法打开该电子书');
        setBookLoading(false);
      });

    return () => {
      cancelled = true;
      initialBookReadyRef.current = null;
      if (undoTimerRef.current !== null) {
        window.clearTimeout(undoTimerRef.current);
        undoTimerRef.current = null;
      }
      engine.destroy();
      engineRef.current = null;
      setSlots(null);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bookId, Boolean(bookDetail), prefsReady]);

  const updateHighlightMut = useToastMutation({
    mutationFn: ({ id, patch }: { id: string; patch: { color?: HighlightColor; note?: string } }) =>
      api.updateHighlight(id, patch),
    invalidate: [['book-highlights', bookId]],
    successMessage: '笔记已更新',
  });

  const deleteHighlightMut = useToastMutation({
    mutationFn: (id: string) => api.deleteHighlight(id),
    invalidate: [['book-highlights', bookId], ['book-detail', bookId]],
    successMessage: '已删除划线',
    onSuccess: (_, id) => {
      if (useReaderStore.getState().selection?.highlightId === id) closeSelection();
    },
  });

  const saveSelectionHighlight = async (opts: { color?: HighlightColor; note?: string; closeAfter?: boolean; toast?: string }) => {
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
          anchor: sel.anchor,
          block_index: sel.blockIndex,
          quoted_text: sel.quotedText,
          prefix_context: sel.prefixContext,
          suffix_context: sel.suffixContext,
          color,
          note: note ?? '',
        });
        useReaderStore.getState().patchSelection({ highlightId: created.id, color: created.color, initialNote: created.note });
      }
      await refetchHighlights();
      queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
      if (opts.toast) pushToast(opts.toast, 'success');
      if (opts.closeAfter) closeSelection();
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '保存划线失败', 'error');
    }
  };

  const isDark = READER_THEMES[typography.theme].isDark;
  const readerThemeStyle = useMemo(
    () => readerThemeVars(typography.theme, typography.font) as CSSProperties,
    [typography.theme, typography.font],
  );
  const cachedHrefSet = useMemo(
    () => new Set((bookDetail?.cached_spine_hrefs ?? []).map(normalizeRelHref)),
    [bookDetail?.cached_spine_hrefs],
  );
  const currentSpineHref = normalizeRelHref(currentLocator?.spineHref ?? '');
  const isParallelLayout = typography.layout === 'parallel';

  const secIdx = (currentLocator?.sectionIndex ?? 0) + 1;
  const secTotal = currentLocator?.sectionCount ?? Math.max(1, spineItems.length);
  const prevChapterItem = currentLocator && currentLocator.sectionIndex > 0 ? spineItems[currentLocator.sectionIndex - 1] ?? null : null;
  const nextChapterItem =
    currentLocator && currentLocator.sectionIndex + 1 < spineItems.length ? spineItems[currentLocator.sectionIndex + 1] ?? null : null;

  const chapterPct = Math.max(0, Math.min(100, (currentLocator?.progression ?? 0) * 100));
  const totalPct = Math.round((currentLocator?.totalProgression ?? 0) * 100);
  const printPageLabel = currentLocator?.printPage
    ? currentLocator.printPageTotal
      ? `p.${currentLocator.printPage}/${currentLocator.printPageTotal}`
      : `p.${currentLocator.printPage}`
    : null;

  const goAdminBooks = () => {
    useReaderStore.setState({ activeDrawer: null });
    navigate({ to: '/admin', search: { tab: 'books' } });
  };

  const sheetDrawerOpen = activeDrawer === 'toc' || activeDrawer === 'highlights' || activeDrawer === 'glossary';
  const mobileChromeVisible = !isMobile || chromeVisible || Boolean(activeDrawer) || bookLoading || Boolean(bookError);
  const showMobileBottomBar = isMobile && chromeVisible && !activeDrawer && !selection && !activeFootnote && !bookLoading && !bookError;
  const mobileIconBtnCls = (active = false) =>
    `inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-md border transition ${
      active
        ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] text-[var(--r-accent)]'
        : 'border-[var(--r-hairline)] text-[var(--r-muted)] active:bg-[var(--r-subtle)]'
    }`;
  const floatingBottomCls = isMobile
    ? showMobileBottomBar
      ? 'bottom-[calc(env(safe-area-inset-bottom)+104px)]'
      : 'bottom-[calc(env(safe-area-inset-bottom)+34px)]'
    : 'bottom-5';

  return (
    <div
      className="relative flex h-full w-full flex-col overflow-hidden bg-[var(--r-canvas)] text-[var(--r-ink)] transition-colors duration-250 select-none"
      style={readerThemeStyle}
      onClick={() => { if (activeDrawer === 'console') useReaderStore.setState({ activeDrawer: null }); }}
    >
      {/* Tactile Paper Fiber Grain + Subtle Optical Vignette */}
      <div
        className="lecto-paper-grain pointer-events-none fixed inset-0 z-10"
        style={{ opacity: isDark ? 0.035 : 0.04, mixBlendMode: isDark ? 'soft-light' : 'multiply' }}
      />
      <div
        className="pointer-events-none fixed inset-0 z-10 transition-opacity duration-500"
        style={{
          background: isDark
            ? 'radial-gradient(ellipse 64% 58% at 48% 36%, rgba(217, 155, 82, 0.065) 0%, rgba(24, 23, 20, 0.25) 52%, rgba(5, 5, 4, 0.72) 100%)'
            : 'radial-gradient(ellipse 68% 60% at 48% 38%, rgba(255, 254, 250, 0.55) 0%, rgba(235, 230, 218, 0.22) 100%)',
        }}
      />

      {/* Top Precision Hardware Telemetry Bar */}
      {isMobile ? (
        <header
          onClick={(e) => e.stopPropagation()}
          className={`fixed inset-x-0 top-0 z-40 border-b border-[var(--r-hairline)] bg-[color-mix(in_srgb,var(--r-canvas)_92%,transparent)] pt-[env(safe-area-inset-top)] backdrop-blur-md transition-transform duration-200 ${
            mobileChromeVisible ? 'translate-y-0' : 'pointer-events-none -translate-y-full'
          }`}
        >
          <div className="flex h-12 items-center justify-between gap-1.5 px-2">
            <div className="flex min-w-0 flex-1 items-center gap-1.5">
              <button
                type="button"
                onClick={() => navigate({ to: '/' })}
                aria-label="返回书库"
                className="inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-md text-[var(--r-muted)] active:bg-[var(--r-subtle)] active:text-[var(--r-ink)]"
              >
                <ArrowLeft className="h-4 w-4" />
              </button>
              <span className="font-r-mono shrink-0 text-[11px] tabular-nums text-[var(--r-muted)]">
                {String(secIdx).padStart(2, '0')}/{String(secTotal).padStart(2, '0')}
              </span>
              <span className="min-w-0 flex-1 truncate text-[12px] text-[var(--r-tr)]">
                {currentLocator?.chapterTitle || bookDetail?.title || ''}
              </span>
            </div>

            <div className="flex shrink-0 items-center gap-1">
              <button
                type="button"
                aria-label="目录与术语"
                onClick={() => toggleDrawer('toc')}
                className={mobileIconBtnCls(activeDrawer === 'toc' || activeDrawer === 'glossary')}
              >
                <List className="h-4 w-4" />
              </button>
              <button
                type="button"
                aria-label="划线与笔记"
                onClick={() => toggleDrawer('highlights')}
                className={`relative ${mobileIconBtnCls(activeDrawer === 'highlights')}`}
              >
                <StickyNote className="h-4 w-4" />
                {highlights.length > 0 && (
                  <span className="absolute right-1.5 top-1.5 h-1.5 w-1.5 rounded-full bg-[var(--r-accent)]" />
                )}
              </button>
              <button
                type="button"
                aria-label={isDark ? '切换日光纸面' : '切换暗房墨夜'}
                onClick={() => updatePref('theme', isDark ? 'paper' : 'night')}
                className={mobileIconBtnCls(false)}
              >
                {isDark ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
              </button>
              <button
                type="button"
                aria-label="调光与排版"
                onClick={(e) => { e.stopPropagation(); toggleDrawer('console'); }}
                className={mobileIconBtnCls(activeDrawer === 'console')}
              >
                <SlidersHorizontal className="h-4 w-4" />
              </button>
            </div>
          </div>
        </header>
      ) : (
        <header
          onClick={(e) => e.stopPropagation()}
          className="font-r-mono relative z-40 flex h-12 shrink-0 items-center justify-between gap-2 border-b border-[var(--r-hairline)] bg-[color-mix(in_srgb,var(--r-canvas)_88%,transparent)] px-3.5 backdrop-blur-md md:px-6"
        >
          <div className="flex min-w-0 items-center gap-2.5 md:gap-3">
            <button
              type="button"
              onClick={() => navigate({ to: '/' })}
              title="返回书库"
              className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap text-[11px] tracking-[0.08em] text-[var(--r-muted)] transition hover:text-[var(--r-ink)]"
            >
              <ArrowLeft className="h-3.5 w-3.5" />
              <span>书库</span>
            </button>
            <span className="h-3.5 w-px shrink-0 bg-[var(--r-hairline-strong)]" />
            <span className="shrink-0 text-[11px] tabular-nums text-[var(--r-muted)]" title={currentLocator?.chapterTitle || bookDetail?.title}>
              {String(secIdx).padStart(2, '0')}/{String(secTotal).padStart(2, '0')}
            </span>

            {bilingualMode === 'dual' && (
              <ToolBtn
                dot
                active={prefs.veil}
                title="薄雾显译 (V)：中文默认柔和雾化，悬停段落或轻触译文瞬间清晰"
                onClick={() => updatePref('veil', !prefs.veil)}
                className="!py-0.5 text-[10.5px]"
              >
                薄雾显译
              </ToolBtn>
            )}
            <ToolBtn
              dot
              active={prefs.spotlight}
              title="段落聚光 (F)：悬停阅读时柔和压暗其余段落"
              onClick={() => updatePref('spotlight', !prefs.spotlight)}
              className="!py-0.5 text-[10.5px]"
            >
              聚光
            </ToolBtn>
          </div>

          <div className="flex shrink-0 items-center gap-1.5">
            <div role="tablist" aria-label="双语阅读模式" className="inline-flex shrink-0 border border-[var(--r-hairline-strong)] bg-[var(--r-surface)]">
              {BILINGUAL_MODES.map(([m, label, hint], idx) => {
                const active = bilingualMode === m;
                return (
                  <button
                    key={m}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    title={`快捷键 ${hint}`}
                    onClick={() => handleSetBilingualMode(m)}
                    className={`whitespace-nowrap px-2 py-1 text-[11px] transition md:px-2.5 ${idx > 0 ? 'border-l border-[var(--r-hairline)]' : ''} ${
                      active ? 'bg-[var(--r-accent)] font-semibold text-[var(--r-accent-contrast)]' : 'text-[var(--r-muted)] hover:text-[var(--r-ink)]'
                    }`}
                  >
                    {label}
                  </button>
                );
              })}
            </div>

            {bilingualMode === 'dual' && (
              <ToolBtn
                active={isParallelLayout}
                title={isParallelLayout ? '切换单栏逐段' : '切换桌面左右对照'}
                onClick={() => updatePref('layout', isParallelLayout ? 'scroll' : 'parallel')}
                className="hidden lg:inline-flex"
              >
                {isParallelLayout ? '双栏' : '单栏'}
              </ToolBtn>
            )}

            <ToolBtn active={activeDrawer === 'toc'} title="目录 (C)" onClick={() => toggleDrawer('toc')}>
              目录
            </ToolBtn>

            <ToolBtn active={activeDrawer === 'highlights'} title="划线与笔记 (N)" onClick={() => toggleDrawer('highlights')}>
              <span>笔记</span>
              {highlights.length > 0 && <span className="opacity-70">{highlights.length}</span>}
            </ToolBtn>

            <ToolBtn active={activeDrawer === 'glossary'} title="本书术语表 (G)" onClick={() => toggleDrawer('glossary')}>
              <span>术语</span>
              {glossaryDirty ? (
                <span className="h-1.5 w-1.5 rounded-full bg-[var(--r-accent)]" />
              ) : glossary.length > 0 ? (
                <span className="opacity-70">{glossary.length}</span>
              ) : null}
            </ToolBtn>

            <button
              type="button"
              onClick={() => updatePref('theme', isDark ? 'paper' : 'night')}
              title={isDark ? '切换日光纸面' : '切换暗房墨夜'}
              className="inline-flex h-[26px] w-[26px] shrink-0 items-center justify-center border border-[var(--r-hairline)] text-[var(--r-muted)] transition hover:border-[var(--r-hairline-strong)] hover:text-[var(--r-ink)]"
            >
              {isDark ? <Sun className="h-3.5 w-3.5" /> : <Moon className="h-3.5 w-3.5" />}
            </button>

            <div className="relative">
              <ToolBtn active={activeDrawer === 'console'} title="调光与排版 (A)" onClick={(e) => { e.stopPropagation(); toggleDrawer('console'); }}>
                调光
              </ToolBtn>
              {activeDrawer === 'console' && (
                <OpticalConsolePopover
                  prefs={prefs}
                  isMobile={false}
                  isDark={isDark}
                  onUpdatePref={updatePref}
                  onClose={() => useReaderStore.setState({ activeDrawer: null })}
                />
              )}
            </div>
          </div>
        </header>
      )}

      {/* Main Reading Canvas */}
      <main className="relative z-15 flex-1 overflow-hidden">
        <div ref={viewportRef} className="h-full w-full" />

        {bookLoading && (
          <div className="font-r-mono absolute inset-0 z-25 flex flex-col items-center justify-center gap-3 bg-[var(--r-canvas)]">
            <div className="h-5 w-5 animate-spin rounded-full border-2 border-[var(--r-accent)] border-t-transparent" />
            <div className="text-[11px] tracking-[0.16em] text-[var(--r-muted)] uppercase">
              LOADING · {bookDetail?.title || 'EPUB'}
            </div>
          </div>
        )}

        {bookError && (
          <div className="absolute inset-0 z-25 flex items-center justify-center bg-[var(--r-canvas)] p-6">
            <div className="max-w-md border border-[var(--r-hairline-strong)] bg-[var(--r-surface)] p-6 text-center shadow-lg">
              <div className="font-r-display text-[17px] font-medium">无法渲染电子书</div>
              <p className="mt-2 text-[13px] text-[var(--r-tr)]">{bookError}</p>
              <button
                type="button"
                onClick={() => navigate({ to: '/' })}
                className="mt-4 bg-[var(--r-accent)] px-4 py-1.5 text-[12px] font-medium text-[var(--r-accent-contrast)]"
              >
                返回书库
              </button>
            </div>
          </div>
        )}
      </main>

      {/* Portaled Chapter Telemetry Opener */}
      {slots &&
        createPortal(
          <div className="mb-6 select-none md:mb-9">
            <div className="font-r-mono flex flex-wrap items-center justify-between gap-2 border-b border-[var(--r-hairline)] pb-3 text-[10.5px] tracking-[0.13em] text-[var(--r-muted)] uppercase">
              <div className="flex min-w-0 items-center gap-2 md:gap-2.5">
                <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--r-accent)]" />
                <span className="shrink-0 text-[var(--r-ink)]">CH.{String(secIdx).padStart(2, '0')}</span>
                <span className="opacity-35">/</span>
                <span className="max-w-[180px] truncate sm:max-w-[300px]">{bookDetail?.title || ''}</span>
              </div>
              <div className="flex shrink-0 items-center gap-2.5 tabular-nums">
                {printPageLabel && <span>{printPageLabel}</span>}
                {currentLocator?.chapterTotalCount ? (
                  <span>{currentLocator.chapterTotalCount.toLocaleString()} {currentLocator.chapterCountUnit}</span>
                ) : null}
                {currentLocator?.chapterMinutesLeft != null && currentLocator.chapterMinutesLeft > 0 && (
                  <span>约剩 {currentLocator.chapterMinutesLeft}m</span>
                )}
              </div>
            </div>
          </div>,
          slots.header,
        )}

      {/* Portaled Chapter Transition Footer */}
      {slots &&
        createPortal(
          <div className="mt-14 border-t border-[var(--r-hairline-strong)] pt-6 select-none md:mt-20 md:pt-8">
            <div className="flex flex-col items-stretch justify-between gap-4 sm:flex-row sm:flex-wrap sm:items-end sm:gap-6">
              {prevChapterItem ? (
                <button
                  type="button"
                  onClick={(e) => { e.stopPropagation(); void engineRef.current?.prevChapter(false); }}
                  className="font-r-mono max-w-full truncate py-2 text-left text-[11px] tracking-[0.08em] text-[var(--r-muted)] uppercase transition hover:text-[var(--r-ink)] sm:max-w-[46%] sm:py-0"
                >
                  ← PREV / {prevChapterItem.title}
                </button>
              ) : (
                <span className="hidden sm:inline" />
              )}

              {nextChapterItem ? (
                <button
                  type="button"
                  onClick={(e) => { e.stopPropagation(); void engineRef.current?.nextChapter(); }}
                  className="group w-full border border-[var(--r-hairline-strong)] bg-[var(--r-surface)] px-4 py-3.5 text-left transition hover:border-[var(--r-accent)] sm:w-auto sm:max-w-full sm:px-5"
                >
                  <div className="font-r-mono flex items-center justify-between gap-6 text-[10px] tracking-[0.16em] text-[var(--r-accent)] uppercase">
                    <span>NEXT SEQUENCE · {String(secIdx + 1).padStart(2, '0')}</span>
                    <ArrowRight className="h-3.5 w-3.5 transition-transform group-hover:translate-x-1" />
                  </div>
                  <div className="font-r-display mt-1.5 max-w-full truncate text-[17px] text-[var(--r-ink)] sm:max-w-[360px] sm:text-[19px]">
                    {nextChapterItem.title}
                  </div>
                </button>
              ) : (
                <span className="font-r-mono text-[11px] tracking-[0.16em] text-[var(--r-muted)] uppercase">END OF BOOK</span>
              )}
            </div>
          </div>,
          slots.footer,
        )}

      {/* Right Precision Vernier Scale + Chapter Highlight Timeline (Desktop) */}
      {!isMobile && !bookLoading && !bookError && (
        <VernierScaleRuler
          chapterPct={chapterPct}
          totalPct={totalPct}
          isDark={isDark}
          marks={highlightMarks}
          onScrub={(ratio) => engineRef.current?.scrollToChapterRatio(ratio)}
          onJumpHighlight={jumpToHighlight}
        />
      )}

      {/* Mobile Bottom Progress & Mode Bar + Ambient Strip */}
      {isMobile && !bookLoading && !bookError && (
        <>
          <MobileReaderBottomBar
            visible={showMobileBottomBar}
            chapterPct={chapterPct}
            totalPct={totalPct}
            bilingualMode={bilingualMode}
            veil={prefs.veil}
            hasPrev={Boolean(prevChapterItem)}
            hasNext={Boolean(nextChapterItem)}
            marks={highlightMarks}
            onPrevChapter={() => void engineRef.current?.prevChapter(false)}
            onNextChapter={() => void engineRef.current?.nextChapter()}
            onScrubStart={recordUndoSnapshot}
            onScrub={(ratio) => engineRef.current?.scrollToChapterRatio(ratio)}
            onSetMode={handleSetBilingualMode}
            onToggleVeil={() => updatePref('veil', !prefs.veil)}
          />
          {!showMobileBottomBar && !activeDrawer && !selection && !activeFootnote && (
            <button
              type="button"
              aria-label="显示阅读工具栏"
              onClick={(e) => { e.stopPropagation(); downScrollAccumRef.current = 0; setChromeVisible(true); }}
              className="fixed inset-x-0 bottom-0 z-30 flex flex-col items-center bg-gradient-to-t from-[var(--r-canvas)] via-[color-mix(in_srgb,var(--r-canvas)_78%,transparent)] to-transparent pb-[max(4px,env(safe-area-inset-bottom))] pt-2.5"
            >
              <span className="font-r-mono mb-1 text-[9.5px] tabular-nums tracking-[0.12em] text-[var(--r-muted)] opacity-60">
                {String(secIdx).padStart(2, '0')}/{String(secTotal).padStart(2, '0')} · {Math.round(chapterPct)}% · 全书 {totalPct}%
              </span>
              <span className="block h-[1.5px] w-full bg-[var(--r-hairline)]">
                <span className="block h-full bg-[var(--r-accent)] transition-[width] duration-100" style={{ width: `${chapterPct}%` }} />
              </span>
            </button>
          )}
        </>
      )}

      {/* Floating Chapter Translation Cache / Progress Pill */}
      {!(isMobile && (selection || activeFootnote || activeDrawer === 'console' || previousJumpLocator)) && (
        <ChapterCacheNoticePill
          cacheStatus={chapterCacheStatus}
          activeJob={bookDetail?.active_translation_job ?? null}
          bilingualMode={bilingualMode}
          isAdmin={isAdmin}
          bottomClass={floatingBottomCls}
          onDismiss={() =>
            useReaderStore.setState((s) => ({
              chapterCacheStatus: s.chapterCacheStatus ? { ...s.chapterCacheStatus, dismissed: true } : null,
            }))
          }
          onGoAdminBooks={goAdminBooks}
        />
      )}

      {/* 5-Second Undo Jump Pill */}
      {previousJumpLocator && (
        <div className={`font-r-mono fixed ${floatingBottomCls} left-3 z-45 flex items-center gap-3 border border-[var(--r-hairline-strong)] bg-[var(--r-elevated)] px-3.5 py-2 text-[11.5px] shadow-xl backdrop-blur-xl sm:left-5`}>
          <span className="text-[var(--r-muted)]">已跳转位置</span>
          <button
            type="button"
            onClick={() => void handleUndoJump()}
            className="inline-flex items-center gap-1 font-medium text-[var(--r-accent)] hover:underline"
          >
            <RotateCcw className="h-3 w-3" /> 返回上一处
          </button>
        </div>
      )}

      {/* Footnote HUD Card */}
      {activeFootnote && (
        <FootnoteHudCard footnote={activeFootnote} isMobile={isMobile} onClose={() => setActiveFootnote(null)} />
      )}

      {/* Image Lightbox Modal */}
      {lightboxImage && (
        <div
          className="fixed inset-0 z-80 flex flex-col items-center justify-center bg-black/88 p-4 backdrop-blur-xs"
          onClick={() => setLightboxImage(null)}
        >
          <button
            type="button"
            aria-label="关闭大图"
            onClick={() => setLightboxImage(null)}
            className="absolute top-[max(1rem,env(safe-area-inset-top))] right-[max(1rem,env(safe-area-inset-right))] inline-flex h-10 w-10 items-center justify-center border border-white/20 bg-black/40 text-white hover:bg-white/15"
          >
            <X className="h-5 w-5" />
          </button>
          <img
            src={lightboxImage.src}
            alt={lightboxImage.alt}
            onClick={(e) => e.stopPropagation()}
            className="max-h-[82dvh] max-w-[94vw] object-contain shadow-2xl"
          />
          {lightboxImage.alt && (
            <div className="mt-3 max-w-2xl pb-[env(safe-area-inset-bottom)] text-center text-[13px] text-white/80">{lightboxImage.alt}</div>
          )}
        </div>
      )}

      {/* Selection HUD Card */}
      {selection && (
        <SelectionHudOverlay
          key={`${selection.spineHref}|${selection.anchor}`}
          bookId={bookId}
          selection={selection}
          isMobile={isMobile}
          isAdmin={isAdmin}
          onApplyColor={(c, note) => void saveSelectionHighlight({ color: c, note })}
          onSaveNote={(note) => void saveSelectionHighlight({ note, closeAfter: true, toast: '已保存划线笔记' })}
          onDeleteHighlight={(id) => deleteHighlightMut.mutate(id)}
          onGoAiSettings={() => { closeSelection(); navigate({ to: '/admin', search: { tab: 'ai' } }); }}
          onClose={closeSelection}
        />
      )}

      {/* Mobile Optical Console Bottom Sheet (rendered outside header so backdrop-filter doesn't trap fixed positioning) */}
      {isMobile && activeDrawer === 'console' && (
        <div
          className="fixed inset-0 z-55 flex items-end bg-black/32 backdrop-blur-[1px]"
          onClick={() => useReaderStore.setState({ activeDrawer: null })}
        >
          <OpticalConsolePopover
            prefs={prefs}
            isMobile
            isDark={isDark}
            onUpdatePref={updatePref}
            onClose={() => useReaderStore.setState({ activeDrawer: null })}
          />
        </div>
      )}

      {/* Slide-Over Sheet / Mobile Bottom Sheet (TOC / HIGHLIGHTS / GLOSSARY) */}
      {sheetDrawerOpen && (
        <div
          className="fixed inset-0 z-55 flex items-end justify-end bg-black/32 backdrop-blur-[1px] md:items-stretch"
          onClick={() => useReaderStore.setState({ activeDrawer: null })}
        >
          <aside
            aria-label="阅读器索引与笔记抽屉"
            onClick={(e) => e.stopPropagation()}
            className="flex h-[82dvh] w-full flex-col rounded-t-2xl border-t border-[var(--r-hairline-strong)] bg-[var(--r-surface)] pb-[env(safe-area-inset-bottom)] text-[var(--r-ink)] shadow-2xl md:h-full md:w-[392px] md:max-w-[94vw] md:rounded-none md:border-t-0 md:border-l md:pb-0"
          >
            <div className="flex justify-center pt-2 pb-0.5 md:hidden">
              <span className="h-1 w-9 rounded-full bg-[var(--r-hairline-strong)]" />
            </div>
            <div className="font-r-mono flex h-11 shrink-0 items-center justify-between gap-2 border-b border-[var(--r-hairline)] px-4 text-[11px] tracking-[0.12em] uppercase md:h-12 md:px-5">
              <div className="no-scrollbar flex items-center gap-3.5 overflow-x-auto md:gap-4">
                {([['toc', '目录'], ['highlights', `笔记 (${highlights.length})`], ['glossary', `术语 (${glossary.length})`]] as const).map(
                  ([id, label]) => (
                    <button
                      key={id}
                      type="button"
                      onClick={() => useReaderStore.setState({ activeDrawer: id })}
                      className={`relative shrink-0 whitespace-nowrap py-2 transition md:py-1 ${
                        activeDrawer === id ? 'font-semibold text-[var(--r-accent)]' : 'text-[var(--r-muted)] hover:text-[var(--r-ink)]'
                      }`}
                    >
                      {label}
                      {activeDrawer === id && <span className="absolute inset-x-0 bottom-0 h-[1.5px] bg-[var(--r-accent)] md:-bottom-[11px]" />}
                    </button>
                  ),
                )}
              </div>
              <button
                type="button"
                aria-label="关闭抽屉"
                onClick={() => useReaderStore.setState({ activeDrawer: null })}
                className="-mr-2 inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-md text-[var(--r-muted)] hover:text-[var(--r-ink)]"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <div className="flex-1 overflow-y-auto px-4 py-4 select-text md:px-5">
              {activeDrawer === 'toc' && (
                <InstrumentTocPanel
                  items={manifestToc}
                  currentHref={currentSpineHref}
                  cachedSet={cachedHrefSet}
                  onSelect={(href) => {
                    recordUndoSnapshot();
                    void engineRef.current?.goTo(href);
                    useReaderStore.setState({ activeDrawer: null });
                  }}
                />
              )}

              {activeDrawer === 'highlights' && (
                <HighlightsList
                  variant="reader"
                  highlights={highlights}
                  onJump={(hl) => {
                    jumpToHighlight(hl);
                    if (isMobile) useReaderStore.setState({ activeDrawer: null });
                  }}
                  onUpdate={(id, patch) => updateHighlightMut.mutateAsync({ id, patch })}
                  onDelete={(id) => deleteHighlightMut.mutate(id)}
                  onExport={() => setExportModalOpen(true)}
                />
              )}

              {activeDrawer === 'glossary' && (
                <div className="space-y-3">
                  {glossaryDirty && (
                    <div className="flex items-center justify-between gap-2 border border-[var(--r-accent)]/40 bg-[var(--r-accent-soft)] px-3 py-2 text-[12px] text-[var(--r-accent)]">
                      <span>术语已更新，重新翻译后生效</span>
                      {isAdmin && (
                        <button
                          type="button"
                          onClick={goAdminBooks}
                          className="inline-flex shrink-0 items-center gap-1 bg-[var(--r-accent)] px-2.5 py-1 text-[11px] font-medium text-[var(--r-accent-contrast)]"
                        >
                          后台 <ArrowRight className="h-3 w-3" />
                        </button>
                      )}
                    </div>
                  )}
                  <p className="text-[12px] leading-relaxed text-[var(--r-muted)]">
                    本书术语表：仅按需注入命中词条以统一全书译名。{isAdmin ? '修改后作用于后续翻译批次。' : '仅管理员可修改。'}
                  </p>
                  <GlossaryEditor
                    bookId={bookId}
                    compact
                    readOnly={!isAdmin}
                    onChanged={isAdmin ? () => useReaderStore.setState({ glossaryDirty: true }) : undefined}
                  />
                </div>
              )}
            </div>
          </aside>
        </div>
      )}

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
// Vernier Scale & Chapter Highlight Timeline
// ============================================================================

function VernierScaleRuler({
  chapterPct,
  totalPct,
  isDark,
  marks,
  onScrub,
  onJumpHighlight,
}: {
  chapterPct: number;
  totalPct: number;
  isDark: boolean;
  marks: Array<{ highlight: HighlightDto; ratio: number }>;
  onScrub: (ratio: number) => void;
  onJumpHighlight: (hl: HighlightDto) => void;
}) {
  const rulerRef = useRef<HTMLDivElement | null>(null);
  const [dragging, setDragging] = useState(false);
  const [hovered, setHovered] = useState<{ hl: HighlightDto; topPct: number } | null>(null);

  const scrubAt = (clientY: number) => {
    const el = rulerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    onScrub(Math.max(0, Math.min(1, (clientY - rect.top) / Math.max(1, rect.height))));
  };

  return (
    <aside
      aria-label="本章游标刻度尺与划线时间轴"
      className="font-r-mono fixed top-20 right-5 bottom-16 z-30 flex w-14 flex-col items-end justify-between select-none"
    >
      <span className="text-[9.5px] tracking-widest text-[var(--r-muted)]">00%</span>

      <div
        ref={rulerRef}
        onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); setDragging(true); scrubAt(e.clientY); }}
        onPointerMove={(e) => { if (dragging) scrubAt(e.clientY); }}
        onPointerUp={(e) => {
          if (dragging) {
            setDragging(false);
            e.currentTarget.releasePointerCapture(e.pointerId);
          }
        }}
        onPointerCancel={() => setDragging(false)}
        title="点击或拖动刻度尺快速定位本章位置"
        className="relative my-3 w-full flex-1 cursor-ns-resize touch-none"
      >
        {VERNIER_TICKS.map((tick) => {
          const isMajor = tick % 10 === 0;
          const isMed = tick % 5 === 0 && !isMajor;
          return (
            <span
              key={tick}
              className="pointer-events-none absolute right-0 block -translate-y-1/2"
              style={{
                top: `${(tick / (VERNIER_TICKS.length - 1)) * 100}%`,
                height: '1px',
                width: isMajor ? '14px' : isMed ? '9px' : '4px',
                backgroundColor: isMajor ? 'var(--r-hairline-strong)' : 'var(--r-hairline)',
              }}
            />
          );
        })}

        {marks.map(({ highlight: hl, ratio }) => {
          const topPct = Math.max(0, Math.min(100, ratio * 100));
          const dotColor = HIGHLIGHT_COLORS[hl.color].bar;
          return (
            <button
              key={hl.id}
              type="button"
              onPointerDown={(e) => e.stopPropagation()}
              onMouseEnter={() => setHovered({ hl, topPct })}
              onMouseLeave={() => setHovered(null)}
              onClick={(e) => { e.stopPropagation(); onJumpHighlight(hl); }}
              style={{
                top: `${topPct}%`,
                backgroundColor: dotColor,
                boxShadow: isDark ? `0 0 8px ${dotColor}` : '0 0 0 2px var(--r-canvas)',
              }}
              className="absolute right-[19px] h-2.5 w-2.5 -translate-y-1/2 rounded-full transition-transform hover:scale-135"
              aria-label={`跳至划线：${hl.quoted_text.slice(0, 24)}`}
            />
          );
        })}

        <div
          className="pointer-events-none absolute right-0 flex -translate-y-1/2 items-center gap-1.5"
          style={{ top: `${Math.max(0, Math.min(100, chapterPct))}%`, transition: dragging ? 'none' : 'top 80ms linear' }}
        >
          <span className="bg-[var(--r-canvas)] px-1 text-[9.5px] font-medium tabular-nums text-[var(--r-accent)]">
            {Math.round(chapterPct).toString().padStart(2, '0')}
          </span>
          <span className="block h-[2px] w-5 bg-[var(--r-accent)]" />
        </div>
      </div>

      <div className="flex flex-col items-end gap-1">
        <span className="text-[9.5px] tracking-widest text-[var(--r-muted)]">100%</span>
        <span className="text-[9px] tabular-nums tracking-wider text-[var(--r-muted)] opacity-65">全书 {totalPct}%</span>
      </div>

      {hovered && (
        <div
          className="pointer-events-none fixed right-22 z-50 w-[264px] -translate-y-1/2 border border-[var(--r-hairline-strong)] border-l-2 bg-[var(--r-elevated)] p-3.5 text-left shadow-2xl backdrop-blur-xl"
          style={{
            top: `calc(80px + (100vh - 144px) * ${(hovered.topPct / 100).toFixed(3)})`,
            borderLeftColor: HIGHLIGHT_COLORS[hovered.hl.color].bar,
          }}
        >
          <div className="mb-1 text-[9.5px] tracking-[0.14em] text-[var(--r-accent)] uppercase">HIGHLIGHT MARKER</div>
          <div className="font-r-orig line-clamp-3 text-[12.5px] italic leading-relaxed text-[var(--r-ink)]">
            “{hovered.hl.quoted_text}”
          </div>
          {hovered.hl.note && <div className="font-r-tr mt-2 line-clamp-2 text-[11.5px] text-[var(--r-tr)]">{hovered.hl.note}</div>}
        </div>
      )}
    </aside>
  );
}

// ============================================================================
// Mobile Bottom Progress & Mode Bar
// ============================================================================

function MobileReaderBottomBar({
  visible,
  chapterPct,
  totalPct,
  bilingualMode,
  veil,
  hasPrev,
  hasNext,
  marks,
  onPrevChapter,
  onNextChapter,
  onScrubStart,
  onScrub,
  onSetMode,
  onToggleVeil,
}: {
  visible: boolean;
  chapterPct: number;
  totalPct: number;
  bilingualMode: BilingualMode;
  veil: boolean;
  hasPrev: boolean;
  hasNext: boolean;
  marks: Array<{ highlight: HighlightDto; ratio: number }>;
  onPrevChapter: () => void;
  onNextChapter: () => void;
  onScrubStart: () => void;
  onScrub: (ratio: number) => void;
  onSetMode: (mode: BilingualMode) => void;
  onToggleVeil: () => void;
}) {
  const clampedPct = Math.max(0, Math.min(100, chapterPct));
  return (
    <div
      onClick={(e) => e.stopPropagation()}
      aria-label="阅读进度与双语模式栏"
      className={`fixed inset-x-0 bottom-0 z-40 border-t border-[var(--r-hairline)] bg-[color-mix(in_srgb,var(--r-canvas)_94%,transparent)] pb-[env(safe-area-inset-bottom)] backdrop-blur-md transition-transform duration-200 ${
        visible ? 'translate-y-0' : 'pointer-events-none translate-y-full'
      }`}
    >
      <div className="flex items-center gap-1.5 px-2 pt-1.5">
        <button
          type="button"
          disabled={!hasPrev}
          aria-label="上一章"
          onClick={onPrevChapter}
          className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-[var(--r-muted)] active:bg-[var(--r-subtle)] disabled:opacity-30"
        >
          <ChevronLeft className="h-4 w-4" />
        </button>

        <div className="relative flex h-8 flex-1 items-center">
          <div className="relative h-[2px] w-full bg-[var(--r-hairline-strong)]">
            <div className="h-full bg-[var(--r-accent)]" style={{ width: `${clampedPct}%` }} />
            {marks.map(({ highlight: hl, ratio }) => (
              <span
                key={hl.id}
                className="pointer-events-none absolute top-1/2 h-1.5 w-1.5 -translate-x-1/2 -translate-y-1/2 rounded-full"
                style={{ left: `${Math.max(0, Math.min(100, ratio * 100))}%`, backgroundColor: HIGHLIGHT_COLORS[hl.color].bar }}
              />
            ))}
          </div>
          <div
            className="pointer-events-none absolute top-1/2 h-3.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-[2px] border border-[var(--r-accent)] bg-[var(--r-surface)] shadow-xs"
            style={{ left: `${clampedPct}%` }}
          />
          <input
            type="range"
            aria-label="本章阅读进度"
            min={0}
            max={1000}
            step={1}
            value={Math.round(clampedPct * 10)}
            onPointerDown={onScrubStart}
            onChange={(e) => onScrub(Number(e.target.value) / 1000)}
            className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
          />
        </div>

        <button
          type="button"
          disabled={!hasNext}
          aria-label="下一章"
          onClick={onNextChapter}
          className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-[var(--r-muted)] active:bg-[var(--r-subtle)] disabled:opacity-30"
        >
          <ChevronRight className="h-4 w-4" />
        </button>
      </div>

      <div className="flex items-center justify-between gap-2 px-3 pb-2.5 pt-1">
        <div className="flex min-w-0 flex-1 items-center gap-1.5">
          <div role="tablist" aria-label="双语阅读模式" className="inline-flex flex-1 max-w-[186px] border border-[var(--r-hairline-strong)] bg-[var(--r-surface)]">
            {BILINGUAL_MODES.map(([m, label], idx) => {
              const active = bilingualMode === m;
              return (
                <button
                  key={m}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => onSetMode(m)}
                  className={`font-r-mono h-8 flex-1 whitespace-nowrap px-2 text-[11.5px] transition ${idx > 0 ? 'border-l border-[var(--r-hairline)]' : ''} ${
                    active ? 'bg-[var(--r-accent)] font-semibold text-[var(--r-accent-contrast)]' : 'text-[var(--r-muted)]'
                  }`}
                >
                  {label}
                </button>
              );
            })}
          </div>

          {bilingualMode === 'dual' && (
            <button
              type="button"
              onClick={onToggleVeil}
              aria-pressed={veil}
              title="薄雾显译：轻触译文即可清晰"
              className={`inline-flex h-8 shrink-0 items-center gap-1 whitespace-nowrap border px-2.5 text-[11px] transition ${
                veil
                  ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] font-medium text-[var(--r-accent)]'
                  : 'border-[var(--r-hairline)] text-[var(--r-muted)]'
              }`}
            >
              <span className={`h-1.5 w-1.5 rounded-full ${veil ? 'bg-[var(--r-accent)]' : 'bg-[var(--r-muted)] opacity-40'}`} />
              薄雾
            </button>
          )}
        </div>

        <span className="font-r-mono shrink-0 text-[10.5px] tabular-nums text-[var(--r-muted)]">
          {Math.round(clampedPct)}%<span className="hidden min-[380px]:inline"> · 全书 {totalPct}%</span>
        </span>
      </div>
    </div>
  );
}

// ============================================================================
// Optical Console Popover & SliderRow
// ============================================================================

function SliderRow({
  label,
  display,
  ariaLabel,
  value,
  min,
  max,
  step,
  onChange,
}: {
  label: string;
  display: string;
  ariaLabel: string;
  value: number;
  min: number;
  max: number;
  step: number;
  onChange: (v: number) => void;
}) {
  const pct = max > min ? Math.max(0, Math.min(100, ((value - min) / (max - min)) * 100)) : 0;
  return (
    <div>
      <div className="font-r-mono flex justify-between text-[11px]">
        <span className="text-[var(--r-muted)]">{label}</span>
        <span className="text-[var(--r-accent)]">{display}</span>
      </div>
      <div className="relative flex h-9 w-full items-center md:h-6">
        <div className="h-[2px] w-full bg-[var(--r-hairline-strong)] md:h-[1.5px]">
          <div className="h-full bg-[var(--r-accent)] transition-[width] duration-75" style={{ width: `${pct}%` }} />
        </div>
        <div
          className="pointer-events-none absolute top-1/2 h-4 w-3 -translate-x-1/2 -translate-y-1/2 rounded-[2px] border border-[var(--r-accent)] bg-[var(--r-surface)] shadow-xs md:h-3.5 md:w-2 md:rounded-[1px] md:shadow-none"
          style={{ left: `${pct}%` }}
        />
        <input
          type="range"
          aria-label={ariaLabel}
          min={min}
          max={max}
          step={step}
          value={value}
          onChange={(e) => onChange(Number(e.target.value))}
          className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
        />
      </div>
    </div>
  );
}

function OpticalConsolePopover({
  prefs,
  isMobile,
  isDark,
  onUpdatePref,
  onClose,
}: {
  prefs: ReaderPrefs;
  isMobile: boolean;
  isDark: boolean;
  onUpdatePref: <K extends keyof ReaderPrefs>(key: K, value: ReaderPrefs[K]) => void;
  onClose: () => void;
}) {
  return (
    <div
      onClick={(e) => e.stopPropagation()}
      className={`font-r-tr ${
        isMobile
          ? 'max-h-[82dvh] w-full overflow-y-auto rounded-t-2xl border-t px-4 pt-2 pb-[calc(env(safe-area-inset-bottom)+16px)]'
          : 'absolute top-9 right-0 w-[316px] border p-4'
      } z-55 border-[var(--r-hairline-strong)] bg-[var(--r-elevated)] text-[var(--r-ink)] shadow-[0_28px_72px_-16px_rgba(0,0,0,0.34)] backdrop-blur-xl`}
    >
      {isMobile && (
        <div className="mb-2 flex justify-center">
          <span className="h-1 w-9 rounded-full bg-[var(--r-hairline-strong)]" />
        </div>
      )}
      <div className="font-r-mono mb-3 flex items-center justify-between border-b border-[var(--r-hairline)] pb-2 text-[10px] tracking-[0.14em] text-[var(--r-muted)] uppercase">
        <span>OPTICAL CONSOLE</span>
        <div className="flex items-center gap-2">
          <span className="text-[var(--r-accent)]">{isDark ? 'DARKROOM' : 'DAYLIGHT'}</span>
          {isMobile && (
            <button
              type="button"
              aria-label="关闭排版面板"
              onClick={onClose}
              className="-mr-1.5 inline-flex h-7 w-7 items-center justify-center rounded-md text-[var(--r-muted)]"
            >
              <X className="h-4 w-4" />
            </button>
          )}
        </div>
      </div>

      <div className="mb-3.5 grid grid-cols-4 gap-1.5">
        {READER_THEME_LIST.map((t) => {
          const active = prefs.theme === t.id;
          return (
            <button
              key={t.id}
              type="button"
              onClick={() => onUpdatePref('theme', t.id)}
              className="flex flex-col items-center border py-2 text-[10.5px] transition"
              style={{ backgroundColor: t.bg, color: t.ink, borderColor: active ? 'var(--r-accent)' : t.hairlineStrong }}
            >
              <span className="mb-1 h-1.5 w-1.5 rounded-full" style={{ backgroundColor: active ? 'var(--r-accent)' : t.muted }} />
              {t.label}
            </button>
          );
        })}
      </div>

      <div className="mb-3.5 grid grid-cols-3 gap-1">
        {(['serif', 'sans', 'kai'] as const).map((fid) => (
          <button
            key={fid}
            type="button"
            onClick={() => onUpdatePref('font', fid)}
            className={`border py-2 text-[12px] transition md:py-1.5 md:text-[11.5px] ${
              prefs.font === fid
                ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] text-[var(--r-accent)]'
                : 'border-[var(--r-hairline)] text-[var(--r-muted)] hover:text-[var(--r-ink)]'
            }`}
          >
            {READER_FONT_PAIRS[fid].label}
          </button>
        ))}
      </div>

      <div className="space-y-2.5 border-t border-[var(--r-hairline)] pt-3">
        <SliderRow label="SIZE" display={`${prefs.font_size}PX`} ariaLabel="字号" value={prefs.font_size} min={14} max={28} step={1} onChange={(v) => onUpdatePref('font_size', v)} />
        <SliderRow label="LEADING" display={prefs.line_height.toFixed(2)} ariaLabel="行距" value={prefs.line_height} min={1.4} max={2.2} step={0.05} onChange={(v) => onUpdatePref('line_height', v)} />

        <div className="font-r-mono flex items-center justify-between pt-0.5 text-[11px]">
          <span className="text-[var(--r-muted)]">MEASURE</span>
          <div className="inline-flex border border-[var(--r-hairline)]">
            {([['wide', '窄'], ['medium', '中'], ['narrow', '宽']] as const).map(([id, label], i) => (
              <button
                key={id}
                type="button"
                onClick={() => onUpdatePref('margin', id)}
                className={`px-3.5 py-1.5 transition md:px-2.5 md:py-0.5 ${i > 0 ? 'border-l border-[var(--r-hairline)]' : ''} ${
                  prefs.margin === id ? 'bg-[var(--r-accent)] text-[var(--r-accent-contrast)]' : 'text-[var(--r-muted)] hover:text-[var(--r-ink)]'
                }`}
              >
                {label}
              </button>
            ))}
          </div>
        </div>
      </div>

      <div className="mt-3 space-y-2 border-t border-[var(--r-hairline)] pt-3">
        <SliderRow label="TR SCALE" display={`${Math.round(prefs.tr_scale * 100)}%`} ariaLabel="译文比例" value={prefs.tr_scale} min={0.8} max={1.0} step={0.01} onChange={(v) => onUpdatePref('tr_scale', v)} />
        <SliderRow label="TR OPACITY" display={`${Math.round(prefs.tr_opacity * 100)}%`} ariaLabel="译文对比度" value={prefs.tr_opacity} min={0.55} max={1.0} step={0.02} onChange={(v) => onUpdatePref('tr_opacity', v)} />

        <label className="flex cursor-pointer items-center justify-between gap-3 pt-1.5 text-[12.5px] md:pt-1 md:text-[12px]">
          <span className="text-[var(--r-tr)]">在正文段落下方直接显示笔记</span>
          <input
            type="checkbox"
            checked={prefs.show_inline_notes}
            onChange={(e) => onUpdatePref('show_inline_notes', e.target.checked)}
            className="h-4 w-4 shrink-0 accent-[var(--r-accent)] md:h-3.5 md:w-3.5"
          />
        </label>
      </div>
    </div>
  );
}

// ============================================================================
// Monospace TOC Panel
// ============================================================================

function InstrumentTocPanel({
  items,
  currentHref,
  cachedSet,
  onSelect,
}: {
  items: TocItem[];
  currentHref: string;
  cachedSet: Set<string>;
  onSelect: (href: string) => void;
}) {
  const [query, setQuery] = useState('');
  const flat = useMemo(() => flattenToc(items), [items]);
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return q ? flat.filter(({ item }) => item.title.toLowerCase().includes(q)) : flat;
  }, [flat, query]);

  return (
    <div className="space-y-3">
      <div className="relative">
        <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-[var(--r-muted)]" />
        <input
          type="text"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="检索章节…"
          className="w-full border border-[var(--r-hairline-strong)] bg-[var(--r-canvas)] py-2 pr-3 pl-8 text-base outline-none focus:border-[var(--r-accent)] sm:py-1.5 sm:text-[12.5px]"
        />
      </div>

      <div className="font-r-mono flex items-center justify-between text-[10.5px] text-[var(--r-muted)]">
        <span>{filtered.length} SECTIONS</span>
        <span className="inline-flex items-center gap-1.5">
          <span className="h-1.5 w-1.5 rounded-full bg-emerald-500" />
          已译缓存
        </span>
      </div>

      {filtered.length === 0 ? (
        <div className="py-10 text-center text-[12.5px] text-[var(--r-muted)]">未找到匹配章节</div>
      ) : (
        <div className="divide-y divide-[var(--r-hairline)]">
          {filtered.map(({ item, depth }, i) => {
            const base = normalizeRelHref(item.href);
            const active = Boolean(base && base === currentHref);
            const cached = Boolean(base && cachedSet.has(base));
            return (
              <button
                key={`${item.href}-${i}`}
                type="button"
                onClick={() => item.href && onSelect(item.href)}
                style={{ paddingLeft: `${depth * 14}px` }}
                className="group flex w-full items-center justify-between gap-3 py-3 text-left transition hover:text-[var(--r-accent)] md:py-2.5"
              >
                <div className="flex min-w-0 items-baseline gap-3">
                  <span className={`font-r-mono text-[10.5px] tabular-nums ${active ? 'text-[var(--r-accent)]' : 'text-[var(--r-muted)]'}`}>
                    {String(i + 1).padStart(2, '0')}
                  </span>
                  <span className={`truncate text-[13px] ${active ? 'font-semibold text-[var(--r-accent)]' : 'text-[var(--r-ink)]'}`}>
                    {item.title}
                  </span>
                </div>
                <span
                  className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                    cached ? 'bg-emerald-500 shadow-[0_0_6px_rgba(16,185,129,0.55)]' : 'bg-[var(--r-hairline-strong)]'
                  }`}
                />
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

// ============================================================================
// Selection HUD, Footnote Card & Cache Notice Pill
// ============================================================================

function SelectionHudOverlay({
  bookId,
  selection,
  isMobile,
  isAdmin,
  onApplyColor,
  onSaveNote,
  onDeleteHighlight,
  onGoAiSettings,
  onClose,
}: {
  bookId: string;
  selection: ReaderSelectionState;
  isMobile: boolean;
  isAdmin: boolean;
  onApplyColor: (color: HighlightColor, noteDraft?: string) => void;
  onSaveNote: (note: string) => void;
  onDeleteHighlight: (id: string) => void;
  onGoAiSettings: () => void;
  onClose: () => void;
}) {
  const pushToast = useUiStore((s) => s.pushToast);
  const addGlossaryMut = useToastMutation({
    mutationFn: ({ src, tgt }: { src: string; tgt: string }) =>
      api.createGlossaryTerm(bookId, { source_term: src, target_term: tgt }),
    invalidate: [['book-glossary', bookId], ['book-detail', bookId]],
    successMessage: (_, { src, tgt }) => `已加入术语表：${src} → ${tgt}`,
    onSuccess: () => {
      useReaderStore.setState({ glossaryDirty: true });
      onClose();
    },
  });

  const [panel, setPanel] = useState<'note' | 'ai' | 'glossary' | null>(selection.openNote ? 'note' : null);
  const [noteDraft, setNoteDraft] = useState(selection.initialNote);
  const [glossSrc, setGlossSrc] = useState(selection.quotedText.slice(0, 60));
  const [glossTgt, setGlossTgt] = useState('');
  const [aiText, setAiText] = useState('');
  const [aiStreaming, setAiStreaming] = useState(false);
  const [aiError, setAiError] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => () => abortRef.current?.abort(), []);

  const triggerAi = async () => {
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setPanel('ai');
    setAiText('');
    setAiStreaming(true);
    setAiError(null);
    try {
      await streamLookup(
        bookId,
        {
          selected_text: selection.quotedText,
          sentence_context: selection.sentenceContext || selection.quotedText,
          chapter_title: selection.chapterTitle,
        },
        {
          onDelta: ({ text }) => { if (!controller.signal.aborted) setAiText((prev) => prev + text); },
          onDone: ({ full_text }) => {
            if (controller.signal.aborted) return;
            setAiStreaming(false);
            if (full_text) setAiText(full_text);
          },
          onError: ({ message }) => {
            if (controller.signal.aborted) return;
            setAiStreaming(false);
            setAiError(message);
          },
        },
        controller.signal,
      );
    } catch (err) {
      if (!controller.signal.aborted) {
        setAiStreaming(false);
        setAiError(err instanceof Error ? err.message : '释义请求失败');
      }
    }
  };

  const submitGlossary = () => {
    const src = glossSrc.trim();
    const tgt = glossTgt.trim();
    if (!src || !tgt) return pushToast('请填写英文原词和中文译名', 'error');
    addGlossaryMut.mutate({ src, tgt });
  };

  const copyText = (txt: string, label: string) => {
    navigator.clipboard?.writeText(txt).then(
      () => pushToast(label, 'success'),
      () => pushToast('复制失败', 'error'),
    );
  };

  const keyboardInset = useKeyboardInset(isMobile && (panel === 'note' || panel === 'glossary'));

  const posStyle = useMemo<CSSProperties>(() => {
    if (isMobile) {
      return {
        bottom: keyboardInset,
        paddingBottom: keyboardInset > 0 ? 8 : 'env(safe-area-inset-bottom, 0px)',
      };
    }
    const hasPanel = Boolean(panel);
    return floatingCardStyle(selection.rect, hasPanel ? 404 : 384, {
      placeBelow: selection.rect.top < 110 || (hasPanel && selection.rect.top < 350),
      minTop: 58,
      bottomReserve: hasPanel ? 370 : 72,
      gap: 12,
    });
  }, [isMobile, keyboardInset, panel, selection.rect]);

  const aiKind = selection.highlightId
    ? 'AI 语境释义'
    : selection.quotedText.split(/\s+/).length <= 4
      ? '语境释词'
      : '长难句拆解';
  const aiNoKey = isMissingAiKeyError(aiError);

  return (
    <div
      onClick={(e) => e.stopPropagation()}
      style={posStyle}
      className={`fixed z-65 border-t-2 border-t-[var(--r-accent)] bg-[var(--r-elevated)] text-[var(--r-ink)] shadow-[0_28px_72px_-16px_rgba(0,0,0,0.34)] backdrop-blur-xl ${
        isMobile ? 'inset-x-0 rounded-t-xl' : 'border border-[var(--r-hairline-strong)]'
      }`}
    >
      {isMobile ? (
        <div className="px-3 pt-2 pb-2.5">
          <div className="flex items-center justify-between gap-2 pb-2">
            <div className="flex items-center gap-0.5">
              {HIGHLIGHT_COLOR_KEYS.map((ck) => {
                const info = HIGHLIGHT_COLORS[ck];
                const active = Boolean(selection.highlightId) && selection.color === ck;
                return (
                  <button
                    key={ck}
                    type="button"
                    aria-label={`高亮：${info.label}`}
                    onClick={() => onApplyColor(ck, noteDraft)}
                    className="inline-flex h-9 w-9 items-center justify-center rounded-full active:bg-[var(--r-subtle)]"
                  >
                    <span
                      className="h-5 w-5 rounded-full"
                      style={{
                        backgroundColor: info.dot,
                        boxShadow: active ? '0 0 0 2px var(--r-surface), 0 0 0 3.5px var(--r-ink)' : 'inset 0 0 0 1px rgba(0,0,0,0.12)',
                      }}
                    />
                  </button>
                );
              })}
            </div>
            <div className="flex items-center gap-0.5">
              {selection.highlightId && (
                <button
                  type="button"
                  aria-label="删除划线"
                  onClick={() => onDeleteHighlight(selection.highlightId!)}
                  className="inline-flex h-9 w-9 items-center justify-center rounded-md text-rose-500 active:bg-rose-500/10"
                >
                  <Trash2 className="h-4 w-4" />
                </button>
              )}
              <button
                type="button"
                aria-label="关闭选区操作栏"
                onClick={onClose}
                className="inline-flex h-9 w-9 items-center justify-center rounded-md text-[var(--r-muted)] active:bg-[var(--r-subtle)]"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>
          <div className={`font-r-mono grid gap-1.5 text-[12px] ${isAdmin ? 'grid-cols-4' : 'grid-cols-3'}`}>
            <button
              type="button"
              onClick={() => void triggerAi()}
              className={`h-9 whitespace-nowrap rounded-md border font-semibold transition ${
                panel === 'ai'
                  ? 'border-[var(--r-accent)] bg-[var(--r-accent)] text-[var(--r-accent-contrast)]'
                  : 'border-[var(--r-accent)]/40 bg-[var(--r-accent-soft)] text-[var(--r-accent)]'
              }`}
            >
              AI 释义
            </button>
            <button
              type="button"
              onClick={() => setPanel(panel === 'note' ? null : 'note')}
              className={`h-9 whitespace-nowrap rounded-md border transition ${
                panel === 'note'
                  ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] font-semibold text-[var(--r-accent)]'
                  : 'border-[var(--r-hairline-strong)] bg-[var(--r-surface)] text-[var(--r-ink)]'
              }`}
            >
              笔记
            </button>
            {isAdmin && (
              <button
                type="button"
                onClick={() => setPanel(panel === 'glossary' ? null : 'glossary')}
                className={`h-9 whitespace-nowrap rounded-md border transition ${
                  panel === 'glossary'
                    ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] font-semibold text-[var(--r-accent)]'
                    : 'border-[var(--r-hairline-strong)] bg-[var(--r-surface)] text-[var(--r-ink)]'
                }`}
              >
                术语
              </button>
            )}
            <button
              type="button"
              onClick={() => { copyText(selection.quotedText, '已复制选中原文'); onClose(); }}
              className="h-9 whitespace-nowrap rounded-md border border-[var(--r-hairline-strong)] bg-[var(--r-surface)] text-[var(--r-muted)]"
            >
              复制
            </button>
          </div>
        </div>
      ) : (
        <div className="font-r-mono flex items-center justify-between gap-2 overflow-x-auto px-3 py-2.5 text-[11px]">
          <div className="flex shrink-0 items-center gap-2">
            {HIGHLIGHT_COLOR_KEYS.map((ck) => {
              const info = HIGHLIGHT_COLORS[ck];
              const active = Boolean(selection.highlightId) && selection.color === ck;
              return (
                <button
                  key={ck}
                  type="button"
                  title={`高亮：${info.label}`}
                  onClick={() => onApplyColor(ck, noteDraft)}
                  className="h-4 w-4 rounded-full transition-transform hover:scale-120"
                  style={{
                    backgroundColor: info.dot,
                    boxShadow: active ? '0 0 0 2px var(--r-surface), 0 0 0 3.5px var(--r-ink)' : 'inset 0 0 0 1px rgba(0,0,0,0.12)',
                  }}
                />
              );
            })}
          </div>

          <div className="flex shrink-0 items-center gap-2.5">
            <button type="button" onClick={() => void triggerAi()} className="font-semibold text-[var(--r-accent)] hover:underline">
              AI 释义
            </button>
            <button
              type="button"
              onClick={() => setPanel(panel === 'note' ? null : 'note')}
              className={panel === 'note' ? 'font-semibold text-[var(--r-ink)] underline' : 'text-[var(--r-tr)] hover:text-[var(--r-ink)]'}
            >
              笔记
            </button>
            {isAdmin && (
              <button
                type="button"
                onClick={() => setPanel(panel === 'glossary' ? null : 'glossary')}
                className={panel === 'glossary' ? 'font-semibold text-[var(--r-ink)] underline' : 'text-[var(--r-tr)] hover:text-[var(--r-ink)]'}
              >
                术语
              </button>
            )}
            <button
              type="button"
              onClick={() => { copyText(selection.quotedText, '已复制选中原文'); onClose(); }}
              className="text-[var(--r-muted)] hover:text-[var(--r-ink)]"
            >
              复制
            </button>
            {selection.highlightId && (
              <button type="button" title="删除划线" onClick={() => onDeleteHighlight(selection.highlightId!)} className="text-rose-500 hover:opacity-80">
                <Trash2 className="h-3.5 w-3.5" />
              </button>
            )}
            <button type="button" onClick={onClose} className="text-[var(--r-muted)] hover:text-[var(--r-ink)]">
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      )}

      {panel === 'ai' && (
        <div className="max-h-[48dvh] overflow-y-auto border-t border-[var(--r-hairline)] p-4 select-text md:max-h-[340px]">
          <div className="font-r-mono mb-2 flex items-center justify-between text-[10px] tracking-[0.14em] text-[var(--r-accent)] uppercase">
            <span>● {aiKind}</span>
            {aiStreaming && <span>STREAMING…</span>}
          </div>
          <div className="font-r-orig mb-3 border-l border-[var(--r-accent)] pl-3 text-[13px] italic leading-relaxed text-[var(--r-muted)]">
            “{selection.quotedText.length > 110 ? `${selection.quotedText.slice(0, 110)}…` : selection.quotedText}”
          </div>

          {aiNoKey ? (
            <div className="border border-[var(--r-hairline)] bg-[var(--r-canvas)] p-3 text-[12.5px]">
              <div>尚未配置全局 AI 划词释义接口。</div>
              {isAdmin ? (
                <button type="button" onClick={onGoAiSettings} className="mt-2.5 bg-[var(--r-accent)] px-3 py-1 text-[12px] font-medium text-[var(--r-accent-contrast)]">
                  前往管理后台配置全局 AI
                </button>
              ) : (
                <div className="mt-1.5 text-[11.5px] text-[var(--r-muted)]">请联系管理员在后台配置全局 AI 接口。</div>
              )}
            </div>
          ) : aiError ? (
            <div className="border border-rose-500/30 bg-rose-500/10 p-2.5 text-[12.5px] text-rose-600">
              {aiError}
              <button type="button" onClick={() => void triggerAi()} className="ml-2 underline">重试</button>
            </div>
          ) : (
            <div className="text-[13px] text-[var(--r-tr)]">
              {aiText ? renderMiniMarkdown(aiText) : <span className="text-[var(--r-muted)]">正在结合上下文解析…</span>}
              {aiStreaming && <span className="ml-0.5 inline-block animate-pulse text-[var(--r-accent)]">▌</span>}
            </div>
          )}

          {aiText && !aiStreaming && (
            <div className="mt-3.5 flex flex-wrap items-center gap-2.5 border-t border-[var(--r-hairline)] pt-3 text-[11.5px]">
              <button type="button" onClick={() => onSaveNote(aiText)} className="bg-[var(--r-accent)] px-3 py-1.5 font-medium text-[var(--r-accent-contrast)] md:py-1">
                存为文内笔记
              </button>
              {isAdmin && (
                <button type="button" onClick={() => setPanel('glossary')} className="border border-[var(--r-hairline-strong)] px-2.5 py-1.5 text-[var(--r-ink)] hover:border-[var(--r-accent)] md:py-1">
                  加入术语表
                </button>
              )}
              <button type="button" onClick={() => copyText(aiText, '已复制 AI 释义')} className="ml-auto py-1 text-[var(--r-muted)] hover:text-[var(--r-ink)] md:py-0">
                复制释义
              </button>
            </div>
          )}
        </div>
      )}

      {panel === 'note' && (
        <div className="max-h-[55dvh] overflow-y-auto border-t border-[var(--r-hairline)] p-4 select-text md:max-h-none">
          <div className="mb-1.5 text-[11.5px] text-[var(--r-muted)]">
            保存后将直接显示在该段落下方<span className="hidden md:inline">（⌘↵ 保存）</span>
          </div>
          <textarea
            autoFocus
            rows={3}
            value={noteDraft}
            onChange={(e) => setNoteDraft(e.target.value)}
            onKeyDown={(e: ReactKeyboardEvent<HTMLTextAreaElement>) => {
              if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                e.preventDefault();
                onSaveNote(noteDraft);
              }
            }}
            placeholder="写下你的批注、翻译商榷或思考…"
            className="w-full resize-y border border-[var(--r-hairline-strong)] bg-[var(--r-canvas)] p-2.5 text-base leading-relaxed text-[var(--r-ink)] outline-none focus:border-[var(--r-accent)] md:text-[13px]"
          />
          <div className="font-r-mono mt-2.5 flex justify-end gap-2.5 text-[11.5px]">
            <button type="button" onClick={onClose} className="px-3 py-2 text-[var(--r-muted)] hover:text-[var(--r-ink)] md:px-2.5 md:py-1">CANCEL</button>
            <button type="button" onClick={() => onSaveNote(noteDraft)} className="bg-[var(--r-accent)] px-4 py-2 font-medium text-[var(--r-accent-contrast)] md:px-3.5 md:py-1">
              SAVE NOTE
            </button>
          </div>
        </div>
      )}

      {isAdmin && panel === 'glossary' && (
        <div className="max-h-[55dvh] space-y-2.5 overflow-y-auto border-t border-[var(--r-hairline)] p-4 select-text md:max-h-none">
          <div className="font-r-mono text-[11px] tracking-[0.1em] text-[var(--r-muted)] uppercase">REGISTER GLOSSARY TERM</div>
          <input
            type="text"
            value={glossSrc}
            onChange={(e) => setGlossSrc(e.target.value)}
            placeholder="英文原词"
            className="w-full border border-[var(--r-hairline-strong)] bg-[var(--r-canvas)] px-2.5 py-2 text-base outline-none focus:border-[var(--r-accent)] md:py-1.5 md:text-[13px]"
          />
          <input
            autoFocus
            type="text"
            placeholder="统一中文译名（回车保存）"
            value={glossTgt}
            onChange={(e) => setGlossTgt(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); submitGlossary(); } }}
            className="w-full border border-[var(--r-hairline-strong)] bg-[var(--r-canvas)] px-2.5 py-2 text-base outline-none focus:border-[var(--r-accent)] md:py-1.5 md:text-[13px]"
          />
          <div className="font-r-mono flex justify-end gap-2.5 pt-1 text-[11.5px]">
            <button type="button" onClick={onClose} className="px-3 py-2 text-[var(--r-muted)] md:px-2.5 md:py-1">CANCEL</button>
            <button type="button" onClick={submitGlossary} className="bg-[var(--r-accent)] px-4 py-2 font-medium text-[var(--r-accent-contrast)] md:px-3.5 md:py-1">
              REGISTER
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function FootnoteHudCard({
  footnote,
  isMobile,
  onClose,
}: {
  footnote: FootnoteClickEvent;
  isMobile: boolean;
  onClose: () => void;
}) {
  const posStyle = useMemo<CSSProperties>(
    () =>
      isMobile
        ? {}
        : floatingCardStyle(footnote.rect, 368, { placeBelow: footnote.rect.top < 220, bottomReserve: 200, gap: 10 }),
    [footnote.rect, isMobile],
  );

  return (
    <div
      onClick={(e) => e.stopPropagation()}
      style={posStyle}
      className={`fixed z-60 bg-[var(--r-elevated)] p-4 text-[var(--r-ink)] shadow-2xl backdrop-blur-xl ${
        isMobile
          ? 'inset-x-0 bottom-0 rounded-t-xl border-t-2 border-t-[var(--r-accent)] pb-[calc(env(safe-area-inset-bottom)+16px)]'
          : 'border border-[var(--r-hairline-strong)] border-l-2 border-l-[var(--r-accent)]'
      }`}
    >
      <div className="font-r-mono mb-2 flex items-center justify-between text-[10px] tracking-[0.14em] text-[var(--r-accent)] uppercase">
        <span>ANNOTATION // NOTE</span>
        <button
          type="button"
          aria-label="关闭脚注"
          onClick={onClose}
          className="-mr-1.5 inline-flex h-8 w-8 items-center justify-center rounded-md text-[var(--r-muted)] hover:text-[var(--r-ink)] md:mr-0 md:h-auto md:w-auto"
        >
          <X className="h-4 w-4 md:h-3.5 md:w-3.5" />
        </button>
      </div>
      <div
        className="font-r-orig max-h-[45dvh] overflow-y-auto text-[13.5px] leading-[1.7] text-[var(--r-tr)] select-text md:max-h-[38vh] [&_p]:mb-2 [&_p:last-child]:mb-0"
        dangerouslySetInnerHTML={{ __html: footnote.html }}
      />
    </div>
  );
}

function ChapterCacheNoticePill({
  cacheStatus,
  activeJob,
  bilingualMode,
  isAdmin,
  bottomClass,
  onDismiss,
  onGoAdminBooks,
}: {
  cacheStatus: ChapterCacheStatus | null;
  activeJob: ActiveTranslationJobSummary | null;
  bilingualMode: BilingualMode;
  isAdmin: boolean;
  bottomClass: string;
  onDismiss: () => void;
  onGoAdminBooks: () => void;
}) {
  if (bilingualMode === 'original' || !cacheStatus || cacheStatus.dismissed) return null;

  const jobActive = activeJob && (activeJob.status === 'running' || activeJob.status === 'queued');
  let content: ReactNode;

  if (jobActive) {
    const activeJobHref = activeJob.current_chapter_href ? normalizeRelHref(activeJob.current_chapter_href) : '';
    const isThisChap = activeJob.status === 'running' && (activeJobHref === cacheStatus.spineHref || cacheStatus.cachedCount > 0);
    const jp = jobProgress(activeJob);
    const chapHint = activeJob.current_chapter_title ? ` · 正翻 ${activeJob.current_chapter_title}` : '';
    content = isThisChap ? (
      <>本章后台生成中（<strong className="tabular-nums">{cacheStatus.cachedCount}/{cacheStatus.totalCount}</strong> 段）</>
    ) : (
      <>
        {activeJob.status === 'queued' ? '后台翻译排队中' : '后台整书翻译中'}（
        <strong className="tabular-nums">{jp.done}/{jp.total}</strong> {jp.unit}{chapHint}）
      </>
    );
  } else {
    const base = cacheStatus.cachedCount > 0 ? `本章已译 ${cacheStatus.cachedCount}/${cacheStatus.totalCount} 段` : '本章暂无译文缓存';
    content = isAdmin ? base : `${base}，请联系管理员在后台翻译`;
  }

  return (
    <div className={`fixed ${bottomClass} left-1/2 z-40 flex max-w-[calc(100vw-24px)] -translate-x-1/2 items-center gap-2 border border-[var(--r-hairline-strong)] bg-[var(--r-elevated)] px-3 py-1.5 text-[12px] shadow-xl backdrop-blur-xl transition-[bottom] duration-200 sm:gap-2.5 sm:px-3.5`}>
      {jobActive && <span className="h-2 w-2 shrink-0 animate-pulse rounded-full bg-[var(--r-accent)]" />}
      <span className={`min-w-0 truncate ${jobActive ? '' : 'text-[var(--r-tr)]'}`}>{content}</span>
      {!jobActive && isAdmin && (
        <button
          type="button"
          onClick={onGoAdminBooks}
          className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap bg-[var(--r-accent-soft)] px-2 py-1 text-[11.5px] font-medium text-[var(--r-accent)] hover:opacity-85 sm:px-2.5 sm:py-0.5"
        >
          前往<span className="hidden sm:inline">管理</span>后台<span className="hidden sm:inline">翻译</span> <ArrowRight className="h-3 w-3" />
        </button>
      )}
      <button
        type="button"
        onClick={onDismiss}
        title="暂时隐藏提示"
        aria-label="暂时隐藏提示"
        className="-mr-1 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded text-[var(--r-muted)] hover:text-[var(--r-ink)] sm:mr-0 sm:h-auto sm:w-auto"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}
