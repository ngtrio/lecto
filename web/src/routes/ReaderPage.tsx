import {
  memo, useEffect, useLayoutEffect, useMemo, useRef, useState,
  type ComponentType, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent, type ReactNode, type RefObject,
} from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useParams, useSearch } from '@tanstack/react-router';
import {
  ArrowLeft, ArrowRight, ChevronLeft, ChevronRight, List, Moon,
  RotateCcw, SlidersHorizontal, StickyNote, Sun, Trash2, X,
} from 'lucide-react';
import { GlossaryEditor } from '@/components/GlossaryEditor';
import { MarkdownExportModal } from '@/components/MarkdownExportModal';
import {
  APP_THEME_COLORS, HighlightsList, jobProgress, setDocumentThemeColor, TocTree, useToastMutation,
} from '@/components/shared';
import {
  api, type ChapterContentDto, type HighlightDto, type ReaderPrefs, type TranslationJobDto,
} from '@/lib/api/client';
import { streamLookup } from '@/lib/api/sse';
import {
  applyTranslationsToDom, buildSpineIndex, captureVisibleBlockSnapshot, clearNativeHighlights,
  computeHighlightRatios, computeLocator, countRenderedTranslations, dispatchArticleClick,
  HIGHLIGHT_COLOR_KEYS, HIGHLIGHT_COLORS, indexChapterDom, MARGIN_MAX_WIDTH, normalizeRelHref,
  readArticleSelection, READER_FONT_PAIRS, READER_THEME_LIST, READER_THEMES,
  renderChapterHighlights, restoreVisibleBlockSnapshot, scrollToNavTarget, scrollToProgression,
  type ActiveHighlightEntry, type BilingualMode, type BlockSnapshot, type ChapterDomIndex,
  type FootnoteClickEvent, type HighlightColor, type ImageClickEvent, type NavScrollTarget,
  type ReaderFont, type ReaderHighlight, type ReaderLayout, type ReaderLocator,
  type ReaderMargin, type ReaderTheme, type TextSelectionEvent, type TocItem, type ViewportRect,
} from '@/lib/reader-engine';
import { useUiStore } from '@/stores/uiStore';

type DrawerTab = 'toc' | 'highlights' | 'glossary' | 'console';
type BilingualChapterDto = ChapterContentDto & { translated_count?: number };
interface SelectionState extends TextSelectionEvent {
  highlightId: string | null;
  color: HighlightColor;
  initialNote: string;
  openNote?: boolean;
}
type ActiveOverlay =
  | { kind: 'footnote'; data: FootnoteClickEvent }
  | { kind: 'lightbox'; data: ImageClickEvent }
  | { kind: 'selection'; data: SelectionState };

// Accepts app-fe's extended TocTree props while keeping standalone pre-merge typecheck green.
const ReaderTocTree = TocTree as ComponentType<{
  items: TocItem[]; cachedSet?: Set<string>; onSelect: (href: string) => void; searchable?: boolean; currentHref?: string;
}>;

const DEFAULT_PREFS: ReaderPrefs = {
  theme: 'paper', font: 'serif', font_size: 18, line_height: 1.78, layout: 'scroll', margin: 'medium',
  default_bilingual_mode: 'dual', veil: true, spotlight: true, show_inline_notes: true, tr_scale: 0.89, tr_opacity: 0.9,
};
const LAYOUT_KEYS = new Set<keyof ReaderPrefs>(['layout', 'font_size', 'line_height', 'margin', 'font']);
const VERNIER_TICKS = Array.from({ length: 41 }, (_, i) => i);
const BILINGUAL_MODES = [['original', 'EN', '1'], ['dual', '双语', '2'], ['translated', '中', '3']] as const;

const oneOf = <T extends string>(v: string | null | undefined, list: readonly T[], fb: T): T =>
  v && (list as readonly string[]).includes(v) ? (v as T) : fb;
const isMissingAiKey = (msg?: string | null) => Boolean(msg && (msg.includes('AI_NOT_CONFIGURED') || msg.includes('尚未配置')));
const isEditable = (t: EventTarget | null) =>
  t instanceof HTMLElement && (/^(input|textarea|select)$/i.test(t.tagName) || t.isContentEditable || Boolean(t.closest('[contenteditable="true"]')));

function floatingCardStyle(rect: ViewportRect, width: number, opts: { placeBelow: boolean; minTop?: number; bottomReserve: number; gap: number }): CSSProperties {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const safeW = Math.min(width, Math.max(240, vw - 32));
  const left = Math.max(16, Math.min(vw - safeW - (vw >= 900 ? 84 : 16), rect.left + rect.width / 2 - safeW / 2));
  return opts.placeBelow
    ? { left, top: Math.max(opts.minTop ?? 0, Math.min(vh - opts.bottomReserve, rect.bottom + opts.gap)), width: safeW }
    : { left, bottom: Math.max(24, vh - rect.top + opts.gap), width: safeW };
}

function renderMiniMarkdown(text: string): ReactNode {
  return text.split('\n').map((line, li) =>
    !line.trim() ? <div key={li} className="h-2" /> : (
      <div key={li} className="leading-[1.7]">
        {line.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((seg, i) =>
          seg.startsWith('**') && seg.endsWith('**') && seg.length > 4
            ? <strong key={i} className="font-semibold text-[var(--r-ink)]">{seg.slice(2, -2)}</strong>
            : seg.startsWith('`') && seg.endsWith('`') && seg.length > 2
              ? <code key={i} className="font-r-mono border-b border-[var(--r-hairline-strong)] px-0.5 text-[12px] text-[var(--r-ink)]">{seg.slice(1, -1)}</code>
              : <span key={i}>{seg}</span>,
        )}
      </div>
    ),
  );
}

function useIsMobile(): boolean {
  const [mobile, setMobile] = useState(() => (typeof window !== 'undefined' ? window.innerWidth < 768 : false));
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(max-width: 767px)');
    const sync = () => setMobile(mq.matches);
    sync();
    mq.addEventListener('change', sync);
    return () => mq.removeEventListener('change', sync);
  }, []);
  return mobile;
}

function useKeyboardInset(active: boolean): number {
  const [inset, setInset] = useState(0);
  useEffect(() => {
    const vv = active ? window.visualViewport : null;
    if (!vv) return setInset(0);
    const sync = () => {
      const offset = Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop));
      setInset(offset > 80 ? offset : 0);
    };
    sync();
    vv.addEventListener('resize', sync);
    vv.addEventListener('scroll', sync);
    return () => {
      vv.removeEventListener('resize', sync);
      vv.removeEventListener('scroll', sync);
    };
  }, [active]);
  return inset;
}

const toolCls = (active = false, extra = '') =>
  `inline-flex shrink-0 items-center gap-1 whitespace-nowrap border px-2 py-1 text-[11px] transition md:px-2.5 ${
    active ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] text-[var(--r-accent)]' : 'border-[var(--r-hairline)] text-[var(--r-muted)] hover:border-[var(--r-hairline-strong)] hover:text-[var(--r-ink)]'
  } ${extra}`;

const iconCls = (active = false, extra = '') =>
  `inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-md border transition md:h-[26px] md:w-[26px] md:rounded-none ${
    active ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] text-[var(--r-accent)]' : 'border-[var(--r-hairline)] text-[var(--r-muted)] hover:border-[var(--r-hairline-strong)] hover:text-[var(--r-ink)] active:bg-[var(--r-subtle)]'
  } ${extra}`;

function ModeTabs({ mode, onSelect, className = '', btnClassName = '' }: {
  mode: BilingualMode; onSelect: (m: BilingualMode) => void; className?: string; btnClassName?: string;
}) {
  return (
    <div role="tablist" aria-label="双语阅读模式" className={`border border-[var(--r-hairline-strong)] bg-[var(--r-surface)] ${className}`}>
      {BILINGUAL_MODES.map(([m, label, hint], idx) => (
        <button
          key={m} type="button" role="tab" aria-selected={mode === m} title={`快捷键 ${hint}`} onClick={() => onSelect(m)}
          className={`font-r-mono whitespace-nowrap transition ${idx > 0 ? 'border-l border-[var(--r-hairline)]' : ''} ${
            mode === m ? 'bg-[var(--r-accent)] font-semibold text-[var(--r-accent-contrast)]' : 'text-[var(--r-muted)] hover:text-[var(--r-ink)]'
          } ${btnClassName}`}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

/** Memoized HTML host so unrelated React state never overwrites article DOM (preserving veil, selection & live patches). */
const ChapterArticle = memo(function ChapterArticle({ articleRef, html }: { articleRef: RefObject<HTMLElement | null>; html: string }) {
  const markup = useMemo(() => ({ __html: html }), [html]);
  return <article ref={articleRef} className="lecto-reader-article" dangerouslySetInnerHTML={markup} />;
});

// ============================================================================
// Main ReaderPage
// ============================================================================

export function ReaderPage() {
  const { bookId } = useParams({ from: '/read/$bookId' });
  const search = useSearch({ from: '/read/$bookId' });
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  const isMobile = useIsMobile();

  const [userMode, setUserMode] = useState<{ bookId: string; mode: BilingualMode } | null>(null);
  const [navHref, setNavHref] = useState<{ bookId: string; href: string } | null>(null);
  const [activeDrawer, setActiveDrawer] = useState<DrawerTab | null>(null);
  const [overlay, setOverlay] = useState<ActiveOverlay | null>(null);
  const [glossaryDirty, setGlossaryDirty] = useState(false);
  const [dismissedNoticeHref, setDismissedNoticeHref] = useState<string | null>(null);
  const [previousJumpLocator, setPreviousJumpLocator] = useState<ReaderLocator | null>(null);
  const [currentLocator, setCurrentLocator] = useState<ReaderLocator | null>(null);
  const [localPrefs, setLocalPrefs] = useState<ReaderPrefs | null>(null);
  const [highlightMarks, setHighlightMarks] = useState<Array<{ highlight: HighlightDto; ratio: number }>>([]);
  const [flashingHighlightId, setFlashingHighlightId] = useState<string | null>(null);
  const [layoutTick, setLayoutTick] = useState(0);
  const [exportModalOpen, setExportModalOpen] = useState(false);
  const [chromeVisible, setChromeVisible] = useState(true);

  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const articleRef = useRef<HTMLElement | null>(null);
  const timersRef = useRef<Record<string, number>>({});
  const domRef = useRef({
    index: { blocks: new Map(), unitPrefix: [], totalUnits: 0 } as ChapterDomIndex,
    entries: [] as ActiveHighlightEntry[],
    pendingNav: null as NavScrollTarget | null,
    pendingSnap: null as BlockSnapshot | null,
    mountedHref: null as string | null,
    mountedBookId: null as string | null,
    lastScrollTop: 0,
    downScroll: 0,
    pointerDown: null as { x: number; y: number } | null,
    pointerType: 'mouse',
    lastSelKey: '',
    scrollRaf: null as number | null,
    lastProgress: null as { bookId: string; locator: ReaderLocator; mode: BilingualMode } | null,
  });

  const defer = (key: string, ms: number, fn: () => void) => {
    if (timersRef.current[key] !== undefined) window.clearTimeout(timersRef.current[key]);
    timersRef.current[key] = window.setTimeout(() => {
      delete timersRef.current[key];
      fn();
    }, ms);
  };

  const { data: authStatus } = useQuery({ queryKey: ['auth-status'], queryFn: api.authStatus });
  const isAdmin = authStatus?.user?.role === 'admin';
  const { data: bookDetail, error: bookDetailError } = useQuery({
    queryKey: ['book-detail', bookId],
    queryFn: () => api.getBookDetail(bookId),
    refetchInterval: (q) => (q.state.data?.active_translation_job?.status === 'running' ? 3000 : false),
  });
  const { data: serverPrefs, isError: prefsError } = useQuery({ queryKey: ['reader-prefs'], queryFn: api.getReaderPrefs });
  const { data: manifest, error: manifestError } = useQuery({ queryKey: ['book-manifest', bookId], queryFn: () => api.getBookManifest(bookId), staleTime: 5 * 60_000 });
  const { data: highlights = [], refetch: refetchHighlights } = useQuery({ queryKey: ['book-highlights', bookId], queryFn: () => api.listHighlights(bookId) });
  const { data: glossary = [] } = useQuery({ queryKey: ['book-glossary', bookId], queryFn: () => api.listGlossary(bookId) });

  const prefs = localPrefs ?? serverPrefs ?? DEFAULT_PREFS;
  const prefsReady = Boolean(serverPrefs) || prefsError;
  const theme: ReaderTheme = oneOf(prefs.theme, ['paper', 'sepia', 'sage', 'night'] as const, 'paper');
  const font: ReaderFont = oneOf(prefs.font, ['serif', 'sans', 'kai'] as const, 'serif');
  const layout: ReaderLayout = oneOf(prefs.layout, ['scroll', 'parallel'] as const, 'scroll');
  const margin: ReaderMargin = oneOf(prefs.margin, ['narrow', 'medium', 'wide'] as const, 'medium');
  const bilingualMode: BilingualMode =
    userMode && userMode.bookId === bookId
      ? userMode.mode
      : oneOf(bookDetail?.state?.bilingual_mode || prefs.default_bilingual_mode, ['original', 'dual', 'translated'] as const, 'dual');

  const { prefixWeights, resolveHref } = useMemo(() => buildSpineIndex(manifest), [manifest]);
  const initialTarget = useMemo(() => {
    if (!bookDetail || !manifest?.spine.length) return null;
    const [rawBase, rawHash] = (search.href || bookDetail.state?.spine_href || '').trim().split('#');
    return {
      href: resolveHref(rawBase) ?? manifest.spine[0].href,
      nav: {
        fragment: rawHash || null,
        anchor: search.anchor || bookDetail.state?.anchor || null,
        progression: search.href || search.anchor ? 0 : (bookDetail.state?.progression ?? 0),
      } as NavScrollTarget,
    };
  }, [bookDetail, manifest, resolveHref, search.anchor, search.href]);

  const effectiveHref = navHref && navHref.bookId === bookId ? navHref.href : (initialTarget?.href ?? null);
  const { data: chapterRaw, error: chapterError } = useQuery({
    queryKey: ['chapter-content', bookId, effectiveHref],
    queryFn: () => api.getChapterContent(bookId, effectiveHref!),
    enabled: Boolean(effectiveHref),
    staleTime: 5 * 60_000,
    placeholderData: (prev, prevQuery) => (prevQuery?.queryKey[1] === bookId ? prev : undefined),
  });
  const chapter = chapterRaw as BilingualChapterDto | undefined;
  const currentSpineHref = normalizeRelHref(chapter?.spine_href ?? '');

  // Live translation fetch & polling via TanStack Query — skipped completely when server HTML is already translated
  const chapterTotal = chapter?.blocks.length ?? 0;
  const serverTrCount = chapter?.translated_count ?? (chapter?.html.match(/data-has-text="1"/g)?.length ?? 0);
  const jobRunning = bookDetail?.active_translation_job?.status === 'running';
  const needsLiveTr = Boolean(chapter && bilingualMode !== 'original' && chapterTotal > 0 && serverTrCount < chapterTotal);
  const { data: liveTrData, refetch: refetchLiveTr } = useQuery({
    queryKey: ['chapter-translations', bookId, currentSpineHref],
    queryFn: () => api.getChapterTranslations(bookId, currentSpineHref),
    enabled: needsLiveTr,
  });

  const cachedTrCount = Math.max(serverTrCount, liveTrData?.blocks.length ?? 0);
  const cacheNotice =
    needsLiveTr && cachedTrCount < chapterTotal && dismissedNoticeHref !== currentSpineHref
      ? { spineHref: currentSpineHref, cachedCount: cachedTrCount, totalCount: chapterTotal }
      : null;

  const selection = overlay?.kind === 'selection' ? overlay.data : null;

  const persistReadingState = (entry: { bookId: string; locator: ReaderLocator; mode: BilingualMode } | null) => {
    if (!entry) return;
    api.upsertReadingState(entry.bookId, {
      status: entry.locator.totalProgression >= 0.985 ? 'finished' : 'reading',
      anchor: entry.locator.anchor || null,
      spine_href: entry.locator.spineHref || null,
      progression: entry.locator.progression,
      total_progression: entry.locator.totalProgression,
      bilingual_mode: entry.mode,
    }).catch(() => {});
  };

  const emitRelocate = (scheduleSave = true) => {
    const sc = scrollerRef.current;
    const art = articleRef.current;
    if (!sc || !art || !chapter || !manifest) return;
    const locator = computeLocator(sc, art, chapter, manifest, prefixWeights, domRef.current.index);
    const snapshot = { bookId, locator, mode: bilingualMode };
    domRef.current.lastProgress = snapshot;
    setCurrentLocator(locator);
    if (scheduleSave) defer('save', 900, () => persistReadingState(snapshot));
  };

  const updatePref = <K extends keyof ReaderPrefs>(key: K, value: ReaderPrefs[K]) => {
    if (LAYOUT_KEYS.has(key) && scrollerRef.current) {
      domRef.current.pendingSnap = captureVisibleBlockSnapshot(scrollerRef.current, domRef.current.index.blocks);
    }
    setLocalPrefs((prev) => {
      const next = { ...(prev ?? serverPrefs ?? DEFAULT_PREFS), [key]: value };
      defer('prefs', 450, () => {
        api.updateReaderPrefs(next).then(() => queryClient.setQueryData(['reader-prefs'], next)).catch(() => {});
      });
      return next;
    });
  };

  const toggleDrawer = (tab: DrawerTab) => setActiveDrawer((cur) => (cur === tab ? null : tab));
  const closeSelection = () => {
    domRef.current.lastSelKey = '';
    setOverlay((cur) => (cur?.kind === 'selection' ? null : cur));
    window.getSelection()?.removeAllRanges();
  };
  const flashHighlight = (id: string) => {
    setFlashingHighlightId(id);
    defer('flash', 1600, () => setFlashingHighlightId(null));
  };

  const openHighlightHud = (highlightId: string, rect: ViewportRect) => {
    const found = highlights.find((h) => h.id === highlightId);
    if (!found) return;
    setOverlay({
      kind: 'selection',
      data: {
        spineHref: found.spine_href, chapterTitle: found.chapter_title, anchor: found.anchor,
        blockIndex: found.block_index ?? null, quotedText: found.quoted_text, prefixContext: found.prefix_context,
        suffixContext: found.suffix_context, sentenceContext: found.quoted_text, rect,
        highlightId: found.id, color: found.color, initialNote: found.note || '', openNote: Boolean(found.note),
      },
    });
  };

  const navigateTo = (target: string | { spineHref: string; anchor: string | null; progression: number }, highlight?: ReaderHighlight) => {
    const [rawHref, hash] = typeof target === 'string' ? target.trim().split('#') : [target.spineHref, undefined];
    const resolved = resolveHref(rawHref);
    if (!resolved) return;
    const nav: NavScrollTarget = typeof target === 'string'
      ? { fragment: hash || null, progression: 0, highlight }
      : { anchor: target.anchor, progression: target.progression, highlight };

    const sc = scrollerRef.current;
    const art = articleRef.current;
    if (sc && art && domRef.current.mountedHref === normalizeRelHref(resolved)) {
      scrollToNavTarget(sc, art, domRef.current.index.blocks, nav);
      if (highlight) flashHighlight(highlight.id);
      domRef.current.lastScrollTop = sc.scrollTop;
      emitRelocate();
    } else {
      domRef.current.pendingNav = nav;
      setNavHref({ bookId, href: resolved });
    }
  };

  const nextChapter = () => { if (chapter?.next_href) navigateTo(chapter.next_href); };
  const prevChapter = (landAtBottom = false) => {
    if (chapter?.prev_href) navigateTo({ spineHref: chapter.prev_href, anchor: null, progression: landAtBottom ? 1 : 0 });
  };
  const pagedScroll = (dir: 1 | -1) => {
    const sc = scrollerRef.current;
    if (!sc || !chapter) return;
    if (dir === 1 && sc.scrollHeight - sc.clientHeight - sc.scrollTop <= 16) return nextChapter();
    if (dir === -1 && sc.scrollTop <= 16) return prevChapter(true);
    const step = Math.max(160, Math.round(sc.clientHeight * 0.88));
    sc.scrollTo({ top: Math.max(0, Math.min(sc.scrollHeight - sc.clientHeight, sc.scrollTop + dir * step)), behavior: 'smooth' });
  };
  const scrollToRatio = (ratio: number) => {
    const sc = scrollerRef.current;
    if (!sc || !chapter) return;
    scrollToProgression(sc, ratio);
    domRef.current.lastScrollTop = sc.scrollTop;
    emitRelocate();
  };

  const handleSetMode = (nextMode: BilingualMode) => {
    if (bilingualMode === nextMode) return;
    if (scrollerRef.current) {
      domRef.current.pendingSnap = captureVisibleBlockSnapshot(scrollerRef.current, domRef.current.index.blocks);
    }
    setUserMode({ bookId, mode: nextMode });
    if (currentLocator) {
      const snapshot = { bookId, locator: currentLocator, mode: nextMode };
      domRef.current.lastProgress = snapshot;
      persistReadingState(snapshot);
    }
  };

  const recordUndoSnapshot = () => {
    if (!currentLocator?.spineHref) return;
    setPreviousJumpLocator(currentLocator);
    defer('undo', 5000, () => setPreviousJumpLocator(null));
  };
  const jumpToHighlight = (hl: HighlightDto) => {
    recordUndoSnapshot();
    navigateTo({ spineHref: hl.spine_href, anchor: hl.anchor, progression: 0 }, hl);
  };
  const handleUndoJump = () => {
    if (!previousJumpLocator) return;
    const snap = previousJumpLocator;
    setPreviousJumpLocator(null);
    if (timersRef.current.undo !== undefined) {
      window.clearTimeout(timersRef.current.undo);
      delete timersRef.current.undo;
    }
    navigateTo({ spineHref: snap.spineHref, anchor: snap.anchor || null, progression: snap.progression });
  };

  const scheduleSelectionCheck = (delayMs: number) =>
    defer('sel', delayMs, () => {
      const art = articleRef.current;
      if (!art || !chapter) return;
      const sel = window.getSelection();
      if (!sel || !sel.rangeCount || sel.isCollapsed) {
        domRef.current.lastSelKey = '';
        return;
      }
      const res = readArticleSelection(art, currentSpineHref, chapter.title, domRef.current.lastSelKey);
      if (!res) return;
      domRef.current.lastSelKey = res.key;
      setOverlay({ kind: 'selection', data: { highlightId: null, color: 'yellow', initialNote: '', ...res.event } });
    });

  const onChapterMount = () => {
    const sc = scrollerRef.current;
    const art = articleRef.current;
    if (!sc || !art || !chapter) return;
    const isNewBook = domRef.current.mountedBookId !== bookId;
    const isNewChapter = isNewBook || domRef.current.mountedHref !== currentSpineHref;
    domRef.current.mountedBookId = bookId;
    domRef.current.mountedHref = currentSpineHref;
    domRef.current.index = indexChapterDom(art, chapter.blocks);
    if (liveTrData?.blocks.length) applyTranslationsToDom(art, domRef.current.index.blocks, liveTrData.blocks, false);

    if (isNewBook) {
      setActiveDrawer(null);
      setGlossaryDirty(false);
      setPreviousJumpLocator(null);
      setDismissedNoticeHref(null);
    }
    if (isNewChapter) {
      closeSelection();
      setOverlay(null);
      domRef.current.downScroll = 0;
      setChromeVisible(true);
      const nav = domRef.current.pendingNav ?? (isNewBook ? initialTarget?.nav : null);
      domRef.current.pendingNav = null;
      scrollToNavTarget(sc, art, domRef.current.index.blocks, nav);
      if (nav?.highlight) flashHighlight(nav.highlight.id);
      domRef.current.lastScrollTop = sc.scrollTop;
    }
    emitRelocate(false);
    setLayoutTick((n) => n + 1);
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (exportModalOpen || e.metaKey || e.ctrlKey || e.altKey || isEditable(e.target)) return;
    const k = e.key;
    if (k === 'Escape') {
      if (overlay?.kind === 'selection') { e.preventDefault(); closeSelection(); }
      else if (overlay) { e.preventDefault(); setOverlay(null); }
      else if (activeDrawer) { e.preventDefault(); setActiveDrawer(null); }
      return;
    }
    if (overlay?.kind === 'lightbox' || ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown'].includes(k)) return;
    if (k === ' ') {
      e.preventDefault();
      pagedScroll(e.shiftKey ? -1 : 1);
      return;
    }
    const actions: Record<string, () => void> = {
      '1': () => handleSetMode('original'),
      '2': () => handleSetMode('dual'),
      '3': () => handleSetMode('translated'),
      v: () => updatePref('veil', !prefs.veil),
      f: () => updatePref('spotlight', !prefs.spotlight),
      c: () => toggleDrawer('toc'),
      n: () => toggleDrawer('highlights'),
      g: () => toggleDrawer('glossary'),
      a: () => toggleDrawer('console'),
      k: () => pagedScroll(-1),
      j: () => pagedScroll(1),
      arrowleft: () => (e.shiftKey ? prevChapter(false) : pagedScroll(-1)),
      arrowright: () => (e.shiftKey ? nextChapter() : pagedScroll(1)),
    };
    const fn = actions[k.toLowerCase()];
    if (fn) {
      e.preventDefault();
      fn();
    }
  };

  const liveRef = useRef({ onSel: () => {}, onKeyDown, onHighlightClick: openHighlightHud, onChapterMount });
  liveRef.current = {
    onSel: () => scheduleSelectionCheck(220),
    onKeyDown,
    onHighlightClick: openHighlightHud,
    onChapterMount,
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => liveRef.current.onKeyDown(e);
    const onSel = () => liveRef.current.onSel();
    const onResize = () => setLayoutTick((n) => n + 1);
    const onVis = () => { if (document.visibilityState === 'hidden') persistReadingState(domRef.current.lastProgress); };
    window.addEventListener('keydown', onKey);
    window.addEventListener('resize', onResize);
    document.addEventListener('selectionchange', onSel);
    document.addEventListener('visibilitychange', onVis);
    return () => {
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', onResize);
      document.removeEventListener('selectionchange', onSel);
      document.removeEventListener('visibilitychange', onVis);
      if (domRef.current.scrollRaf !== null) cancelAnimationFrame(domRef.current.scrollRaf);
      Object.values(timersRef.current).forEach(clearTimeout);
      timersRef.current = {};
      clearNativeHighlights();
      persistReadingState(domRef.current.lastProgress);
      domRef.current.lastProgress = null;
    };
  }, [bookId]);

  useLayoutEffect(() => { liveRef.current.onChapterMount(); }, [bookId, chapter?.spine_href, chapter?.html]);

  // Re-pull live translations in lockstep with bookDetail's 3s job poll until current chapter completes
  useEffect(() => {
    if (needsLiveTr && cachedTrCount < chapterTotal) void refetchLiveTr();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bookDetail?.active_translation_job?.completed_blocks, bookDetail?.active_translation_job?.status, bookDetail?.cached_chapters_count]);

  // Patch newly arrived live translations while preserving exact scroll anchor
  useLayoutEffect(() => {
    const sc = scrollerRef.current;
    const art = articleRef.current;
    const blocks = liveTrData?.blocks;
    if (!sc || !art || !blocks?.length || domRef.current.mountedHref !== currentSpineHref) return;
    const snap = captureVisibleBlockSnapshot(sc, domRef.current.index.blocks);
    const changed = applyTranslationsToDom(art, domRef.current.index.blocks, blocks, true);
    if (changed) {
      restoreVisibleBlockSnapshot(sc, snap);
      domRef.current.lastScrollTop = sc.scrollTop;
      setLayoutTick((n) => n + 1);
    }
    if (chapterTotal > 0 && Math.max(blocks.length, countRenderedTranslations(art)) >= chapterTotal) {
      queryClient.invalidateQueries({ queryKey: ['chapter-content', bookId, currentSpineHref], refetchType: 'none' });
      if (jobRunning) queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
    }
  }, [bookId, chapterTotal, currentSpineHref, jobRunning, liveTrData, queryClient]);

  useLayoutEffect(() => {
    const sc = scrollerRef.current;
    if (!sc || !domRef.current.pendingSnap) return;
    restoreVisibleBlockSnapshot(sc, domRef.current.pendingSnap);
    domRef.current.pendingSnap = null;
    domRef.current.lastScrollTop = sc.scrollTop;
    emitRelocate(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bilingualMode, layout, margin, font, prefs.font_size, prefs.line_height]);

  useEffect(() => {
    if (!chapter?.next_href) return;
    const norm = normalizeRelHref(chapter.next_href);
    const t = window.setTimeout(() => {
      void queryClient.prefetchQuery({ queryKey: ['chapter-content', bookId, norm], queryFn: () => api.getChapterContent(bookId, norm), staleTime: 5 * 60_000 });
    }, 350);
    return () => window.clearTimeout(t);
  }, [bookId, chapter?.next_href, queryClient]);

  useEffect(() => {
    const art = articleRef.current;
    if (!art || !chapter) return;
    domRef.current.entries = renderChapterHighlights(
      art, currentSpineHref, highlights, bilingualMode, domRef.current.index.blocks, flashingHighlightId,
      ({ highlightId, rect }) => liveRef.current.onHighlightClick(highlightId, rect),
    );
    const raf = requestAnimationFrame(() => {
      const sc = scrollerRef.current;
      if (!sc) return setHighlightMarks([]);
      const byId = new Map(highlights.map((h) => [h.id, h]));
      const ratios = computeHighlightRatios(sc, currentSpineHref, highlights, domRef.current.entries, domRef.current.index.blocks);
      setHighlightMarks(ratios.flatMap((r) => {
        const hl = byId.get(r.id);
        return hl ? [{ highlight: hl, ratio: r.ratio }] : [];
      }));
    });
    return () => cancelAnimationFrame(raf);
  }, [chapter?.spine_href, chapter?.html, currentSpineHref, highlights, bilingualMode, prefs, flashingHighlightId, layoutTick]);

  useEffect(() => {
    document.documentElement.dataset.readerTheme = theme;
    setDocumentThemeColor(READER_THEMES[theme].bg);
    return () => {
      delete document.documentElement.dataset.readerTheme;
      setDocumentThemeColor(APP_THEME_COLORS[useUiStore.getState().theme]);
    };
  }, [theme]);

  useEffect(() => {
    if (!isMobile || activeDrawer) {
      domRef.current.downScroll = 0;
      setChromeVisible(true);
    }
  }, [isMobile, activeDrawer]);

  const handleScroll = () => {
    if (domRef.current.scrollRaf !== null) return;
    domRef.current.scrollRaf = requestAnimationFrame(() => {
      domRef.current.scrollRaf = null;
      const sc = scrollerRef.current;
      if (!sc) return;
      const scrollTop = sc.scrollTop;
      const maxScroll = Math.max(0, sc.scrollHeight - sc.clientHeight);
      const deltaY = scrollTop - domRef.current.lastScrollTop;
      domRef.current.lastScrollTop = scrollTop;
      if (isMobile && !activeDrawer && !overlay) {
        if (maxScroll < 160 || scrollTop <= 24 || maxScroll - scrollTop <= 48) {
          domRef.current.downScroll = 0;
          setChromeVisible(true);
        } else if (deltaY > 0) {
          domRef.current.downScroll += deltaY;
          if (domRef.current.downScroll > 96) setChromeVisible(false);
        } else if (deltaY < 0) {
          domRef.current.downScroll = 0;
        }
      }
      emitRelocate();
    });
  };

  const handleCanvasClick = (e: ReactMouseEvent<HTMLDivElement>) => {
    const art = articleRef.current;
    if (!art || !chapter) return;
    dispatchArticleClick(e, {
      articleEl: art,
      footnotes: chapter.footnotes,
      entries: domRef.current.entries,
      pointerDownPos: domRef.current.pointerDown,
      isTouch: domRef.current.pointerType === 'touch',
      veilActive: prefs.veil && bilingualMode === 'dual',
      onFootnoteClick: (data) => setOverlay({ kind: 'footnote', data }),
      onInternalLink: (href) => { recordUndoSnapshot(); navigateTo(href); },
      onImageClick: (data) => setOverlay({ kind: 'lightbox', data }),
      onHighlightClick: ({ highlightId, rect }) => openHighlightHud(highlightId, rect),
      onTapZone: ({ toggledVeil }) => {
        if (overlay?.kind === 'selection') return closeSelection();
        if (overlay) return setOverlay(null);
        if (activeDrawer === 'console') return setActiveDrawer(null);
        if (!toggledVeil && isMobile) {
          domRef.current.downScroll = 0;
          setChromeVisible((v) => !v);
        }
      },
    });
  };

  const updateHighlightMut = useToastMutation({
    mutationFn: ({ id, patch }: { id: string; patch: { color?: HighlightColor; note?: string } }) => api.updateHighlight(id, patch),
    invalidate: [['book-highlights', bookId]],
    successMessage: '笔记已更新',
  });
  const deleteHighlightMut = useToastMutation({
    mutationFn: (id: string) => api.deleteHighlight(id),
    invalidate: [['book-highlights', bookId], ['book-detail', bookId]],
    successMessage: '已删除划线',
    onSuccess: (_, id) => { if (selection?.highlightId === id) closeSelection(); },
  });

  const saveSelectionHighlight = async (opts: { color?: HighlightColor; note?: string; closeAfter?: boolean; toast?: string }) => {
    if (!selection) return;
    const color = opts.color ?? selection.color;
    const note = opts.note !== undefined ? opts.note.trim() : undefined;
    try {
      if (selection.highlightId) {
        await api.updateHighlight(selection.highlightId, { color, ...(note !== undefined ? { note } : {}) });
        setOverlay((o) => (o?.kind === 'selection' ? { kind: 'selection', data: { ...o.data, color, ...(note !== undefined ? { initialNote: note } : {}) } } : o));
      } else {
        const created = await api.createHighlight(bookId, {
          spine_href: selection.spineHref, chapter_title: selection.chapterTitle, anchor: selection.anchor,
          block_index: selection.blockIndex, quoted_text: selection.quotedText,
          prefix_context: selection.prefixContext, suffix_context: selection.suffixContext, color, note: note ?? '',
        });
        setOverlay((o) => (o?.kind === 'selection' ? { kind: 'selection', data: { ...o.data, highlightId: created.id, color: created.color, initialNote: created.note } } : o));
      }
      await refetchHighlights();
      queryClient.invalidateQueries({ queryKey: ['book-detail', bookId] });
      if (opts.toast) pushToast(opts.toast, 'success');
      if (opts.closeAfter) closeSelection();
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '保存划线失败', 'error');
    }
  };

  const rawError = bookDetailError || manifestError || chapterError;
  const bookError = rawError ? (rawError instanceof Error ? rawError.message : '无法打开该电子书') : manifest && !manifest.spine.length ? '该电子书没有可阅读章节' : null;
  const bookLoading = !bookError && (!bookDetail || !prefsReady || !manifest || !chapter);

  const isDark = READER_THEMES[theme].isDark;
  const typographyStyle = {
    '--r-font-size': `${prefs.font_size}px`, '--r-lh': String(prefs.line_height),
    '--r-max-w': MARGIN_MAX_WIDTH[margin], '--r-tr-scale': String(prefs.tr_scale), '--r-tr-opacity': String(prefs.tr_opacity),
  } as CSSProperties;
  const cachedHrefSet = useMemo(() => new Set((bookDetail?.cached_spine_hrefs ?? []).map(normalizeRelHref)), [bookDetail?.cached_spine_hrefs]);
  const spineItems = manifest?.spine ?? [];
  const isParallel = layout === 'parallel';

  const secIdx = (currentLocator?.sectionIndex ?? chapter?.section_index ?? 0) + 1;
  const secTotal = currentLocator?.sectionCount ?? chapter?.section_count ?? Math.max(1, spineItems.length);
  const prevChapterItem = secIdx > 1 ? spineItems[secIdx - 2] ?? null : null;
  const nextChapterItem = secIdx < spineItems.length ? spineItems[secIdx] ?? null : null;
  const chapterPct = Math.max(0, Math.min(100, (currentLocator?.progression ?? 0) * 100));
  const totalPct = Math.round((currentLocator?.totalProgression ?? 0) * 100);
  const printPageLabel = currentLocator?.printPage ? (currentLocator.printPageTotal ? `p.${currentLocator.printPage}/${currentLocator.printPageTotal}` : `p.${currentLocator.printPage}`) : null;

  const goAdminBooks = () => {
    setActiveDrawer(null);
    navigate({ to: '/admin', search: { tab: 'books' } });
  };
  const sheetDrawerOpen = activeDrawer === 'toc' || activeDrawer === 'highlights' || activeDrawer === 'glossary';
  const mobileChromeVisible = !isMobile || chromeVisible || Boolean(activeDrawer) || bookLoading || Boolean(bookError);
  const showMobileBottomBar = isMobile && chromeVisible && !activeDrawer && !overlay && !bookLoading && !bookError;
  const floatingBottomCls = isMobile
    ? showMobileBottomBar ? 'bottom-[calc(env(safe-area-inset-bottom)+104px)]' : 'bottom-[calc(env(safe-area-inset-bottom)+34px)]'
    : 'bottom-5';

  return (
    <div
      data-reader-theme={theme}
      data-reader-font={font}
      className="lecto-reader-shell relative flex h-full w-full flex-col overflow-hidden bg-[var(--r-canvas)] text-[var(--r-ink)] transition-colors duration-250 select-none"
      onClick={() => { if (activeDrawer === 'console') setActiveDrawer(null); }}
    >
      <div className="lecto-paper-grain pointer-events-none fixed inset-0 z-10" style={{ opacity: isDark ? 0.035 : 0.04, mixBlendMode: isDark ? 'soft-light' : 'multiply' }} />
      <div
        className="pointer-events-none fixed inset-0 z-10 transition-opacity duration-500"
        style={{
          background: isDark
            ? 'radial-gradient(ellipse 64% 58% at 48% 36%, rgba(217, 155, 82, 0.065) 0%, rgba(24, 23, 20, 0.25) 52%, rgba(5, 5, 4, 0.72) 100%)'
            : 'radial-gradient(ellipse 68% 60% at 48% 38%, rgba(255, 254, 250, 0.55) 0%, rgba(235, 230, 218, 0.22) 100%)',
        }}
      />

      {/* Unified Responsive Header */}
      <header
        onClick={(e) => e.stopPropagation()}
        className={`font-r-mono fixed inset-x-0 top-0 z-40 shrink-0 border-b border-[var(--r-hairline)] bg-[color-mix(in_srgb,var(--r-canvas)_90%,transparent)] pt-[env(safe-area-inset-top)] backdrop-blur-md transition-transform duration-200 md:static md:pt-0 ${
          mobileChromeVisible ? 'translate-y-0' : 'pointer-events-none -translate-y-full md:pointer-events-auto md:translate-y-0'
        }`}
      >
        <div className="flex h-12 items-center justify-between gap-1.5 px-2 md:gap-2 md:px-6">
          <div className="flex min-w-0 flex-1 items-center gap-1.5 md:flex-none md:gap-3">
            <button type="button" onClick={() => navigate({ to: '/' })} aria-label="返回书库" title="返回书库" className="inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-md text-[var(--r-muted)] transition hover:text-[var(--r-ink)] active:bg-[var(--r-subtle)] md:h-auto md:w-auto md:gap-1.5 md:rounded-none md:text-[11px] md:tracking-[0.08em]">
              <ArrowLeft className="h-4 w-4 md:h-3.5 md:w-3.5" /><span className="hidden md:inline">书库</span>
            </button>
            <span className="hidden h-3.5 w-px shrink-0 bg-[var(--r-hairline-strong)] md:block" />
            <span className="shrink-0 text-[11px] tabular-nums text-[var(--r-muted)]" title={currentLocator?.chapterTitle || bookDetail?.title}>
              {String(secIdx).padStart(2, '0')}/{String(secTotal).padStart(2, '0')}
            </span>
            <span className="font-r-tr min-w-0 flex-1 truncate text-[12px] text-[var(--r-tr)] md:hidden">
              {currentLocator?.chapterTitle || bookDetail?.title || ''}
            </span>
            {bilingualMode === 'dual' && (
              <button type="button" title="薄雾显译 (V)：中文默认柔和雾化，悬停段落或轻触译文瞬间清晰" onClick={() => updatePref('veil', !prefs.veil)} className={toolCls(prefs.veil, 'hidden !py-0.5 text-[10.5px] md:inline-flex')}>
                <span className={`h-1.5 w-1.5 rounded-full ${prefs.veil ? 'bg-[var(--r-accent)] shadow-[0_0_8px_var(--r-accent)]' : 'bg-[var(--r-muted)] opacity-40'}`} />薄雾显译
              </button>
            )}
            <button type="button" title="段落聚光 (F)：悬停阅读时柔和压暗其余段落" onClick={() => updatePref('spotlight', !prefs.spotlight)} className={toolCls(prefs.spotlight, 'hidden !py-0.5 text-[10.5px] md:inline-flex')}>
              <span className={`h-1.5 w-1.5 rounded-full ${prefs.spotlight ? 'bg-[var(--r-accent)] shadow-[0_0_8px_var(--r-accent)]' : 'bg-[var(--r-muted)] opacity-40'}`} />聚光
            </button>
          </div>

          <div className="flex shrink-0 items-center gap-1 md:gap-1.5">
            <ModeTabs mode={bilingualMode} onSelect={handleSetMode} className="hidden shrink-0 md:inline-flex" btnClassName="px-2.5 py-1 text-[11px]" />
            {bilingualMode === 'dual' && (
              <button type="button" title={isParallel ? '切换单栏逐段' : '切换桌面左右对照'} onClick={() => updatePref('layout', isParallel ? 'scroll' : 'parallel')} className={toolCls(isParallel, 'hidden lg:inline-flex')}>
                {isParallel ? '双栏' : '单栏'}
              </button>
            )}
            <button type="button" title="目录 (C)" onClick={() => toggleDrawer('toc')} className={toolCls(activeDrawer === 'toc', 'hidden md:inline-flex')}>目录</button>
            <button type="button" title="划线与笔记 (N)" onClick={() => toggleDrawer('highlights')} className={toolCls(activeDrawer === 'highlights', 'hidden md:inline-flex')}>
              <span>笔记</span>{highlights.length > 0 && <span className="opacity-70">{highlights.length}</span>}
            </button>
            <button type="button" title="本书术语表 (G)" onClick={() => toggleDrawer('glossary')} className={toolCls(activeDrawer === 'glossary', 'hidden md:inline-flex')}>
              <span>术语</span>{glossaryDirty ? <span className="h-1.5 w-1.5 rounded-full bg-[var(--r-accent)]" /> : glossary.length > 0 ? <span className="opacity-70">{glossary.length}</span> : null}
            </button>
            <button type="button" aria-label="目录与术语" onClick={() => toggleDrawer('toc')} className={iconCls(activeDrawer === 'toc' || activeDrawer === 'glossary', 'md:hidden')}><List className="h-4 w-4" /></button>
            <button type="button" aria-label="划线与笔记" onClick={() => toggleDrawer('highlights')} className={iconCls(activeDrawer === 'highlights', 'relative md:hidden')}>
              <StickyNote className="h-4 w-4" />{highlights.length > 0 && <span className="absolute right-1.5 top-1.5 h-1.5 w-1.5 rounded-full bg-[var(--r-accent)]" />}
            </button>
            <button type="button" aria-label={isDark ? '切换日光纸面' : '切换暗房墨夜'} title={isDark ? '切换日光纸面' : '切换暗房墨夜'} onClick={() => updatePref('theme', isDark ? 'paper' : 'night')} className={iconCls(false)}>
              {isDark ? <Sun className="h-4 w-4 md:h-3.5 md:w-3.5" /> : <Moon className="h-4 w-4 md:h-3.5 md:w-3.5" />}
            </button>
            <button type="button" aria-label="调光与排版" title="调光与排版 (A)" onClick={(e) => { e.stopPropagation(); toggleDrawer('console'); }} className={iconCls(activeDrawer === 'console', 'md:w-auto md:px-2.5 md:text-[11px]')}>
              <SlidersHorizontal className="h-4 w-4 md:hidden" /><span className="hidden md:inline">调光</span>
            </button>
          </div>
        </div>
      </header>

      {/* Main Reading Canvas */}
      <main className="relative z-15 flex-1 overflow-hidden">
        <div
          className="lecto-reader-root"
          data-mode={bilingualMode} data-layout={layout} data-margin={margin}
          data-veil={prefs.veil ? '1' : '0'} data-spotlight={prefs.spotlight ? '1' : '0'} data-show-notes={prefs.show_inline_notes ? '1' : '0'}
          style={typographyStyle}
        >
          <div
            ref={scrollerRef}
            className="lecto-reader-scroller"
            onScroll={handleScroll}
            onPointerDown={(e) => {
              domRef.current.pointerDown = { x: e.clientX, y: e.clientY };
              domRef.current.pointerType = e.pointerType || 'mouse';
            }}
            onPointerUp={(e) => scheduleSelectionCheck(e.pointerType === 'touch' ? 240 : 60)}
            onClick={handleCanvasClick}
          >
            <div className="lecto-reader-stage">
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
                    {currentLocator?.chapterTotalCount ? <span>{currentLocator.chapterTotalCount.toLocaleString()} {currentLocator.chapterCountUnit}</span> : null}
                    {currentLocator?.chapterMinutesLeft != null && currentLocator.chapterMinutesLeft > 0 && <span>约剩 {currentLocator.chapterMinutesLeft}m</span>}
                  </div>
                </div>
              </div>

              <ChapterArticle articleRef={articleRef} html={chapter?.html ?? ''} />

              <div className="mt-14 border-t border-[var(--r-hairline-strong)] pt-6 select-none md:mt-20 md:pt-8">
                <div className="flex flex-col items-stretch justify-between gap-4 sm:flex-row sm:flex-wrap sm:items-end sm:gap-6">
                  {prevChapterItem ? (
                    <button type="button" onClick={(e) => { e.stopPropagation(); prevChapter(false); }} className="font-r-mono max-w-full truncate py-2 text-left text-[11px] tracking-[0.08em] text-[var(--r-muted)] uppercase transition hover:text-[var(--r-ink)] sm:max-w-[46%] sm:py-0">
                      ← PREV / {prevChapterItem.title}
                    </button>
                  ) : <span className="hidden sm:inline" />}
                  {nextChapterItem ? (
                    <button type="button" onClick={(e) => { e.stopPropagation(); nextChapter(); }} className="group w-full border border-[var(--r-hairline-strong)] bg-[var(--r-surface)] px-4 py-3.5 text-left transition hover:border-[var(--r-accent)] sm:w-auto sm:max-w-full sm:px-5">
                      <div className="font-r-mono flex items-center justify-between gap-6 text-[10px] tracking-[0.16em] text-[var(--r-accent)] uppercase">
                        <span>NEXT SEQUENCE · {String(secIdx + 1).padStart(2, '0')}</span>
                        <ArrowRight className="h-3.5 w-3.5 transition-transform group-hover:translate-x-1" />
                      </div>
                      <div className="font-r-display mt-1.5 max-w-full truncate text-[17px] text-[var(--r-ink)] sm:max-w-[360px] sm:text-[19px]">{nextChapterItem.title}</div>
                    </button>
                  ) : <span className="font-r-mono text-[11px] tracking-[0.16em] text-[var(--r-muted)] uppercase">END OF BOOK</span>}
                </div>
              </div>
            </div>
          </div>
        </div>

        {bookLoading && (
          <div className="font-r-mono absolute inset-0 z-25 flex flex-col items-center justify-center gap-3 bg-[var(--r-canvas)]">
            <div className="h-5 w-5 animate-spin rounded-full border-2 border-[var(--r-accent)] border-t-transparent" />
            <div className="text-[11px] tracking-[0.16em] text-[var(--r-muted)] uppercase">LOADING · {bookDetail?.title || 'EPUB'}</div>
          </div>
        )}
        {bookError && (
          <div className="absolute inset-0 z-25 flex items-center justify-center bg-[var(--r-canvas)] p-6">
            <div className="max-w-md border border-[var(--r-hairline-strong)] bg-[var(--r-surface)] p-6 text-center shadow-lg">
              <div className="font-r-display text-[17px] font-medium">无法渲染电子书</div>
              <p className="mt-2 text-[13px] text-[var(--r-tr)]">{bookError}</p>
              <button type="button" onClick={() => navigate({ to: '/' })} className="mt-4 bg-[var(--r-accent)] px-4 py-1.5 text-[12px] font-medium text-[var(--r-accent-contrast)]">返回书库</button>
            </div>
          </div>
        )}
      </main>

      {!isMobile && !bookLoading && !bookError && (
        <VernierScaleRuler chapterPct={chapterPct} totalPct={totalPct} isDark={isDark} marks={highlightMarks} onScrub={scrollToRatio} onJumpHighlight={jumpToHighlight} />
      )}

      {isMobile && !bookLoading && !bookError && (
        <>
          <MobileReaderBottomBar
            visible={showMobileBottomBar} chapterPct={chapterPct} totalPct={totalPct} bilingualMode={bilingualMode} veil={prefs.veil}
            hasPrev={Boolean(prevChapterItem)} hasNext={Boolean(nextChapterItem)} marks={highlightMarks}
            onPrevChapter={() => prevChapter(false)} onNextChapter={nextChapter} onScrubStart={recordUndoSnapshot}
            onScrub={scrollToRatio} onSetMode={handleSetMode} onToggleVeil={() => updatePref('veil', !prefs.veil)}
          />
          {!showMobileBottomBar && !activeDrawer && !overlay && (
            <button
              type="button" aria-label="显示阅读工具栏"
              onClick={(e) => {
                e.stopPropagation();
                domRef.current.downScroll = 0;
                setChromeVisible(true);
              }}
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

      {cacheNotice && !(isMobile && (overlay || activeDrawer === 'console' || previousJumpLocator)) && (
        <ChapterCacheNoticePill
          cacheStatus={cacheNotice} activeJob={bookDetail?.active_translation_job ?? null}
          isAdmin={isAdmin} bottomClass={floatingBottomCls}
          onDismiss={() => setDismissedNoticeHref(currentSpineHref)} onGoAdminBooks={goAdminBooks}
        />
      )}

      {previousJumpLocator && (
        <div className={`font-r-mono fixed ${floatingBottomCls} left-3 z-45 flex items-center gap-3 border border-[var(--r-hairline-strong)] bg-[var(--r-elevated)] px-3.5 py-2 text-[11.5px] shadow-xl backdrop-blur-xl sm:left-5`}>
          <span className="text-[var(--r-muted)]">已跳转位置</span>
          <button type="button" onClick={handleUndoJump} className="inline-flex items-center gap-1 font-medium text-[var(--r-accent)] hover:underline">
            <RotateCcw className="h-3 w-3" /> 返回上一处
          </button>
        </div>
      )}

      {overlay?.kind === 'footnote' && <FootnoteHudCard footnote={overlay.data} isMobile={isMobile} onClose={() => setOverlay(null)} />}

      {overlay?.kind === 'lightbox' && (
        <div className="fixed inset-0 z-80 flex flex-col items-center justify-center bg-black/88 p-4 backdrop-blur-xs" onClick={() => setOverlay(null)}>
          <button type="button" aria-label="关闭大图" onClick={() => setOverlay(null)} className="absolute top-[max(1rem,env(safe-area-inset-top))] right-[max(1rem,env(safe-area-inset-right))] inline-flex h-10 w-10 items-center justify-center border border-white/20 bg-black/40 text-white hover:bg-white/15">
            <X className="h-5 w-5" />
          </button>
          <img src={overlay.data.src} alt={overlay.data.alt} onClick={(e) => e.stopPropagation()} className="max-h-[82dvh] max-w-[94vw] object-contain shadow-2xl" />
          {overlay.data.alt && <div className="mt-3 max-w-2xl pb-[env(safe-area-inset-bottom)] text-center text-[13px] text-white/80">{overlay.data.alt}</div>}
        </div>
      )}

      {selection && (
        <SelectionHudOverlay
          key={`${selection.spineHref}|${selection.anchor}`}
          bookId={bookId} selection={selection} isMobile={isMobile} isAdmin={isAdmin}
          onApplyColor={(c, note) => void saveSelectionHighlight({ color: c, note })}
          onSaveNote={(note) => void saveSelectionHighlight({ note, closeAfter: true, toast: '已保存划线笔记' })}
          onDeleteHighlight={(id) => deleteHighlightMut.mutate(id)}
          onGlossaryAdded={() => setGlossaryDirty(true)}
          onGoAiSettings={() => { closeSelection(); navigate({ to: '/admin', search: { tab: 'ai' } }); }}
          onClose={closeSelection}
        />
      )}

      {activeDrawer === 'console' && (
        <OpticalConsolePopover prefs={prefs} isDark={isDark} onUpdatePref={updatePref} onClose={() => setActiveDrawer(null)} />
      )}

      {sheetDrawerOpen && (
        <div className="fixed inset-0 z-55 flex items-end justify-end bg-black/32 backdrop-blur-[1px] md:items-stretch" onClick={() => setActiveDrawer(null)}>
          <aside aria-label="阅读器索引与笔记抽屉" onClick={(e) => e.stopPropagation()} className="flex h-[82dvh] w-full flex-col rounded-t-2xl border-t border-[var(--r-hairline-strong)] bg-[var(--r-surface)] pb-[env(safe-area-inset-bottom)] text-[var(--r-ink)] shadow-2xl md:h-full md:w-[392px] md:max-w-[94vw] md:rounded-none md:border-t-0 md:border-l md:pb-0">
            <div className="flex justify-center pt-2 pb-0.5 md:hidden"><span className="h-1 w-9 rounded-full bg-[var(--r-hairline-strong)]" /></div>
            <div className="font-r-mono flex h-11 shrink-0 items-center justify-between gap-2 border-b border-[var(--r-hairline)] px-4 text-[11px] tracking-[0.12em] uppercase md:h-12 md:px-5">
              <div className="no-scrollbar flex items-center gap-3.5 overflow-x-auto md:gap-4">
                {([['toc', '目录'], ['highlights', `笔记 (${highlights.length})`], ['glossary', `术语 (${glossary.length})`]] as const).map(([id, label]) => (
                  <button key={id} type="button" onClick={() => setActiveDrawer(id)} className={`relative shrink-0 whitespace-nowrap py-2 transition md:py-1 ${activeDrawer === id ? 'font-semibold text-[var(--r-accent)]' : 'text-[var(--r-muted)] hover:text-[var(--r-ink)]'}`}>
                    {label}{activeDrawer === id && <span className="absolute inset-x-0 bottom-0 h-[1.5px] bg-[var(--r-accent)] md:-bottom-[11px]" />}
                  </button>
                ))}
              </div>
              <button type="button" aria-label="关闭抽屉" onClick={() => setActiveDrawer(null)} className="-mr-2 inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-md text-[var(--r-muted)] hover:text-[var(--r-ink)]"><X className="h-4 w-4" /></button>
            </div>
            <div className="flex-1 overflow-y-auto px-4 py-4 select-text md:px-5">
              {activeDrawer === 'toc' && (
                <ReaderTocTree items={manifest?.toc ?? []} currentHref={currentSpineHref} cachedSet={cachedHrefSet} searchable onSelect={(href) => { recordUndoSnapshot(); navigateTo(href); setActiveDrawer(null); }} />
              )}
              {activeDrawer === 'highlights' && (
                <HighlightsList
                  variant="reader" highlights={highlights}
                  onJump={(hl) => { jumpToHighlight(hl); if (isMobile) setActiveDrawer(null); }}
                  onUpdate={(id, patch) => updateHighlightMut.mutateAsync({ id, patch })}
                  onDelete={(id) => deleteHighlightMut.mutate(id)} onExport={() => setExportModalOpen(true)}
                />
              )}
              {activeDrawer === 'glossary' && (
                <div className="space-y-3">
                  {glossaryDirty && (
                    <div className="flex items-center justify-between gap-2 border border-[var(--r-accent)]/40 bg-[var(--r-accent-soft)] px-3 py-2 text-[12px] text-[var(--r-accent)]">
                      <span>术语已更新，重新翻译后生效</span>
                      {isAdmin && <button type="button" onClick={goAdminBooks} className="inline-flex shrink-0 items-center gap-1 bg-[var(--r-accent)] px-2.5 py-1 text-[11px] font-medium text-[var(--r-accent-contrast)]">后台 <ArrowRight className="h-3 w-3" /></button>}
                    </div>
                  )}
                  <p className="text-[12px] leading-relaxed text-[var(--r-muted)]">本书术语表：仅按需注入命中词条以统一全书译名。{isAdmin ? '修改后作用于后续翻译批次。' : '仅管理员可修改。'}</p>
                  <GlossaryEditor bookId={bookId} compact readOnly={!isAdmin} onChanged={isAdmin ? () => setGlossaryDirty(true) : undefined} />
                </div>
              )}
            </div>
          </aside>
        </div>
      )}

      <MarkdownExportModal bookId={bookId} bookTitle={bookDetail?.title || 'lecto-notes'} open={exportModalOpen} onClose={() => setExportModalOpen(false)} />
    </div>
  );
}

// ============================================================================
// Vernier Scale Ruler (Desktop) & Mobile Bottom Bar
// ============================================================================

function VernierScaleRuler({ chapterPct, totalPct, isDark, marks, onScrub, onJumpHighlight }: {
  chapterPct: number; totalPct: number; isDark: boolean;
  marks: Array<{ highlight: HighlightDto; ratio: number }>; onScrub: (r: number) => void; onJumpHighlight: (hl: HighlightDto) => void;
}) {
  const rulerRef = useRef<HTMLDivElement | null>(null);
  const [dragging, setDragging] = useState(false);
  const [hovered, setHovered] = useState<{ hl: HighlightDto; topPct: number } | null>(null);
  const scrubAt = (y: number) => {
    const r = rulerRef.current?.getBoundingClientRect();
    if (r) onScrub(Math.max(0, Math.min(1, (y - r.top) / Math.max(1, r.height))));
  };

  return (
    <aside aria-label="本章游标刻度尺与划线时间轴" className="font-r-mono fixed top-20 right-5 bottom-16 z-30 flex w-14 flex-col items-end justify-between select-none">
      <span className="text-[9.5px] tracking-widest text-[var(--r-muted)]">00%</span>
      <div
        ref={rulerRef} title="点击或拖动刻度尺快速定位本章位置" className="relative my-3 w-full flex-1 cursor-ns-resize touch-none"
        onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); setDragging(true); scrubAt(e.clientY); }}
        onPointerMove={(e) => { if (dragging) scrubAt(e.clientY); }}
        onPointerUp={(e) => { if (dragging) { setDragging(false); e.currentTarget.releasePointerCapture(e.pointerId); } }}
        onPointerCancel={() => setDragging(false)}
      >
        {VERNIER_TICKS.map((tick) => (
          <span key={tick} className="pointer-events-none absolute right-0 block -translate-y-1/2" style={{
            top: `${(tick / (VERNIER_TICKS.length - 1)) * 100}%`, height: '1px',
            width: tick % 10 === 0 ? '14px' : tick % 5 === 0 ? '9px' : '4px',
            backgroundColor: tick % 10 === 0 ? 'var(--r-hairline-strong)' : 'var(--r-hairline)',
          }} />
        ))}
        {marks.map(({ highlight: hl, ratio }) => {
          const topPct = Math.max(0, Math.min(100, ratio * 100));
          const dotColor = HIGHLIGHT_COLORS[hl.color].bar;
          return (
            <button
              key={hl.id} type="button" aria-label={`跳至划线：${hl.quoted_text.slice(0, 24)}`}
              onPointerDown={(e) => e.stopPropagation()} onMouseEnter={() => setHovered({ hl, topPct })} onMouseLeave={() => setHovered(null)}
              onClick={(e) => { e.stopPropagation(); onJumpHighlight(hl); }}
              style={{ top: `${topPct}%`, backgroundColor: dotColor, boxShadow: isDark ? `0 0 8px ${dotColor}` : '0 0 0 2px var(--r-canvas)' }}
              className="absolute right-[19px] h-2.5 w-2.5 -translate-y-1/2 rounded-full transition-transform hover:scale-135"
            />
          );
        })}
        <div className="pointer-events-none absolute right-0 flex -translate-y-1/2 items-center gap-1.5" style={{ top: `${Math.max(0, Math.min(100, chapterPct))}%`, transition: dragging ? 'none' : 'top 80ms linear' }}>
          <span className="bg-[var(--r-canvas)] px-1 text-[9.5px] font-medium tabular-nums text-[var(--r-accent)]">{Math.round(chapterPct).toString().padStart(2, '0')}</span>
          <span className="block h-[2px] w-5 bg-[var(--r-accent)]" />
        </div>
      </div>
      <div className="flex flex-col items-end gap-1">
        <span className="text-[9.5px] tracking-widest text-[var(--r-muted)]">100%</span>
        <span className="text-[9px] tabular-nums tracking-wider text-[var(--r-muted)] opacity-65">全书 {totalPct}%</span>
      </div>
      {hovered && (
        <div className="pointer-events-none fixed right-22 z-50 w-[264px] -translate-y-1/2 border border-[var(--r-hairline-strong)] border-l-2 bg-[var(--r-elevated)] p-3.5 text-left shadow-2xl backdrop-blur-xl" style={{ top: `calc(80px + (100vh - 144px) * ${(hovered.topPct / 100).toFixed(3)})`, borderLeftColor: HIGHLIGHT_COLORS[hovered.hl.color].bar }}>
          <div className="mb-1 text-[9.5px] tracking-[0.14em] text-[var(--r-accent)] uppercase">HIGHLIGHT MARKER</div>
          <div className="font-r-orig line-clamp-3 text-[12.5px] italic leading-relaxed text-[var(--r-ink)]">“{hovered.hl.quoted_text}”</div>
          {hovered.hl.note && <div className="font-r-tr mt-2 line-clamp-2 text-[11.5px] text-[var(--r-tr)]">{hovered.hl.note}</div>}
        </div>
      )}
    </aside>
  );
}

function MobileReaderBottomBar({ visible, chapterPct, totalPct, bilingualMode, veil, hasPrev, hasNext, marks, onPrevChapter, onNextChapter, onScrubStart, onScrub, onSetMode, onToggleVeil }: {
  visible: boolean; chapterPct: number; totalPct: number; bilingualMode: BilingualMode; veil: boolean; hasPrev: boolean; hasNext: boolean;
  marks: Array<{ highlight: HighlightDto; ratio: number }>; onPrevChapter: () => void; onNextChapter: () => void;
  onScrubStart: () => void; onScrub: (r: number) => void; onSetMode: (m: BilingualMode) => void; onToggleVeil: () => void;
}) {
  const clamped = Math.max(0, Math.min(100, chapterPct));
  return (
    <div onClick={(e) => e.stopPropagation()} aria-label="阅读进度与双语模式栏" className={`fixed inset-x-0 bottom-0 z-40 border-t border-[var(--r-hairline)] bg-[color-mix(in_srgb,var(--r-canvas)_94%,transparent)] pb-[env(safe-area-inset-bottom)] backdrop-blur-md transition-transform duration-200 ${visible ? 'translate-y-0' : 'pointer-events-none translate-y-full'}`}>
      <div className="flex items-center gap-1.5 px-2 pt-1.5">
        <button type="button" disabled={!hasPrev} aria-label="上一章" onClick={onPrevChapter} className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-[var(--r-muted)] active:bg-[var(--r-subtle)] disabled:opacity-30"><ChevronLeft className="h-4 w-4" /></button>
        <div className="relative flex h-8 flex-1 items-center">
          <div className="relative h-[2px] w-full bg-[var(--r-hairline-strong)]">
            <div className="h-full bg-[var(--r-accent)]" style={{ width: `${clamped}%` }} />
            {marks.map(({ highlight: hl, ratio }) => (
              <span key={hl.id} className="pointer-events-none absolute top-1/2 h-1.5 w-1.5 -translate-x-1/2 -translate-y-1/2 rounded-full" style={{ left: `${Math.max(0, Math.min(100, ratio * 100))}%`, backgroundColor: HIGHLIGHT_COLORS[hl.color].bar }} />
            ))}
          </div>
          <div className="pointer-events-none absolute top-1/2 h-3.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-[2px] border border-[var(--r-accent)] bg-[var(--r-surface)] shadow-xs" style={{ left: `${clamped}%` }} />
          <input type="range" aria-label="本章阅读进度" min={0} max={1000} step={1} value={Math.round(clamped * 10)} onPointerDown={onScrubStart} onChange={(e) => onScrub(Number(e.target.value) / 1000)} className="absolute inset-0 h-full w-full cursor-pointer opacity-0" />
        </div>
        <button type="button" disabled={!hasNext} aria-label="下一章" onClick={onNextChapter} className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-[var(--r-muted)] active:bg-[var(--r-subtle)] disabled:opacity-30"><ChevronRight className="h-4 w-4" /></button>
      </div>
      <div className="flex items-center justify-between gap-2 px-3 pb-2.5 pt-1">
        <div className="flex min-w-0 flex-1 items-center gap-1.5">
          <ModeTabs mode={bilingualMode} onSelect={onSetMode} className="inline-flex max-w-[186px] flex-1" btnClassName="h-8 flex-1 px-2 text-[11.5px]" />
          {bilingualMode === 'dual' && (
            <button type="button" onClick={onToggleVeil} aria-pressed={veil} title="薄雾显译：轻触译文即可清晰" className={`inline-flex h-8 shrink-0 items-center gap-1 whitespace-nowrap border px-2.5 text-[11px] transition ${veil ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] font-medium text-[var(--r-accent)]' : 'border-[var(--r-hairline)] text-[var(--r-muted)]'}`}>
              <span className={`h-1.5 w-1.5 rounded-full ${veil ? 'bg-[var(--r-accent)]' : 'bg-[var(--r-muted)] opacity-40'}`} />薄雾
            </button>
          )}
        </div>
        <span className="font-r-mono shrink-0 text-[10.5px] tabular-nums text-[var(--r-muted)]">{Math.round(clamped)}%<span className="hidden min-[380px]:inline"> · 全书 {totalPct}%</span></span>
      </div>
    </div>
  );
}

// ============================================================================
// Optical Console Popover & Native SliderRow
// ============================================================================

function SliderRow({ label, display, ariaLabel, value, min, max, step, onChange }: {
  label: string; display: string; ariaLabel: string; value: number; min: number; max: number; step: number; onChange: (v: number) => void;
}) {
  const pct = max > min ? Math.max(0, Math.min(100, ((value - min) / (max - min)) * 100)) : 0;
  return (
    <div>
      <div className="font-r-mono flex justify-between text-[11px]"><span className="text-[var(--r-muted)]">{label}</span><span className="text-[var(--r-accent)]">{display}</span></div>
      <input type="range" aria-label={ariaLabel} min={min} max={max} step={step} value={value} style={{ '--pct': `${pct}%` } as CSSProperties} onChange={(e) => onChange(Number(e.target.value))} className="lecto-range block" />
    </div>
  );
}

function OpticalConsolePopover({ prefs, isDark, onUpdatePref, onClose }: {
  prefs: ReaderPrefs; isDark: boolean; onUpdatePref: <K extends keyof ReaderPrefs>(key: K, value: ReaderPrefs[K]) => void; onClose: () => void;
}) {
  return (
    <div className="fixed inset-0 z-55 flex items-end bg-black/32 backdrop-blur-[1px] md:items-start md:justify-end md:bg-transparent md:pt-13 md:pr-6 md:backdrop-blur-none" onClick={onClose}>
      <div onClick={(e) => e.stopPropagation()} className="font-r-tr max-h-[82dvh] w-full overflow-y-auto rounded-t-2xl border-t border-[var(--r-hairline-strong)] bg-[var(--r-elevated)] px-4 pt-2 pb-[calc(env(safe-area-inset-bottom)+16px)] text-[var(--r-ink)] shadow-[0_28px_72px_-16px_rgba(0,0,0,0.34)] backdrop-blur-xl md:max-h-none md:w-[316px] md:rounded-none md:border md:p-4">
        <div className="mb-2 flex justify-center md:hidden"><span className="h-1 w-9 rounded-full bg-[var(--r-hairline-strong)]" /></div>
        <div className="font-r-mono mb-3 flex items-center justify-between border-b border-[var(--r-hairline)] pb-2 text-[10px] tracking-[0.14em] text-[var(--r-muted)] uppercase">
          <span>OPTICAL CONSOLE</span>
          <div className="flex items-center gap-2">
            <span className="text-[var(--r-accent)]">{isDark ? 'DARKROOM' : 'DAYLIGHT'}</span>
            <button type="button" aria-label="关闭排版面板" onClick={onClose} className="-mr-1.5 inline-flex h-7 w-7 items-center justify-center rounded-md text-[var(--r-muted)] md:hidden"><X className="h-4 w-4" /></button>
          </div>
        </div>
        <div className="mb-3.5 grid grid-cols-4 gap-1.5">
          {READER_THEME_LIST.map((t) => (
            <button key={t.id} type="button" onClick={() => onUpdatePref('theme', t.id)} className="flex flex-col items-center border py-2 text-[10.5px] transition" style={{ backgroundColor: t.bg, color: t.ink, borderColor: prefs.theme === t.id ? 'var(--r-accent)' : t.hairlineStrong }}>
              <span className="mb-1 h-1.5 w-1.5 rounded-full" style={{ backgroundColor: prefs.theme === t.id ? 'var(--r-accent)' : t.muted }} />{t.label}
            </button>
          ))}
        </div>
        <div className="mb-3.5 grid grid-cols-3 gap-1">
          {(['serif', 'sans', 'kai'] as const).map((fid) => (
            <button key={fid} type="button" onClick={() => onUpdatePref('font', fid)} className={`border py-2 text-[12px] transition md:py-1.5 md:text-[11.5px] ${prefs.font === fid ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] text-[var(--r-accent)]' : 'border-[var(--r-hairline)] text-[var(--r-muted)] hover:text-[var(--r-ink)]'}`}>
              {READER_FONT_PAIRS[fid].label}
            </button>
          ))}
        </div>
        <div className="space-y-2 border-t border-[var(--r-hairline)] pt-3">
          <SliderRow label="SIZE" display={`${prefs.font_size}PX`} ariaLabel="字号" value={prefs.font_size} min={14} max={28} step={1} onChange={(v) => onUpdatePref('font_size', v)} />
          <SliderRow label="LEADING" display={prefs.line_height.toFixed(2)} ariaLabel="行距" value={prefs.line_height} min={1.4} max={2.2} step={0.05} onChange={(v) => onUpdatePref('line_height', v)} />
          <div className="font-r-mono flex items-center justify-between pt-0.5 text-[11px]">
            <span className="text-[var(--r-muted)]">MEASURE</span>
            <div className="inline-flex border border-[var(--r-hairline)]">
              {([['wide', '窄'], ['medium', '中'], ['narrow', '宽']] as const).map(([id, label], i) => (
                <button key={id} type="button" onClick={() => onUpdatePref('margin', id)} className={`px-3.5 py-1.5 transition md:px-2.5 md:py-0.5 ${i > 0 ? 'border-l border-[var(--r-hairline)]' : ''} ${prefs.margin === id ? 'bg-[var(--r-accent)] text-[var(--r-accent-contrast)]' : 'text-[var(--r-muted)] hover:text-[var(--r-ink)]'}`}>{label}</button>
              ))}
            </div>
          </div>
        </div>
        <div className="mt-3 space-y-2 border-t border-[var(--r-hairline)] pt-3">
          <SliderRow label="TR SCALE" display={`${Math.round(prefs.tr_scale * 100)}%`} ariaLabel="译文比例" value={prefs.tr_scale} min={0.8} max={1.0} step={0.01} onChange={(v) => onUpdatePref('tr_scale', v)} />
          <SliderRow label="TR OPACITY" display={`${Math.round(prefs.tr_opacity * 100)}%`} ariaLabel="译文对比度" value={prefs.tr_opacity} min={0.55} max={1.0} step={0.02} onChange={(v) => onUpdatePref('tr_opacity', v)} />
          <label className="flex cursor-pointer items-center justify-between gap-3 pt-1.5 text-[12.5px] md:pt-1 md:text-[12px]">
            <span className="text-[var(--r-tr)]">在正文段落下方直接显示笔记</span>
            <input type="checkbox" checked={prefs.show_inline_notes} onChange={(e) => onUpdatePref('show_inline_notes', e.target.checked)} className="h-4 w-4 shrink-0 accent-[var(--r-accent)] md:h-3.5 md:w-3.5" />
          </label>
        </div>
      </div>
    </div>
  );
}

// ============================================================================
// Selection HUD, Footnote Card & Cache Notice Pill
// ============================================================================

const hudInputCls = 'w-full border border-[var(--r-hairline-strong)] bg-[var(--r-canvas)] px-2.5 py-2 text-base text-[var(--r-ink)] outline-none focus:border-[var(--r-accent)] md:py-1.5 md:text-[13px]';

function SelectionHudOverlay({ bookId, selection, isMobile, isAdmin, onApplyColor, onSaveNote, onDeleteHighlight, onGlossaryAdded, onGoAiSettings, onClose }: {
  bookId: string; selection: SelectionState; isMobile: boolean; isAdmin: boolean;
  onApplyColor: (c: HighlightColor, noteDraft?: string) => void; onSaveNote: (note: string) => void;
  onDeleteHighlight: (id: string) => void; onGlossaryAdded: () => void; onGoAiSettings: () => void; onClose: () => void;
}) {
  const pushToast = useUiStore((s) => s.pushToast);
  const addGlossaryMut = useToastMutation({
    mutationFn: ({ src, tgt }: { src: string; tgt: string }) => api.createGlossaryTerm(bookId, { source_term: src, target_term: tgt }),
    invalidate: [['book-glossary', bookId], ['book-detail', bookId]],
    successMessage: (_, { src, tgt }) => `已加入术语表：${src} → ${tgt}`,
    onSuccess: () => { onGlossaryAdded(); onClose(); },
  });

  const [panel, setPanel] = useState<'note' | 'ai' | 'glossary' | null>(selection.openNote ? 'note' : null);
  const [noteDraft, setNoteDraft] = useState(selection.initialNote);
  const [glossSrc, setGlossSrc] = useState(selection.quotedText.slice(0, 60));
  const [glossTgt, setGlossTgt] = useState('');
  const [ai, setAi] = useState<{ text: string; streaming: boolean; error: string | null }>({ text: '', streaming: false, error: null });
  const abortRef = useRef<AbortController | null>(null);
  useEffect(() => () => abortRef.current?.abort(), []);

  const triggerAi = async () => {
    abortRef.current?.abort();
    const ctrl = new AbortController();
    abortRef.current = ctrl;
    setPanel('ai');
    setAi({ text: '', streaming: true, error: null });
    try {
      await streamLookup(
        bookId,
        { selected_text: selection.quotedText, sentence_context: selection.sentenceContext || selection.quotedText, chapter_title: selection.chapterTitle },
        {
          onDelta: ({ text }) => { if (!ctrl.signal.aborted) setAi((s) => ({ ...s, text: s.text + text })); },
          onDone: ({ full_text }) => { if (!ctrl.signal.aborted) setAi((s) => ({ text: full_text || s.text, streaming: false, error: null })); },
          onError: ({ message }) => { if (!ctrl.signal.aborted) setAi((s) => ({ ...s, streaming: false, error: message })); },
        },
        ctrl.signal,
      );
    } catch (err) {
      if (!ctrl.signal.aborted) setAi((s) => ({ ...s, streaming: false, error: err instanceof Error ? err.message : '释义请求失败' }));
    }
  };

  const submitGlossary = () => {
    const src = glossSrc.trim();
    const tgt = glossTgt.trim();
    if (!src || !tgt) return pushToast('请填写英文原词和中文译名', 'error');
    addGlossaryMut.mutate({ src, tgt });
  };
  const copyText = (txt: string, label: string) =>
    navigator.clipboard?.writeText(txt).then(() => pushToast(label, 'success'), () => pushToast('复制失败', 'error'));

  const keyboardInset = useKeyboardInset(isMobile && (panel === 'note' || panel === 'glossary'));
  const posStyle = useMemo<CSSProperties>(() => {
    if (isMobile) return { bottom: keyboardInset, paddingBottom: keyboardInset > 0 ? 8 : 'env(safe-area-inset-bottom, 0px)' };
    return floatingCardStyle(selection.rect, panel ? 404 : 384, {
      placeBelow: selection.rect.top < 110 || (Boolean(panel) && selection.rect.top < 350),
      minTop: 58, bottomReserve: panel ? 370 : 72, gap: 12,
    });
  }, [isMobile, keyboardInset, panel, selection.rect]);

  const aiKind = selection.highlightId ? 'AI 语境释义' : selection.quotedText.split(/\s+/).length <= 4 ? '语境释词' : '长难句拆解';
  const actCls = (active: boolean) =>
    `h-9 whitespace-nowrap rounded-md border transition md:h-auto md:rounded-none md:border-0 md:bg-transparent ${
      active ? 'border-[var(--r-accent)] bg-[var(--r-accent-soft)] font-semibold text-[var(--r-accent)] md:text-[var(--r-ink)] md:underline'
        : 'border-[var(--r-hairline-strong)] bg-[var(--r-surface)] text-[var(--r-ink)] md:text-[var(--r-tr)] md:hover:text-[var(--r-ink)]'
    }`;

  return (
    <div onClick={(e) => e.stopPropagation()} style={posStyle} className="fixed inset-x-0 z-65 rounded-t-xl border-t-2 border-t-[var(--r-accent)] bg-[var(--r-elevated)] text-[var(--r-ink)] shadow-[0_28px_72px_-16px_rgba(0,0,0,0.34)] backdrop-blur-xl md:inset-x-auto md:rounded-none md:border md:border-[var(--r-hairline-strong)] md:border-t-2 md:border-t-[var(--r-accent)]">
      <div className="font-r-mono flex flex-wrap items-center justify-between gap-2 px-3 pt-2 pb-2.5 text-[12px] md:flex-nowrap md:py-2.5 md:text-[11px]">
        <div className="flex shrink-0 items-center gap-0.5 md:gap-2">
          {HIGHLIGHT_COLOR_KEYS.map((ck) => {
            const info = HIGHLIGHT_COLORS[ck];
            const active = Boolean(selection.highlightId) && selection.color === ck;
            return (
              <button key={ck} type="button" title={`高亮：${info.label}`} aria-label={`高亮：${info.label}`} onClick={() => onApplyColor(ck, noteDraft)} className="inline-flex h-9 w-9 items-center justify-center rounded-full active:bg-[var(--r-subtle)] md:h-4 md:w-4 md:transition-transform md:hover:scale-120">
                <span className="h-5 w-5 rounded-full md:h-4 md:w-4" style={{ backgroundColor: info.dot, boxShadow: active ? '0 0 0 2px var(--r-surface), 0 0 0 3.5px var(--r-ink)' : 'inset 0 0 0 1px rgba(0,0,0,0.12)' }} />
              </button>
            );
          })}
        </div>
        <div className="flex shrink-0 items-center gap-0.5 md:order-3 md:gap-2">
          {selection.highlightId && (
            <button type="button" title="删除划线" aria-label="删除划线" onClick={() => onDeleteHighlight(selection.highlightId!)} className="inline-flex h-9 w-9 items-center justify-center rounded-md text-rose-500 active:bg-rose-500/10 md:h-auto md:w-auto md:hover:opacity-80"><Trash2 className="h-4 w-4 md:h-3.5 md:w-3.5" /></button>
          )}
          <button type="button" aria-label="关闭选区操作栏" onClick={onClose} className="inline-flex h-9 w-9 items-center justify-center rounded-md text-[var(--r-muted)] active:bg-[var(--r-subtle)] md:h-auto md:w-auto md:hover:text-[var(--r-ink)]"><X className="h-4 w-4 md:h-3.5 md:w-3.5" /></button>
        </div>
        <div className={`grid w-full gap-1.5 md:order-2 md:flex md:w-auto md:shrink-0 md:items-center md:gap-2.5 ${isAdmin ? 'grid-cols-4' : 'grid-cols-3'}`}>
          <button type="button" onClick={() => void triggerAi()} className={`h-9 whitespace-nowrap rounded-md border font-semibold transition md:h-auto md:rounded-none md:border-0 md:bg-transparent md:text-[var(--r-accent)] md:hover:underline ${panel === 'ai' ? 'border-[var(--r-accent)] bg-[var(--r-accent)] text-[var(--r-accent-contrast)]' : 'border-[var(--r-accent)]/40 bg-[var(--r-accent-soft)] text-[var(--r-accent)]'}`}>AI 释义</button>
          <button type="button" onClick={() => setPanel(panel === 'note' ? null : 'note')} className={actCls(panel === 'note')}>笔记</button>
          {isAdmin && <button type="button" onClick={() => setPanel(panel === 'glossary' ? null : 'glossary')} className={actCls(panel === 'glossary')}>术语</button>}
          <button type="button" onClick={() => { copyText(selection.quotedText, '已复制选中原文'); onClose(); }} className="h-9 whitespace-nowrap rounded-md border border-[var(--r-hairline-strong)] bg-[var(--r-surface)] text-[var(--r-muted)] md:h-auto md:rounded-none md:border-0 md:bg-transparent md:hover:text-[var(--r-ink)]">复制</button>
        </div>
      </div>

      {panel === 'ai' && (
        <div className="max-h-[48dvh] overflow-y-auto border-t border-[var(--r-hairline)] p-4 select-text md:max-h-[340px]">
          <div className="font-r-mono mb-2 flex items-center justify-between text-[10px] tracking-[0.14em] text-[var(--r-accent)] uppercase">
            <span>● {aiKind}</span>{ai.streaming && <span>STREAMING…</span>}
          </div>
          <div className="font-r-orig mb-3 border-l border-[var(--r-accent)] pl-3 text-[13px] italic leading-relaxed text-[var(--r-muted)]">
            “{selection.quotedText.length > 110 ? `${selection.quotedText.slice(0, 110)}…` : selection.quotedText}”
          </div>
          {isMissingAiKey(ai.error) ? (
            <div className="border border-[var(--r-hairline)] bg-[var(--r-canvas)] p-3 text-[12.5px]">
              <div>尚未配置全局 AI 划词释义接口。</div>
              {isAdmin
                ? <button type="button" onClick={onGoAiSettings} className="mt-2.5 bg-[var(--r-accent)] px-3 py-1 text-[12px] font-medium text-[var(--r-accent-contrast)]">前往管理后台配置全局 AI</button>
                : <div className="mt-1.5 text-[11.5px] text-[var(--r-muted)]">请联系管理员在后台配置全局 AI 接口。</div>}
            </div>
          ) : ai.error ? (
            <div className="border border-rose-500/30 bg-rose-500/10 p-2.5 text-[12.5px] text-rose-600">{ai.error}<button type="button" onClick={() => void triggerAi()} className="ml-2 underline">重试</button></div>
          ) : (
            <div className="text-[13px] text-[var(--r-tr)]">
              {ai.text ? renderMiniMarkdown(ai.text) : <span className="text-[var(--r-muted)]">正在结合上下文解析…</span>}
              {ai.streaming && <span className="ml-0.5 inline-block animate-pulse text-[var(--r-accent)]">▌</span>}
            </div>
          )}
          {ai.text && !ai.streaming && (
            <div className="mt-3.5 flex flex-wrap items-center gap-2.5 border-t border-[var(--r-hairline)] pt-3 text-[11.5px]">
              <button type="button" onClick={() => onSaveNote(ai.text)} className="bg-[var(--r-accent)] px-3 py-1.5 font-medium text-[var(--r-accent-contrast)] md:py-1">存为文内笔记</button>
              {isAdmin && <button type="button" onClick={() => setPanel('glossary')} className="border border-[var(--r-hairline-strong)] px-2.5 py-1.5 text-[var(--r-ink)] hover:border-[var(--r-accent)] md:py-1">加入术语表</button>}
              <button type="button" onClick={() => copyText(ai.text, '已复制 AI 释义')} className="ml-auto py-1 text-[var(--r-muted)] hover:text-[var(--r-ink)] md:py-0">复制释义</button>
            </div>
          )}
        </div>
      )}

      {panel === 'note' && (
        <div className="max-h-[55dvh] overflow-y-auto border-t border-[var(--r-hairline)] p-4 select-text md:max-h-none">
          <div className="mb-1.5 text-[11.5px] text-[var(--r-muted)]">保存后将直接显示在该段落下方<span className="hidden md:inline">（⌘↵ 保存）</span></div>
          <textarea autoFocus rows={3} value={noteDraft} onChange={(e) => setNoteDraft(e.target.value)} onKeyDown={(e: ReactKeyboardEvent<HTMLTextAreaElement>) => { if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') { e.preventDefault(); onSaveNote(noteDraft); } }} placeholder="写下你的批注、翻译商榷或思考…" className={`${hudInputCls} resize-y p-2.5 leading-relaxed`} />
          <div className="font-r-mono mt-2.5 flex justify-end gap-2.5 text-[11.5px]">
            <button type="button" onClick={onClose} className="px-3 py-2 text-[var(--r-muted)] hover:text-[var(--r-ink)] md:px-2.5 md:py-1">CANCEL</button>
            <button type="button" onClick={() => onSaveNote(noteDraft)} className="bg-[var(--r-accent)] px-4 py-2 font-medium text-[var(--r-accent-contrast)] md:px-3.5 md:py-1">SAVE NOTE</button>
          </div>
        </div>
      )}

      {isAdmin && panel === 'glossary' && (
        <div className="max-h-[55dvh] space-y-2.5 overflow-y-auto border-t border-[var(--r-hairline)] p-4 select-text md:max-h-none">
          <div className="font-r-mono text-[11px] tracking-[0.1em] text-[var(--r-muted)] uppercase">REGISTER GLOSSARY TERM</div>
          <input type="text" value={glossSrc} onChange={(e) => setGlossSrc(e.target.value)} placeholder="英文原词" className={hudInputCls} />
          <input autoFocus type="text" placeholder="统一中文译名（回车保存）" value={glossTgt} onChange={(e) => setGlossTgt(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); submitGlossary(); } }} className={hudInputCls} />
          <div className="font-r-mono flex justify-end gap-2.5 pt-1 text-[11.5px]">
            <button type="button" onClick={onClose} className="px-3 py-2 text-[var(--r-muted)] md:px-2.5 md:py-1">CANCEL</button>
            <button type="button" onClick={submitGlossary} className="bg-[var(--r-accent)] px-4 py-2 font-medium text-[var(--r-accent-contrast)] md:px-3.5 md:py-1">REGISTER</button>
          </div>
        </div>
      )}
    </div>
  );
}

function FootnoteHudCard({ footnote, isMobile, onClose }: { footnote: FootnoteClickEvent; isMobile: boolean; onClose: () => void }) {
  const posStyle = useMemo<CSSProperties>(
    () => (isMobile ? {} : floatingCardStyle(footnote.rect, 368, { placeBelow: footnote.rect.top < 220, bottomReserve: 200, gap: 10 })),
    [footnote.rect, isMobile],
  );
  return (
    <div onClick={(e) => e.stopPropagation()} style={posStyle} className="fixed inset-x-0 bottom-0 z-60 rounded-t-xl border-t-2 border-t-[var(--r-accent)] bg-[var(--r-elevated)] p-4 pb-[calc(env(safe-area-inset-bottom)+16px)] text-[var(--r-ink)] shadow-2xl backdrop-blur-xl md:inset-x-auto md:bottom-auto md:rounded-none md:border md:border-[var(--r-hairline-strong)] md:border-l-2 md:border-l-[var(--r-accent)] md:pb-4">
      <div className="font-r-mono mb-2 flex items-center justify-between text-[10px] tracking-[0.14em] text-[var(--r-accent)] uppercase">
        <span>ANNOTATION // NOTE</span>
        <button type="button" aria-label="关闭脚注" onClick={onClose} className="-mr-1.5 inline-flex h-8 w-8 items-center justify-center rounded-md text-[var(--r-muted)] hover:text-[var(--r-ink)] md:mr-0 md:h-auto md:w-auto"><X className="h-4 w-4 md:h-3.5 md:w-3.5" /></button>
      </div>
      <div className="font-r-orig max-h-[45dvh] overflow-y-auto text-[13.5px] leading-[1.7] text-[var(--r-tr)] select-text md:max-h-[38vh] [&_p]:mb-2 [&_p:last-child]:mb-0" dangerouslySetInnerHTML={{ __html: footnote.html }} />
    </div>
  );
}

function ChapterCacheNoticePill({ cacheStatus, activeJob, isAdmin, bottomClass, onDismiss, onGoAdminBooks }: {
  cacheStatus: { spineHref: string; cachedCount: number; totalCount: number };
  activeJob: TranslationJobDto | null; isAdmin: boolean; bottomClass: string; onDismiss: () => void; onGoAdminBooks: () => void;
}) {
  const jobActive = activeJob?.status === 'running';
  let content: ReactNode;
  if (jobActive) {
    const isThisChap = (activeJob.current_chapter_href ? normalizeRelHref(activeJob.current_chapter_href) : '') === cacheStatus.spineHref || cacheStatus.cachedCount > 0;
    const jp = jobProgress(activeJob);
    content = isThisChap
      ? <>本章后台生成中（<strong className="tabular-nums">{cacheStatus.cachedCount}/{cacheStatus.totalCount}</strong> 段）</>
      : <>后台整书翻译中（<strong className="tabular-nums">{jp.done}/{jp.total}</strong> {jp.unit}{activeJob.current_chapter_title ? ` · 正翻 ${activeJob.current_chapter_title}` : ''}）</>;
  } else {
    const base = cacheStatus.cachedCount > 0 ? `本章已译 ${cacheStatus.cachedCount}/${cacheStatus.totalCount} 段` : '本章暂无译文缓存';
    content = isAdmin ? base : `${base}，请联系管理员在后台翻译`;
  }
  return (
    <div className={`fixed ${bottomClass} left-1/2 z-40 flex max-w-[calc(100vw-24px)] -translate-x-1/2 items-center gap-2 border border-[var(--r-hairline-strong)] bg-[var(--r-elevated)] px-3 py-1.5 text-[12px] shadow-xl backdrop-blur-xl transition-[bottom] duration-200 sm:gap-2.5 sm:px-3.5`}>
      {jobActive && <span className="h-2 w-2 shrink-0 animate-pulse rounded-full bg-[var(--r-accent)]" />}
      <span className={`min-w-0 truncate ${jobActive ? '' : 'text-[var(--r-tr)]'}`}>{content}</span>
      {!jobActive && isAdmin && (
        <button type="button" onClick={onGoAdminBooks} className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap bg-[var(--r-accent-soft)] px-2 py-1 text-[11.5px] font-medium text-[var(--r-accent)] hover:opacity-85 sm:px-2.5 sm:py-0.5">
          前往<span className="hidden sm:inline">管理</span>后台<span className="hidden sm:inline">翻译</span> <ArrowRight className="h-3 w-3" />
        </button>
      )}
      <button type="button" onClick={onDismiss} title="暂时隐藏提示" aria-label="暂时隐藏提示" className="-mr-1 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded text-[var(--r-muted)] hover:text-[var(--r-ink)] sm:mr-0 sm:h-auto sm:w-auto"><X className="h-3.5 w-3.5" /></button>
    </div>
  );
}
