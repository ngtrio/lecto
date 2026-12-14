import { useEffect, useMemo, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import {
  AlertTriangle,
  BookOpen,
  Check,
  ChevronDown,
  Columns2,
  Loader2,
  Lock,
  MoreHorizontal,
  Pause,
  Pencil,
  Play,
  Plus,
  RotateCcw,
  Rows2,
  Search,
  SlidersHorizontal,
  Sparkles,
  Trash2,
  Upload,
  X,
} from 'lucide-react';
import {
  api,
  type AdminBookWorkbenchDto,
  type AdminChapterProofDto,
  type AdminWorkbenchChapterDto,
  type BookSummaryDto,
  type GlossaryStatus,
  type GlossaryTermDto,
  type UploadedBookResult,
} from '@/lib/api/client';
import { BookCover } from '@/components/BookCover';
import { useUiStore } from '@/stores/uiStore';

interface AdminBooksWorkbenchProps {
  books: BookSummaryDto[];
  aiReady: boolean;
  uploading: boolean;
  uploadLogs: UploadedBookResult[];
  onClearUploadLogs: () => void;
  onUploadFiles: (files: FileList | null) => void;
  onEditBook: (bookId: string) => void;
  onDeleteBook: (book: BookSummaryDto) => void;
  onOpenAiTab: () => void;
}

const BRIEF_TEMPLATES: readonly { label: string; text: string }[] = [
  {
    label: '文学小说',
    text: '体裁：文学小说。译文笔调克制自然，注重人物口吻、称谓与意象连贯，避免翻译腔。',
  },
  {
    label: '社科非虚构',
    text: '体裁：社科非虚构。译文论证清晰晓畅，核心学术概念全书严格按术语表统一。',
  },
  {
    label: '技术专著',
    text: '体裁：技术专著。专业术语精准一致，代码标识符、命令行与数学符号保持原文不译。',
  },
  {
    label: '历史传记',
    text: '体裁：历史传记。人名、地名、典籍名与官职严格统一，叙事沉稳庄重。',
  },
];

function stripChapterPrefix(title: string): string {
  return (
    title.replace(/^(Chapter\s+\d+|Letter\s+[IVX]+|[IVX]+)\s*[·:\-—]\s*/i, '').trim() ||
    title
  );
}

function formatTokens(n: number): string {
  if (n <= 0) return '0';
  if (n < 1000) return `${n}`;
  return `${(n / 1000).toFixed(1)}K`;
}

function formatEta(secs?: number | null): string | null {
  if (secs == null || !Number.isFinite(secs) || secs <= 0) return null;
  if (secs < 60) return `余 ${Math.max(1, Math.round(secs))} 秒`;
  if (secs < 3600) return `余 ${Math.ceil(secs / 60)} 分钟`;
  const h = Math.floor(secs / 3600);
  const m = Math.ceil((secs % 3600) / 60);
  return m > 0 ? `余 ${h}h${m}m` : `余 ${h}h`;
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

// ============================================================================
// Precision Micro-Visualizations (Vector Craft, Zero External Chart Deps)
// ============================================================================

function CoverageRing({
  pct,
  complete,
  size = 28,
}: {
  pct: number;
  complete: boolean;
  size?: number;
}) {
  const stroke = 2.4;
  const r = (size - stroke) / 2;
  const c = 2 * Math.PI * r;
  const clamped = Math.max(0, Math.min(100, pct));
  const offset = c - (clamped / 100) * c;

  return (
    <div
      className="relative inline-flex shrink-0 items-center justify-center"
      style={{ width: size, height: size }}
    >
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} className="-rotate-90">
        <circle
          cx={size / 2}
          cy={size / 2}
          r={r}
          fill="none"
          stroke="var(--border-strong)"
          strokeOpacity="0.45"
          strokeWidth={stroke}
        />
        {clamped > 0 && (
          <circle
            cx={size / 2}
            cy={size / 2}
            r={r}
            fill="none"
            stroke={complete ? 'var(--success)' : 'var(--accent)'}
            strokeWidth={stroke}
            strokeLinecap="round"
            strokeDasharray={c}
            strokeDashoffset={offset}
            style={{ transition: 'stroke-dashoffset 320ms ease' }}
          />
        )}
      </svg>
      <span className="pointer-events-none absolute font-mono text-[8.5px] font-semibold leading-none tabular-nums text-[var(--ink-primary)]">
        {clamped}
      </span>
    </div>
  );
}

function ThroughputSparkline({
  values,
  running,
}: {
  values: number[];
  running: boolean;
}) {
  const w = 48;
  const h = 15;
  const series = values.length >= 2 ? values : running ? [1, 1] : [0, 0];
  const min = Math.min(...series, 0);
  const max = Math.max(...series, 1);
  const span = Math.max(1, max - min);

  const coords = series.map((v, i) => {
    const x = (i / Math.max(1, series.length - 1)) * (w - 2) + 1;
    const y = running ? h - 2 - ((v - min) / span) * (h - 4) : h - 2;
    return [x, y] as const;
  });
  const line = coords.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(' ');
  const area = `${coords[0][0].toFixed(1)},${h} ${line} ${coords[coords.length - 1][0].toFixed(1)},${h}`;

  return (
    <svg width={w} height={h} viewBox={`0 0 ${w} ${h}`} className="shrink-0 overflow-visible">
      {running && <polygon points={area} fill="var(--accent)" fillOpacity="0.14" />}
      <polyline
        points={line}
        fill="none"
        stroke={running ? 'var(--accent)' : 'var(--border-strong)'}
        strokeWidth="1.35"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      {running && (
        <circle
          cx={coords[coords.length - 1][0]}
          cy={coords[coords.length - 1][1]}
          r="1.9"
          fill="var(--accent)"
        />
      )}
    </svg>
  );
}

/**
 * Positional Chapter Coverage Bar backed by real `block_states` (0=pending, 1=translated, 2=batching, 3=failed)
 * with hairline batch boundary ticks.
 */
function PositionalChapterBar({
  blockStates,
  status,
  batchSize,
  height = 9,
}: {
  blockStates: number[];
  status: string;
  batchSize: number;
  height?: number;
}) {
  const total = Math.max(1, blockStates.length);
  const hasFailed = blockStates.includes(3);
  const fullSuccess = status === 'completed' && !hasFailed;

  const runs: { state: number; count: number }[] = [];
  for (const st of blockStates) {
    const last = runs[runs.length - 1];
    if (last && last.state === st) last.count++;
    else runs.push({ state: st, count: 1 });
  }

  const size = Math.max(4, batchSize);
  const tickPercents: number[] = [];
  if (total > size) {
    const maxTicks = 12;
    const step = Math.max(size, Math.ceil(total / maxTicks));
    for (let pos = step; pos < total; pos += step) {
      tickPercents.push((pos / total) * 100);
    }
  }

  return (
    <div
      className="relative flex w-full overflow-hidden rounded-[2px] bg-[var(--border-hairline)]/85"
      style={{ height }}
    >
      {runs.map((run, idx) => {
        const wPct = (run.count / total) * 100;
        if (run.state === 0) {
          return <span key={idx} className="h-full" style={{ width: `${wPct}%` }} />;
        }
        if (run.state === 1) {
          return (
            <span
              key={idx}
              className="h-full transition-all duration-300"
              style={{
                width: `${wPct}%`,
                background: fullSuccess ? 'var(--success)' : 'var(--accent)',
              }}
            />
          );
        }
        if (run.state === 2) {
          return (
            <span
              key={idx}
              className="lecto-batch-stripe h-full transition-all duration-300"
              style={{ width: `${wPct}%` }}
            />
          );
        }
        return (
          <span
            key={idx}
            className="h-full"
            style={{
              width: `${Math.max(wPct, height >= 8 ? 4 : 6)}%`,
              background: 'var(--danger)',
            }}
          />
        );
      })}

      {tickPercents.map((left) => (
        <span
          key={left}
          aria-hidden="true"
          className="pointer-events-none absolute inset-y-0 w-px bg-[var(--bg-canvas)]/70"
          style={{ left: `${left}%` }}
        />
      ))}
    </div>
  );
}

/** Natural prose renderer with clickable dashed glossary highlights. */
function EditorialText({
  text,
  glossary,
  field,
  enabled,
  onClickTerm,
}: {
  text: string;
  glossary: GlossaryTermDto[];
  field: 'source' | 'target';
  enabled: boolean;
  onClickTerm?: (term: GlossaryTermDto) => void;
}) {
  if (!enabled || !text) return <>{text}</>;
  const activeTerms = glossary
    .filter((g) => (field === 'source' ? g.source_term.trim() : g.target_term.trim()))
    .sort((a, b) =>
      field === 'source'
        ? b.source_term.length - a.source_term.length
        : b.target_term.length - a.target_term.length,
    );
  if (activeTerms.length === 0) return <>{text}</>;

  const needles = activeTerms.map((t) =>
    escapeRegExp((field === 'source' ? t.source_term : t.target_term).trim()),
  );
  const regex = new RegExp(`(${needles.join('|')})`, field === 'source' ? 'gi' : 'g');
  const parts = text.split(regex);
  if (parts.length <= 1) return <>{text}</>;

  return (
    <>
      {parts.map((part, idx) => {
        const hit = activeTerms.find((t) => {
          const val = (field === 'source' ? t.source_term : t.target_term).trim();
          return field === 'source'
            ? val.toLowerCase() === part.toLowerCase()
            : val === part;
        });
        if (!hit) return <span key={idx}>{part}</span>;
        return (
          <button
            key={idx}
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              onClickTerm?.(hit);
            }}
            title={`术语「${hit.source_term} → ${hit.target_term}」（${hit.status === 'locked' ? '已锁定 · 译后机械校验' : hit.status === 'confirmed' ? '已确认' : '待审'}）— 点击改译或加锁`}
            className="inline cursor-pointer rounded-[2px] border-b border-dashed border-[var(--accent)]/65 bg-transparent px-0 text-inherit transition hover:bg-[var(--accent-soft)]/70"
          >
            {part}
          </button>
        );
      })}
    </>
  );
}

// ============================================================================
// Production Two-Pane Editorial Desk (Validated Variant B)
// ============================================================================

export function AdminBooksWorkbench({
  books,
  aiReady,
  uploading,
  uploadLogs,
  onClearUploadLogs,
  onUploadFiles,
  onEditBook,
  onDeleteBook,
  onOpenAiTab,
}: AdminBooksWorkbenchProps) {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);

  const fileInputRef = useRef<HTMLInputElement>(null);
  const bookMenuRef = useRef<HTMLDivElement>(null);
  const overflowMenuRef = useRef<HTMLDivElement>(null);
  const firstFailedRef = useRef<HTMLDivElement>(null);

  const [dragOver, setDragOver] = useState(false);
  const [selectedBookId, setSelectedBookId] = useState<string>(books[0]?.id ?? '');
  const [bookMenuOpen, setBookMenuOpen] = useState(false);
  const [bookSearch, setBookSearch] = useState('');
  const [overflowOpen, setOverflowOpen] = useState(false);
  const [rightSurface, setRightSurface] = useState<'manuscript' | 'brief' | 'exceptions'>(
    'manuscript',
  );
  const [chapterHrefByBook, setChapterHrefByBook] = useState<Record<string, string>>({});
  const [selectedHrefsByBook, setSelectedHrefsByBook] = useState<Record<string, string[]>>({});
  const [hoveredSegHref, setHoveredSegHref] = useState<string | null>(null);
  const [proofLayout, setProofLayout] = useState<'facing' | 'interleaved'>('facing');
  const [showTerms, setShowTerms] = useState(true);
  const [showPendingTail, setShowPendingTail] = useState(false);
  const [allowSameLang, setAllowSameLang] = useState(false);
  const [retryingKey, setRetryingKey] = useState<string | null>(null);
  const [editingTerm, setEditingTerm] = useState<GlossaryTermDto | null>(null);
  const [editingTermDraft, setEditingTermDraft] = useState('');
  const [briefDraft, setBriefDraft] = useState('');
  const [newTermSrc, setNewTermSrc] = useState('');
  const [newTermTgt, setNewTermTgt] = useState('');
  const [newTermNote, setNewTermNote] = useState('');
  const [speedHistoryByBook, setSpeedHistoryByBook] = useState<Record<string, number[]>>({});

  // Keep selectedBookId valid when books load or after upload/delete
  const activeBookSummary = useMemo(() => {
    if (books.length === 0) return null;
    return books.find((b) => b.id === selectedBookId) ?? books[0];
  }, [books, selectedBookId]);

  useEffect(() => {
    if (activeBookSummary && activeBookSummary.id !== selectedBookId) {
      setSelectedBookId(activeBookSummary.id);
    }
  }, [activeBookSummary, selectedBookId]);

  // Auto-select newly uploaded book
  useEffect(() => {
    if (uploadLogs.length > 0) {
      const latest = uploadLogs[0];
      if (latest?.book?.id) {
        setSelectedBookId(latest.book.id);
      }
    }
  }, [uploadLogs]);

  // Close menus on outside click
  useEffect(() => {
    if (!bookMenuOpen && !overflowOpen) return;
    const onDown = (e: MouseEvent) => {
      if (bookMenuRef.current && !bookMenuRef.current.contains(e.target as Node)) {
        setBookMenuOpen(false);
      }
      if (overflowMenuRef.current && !overflowMenuRef.current.contains(e.target as Node)) {
        setOverflowOpen(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [bookMenuOpen, overflowOpen]);

  const activeBookId = activeBookSummary?.id ?? null;

  // 1. Real Book-Centric Workbench Query (polls every 1.5s while running)
  const {
    data: workbench,
    isLoading: workbenchLoading,
    error: workbenchError,
  } = useQuery({
    queryKey: ['admin-book-workbench', activeBookId],
    queryFn: () => api.adminGetBookWorkbench(activeBookId!),
    enabled: Boolean(activeBookId),
    refetchInterval: (q) => (q.state.data?.status === 'running' ? 1500 : false),
  });

  // Record live throughput samples for sparkline
  useEffect(() => {
    if (!workbench || workbench.status !== 'running' || workbench.blocks_per_minute <= 0) return;
    setSpeedHistoryByBook((prev) => {
      const cur = prev[workbench.book_id] ?? [];
      const next = [...cur, workbench.blocks_per_minute].slice(-12);
      return { ...prev, [workbench.book_id]: next };
    });
  }, [workbench?.book_id, workbench?.status, workbench?.blocks_per_minute, workbench?.completed_blocks]);

  // Sync briefDraft whenever switching books
  useEffect(() => {
    if (workbench) {
      setBriefDraft(workbench.description || '');
      setAllowSameLang(false);
    }
  }, [workbench?.book_id]);

  // Initialize default chapter selection (only untranslated/partial body chapters) once per book
  useEffect(() => {
    if (!workbench) return;
    setSelectedHrefsByBook((prev) => {
      if (prev[workbench.book_id]) return prev;
      const defaults = workbench.chapters
        .filter((c) => !c.auto_skip && c.status !== 'completed')
        .map((c) => c.spine_href);
      return { ...prev, [workbench.book_id]: defaults };
    });
  }, [workbench]);

  // 2. Real Book Glossary Query
  const { data: glossary = [], isLoading: glossaryLoading } = useQuery({
    queryKey: ['book-glossary', activeBookId],
    queryFn: () => api.listGlossary(activeBookId!),
    enabled: Boolean(activeBookId),
  });

  const bodyChapters = useMemo(
    () => (workbench?.chapters ?? []).filter((c) => !c.auto_skip),
    [workbench],
  );

  const focusedChapter: AdminWorkbenchChapterDto | null = useMemo(() => {
    if (!workbench || bodyChapters.length === 0) return null;
    const saved = chapterHrefByBook[workbench.book_id];
    if (saved) {
      const hit = workbench.chapters.find((c) => c.spine_href === saved);
      if (hit) return hit;
    }
    return (
      bodyChapters.find((c) => c.status === 'running') ??
      bodyChapters.find((c) => c.status === 'partial' || c.status === 'completed') ??
      bodyChapters[0] ??
      null
    );
  }, [workbench, bodyChapters, chapterHrefByBook]);

  // 3. Real Chapter Bilingual Proof Query (polls while this chapter is running)
  const { data: chapterProof, isLoading: proofLoading } = useQuery({
    queryKey: ['admin-chapter-proof', activeBookId, focusedChapter?.spine_href],
    queryFn: () => api.adminGetChapterProof(activeBookId!, focusedChapter!.spine_href),
    enabled:
      Boolean(activeBookId) &&
      Boolean(focusedChapter && !focusedChapter.auto_skip) &&
      rightSurface === 'manuscript',
    refetchInterval: () =>
      workbench?.status === 'running' && focusedChapter?.status === 'running' ? 1800 : false,
  });

  // Reset pending tail toggle on chapter change
  useEffect(() => {
    setShowPendingTail(false);
    setEditingTerm(null);
  }, [focusedChapter?.spine_href, activeBookId]);

  const invalidateBookQueries = (bookId: string) => {
    qc.invalidateQueries({ queryKey: ['admin-book-workbench', bookId] });
    qc.invalidateQueries({ queryKey: ['admin-chapter-proof', bookId] });
    qc.invalidateQueries({ queryKey: ['admin-translation-jobs'] });
    qc.invalidateQueries({ queryKey: ['books'] });
  };

  // Mutations
  const startChaptersMut = useMutation({
    mutationFn: async (opts: {
      bookId: string;
      targetChapters: string[];
      forceRetranslate: boolean;
      allowSameLanguage: boolean;
    }) => {
      // If a paused job exists for this book, cancel it cleanly before creating a new targeted run
      if (workbench?.active_job && workbench.active_job.status === 'paused') {
        await api.adminCancelTranslationJob(workbench.active_job.id);
      }
      return api.adminCreateTranslationJob({
        book_id: opts.bookId,
        target_chapters: opts.targetChapters,
        force_retranslate: opts.forceRetranslate,
        allow_same_language: opts.allowSameLanguage,
      });
    },
    onSuccess: (job) => {
      pushToast(`已启动批次翻译（目标 ${job.total_chapters} 章）`, 'success');
      invalidateBookQueries(job.book_id);
      setRightSurface('manuscript');
    },
    onError: (err: Error) => pushToast(err.message || '启动翻译失败', 'error'),
  });

  const pauseJobMut = useMutation({
    mutationFn: (jobId: string) => api.adminPauseTranslationJob(jobId),
    onSuccess: (job) => {
      pushToast('已暂停推进，保留全部已译断点', 'default');
      invalidateBookQueries(job.book_id);
    },
    onError: (err: Error) => pushToast(err.message || '暂停失败', 'error'),
  });

  const resumeJobMut = useMutation({
    mutationFn: (jobId: string) => api.adminResumeTranslationJob(jobId),
    onSuccess: (job) => {
      pushToast('已从断点恢复批次翻译', 'success');
      invalidateBookQueries(job.book_id);
    },
    onError: (err: Error) => pushToast(err.message || '恢复失败', 'error'),
  });

  const retryFailedJobMut = useMutation({
    mutationFn: (jobId: string) => api.adminRetryFailedBlocks(jobId),
    onSuccess: (job) => {
      pushToast('已重新排队重试异常段落', 'success');
      invalidateBookQueries(job.book_id);
    },
    onError: (err: Error) => pushToast(err.message || '重试失败', 'error'),
  });

  const retryBlockMut = useMutation({
    mutationFn: async (opts: { bookId: string; spineHref: string; blockIndex: number }) => {
      setRetryingKey(`${opts.spineHref}:${opts.blockIndex}`);
      return api.adminRetryChapterBlock(opts.bookId, {
        spine_href: opts.spineHref,
        block_index: opts.blockIndex,
      });
    },
    onSuccess: (res, vars) => {
      setRetryingKey(null);
      if (res.status === 'translated') {
        pushToast(`已带上下文重翻第 ${vars.blockIndex + 1} 段`, 'success');
      } else {
        pushToast(res.error_reason || '重试仍未成功', 'error');
      }
      invalidateBookQueries(vars.bookId);
    },
    onError: (err: Error) => {
      setRetryingKey(null);
      pushToast(err.message || '单段重翻失败', 'error');
    },
  });

  const saveBriefMut = useMutation({
    mutationFn: (opts: { bookId: string; description: string }) =>
      api.adminUpdateBook(opts.bookId, { description: opts.description }),
    onSuccess: (_b, vars) => {
      pushToast('已保存本书语境定调（将随后续批次自动注入，不影响已有缓存）', 'success');
      qc.invalidateQueries({ queryKey: ['admin-book-workbench', vars.bookId] });
      qc.invalidateQueries({ queryKey: ['books'] });
    },
    onError: (err: Error) => pushToast(err.message || '保存失败', 'error'),
  });

  const extractGlossaryMut = useMutation({
    mutationFn: (bookId: string) => api.adminExtractGlossary(bookId),
    onSuccess: (list, bookId) => {
      pushToast(`全书专名提取完成，当前共 ${list.length} 条术语`, 'success');
      qc.invalidateQueries({ queryKey: ['book-glossary', bookId] });
      qc.invalidateQueries({ queryKey: ['admin-book-workbench', bookId] });
    },
    onError: (err: Error) => pushToast(err.message || '术语提取失败', 'error'),
  });

  const addTermMut = useMutation({
    mutationFn: (opts: {
      bookId: string;
      source_term: string;
      target_term: string;
      note: string;
    }) =>
      api.createGlossaryTerm(opts.bookId, {
        source_term: opts.source_term,
        target_term: opts.target_term,
        note: opts.note,
        status: 'confirmed',
      }),
    onSuccess: (_row, vars) => {
      setNewTermSrc('');
      setNewTermTgt('');
      setNewTermNote('');
      qc.invalidateQueries({ queryKey: ['book-glossary', vars.bookId] });
      qc.invalidateQueries({ queryKey: ['admin-book-workbench', vars.bookId] });
    },
    onError: (err: Error) => pushToast(err.message || '添加术语失败', 'error'),
  });

  const updateTermMut = useMutation({
    mutationFn: (opts: {
      bookId: string;
      termId: string;
      target_term?: string;
      status?: GlossaryStatus;
    }) =>
      api.updateGlossaryTerm(opts.bookId, opts.termId, {
        target_term: opts.target_term,
        status: opts.status,
      }),
    onSuccess: (updated, vars) => {
      if (editingTerm && editingTerm.id === updated.id) {
        setEditingTerm(updated);
        setEditingTermDraft(updated.target_term);
      }
      qc.invalidateQueries({ queryKey: ['book-glossary', vars.bookId] });
      qc.invalidateQueries({ queryKey: ['admin-book-workbench', vars.bookId] });
    },
    onError: (err: Error) => pushToast(err.message || '更新术语失败', 'error'),
  });

  const deleteTermMut = useMutation({
    mutationFn: (opts: { bookId: string; termId: string }) =>
      api.deleteGlossaryTerm(opts.bookId, opts.termId),
    onSuccess: (_ok, vars) => {
      if (editingTerm?.id === vars.termId) setEditingTerm(null);
      qc.invalidateQueries({ queryKey: ['book-glossary', vars.bookId] });
      qc.invalidateQueries({ queryKey: ['admin-book-workbench', vars.bookId] });
    },
    onError: (err: Error) => pushToast(err.message || '删除术语失败', 'error'),
  });

  const confirmAllProposedMut = useMutation({
    mutationFn: async (bookId: string) => {
      const pending = glossary.filter((g) => g.status === 'proposed');
      for (const term of pending) {
        await api.updateGlossaryTerm(bookId, term.id, { status: 'confirmed' });
      }
      return pending.length;
    },
    onSuccess: (n, bookId) => {
      pushToast(`已确认 ${n} 条待审术语`, 'success');
      qc.invalidateQueries({ queryKey: ['book-glossary', bookId] });
      qc.invalidateQueries({ queryKey: ['admin-book-workbench', bookId] });
    },
    onError: (err: Error) => pushToast(err.message || '批量确认失败', 'error'),
  });

  // Empty Library Onboarding Dropzone
  if (books.length === 0) {
    return (
      <div
        onDragOver={(e) => {
          e.preventDefault();
          setDragOver(true);
        }}
        onDragLeave={() => setDragOver(false)}
        onDrop={(e) => {
          e.preventDefault();
          setDragOver(false);
          onUploadFiles(e.dataTransfer.files);
        }}
        className="flex h-full flex-col items-center justify-center p-8 text-center"
      >
        <input
          ref={fileInputRef}
          type="file"
          accept=".epub"
          multiple
          className="hidden"
          onChange={(e) => {
            onUploadFiles(e.target.files);
            e.target.value = '';
          }}
        />
        <div
          className={`w-full max-w-[460px] rounded-2xl border-2 border-dashed p-10 transition ${
            dragOver
              ? 'border-[var(--accent)] bg-[var(--accent-soft)]/40'
              : 'border-[var(--border-strong)] bg-[var(--bg-surface)]'
          }`}
        >
          <Upload className="mx-auto h-8 w-8 text-[var(--accent)]" />
          <h2 className="font-editorial mt-3 text-[20px] font-semibold">
            导入第一本 EPUB 电子书
          </h2>
          <p className="mt-1.5 text-[13px] leading-relaxed text-[var(--ink-secondary)]">
            拖拽 `.epub` 文件至此，或点击下方按钮选择文件。原书文件 100% 不可变只读，译文按批次独立缓存共享。
          </p>
          <button
            type="button"
            disabled={uploading}
            onClick={() => fileInputRef.current?.click()}
            className="mt-5 inline-flex items-center gap-2 rounded-md px-4 py-2 text-[13px] font-medium transition hover:opacity-90 disabled:opacity-50"
            style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
          >
            {uploading ? <Loader2 className="h-4 w-4 animate-spin" /> : <Upload className="h-4 w-4" />}
            {uploading ? '正在解析并入库…' : '选择 EPUB 文件'}
          </button>
        </div>
      </div>
    );
  }

  const selectedHrefs = activeBookId ? (selectedHrefsByBook[activeBookId] ?? []) : [];
  const selectedBodyChapters = bodyChapters.filter((c) => selectedHrefs.includes(c.spine_href));
  const allSelectedCompleted =
    selectedBodyChapters.length > 0 &&
    selectedBodyChapters.every((c) => c.status === 'completed');
  const selectedPendingBlocks = selectedBodyChapters.reduce(
    (sum, c) => sum + Math.max(0, c.total_blocks - c.completed_blocks),
    0,
  );
  const selectedDoneBlocks = selectedBodyChapters.reduce(
    (sum, c) => sum + c.completed_blocks,
    0,
  );
  const totalPct =
    workbench && workbench.total_blocks > 0
      ? Math.round((workbench.completed_blocks / workbench.total_blocks) * 100)
      : 0;
  const failedChapters = bodyChapters.filter((c) => c.failed_blocks > 0);
  const filteredBooks = books.filter((b) => {
    const q = bookSearch.trim().toLowerCase();
    return !q || b.title.toLowerCase().includes(q) || b.authors.toLowerCase().includes(q);
  });

  const toggleChapter = (href: string) => {
    if (!activeBookId) return;
    setSelectedHrefsByBook((prev) => {
      const cur = prev[activeBookId] ?? [];
      const next = cur.includes(href) ? cur.filter((h) => h !== href) : [...cur, href];
      return { ...prev, [activeBookId]: next };
    });
  };

  const applyPreset = (preset: 'trial1' | 'untranslated' | 'allBody') => {
    if (!activeBookId) return;
    let next: string[] = [];
    if (preset === 'trial1') {
      const first = bodyChapters.find((c) => c.status !== 'completed') ?? bodyChapters[0];
      next = first ? [first.spine_href] : [];
    } else if (preset === 'untranslated') {
      next = bodyChapters.filter((c) => c.status !== 'completed').map((c) => c.spine_href);
    } else {
      next = bodyChapters.map((c) => c.spine_href);
    }
    setSelectedHrefsByBook((prev) => ({ ...prev, [activeBookId]: next }));
  };

  const launchSelected = (overrideHrefs?: string[], forceOverride?: boolean) => {
    if (!activeBookId || !workbench) return;
    if (!aiReady) {
      pushToast('请先在「全局 AI」配置模型接口', 'error');
      onOpenAiTab();
      return;
    }
    if (workbench.same_language && !allowSameLang) {
      pushToast(
        `检测到本书为${workbench.detected_language_label}，与目标语种相同；如需强翻请先在「定调/术语」中勾选允许同语种翻译`,
        'error',
      );
      setRightSurface('brief');
      return;
    }
    const targets = overrideHrefs ?? selectedBodyChapters.map((c) => c.spine_href);
    if (targets.length === 0) return;
    const targetMetas = bodyChapters.filter((c) => targets.includes(c.spine_href));
    const force =
      forceOverride ??
      (targetMetas.length > 0 && targetMetas.every((c) => c.status === 'completed'));
    startChaptersMut.mutate({
      bookId: activeBookId,
      targetChapters: targets,
      forceRetranslate: force,
      allowSameLanguage: allowSameLang,
    });
  };

  const glossaryCounts = workbench?.glossary_counts ?? {
    total: glossary.length,
    locked: glossary.filter((g) => g.status === 'locked').length,
    confirmed: glossary.filter((g) => g.status === 'confirmed').length,
    proposed: glossary.filter((g) => g.status === 'proposed').length,
  };
  const totalTermsDenom = Math.max(1, glossaryCounts.total);

  return (
    <div
      onDragOver={(e) => {
        e.preventDefault();
        setDragOver(true);
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setDragOver(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDragOver(false);
        onUploadFiles(e.dataTransfer.files);
      }}
      className="relative flex h-full overflow-hidden bg-[var(--bg-canvas)]"
    >
      <input
        ref={fileInputRef}
        type="file"
        accept=".epub"
        multiple
        className="hidden"
        onChange={(e) => {
          onUploadFiles(e.target.files);
          e.target.value = '';
        }}
      />

      {dragOver && (
        <div className="pointer-events-none absolute inset-0 z-50 flex items-center justify-center bg-[var(--bg-canvas)]/85 backdrop-blur-xs">
          <div className="rounded-xl border-2 border-dashed border-[var(--accent)] bg-[var(--bg-surface)] px-8 py-6 text-center shadow-lg">
            <Upload className="mx-auto h-7 w-7 text-[var(--accent)]" />
            <div className="mt-2 text-[14px] font-semibold">松开鼠标导入 EPUB 书籍</div>
          </div>
        </div>
      )}

      {/* ==================================================================== */}
      {/* LEFT RAIL (262px): Book Switcher + Brief/Glossary + Dense TOC        */}
      {/* ==================================================================== */}
      <aside className="flex w-[262px] shrink-0 flex-col border-r border-[var(--border-hairline)] bg-[var(--bg-sidebar)]/55">
        {/* Book Switcher + Upload Trigger */}
        <div
          ref={bookMenuRef}
          className="relative flex items-center gap-1.5 border-b border-[var(--border-hairline)] px-2.5 py-2"
        >
          <button
            type="button"
            onClick={() => setBookMenuOpen((v) => !v)}
            className="flex min-w-0 flex-1 items-center gap-2 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2 py-1.5 text-left transition hover:border-[var(--border-strong)]"
          >
            <div className="h-[30px] w-[21px] shrink-0 overflow-hidden rounded-[2px] shadow-xs">
              {activeBookSummary && (
                <BookCover
                  bookId={activeBookSummary.id}
                  title={activeBookSummary.title}
                  authors={activeBookSummary.authors}
                  coverUrl={activeBookSummary.cover_url}
                />
              )}
            </div>
            <div className="min-w-0 flex-1">
              <div className="truncate text-[12.5px] font-semibold leading-tight text-[var(--ink-primary)]">
                {activeBookSummary?.title}
              </div>
              <div className="mt-0.5 flex items-center gap-1 font-mono text-[10px] tabular-nums text-[var(--ink-muted)]">
                {workbench ? (
                  <>
                    <span>
                      {workbench.completed_chapters}/{workbench.total_body_chapters}章
                    </span>
                    <span>·</span>
                    <span>{totalPct}%</span>
                  </>
                ) : (
                  <span>加载中…</span>
                )}
              </div>
            </div>
            <ChevronDown className="h-3.5 w-3.5 shrink-0 text-[var(--ink-muted)]" />
          </button>

          <button
            type="button"
            disabled={uploading}
            title="导入 EPUB 书籍"
            onClick={() => fileInputRef.current?.click()}
            className="inline-flex h-[42px] w-[32px] shrink-0 items-center justify-center rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] transition hover:border-[var(--accent)] hover:text-[var(--accent)] disabled:opacity-50"
          >
            {uploading ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin text-[var(--accent)]" />
            ) : (
              <Upload className="h-3.5 w-3.5" />
            )}
          </button>

          {bookMenuOpen && (
            <div className="absolute inset-x-2.5 top-[54px] z-30 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] py-1.5 shadow-xl">
              <div className="px-2 pb-1.5">
                <div className="relative">
                  <Search className="pointer-events-none absolute left-2 top-1/2 h-3 w-3 -translate-y-1/2 text-[var(--ink-muted)]" />
                  <input
                    value={bookSearch}
                    onChange={(e) => setBookSearch(e.target.value)}
                    placeholder={`筛选 ${books.length} 本书…`}
                    className="h-7 w-full rounded border border-[var(--border-hairline)] bg-[var(--bg-canvas)] pl-6 pr-2 text-[11.5px] outline-none focus:border-[var(--accent)]"
                  />
                </div>
              </div>
              <div className="max-h-[300px] divide-y divide-[var(--border-hairline)]/60 overflow-y-auto">
                {filteredBooks.map((b) => {
                  const activeJob = b.active_translation_job;
                  const isRunning = activeJob?.status === 'running' || activeJob?.status === 'queued';
                  return (
                    <button
                      key={b.id}
                      type="button"
                      onClick={() => {
                        setSelectedBookId(b.id);
                        setBookMenuOpen(false);
                        setRightSurface('manuscript');
                      }}
                      className={`flex w-full items-center gap-2 px-2.5 py-2 text-left transition ${
                        b.id === activeBookId
                          ? 'bg-[var(--accent-soft)]/50'
                          : 'hover:bg-[var(--bg-subtle)]/60'
                      }`}
                    >
                      <div className="h-[28px] w-[20px] shrink-0 overflow-hidden rounded-[2px]">
                        <BookCover
                          bookId={b.id}
                          title={b.title}
                          authors={b.authors}
                          coverUrl={b.cover_url}
                        />
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="truncate text-[12px] font-medium text-[var(--ink-primary)]">
                          {b.title}
                        </div>
                        <div className="font-mono text-[10px] tabular-nums text-[var(--ink-muted)]">
                          {isRunning ? (
                            <span className="text-[var(--accent)]">翻译中…</span>
                          ) : (
                            <span>已缓存 {b.cached_chapters_count ?? 0} 章</span>
                          )}
                        </div>
                      </div>
                      {activeJob && activeJob.failed_blocks_count > 0 && (
                        <span className="rounded bg-[var(--danger-soft)] px-1 font-mono text-[9.5px] font-semibold text-[var(--danger)]">
                          !{activeJob.failed_blocks_count}
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>

        {/* Upload summary toast-bar (dismissible) */}
        {uploadLogs.length > 0 && (
          <div className="flex items-center justify-between gap-1.5 border-b border-[var(--border-hairline)] bg-[var(--success-soft)]/70 px-2.5 py-1 text-[11px] text-[var(--success)]">
            <span className="truncate">已导入 {uploadLogs.length} 本书</span>
            <button
              type="button"
              onClick={onClearUploadLogs}
              className="rounded p-0.5 hover:bg-black/5"
            >
              <X className="h-3 w-3" />
            </button>
          </div>
        )}

        {/* Brief & Glossary Instrument Block */}
        <div className="border-b border-[var(--border-hairline)] px-2.5 py-2">
          <button
            type="button"
            onClick={() =>
              setRightSurface((s) => (s === 'brief' ? 'manuscript' : 'brief'))
            }
            className={`w-full rounded-md border px-2.5 py-1.5 text-left transition ${
              rightSurface === 'brief'
                ? 'border-[var(--accent)] bg-[var(--accent-soft)]/50'
                : 'border-[var(--border-hairline)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)]'
            }`}
          >
            <div className="flex items-center justify-between text-[11.5px]">
              <span className="inline-flex items-center gap-1 font-medium text-[var(--ink-primary)]">
                <SlidersHorizontal className="h-3 w-3 text-[var(--accent)]" />
                ~1.6K tok/批 · 整章语境+前5滑窗
              </span>
              <span className="text-[10.5px] text-[var(--accent)]">
                {rightSurface === 'brief' ? '回书稿' : '定调/术语'}
              </span>
            </div>

            <div className="mt-1 flex items-center justify-between font-mono text-[10px] tabular-nums text-[var(--ink-muted)]">
              <span className="truncate">
                {workbench?.detected_language_label || activeBookSummary?.language || '—'} →{' '}
                {workbench?.target_lang || 'zh-CN'}
              </span>
              <span>
                术语 {glossaryCounts.total}
                {glossaryCounts.locked > 0 ? ` (${glossaryCounts.locked}锁)` : ''}
              </span>
            </div>

            <div className="mt-1.5 flex h-[3px] w-full overflow-hidden rounded-full bg-[var(--bg-subtle)]">
              {glossaryCounts.total > 0 && (
                <>
                  <span
                    style={{
                      width: `${(glossaryCounts.locked / totalTermsDenom) * 100}%`,
                      background: 'var(--accent)',
                    }}
                  />
                  <span
                    style={{
                      width: `${(glossaryCounts.confirmed / totalTermsDenom) * 100}%`,
                      background: 'var(--ink-secondary)',
                    }}
                  />
                  <span
                    style={{
                      width: `${(glossaryCounts.proposed / totalTermsDenom) * 100}%`,
                      background: 'var(--border-strong)',
                    }}
                  />
                </>
              )}
            </div>
          </button>
        </div>

        {/* High-Density Chapter TOC Header */}
        <div className="flex items-center justify-between px-2.5 py-1.5 font-mono text-[10.5px] tabular-nums text-[var(--ink-muted)]">
          <span>
            目录 {selectedBodyChapters.length}/{bodyChapters.length}
          </span>
          <div className="flex items-center gap-1.5 font-sans">
            <button
              type="button"
              onClick={() => applyPreset('trial1')}
              className="hover:text-[var(--accent)]"
            >
              试翻1章
            </button>
            <span>·</span>
            <button
              type="button"
              onClick={() => applyPreset('untranslated')}
              className="hover:text-[var(--accent)]"
            >
              未译
            </button>
            <span>·</span>
            <button
              type="button"
              onClick={() => applyPreset('allBody')}
              className="hover:text-[var(--accent)]"
            >
              全选
            </button>
          </div>
        </div>

        {/* High-Density Chapter TOC Rows */}
        <div className="flex-1 divide-y divide-[var(--border-hairline)]/45 overflow-y-auto px-1 pb-4">
          {workbenchLoading && !workbench ? (
            <div className="flex items-center justify-center gap-1.5 py-8 text-[12px] text-[var(--ink-muted)]">
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
              正在分析章节…
            </div>
          ) : (
            (workbench?.chapters ?? []).map((ch) => {
              const checked = selectedHrefs.includes(ch.spine_href);
              const isFocused =
                focusedChapter?.spine_href === ch.spine_href && rightSurface === 'manuscript';
              const pct =
                ch.total_blocks > 0
                  ? Math.round((ch.completed_blocks / ch.total_blocks) * 100)
                  : 0;
              const bodyIdx = bodyChapters.findIndex((c) => c.spine_href === ch.spine_href);
              const code = bodyIdx >= 0 ? `C${bodyIdx + 1}` : '—';

              return (
                <div
                  key={ch.spine_href}
                  className={`flex items-start gap-1.5 rounded px-1.5 py-1.5 transition ${
                    isFocused
                      ? 'bg-[var(--bg-surface)] shadow-[inset_2px_0_0_var(--accent)]'
                      : 'hover:bg-[var(--bg-hover)]/45'
                  }`}
                >
                  <input
                    type="checkbox"
                    disabled={ch.auto_skip}
                    checked={!ch.auto_skip && checked}
                    onChange={() => toggleChapter(ch.spine_href)}
                    className="mt-0.5 h-3 w-3 shrink-0 cursor-pointer disabled:opacity-20"
                    style={{ accentColor: 'var(--accent)' }}
                  />
                  <button
                    type="button"
                    onClick={() => {
                      if (!workbench) return;
                      setChapterHrefByBook((prev) => ({
                        ...prev,
                        [workbench.book_id]: ch.spine_href,
                      }));
                      setRightSurface('manuscript');
                    }}
                    className="min-w-0 flex-1 text-left"
                  >
                    <div className="flex items-center justify-between gap-1">
                      <div className="flex min-w-0 items-center gap-1">
                        {!ch.auto_skip && (
                          <span
                            className={`w-[22px] shrink-0 font-mono text-[10px] ${
                              isFocused
                                ? 'font-semibold text-[var(--accent)]'
                                : 'text-[var(--ink-muted)]'
                            }`}
                          >
                            {code}
                          </span>
                        )}
                        <span
                          title={ch.title}
                          className={`truncate text-[12px] leading-tight ${
                            ch.auto_skip
                              ? 'text-[var(--ink-muted)]'
                              : isFocused
                                ? 'font-semibold text-[var(--ink-primary)]'
                                : 'text-[var(--ink-primary)]'
                          }`}
                        >
                          {ch.auto_skip ? ch.title : stripChapterPrefix(ch.title)}
                        </span>
                      </div>

                      <div className="flex shrink-0 items-center gap-1 font-mono text-[10px] tabular-nums">
                        {ch.auto_skip ? (
                          <span className="max-w-[60px] truncate text-[var(--ink-muted)]">
                            {ch.skip_reason || '跳过'}
                          </span>
                        ) : (
                          <>
                            {ch.failed_blocks > 0 && (
                              <span className="rounded bg-[var(--danger-soft)] px-1 text-[9px] font-semibold text-[var(--danger)]">
                                !{ch.failed_blocks}
                              </span>
                            )}
                            <span
                              className={
                                ch.status === 'completed' && ch.failed_blocks === 0
                                  ? 'font-medium text-[var(--success)]'
                                  : ch.status === 'running'
                                    ? 'font-medium text-[var(--accent)]'
                                    : pct > 0
                                      ? 'text-[var(--ink-primary)]'
                                      : 'text-[var(--ink-muted)]'
                              }
                            >
                              {pct}%
                            </span>
                          </>
                        )}
                      </div>
                    </div>

                    {!ch.auto_skip && (
                      <div className="mt-1 flex items-center gap-1.5 pl-[26px]">
                        <div className="flex-1">
                          <PositionalChapterBar
                            blockStates={ch.block_states}
                            status={ch.status}
                            batchSize={workbench?.batch_size ?? 24}
                            height={3}
                          />
                        </div>
                        <span className="shrink-0 font-mono text-[9.5px] leading-none tabular-nums text-[var(--ink-muted)]">
                          {ch.completed_blocks}/{ch.total_blocks}
                        </span>
                      </div>
                    )}
                  </button>
                </div>
              );
            })
          )}
        </div>

        {/* Sticky Primary Action Footer */}
        <div className="border-t border-[var(--border-hairline)] bg-[var(--bg-sidebar)] px-2.5 py-2.5">
          {!aiReady ? (
            <button
              type="button"
              onClick={onOpenAiTab}
              className="flex h-8 w-full items-center justify-center gap-1.5 rounded-md border border-[var(--accent)]/40 bg-[var(--accent-soft)] text-[12px] font-medium text-[var(--accent)] hover:bg-[var(--accent-soft)]/80"
            >
              <Sparkles className="h-3.5 w-3.5" />
              先配置全局 AI 接口
            </button>
          ) : workbench?.status === 'running' && workbench.active_job ? (
            <button
              type="button"
              disabled={pauseJobMut.isPending}
              onClick={() => pauseJobMut.mutate(workbench.active_job!.id)}
              className="flex h-8 w-full items-center justify-center gap-1.5 rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] text-[12px] font-medium hover:bg-[var(--bg-subtle)] disabled:opacity-50"
            >
              <Pause className="h-3.5 w-3.5" />
              暂停推进
            </button>
          ) : workbench?.status === 'paused' && workbench.active_job ? (
            <button
              type="button"
              disabled={resumeJobMut.isPending}
              onClick={() => resumeJobMut.mutate(workbench.active_job!.id)}
              className="flex h-8 w-full items-center justify-center gap-1.5 rounded-md bg-[var(--accent)] text-[12px] font-medium text-[#FFFBF7] transition hover:opacity-90 disabled:opacity-50"
            >
              <Play className="h-3.5 w-3.5" />
              断点继续翻译
            </button>
          ) : (
            <button
              type="button"
              disabled={selectedBodyChapters.length === 0 || startChaptersMut.isPending}
              onClick={() => launchSelected()}
              className="flex h-8 w-full items-center justify-center gap-1.5 rounded-md text-[12px] font-medium transition hover:opacity-90 disabled:opacity-40"
              style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
            >
              {startChaptersMut.isPending ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Play className="h-3.5 w-3.5" />
              )}
              {allSelectedCompleted
                ? `重翻已选 ${selectedBodyChapters.length} 章`
                : selectedPendingBlocks > 0 && selectedDoneBlocks > 0
                  ? `补翻缺失 ${selectedPendingBlocks} 段（${selectedBodyChapters.length} 章）`
                  : `翻译已选 ${selectedBodyChapters.length} 章`}
            </button>
          )}
        </div>
      </aside>

      {/* ==================================================================== */}
      {/* RIGHT MAIN EDITORIAL CANVAS                                          */}
      {/* ==================================================================== */}
      <main className="flex min-w-0 flex-1 flex-col overflow-hidden bg-[var(--bg-surface)]">
        {/* Precision Telemetry Strip + Proportional Chapter Coverage Skyline */}
        <div className="shrink-0 border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-5 py-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex min-w-0 flex-wrap items-center gap-2.5">
              <CoverageRing
                pct={totalPct}
                complete={workbench?.status === 'ready'}
                size={28}
              />
              <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 text-[11.5px]">
                <span className="font-mono font-semibold tabular-nums text-[var(--ink-primary)]">
                  {workbench
                    ? `${workbench.completed_blocks}/${workbench.total_blocks} 段`
                    : '—'}
                </span>
                <span className="text-[var(--border-strong)]">·</span>
                <span className="font-mono tabular-nums text-[var(--ink-secondary)]">
                  {workbench
                    ? `${workbench.completed_chapters}/${workbench.total_body_chapters} 章满覆盖`
                    : '—'}
                </span>
                <span className="text-[var(--border-strong)]">·</span>
                <span className="inline-flex items-center gap-1.5 font-mono tabular-nums">
                  <ThroughputSparkline
                    values={activeBookId ? (speedHistoryByBook[activeBookId] ?? []) : []}
                    running={workbench?.status === 'running'}
                  />
                  <span
                    className={
                      workbench?.status === 'running'
                        ? 'font-medium text-[var(--accent)]'
                        : workbench?.status === 'paused'
                          ? 'text-[var(--danger)]'
                          : 'text-[var(--ink-muted)]'
                    }
                  >
                    {workbench?.status === 'running'
                      ? `${Math.round(workbench.blocks_per_minute)}段/分${formatEta(workbench.eta_seconds) ? ` · ${formatEta(workbench.eta_seconds)}` : ''}`
                      : workbench?.status === 'ready'
                        ? '全书已就绪'
                        : workbench?.status === 'paused'
                          ? workbench.active_job?.pause_reason || '已暂停'
                          : workbench?.status === 'partial'
                            ? '部分已译'
                            : '待启动'}
                  </span>
                </span>
                {workbench && (
                  <>
                    <span className="hidden text-[var(--border-strong)] xl:inline">·</span>
                    <span className="hidden font-mono text-[10.5px] tabular-nums text-[var(--ink-muted)] xl:inline">
                      {formatTokens(workbench.actual_input_tokens + workbench.actual_output_tokens)}/
                      {formatTokens(workbench.estimated_tokens)} tok
                      {workbench.translate_model ? ` · ${workbench.translate_model}` : ''}
                    </span>
                  </>
                )}
              </div>
            </div>

            <div className="flex shrink-0 items-center gap-1.5">
              {workbench && workbench.failed_blocks_count > 0 && (
                <button
                  type="button"
                  onClick={() =>
                    setRightSurface((s) => (s === 'exceptions' ? 'manuscript' : 'exceptions'))
                  }
                  className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 font-mono text-[11px] font-semibold transition ${
                    rightSurface === 'exceptions'
                      ? 'bg-[var(--danger)] text-white'
                      : 'bg-[var(--danger-soft)] text-[var(--danger)] hover:brightness-95'
                  }`}
                >
                  <AlertTriangle className="h-3 w-3" />
                  {workbench.failed_blocks_count} 异常
                </button>
              )}

              {activeBookSummary && (
                <button
                  type="button"
                  onClick={() =>
                    navigate({ to: '/read/$bookId', params: { bookId: activeBookSummary.id } })
                  }
                  className="inline-flex items-center gap-1 rounded border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2 py-0.5 text-[11.5px] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
                >
                  <BookOpen className="h-3 w-3" />
                  去前台阅读
                </button>
              )}

              {/* Overflow `···` menu (metadata/cover/delete) */}
              {activeBookSummary && (
                <div ref={overflowMenuRef} className="relative">
                  <button
                    type="button"
                    title="书籍管理"
                    onClick={() => setOverflowOpen((v) => !v)}
                    className="inline-flex h-6 w-6 items-center justify-center rounded border border-[var(--border-hairline)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
                  >
                    <MoreHorizontal className="h-3.5 w-3.5" />
                  </button>
                  {overflowOpen && (
                    <div className="absolute right-0 top-7 z-30 w-[164px] rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] py-1 shadow-lg">
                      <button
                        type="button"
                        onClick={() => {
                          setOverflowOpen(false);
                          onEditBook(activeBookSummary.id);
                        }}
                        className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[12px] text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)]"
                      >
                        <Pencil className="h-3.5 w-3.5 text-[var(--ink-secondary)]" />
                        编辑元数据 / 封面
                      </button>
                      <div className="my-1 border-t border-[var(--border-hairline)]" />
                      <button
                        type="button"
                        onClick={() => {
                          setOverflowOpen(false);
                          onDeleteBook(activeBookSummary);
                        }}
                        className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[12px] text-[var(--danger)] hover:bg-[var(--danger-soft)]"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        删除书籍
                      </button>
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>

          {/* Proportional Chapter Coverage Skyline */}
          {bodyChapters.length > 0 && (
            <div className="mt-2 border-t border-[var(--border-hairline)]/65 pt-2">
              <div
                className="flex items-end gap-1 overflow-x-auto pb-0.5"
                onMouseLeave={() => setHoveredSegHref(null)}
              >
                {bodyChapters.map((ch, idx) => {
                  const total = Math.max(1, ch.total_blocks);
                  const pct = Math.round((ch.completed_blocks / total) * 100);
                  const isFocused =
                    focusedChapter?.spine_href === ch.spine_href &&
                    rightSurface === 'manuscript';
                  const isHovered = hoveredSegHref === ch.spine_href;

                  return (
                    <button
                      key={ch.spine_href}
                      type="button"
                      style={{ flexGrow: total, flexBasis: 0 }}
                      onMouseEnter={() => setHoveredSegHref(ch.spine_href)}
                      onClick={() => {
                        if (!workbench) return;
                        setChapterHrefByBook((prev) => ({
                          ...prev,
                          [workbench.book_id]: ch.spine_href,
                        }));
                        setRightSurface('manuscript');
                      }}
                      className={`flex min-w-[32px] flex-col rounded-[3px] px-1 py-1 text-left transition ${
                        isFocused
                          ? 'bg-[var(--bg-surface)] shadow-xs ring-1 ring-[var(--accent)]/55'
                          : isHovered
                            ? 'bg-[var(--bg-surface)]/80 ring-1 ring-[var(--border-strong)]'
                            : 'hover:bg-[var(--bg-surface)]/60'
                      }`}
                    >
                      <div className="mb-1 flex items-center justify-between gap-0.5 font-mono text-[9.5px] leading-none tabular-nums">
                        <span
                          className={
                            isFocused
                              ? 'font-semibold text-[var(--accent)]'
                              : 'text-[var(--ink-muted)]'
                          }
                        >
                          C{idx + 1}
                        </span>
                        <span
                          className={
                            ch.failed_blocks > 0
                              ? 'font-semibold text-[var(--danger)]'
                              : pct === 100
                                ? 'text-[var(--success)]'
                                : ch.status === 'running'
                                  ? 'font-medium text-[var(--accent)]'
                                  : 'text-[var(--ink-muted)]/75'
                          }
                        >
                          {ch.failed_blocks > 0 ? `!${ch.failed_blocks}` : `${pct}%`}
                        </span>
                      </div>
                      <PositionalChapterBar
                        blockStates={ch.block_states}
                        status={ch.status}
                        batchSize={workbench?.batch_size ?? 24}
                        height={9}
                      />
                    </button>
                  );
                })}
              </div>

              {/* Live Inspector Caption */}
              <div className="mt-1 flex items-center justify-between font-mono text-[10px] tabular-nums text-[var(--ink-muted)]">
                {(() => {
                  const target =
                    bodyChapters.find((c) => c.spine_href === hoveredSegHref) ?? focusedChapter;
                  if (!target || target.auto_skip) {
                    return (
                      <span>按章篇幅比例切分 · 细竖线为批次边界 · 悬停检视 / 点击跳章</span>
                    );
                  }
                  const idx = bodyChapters.findIndex((c) => c.spine_href === target.spine_href);
                  const pct = Math.round(
                    (target.completed_blocks / Math.max(1, target.total_blocks)) * 100,
                  );
                  const batches = Math.max(
                    1,
                    Math.ceil(target.total_blocks / Math.max(4, workbench?.batch_size ?? 24)),
                  );
                  return (
                    <span className="truncate text-[var(--ink-secondary)]">
                      <strong className="text-[var(--ink-primary)]">
                        C{idx + 1} · {stripChapterPrefix(target.title)}
                      </strong>{' '}
                      · 覆盖 {target.completed_blocks}/{target.total_blocks} 段（{pct}%）· 约{' '}
                      {batches} 批
                      {target.failed_blocks > 0 ? ` · 含 ${target.failed_blocks} 处异常` : ''}
                      {target.batching_blocks > 0
                        ? ` · 批翻中 ${target.batching_blocks} 段`
                        : ''}
                    </span>
                  );
                })()}
                <span className="hidden shrink-0 items-center gap-2.5 sm:inline-flex">
                  <span className="inline-flex items-center gap-1">
                    <span className="h-[6px] w-[6px] rounded-[1px] bg-[var(--success)]" />
                    满覆盖
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <span className="h-[6px] w-[6px] rounded-[1px] bg-[var(--accent)]" />
                    已译
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <span className="lecto-batch-stripe h-[6px] w-[10px] rounded-[1px]" />
                    批翻中
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <span className="h-[6px] w-[6px] rounded-[1px] bg-[var(--danger)]" />
                    异常位点
                  </span>
                </span>
              </div>
            </div>
          )}
        </div>

        {/* Main Right Scroll Surface */}
        <div className="flex-1 overflow-y-auto">
          {workbenchError ? (
            <div className="p-8 text-center text-[13px] text-[var(--danger)]">
              加载书籍翻译工作台失败：{(workbenchError as Error).message}
            </div>
          ) : rightSurface === 'brief' && workbench ? (
            <BriefAndGlossarySurface
              workbench={workbench}
              glossary={glossary}
              glossaryLoading={glossaryLoading}
              briefDraft={briefDraft}
              onBriefDraftChange={setBriefDraft}
              savingBrief={saveBriefMut.isPending}
              onSaveBrief={() =>
                saveBriefMut.mutate({ bookId: workbench.book_id, description: briefDraft })
              }
              allowSameLang={allowSameLang}
              onAllowSameLangChange={setAllowSameLang}
              extracting={extractGlossaryMut.isPending}
              onExtractGlossary={() => extractGlossaryMut.mutate(workbench.book_id)}
              confirmingAll={confirmAllProposedMut.isPending}
              onConfirmAllProposed={() => confirmAllProposedMut.mutate(workbench.book_id)}
              newTermSrc={newTermSrc}
              newTermTgt={newTermTgt}
              newTermNote={newTermNote}
              onNewTermSrc={setNewTermSrc}
              onNewTermTgt={setNewTermTgt}
              onNewTermNote={setNewTermNote}
              addingTerm={addTermMut.isPending}
              onAddTerm={() => {
                if (!newTermSrc.trim() || !newTermTgt.trim()) return;
                addTermMut.mutate({
                  bookId: workbench.book_id,
                  source_term: newTermSrc.trim(),
                  target_term: newTermTgt.trim(),
                  note: newTermNote.trim(),
                });
              }}
              onUpdateTerm={(termId, patch) =>
                updateTermMut.mutate({ bookId: workbench.book_id, termId, ...patch })
              }
              onDeleteTerm={(termId) =>
                deleteTermMut.mutate({ bookId: workbench.book_id, termId })
              }
              onOpenAiTab={onOpenAiTab}
              onBackToManuscript={() => setRightSurface('manuscript')}
              onTrialFirstChapter={() => {
                const firstTodo =
                  bodyChapters.find((c) => c.status !== 'completed') ?? bodyChapters[0];
                if (firstTodo) {
                  setChapterHrefByBook((prev) => ({
                    ...prev,
                    [workbench.book_id]: firstTodo.spine_href,
                  }));
                  launchSelected([firstTodo.spine_href], false);
                }
              }}
            />
          ) : rightSurface === 'exceptions' && workbench ? (
            <div className="mx-auto max-w-[840px] space-y-4 px-5 py-5 pb-20">
              <div className="flex items-center justify-between border-b border-[var(--border-hairline)] pb-2.5">
                <div>
                  <h2 className="font-editorial text-[19px] font-semibold">异常段落收件箱</h2>
                  <p className="text-[12px] text-[var(--ink-muted)]">
                    仅列含异常段落的章节；可整体重排，或点进章节带前后文上下文重试单段。
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  {workbench.active_job &&
                    (workbench.active_job.status === 'completed_with_errors' ||
                      workbench.active_job.status === 'paused') && (
                      <button
                        type="button"
                        disabled={retryFailedJobMut.isPending}
                        onClick={() => retryFailedJobMut.mutate(workbench.active_job!.id)}
                        className="inline-flex items-center gap-1 rounded-md border border-[var(--danger)]/40 bg-[var(--danger-soft)] px-2.5 py-1 text-[12px] font-medium text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white"
                      >
                        <RotateCcw className="h-3 w-3" />
                        整书重试失败段
                      </button>
                    )}
                  <button
                    type="button"
                    onClick={() => setRightSurface('manuscript')}
                    className="rounded border border-[var(--border-hairline)] px-2.5 py-1 text-[12px] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
                  >
                    返回书稿
                  </button>
                </div>
              </div>

              {failedChapters.length === 0 ? (
                <div className="py-12 text-center text-[13px] text-[var(--success)]">
                  当前全书无异常段落。
                </div>
              ) : (
                <div className="divide-y divide-[var(--border-hairline)] rounded-lg border border-[var(--danger)]/25 bg-[var(--danger-soft)]/30">
                  {failedChapters.map((ch) => (
                    <div
                      key={ch.spine_href}
                      className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
                    >
                      <div>
                        <div className="text-[13px] font-medium text-[var(--ink-primary)]">
                          {ch.title}
                        </div>
                        <div className="mt-0.5 font-mono text-[11px] text-[var(--danger)]">
                          含 {ch.failed_blocks} 处异常 · 已覆盖 {ch.completed_blocks}/
                          {ch.total_blocks} 段
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() => {
                          setChapterHrefByBook((prev) => ({
                            ...prev,
                            [workbench.book_id]: ch.spine_href,
                          }));
                          setRightSurface('manuscript');
                        }}
                        className="rounded-md border border-[var(--danger)]/40 bg-[var(--bg-surface)] px-3 py-1 text-[12px] font-medium text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white"
                      >
                        进入本章排查重试
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          ) : (
            <ManuscriptProofSurface
              workbench={workbench ?? null}
              chapter={focusedChapter}
              proof={chapterProof ?? null}
              loading={proofLoading}
              glossary={glossary}
              layout={proofLayout}
              showTerms={showTerms}
              showPendingTail={showPendingTail}
              retryingKey={retryingKey}
              editingTerm={editingTerm}
              editingTermDraft={editingTermDraft}
              firstFailedRef={firstFailedRef}
              onLayoutChange={setProofLayout}
              onShowTermsChange={setShowTerms}
              onTogglePendingTail={() => setShowPendingTail((v) => !v)}
              onClickTerm={(t) => {
                setEditingTerm(t);
                setEditingTermDraft(t.target_term);
              }}
              onEditingTermDraftChange={setEditingTermDraft}
              onSaveEditingTerm={() => {
                if (!editingTerm || !activeBookId || !editingTermDraft.trim()) return;
                updateTermMut.mutate({
                  bookId: activeBookId,
                  termId: editingTerm.id,
                  target_term: editingTermDraft.trim(),
                });
              }}
              onToggleLockEditingTerm={() => {
                if (!editingTerm || !activeBookId) return;
                const nextStatus: GlossaryStatus =
                  editingTerm.status === 'locked' ? 'confirmed' : 'locked';
                updateTermMut.mutate({
                  bookId: activeBookId,
                  termId: editingTerm.id,
                  status: nextStatus,
                });
              }}
              onCloseEditingTerm={() => setEditingTerm(null)}
              onRetryBlock={(blockIndex) => {
                if (!activeBookId || !focusedChapter) return;
                retryBlockMut.mutate({
                  bookId: activeBookId,
                  spineHref: focusedChapter.spine_href,
                  blockIndex,
                });
              }}
              onTranslateThisChapter={() => {
                if (!focusedChapter) return;
                launchSelected([focusedChapter.spine_href], false);
              }}
              onOpenBrief={() => setRightSurface('brief')}
            />
          )}
        </div>
      </main>
    </div>
  );
}

// ============================================================================
// Sub-Surface 1: High-Density Editorial Bilingual Proof Manuscript
// ============================================================================

function ManuscriptProofSurface({
  workbench,
  chapter,
  proof,
  loading,
  glossary,
  layout,
  showTerms,
  showPendingTail,
  retryingKey,
  editingTerm,
  editingTermDraft,
  firstFailedRef,
  onLayoutChange,
  onShowTermsChange,
  onTogglePendingTail,
  onClickTerm,
  onEditingTermDraftChange,
  onSaveEditingTerm,
  onToggleLockEditingTerm,
  onCloseEditingTerm,
  onRetryBlock,
  onTranslateThisChapter,
  onOpenBrief,
}: {
  workbench: AdminBookWorkbenchDto | null;
  chapter: AdminWorkbenchChapterDto | null;
  proof: AdminChapterProofDto | null;
  loading: boolean;
  glossary: GlossaryTermDto[];
  layout: 'facing' | 'interleaved';
  showTerms: boolean;
  showPendingTail: boolean;
  retryingKey: string | null;
  editingTerm: GlossaryTermDto | null;
  editingTermDraft: string;
  firstFailedRef: React.RefObject<HTMLDivElement | null>;
  onLayoutChange: (l: 'facing' | 'interleaved') => void;
  onShowTermsChange: (v: boolean) => void;
  onTogglePendingTail: () => void;
  onClickTerm: (t: GlossaryTermDto) => void;
  onEditingTermDraftChange: (v: string) => void;
  onSaveEditingTerm: () => void;
  onToggleLockEditingTerm: () => void;
  onCloseEditingTerm: () => void;
  onRetryBlock: (blockIndex: number) => void;
  onTranslateThisChapter: () => void;
  onOpenBrief: () => void;
}) {
  if (!workbench || !chapter) {
    return (
      <div className="flex h-full items-center justify-center p-10 text-[13px] text-[var(--ink-muted)]">
        <Loader2 className="mr-2 h-4 w-4 animate-spin" />
        正在加载书籍出版工作台…
      </div>
    );
  }

  if (chapter.auto_skip) {
    return (
      <div className="flex h-full items-center justify-center p-10 text-center text-[13px] text-[var(--ink-muted)]">
        当前为非正文页（{chapter.skip_reason || '已自动跳过'}），请在左侧目录或顶部覆盖带选择正文章节。
      </div>
    );
  }

  const totalCount = proof?.total_blocks ?? chapter.total_blocks;
  const doneCount = proof?.completed_blocks ?? chapter.completed_blocks;
  const failedCount = proof?.failed_blocks ?? chapter.failed_blocks;
  const batchingCount = proof?.batching_blocks ?? chapter.batching_blocks;
  const pendingCount = Math.max(0, totalCount - doneCount - failedCount - batchingCount);
  const coveragePct = totalCount > 0 ? Math.round((doneCount / totalCount) * 100) : 0;
  const totalBatches = Math.max(1, Math.ceil(totalCount / Math.max(4, workbench.batch_size)));

  const paragraphs = proof?.paragraphs ?? [];
  const firstFailedIndex = paragraphs.find((p) => p.status === 'failed')?.block_index ?? -1;
  const batchingParas = paragraphs.filter((p) => p.status === 'batching');
  const hasVisibleContent =
    paragraphs.some((p) => p.status === 'translated' || p.status === 'failed') ||
    batchingParas.length > 0;

  const matchedTerms = useMemo(() => {
    if (paragraphs.length === 0 || glossary.length === 0) return [];
    const joined = paragraphs.map((p) => p.source.toLowerCase()).join(' ');
    return glossary.filter(
      (g) => g.status !== 'proposed' && g.source_term.trim() && joined.includes(g.source_term.toLowerCase()),
    );
  }, [paragraphs, glossary]);

  return (
    <div className="mx-auto w-full px-5 py-4 pb-20">
      <div className={`mx-auto ${layout === 'facing' ? 'max-w-[1160px]' : 'max-w-[800px]'}`}>
        {/* Compact Editorial Chapter Masthead */}
        <header className="border-b border-[var(--border-hairline)] pb-3">
          <div className="flex flex-wrap items-center justify-between gap-2.5">
            <div className="flex min-w-0 flex-wrap items-baseline gap-2.5">
              <h2 className="font-editorial text-[19px] font-semibold leading-snug text-[var(--ink-primary)]">
                {chapter.title}
              </h2>
              <span className="font-mono text-[11px] tabular-nums text-[var(--ink-muted)]">
                {doneCount}/{totalCount} 段 · {coveragePct}% · 约 {totalBatches} 批
              </span>
              {failedCount > 0 && (
                <button
                  type="button"
                  onClick={() =>
                    firstFailedRef.current?.scrollIntoView({ behavior: 'smooth', block: 'center' })
                  }
                  className="inline-flex items-center gap-1 rounded bg-[var(--danger-soft)] px-1.5 py-0.5 font-mono text-[10.5px] font-semibold text-[var(--danger)] hover:brightness-95"
                >
                  <AlertTriangle className="h-2.5 w-2.5" />
                  {failedCount} 处异常 · 定位
                </button>
              )}
            </div>

            <div className="flex items-center gap-1.5 text-[11px]">
              {pendingCount > 0 && workbench.status !== 'running' && (
                <button
                  type="button"
                  onClick={onTranslateThisChapter}
                  className="inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium transition hover:opacity-90"
                  style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                >
                  <Play className="h-2.5 w-2.5" />
                  {doneCount > 0 ? `补翻本章 ${pendingCount} 段` : `翻译本章`}
                </button>
              )}
              <button
                type="button"
                onClick={() => onLayoutChange(layout === 'facing' ? 'interleaved' : 'facing')}
                className="inline-flex items-center gap-1 rounded border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2 py-0.5 text-[var(--ink-secondary)] transition hover:text-[var(--ink-primary)]"
              >
                {layout === 'facing' ? (
                  <>
                    <Columns2 className="h-3 w-3" />
                    对开书页
                  </>
                ) : (
                  <>
                    <Rows2 className="h-3 w-3" />
                    段间双语
                  </>
                )}
              </button>
              <button
                type="button"
                onClick={() => onShowTermsChange(!showTerms)}
                className={`rounded border px-2 py-0.5 transition ${
                  showTerms
                    ? 'border-[var(--accent)]/40 bg-[var(--accent-soft)] font-medium text-[var(--accent)]'
                    : 'border-[var(--border-hairline)] bg-[var(--bg-surface)] text-[var(--ink-secondary)]'
                }`}
              >
                术语标注
              </button>
            </div>
          </div>

          <div className="mt-2">
            <PositionalChapterBar
              blockStates={chapter.block_states}
              status={chapter.status}
              batchSize={workbench.batch_size}
              height={4}
            />
          </div>

          {/* Single-line Consistency Provenance Ribbon */}
          <div className="mt-2 flex flex-wrap items-center justify-between gap-2 rounded-md bg-[var(--bg-sidebar)]/65 px-2.5 py-1.5 text-[11.5px] text-[var(--ink-secondary)]">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
              <span className="font-medium text-[var(--ink-primary)]">一致性语境</span>
              <span className="text-[var(--ink-muted)]">·</span>
              <span>整章只读原文前缀(Cache) + 前5段滑窗 + ~1.6K tok 跨语种微批</span>
              {workbench.description.trim() && (
                <>
                  <span className="text-[var(--ink-muted)]">·</span>
                  <span className="text-[var(--success)]">已注入本书定调</span>
                </>
              )}
              {matchedTerms.length > 0 && (
                <>
                  <span className="text-[var(--ink-muted)]">·</span>
                  <span className="inline-flex flex-wrap items-center gap-1">
                    {matchedTerms.slice(0, 4).map((t) => (
                      <button
                        key={t.id}
                        type="button"
                        onClick={() => onClickTerm(t)}
                        className="inline-flex items-center gap-0.5 rounded bg-[var(--bg-surface)] px-1.5 py-0.2 text-[10.5px] text-[var(--ink-primary)] hover:text-[var(--accent)]"
                      >
                        {t.status === 'locked' && (
                          <Lock className="h-2.5 w-2.5 text-[var(--accent)]" />
                        )}
                        {t.target_term}
                      </button>
                    ))}
                    {matchedTerms.length > 4 && (
                      <span className="text-[10.5px] text-[var(--ink-muted)]">
                        +{matchedTerms.length - 4}
                      </span>
                    )}
                  </span>
                </>
              )}
            </div>
            <button
              type="button"
              onClick={onOpenBrief}
              className="shrink-0 text-[11px] text-[var(--accent)] hover:underline"
            >
              管理定调/术语
            </button>
          </div>
        </header>

        {/* Inline Glossary Quick-Edit Bar (only on clicking underlined term) */}
        {editingTerm && (
          <div className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-md border border-[var(--accent)]/40 bg-[var(--accent-soft)]/50 px-3 py-2 text-[12px]">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-medium text-[var(--ink-primary)]">
                {editingTerm.source_term}
              </span>
              <span className="text-[var(--ink-muted)]">→</span>
              <input
                value={editingTermDraft}
                onChange={(e) => onEditingTermDraftChange(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') onSaveEditingTerm();
                }}
                className="w-[150px] rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2 py-0.5 text-[12px] outline-none focus:border-[var(--accent)]"
              />
              <button
                type="button"
                onClick={onSaveEditingTerm}
                className="rounded px-2 py-0.5 text-[11px] font-medium"
                style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
              >
                保存译名
              </button>
              <button
                type="button"
                onClick={onToggleLockEditingTerm}
                className="inline-flex items-center gap-1 rounded-full bg-[var(--bg-surface)] px-2 py-0.5 text-[11px] font-medium text-[var(--accent)] shadow-xs"
              >
                <Lock className="h-2.5 w-2.5" />
                {editingTerm.status === 'locked' ? '已锁定（点此解除）' : '锁定译名（译后校验）'}
              </button>
            </div>
            <button
              type="button"
              onClick={onCloseEditingTerm}
              className="rounded p-1 text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        )}

        {/* Manuscript Body */}
        {loading && !proof ? (
          <div className="flex items-center justify-center gap-2 py-16 text-[13px] text-[var(--ink-muted)]">
            <Loader2 className="h-4 w-4 animate-spin" />
            正在读取本章书稿…
          </div>
        ) : !hasVisibleContent ? (
          <div className="py-14 text-center">
            <p className="font-editorial text-[16px] text-[var(--ink-secondary)]">
              本章尚待翻译（共 {totalCount} 段 · 预计分 {totalBatches} 个上下文批次）
            </p>
            <p className="mt-1.5 text-[12.5px] text-[var(--ink-muted)]">
              建议先确认本书定调并提取锁定核心专名，再试翻本章进行自然双语抽检。
            </p>
            <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
              <button
                type="button"
                onClick={onOpenBrief}
                className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px] text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)]"
              >
                <Sparkles className="h-3.5 w-3.5 text-[var(--accent)]" />
                先设风格与术语
              </button>
              <button
                type="button"
                onClick={onTranslateThisChapter}
                className="inline-flex items-center gap-1.5 rounded-md px-3.5 py-1.5 text-[12.5px] font-medium transition hover:opacity-90"
                style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
              >
                <Play className="h-3.5 w-3.5" />
                试翻本章
              </button>
            </div>
          </div>
        ) : (
          <article className="mt-4 divide-y divide-[var(--border-hairline)]/45">
            {paragraphs.map((p) => {
              if (p.status === 'pending' || p.status === 'batching') return null;
              const isRetrying = retryingKey === `${chapter.spine_href}:${p.block_index}`;

              if (p.status === 'failed') {
                return (
                  <div
                    key={p.block_index}
                    ref={p.block_index === firstFailedIndex ? firstFailedRef : undefined}
                    className="my-2 rounded-r-md border-l-2 border-[var(--danger)] bg-[var(--danger-soft)]/55 px-3.5 py-2.5"
                  >
                    <div
                      className={
                        layout === 'facing'
                          ? 'grid grid-cols-1 gap-2 md:grid-cols-[24px_1fr_1fr] md:gap-5'
                          : 'space-y-2'
                      }
                    >
                      {layout === 'facing' && (
                        <span className="pt-0.5 font-mono text-[10px] font-semibold text-[var(--danger)]">
                          ¶{p.block_index + 1}
                        </span>
                      )}
                      <p className="font-editorial m-0 text-[13.5px] leading-[1.64] text-[var(--ink-primary)]">
                        {p.source}
                      </p>
                      <div className="flex flex-col justify-between gap-2">
                        <div className="flex items-start gap-1.5 text-[12px] text-[var(--danger)]">
                          <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                          <span>{p.error_reason || '段落翻译异常'}</span>
                        </div>
                        <div>
                          <button
                            type="button"
                            disabled={isRetrying}
                            onClick={() => onRetryBlock(p.block_index)}
                            className="inline-flex items-center gap-1.5 rounded border border-[var(--danger)]/40 bg-[var(--bg-surface)] px-2.5 py-1 text-[11px] font-medium text-[var(--danger)] transition hover:bg-[var(--danger)] hover:text-white disabled:opacity-60"
                          >
                            <RotateCcw
                              className={`h-3 w-3 ${isRetrying ? 'animate-spin' : ''}`}
                            />
                            {isRetrying ? '正携前后文重试…' : '带上下文重试此段'}
                          </button>
                        </div>
                      </div>
                    </div>
                  </div>
                );
              }

              return (
                <div
                  key={p.block_index}
                  className={
                    layout === 'facing'
                      ? 'group grid grid-cols-1 gap-1.5 py-2.5 md:grid-cols-[24px_1fr_1fr] md:gap-5'
                      : 'group space-y-1 py-2.5'
                  }
                >
                  {layout === 'facing' && (
                    <span className="hidden select-none pt-0.5 font-mono text-[10px] tabular-nums text-[var(--ink-muted)]/55 md:inline">
                      ¶{p.block_index + 1}
                    </span>
                  )}
                  <p
                    className={`font-editorial m-0 text-[13.5px] leading-[1.64] text-[var(--ink-primary)] ${
                      layout === 'facing'
                        ? 'md:border-r md:border-[var(--border-hairline)]/60 md:pr-5'
                        : ''
                    }`}
                  >
                    <EditorialText
                      text={p.source}
                      glossary={glossary}
                      field="source"
                      enabled={showTerms}
                      onClickTerm={onClickTerm}
                    />
                  </p>
                  <div className="relative">
                    <p
                      className={`m-0 text-[13.5px] leading-[1.68] ${
                        layout === 'facing'
                          ? 'text-[var(--ink-primary)]'
                          : 'text-[var(--ink-secondary)]'
                      }`}
                    >
                      <EditorialText
                        text={p.translated || ''}
                        glossary={glossary}
                        field="target"
                        enabled={showTerms}
                        onClickTerm={onClickTerm}
                      />
                    </p>
                    <button
                      type="button"
                      disabled={isRetrying}
                      onClick={() => onRetryBlock(p.block_index)}
                      title="自动带入整章只读原文 + 前 5 段已译 + 本书定调与命中术语重翻"
                      className="pointer-events-none absolute -right-1 -top-1 rounded border border-[var(--border-hairline)] bg-[var(--bg-surface)]/95 px-1.5 py-0.5 text-[10px] text-[var(--ink-muted)] opacity-0 shadow-xs transition hover:border-[var(--accent)] hover:text-[var(--accent)] group-hover:pointer-events-auto group-hover:opacity-100 disabled:opacity-70"
                    >
                      {isRetrying ? '重翻中…' : '带上下文重翻'}
                    </button>
                  </div>
                </div>
              );
            })}

            {/* Live Context-Aware Batch Frontier */}
            {batchingParas.length > 0 && (
              <div className="mt-3 overflow-hidden rounded-md border border-[var(--accent)]/30 bg-[var(--accent-soft)]/30">
                <div className="lecto-batch-stripe h-[3px] w-full" />
                <div className="px-3.5 py-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
                    <span className="inline-flex items-center gap-1.5 font-medium text-[var(--accent)]">
                      <span className="lecto-pulse-dot !h-1.5 !w-1.5" />
                      {batchingParas.length === 1
                        ? `正在翻译 ¶${batchingParas[0].block_index + 1}（单段补翻/长段）`
                        : `连贯批翻中（¶${batchingParas[0].block_index + 1}–¶${batchingParas[batchingParas.length - 1].block_index + 1}，共 ${batchingParas.length} 段合并请求）`}
                    </span>
                    <span className="flex flex-wrap items-center gap-1 font-mono text-[10.5px] text-[var(--ink-muted)]">
                      <span className="rounded bg-[var(--bg-surface)] px-1.5 py-0.2">
                        整章只读语境
                      </span>
                      <span className="rounded bg-[var(--bg-surface)] px-1.5 py-0.2">
                        前5段滑窗
                      </span>
                      {matchedTerms.length > 0 && (
                        <span className="rounded bg-[var(--bg-surface)] px-1.5 py-0.2">
                          术语×{matchedTerms.length}
                        </span>
                      )}
                    </span>
                  </div>
                  <p className="font-editorial mt-1.5 line-clamp-2 text-[13px] leading-[1.6] text-[var(--ink-muted)]">
                    {batchingParas[0].source}
                  </p>
                </div>
              </div>
            )}

            {/* Untranslated Tail 收口 */}
            {pendingCount > 0 && batchingParas.length === 0 && (
              <div className="mt-4 rounded-lg border border-dashed border-[var(--border-strong)] bg-[var(--bg-canvas)]/70 px-4 py-3">
                <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
                  <span className="text-[var(--ink-secondary)]">
                    本章余下 <strong>{pendingCount}</strong> 段尚未翻译（预计{' '}
                    {Math.ceil(pendingCount / Math.max(4, workbench.batch_size))} 个上下文批次）
                  </span>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={onTogglePendingTail}
                      className="text-[11.5px] text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
                    >
                      {showPendingTail ? '收起未译原文' : '预览未译原文'}
                    </button>
                    <button
                      type="button"
                      onClick={onTranslateThisChapter}
                      className="inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[11.5px] font-medium"
                      style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                    >
                      <Play className="h-3 w-3" />
                      续翻本章余文
                    </button>
                  </div>
                </div>
                {showPendingTail && (
                  <div className="mt-3 space-y-2.5 border-t border-[var(--border-hairline)] pt-3">
                    {paragraphs
                      .filter((p) => p.status === 'pending')
                      .slice(0, 12)
                      .map((p) => (
                        <p
                          key={p.block_index}
                          className="font-editorial m-0 text-[13px] leading-[1.62] text-[var(--ink-muted)]"
                        >
                          {p.source}
                        </p>
                      ))}
                  </div>
                )}
              </div>
            )}
          </article>
        )}
      </div>
    </div>
  );
}

// ============================================================================
// Sub-Surface 2: Book Brief & Real 3-State Glossary Editor
// ============================================================================

function BriefAndGlossarySurface({
  workbench,
  glossary,
  glossaryLoading,
  briefDraft,
  onBriefDraftChange,
  savingBrief,
  onSaveBrief,
  allowSameLang,
  onAllowSameLangChange,
  extracting,
  onExtractGlossary,
  confirmingAll,
  onConfirmAllProposed,
  newTermSrc,
  newTermTgt,
  newTermNote,
  onNewTermSrc,
  onNewTermTgt,
  onNewTermNote,
  addingTerm,
  onAddTerm,
  onUpdateTerm,
  onDeleteTerm,
  onOpenAiTab,
  onBackToManuscript,
  onTrialFirstChapter,
}: {
  workbench: AdminBookWorkbenchDto;
  glossary: GlossaryTermDto[];
  glossaryLoading: boolean;
  briefDraft: string;
  onBriefDraftChange: (v: string) => void;
  savingBrief: boolean;
  onSaveBrief: () => void;
  allowSameLang: boolean;
  onAllowSameLangChange: (v: boolean) => void;
  extracting: boolean;
  onExtractGlossary: () => void;
  confirmingAll: boolean;
  onConfirmAllProposed: () => void;
  newTermSrc: string;
  newTermTgt: string;
  newTermNote: string;
  onNewTermSrc: (v: string) => void;
  onNewTermTgt: (v: string) => void;
  onNewTermNote: (v: string) => void;
  addingTerm: boolean;
  onAddTerm: () => void;
  onUpdateTerm: (termId: string, patch: { target_term?: string; status?: GlossaryStatus }) => void;
  onDeleteTerm: (termId: string) => void;
  onOpenAiTab: () => void;
  onBackToManuscript: () => void;
  onTrialFirstChapter: () => void;
}) {
  const proposedCount = glossary.filter((g) => g.status === 'proposed').length;
  const [draftTargets, setDraftTargets] = useState<Record<string, string>>({});

  return (
    <div className="mx-auto max-w-[980px] px-5 py-5 pb-20">
      <div className="mb-5 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-hairline)] pb-3">
        <div>
          <h2 className="font-editorial text-[19px] font-semibold text-[var(--ink-primary)]">
            译前定调与全书术语表
          </h2>
          <p className="text-[12px] text-[var(--ink-muted)]">
            本书简介与锁定术语会随每批请求自动注入，不破坏已有译文缓存。
          </p>
        </div>
        <button
          type="button"
          onClick={onBackToManuscript}
          className="rounded-md border border-[var(--border-hairline)] px-3 py-1 text-[12px] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
        >
          回到双语书稿
        </button>
      </div>

      <div className="grid grid-cols-1 gap-7 lg:grid-cols-[1fr_1.2fr]">
        {/* Left: Book Brief + Consistency Strategy */}
        <section className="space-y-4">
          <div>
            <h3 className="text-[13px] font-semibold text-[var(--ink-primary)]">
              本书语境定调（注入 `&lt;book_context&gt;`）
            </h3>
            <p className="mt-0.5 text-[11.5px] text-[var(--ink-muted)]">
              保存至书籍简介字段，每批翻译都会携带书名、章节标题与前 300 字定调说明。
            </p>
          </div>

          <div className="flex flex-wrap gap-1.5">
            {BRIEF_TEMPLATES.map((tpl) => (
              <button
                key={tpl.label}
                type="button"
                onClick={() => onBriefDraftChange(tpl.text)}
                className="rounded-full border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-0.5 text-[11.5px] text-[var(--ink-secondary)] transition hover:border-[var(--accent)] hover:text-[var(--accent)]"
              >
                + {tpl.label}
              </button>
            ))}
          </div>

          <textarea
            value={briefDraft}
            onChange={(e) => onBriefDraftChange(e.target.value)}
            rows={4}
            placeholder="简述本书题材、时代背景、人称敬称或文风要求…"
            className="w-full resize-none rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[12.5px] leading-[1.6] outline-none focus:border-[var(--accent)]"
          />

          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              disabled={savingBrief}
              onClick={onSaveBrief}
              className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12px] font-medium hover:bg-[var(--bg-subtle)] disabled:opacity-50"
            >
              {savingBrief && <Loader2 className="h-3 w-3 animate-spin" />}
              保存本书定调
            </button>
            {workbench.status === 'untranslated' && (
              <button
                type="button"
                onClick={onTrialFirstChapter}
                className="inline-flex items-center gap-1.5 rounded-md px-3.5 py-1.5 text-[12px] font-medium"
                style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
              >
                <Play className="h-3 w-3" />
                试翻第 1 章抽检
              </button>
            )}
          </div>

          {workbench.same_language && (
            <label className="flex cursor-pointer items-start gap-2 rounded-md border border-[var(--danger)]/35 bg-[var(--danger-soft)]/50 p-3 text-[12px] text-[var(--danger)]">
              <input
                type="checkbox"
                checked={allowSameLang}
                onChange={(e) => onAllowSameLangChange(e.target.checked)}
                className="mt-0.5 h-3.5 w-3.5 shrink-0"
              />
              <span>
                检测到本书正文为 <strong>{workbench.detected_language_label}</strong>，与目标语种（
                {workbench.target_lang}）一致。勾选以允许强行翻译。
              </span>
            </label>
          )}

          {/* Active Engine Consistency Summary */}
          <div className="space-y-2 border-t border-[var(--border-hairline)] pt-3 text-[12px]">
            <div className="flex items-center justify-between">
              <span className="font-medium text-[var(--ink-secondary)]">当前翻译引擎一致性策略</span>
              <button
                type="button"
                onClick={onOpenAiTab}
                className="text-[11.5px] text-[var(--accent)] hover:underline"
              >
                全局 AI 设置 →
              </button>
            </div>
            <div className="grid grid-cols-3 gap-2 text-[11px]">
              <div className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-2.5 py-2">
                <div className="font-medium text-[var(--ink-primary)]">
                  ~1.6K tok / ≤{workbench.batch_size} 段
                </div>
                <div className="mt-0.5 text-[var(--ink-muted)]">精准输出防偷懒截断</div>
              </div>
              <div className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-2.5 py-2">
                <div className="font-medium text-[var(--ink-primary)]">整章语境 + 滑窗</div>
                <div className="mt-0.5 text-[var(--ink-muted)]">固定前缀吃 Prompt Cache</div>
              </div>
              <div className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-2.5 py-2">
                <div className="font-medium text-[var(--ink-primary)]">机械质检</div>
                <div className="mt-0.5 text-[var(--ink-muted)]">锁定词漂移自动修</div>
              </div>
            </div>
            {workbench.system_prompt && (
              <div className="rounded-md bg-[var(--bg-sidebar)]/65 px-2.5 py-2 text-[11.5px] text-[var(--ink-secondary)]">
                <span className="font-medium text-[var(--ink-primary)]">全局提示词：</span>
                {workbench.system_prompt}
              </div>
            )}
          </div>
        </section>

        {/* Right: Real 3-State Glossary */}
        <section className="flex flex-col space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h3 className="text-[13px] font-semibold text-[var(--ink-primary)]">
                全书术语表（{glossary.length}）
              </h3>
              <p className="mt-0.5 text-[11.5px] text-[var(--ink-muted)]">
                每批仅注入原文命中的条目；<strong>锁定</strong>词条译后零成本校验。
              </p>
            </div>
            <div className="flex items-center gap-1.5">
              {proposedCount > 0 && (
                <button
                  type="button"
                  disabled={confirmingAll}
                  onClick={onConfirmAllProposed}
                  className="rounded border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)] disabled:opacity-50"
                >
                  全部确认 ({proposedCount})
                </button>
              )}
              <button
                type="button"
                disabled={extracting}
                onClick={onExtractGlossary}
                className="inline-flex items-center gap-1 rounded border border-[var(--accent)]/40 bg-[var(--accent-soft)]/70 px-2.5 py-1 text-[11.5px] font-medium text-[var(--accent)] hover:bg-[var(--accent-soft)] disabled:opacity-50"
              >
                {extracting ? (
                  <Loader2 className="h-3 w-3 animate-spin" />
                ) : (
                  <Sparkles className="h-3 w-3" />
                )}
                {extracting ? '正在扫描提取…' : '自动提取全书专名'}
              </button>
            </div>
          </div>

          {/* Add Term Form */}
          <form
            onSubmit={(e) => {
              e.preventDefault();
              onAddTerm();
            }}
            className="grid grid-cols-1 gap-2 border-y border-[var(--border-hairline)] py-2 sm:grid-cols-[1fr_1fr_0.8fr_auto]"
          >
            <input
              value={newTermSrc}
              onChange={(e) => onNewTermSrc(e.target.value)}
              placeholder="英文原词"
              className="bg-transparent px-1 py-1 text-[12px] outline-none placeholder:text-[var(--ink-muted)]"
            />
            <input
              value={newTermTgt}
              onChange={(e) => onNewTermTgt(e.target.value)}
              placeholder="中文定译"
              className="bg-transparent px-1 py-1 text-[12px] outline-none placeholder:text-[var(--ink-muted)]"
            />
            <input
              value={newTermNote}
              onChange={(e) => onNewTermNote(e.target.value)}
              placeholder="备注（可选）"
              className="bg-transparent px-1 py-1 text-[12px] outline-none placeholder:text-[var(--ink-muted)]"
            />
            <button
              type="submit"
              disabled={addingTerm || !newTermSrc.trim() || !newTermTgt.trim()}
              className="inline-flex items-center justify-center gap-1 rounded px-2.5 py-1 text-[11.5px] font-medium disabled:opacity-40"
              style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
            >
              <Plus className="h-3 w-3" />
              添加
            </button>
          </form>

          {glossaryLoading ? (
            <div className="py-8 text-center text-[12px] text-[var(--ink-muted)]">
              正在加载术语表…
            </div>
          ) : glossary.length === 0 ? (
            <div className="rounded-lg border border-dashed border-[var(--border-strong)] bg-[var(--bg-canvas)]/70 px-4 py-6 text-center">
              <div className="text-[12.5px] font-medium text-[var(--ink-primary)]">
                开翻长书前先提取专名表，能显著避免人名与核心概念前后不一
              </div>
              <div className="mt-1 text-[11.5px] text-[var(--ink-muted)]">
                扫描全书高频专名并由模型提议译法，审阅确认后再开翻正文。
              </div>
              <button
                type="button"
                disabled={extracting}
                onClick={onExtractGlossary}
                className="mt-3 inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-[12px] font-medium"
                style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
              >
                <Sparkles className="h-3.5 w-3.5" />
                {extracting ? '正在提取…' : '立即提取候选术语'}
              </button>
            </div>
          ) : (
            <div className="max-h-[380px] divide-y divide-[var(--border-hairline)]/70 overflow-y-auto">
              {glossary.map((term) => {
                const draftVal = draftTargets[term.id] ?? term.target_term;
                const nextStatus: GlossaryStatus =
                  term.status === 'proposed'
                    ? 'confirmed'
                    : term.status === 'confirmed'
                      ? 'locked'
                      : 'confirmed';
                return (
                  <div
                    key={term.id}
                    className="grid grid-cols-[1.1fr_1fr_auto_auto] items-center gap-2 py-2 text-[12.5px]"
                  >
                    <div className="min-w-0">
                      <div className="truncate font-medium text-[var(--ink-primary)]">
                        {term.source_term}
                      </div>
                      {term.note && (
                        <div className="truncate text-[11px] text-[var(--ink-muted)]">
                          {term.note}
                        </div>
                      )}
                    </div>

                    <input
                      value={draftVal}
                      onChange={(e) =>
                        setDraftTargets((prev) => ({ ...prev, [term.id]: e.target.value }))
                      }
                      onBlur={() => {
                        const trimmed = draftVal.trim();
                        if (trimmed && trimmed !== term.target_term) {
                          onUpdateTerm(term.id, { target_term: trimmed });
                        }
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          (e.target as HTMLInputElement).blur();
                        }
                      }}
                      className="min-w-0 border-b border-transparent bg-transparent py-0.5 text-[12.5px] text-[var(--ink-primary)] outline-none hover:border-[var(--border-hairline)] focus:border-[var(--accent)]"
                    />

                    <button
                      type="button"
                      onClick={() => onUpdateTerm(term.id, { status: nextStatus })}
                      title="点击切换：待审 → 已确认 → 锁定"
                      className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium transition ${
                        term.status === 'locked'
                          ? 'bg-[var(--accent-soft)] text-[var(--accent)]'
                          : term.status === 'proposed'
                            ? 'border border-dashed border-[var(--accent)] text-[var(--accent)]'
                            : 'bg-[var(--bg-subtle)] text-[var(--ink-secondary)]'
                      }`}
                    >
                      {term.status === 'locked' ? (
                        <>
                          <Lock className="h-2.5 w-2.5" />
                          锁定
                        </>
                      ) : term.status === 'proposed' ? (
                        '待审'
                      ) : (
                        <>
                          <Check className="h-2.5 w-2.5" />
                          已确认
                        </>
                      )}
                    </button>

                    <button
                      type="button"
                      onClick={() => onDeleteTerm(term.id)}
                      className="rounded p-1 text-[var(--ink-muted)] hover:text-[var(--danger)]"
                      title="删除"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
