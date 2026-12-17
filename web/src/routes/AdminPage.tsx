import { useEffect, useRef, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useNavigate, useSearch } from '@tanstack/react-router';
import { ArrowLeft, Copy, ImagePlus, ShieldAlert, UserPlus } from 'lucide-react';
import { AdminBooksWorkbench } from '@/components/AdminBooksWorkbench';
import { AiConfigForm } from '@/components/AiConfigForm';
import { BookCover } from '@/components/BookCover';
import { Modal, useToastMutation } from '@/components/shared';
import { api, type BookSummaryDto } from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';

export interface AdminSearch {
  tab?: 'books' | 'ai' | 'users';
  edit?: string;
}

const EMPTY_META = { title: '', authors: '', language: '', publisher: '', isbn: '', description: '' };
type MetaKey = keyof typeof EMPTY_META;

const META_ROWS: { cols?: string; fields: [MetaKey, string, string?, string?][] }[] = [
  { fields: [['title', '书名']] },
  { cols: 'grid grid-cols-1 gap-3 sm:grid-cols-3', fields: [['authors', '作者', 'sm:col-span-2'], ['language', '语言码', undefined, 'en / zh-CN']] },
  { cols: 'grid grid-cols-1 gap-3 sm:grid-cols-2', fields: [['publisher', '出版社'], ['isbn', 'ISBN']] },
];

const EMPTY_USER = { username: '', display_name: '', password: '' };

export function AdminPage() {
  const search = useSearch({ from: '/admin' });
  const navigate = useNavigate({ from: '/admin' });
  const pushToast = useUiStore((s) => s.pushToast);

  const activeTab = search.tab || 'books';
  const editBookId = search.edit ?? null;
  const coverInputRef = useRef<HTMLInputElement>(null);

  const [deleteBookTarget, setDeleteBookTarget] = useState<BookSummaryDto | null>(null);
  const [meta, setMeta] = useState(EMPTY_META);
  const [inviteUrl, setInviteUrl] = useState('');
  const [newUserOpen, setNewUserOpen] = useState(false);
  const [newUser, setNewUser] = useState(EMPTY_USER);

  const setEditBookId = (id: string | null) =>
    navigate({ search: (s: AdminSearch) => ({ ...s, edit: id ?? undefined }), replace: true });

  const { data: globalAi, isLoading: aiConfigLoading } = useQuery({
    queryKey: ['admin-ai-config'],
    queryFn: api.adminGetAiConfig,
  });
  const { data: booksRes } = useQuery({
    queryKey: ['books', 'admin-all'],
    queryFn: () => api.listBooks({ sort: 'added' }),
  });
  const { data: users = [] } = useQuery({
    queryKey: ['admin-users'],
    queryFn: api.adminListUsers,
    enabled: activeTab === 'users',
  });
  const { data: editingDetail } = useQuery({
    queryKey: ['book-detail', editBookId],
    queryFn: () => api.getBookDetail(editBookId!),
    enabled: Boolean(editBookId),
  });

  useEffect(() => {
    if (!editingDetail) return;
    setMeta({
      title: editingDetail.title,
      authors: editingDetail.authors,
      language: editingDetail.language,
      publisher: editingDetail.publisher,
      isbn: editingDetail.isbn,
      description: editingDetail.description,
    });
  }, [editingDetail]);

  const saveMetaMut = useToastMutation({
    mutationFn: () => api.adminUpdateBook(editBookId!, meta),
    invalidate: [['books'], ['book-detail', editBookId], ['admin-book-workbench', editBookId]],
    successMessage: '书籍元数据已更新（原 EPUB 文件未改动）',
    onSuccess: () => setEditBookId(null),
  });

  const replaceCoverMut = useToastMutation({
    mutationFn: (file: File) => api.adminReplaceCover(editBookId!, file),
    invalidate: [['books'], ['book-detail', editBookId]],
    successMessage: '封面图已替换',
  });

  const deleteBookMut = useToastMutation({
    mutationFn: api.adminDeleteBook,
    invalidate: [['books'], ['admin-book-workbench']],
    successMessage: '书籍已永久删除',
    onSuccess: () => setDeleteBookTarget(null),
  });

  const copyInvite = (url: string) => navigator.clipboard?.writeText(url).catch(() => {});

  const createInviteMut = useToastMutation({
    mutationFn: api.adminCreateInvite,
    onSuccess: (res) => {
      const url = `${window.location.origin}/invite/${res.token}`;
      setInviteUrl(url);
      copyInvite(url);
      pushToast('一次性邀请链接已生成并复制', 'success');
    },
  });

  const createUserMut = useToastMutation({
    mutationFn: () => api.adminCreateUser(newUser),
    invalidate: [['admin-users']],
    successMessage: '已创建家庭成员账号',
    onSuccess: () => { setNewUserOpen(false); setNewUser(EMPTY_USER); },
  });

  const toggleUserActiveMut = useToastMutation({
    mutationFn: ({ id, is_active }: { id: string; is_active: boolean }) => api.adminUpdateUser(id, { is_active }),
    invalidate: [['admin-users']],
    successMessage: '成员状态已更新',
  });

  const allBooks = booksRes?.items ?? [];

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--bg-canvas)]">
      <header className="shrink-0 border-b border-[var(--border-hairline)] bg-[var(--bg-sidebar)] pt-[env(safe-area-inset-top)]">
        <div className="flex min-h-[44px] items-center justify-between gap-2 px-2.5 sm:h-[38px] sm:min-h-0 sm:gap-3 sm:px-3">
          <div className="flex min-w-0 shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={() => navigate({ to: '/' })}
              className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded px-2 py-1.5 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)] sm:px-1.5 sm:py-0.5 sm:text-[11.5px]"
            >
              <ArrowLeft className="h-3.5 w-3.5 sm:h-3 sm:w-3" /> <span className="hidden sm:inline">返回阅读前台</span><span className="sm:hidden">书库</span>
            </button>
            <span className="hidden h-3 w-px bg-[var(--border-strong)] sm:inline-block" />
            <span className="font-editorial hidden truncate text-[13px] font-semibold sm:inline">Lecto 管理后台</span>
          </div>

          <nav className="no-scrollbar flex min-w-0 items-center gap-0.5 overflow-x-auto">
            {([['books', '书籍与翻译'], ['ai', '全局 AI'], ['users', '家庭成员']] as const).map(([key, label]) => (
              <button
                key={key}
                type="button"
                onClick={() => navigate({ search: { tab: key } })}
                className={`shrink-0 whitespace-nowrap rounded px-2.5 py-1.5 text-[12px] transition sm:py-0.5 sm:text-[11.5px] ${
                  activeTab === key
                    ? 'bg-[var(--bg-surface)] font-medium text-[var(--ink-primary)] shadow-xs'
                    : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]'
                }`}
              >
                {label}
              </button>
            ))}
          </nav>

          <div className="hidden shrink-0 font-mono text-[10.5px] tabular-nums text-[var(--ink-muted)] lg:block">
            全站 {allBooks.length} 本 · 原文件只读
          </div>
        </div>
      </header>

      <main className={activeTab === 'books' ? 'min-h-0 flex-1 overflow-hidden' : 'min-h-0 flex-1 overflow-y-auto p-3.5 pb-[calc(env(safe-area-inset-bottom)+36px)] sm:p-6 lg:p-8'}>
        {activeTab === 'books' && (
          <AdminBooksWorkbench
            books={allBooks}
            aiReady={Boolean(globalAi?.configured)}
            onEditBook={setEditBookId}
            onDeleteBook={setDeleteBookTarget}
            onOpenAiTab={() => navigate({ search: { tab: 'ai' } })}
          />
        )}

        {activeTab === 'ai' && (
          <section className="mx-auto max-w-[700px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-4 shadow-xs sm:p-6">
            <div className="mb-5 flex flex-wrap items-start justify-between gap-2">
              <div>
                <h1 className="font-editorial text-[20px] font-semibold">全局 OpenAI-Compatible AI 接口配置</h1>
                <p className="mt-1 text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                  作为全站默认翻译与划词释义通道，API Key 经 AES-256-GCM 加密存储，全站译文缓存跨成员共享复用。
                </p>
              </div>
              <span className={`rounded-full px-2.5 py-0.5 text-[11px] font-medium ${globalAi?.configured ? 'bg-[var(--success-soft)] text-[var(--success)]' : 'bg-[var(--accent-soft)] text-[var(--accent)]'}`}>
                {globalAi?.configured ? '已配置 · 全局生效' : '未配置'}
              </span>
            </div>
            {aiConfigLoading ? (
              <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] py-10 text-center text-[13px] text-[var(--ink-muted)]">正在读取全局 AI 配置…</div>
            ) : (
              <AiConfigForm initial={globalAi} />
            )}
          </section>
        )}

        {activeTab === 'users' && (
          <section className="mx-auto max-w-[720px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-4 shadow-xs sm:p-6">
            <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
              <div>
                <h1 className="font-editorial text-[20px] font-semibold">家庭成员管理</h1>
                <p className="mt-0.5 text-[12.5px] text-[var(--ink-secondary)]">公开注册已关闭；成员仅见纯净阅读前台，个人进度、划线与书架严格隔离。</p>
              </div>
              <div className="flex flex-wrap gap-2">
                <button type="button" onClick={() => setNewUserOpen((v) => !v)} className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px] font-medium hover:bg-[var(--bg-subtle)]">
                  <UserPlus className="h-3.5 w-3.5" /> 直接创建
                </button>
                <button type="button" onClick={() => createInviteMut.mutate()} disabled={createInviteMut.isPending} className="lecto-btn-ink inline-flex items-center gap-1 rounded-md px-3 py-1.5 text-[12.5px] font-medium transition hover:opacity-90">
                  ＋ 生成一次性邀请链接
                </button>
              </div>
            </div>

            {inviteUrl && (
              <div className="mb-4 flex items-center justify-between gap-2 rounded-lg bg-[var(--accent-soft)] px-3 py-2 text-[12.5px]">
                <code className="min-w-0 truncate">{inviteUrl}</code>
                <button type="button" onClick={() => { copyInvite(inviteUrl); pushToast('邀请链接已复制'); }} className="inline-flex shrink-0 items-center gap-1 rounded-md bg-[var(--accent)] px-2.5 py-1 text-[12px] font-medium text-[#FFFBF7]">
                  <Copy className="h-3 w-3" /> 复制
                </button>
              </div>
            )}

            {newUserOpen && (
              <form onSubmit={(e) => { e.preventDefault(); createUserMut.mutate(); }} className="mb-4 grid grid-cols-1 gap-2.5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-4 sm:grid-cols-3">
                <input required value={newUser.username} onChange={(e) => setNewUser((u) => ({ ...u, username: e.target.value }))} placeholder="用户名（字母/数字）" className="lecto-input py-1.5" />
                <input required value={newUser.display_name} onChange={(e) => setNewUser((u) => ({ ...u, display_name: e.target.value }))} placeholder="显示名称" className="lecto-input py-1.5" />
                <input required type="password" minLength={6} value={newUser.password} onChange={(e) => setNewUser((u) => ({ ...u, password: e.target.value }))} placeholder="初始密码（≥6位）" className="lecto-input py-1.5" />
                <div className="flex justify-end gap-2 sm:col-span-3">
                  <button type="button" onClick={() => setNewUserOpen(false)} className="rounded-md px-3 py-1 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]">取消</button>
                  <button type="submit" disabled={createUserMut.isPending} className="lecto-btn-ink rounded-md px-3.5 py-1 text-[12px] font-medium">创建成员</button>
                </div>
              </form>
            )}

            <div className="divide-y divide-[var(--border-hairline)]">
              {users.map((u) => (
                <div key={u.id} className="flex flex-wrap items-center justify-between gap-2 py-3">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-1.5 text-[13.5px] font-medium sm:gap-2">
                      <span>{u.display_name}</span>
                      <span className="rounded-full bg-[var(--bg-subtle)] px-2 py-0.5 text-[11px] text-[var(--ink-secondary)]">{u.role}</span>
                      {!u.is_active && <span className="rounded-full bg-[var(--danger-soft)] px-2 py-0.5 text-[11px] text-[var(--danger)]">已停用</span>}
                    </div>
                    <div className="mt-0.5 text-[12px] text-[var(--ink-muted)]">@{u.username} · 加入于 {new Date(u.created_at).toLocaleDateString()}</div>
                  </div>
                  {u.role !== 'admin' && (
                    <button type="button" onClick={() => toggleUserActiveMut.mutate({ id: u.id, is_active: !u.is_active })} className="shrink-0 rounded-md border border-[var(--border-hairline)] px-2.5 py-1.5 text-[12px] hover:bg-[var(--bg-subtle)] sm:py-1">
                      {u.is_active ? '停用账号' : '重新启用'}
                    </button>
                  )}
                </div>
              ))}
            </div>
          </section>
        )}
      </main>

      <Modal
        open={Boolean(editBookId && editingDetail)}
        onClose={() => setEditBookId(null)}
        title="编辑书籍元数据与封面"
        footer={
          <>
            <button type="button" onClick={() => setEditBookId(null)} className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px] hover:bg-[var(--bg-subtle)]">取消</button>
            <button type="button" disabled={saveMetaMut.isPending} onClick={() => saveMetaMut.mutate()} className="lecto-btn-ink rounded-md px-4 py-1.5 text-[12.5px] font-medium hover:opacity-90">
              {saveMetaMut.isPending ? '保存中…' : '保存元数据'}
            </button>
          </>
        }
      >
        {editingDetail && (
          <div className="space-y-3.5">
            <div className="text-[12px] text-[var(--accent)]">ⓘ 修改仅保存在数据库元数据层，绝不改写不可变原始 EPUB 文件。</div>
            <div className="flex items-center gap-3.5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3">
              <div className="h-[68px] w-[46px] shrink-0 overflow-hidden rounded shadow-xs">
                <BookCover bookId={editingDetail.id} title={meta.title || editingDetail.title} authors={meta.authors || editingDetail.authors} language={meta.language} coverUrl={editingDetail.cover_url} compact />
              </div>
              <div>
                <div className="text-[12.5px] font-medium">封面图片</div>
                <div className="mt-0.5 text-[11.5px] text-[var(--ink-muted)]">支持 JPG / PNG / WebP（≤10MB）</div>
                <input
                  ref={coverInputRef}
                  type="file"
                  accept="image/jpeg,image/png,image/webp,image/gif"
                  className="hidden"
                  onChange={(e) => { const f = e.target.files?.[0]; if (f) replaceCoverMut.mutate(f); e.target.value = ''; }}
                />
                <button type="button" onClick={() => coverInputRef.current?.click()} disabled={replaceCoverMut.isPending} className="mt-2 inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--bg-subtle)]">
                  <ImagePlus className="h-3.5 w-3.5" /> {replaceCoverMut.isPending ? '上传中…' : '替换封面图'}
                </button>
              </div>
            </div>

            {META_ROWS.map(({ cols, fields }) => (
              <div key={fields[0][0]} className={cols}>
                {fields.map(([key, label, span, placeholder]) => (
                  <div key={key} className={span}>
                    <label className="lecto-label">{label}</label>
                    <input value={meta[key]} onChange={(e) => setMeta((m) => ({ ...m, [key]: e.target.value }))} placeholder={placeholder} className="lecto-input py-1.5" />
                  </div>
                ))}
              </div>
            ))}
            <div>
              <label className="lecto-label">简介</label>
              <textarea rows={3} value={meta.description} onChange={(e) => setMeta((m) => ({ ...m, description: e.target.value }))} className="lecto-input py-1.5" />
            </div>
          </div>
        )}
      </Modal>

      <Modal
        open={Boolean(deleteBookTarget)}
        onClose={() => setDeleteBookTarget(null)}
        title="确认删除书籍"
        icon={<ShieldAlert className="h-4 w-4 text-[var(--danger)]" />}
        maxWidth="max-w-[410px]"
        footer={
          <>
            <button type="button" onClick={() => setDeleteBookTarget(null)} className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px]">取消</button>
            <button type="button" disabled={deleteBookMut.isPending} onClick={() => deleteBookTarget && deleteBookMut.mutate(deleteBookTarget.id)} className="rounded-md bg-[var(--danger)] px-3.5 py-1.5 text-[12.5px] font-medium text-white">
              {deleteBookMut.isPending ? '删除中…' : '确认永久删除'}
            </button>
          </>
        }
      >
        <p className="text-[13.5px] leading-relaxed text-[var(--ink-secondary)]">
          确定要从全站书库永久删除《<strong className="text-[var(--ink-primary)]">{deleteBookTarget?.title}</strong>》吗？关联的原始文件、译文缓存与划线记录将被一并清理。
        </p>
      </Modal>
    </div>
  );
}
