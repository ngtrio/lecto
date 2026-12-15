import { useEffect, useRef, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useNavigate, useSearch } from '@tanstack/react-router';
import {
  BookMarked,
  BookOpen,
  CheckCircle2,
  FolderPlus,
  LayoutGrid,
  Library,
  List,
  Menu,
  Moon,
  Search,
  Settings,
  Sun,
  Trash2,
  X,
} from 'lucide-react';
import { BookCover } from '@/components/BookCover';
import { BookDetailDrawer } from '@/components/BookDetailDrawer';
import {
  BrandMark,
  MODE_LABELS,
  ProgressBar,
  STATUS_LABELS,
  TranslationJobBadge,
  useToastMutation,
} from '@/components/shared';
import { api, type UserDto } from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';

export interface LibrarySearch {
  status?: string;
  shelf?: string;
  tag?: string;
  lang?: string;
  q?: string;
  sort?: string;
  view?: 'grid' | 'list';
  book?: string;
}

export function LibraryPage({ user }: { user: UserDto }) {
  const search = useSearch({ from: '/' }) as LibrarySearch;
  const navigate = useNavigate({ from: '/' });
  const { theme, toggleTheme } = useUiStore();

  const searchRef = useRef<HTMLInputElement>(null);
  const [mobileSidebarOpen, setMobileSidebarOpen] = useState(false);
  const [newShelfOpen, setNewShelfOpen] = useState(false);
  const [newShelfName, setNewShelfName] = useState('');

  const updateSearch = (patch: Partial<LibrarySearch>) => {
    navigate({
      search: (prev: LibrarySearch) => {
        const next: LibrarySearch = { ...prev, ...patch };
        for (const k of Object.keys(next) as (keyof LibrarySearch)[]) {
          if (next[k] === undefined || next[k] === '' || next[k] === 'all') delete next[k];
        }
        return next;
      },
      replace: true,
    });
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        searchRef.current?.focus();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const { data: booksRes, isLoading } = useQuery({
    queryKey: ['books', search],
    queryFn: () =>
      api.listBooks({
        status: search.status,
        shelf_id: search.shelf,
        tag: search.tag,
        lang: search.lang,
        q: search.q,
        sort: search.sort || 'last_read',
      }),
    refetchInterval: (q) => {
      const active = q.state.data?.items?.some((b) => {
        const st = b.active_translation_job?.status;
        return st === 'running' || st === 'queued';
      });
      return active ? 5000 : false;
    },
  });

  const { data: readingRes } = useQuery({
    queryKey: ['books', 'continue-reading'],
    queryFn: () => api.listBooks({ status: 'reading', sort: 'last_read', limit: 4 }),
  });
  const { data: shelves = [] } = useQuery({ queryKey: ['shelves'], queryFn: () => api.listShelves() });
  const { data: tags = [] } = useQuery({ queryKey: ['tags'], queryFn: () => api.listTags() });

  const createShelfMut = useToastMutation({
    mutationFn: (name: string) => api.createShelf(name),
    invalidate: [['shelves']],
    successMessage: (sh) => `已创建个人书架「${sh.name}」`,
    onSuccess: () => { setNewShelfName(''); setNewShelfOpen(false); },
  });

  const deleteShelfMut = useToastMutation({
    mutationFn: (id: string) => api.deleteShelf(id),
    invalidate: [['shelves']],
    successMessage: '书架已删除',
    onSuccess: (_, id) => { if (search.shelf === id) updateSearch({ shelf: undefined }); },
  });

  const counts = booksRes?.status_counts ?? { all: 0, reading: 0, unread: 0, finished: 0 };
  const books = booksRes?.items ?? [];
  const continueBooks = readingRes?.items ?? [];
  const viewMode = search.view || 'grid';
  const hasActiveFilter = Boolean(search.status || search.shelf || search.tag || search.lang || search.q);
  const activeShelf = shelves.find((s) => s.id === search.shelf);
  const heading = activeShelf ? `书架 · ${activeShelf.name}` : search.tag ? `标签 · #${search.tag}` : STATUS_LABELS[search.status || 'all'] || '全部书籍';

  const pillCls = (active: boolean) =>
    `rounded-full border px-2.5 py-0.5 text-[12px] transition ${
      active
        ? 'border-[var(--accent)]/30 bg-[var(--accent-soft)] font-medium text-[var(--accent)]'
        : 'border-transparent bg-[var(--bg-subtle)] text-[var(--ink-secondary)] hover:border-[var(--border-strong)]'
    }`;

  const sidebarContent = (
    <div className="flex h-full flex-col px-3.5 pb-3.5 pt-4">
      <div className="flex items-center justify-between px-1.5 pb-4">
        <div className="font-editorial flex items-center gap-2 text-[21px] font-semibold tracking-tight">
          <BrandMark /> Lecto
        </div>
        <button
          type="button"
          onClick={() => setMobileSidebarOpen(false)}
          className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] lg:hidden"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      <div className="px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-[var(--ink-muted)]">书库</div>
      <div className="space-y-0.5">
        {([['all', '全部书籍', Library, counts.all], ['reading', '在读', BookOpen, counts.reading], ['unread', '想读', BookMarked, counts.unread], ['finished', '已读', CheckCircle2, counts.finished]] as const).map(
          ([key, label, Icon, cnt]) => {
            const active = (search.status || 'all') === key && !search.shelf;
            return (
              <button
                key={key}
                type="button"
                onClick={() => { updateSearch({ status: key === 'all' ? undefined : key, shelf: undefined }); setMobileSidebarOpen(false); }}
                className={`flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-[13.5px] transition ${
                  active ? 'bg-[var(--bg-surface)] font-medium text-[var(--ink-primary)] shadow-xs' : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]'
                }`}
              >
                <span className="flex items-center gap-2"><Icon className="h-4 w-4 opacity-75" /> {label}</span>
                <span className="text-[11.5px] tabular-nums text-[var(--ink-muted)]">{cnt}</span>
              </button>
            );
          },
        )}
      </div>

      <div className="mt-4 flex items-center justify-between px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-[var(--ink-muted)]">
        <span>个人书架</span>
        <button
          type="button"
          onClick={() => setNewShelfOpen((v) => !v)}
          className="inline-flex items-center gap-0.5 rounded px-1.5 py-0.5 text-[11px] font-medium normal-case text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
        >
          <FolderPlus className="h-3 w-3" /> 新建
        </button>
      </div>

      {newShelfOpen && (
        <form onSubmit={(e) => { e.preventDefault(); if (newShelfName.trim()) createShelfMut.mutate(newShelfName.trim()); }} className="mb-2 flex gap-1.5 px-1">
          <input autoFocus value={newShelfName} onChange={(e) => setNewShelfName(e.target.value)} placeholder="书架名称…" className="lecto-input min-w-0 flex-1 px-2 py-1 text-[12.5px]" />
          <button type="submit" className="lecto-btn-ink rounded-md px-2.5 py-1 text-[12px] font-medium">确定</button>
        </form>
      )}

      <div className="space-y-0.5">
        {shelves.map((sh) => {
          const active = search.shelf === sh.id;
          return (
            <div
              key={sh.id}
              className={`group flex items-center justify-between rounded-lg px-2.5 py-1.5 text-[13.5px] transition ${
                active ? 'bg-[var(--bg-surface)] font-medium text-[var(--ink-primary)] shadow-xs' : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]'
              }`}
            >
              <button
                type="button"
                onClick={() => { updateSearch({ shelf: active ? undefined : sh.id, status: undefined }); setMobileSidebarOpen(false); }}
                className="flex min-w-0 flex-1 items-center gap-2 text-left"
              >
                <span className="truncate">{sh.name}</span>
              </button>
              <div className="flex items-center gap-1">
                <button type="button" onClick={() => deleteShelfMut.mutate(sh.id)} title="删除书架" className="hidden rounded p-0.5 text-[var(--ink-muted)] hover:text-[var(--danger)] group-hover:inline-flex">
                  <Trash2 className="h-3 w-3" />
                </button>
                <span className="text-[11.5px] tabular-nums text-[var(--ink-muted)]">{sh.book_count}</span>
              </div>
            </div>
          );
        })}
      </div>

      <div className="mt-4 px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-[var(--ink-muted)]">语言</div>
      <div className="flex flex-wrap gap-1.5 px-1.5">
        {([['all', '全部'], ['en', '英文 EN'], ['zh', '中文 ZH']] as const).map(([code, label]) => (
          <button key={code} type="button" onClick={() => { updateSearch({ lang: code === 'all' ? undefined : code }); setMobileSidebarOpen(false); }} className={pillCls((search.lang || 'all') === code)}>
            {label}
          </button>
        ))}
      </div>

      {tags.length > 0 && (
        <>
          <div className="mt-4 px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-[var(--ink-muted)]">标签</div>
          <div className="flex flex-wrap gap-1.5 px-1.5">
            {tags.map((t) => {
              const active = search.tag === t.name;
              return (
                <button key={t.id} type="button" onClick={() => { updateSearch({ tag: active ? undefined : t.name }); setMobileSidebarOpen(false); }} className={pillCls(active)}>
                  #{t.name}
                </button>
              );
            })}
          </div>
        </>
      )}

      <div className="mt-auto space-y-1.5 border-t border-[var(--border-hairline)] pt-3">
        {user.role === 'admin' && (
          <button
            type="button"
            onClick={() => { setMobileSidebarOpen(false); navigate({ to: '/admin', search: { tab: 'books' } }); }}
            className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-[12.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
          >
            <Settings className="h-3.5 w-3.5" /> 管理后台（上传 / AI / 成员）
          </button>
        )}
        <div className="flex items-center justify-between gap-1.5">
          <button
            type="button"
            onClick={() => { setMobileSidebarOpen(false); navigate({ to: '/settings', search: { tab: 'reader' } }); }}
            className="flex min-w-0 flex-1 items-center gap-2 rounded-lg p-1.5 text-left hover:bg-[var(--bg-hover)]"
          >
            <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-[var(--accent-soft)] text-[12px] font-semibold text-[var(--accent)]">
              {user.display_name.slice(0, 1).toUpperCase()}
            </div>
            <div className="min-w-0">
              <div className="truncate text-[12.5px] font-medium">{user.display_name}</div>
              <div className="text-[11px] text-[var(--ink-muted)]">个人偏好与账号</div>
            </div>
          </button>
          <button type="button" onClick={toggleTheme} title="切换浅色/夜间模式" className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]">
            {theme === 'light' ? <Moon className="h-4 w-4" /> : <Sun className="h-4 w-4" />}
          </button>
        </div>
      </div>
    </div>
  );

  return (
    <div className="flex h-full w-full overflow-hidden bg-[var(--bg-canvas)]">
      <aside className="hidden w-[248px] shrink-0 overflow-y-auto border-r border-[var(--border-hairline)] bg-[var(--bg-sidebar)] lg:block">
        {sidebarContent}
      </aside>

      {mobileSidebarOpen && (
        <>
          <div className="fixed inset-0 z-40 bg-black/35 lg:hidden" onClick={() => setMobileSidebarOpen(false)} />
          <aside className="fixed inset-y-0 left-0 z-50 w-[272px] overflow-y-auto border-r border-[var(--border-hairline)] bg-[var(--bg-sidebar)] shadow-2xl lg:hidden">
            {sidebarContent}
          </aside>
        </>
      )}

      <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex h-[58px] shrink-0 items-center justify-between gap-3 border-b border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-4 lg:px-7">
          <div className="flex flex-1 items-center gap-2.5">
            <button type="button" onClick={() => setMobileSidebarOpen(true)} className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] lg:hidden">
              <Menu className="h-5 w-5" />
            </button>
            <div className="relative flex-1 max-w-[380px]">
              <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--ink-muted)]" />
              <input
                ref={searchRef}
                value={search.q || ''}
                onChange={(e) => updateSearch({ q: e.target.value || undefined })}
                placeholder="搜索书名或作者…"
                className="h-[35px] w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] pl-8 pr-11 text-[13px] outline-none focus:border-[var(--accent)]"
              />
              <kbd className="pointer-events-none absolute right-2.5 top-1/2 hidden -translate-y-1/2 rounded border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[10.5px] text-[var(--ink-muted)] sm:inline-block">⌘K</kbd>
            </div>
          </div>

          <div className="flex items-center gap-2">
            <select
              value={search.sort || 'last_read'}
              onChange={(e) => updateSearch({ sort: e.target.value })}
              className="hidden h-[35px] rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 text-[12.5px] outline-none focus:border-[var(--accent)] sm:block"
            >
              <option value="last_read">最近阅读</option>
              <option value="added">最近添加</option>
              <option value="title">按书名</option>
              <option value="author">按作者</option>
            </select>
            <div className="hidden rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-subtle)] p-0.5 sm:flex">
              {([['grid', '封面网格', LayoutGrid], ['list', '紧凑列表', List]] as const).map(([v, title, Icon]) => (
                <button
                  key={v}
                  type="button"
                  onClick={() => updateSearch({ view: v })}
                  title={title}
                  className={`inline-flex h-7 w-7 items-center justify-center rounded-md ${
                    viewMode === v ? 'bg-[var(--accent-soft)] text-[var(--accent)]' : 'text-[var(--ink-secondary)]'
                  }`}
                >
                  <Icon className="h-3.5 w-3.5" />
                </button>
              ))}
            </div>
            <button type="button" onClick={toggleTheme} className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)] lg:hidden">
              {theme === 'light' ? <Moon className="h-4 w-4" /> : <Sun className="h-4 w-4" />}
            </button>
          </div>
        </header>

        <div className="flex-1 overflow-y-auto px-4 pb-16 pt-5 lg:px-7">
          {/* Mobile Quick Status Bar */}
          <div className="mb-4 flex gap-1.5 overflow-x-auto pb-1 lg:hidden">
            {([['all', `全部 (${counts.all})`], ['reading', `在读 (${counts.reading})`], ['unread', `想读 (${counts.unread})`], ['finished', `已读 (${counts.finished})`]] as const).map(([k, label]) => (
              <button
                key={k}
                type="button"
                onClick={() => updateSearch({ status: k === 'all' ? undefined : k, shelf: undefined })}
                className={`shrink-0 ${pillCls((search.status || 'all') === k && !search.shelf)} px-3 py-1`}
              >
                {label}
              </button>
            ))}
          </div>

          {continueBooks.length > 0 && !hasActiveFilter && (
            <section className="mb-8">
              <div className="mb-3 flex items-baseline justify-between">
                <h2 className="font-editorial text-[19px] font-semibold">继续阅读</h2>
                <span className="text-[12.5px] text-[var(--ink-muted)]">点击卡片直接回到上次进度</span>
              </div>
              <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2 xl:grid-cols-3">
                {continueBooks.map((b) => {
                  const pct = Math.round(b.state.total_progression * 100);
                  return (
                    <button
                      key={b.id}
                      type="button"
                      onClick={() => navigate({ to: '/read/$bookId', params: { bookId: b.id } })}
                      className="flex gap-3.5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-3 text-left shadow-xs transition hover:-translate-y-0.5 hover:border-[var(--border-strong)] hover:shadow-md"
                    >
                      <div className="h-[82px] w-[56px] shrink-0 overflow-hidden rounded-[5px] shadow-sm">
                        <BookCover bookId={b.id} title={b.title} authors={b.authors} language={b.language} coverUrl={b.cover_url} compact />
                      </div>
                      <div className="flex min-w-0 flex-1 flex-col">
                        <div className="font-editorial truncate text-[15px] font-semibold">{b.title}</div>
                        <div className="mt-0.5 truncate text-[12px] text-[var(--ink-secondary)]">{b.authors || '未知作者'}</div>
                        <div className="mt-auto pt-2">
                          <ProgressBar pct={pct} />
                          <div className="mt-1.5 flex items-center justify-between text-[11.5px] text-[var(--ink-muted)]">
                            <span>{pct}%</span>
                            <span className="rounded-full bg-[var(--accent-soft)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--accent)]">
                              {MODE_LABELS[b.state.bilingual_mode] || '纯原文'}
                            </span>
                          </div>
                        </div>
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>
          )}

          <section>
            <div className="mb-3.5 flex flex-wrap items-baseline justify-between gap-2">
              <div className="flex items-center gap-2.5">
                <h2 className="font-editorial text-[19px] font-semibold">{heading}</h2>
                <span className="text-[12.5px] text-[var(--ink-muted)]">{books.length} 本</span>
                {hasActiveFilter && (
                  <button type="button" onClick={() => navigate({ search: {} })} className="text-[12px] font-medium text-[var(--accent)] hover:underline">
                    清除筛选
                  </button>
                )}
              </div>
              <span className="hidden text-[12px] text-[var(--ink-muted)] sm:inline">点击书籍查看详情 · 悬停封面快捷阅读</span>
            </div>

            {isLoading ? (
              <div className="py-16 text-center text-sm text-[var(--ink-muted)]">正在加载书库…</div>
            ) : books.length === 0 ? (
              <div className="rounded-2xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-surface)] px-6 py-14 text-center">
                <div className="font-editorial text-[17px] font-semibold">{counts.all === 0 ? '书库还是空的' : '当前筛选下暂无书籍'}</div>
                <p className="mt-1.5 text-[13px] text-[var(--ink-muted)]">
                  {counts.all === 0
                    ? user.role === 'admin'
                      ? '前往管理后台上传第一本标准 EPUB 电子书，开启双语精读。'
                      : '书库尚未添加书籍，请联系管理员导入。'
                    : '试试重置筛选条件或换个搜索关键词。'}
                </p>
                <div className="mt-4 flex justify-center gap-2">
                  {hasActiveFilter && (
                    <button type="button" onClick={() => navigate({ search: {} })} className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3.5 py-1.5 text-[13px] font-medium hover:bg-[var(--bg-subtle)]">
                      重置筛选
                    </button>
                  )}
                  {user.role === 'admin' && (
                    <button type="button" onClick={() => navigate({ to: '/admin', search: { tab: 'books' } })} className="lecto-btn-ink rounded-md px-3.5 py-1.5 text-[13px] font-medium transition hover:opacity-90">
                      前往管理后台上传 EPUB
                    </button>
                  )}
                </div>
              </div>
            ) : viewMode === 'grid' ? (
              <div className="grid grid-cols-2 gap-x-4 gap-y-6 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5 2xl:grid-cols-6">
                {books.map((b) => {
                  const pct = Math.round(b.state.total_progression * 100);
                  const cachedBadgeCount = b.language.toLowerCase().startsWith('zh') ? 0 : b.cached_chapters_count;
                  return (
                    <div key={b.id} onClick={() => updateSearch({ book: b.id })} className="group flex cursor-pointer flex-col">
                      <div className="relative aspect-[2/3] overflow-hidden rounded-[7px] shadow-md transition duration-200 group-hover:-translate-y-1 group-hover:shadow-xl">
                        <BookCover bookId={b.id} title={b.title} authors={b.authors} language={b.language} coverUrl={b.cover_url} />
                        {b.language && (
                          <span className="absolute right-2 top-2 rounded bg-black/55 px-1.5 py-0.5 text-[10px] font-semibold uppercase text-[#FAF8F4] backdrop-blur-xs">
                            {b.language.split('-')[0]}
                          </span>
                        )}
                        <div className="absolute left-2 top-2">
                          <TranslationJobBadge job={b.active_translation_job} cachedCount={cachedBadgeCount} compact={b.cached_chapters_count < b.chapter_count} />
                        </div>
                        <button
                          type="button"
                          onClick={(e) => { e.stopPropagation(); navigate({ to: '/read/$bookId', params: { bookId: b.id } }); }}
                          className="absolute inset-x-2 bottom-2 hidden translate-y-1 items-center justify-center rounded-md bg-[#1C1915]/90 py-1.5 text-[12px] font-medium text-[#FAF8F4] opacity-0 backdrop-blur-sm transition group-hover:translate-y-0 group-hover:opacity-100 lg:flex"
                        >
                          {pct > 0 ? `▶ 继续阅读 (${pct}%)` : '▶ 开始阅读'}
                        </button>
                      </div>
                      <div className="mt-2.5">
                        <div className="font-editorial line-clamp-2 text-[14.5px] font-semibold leading-snug">{b.title}</div>
                        <div className="mt-0.5 truncate text-[12px] text-[var(--ink-secondary)]">{b.authors || '未知作者'}</div>
                        <div className="mt-1.5 flex items-center gap-2">
                          <span
                            className="h-1.5 w-1.5 shrink-0 rounded-full"
                            style={{ background: b.state.status === 'reading' ? 'var(--accent)' : b.state.status === 'finished' ? 'var(--success)' : 'var(--border-strong)' }}
                          />
                          <ProgressBar pct={pct} className="flex-1" />
                          <span className="text-[11px] text-[var(--ink-muted)]">{pct > 0 ? `${pct}%` : STATUS_LABELS[b.state.status] || '想读'}</span>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            ) : (
              <div className="overflow-hidden rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-surface)]">
                {books.map((b) => {
                  const pct = Math.round(b.state.total_progression * 100);
                  return (
                    <div
                      key={b.id}
                      onClick={() => updateSearch({ book: b.id })}
                      className="flex cursor-pointer items-center gap-3.5 border-b border-[var(--border-hairline)] px-4 py-2.5 transition last:border-b-0 hover:bg-[var(--bg-subtle)]"
                    >
                      <div className="h-[52px] w-[36px] shrink-0 overflow-hidden rounded shadow-xs">
                        <BookCover bookId={b.id} title={b.title} authors={b.authors} language={b.language} coverUrl={b.cover_url} compact />
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <div className="font-editorial truncate text-[15px] font-semibold">{b.title}</div>
                          <TranslationJobBadge job={b.active_translation_job} cachedCount={0} />
                        </div>
                        <div className="truncate text-[12px] text-[var(--ink-secondary)]">
                          {b.authors || '未知作者'} · {(b.language || 'EPUB').toUpperCase()} · {b.cached_chapters_count}/{b.chapter_count} 章已缓存译文
                        </div>
                      </div>
                      <div className="hidden w-24 sm:block">
                        <ProgressBar pct={pct} />
                        <div className="mt-1 text-[11px] text-[var(--ink-muted)]">{pct}% · {STATUS_LABELS[b.state.status]}</div>
                      </div>
                      <button
                        type="button"
                        onClick={(e) => { e.stopPropagation(); navigate({ to: '/read/$bookId', params: { bookId: b.id } }); }}
                        className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1 text-[12px] font-medium hover:bg-[var(--bg-hover)]"
                      >
                        阅读
                      </button>
                    </div>
                  );
                })}
              </div>
            )}
          </section>
        </div>
      </main>

      <BookDetailDrawer bookId={search.book || null} user={user} shelves={shelves} onClose={() => updateSearch({ book: undefined })} />
    </div>
  );
}
