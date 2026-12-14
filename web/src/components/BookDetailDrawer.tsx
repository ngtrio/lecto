import { useEffect, useMemo, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import {
  BookOpen,
  Check,
  Download,
  FileDown,
  Lock,
  PauseCircle,
  Pencil,
  Plus,
  Settings,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import {
  api,
  type GlossaryStatus,
  type GlossaryTermDto,
  type HighlightColor,
  type HighlightDto,
  type ShelfDto,
  type TocItem,
  type UserDto,
} from '@/lib/api/client';
import { BookCover } from '@/components/BookCover';
import { MarkdownExportModal } from '@/components/MarkdownExportModal';
import { useUiStore } from '@/stores/uiStore';

interface BookDetailDrawerProps {
  bookId: string | null;
  user: UserDto;
  shelves: ShelfDto[];
  onClose: () => void;
}

const STATUS_LABELS: Record<string, string> = {
  unread: '想读',
  reading: '在读',
  finished: '已读',
};

const HIGHLIGHT_COLORS: {
  id: HighlightColor;
  label: string;
  bar: string;
}[] = [
  { id: 'yellow', label: '暖黄', bar: '#D9A126' },
  { id: 'green', label: '青绿', bar: '#3F9A64' },
  { id: 'blue', label: '雾蓝', bar: '#4A83C8' },
  { id: 'pink', label: '浅莓', bar: '#C96085' },
  { id: 'purple', label: '藕紫', bar: '#8865C9' },
];

function getHighlightBarColor(color: string): string {
  return HIGHLIGHT_COLORS.find((c) => c.id === color)?.bar ?? '#D9A126';
}

function flattenTocMap(items: TocItem[], out: Map<string, { title: string; order: number }>) {
  for (const item of items) {
    const baseHref = item.href.split('#')[0].trim();
    if (baseHref && !out.has(baseHref)) {
      out.set(baseHref, { title: item.title, order: out.size });
    }
    if (item.children && item.children.length > 0) {
      flattenTocMap(item.children, out);
    }
  }
}

function TocTree({
  items,
  cachedSet,
  onSelect,
  depth = 0,
}: {
  items: TocItem[];
  cachedSet: Set<string>;
  onSelect: (href: string) => void;
  depth?: number;
}) {
  return (
    <>
      {items.map((item, idx) => {
        const baseHref = item.href.split('#')[0];
        const isCached = cachedSet.has(baseHref);
        return (
          <div key={`${item.href}-${idx}`}>
            <button
              type="button"
              onClick={() => onSelect(item.href)}
              className="flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-left text-[13.5px] transition hover:bg-[var(--bg-subtle)]"
              style={{ paddingLeft: `${10 + depth * 16}px` }}
            >
              <span className="truncate pr-3 text-[var(--ink-primary)]">{item.title}</span>
              <span className="flex shrink-0 items-center gap-1.5 text-[11.5px] text-[var(--ink-muted)]">
                <span
                  className="inline-block h-[7px] w-[7px] rounded-full"
                  style={
                    isCached
                      ? { background: 'var(--accent)' }
                      : { border: '1.5px solid var(--ink-muted)' }
                  }
                />
                {isCached ? '已缓存' : '未译（后台翻译）'}
              </span>
            </button>
            {item.children && item.children.length > 0 && (
              <TocTree
                items={item.children}
                cachedSet={cachedSet}
                onSelect={onSelect}
                depth={depth + 1}
              />
            )}
          </div>
        );
      })}
    </>
  );
}

export function BookDetailDrawer({
  bookId,
  user,
  shelves,
  onClose,
}: BookDetailDrawerProps) {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);

  const [tab, setTab] = useState<'overview' | 'highlights' | 'glossary'>('overview');
  const [colorFilter, setColorFilter] = useState<HighlightColor | 'all'>('all');
  const [mdModalOpen, setMdModalOpen] = useState(false);

  // Highlight inline note edit
  const [editingHlId, setEditingHlId] = useState<string | null>(null);
  const [hlDraftNote, setHlDraftNote] = useState('');
  const [hlDraftColor, setHlDraftColor] = useState<HighlightColor>('yellow');

  // Glossary quick add & inline edit
  const [newSrcTerm, setNewSrcTerm] = useState('');
  const [newTgtTerm, setNewTgtTerm] = useState('');
  const [newTermNote, setNewTermNote] = useState('');
  const [newTermStatus, setNewTermStatus] = useState<GlossaryStatus>('confirmed');
  const [editingTermId, setEditingTermId] = useState<string | null>(null);
  const [termDraftTarget, setTermDraftTarget] = useState('');
  const [termDraftNote, setTermDraftNote] = useState('');

  useEffect(() => {
    setTab('overview');
    setColorFilter('all');
    setEditingHlId(null);
    setEditingTermId(null);
    setMdModalOpen(false);
  }, [bookId]);

  useEffect(() => {
    if (!bookId || mdModalOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [bookId, mdModalOpen, onClose]);

  const { data: book, isLoading } = useQuery({
    queryKey: ['book-detail', bookId],
    queryFn: () => api.getBookDetail(bookId!),
    enabled: Boolean(bookId),
    refetchInterval: (query) => {
      const st = query.state.data?.active_translation_job?.status;
      return st === 'running' || st === 'queued' || st === 'pending_glossary'
        ? 3000
        : false;
    },
  });

  const { data: highlights = [], isLoading: hlLoading } = useQuery({
    queryKey: ['book-highlights', bookId],
    queryFn: () => api.listHighlights(bookId!),
    enabled: Boolean(bookId) && tab === 'highlights',
  });

  const { data: glossary = [], isLoading: glLoading } = useQuery({
    queryKey: ['book-glossary', bookId],
    queryFn: () => api.listGlossary(bookId!),
    enabled: Boolean(bookId) && tab === 'glossary',
  });

  const statusMut = useMutation({
    mutationFn: (status: string) => api.upsertReadingState(bookId!, { status }),
    onSuccess: (_, status) => {
      qc.invalidateQueries({ queryKey: ['books'] });
      qc.invalidateQueries({ queryKey: ['book-detail', bookId] });
      pushToast(`阅读状态已更新为「${STATUS_LABELS[status] || status}」`);
    },
    onError: (err: Error) => pushToast(err.message, 'error'),
  });

  const shelfMut = useMutation({
    mutationFn: async ({ shelfId, checked }: { shelfId: string; checked: boolean }) => {
      if (checked) {
        await api.addBookToShelf(shelfId, bookId!);
      } else {
        await api.removeBookFromShelf(shelfId, bookId!);
      }
    },
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['books'] });
      qc.invalidateQueries({ queryKey: ['shelves'] });
      qc.invalidateQueries({ queryKey: ['book-detail', bookId] });
    },
    onError: (err: Error) => pushToast(err.message, 'error'),
  });

  const updateHlMut = useMutation({
    mutationFn: ({ id, note, color }: { id: string; note: string; color: HighlightColor }) =>
      api.updateHighlight(id, { note, color }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['book-highlights', bookId] });
      qc.invalidateQueries({ queryKey: ['highlights-export-md', bookId] });
      setEditingHlId(null);
      pushToast('划线批注已更新', 'success');
    },
    onError: (err: Error) => pushToast(err.message, 'error'),
  });

  const deleteHlMut = useMutation({
    mutationFn: (id: string) => api.deleteHighlight(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['book-highlights', bookId] });
      qc.invalidateQueries({ queryKey: ['book-detail', bookId] });
      qc.invalidateQueries({ queryKey: ['highlights-export-md', bookId] });
      pushToast('划线已删除');
    },
    onError: (err: Error) => pushToast(err.message, 'error'),
  });

  const addGlossaryMut = useMutation({
    mutationFn: () =>
      api.createGlossaryTerm(bookId!, {
        source_term: newSrcTerm.trim(),
        target_term: newTgtTerm.trim(),
        note: newTermNote.trim() || undefined,
        status: newTermStatus,
      }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['book-glossary', bookId] });
      qc.invalidateQueries({ queryKey: ['book-detail', bookId] });
      setNewSrcTerm('');
      setNewTgtTerm('');
      setNewTermNote('');
      pushToast('已添加本书术语', 'success');
    },
    onError: (err: Error) => pushToast(err.message, 'error'),
  });

  const updateGlossaryMut = useMutation({
    mutationFn: ({
      termId,
      patch,
    }: {
      termId: string;
      patch: { target_term?: string; note?: string; status?: GlossaryStatus };
    }) => api.updateGlossaryTerm(bookId!, termId, patch),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['book-glossary', bookId] });
      setEditingTermId(null);
      pushToast('术语已更新', 'success');
    },
    onError: (err: Error) => pushToast(err.message, 'error'),
  });

  const deleteGlossaryMut = useMutation({
    mutationFn: (termId: string) => api.deleteGlossaryTerm(bookId!, termId),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['book-glossary', bookId] });
      qc.invalidateQueries({ queryKey: ['book-detail', bookId] });
      pushToast('术语已删除');
    },
    onError: (err: Error) => pushToast(err.message, 'error'),
  });

  const groupedHighlights = useMemo(() => {
    const filtered =
      colorFilter === 'all'
        ? highlights
        : highlights.filter((h) => h.color === colorFilter);

    const tocMap = new Map<string, { title: string; order: number }>();
    if (book?.toc) {
      flattenTocMap(book.toc, tocMap);
    }

    const groupsMap = new Map<
      string,
      { spineHref: string; title: string; order: number; items: HighlightDto[] }
    >();

    filtered.forEach((h, idx) => {
      const baseHref = h.spine_href.split('#')[0].trim();
      const existing = groupsMap.get(baseHref);
      if (existing) {
        existing.items.push(h);
      } else {
        const tocEntry = tocMap.get(baseHref);
        const title =
          h.chapter_title.trim() ||
          tocEntry?.title ||
          baseHref ||
          '未分章节';
        groupsMap.set(baseHref, {
          spineHref: baseHref,
          title,
          order: tocEntry ? tocEntry.order : 10000 + idx,
          items: [h],
        });
      }
    });

    return Array.from(groupsMap.values()).sort((a, b) => a.order - b.order);
  }, [highlights, colorFilter, book?.toc]);

  if (!bookId) return null;

  const progressPct = book ? Math.round(book.state.total_progression * 100) : 0;
  const cachedSet = new Set(book?.cached_spine_hrefs ?? []);
  const totalCh = Math.max(1, book?.chapter_count ?? 1);
  const covPct = book ? Math.round((book.cached_chapters_count / totalCh) * 100) : 0;
  const activeJob = book?.active_translation_job ?? null;
  const hasBlockProgress = Boolean(
    activeJob?.total_blocks && activeJob.total_blocks > 0,
  );
  const jobPct = activeJob
    ? hasBlockProgress
      ? Math.min(
          100,
          Math.round(
            ((activeJob.completed_blocks ?? 0) / (activeJob.total_blocks ?? 1)) * 100,
          ),
        )
      : Math.min(
          100,
          Math.round(
            (activeJob.completed_chapters / Math.max(1, activeJob.total_chapters)) * 100,
          ),
        )
    : covPct;

  const nextTermStatus = (current: string): GlossaryStatus => {
    if (current === 'proposed') return 'confirmed';
    if (current === 'confirmed') return 'locked';
    return 'confirmed';
  };

  const renderTermStatusBadge = (g: GlossaryTermDto) => {
    const next = nextTermStatus(g.status);
    if (g.status === 'locked') {
      return (
        <button
          type="button"
          onClick={() =>
            updateGlossaryMut.mutate({ termId: g.id, patch: { status: next } })
          }
          title="已强锁定（译后漂移校验）；点击切回已确认"
          className="inline-flex items-center gap-1 rounded-full bg-[var(--accent-soft)] px-2 py-0.5 text-[11px] font-medium text-[var(--accent)] transition hover:opacity-85"
        >
          <Lock className="h-3 w-3" />
          锁定
        </button>
      );
    }
    if (g.status === 'proposed') {
      return (
        <button
          type="button"
          onClick={() =>
            updateGlossaryMut.mutate({ termId: g.id, patch: { status: next } })
          }
          title="预提取待审术语；点击设为已确认"
          className="inline-flex items-center gap-1 rounded-full border border-dashed border-[var(--accent)] bg-[var(--bg-surface)] px-2 py-0.5 text-[11px] font-medium text-[var(--accent)] transition hover:bg-[var(--accent-soft)]"
        >
          <Sparkles className="h-3 w-3" />
          待审
        </button>
      );
    }
    return (
      <button
        type="button"
        onClick={() =>
          updateGlossaryMut.mutate({ termId: g.id, patch: { status: next } })
        }
        title="已确认术语；点击升级为强锁定校验"
        className="inline-flex items-center gap-1 rounded-full bg-[var(--bg-subtle)] px-2 py-0.5 text-[11px] font-medium text-[var(--ink-secondary)] transition hover:bg-[var(--bg-hover)]"
      >
        <Check className="h-3 w-3" />
        已确认
      </button>
    );
  };

  return (
    <>
      <div
        className="fixed inset-0 z-40 bg-black/30 backdrop-blur-[2px] transition-opacity"
        onClick={onClose}
      />
      <aside
        role="dialog"
        aria-label="书籍详情"
        className="fixed inset-y-0 right-0 z-50 flex w-full max-w-[520px] flex-col border-l border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-2xl"
      >
        {isLoading || !book ? (
          <div className="flex flex-1 items-center justify-center text-sm text-[var(--ink-muted)]">
            正在加载书籍信息…
          </div>
        ) : (
          <>
            <div className="border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-5 pb-4 pt-4">
              <div className="flex items-center justify-between">
                <span className="inline-flex items-center gap-1 rounded-full bg-[var(--bg-subtle)] px-2.5 py-0.5 text-[11px] font-medium text-[var(--ink-secondary)]">
                  {book.format.toUpperCase()} · {(book.language || '未知语种').toUpperCase()} ·{' '}
                  {book.chapter_count} 章
                </span>
                <div className="flex items-center gap-1">
                  {user.role === 'admin' && (
                    <button
                      type="button"
                      onClick={() => {
                        onClose();
                        navigate({ to: '/admin', search: { tab: 'books', edit: book.id } });
                      }}
                      className="inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[12px] text-[var(--ink-secondary)] transition hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)]"
                    >
                      <Settings className="h-3.5 w-3.5" />
                      后台管理
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={onClose}
                    className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-[var(--ink-secondary)] transition hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)]"
                    title="关闭 (Esc)"
                  >
                    <X className="h-4 w-4" />
                  </button>
                </div>
              </div>

              <div className="mt-3 flex gap-4">
                <div className="h-[132px] w-[88px] shrink-0 overflow-hidden rounded-md shadow-md">
                  <BookCover
                    bookId={book.id}
                    title={book.title}
                    authors={book.authors}
                    language={book.language}
                    coverUrl={book.cover_url}
                  />
                </div>
                <div className="flex min-w-0 flex-1 flex-col">
                  <h2 className="font-editorial line-clamp-2 text-[20px] font-semibold leading-snug text-[var(--ink-primary)]">
                    {book.title}
                  </h2>
                  <p className="mt-1 truncate text-[13px] text-[var(--ink-secondary)]">
                    {book.authors || '未知作者'}
                  </p>
                  <div className="mt-2.5 flex items-center gap-2">
                    <div className="h-1 flex-1 overflow-hidden rounded-full bg-[var(--bg-subtle)]">
                      <div
                        className="h-full rounded-full bg-[var(--accent)] transition-all"
                        style={{ width: `${progressPct}%` }}
                      />
                    </div>
                    <span className="text-[12px] text-[var(--ink-muted)]">{progressPct}%</span>
                  </div>
                  <div className="mt-auto flex flex-wrap items-center gap-2 pt-3">
                    <button
                      type="button"
                      onClick={() => {
                        onClose();
                        navigate({ to: '/read/$bookId', params: { bookId: book.id } });
                      }}
                      className="inline-flex items-center gap-1.5 rounded-md px-3.5 py-1.5 text-[13px] font-medium transition hover:opacity-90"
                      style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                    >
                      <BookOpen className="h-3.5 w-3.5" />
                      {progressPct > 0 ? '继续阅读' : '开始阅读'}
                    </button>
                    <select
                      value={book.state.status}
                      onChange={(e) => statusMut.mutate(e.target.value)}
                      className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12.5px] text-[var(--ink-primary)] outline-none focus:border-[var(--accent)]"
                    >
                      <option value="unread">想读</option>
                      <option value="reading">在读</option>
                      <option value="finished">已读</option>
                    </select>
                    <a
                      href={`/api/v1/books/${encodeURIComponent(book.id)}/file`}
                      download={book.original_filename}
                      className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12px] font-medium text-[var(--ink-primary)] transition hover:bg-[var(--bg-subtle)]"
                    >
                      <Download className="h-3.5 w-3.5" />
                      原书
                    </a>
                  </div>
                </div>
              </div>
            </div>

            {/* 3 Focused Tabs */}
            <div className="flex gap-1 border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-4">
              {(
                [
                  ['overview', '概览与目录'],
                  ['highlights', `划线笔记 (${book.highlights_count})`],
                  ['glossary', `术语表 (${book.glossary_count})`],
                ] as const
              ).map(([key, label]) => (
                <button
                  key={key}
                  type="button"
                  onClick={() => setTab(key)}
                  className={`border-b-2 px-3 py-2.5 text-[13px] font-medium transition ${
                    tab === key
                      ? 'border-[var(--accent)] text-[var(--accent)]'
                      : 'border-transparent text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]'
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>

            <div className="flex-1 overflow-y-auto px-5 py-4">
              {tab === 'overview' && (
                <div className="space-y-4">
                  {book.description && (
                    <p className="text-[13.5px] leading-relaxed text-[var(--ink-secondary)]">
                      {book.description}
                    </p>
                  )}

                  {book.tags.length > 0 && (
                    <div className="flex flex-wrap gap-1.5">
                      {book.tags.map((t) => (
                        <span
                          key={t}
                          className="rounded-full bg-[var(--bg-subtle)] px-2.5 py-0.5 text-[11.5px] text-[var(--ink-secondary)]"
                        >
                          #{t}
                        </span>
                      ))}
                    </div>
                  )}

                  {(!book.language.toLowerCase().startsWith('zh') || activeJob) && (
                    <div
                      className="rounded-xl border p-3"
                      style={{
                        background: 'var(--bg-canvas)',
                        borderColor:
                          activeJob?.status === 'paused'
                            ? 'rgba(184,66,58,0.35)'
                            : activeJob?.status === 'running'
                              ? 'rgba(166,93,55,0.35)'
                              : 'var(--border-hairline)',
                      }}
                    >
                      <div className="mb-1.5 flex items-center justify-between gap-2 text-[12px]">
                        <span className="inline-flex items-center gap-1.5 font-medium text-[var(--ink-secondary)]">
                          {activeJob?.status === 'running' ? (
                            <>
                              <span className="lecto-pulse-dot" />
                              后台整书翻译中（已译章节立即可读）
                            </>
                          ) : activeJob?.status === 'queued' ? (
                            <>
                              <span className="lecto-pulse-dot" />
                              后台整书翻译排队中
                            </>
                          ) : activeJob?.status === 'pending_glossary' ? (
                            <>
                              <Sparkles className="h-3.5 w-3.5 text-[var(--accent)]" />
                              等待术语表审核后启动翻译
                            </>
                          ) : activeJob?.status === 'paused' ? (
                            <span className="inline-flex items-center gap-1 text-[var(--danger)]">
                              <PauseCircle className="h-3.5 w-3.5" />
                              后台整书翻译已暂停
                            </span>
                          ) : (
                            '双语译文就绪度（全站共享缓存）'
                          )}
                        </span>
                        <span className="shrink-0 font-semibold text-[var(--accent)]">
                          {activeJob
                            ? hasBlockProgress
                              ? `${activeJob.completed_blocks ?? 0}/${activeJob.total_blocks} 段 (${jobPct}%)`
                              : `${activeJob.completed_chapters}/${Math.max(1, activeJob.total_chapters)} 章 (${jobPct}%)`
                            : `${book.cached_chapters_count}/${book.chapter_count} 章 (${covPct}%)`}
                        </span>
                      </div>
                      <div className="h-1.5 overflow-hidden rounded-full bg-[var(--bg-subtle)]">
                        <div
                          className="h-full rounded-full transition-all"
                          style={{
                            width: `${activeJob ? jobPct : covPct}%`,
                            background:
                              activeJob?.status === 'paused'
                                ? 'var(--danger)'
                                : 'var(--accent)',
                          }}
                        />
                      </div>
                      {activeJob?.status === 'running' &&
                        activeJob.current_chapter_title && (
                          <div className="mt-1.5 truncate text-[11.5px] text-[var(--ink-secondary)]">
                            正在翻：{activeJob.current_chapter_title}
                          </div>
                        )}
                      {activeJob?.status === 'paused' && activeJob.pause_reason && (
                        <div className="mt-2 rounded-md bg-[var(--danger-soft)] px-2.5 py-1.5 text-[11.5px] text-[var(--danger)]">
                          暂停原因：{activeJob.pause_reason}
                        </div>
                      )}
                      {activeJob && activeJob.failed_blocks_count > 0 && (
                        <div className="mt-1.5 text-[11.5px] text-[var(--ink-muted)]">
                          已跳过 {activeJob.failed_blocks_count} 个异常/过滤段落，其余译文均可正常阅读。
                        </div>
                      )}
                      {user.role === 'admin' && (
                        <div className="mt-2 flex justify-end">
                          <button
                            type="button"
                            onClick={() => {
                              onClose();
                              navigate({ to: '/admin', search: { tab: 'books' } });
                            }}
                            className="text-[11.5px] font-medium text-[var(--accent)] hover:underline"
                          >
                            去后台翻译 →
                          </button>
                        </div>
                      )}
                    </div>
                  )}

                  <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3">
                    <div className="mb-2 text-[12px] font-semibold text-[var(--ink-secondary)]">
                      所属个人书架
                    </div>
                    {shelves.length === 0 ? (
                      <div className="text-[12px] text-[var(--ink-muted)]">
                        还没有个人书架，可在书库左侧栏点击「+ 新建」创建。
                      </div>
                    ) : (
                      <div className="flex flex-wrap gap-2">
                        {shelves.map((sh) => {
                          const checked = book.shelf_ids.includes(sh.id);
                          return (
                            <label
                              key={sh.id}
                              className="inline-flex cursor-pointer items-center gap-1.5 rounded-full border px-2.5 py-1 text-[12.5px] transition"
                              style={{
                                background: checked ? 'var(--accent-soft)' : 'var(--bg-surface)',
                                borderColor: checked
                                  ? 'rgba(166,93,55,0.35)'
                                  : 'var(--border-hairline)',
                              }}
                            >
                              <input
                                type="checkbox"
                                checked={checked}
                                onChange={(e) =>
                                  shelfMut.mutate({ shelfId: sh.id, checked: e.target.checked })
                                }
                                style={{ accentColor: 'var(--accent)' }}
                              />
                              {sh.name}
                            </label>
                          );
                        })}
                      </div>
                    )}
                  </div>

                  <div className="text-[12px] text-[var(--ink-muted)]">
                    出版社：{book.publisher || '—'} · ISBN：{book.isbn || '—'} · 文件大小：
                    {(book.file_size / (1024 * 1024)).toFixed(2)} MB
                  </div>

                  <div>
                    <div className="mb-2 flex items-center justify-between text-[12.5px] font-semibold text-[var(--ink-secondary)]">
                      <span>章节目录（点击直达阅读）</span>
                      <span className="font-normal text-[var(--ink-muted)]">
                        共 {book.chapter_count} 章
                      </span>
                    </div>
                    <div className="space-y-0.5">
                      <TocTree
                        items={book.toc}
                        cachedSet={cachedSet}
                        onSelect={(href) => {
                          onClose();
                          navigate({
                            to: '/read/$bookId',
                            params: { bookId: book.id },
                            search: { href },
                          });
                        }}
                      />
                    </div>
                  </div>
                </div>
              )}

              {tab === 'highlights' && (
                <div className="space-y-4">
                  {/* Filter bar + Obsidian Markdown export */}
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() => setColorFilter('all')}
                        className={`rounded-full px-2.5 py-1 text-[11.5px] font-medium transition ${
                          colorFilter === 'all'
                            ? 'bg-[var(--accent-soft)] text-[var(--accent)]'
                            : 'bg-[var(--bg-subtle)] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]'
                        }`}
                      >
                        全部 ({highlights.length})
                      </button>
                      {HIGHLIGHT_COLORS.map((c) => {
                        const active = colorFilter === c.id;
                        return (
                          <button
                            key={c.id}
                            type="button"
                            onClick={() =>
                              setColorFilter((prev) => (prev === c.id ? 'all' : c.id))
                            }
                            title={`按「${c.label}」筛选`}
                            className="inline-flex h-6 w-6 items-center justify-center rounded-full transition"
                            style={{
                              boxShadow: active
                                ? `0 0 0 2px var(--bg-surface), 0 0 0 3.5px ${c.bar}`
                                : 'none',
                            }}
                          >
                            <span
                              className="h-3.5 w-3.5 rounded-full"
                              style={{ background: c.bar }}
                            />
                          </button>
                        );
                      })}
                    </div>

                    <button
                      type="button"
                      onClick={() => setMdModalOpen(true)}
                      className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12px] font-medium text-[var(--ink-primary)] transition hover:bg-[var(--bg-subtle)]"
                    >
                      <FileDown className="h-3.5 w-3.5 text-[var(--accent)]" />
                      导出 Markdown
                    </button>
                  </div>

                  {hlLoading ? (
                    <div className="py-12 text-center text-[13px] text-[var(--ink-muted)]">
                      正在加载划线与笔记…
                    </div>
                  ) : groupedHighlights.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-canvas)] px-4 py-10 text-center">
                      <div className="text-[13.5px] font-medium text-[var(--ink-primary)]">
                        {highlights.length === 0
                          ? '还没有划线与笔记'
                          : '该颜色下暂无划线'}
                      </div>
                      <p className="mt-1 text-[12px] text-[var(--ink-muted)]">
                        {highlights.length === 0
                          ? '在阅读器中选中任意英文或中文段落，即可高亮、记批注或调用 AI 语境释义。'
                          : '点击上方色点或「全部」查看其他颜色的高亮。'}
                      </p>
                    </div>
                  ) : (
                    <div className="space-y-5">
                      {groupedHighlights.map((group) => (
                        <div key={group.spineHref} className="space-y-2.5">
                          <div className="flex items-center justify-between border-b border-[var(--border-hairline)] pb-1 text-[12px] font-semibold text-[var(--ink-secondary)]">
                            <span className="truncate pr-2">{group.title}</span>
                            <span className="shrink-0 font-normal text-[var(--ink-muted)]">
                              {group.items.length} 条
                            </span>
                          </div>

                          {group.items.map((h) => {
                            const isEditing = editingHlId === h.id;
                            return (
                              <div
                                key={h.id}
                                className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3"
                                style={{
                                  borderLeftWidth: '3.5px',
                                  borderLeftColor: getHighlightBarColor(h.color),
                                }}
                              >
                                <div className="mb-1.5 flex items-center justify-between gap-2 text-[11px] text-[var(--ink-muted)]">
                                  <span>
                                    {new Date(h.created_at).toLocaleDateString()}
                                  </span>
                                  <div className="flex items-center gap-1">
                                    <button
                                      type="button"
                                      onClick={() => {
                                        setEditingHlId(h.id);
                                        setHlDraftNote(h.note);
                                        setHlDraftColor(
                                          (HIGHLIGHT_COLORS.some((c) => c.id === h.color)
                                            ? h.color
                                            : 'yellow') as HighlightColor,
                                        );
                                      }}
                                      className="rounded p-1 text-[var(--ink-muted)] hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)]"
                                      title="编辑批注"
                                    >
                                      <Pencil className="h-3 w-3" />
                                    </button>
                                    <button
                                      type="button"
                                      disabled={deleteHlMut.isPending}
                                      onClick={() => deleteHlMut.mutate(h.id)}
                                      className="rounded p-1 text-[var(--ink-muted)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                                      title="删除划线"
                                    >
                                      <Trash2 className="h-3 w-3" />
                                    </button>
                                  </div>
                                </div>

                                <button
                                  type="button"
                                  onClick={() => {
                                    onClose();
                                    navigate({
                                      to: '/read/$bookId',
                                      params: { bookId: book.id },
                                      search: { href: h.spine_href, cfi: h.cfi },
                                    });
                                  }}
                                  className="font-editorial block w-full text-left text-[14px] leading-relaxed text-[var(--ink-primary)] hover:text-[var(--accent)]"
                                  title="点击跳回阅读器原文位置"
                                >
                                  “{h.quoted_text}”
                                </button>

                                {isEditing ? (
                                  <div className="mt-2.5 space-y-2 border-t border-dashed border-[var(--border-hairline)] pt-2.5">
                                    <div className="flex items-center gap-1.5">
                                      {HIGHLIGHT_COLORS.map((c) => (
                                        <button
                                          key={c.id}
                                          type="button"
                                          onClick={() => setHlDraftColor(c.id)}
                                          className="inline-flex h-5 w-5 items-center justify-center rounded-full"
                                          style={{
                                            boxShadow:
                                              hlDraftColor === c.id
                                                ? `0 0 0 1.5px var(--bg-canvas), 0 0 0 3px ${c.bar}`
                                                : 'none',
                                          }}
                                        >
                                          <span
                                            className="h-3 w-3 rounded-full"
                                            style={{ background: c.bar }}
                                          />
                                        </button>
                                      ))}
                                    </div>
                                    <textarea
                                      rows={2}
                                      value={hlDraftNote}
                                      onChange={(e) => setHlDraftNote(e.target.value)}
                                      placeholder="写下你的批注…"
                                      className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12.5px] outline-none focus:border-[var(--accent)]"
                                    />
                                    <div className="flex justify-end gap-1.5">
                                      <button
                                        type="button"
                                        onClick={() => setEditingHlId(null)}
                                        className="rounded px-2.5 py-1 text-[11.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]"
                                      >
                                        取消
                                      </button>
                                      <button
                                        type="button"
                                        disabled={updateHlMut.isPending}
                                        onClick={() =>
                                          updateHlMut.mutate({
                                            id: h.id,
                                            note: hlDraftNote,
                                            color: hlDraftColor,
                                          })
                                        }
                                        className="rounded px-2.5 py-1 text-[11.5px] font-medium"
                                        style={{
                                          background: 'var(--btn-ink)',
                                          color: 'var(--btn-ink-text)',
                                        }}
                                      >
                                        保存
                                      </button>
                                    </div>
                                  </div>
                                ) : (
                                  h.note && (
                                    <div className="mt-2 whitespace-pre-wrap border-t border-dashed border-[var(--border-hairline)] pt-2 text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                                      {h.note}
                                    </div>
                                  )
                                )}
                              </div>
                            );
                          })}
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {tab === 'glossary' && (
                <div className="space-y-4">
                  <p className="text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                    全站共享三态术语表：仅向命中该词的翻译批次注入，
                    <strong className="text-[var(--ink-primary)]">🔒 锁定词</strong>
                    译后做确定性漂移校验，杜绝长书译名打架。
                  </p>

                  {/* Quick Add Form */}
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      if (!newSrcTerm.trim() || !newTgtTerm.trim()) return;
                      addGlossaryMut.mutate();
                    }}
                    className="space-y-2 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3"
                  >
                    <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                      <input
                        required
                        value={newSrcTerm}
                        onChange={(e) => setNewSrcTerm(e.target.value)}
                        placeholder="英文原词（如 Solis Basin）"
                        className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12.5px] outline-none focus:border-[var(--accent)]"
                      />
                      <input
                        required
                        value={newTgtTerm}
                        onChange={(e) => setNewTgtTerm(e.target.value)}
                        placeholder="目标译名（如 索利斯盆地）"
                        className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12.5px] outline-none focus:border-[var(--accent)]"
                      />
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <input
                        value={newTermNote}
                        onChange={(e) => setNewTermNote(e.target.value)}
                        placeholder="备注（可选，如：人名 / 地名）"
                        className="min-w-[140px] flex-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12px] outline-none focus:border-[var(--accent)]"
                      />
                      <select
                        value={newTermStatus}
                        onChange={(e) =>
                          setNewTermStatus(e.target.value as GlossaryStatus)
                        }
                        className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2 py-1.5 text-[12px] outline-none focus:border-[var(--accent)]"
                      >
                        <option value="confirmed">✓ 已确认</option>
                        <option value="locked">🔒 锁定强校验</option>
                      </select>
                      <button
                        type="submit"
                        disabled={addGlossaryMut.isPending}
                        className="inline-flex items-center gap-1 rounded-md px-3 py-1.5 text-[12px] font-medium transition hover:opacity-90 disabled:opacity-50"
                        style={{
                          background: 'var(--btn-ink)',
                          color: 'var(--btn-ink-text)',
                        }}
                      >
                        <Plus className="h-3.5 w-3.5" />
                        添加
                      </button>
                    </div>
                  </form>

                  {glLoading ? (
                    <div className="py-10 text-center text-[13px] text-[var(--ink-muted)]">
                      正在加载本书术语表…
                    </div>
                  ) : glossary.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-canvas)] px-4 py-8 text-center text-[13px] text-[var(--ink-muted)]">
                      暂无术语条目，可在上方添加或在管理后台自动预提取高频专有名词。
                    </div>
                  ) : (
                    <div className="space-y-2">
                      {glossary.map((g) => {
                        const isEditing = editingTermId === g.id;
                        return (
                          <div
                            key={g.id}
                            className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3 py-2.5"
                          >
                            {isEditing ? (
                              <div className="space-y-2">
                                <div className="text-[12.5px] font-semibold text-[var(--ink-primary)]">
                                  {g.source_term}
                                </div>
                                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                                  <input
                                    value={termDraftTarget}
                                    onChange={(e) => setTermDraftTarget(e.target.value)}
                                    placeholder="目标译名"
                                    className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[12.5px] outline-none focus:border-[var(--accent)]"
                                  />
                                  <input
                                    value={termDraftNote}
                                    onChange={(e) => setTermDraftNote(e.target.value)}
                                    placeholder="备注（可选）"
                                    className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[12.5px] outline-none focus:border-[var(--accent)]"
                                  />
                                </div>
                                <div className="flex justify-end gap-1.5">
                                  <button
                                    type="button"
                                    onClick={() => setEditingTermId(null)}
                                    className="rounded px-2.5 py-1 text-[11.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]"
                                  >
                                    取消
                                  </button>
                                  <button
                                    type="button"
                                    disabled={
                                      updateGlossaryMut.isPending || !termDraftTarget.trim()
                                    }
                                    onClick={() =>
                                      updateGlossaryMut.mutate({
                                        termId: g.id,
                                        patch: {
                                          target_term: termDraftTarget.trim(),
                                          note: termDraftNote.trim(),
                                        },
                                      })
                                    }
                                    className="rounded px-2.5 py-1 text-[11.5px] font-medium"
                                    style={{
                                      background: 'var(--btn-ink)',
                                      color: 'var(--btn-ink-text)',
                                    }}
                                  >
                                    保存
                                  </button>
                                </div>
                              </div>
                            ) : (
                              <div className="flex items-center justify-between gap-2.5">
                                <div className="min-w-0">
                                  <div className="text-[13.5px] font-medium text-[var(--ink-primary)]">
                                    <span>{g.source_term}</span>
                                    <span className="mx-1.5 text-[var(--accent)]">→</span>
                                    <span>{g.target_term}</span>
                                  </div>
                                  {g.note && (
                                    <div className="mt-0.5 text-[11.5px] text-[var(--ink-muted)]">
                                      {g.note}
                                    </div>
                                  )}
                                </div>
                                <div className="flex shrink-0 items-center gap-1">
                                  {renderTermStatusBadge(g)}
                                  <button
                                    type="button"
                                    onClick={() => {
                                      setEditingTermId(g.id);
                                      setTermDraftTarget(g.target_term);
                                      setTermDraftNote(g.note || '');
                                    }}
                                    className="rounded p-1 text-[var(--ink-muted)] hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)]"
                                    title="编辑译名"
                                  >
                                    <Pencil className="h-3.5 w-3.5" />
                                  </button>
                                  <button
                                    type="button"
                                    disabled={deleteGlossaryMut.isPending}
                                    onClick={() => deleteGlossaryMut.mutate(g.id)}
                                    className="rounded p-1 text-[var(--ink-muted)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                                    title="删除术语"
                                  >
                                    <Trash2 className="h-3.5 w-3.5" />
                                  </button>
                                </div>
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}

                  <p className="text-[11.5px] leading-relaxed text-[var(--ink-muted)]">
                    提示：所有修改自动作用于本书后续翻译，管理员可在管理后台勾选「按最新术语重翻」统一更新已缓存章节。
                  </p>
                </div>
              )}
            </div>
          </>
        )}
      </aside>

      {book && (
        <MarkdownExportModal
          bookId={book.id}
          bookTitle={book.title}
          open={mdModalOpen}
          onClose={() => setMdModalOpen(false)}
        />
      )}
    </>
  );
}
