import { useEffect, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { BookOpen, Download, Settings, X } from 'lucide-react';
import { BookCover } from '@/components/BookCover';
import { GlossaryEditor } from '@/components/GlossaryEditor';
import { MarkdownExportModal } from '@/components/MarkdownExportModal';
import {
  HighlightsList,
  jobProgress,
  ProgressBar,
  STATUS_LABELS,
  TocTree,
  TranslationJobBadge,
  useEscapeKey,
  useToastMutation,
} from '@/components/shared';
import { api, type HighlightColor, type UserDto } from '@/lib/api/client';

export function BookDetailDrawer({
  bookId,
  user,
  onClose,
}: {
  bookId: string | null;
  user: UserDto;
  onClose: () => void;
}) {
  const navigate = useNavigate();
  const [tab, setTab] = useState<'overview' | 'highlights' | 'glossary'>('overview');
  const [mdModalOpen, setMdModalOpen] = useState(false);

  useEffect(() => {
    setTab('overview');
    setMdModalOpen(false);
  }, [bookId]);

  useEscapeKey(Boolean(bookId) && !mdModalOpen, onClose);

  const { data: book, isLoading } = useQuery({
    queryKey: ['book-detail', bookId],
    queryFn: () => api.getBookDetail(bookId!),
    enabled: Boolean(bookId),
    refetchInterval: (q) => (['running', 'queued'].includes(q.state.data?.active_translation_job?.status ?? '') ? 3000 : false),
  });

  const { data: highlights = [], isLoading: hlLoading } = useQuery({
    queryKey: ['book-highlights', bookId],
    queryFn: () => api.listHighlights(bookId!),
    enabled: Boolean(bookId) && tab === 'highlights',
  });

  const statusMut = useToastMutation({
    mutationFn: (status: string) => api.upsertReadingState(bookId!, { status }),
    invalidate: [['books'], ['book-detail', bookId]],
    successMessage: (_, status) => `阅读状态已更新为「${STATUS_LABELS[status] || status}」`,
  });

  const updateHlMut = useToastMutation({
    mutationFn: ({ id, patch }: { id: string; patch: { color?: HighlightColor; note?: string } }) => api.updateHighlight(id, patch),
    invalidate: [['book-highlights', bookId], ['highlights-export-md', bookId]],
    successMessage: '划线批注已更新',
  });

  const deleteHlMut = useToastMutation({
    mutationFn: api.deleteHighlight,
    invalidate: [['book-highlights', bookId], ['book-detail', bookId], ['highlights-export-md', bookId]],
    successMessage: '划线已删除',
  });

  if (!bookId) return null;

  const progressPct = book ? Math.round(book.state.total_progression * 100) : 0;
  const cachedSet = new Set(book?.cached_spine_hrefs ?? []);
  const activeJob = book?.active_translation_job ?? null;
  const tr = activeJob
    ? jobProgress(activeJob)
    : book && {
        done: book.cached_chapters_count,
        total: book.chapter_count,
        unit: '章',
        pct: Math.round((book.cached_chapters_count / Math.max(1, book.chapter_count)) * 100),
      };

  return (
    <>
      <div className="fixed inset-0 z-40 bg-black/30 backdrop-blur-[2px]" onClick={onClose} />
      <aside role="dialog" aria-label="书籍详情" className="fixed inset-y-0 right-0 z-50 flex w-full max-w-[520px] flex-col bg-[var(--bg-surface)] shadow-2xl sm:border-l sm:border-[var(--border-hairline)]">
        {isLoading || !book ? (
          <div className="flex flex-1 flex-col pt-[env(safe-area-inset-top)]">
            <div className="flex justify-end px-4 pt-3">
              <button type="button" aria-label="关闭详情" onClick={onClose} className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]">
                <X className="h-4 w-4" />
              </button>
            </div>
            <div className="flex flex-1 items-center justify-center text-sm text-[var(--ink-muted)]">正在加载书籍信息…</div>
          </div>
        ) : (
          <>
            <div className="border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-4 pb-4 pt-[calc(env(safe-area-inset-top)+14px)] sm:px-5 sm:pt-4">
              <div className="flex items-center justify-between gap-2">
                <span className="inline-flex min-w-0 items-center gap-1 truncate rounded-full bg-[var(--bg-subtle)] px-2.5 py-0.5 text-[11px] font-medium text-[var(--ink-secondary)]">
                  EPUB · {(book.language || '未知语种').toUpperCase()} · {book.chapter_count} 章
                </span>
                <div className="flex shrink-0 items-center gap-1">
                  {user.role === 'admin' && (
                    <button
                      type="button"
                      onClick={() => { onClose(); navigate({ to: '/admin', search: { tab: 'books', edit: book.id } }); }}
                      className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md px-2 py-1.5 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)] sm:px-2.5 sm:py-1"
                    >
                      <Settings className="h-3.5 w-3.5" /> <span className="hidden sm:inline">后台</span>管理
                    </button>
                  )}
                  <button type="button" aria-label="关闭详情" onClick={onClose} className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)] sm:h-8 sm:w-8" title="关闭 (Esc)">
                    <X className="h-4 w-4" />
                  </button>
                </div>
              </div>

              <div className="mt-3 grid grid-cols-[76px_minmax(0,1fr)] gap-x-3.5 gap-y-3 sm:grid-cols-[88px_minmax(0,1fr)] sm:gap-x-4 sm:gap-y-0">
                <div className="h-[114px] w-[76px] overflow-hidden rounded-md shadow-md sm:row-span-2 sm:h-[132px] sm:w-[88px]">
                  <BookCover bookId={book.id} title={book.title} authors={book.authors} language={book.language} coverUrl={book.cover_url} />
                </div>
                <div className="flex min-w-0 flex-col">
                  <h2 className="font-editorial line-clamp-2 text-[18px] font-semibold leading-snug sm:text-[20px]">{book.title}</h2>
                  <p className="mt-1 truncate text-[13px] text-[var(--ink-secondary)]">{book.authors || '未知作者'}</p>
                  <div className="mt-2.5 flex items-center gap-2">
                    <ProgressBar pct={progressPct} className="flex-1" />
                    <span className="text-[12px] tabular-nums text-[var(--ink-muted)]">{progressPct}%</span>
                  </div>
                </div>
                <div className="col-span-2 flex items-center gap-2 sm:col-span-1 sm:col-start-2 sm:mt-auto sm:flex-wrap sm:pt-3">
                  <button
                    type="button"
                    onClick={() => { onClose(); navigate({ to: '/read/$bookId', params: { bookId: book.id } }); }}
                    className="lecto-btn-ink inline-flex flex-1 items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-3.5 py-2 text-[13px] font-medium transition hover:opacity-90 sm:flex-none sm:py-1.5"
                  >
                    <BookOpen className="h-3.5 w-3.5" /> {progressPct > 0 ? '继续阅读' : '开始阅读'}
                  </button>
                  <select
                    aria-label="阅读状态"
                    value={book.state.status}
                    onChange={(e) => statusMut.mutate(e.target.value)}
                    className="shrink-0 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-base outline-none focus:border-[var(--accent)] sm:text-[12.5px]"
                  >
                    <option value="unread">想读</option>
                    <option value="reading">在读</option>
                    <option value="finished">已读</option>
                  </select>
                  <a
                    href={`/api/v1/books/${encodeURIComponent(book.id)}/file`}
                    download={book.original_filename}
                    className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-2 text-[12px] font-medium hover:bg-[var(--bg-subtle)] sm:py-1.5"
                  >
                    <Download className="h-3.5 w-3.5" /> 原书
                  </a>
                </div>
              </div>
            </div>

            <div className="no-scrollbar flex gap-1 overflow-x-auto border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3 sm:px-4">
              {([['overview', '概览与目录'], ['highlights', `划线笔记 (${book.highlights_count})`], ['glossary', `术语表 (${book.glossary_count})`]] as const).map(([key, label]) => (
                <button
                  key={key}
                  type="button"
                  onClick={() => setTab(key)}
                  className={`shrink-0 whitespace-nowrap border-b-2 px-2.5 py-2.5 text-[13px] font-medium transition sm:px-3 ${
                    tab === key ? 'border-[var(--accent)] text-[var(--accent)]' : 'border-transparent text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]'
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>

            <div className="flex-1 overflow-y-auto px-4 pb-[calc(env(safe-area-inset-bottom)+24px)] pt-4 sm:px-5 sm:pb-4">
              {tab === 'overview' && (
                <div className="space-y-4">
                  {book.description && <p className="text-[13.5px] leading-relaxed text-[var(--ink-secondary)]">{book.description}</p>}

                  {(!book.language.toLowerCase().startsWith('zh') || activeJob) && tr && (
                    <div className={`rounded-xl border bg-[var(--bg-canvas)] p-3 ${activeJob?.status === 'paused' ? 'border-[var(--danger)]/35' : activeJob?.status === 'running' ? 'border-[var(--accent)]/35' : 'border-[var(--border-hairline)]'}`}>
                      <div className="mb-1.5 flex flex-wrap items-center justify-between gap-1.5 text-[12px]">
                        <span className="inline-flex items-center gap-1.5 font-medium text-[var(--ink-secondary)]">
                          双语译文就绪度
                          <TranslationJobBadge job={activeJob} cachedCount={book.cached_chapters_count} />
                        </span>
                        <span className="shrink-0 font-semibold text-[var(--accent)]">{tr.done}/{tr.total} {tr.unit} ({tr.pct}%)</span>
                      </div>
                      <ProgressBar pct={tr.pct} className="h-1.5" barClassName={activeJob?.status === 'paused' ? 'bg-[var(--danger)]' : 'bg-[var(--accent)]'} />
                      {activeJob?.status === 'running' && activeJob.current_chapter_title && (
                        <div className="mt-1.5 truncate text-[11.5px] text-[var(--ink-secondary)]">正在翻：{activeJob.current_chapter_title}</div>
                      )}
                      {activeJob?.status === 'paused' && activeJob.pause_reason && (
                        <div className="mt-2 rounded-md bg-[var(--danger-soft)] px-2.5 py-1.5 text-[11.5px] text-[var(--danger)]">暂停原因：{activeJob.pause_reason}</div>
                      )}
                      {activeJob && activeJob.failed_blocks_count > 0 && (
                        <div className="mt-1.5 text-[11.5px] text-[var(--ink-muted)]">已跳过 {activeJob.failed_blocks_count} 个异常/过滤段落，其余译文均可正常阅读。</div>
                      )}
                      {user.role === 'admin' && (
                        <div className="mt-2 flex justify-end">
                          <button type="button" onClick={() => { onClose(); navigate({ to: '/admin', search: { tab: 'books' } }); }} className="text-[11.5px] font-medium text-[var(--accent)] hover:underline">
                            去后台翻译 →
                          </button>
                        </div>
                      )}
                    </div>
                  )}

                  <div className="break-words text-[12px] leading-relaxed text-[var(--ink-muted)]">
                    出版社：{book.publisher || '—'} · ISBN：{book.isbn || '—'} · 文件大小：{(book.file_size / (1024 * 1024)).toFixed(2)} MB
                  </div>

                  <div>
                    <div className="mb-2 flex items-center justify-between text-[12.5px] font-semibold text-[var(--ink-secondary)]">
                      <span>章节目录（点击直达阅读）</span>
                      <span className="font-normal text-[var(--ink-muted)]">共 {book.chapter_count} 章</span>
                    </div>
                    <TocTree
                      items={book.toc}
                      cachedSet={cachedSet}
                      onSelect={(href) => { onClose(); navigate({ to: '/read/$bookId', params: { bookId: book.id }, search: { href } }); }}
                    />
                  </div>
                </div>
              )}

              {tab === 'highlights' && (
                <HighlightsList
                  highlights={highlights}
                  toc={book.toc}
                  isLoading={hlLoading}
                  onJump={(h) => {
                    onClose();
                    navigate({ to: '/read/$bookId', params: { bookId: book.id }, search: { href: h.spine_href, anchor: h.anchor } });
                  }}
                  onUpdate={(id, patch) => updateHlMut.mutateAsync({ id, patch })}
                  onDelete={(id) => deleteHlMut.mutate(id)}
                  onExport={() => setMdModalOpen(true)}
                />
              )}

              {tab === 'glossary' && (
                <div className="space-y-3">
                  <p className="text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                    本书术语表：仅向命中该词的翻译批次注入参考译名，杜绝长书译名打架。{user.role !== 'admin' && '（仅管理员可修改）'}
                  </p>
                  <GlossaryEditor bookId={book.id} readOnly={user.role !== 'admin'} />
                </div>
              )}
            </div>
          </>
        )}
      </aside>

      {book && (
        <MarkdownExportModal bookId={book.id} bookTitle={book.title} open={mdModalOpen} onClose={() => setMdModalOpen(false)} />
      )}
    </>
  );
}
