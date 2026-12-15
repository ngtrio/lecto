import { useEffect, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { BookOpen, Download, PauseCircle, Settings, X } from 'lucide-react';
import { BookCover } from '@/components/BookCover';
import { GlossaryEditor } from '@/components/GlossaryEditor';
import { MarkdownExportModal } from '@/components/MarkdownExportModal';
import {
  computeJobPct,
  HighlightsList,
  ProgressBar,
  STATUS_LABELS,
  TocTree,
  useEscapeKey,
  useToastMutation,
} from '@/components/shared';
import { api, type HighlightColor, type ShelfDto, type UserDto } from '@/lib/api/client';

interface BookDetailDrawerProps {
  bookId: string | null;
  user: UserDto;
  shelves: ShelfDto[];
  onClose: () => void;
}

export function BookDetailDrawer({ bookId, user, shelves, onClose }: BookDetailDrawerProps) {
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
    refetchInterval: (q) => {
      const st = q.state.data?.active_translation_job?.status;
      return st === 'running' || st === 'queued' ? 3000 : false;
    },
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

  const shelfMut = useToastMutation({
    mutationFn: ({ shelfId, checked }: { shelfId: string; checked: boolean }) =>
      checked ? api.addBookToShelf(shelfId, bookId!) : api.removeBookFromShelf(shelfId, bookId!),
    invalidate: [['books'], ['shelves'], ['book-detail', bookId]],
  });

  const updateHlMut = useToastMutation({
    mutationFn: ({ id, patch }: { id: string; patch: { color?: HighlightColor; note?: string } }) =>
      api.updateHighlight(id, patch),
    invalidate: [['book-highlights', bookId], ['highlights-export-md', bookId]],
    successMessage: '划线批注已更新',
  });

  const deleteHlMut = useToastMutation({
    mutationFn: (id: string) => api.deleteHighlight(id),
    invalidate: [['book-highlights', bookId], ['book-detail', bookId], ['highlights-export-md', bookId]],
    successMessage: '划线已删除',
  });

  if (!bookId) return null;

  const progressPct = book ? Math.round(book.state.total_progression * 100) : 0;
  const cachedSet = new Set(book?.cached_spine_hrefs ?? []);
  const covPct = book ? Math.round((book.cached_chapters_count / Math.max(1, book.chapter_count)) * 100) : 0;
  const activeJob = book?.active_translation_job ?? null;
  const jobPct = activeJob ? computeJobPct(activeJob) : covPct;
  const hasBlockProgress = Boolean(activeJob?.total_blocks && activeJob.total_blocks > 0);

  return (
    <>
      <div className="fixed inset-0 z-40 bg-black/30 backdrop-blur-[2px]" onClick={onClose} />
      <aside
        role="dialog"
        aria-label="书籍详情"
        className="fixed inset-y-0 right-0 z-50 flex w-full max-w-[520px] flex-col border-l border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-2xl"
      >
        {isLoading || !book ? (
          <div className="flex flex-1 items-center justify-center text-sm text-[var(--ink-muted)]">正在加载书籍信息…</div>
        ) : (
          <>
            <div className="border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-5 pb-4 pt-4">
              <div className="flex items-center justify-between">
                <span className="inline-flex items-center gap-1 rounded-full bg-[var(--bg-subtle)] px-2.5 py-0.5 text-[11px] font-medium text-[var(--ink-secondary)]">
                  {book.format.toUpperCase()} · {(book.language || '未知语种').toUpperCase()} · {book.chapter_count} 章
                </span>
                <div className="flex items-center gap-1">
                  {user.role === 'admin' && (
                    <button
                      type="button"
                      onClick={() => { onClose(); navigate({ to: '/admin', search: { tab: 'books', edit: book.id } }); }}
                      className="inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)]"
                    >
                      <Settings className="h-3.5 w-3.5" /> 后台管理
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={onClose}
                    className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] hover:text-[var(--ink-primary)]"
                    title="关闭 (Esc)"
                  >
                    <X className="h-4 w-4" />
                  </button>
                </div>
              </div>

              <div className="mt-3 flex gap-4">
                <div className="h-[132px] w-[88px] shrink-0 overflow-hidden rounded-md shadow-md">
                  <BookCover bookId={book.id} title={book.title} authors={book.authors} language={book.language} coverUrl={book.cover_url} />
                </div>
                <div className="flex min-w-0 flex-1 flex-col">
                  <h2 className="font-editorial line-clamp-2 text-[20px] font-semibold leading-snug">{book.title}</h2>
                  <p className="mt-1 truncate text-[13px] text-[var(--ink-secondary)]">{book.authors || '未知作者'}</p>
                  <div className="mt-2.5 flex items-center gap-2">
                    <ProgressBar pct={progressPct} className="flex-1" />
                    <span className="text-[12px] text-[var(--ink-muted)]">{progressPct}%</span>
                  </div>
                  <div className="mt-auto flex flex-wrap items-center gap-2 pt-3">
                    <button
                      type="button"
                      onClick={() => { onClose(); navigate({ to: '/read/$bookId', params: { bookId: book.id } }); }}
                      className="lecto-btn-ink inline-flex items-center gap-1.5 rounded-md px-3.5 py-1.5 text-[13px] font-medium transition hover:opacity-90"
                    >
                      <BookOpen className="h-3.5 w-3.5" /> {progressPct > 0 ? '继续阅读' : '开始阅读'}
                    </button>
                    <select
                      value={book.state.status}
                      onChange={(e) => statusMut.mutate(e.target.value)}
                      className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12.5px] outline-none focus:border-[var(--accent)]"
                    >
                      <option value="unread">想读</option>
                      <option value="reading">在读</option>
                      <option value="finished">已读</option>
                    </select>
                    <a
                      href={`/api/v1/books/${encodeURIComponent(book.id)}/file`}
                      download={book.original_filename}
                      className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12px] font-medium hover:bg-[var(--bg-subtle)]"
                    >
                      <Download className="h-3.5 w-3.5" /> 原书
                    </a>
                  </div>
                </div>
              </div>
            </div>

            <div className="flex gap-1 border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-4">
              {([['overview', '概览与目录'], ['highlights', `划线笔记 (${book.highlights_count})`], ['glossary', `术语表 (${book.glossary_count})`]] as const).map(
                ([key, label]) => (
                  <button
                    key={key}
                    type="button"
                    onClick={() => setTab(key)}
                    className={`border-b-2 px-3 py-2.5 text-[13px] font-medium transition ${
                      tab === key ? 'border-[var(--accent)] text-[var(--accent)]' : 'border-transparent text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]'
                    }`}
                  >
                    {label}
                  </button>
                ),
              )}
            </div>

            <div className="flex-1 overflow-y-auto px-5 py-4">
              {tab === 'overview' && (
                <div className="space-y-4">
                  {book.description && <p className="text-[13.5px] leading-relaxed text-[var(--ink-secondary)]">{book.description}</p>}

                  {book.tags.length > 0 && (
                    <div className="flex flex-wrap gap-1.5">
                      {book.tags.map((t) => (
                        <span key={t} className="rounded-full bg-[var(--bg-subtle)] px-2.5 py-0.5 text-[11.5px] text-[var(--ink-secondary)]">#{t}</span>
                      ))}
                    </div>
                  )}

                  {(!book.language.toLowerCase().startsWith('zh') || activeJob) && (
                    <div
                      className={`rounded-xl border bg-[var(--bg-canvas)] p-3 ${
                        activeJob?.status === 'paused' ? 'border-[var(--danger)]/35' : activeJob?.status === 'running' ? 'border-[var(--accent)]/35' : 'border-[var(--border-hairline)]'
                      }`}
                    >
                      <div className="mb-1.5 flex items-center justify-between gap-2 text-[12px]">
                        <span className="inline-flex items-center gap-1.5 font-medium text-[var(--ink-secondary)]">
                          {activeJob?.status === 'running' ? (
                            <><span className="lecto-pulse-dot" /> 后台整书翻译中（已译章节立即可读）</>
                          ) : activeJob?.status === 'queued' ? (
                            <><span className="lecto-pulse-dot" /> 后台整书翻译排队中</>
                          ) : activeJob?.status === 'paused' ? (
                            <span className="inline-flex items-center gap-1 text-[var(--danger)]"><PauseCircle className="h-3.5 w-3.5" /> 后台整书翻译已暂停</span>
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
                        <div className="h-full rounded-full transition-all" style={{ width: `${jobPct}%`, background: activeJob?.status === 'paused' ? 'var(--danger)' : 'var(--accent)' }} />
                      </div>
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
                          <button
                            type="button"
                            onClick={() => { onClose(); navigate({ to: '/admin', search: { tab: 'books' } }); }}
                            className="text-[11.5px] font-medium text-[var(--accent)] hover:underline"
                          >
                            去后台翻译 →
                          </button>
                        </div>
                      )}
                    </div>
                  )}

                  <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3">
                    <div className="mb-2 text-[12px] font-semibold text-[var(--ink-secondary)]">所属个人书架</div>
                    {shelves.length === 0 ? (
                      <div className="text-[12px] text-[var(--ink-muted)]">还没有个人书架，可在书库左侧栏点击「+ 新建」创建。</div>
                    ) : (
                      <div className="flex flex-wrap gap-2">
                        {shelves.map((sh) => {
                          const checked = book.shelf_ids.includes(sh.id);
                          return (
                            <label
                              key={sh.id}
                              className={`inline-flex cursor-pointer items-center gap-1.5 rounded-full border px-2.5 py-1 text-[12.5px] transition ${
                                checked ? 'border-[var(--accent)]/35 bg-[var(--accent-soft)]' : 'border-[var(--border-hairline)] bg-[var(--bg-surface)]'
                              }`}
                            >
                              <input type="checkbox" checked={checked} onChange={(e) => shelfMut.mutate({ shelfId: sh.id, checked: e.target.checked })} className="accent-[var(--accent)]" />
                              {sh.name}
                            </label>
                          );
                        })}
                      </div>
                    )}
                  </div>

                  <div className="text-[12px] text-[var(--ink-muted)]">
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
                      onSelect={(href) => {
                        onClose();
                        navigate({ to: '/read/$bookId', params: { bookId: book.id }, search: { href } });
                      }}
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
                    navigate({ to: '/read/$bookId', params: { bookId: book.id }, search: { href: h.spine_href, cfi: h.cfi } });
                  }}
                  onUpdate={async (id, patch) => { await updateHlMut.mutateAsync({ id, patch }); }}
                  onDelete={(id) => deleteHlMut.mutate(id)}
                  onExport={() => setMdModalOpen(true)}
                />
              )}

              {tab === 'glossary' && (
                <div className="space-y-3">
                  <p className="text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                    全站共享三态术语表：仅向命中该词的翻译批次注入，<strong className="text-[var(--ink-primary)]">🔒 锁定词</strong>译后做确定性漂移校验，杜绝长书译名打架。
                  </p>
                  <GlossaryEditor bookId={book.id} />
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
