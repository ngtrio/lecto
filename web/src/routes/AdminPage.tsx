import { useEffect, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useSearch } from '@tanstack/react-router';
import {
  ArrowLeft,
  CheckCircle2,
  Copy,
  ImagePlus,
  ShieldAlert,
  UserPlus,
  X,
  XCircle,
  Zap,
} from 'lucide-react';
import {
  api,
  type BookDetailDto,
  type BookSummaryDto,
  type TestAiConnectionResponse,
  type UploadedBookResult,
} from '@/lib/api/client';
import { AdminBooksWorkbench } from '@/components/AdminBooksWorkbench';
import { BookCover } from '@/components/BookCover';
import { useUiStore } from '@/stores/uiStore';

export interface AdminSearch {
  tab?: 'books' | 'ai' | 'users';
  edit?: string;
}

const TARGET_LANG_OPTIONS = [
  { value: 'zh-CN', label: '简体中文 (zh-CN)' },
  { value: 'zh-TW', label: '繁體中文 (zh-TW)' },
  { value: 'ja', label: '日本語 (ja)' },
  { value: 'ko', label: '한국어 (ko)' },
  { value: 'en', label: 'English (en)' },
];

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

  // Edit metadata modal state
  const [metaTitle, setMetaTitle] = useState('');
  const [metaAuthors, setMetaAuthors] = useState('');
  const [metaLanguage, setMetaLanguage] = useState('');
  const [metaPublisher, setMetaPublisher] = useState('');
  const [metaIsbn, setMetaIsbn] = useState('');
  const [metaTags, setMetaTags] = useState('');
  const [metaDesc, setMetaDesc] = useState('');

  // Global AI Config state
  const [aiBaseUrl, setAiBaseUrl] = useState('https://api.openai.com/v1');
  const [aiApiKey, setAiApiKey] = useState('');
  const [aiClearKey, setAiClearKey] = useState(false);
  const [aiTranslateModel, setAiTranslateModel] = useState('gpt-4o-mini');
  const [aiLookupModel, setAiLookupModel] = useState('');
  const [aiTargetLang, setAiTargetLang] = useState('zh-CN');
  const [aiSystemPrompt, setAiSystemPrompt] = useState('');
  const [aiTestResult, setAiTestResult] = useState<TestAiConnectionResponse | null>(null);

  // Admin Users state
  const [inviteUrl, setInviteUrl] = useState('');
  const [newUserOpen, setNewUserOpen] = useState(false);
  const [newUsername, setNewUsername] = useState('');
  const [newDisplayName, setNewDisplayName] = useState('');
  const [newPassword, setNewPassword] = useState('');

  useEffect(() => {
    if (search.edit) setEditBookId(search.edit);
  }, [search.edit]);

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
    if (editingDetail) {
      populateEditForm(editingDetail);
    }
  }, [editingDetail]);

  useEffect(() => {
    if (!globalAi) return;
    setAiBaseUrl(globalAi.base_url || 'https://api.openai.com/v1');
    setAiApiKey('');
    setAiClearKey(false);
    setAiTranslateModel(globalAi.translate_model || 'gpt-4o-mini');
    setAiLookupModel(globalAi.lookup_model || '');
    setAiTargetLang(globalAi.target_lang || 'zh-CN');
    setAiSystemPrompt(globalAi.system_prompt || '');
  }, [globalAi]);

  function populateEditForm(b: BookDetailDto) {
    setMetaTitle(b.title);
    setMetaAuthors(b.authors);
    setMetaLanguage(b.language);
    setMetaPublisher(b.publisher);
    setMetaIsbn(b.isbn);
    setMetaTags(b.tags.join(', '));
    setMetaDesc(b.description);
  }

  const uploadMut = useMutation({
    mutationFn: (files: File[]) => api.adminUploadBooks(files),
    onSuccess: (res) => {
      setUploadLogs((prev) => [...res.results, ...prev].slice(0, 10));
      qc.invalidateQueries({ queryKey: ['books'] });
      qc.invalidateQueries({ queryKey: ['tags'] });
      const added = res.results.filter((r) => !r.duplicate);
      const dups = res.results.length - added.length;
      if (added.length > 0 && dups > 0) {
        pushToast(`已入库 ${added.length} 本新书，跳过 ${dups} 本重复文件`, 'success');
      } else if (added.length > 0) {
        pushToast(`成功入库 ${added.length} 本 EPUB 并完成正文体检`, 'success');
      } else {
        pushToast('检测到重复文件（SHA-256 一致），已自动跳过');
      }
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const saveGlobalAiMut = useMutation({
    mutationFn: () =>
      api.adminUpdateAiConfig({
        base_url: aiBaseUrl.trim(),
        api_key: aiApiKey.trim() ? aiApiKey.trim() : undefined,
        clear_api_key: aiClearKey,
        translate_model: aiTranslateModel.trim(),
        lookup_model: aiLookupModel.trim() || null,
        target_lang: aiTargetLang.trim() || 'zh-CN',
        system_prompt: aiSystemPrompt.trim() || null,
      }),
    onSuccess: (res) => {
      qc.setQueryData(['admin-ai-config'], res);
      qc.invalidateQueries({ queryKey: ['user-ai-settings'] });
      qc.invalidateQueries({ queryKey: ['admin-book-workbench'] });
      setAiApiKey('');
      setAiClearKey(false);
      pushToast('全局 AI 配置已 AES-256-GCM 加密保存', 'success');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const testGlobalAiMut = useMutation({
    mutationFn: () =>
      api.adminTestAiConfig({
        base_url: aiBaseUrl.trim() || undefined,
        api_key: aiApiKey.trim() || undefined,
        model: aiTranslateModel.trim() || undefined,
      }),
    onSuccess: (res) => {
      setAiTestResult(res);
      if (res.ok) {
        pushToast(`全局 AI 连通性测试通过（${res.latency_ms}ms）`, 'success');
      } else {
        pushToast(res.error || '连通性测试失败', 'error');
      }
    },
    onError: (e: Error) => {
      setAiTestResult(null);
      pushToast(e.message, 'error');
    },
  });

  const saveMetaMut = useMutation({
    mutationFn: () =>
      api.adminUpdateBook(editBookId!, {
        title: metaTitle,
        authors: metaAuthors,
        language: metaLanguage,
        publisher: metaPublisher,
        isbn: metaIsbn,
        description: metaDesc,
        tags: metaTags
          .split(/[,，]/)
          .map((s) => s.trim())
          .filter(Boolean),
      }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['books'] });
      qc.invalidateQueries({ queryKey: ['tags'] });
      qc.invalidateQueries({ queryKey: ['book-detail', editBookId] });
      qc.invalidateQueries({ queryKey: ['admin-book-workbench', editBookId] });
      setEditBookId(null);
      navigate({ search: { tab: 'books' }, replace: true });
      pushToast('书籍元数据已更新（原 EPUB 文件未改动）', 'success');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const replaceCoverMut = useMutation({
    mutationFn: (file: File) => api.adminReplaceCover(editBookId!, file),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['books'] });
      qc.invalidateQueries({ queryKey: ['book-detail', editBookId] });
      pushToast('封面图已替换', 'success');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const deleteBookMut = useMutation({
    mutationFn: (id: string) => api.adminDeleteBook(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['books'] });
      qc.invalidateQueries({ queryKey: ['tags'] });
      qc.invalidateQueries({ queryKey: ['admin-translation-jobs'] });
      qc.invalidateQueries({ queryKey: ['admin-book-workbench'] });
      setDeleteBookTarget(null);
      pushToast('书籍已永久删除');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const createInviteMut = useMutation({
    mutationFn: () => api.adminCreateInvite(),
    onSuccess: (res) => {
      const url = `${window.location.origin}/invite/${res.token}`;
      setInviteUrl(url);
      navigator.clipboard?.writeText(url).catch(() => {});
      pushToast('一次性邀请链接已生成并复制', 'success');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const createUserMut = useMutation({
    mutationFn: () =>
      api.adminCreateUser({
        username: newUsername,
        display_name: newDisplayName,
        password: newPassword,
        role: 'member',
      }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['admin-users'] });
      setNewUserOpen(false);
      setNewUsername('');
      setNewDisplayName('');
      setNewPassword('');
      pushToast('已创建家庭成员账号', 'success');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const toggleUserActiveMut = useMutation({
    mutationFn: ({ id, is_active }: { id: string; is_active: boolean }) =>
      api.adminUpdateUser(id, { is_active }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['admin-users'] });
      pushToast('成员状态已更新');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const handleFiles = (fileList: FileList | null) => {
    if (!fileList || fileList.length === 0) return;
    const epubs = Array.from(fileList).filter((f) =>
      f.name.toLowerCase().endsWith('.epub'),
    );
    if (epubs.length === 0) {
      pushToast('MVP 仅支持上传标准 .epub 文件', 'error');
      return;
    }
    uploadMut.mutate(epubs);
  };

  const allBooks = booksRes?.items ?? [];
  const aiReady = Boolean(globalAi?.configured);

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--bg-canvas)]">
      {/* Compact 38px Single-Row Admin Top Bar */}
      <header className="flex h-[38px] shrink-0 items-center justify-between gap-3 border-b border-[var(--border-hairline)] bg-[var(--bg-sidebar)] px-3">
        <div className="flex min-w-0 items-center gap-2">
          <button
            type="button"
            onClick={() => navigate({ to: '/' })}
            className="inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[11.5px] text-[var(--ink-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
          >
            <ArrowLeft className="h-3 w-3" />
            返回阅读前台
          </button>
          <span className="hidden h-3 w-px bg-[var(--border-strong)] sm:inline-block" />
          <span className="font-editorial hidden truncate text-[13px] font-semibold text-[var(--ink-primary)] sm:inline">
            Lecto 管理后台
          </span>
        </div>

        <nav className="flex items-center gap-0.5">
          {(
            [
              ['books', '书籍与翻译'],
              ['ai', '全局 AI'],
              ['users', '家庭成员'],
            ] as const
          ).map(([key, label]) => (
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

      {/* Main Content */}
      <main
        className={
          activeTab === 'books'
            ? 'min-h-0 flex-1 overflow-hidden'
            : 'min-h-0 flex-1 overflow-y-auto p-6 lg:p-8'
        }
      >
        {activeTab === 'books' && (
          <AdminBooksWorkbench
            books={allBooks}
            aiReady={aiReady}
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
                <h1 className="font-editorial text-[20px] font-semibold">
                  全局 OpenAI-Compatible AI 接口配置
                </h1>
                <p className="mt-1 text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                  作为全站默认翻译与划词释义通道，API Key 经 AES-256-GCM 加密存储，全站译文缓存跨成员共享复用。
                </p>
              </div>
              <span
                className="rounded-full px-2.5 py-0.5 text-[11px] font-medium"
                style={
                  globalAi?.configured
                    ? { background: 'var(--success-soft)', color: 'var(--success)' }
                    : { background: 'var(--accent-soft)', color: 'var(--accent)' }
                }
              >
                {globalAi?.configured ? '已配置 · 全局生效' : '未配置'}
              </span>
            </div>

            {aiConfigLoading ? (
              <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] py-10 text-center text-[13px] text-[var(--ink-muted)]">
                正在读取全局 AI 配置…
              </div>
            ) : (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  saveGlobalAiMut.mutate();
                }}
                className="space-y-4"
              >
                <div>
                  <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                    Endpoint Base URL
                  </label>
                  <input
                    required
                    value={aiBaseUrl}
                    onChange={(e) => setAiBaseUrl(e.target.value)}
                    placeholder="https://api.deepseek.com/v1 或 http://localhost:11434/v1"
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>

                <div>
                  <div className="mb-1 flex flex-wrap items-center justify-between gap-2">
                    <label className="text-[12.5px] font-medium text-[var(--ink-secondary)]">
                      API Key（服务端 AES-256-GCM 加密落库，本地 Ollama 可留空）
                    </label>
                    {globalAi?.has_api_key && !aiClearKey && (
                      <span className="inline-flex items-center gap-1.5 text-[11.5px] text-[var(--success)]">
                        已加密保存：<code>{globalAi.api_key_masked}</code>
                        <button
                          type="button"
                          onClick={() => setAiClearKey(true)}
                          className="text-[var(--danger)] hover:underline"
                        >
                          清除 Key
                        </button>
                      </span>
                    )}
                    {aiClearKey && (
                      <span className="inline-flex items-center gap-1.5 text-[11.5px] text-[var(--danger)]">
                        保存时将清空已存 Key
                        <button
                          type="button"
                          onClick={() => setAiClearKey(false)}
                          className="text-[var(--ink-secondary)] hover:underline"
                        >
                          撤销
                        </button>
                      </span>
                    )}
                  </div>
                  <input
                    type="password"
                    value={aiApiKey}
                    onChange={(e) => {
                      setAiApiKey(e.target.value);
                      if (e.target.value) setAiClearKey(false);
                    }}
                    placeholder={
                      globalAi?.has_api_key
                        ? '留空则保持当前已加密保存的 Key 不变'
                        : 'sk-...'
                    }
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div>
                    <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                      整章翻译模型（高性价比推荐）
                    </label>
                    <input
                      required
                      value={aiTranslateModel}
                      onChange={(e) => setAiTranslateModel(e.target.value)}
                      placeholder="deepseek-chat / gpt-4o-mini / qwen-plus"
                      className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                      划词释义模型（留空自动复用翻译模型）
                    </label>
                    <input
                      value={aiLookupModel}
                      onChange={(e) => setAiLookupModel(e.target.value)}
                      placeholder="可选，如 gpt-4o-mini"
                      className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                    />
                  </div>
                </div>

                <div>
                  <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                    全站默认目标语言
                  </label>
                  <select
                    value={
                      TARGET_LANG_OPTIONS.some((o) => o.value === aiTargetLang)
                        ? aiTargetLang
                        : 'zh-CN'
                    }
                    onChange={(e) => setAiTargetLang(e.target.value)}
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                  >
                    {TARGET_LANG_OPTIONS.map((opt) => (
                      <option key={opt.value} value={opt.value}>
                        {opt.label}
                      </option>
                    ))}
                  </select>
                </div>

                <div>
                  <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                    翻译系统提示词（System Prompt，可选）
                  </label>
                  <textarea
                    rows={4}
                    value={aiSystemPrompt}
                    onChange={(e) => setAiSystemPrompt(e.target.value)}
                    placeholder="留空则使用 Lecto 内置的文学精读与 XML 编号对齐提示词；修改提示词将自动递增 prompt_version 隔离新旧译文缓存。"
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] leading-relaxed outline-none focus:border-[var(--accent)]"
                  />
                </div>

                {globalAi?.configured && (
                  <div className="text-[11.5px] text-[var(--ink-muted)]">
                    当前 Prompt 版本：v{globalAi.prompt_version}
                    {globalAi.updated_at && (
                      <span>
                        {' '}
                        · 上次更新：{new Date(globalAi.updated_at).toLocaleString()}
                      </span>
                    )}
                  </div>
                )}

                {aiTestResult && (
                  <div
                    className="flex items-start gap-2 rounded-xl border px-3.5 py-2.5 text-[12.5px]"
                    style={
                      aiTestResult.ok
                        ? {
                            background: 'var(--success-soft)',
                            borderColor: 'rgba(53,122,84,0.28)',
                            color: 'var(--success)',
                          }
                        : {
                            background: 'var(--danger-soft)',
                            borderColor: 'rgba(184,66,58,0.28)',
                            color: 'var(--danger)',
                          }
                    }
                  >
                    {aiTestResult.ok ? (
                      <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0" />
                    ) : (
                      <XCircle className="mt-0.5 h-4 w-4 shrink-0" />
                    )}
                    <div className="min-w-0">
                      <div className="font-medium">
                        {aiTestResult.ok
                          ? `连接成功 · 模型 ${aiTestResult.model} · 延迟 ${aiTestResult.latency_ms}ms`
                          : `连接失败 · 模型 ${aiTestResult.model} · 耗时 ${aiTestResult.latency_ms}ms`}
                      </div>
                      {(aiTestResult.reply_preview || aiTestResult.error) && (
                        <div className="mt-0.5 break-words opacity-90">
                          {aiTestResult.ok ? aiTestResult.reply_preview : aiTestResult.error}
                        </div>
                      )}
                    </div>
                  </div>
                )}

                <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border-hairline)] pt-3">
                  <button
                    type="button"
                    disabled={testGlobalAiMut.isPending}
                    onClick={() => testGlobalAiMut.mutate()}
                    className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3.5 py-1.5 text-[12.5px] font-medium hover:bg-[var(--bg-subtle)] disabled:opacity-50"
                  >
                    <Zap className="h-3.5 w-3.5 text-[var(--accent)]" />
                    {testGlobalAiMut.isPending ? '测试连通性中…' : '测试连接'}
                  </button>
                  <button
                    type="submit"
                    disabled={saveGlobalAiMut.isPending}
                    className="rounded-md px-4 py-1.5 text-[13px] font-medium transition hover:opacity-90 disabled:opacity-50"
                    style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                  >
                    {saveGlobalAiMut.isPending ? '保存中…' : '保存全局配置'}
                  </button>
                </div>
              </form>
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
                  <UserPlus className="h-3.5 w-3.5" />
                  直接创建
                </button>
                <button
                  type="button"
                  onClick={() => createInviteMut.mutate()}
                  disabled={createInviteMut.isPending}
                  className="inline-flex items-center gap-1 rounded-md px-3 py-1.5 text-[12.5px] font-medium transition hover:opacity-90"
                  style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                >
                  ＋ 生成一次性邀请链接
                </button>
              </div>
            </div>

            {inviteUrl && (
              <div className="mb-4 flex items-center justify-between gap-2 rounded-lg bg-[var(--accent-soft)] px-3 py-2 text-[12.5px]">
                <code className="truncate text-[var(--ink-primary)]">{inviteUrl}</code>
                <button
                  type="button"
                  onClick={() => {
                    navigator.clipboard?.writeText(inviteUrl).catch(() => {});
                    pushToast('邀请链接已复制');
                  }}
                  className="inline-flex shrink-0 items-center gap-1 rounded-md bg-[var(--accent)] px-2.5 py-1 text-[12px] font-medium text-[#FFFBF7]"
                >
                  <Copy className="h-3 w-3" />
                  复制
                </button>
              </div>
            )}

            {newUserOpen && (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  createUserMut.mutate();
                }}
                className="mb-4 grid grid-cols-1 gap-2.5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-4 sm:grid-cols-3"
              >
                <input
                  required
                  value={newUsername}
                  onChange={(e) => setNewUsername(e.target.value)}
                  placeholder="用户名（字母/数字）"
                  className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                />
                <input
                  required
                  value={newDisplayName}
                  onChange={(e) => setNewDisplayName(e.target.value)}
                  placeholder="显示名称"
                  className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                />
                <input
                  required
                  type="password"
                  minLength={6}
                  value={newPassword}
                  onChange={(e) => setNewPassword(e.target.value)}
                  placeholder="初始密码（≥6位）"
                  className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                />
                <div className="flex justify-end gap-2 sm:col-span-3">
                  <button
                    type="button"
                    onClick={() => setNewUserOpen(false)}
                    className="rounded-md px-3 py-1 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]"
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    disabled={createUserMut.isPending}
                    className="rounded-md px-3.5 py-1 text-[12px] font-medium"
                    style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                  >
                    创建成员
                  </button>
                </div>
              </form>
            )}

            <div className="divide-y divide-[var(--border-hairline)]">
              {users.map((u) => (
                <div key={u.id} className="flex items-center justify-between py-3">
                  <div>
                    <div className="flex items-center gap-2 text-[13.5px] font-medium">
                      <span>{u.display_name}</span>
                      <span className="rounded-full bg-[var(--bg-subtle)] px-2 py-0.5 text-[11px] text-[var(--ink-secondary)]">
                        {u.role}
                      </span>
                      {!u.is_active && (
                        <span className="rounded-full bg-[var(--danger-soft)] px-2 py-0.5 text-[11px] text-[var(--danger)]">
                          已停用
                        </span>
                      )}
                    </div>
                    <div className="mt-0.5 text-[12px] text-[var(--ink-muted)]">
                      @{u.username} · 加入于 {new Date(u.created_at).toLocaleDateString()}
                    </div>
                  </div>
                  {u.role !== 'admin' && (
                    <button
                      type="button"
                      onClick={() =>
                        toggleUserActiveMut.mutate({ id: u.id, is_active: !u.is_active })
                      }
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

      {/* Edit Metadata + Cover Modal */}
      {editBookId && editingDetail && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4 backdrop-blur-xs"
          onClick={() => setEditBookId(null)}
        >
          <div
            className="flex max-h-[88vh] w-full max-w-[540px] flex-col overflow-hidden rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-2xl"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between border-b border-[var(--border-hairline)] px-5 py-3.5">
              <strong className="text-[15px]">编辑书籍元数据与封面</strong>
              <button
                type="button"
                onClick={() => setEditBookId(null)}
                className="rounded-lg p-1 text-[var(--ink-secondary)] hover:bg-[var(--bg-subtle)]"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <div className="space-y-3.5 overflow-y-auto px-5 py-4">
              <div className="text-[12px] text-[var(--accent)]">
                ⓘ 修改仅保存在数据库元数据层，绝不改写不可变原始 EPUB 文件。
              </div>
              <div className="flex items-center gap-3.5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3">
                <div className="h-[68px] w-[46px] shrink-0 overflow-hidden rounded shadow-xs">
                  <BookCover
                    bookId={editingDetail.id}
                    title={metaTitle || editingDetail.title}
                    authors={metaAuthors || editingDetail.authors}
                    language={metaLanguage}
                    coverUrl={editingDetail.cover_url}
                    compact
                  />
                </div>
                <div>
                  <div className="text-[12.5px] font-medium">封面图片</div>
                  <div className="mt-0.5 text-[11.5px] text-[var(--ink-muted)]">
                    支持 JPG / PNG / WebP（≤10MB）
                  </div>
                  <input
                    ref={coverInputRef}
                    type="file"
                    accept="image/jpeg,image/png,image/webp,image/gif"
                    className="hidden"
                    onChange={(e) => {
                      const f = e.target.files?.[0];
                      if (f) replaceCoverMut.mutate(f);
                      e.target.value = '';
                    }}
                  />
                  <button
                    type="button"
                    onClick={() => coverInputRef.current?.click()}
                    disabled={replaceCoverMut.isPending}
                    className="mt-2 inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-2.5 py-1 text-[12px] font-medium hover:bg-[var(--bg-subtle)]"
                  >
                    <ImagePlus className="h-3.5 w-3.5" />
                    {replaceCoverMut.isPending ? '上传中…' : '替换封面图'}
                  </button>
                </div>
              </div>

              <div>
                <label className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                  书名
                </label>
                <input
                  value={metaTitle}
                  onChange={(e) => setMetaTitle(e.target.value)}
                  className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                />
              </div>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <div className="sm:col-span-2">
                  <label className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                    作者
                  </label>
                  <input
                    value={metaAuthors}
                    onChange={(e) => setMetaAuthors(e.target.value)}
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                    语言码
                  </label>
                  <input
                    value={metaLanguage}
                    onChange={(e) => setMetaLanguage(e.target.value)}
                    placeholder="en / zh-CN"
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>
              </div>

              <div className="grid grid-cols-2 gap-3">
                <div>
                  <label className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                    出版社
                  </label>
                  <input
                    value={metaPublisher}
                    onChange={(e) => setMetaPublisher(e.target.value)}
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                    ISBN
                  </label>
                  <input
                    value={metaIsbn}
                    onChange={(e) => setMetaIsbn(e.target.value)}
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>
              </div>

              <div>
                <label className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                  标签（逗号分隔）
                </label>
                <input
                  value={metaTags}
                  onChange={(e) => setMetaTags(e.target.value)}
                  placeholder="科幻, 精读"
                  className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                />
              </div>

              <div>
                <label className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                  简介
                </label>
                <textarea
                  rows={3}
                  value={metaDesc}
                  onChange={(e) => setMetaDesc(e.target.value)}
                  className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[13px] outline-none focus:border-[var(--accent)]"
                />
              </div>
            </div>
            <div className="flex justify-end gap-2 border-t border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-5 py-3">
              <button
                type="button"
                onClick={() => setEditBookId(null)}
                className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px] hover:bg-[var(--bg-subtle)]"
              >
                取消
              </button>
              <button
                type="button"
                disabled={saveMetaMut.isPending}
                onClick={() => saveMetaMut.mutate()}
                className="rounded-md px-4 py-1.5 text-[12.5px] font-medium transition hover:opacity-90"
                style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
              >
                {saveMetaMut.isPending ? '保存中…' : '保存元数据'}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Delete Confirmation Modal */}
      {deleteBookTarget && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4 backdrop-blur-xs"
          onClick={() => setDeleteBookTarget(null)}
        >
          <div
            className="w-full max-w-[410px] overflow-hidden rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] shadow-2xl"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center gap-2 border-b border-[var(--border-hairline)] px-5 py-3.5 text-[var(--danger)]">
              <ShieldAlert className="h-4 w-4" />
              <strong className="text-[15px]">确认删除书籍</strong>
            </div>
            <div className="px-5 py-4 text-[13.5px] leading-relaxed text-[var(--ink-secondary)]">
              确定要从全站书库永久删除《
              <strong className="text-[var(--ink-primary)]">{deleteBookTarget.title}</strong>
              》吗？关联的原始文件、译文缓存与划线记录将被一并清理。
            </div>
            <div className="flex justify-end gap-2 border-t border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-5 py-3">
              <button
                type="button"
                onClick={() => setDeleteBookTarget(null)}
                className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12.5px]"
              >
                取消
              </button>
              <button
                type="button"
                disabled={deleteBookMut.isPending}
                onClick={() => deleteBookMut.mutate(deleteBookTarget.id)}
                className="rounded-md bg-[var(--danger)] px-3.5 py-1.5 text-[12.5px] font-medium text-white"
              >
                {deleteBookMut.isPending ? '删除中…' : '确认永久删除'}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
