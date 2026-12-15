import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useSearch } from '@tanstack/react-router';
import { ArrowLeft, Copy, ImagePlus, ShieldAlert, UserPlus } from 'lucide-react';
import { AdminBooksWorkbench } from '@/components/AdminBooksWorkbench';
import { AiConfigForm } from '@/components/AiConfigForm';
import { BookCover } from '@/components/BookCover';
import { Modal, useToastMutation } from '@/components/shared';
import {
  api,
  type AiConfigPatch,
  type BookSummaryDto,
  type TestAiConnectionResponse,
  type UploadedBookResult,
} from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';

export interface AdminSearch {
  tab?: 'books' | 'ai' | 'users';
  edit?: string;
}

const EMPTY_META = { title: '', authors: '', language: '', publisher: '', isbn: '', tags: '', description: '' };
const EMPTY_USER = { username: '', display_name: '', password: '' };

export function AdminPage() {
  const search = useSearch({ from: '/admin' }) as AdminSearch;
  const navigate = useNavigate({ from: '/admin' });
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);

  const activeTab = search.tab || 'books';
  const coverInputRef = useRef<HTMLInputElement>(null);

  const [uploadLogs, setUploadLogs] = useState<UploadedBookResult[]>([]);
  const [editBookId, setEditBookId] = useState<string | null>(search.edit || null);
  const [deleteBookTarget, setDeleteBookTarget] = useState<BookSummaryDto | null>(null);
  const [meta, setMeta] = useState(EMPTY_META);
  const [aiTestResult, setAiTestResult] = useState<TestAiConnectionResponse | null>(null);
  const [inviteUrl, setInviteUrl] = useState('');
  const [newUserOpen, setNewUserOpen] = useState(false);
  const [newUser, setNewUser] = useState(EMPTY_USER);

  useEffect(() => { if (search.edit) setEditBookId(search.edit); }, [search.edit]);

  const { data: globalAi, isLoading: aiConfigLoading } = useQuery({
    queryKey: ['admin-ai-config'],
    queryFn: () => api.adminGetAiConfig(),
  });
  const { data: booksRes } = useQuery({
    queryKey: ['books', 'admin-all'],
    queryFn: () => api.listBooks({ sort: 'added', limit: 200 }),
  });
  const { data: users = [] } = useQuery({
    queryKey: ['admin-users'],
    queryFn: () => api.adminListUsers(),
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
      tags: editingDetail.tags.join(', '),
      description: editingDetail.description,
    });
  }, [editingDetail]);

  const uploadMut = useToastMutation({
    mutationFn: (files: File[]) => api.adminUploadBooks(files),
    invalidate: [['books'], ['tags']],
    onSuccess: (res) => {
      setUploadLogs((prev) => [...res.results, ...prev].slice(0, 10));
      const added = res.results.filter((r) => !r.duplicate).length;
      const dups = res.results.length - added;
      if (added > 0 && dups > 0) pushToast(`已入库 ${added} 本新书，跳过 ${dups} 本重复文件`, 'success');
      else if (added > 0) pushToast(`成功入库 ${added} 本 EPUB 并完成正文体检`, 'success');
      else pushToast('检测到重复文件（SHA-256 一致），已自动跳过');
    },
  });

  const saveGlobalAiMut = useToastMutation({
    mutationFn: (patch: AiConfigPatch) => api.adminUpdateAiConfig(patch),
    invalidate: [['user-ai-settings'], ['admin-book-workbench']],
    successMessage: '全局 AI 配置已 AES-256-GCM 加密保存',
    onSuccess: (res) => qc.setQueryData(['admin-ai-config'], res),
  });

  const testGlobalAiMut = useToastMutation({
    mutationFn: (req: { base_url?: string; api_key?: string; model?: string }) => api.adminTestAiConfig(req),
    onSuccess: (res) => {
      setAiTestResult(res);
      pushToast(res.ok ? `全局 AI 连通性测试通过（${res.latency_ms}ms）` : res.error || '连通性测试失败', res.ok ? 'success' : 'error');
    },
  });

  const saveMetaMut = useToastMutation({
    mutationFn: () =>
      api.adminUpdateBook(editBookId!, {
        title: meta.title,
        authors: meta.authors,
        language: meta.language,
        publisher: meta.publisher,
        isbn: meta.isbn,
        description: meta.description,
        tags: meta.tags.split(/[,，]/).map((s) => s.trim()).filter(Boolean),
      }),
    invalidate: [['books'], ['tags'], ['book-detail', editBookId], ['admin-book-workbench', editBookId]],
    successMessage: '书籍元数据已更新（原 EPUB 文件未改动）',
    onSuccess: () => {
      setEditBookId(null);
      navigate({ search: { tab: 'books' }, replace: true });
    },
  });

  const replaceCoverMut = useToastMutation({
    mutationFn: (file: File) => api.adminReplaceCover(editBookId!, file),
    invalidate: [['books'], ['book-detail', editBookId]],
    successMessage: '封面图已替换',
  });

  const deleteBookMut = useToastMutation({
    mutationFn: (id: string) => api.adminDeleteBook(id),
    invalidate: [['books'], ['tags'], ['admin-book-workbench']],
    successMessage: '书籍已永久删除',
    onSuccess: () => setDeleteBookTarget(null),
  });

  const createInviteMut = useToastMutation({
    mutationFn: () => api.adminCreateInvite(),
    onSuccess: (res) => {
      const url = `${window.location.origin}/invite/${res.token}`;
      setInviteUrl(url);
      navigator.clipboard?.writeText(url).catch(() => {});
      pushToast('一次性邀请链接已生成并复制', 'success');
    },
  });

  const createUserMut = useToastMutation({
    mutationFn: () => api.adminCreateUser({ ...newUser, role: 'member' }),
    invalidate: [['admin-users']],
    successMessage: '已创建家庭成员账号',
    onSuccess: () => { setNewUserOpen(false); setNewUser(EMPTY_USER); },
  });

  const toggleUserActiveMut = useToastMutation({
    mutationFn: ({ id, is_active }: { id: string; is_active: boolean }) => api.adminUpdateUser(id, { is_active }),
    invalidate: [['admin-users']],
    successMessage: '成员状态已更新',
  });

  const handleFiles = (fileList: FileList | null) => {
    if (!fileList?.length) return;
    const epubs = Array.from(fileList).filter((f) => f.name.toLowerCase().endsWith('.epub'));
    if (!epubs.length) { pushToast('仅支持上传标准 .epub 文件', 'error'); return; }
    uploadMut.mutate(epubs);
  };

  const allBooks = booksRes?.items ?? [];

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--bg-canvas)]">
      <header className="flex h-[38px] shrink-0 items-center justify-between gap-3 border-b border-[var(--border-hairline)] bg-[var(--bg-sidebar)] px-3">
        <div className="flex min-w-0 items-center gap-2">
          <button
            type="button"
            onClick={() => navigate({ to: '/' })}
            className="inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[11.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
          >
            <ArrowLeft className="h-3 w-3" /> 返回阅读前台
          </button>
          <span className="hidden h-3 w-px bg-[var(--border-strong)] sm:inline-block" />
          <span className="font-editorial hidden truncate text-[13px] font-semibold sm:inline">Lecto 管理后台</span>
        </div>

        <nav className="flex items-center gap-0.5">
          {([['books', '书籍与翻译'], ['ai', '全局 AI'], ['users', '家庭成员']] as const).map(([key, label]) => (
            <button
              key={key}
              type="button"
              onClick={() => navigate({ search: { tab: key } })}
              className={`rounded px-2.5 py-0.5 text-[11.5px] transition ${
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
      </header>

      <main className={activeTab === 'books' ? 'min-h-0 flex-1 overflow-hidden' : 'min-h-0 flex-1 overflow-y-auto p-6 lg:p-8'}>
        {activeTab === 'books' && (
          <AdminBooksWorkbench
            books={allBooks}
            aiReady={Boolean(globalAi?.configured)}
            uploading={uploadMut.isPending}
            uploadLogs={uploadLogs}
            onClearUploadLogs={() => setUploadLogs([])}
            onUploadFiles={handleFiles}
            onEditBook={(id) => setEditBookId(id)}
            onDeleteBook={(b) => setDeleteBookTarget(b)}
            onOpenAiTab={() => navigate({ search: { tab: 'ai' } })}
          />
        )}

        {activeTab === 'ai' && (
          <section className="mx-auto max-w-[700px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 shadow-xs">
            <div className="mb-5 flex flex-wrap items-start justify-between gap-2">
              <div>
                <h1 className="font-editorial text-[20px] font-semibold">全局 OpenAI-Compatible AI 接口配置</h1>
                <p className="mt-1 text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                  作为全站默认翻译与划词释义通道，API Key 经 AES-256-GCM 加密存储，全站译文缓存跨成员共享复用。
                </p>
              </div>
              <span
                className={`rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
                  globalAi?.configured ? 'bg-[var(--success-soft)] text-[var(--success)]' : 'bg-[var(--accent-soft)] text-[var(--accent)]'
                }`}
              >
                {globalAi?.configured ? '已配置 · 全局生效' : '未配置'}
              </span>
            </div>

            {aiConfigLoading ? (
              <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] py-10 text-center text-[13px] text-[var(--ink-muted)]">
                正在读取全局 AI 配置…
              </div>
            ) : (
              <AiConfigForm
                initial={globalAi}
                saving={saveGlobalAiMut.isPending}
                testing={testGlobalAiMut.isPending}
                testResult={aiTestResult}
                saveLabel="保存全局配置"
                onSave={(patch) => saveGlobalAiMut.mutate(patch)}
                onTest={(req) => testGlobalAiMut.mutate(req)}
                onClearTest={() => setAiTestResult(null)}
              />
            )}
          </section>
        )}

        {activeTab === 'users' && (
          <section className="mx-auto max-w-[720px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 shadow-xs">
            <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
              <div>
                <h1 className="font-editorial text-[20px] font-semibold">家庭成员管理</h1>
                <p className="mt-0.5 text-[12.5px] text-[var(--ink-secondary)]">
                  公开注册已关闭；成员仅见纯净阅读前台，个人进度、划线与书架严格隔离。
                </p>
              </div>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={() => setNewUserOpen((v) => !v)}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px] font-medium hover:bg-[var(--bg-subtle)]"
                >
                  <UserPlus className="h-3.5 w-3.5" /> 直接创建
                </button>
                <button
                  type="button"
                  onClick={() => createInviteMut.mutate()}
                  disabled={createInviteMut.isPending}
                  className="lecto-btn-ink inline-flex items-center gap-1 rounded-md px-3 py-1.5 text-[12.5px] font-medium transition hover:opacity-90"
                >
                  ＋ 生成一次性邀请链接
                </button>
              </div>
            </div>

            {inviteUrl && (
              <div className="mb-4 flex items-center justify-between gap-2 rounded-lg bg-[var(--accent-soft)] px-3 py-2 text-[12.5px]">
                <code className="truncate">{inviteUrl}</code>
                <button
                  type="button"
                  onClick={() => { navigator.clipboard?.writeText(inviteUrl).catch(() => {}); pushToast('邀请链接已复制'); }}
                  className="inline-flex shrink-0 items-center gap-1 rounded-md bg-[var(--accent)] px-2.5 py-1 text-[12px] font-medium text-[#FFFBF7]"
                >
                  <Copy className="h-3 w-3" /> 复制
                </button>
              </div>
            )}

            {newUserOpen && (
              <form
                onSubmit={(e) => { e.preventDefault(); createUserMut.mutate(); }}
                className="mb-4 grid grid-cols-1 gap-2.5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-4 sm:grid-cols-3"
              >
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
                <div key={u.id} className="flex items-center justify-between py-3">
                  <div>
                    <div className="flex items-center gap-2 text-[13.5px] font-medium">
                      <span>{u.display_name}</span>
                      <span className="rounded-full bg-[var(--bg-subtle)] px-2 py-0.5 text-[11px] text-[var(--ink-secondary)]">{u.role}</span>
                      {!u.is_active && <span className="rounded-full bg-[var(--danger-soft)] px-2 py-0.5 text-[11px] text-[var(--danger)]">已停用</span>}
                    </div>
                    <div className="mt-0.5 text-[12px] text-[var(--ink-muted)]">
                      @{u.username} · 加入于 {new Date(u.created_at).toLocaleDateString()}
                    </div>
                  </div>
                  {u.role !== 'admin' && (
                    <button
                      type="button"
                      onClick={() => toggleUserActiveMut.mutate({ id: u.id, is_active: !u.is_active })}
                      className="rounded-md border border-[var(--border-hairline)] px-2.5 py-1 text-[12px] hover:bg-[var(--bg-subtle)]"
                    >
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
            <button type="button" onClick={() => setEditBookId(null)} className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px] hover:bg-[var(--bg-subtle)]">
              取消
            </button>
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
                <button
                  type="button"
                  onClick={() => coverInputRef.current?.click()}
                  disabled={replaceCoverMut.isPending}
                  className="mt-2 inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--bg-subtle)]"
                >
                  <ImagePlus className="h-3.5 w-3.5" /> {replaceCoverMut.isPending ? '上传中…' : '替换封面图'}
                </button>
              </div>
            </div>

            <div>
              <label className="lecto-label">书名</label>
              <input value={meta.title} onChange={(e) => setMeta((m) => ({ ...m, title: e.target.value }))} className="lecto-input py-1.5" />
            </div>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              <div className="sm:col-span-2">
                <label className="lecto-label">作者</label>
                <input value={meta.authors} onChange={(e) => setMeta((m) => ({ ...m, authors: e.target.value }))} className="lecto-input py-1.5" />
              </div>
              <div>
                <label className="lecto-label">语言码</label>
                <input value={meta.language} onChange={(e) => setMeta((m) => ({ ...m, language: e.target.value }))} placeholder="en / zh-CN" className="lecto-input py-1.5" />
              </div>
            </div>
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="lecto-label">出版社</label>
                <input value={meta.publisher} onChange={(e) => setMeta((m) => ({ ...m, publisher: e.target.value }))} className="lecto-input py-1.5" />
              </div>
              <div>
                <label className="lecto-label">ISBN</label>
                <input value={meta.isbn} onChange={(e) => setMeta((m) => ({ ...m, isbn: e.target.value }))} className="lecto-input py-1.5" />
              </div>
            </div>
            <div>
              <label className="lecto-label">标签（逗号分隔）</label>
              <input value={meta.tags} onChange={(e) => setMeta((m) => ({ ...m, tags: e.target.value }))} placeholder="科幻, 精读" className="lecto-input py-1.5" />
            </div>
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
            <button type="button" onClick={() => setDeleteBookTarget(null)} className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px]">
              取消
            </button>
            <button
              type="button"
              disabled={deleteBookMut.isPending}
              onClick={() => deleteBookTarget && deleteBookMut.mutate(deleteBookTarget.id)}
              className="rounded-md bg-[var(--danger)] px-3.5 py-1.5 text-[12.5px] font-medium text-white"
            >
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
