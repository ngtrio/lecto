import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useSearch } from '@tanstack/react-router';
import {
  ArrowLeft,
  CheckCircle2,
  KeyRound,
  Lock,
  LogOut,
  Settings,
  Sparkles,
  Type,
  XCircle,
  Zap,
} from 'lucide-react';
import {
  api,
  type ReaderPrefs,
  type TestAiConnectionResponse,
  type UserDto,
} from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';

export interface SettingsSearch {
  tab?: 'reader' | 'ai' | 'account';
}

const TARGET_LANG_OPTIONS = [
  { value: 'zh-CN', label: '简体中文 (zh-CN)' },
  { value: 'zh-TW', label: '繁體中文 (zh-TW)' },
  { value: 'ja', label: '日本語 (ja)' },
  { value: 'ko', label: '한국어 (ko)' },
  { value: 'en', label: 'English (en)' },
];

export function SettingsPage({ user }: { user: UserDto }) {
  const search = useSearch({ from: '/settings' }) as SettingsSearch;
  const navigate = useNavigate({ from: '/settings' });
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);

  const activeTab = search.tab || 'reader';

  const { data: prefs } = useQuery({
    queryKey: ['reader-prefs'],
    queryFn: () => api.getReaderPrefs(),
  });

  const { data: userAi, isLoading: aiLoading } = useQuery({
    queryKey: ['user-ai-settings'],
    queryFn: () => api.getUserAiSettings(),
    enabled: activeTab === 'ai',
  });

  const [draftPrefs, setDraftPrefs] = useState<ReaderPrefs>({
    theme: 'paper',
    font: 'serif',
    font_size: 18,
    line_height: 1.78,
    layout: 'single',
    margin: 'medium',
    default_bilingual_mode: 'dual',
  });

  useEffect(() => {
    if (prefs) {
      setDraftPrefs({
        ...prefs,
        default_bilingual_mode:
          prefs.default_bilingual_mode === 'mask' ? 'dual' : prefs.default_bilingual_mode,
      });
    }
  }, [prefs]);

  // Personal AI Override form state
  const [aiOverrideEnabled, setAiOverrideEnabled] = useState(false);
  const [aiBaseUrl, setAiBaseUrl] = useState('https://api.openai.com/v1');
  const [aiApiKey, setAiApiKey] = useState('');
  const [aiClearKey, setAiClearKey] = useState(false);
  const [aiTranslateModel, setAiTranslateModel] = useState('gpt-4o-mini');
  const [aiLookupModel, setAiLookupModel] = useState('');
  const [aiTargetLang, setAiTargetLang] = useState('zh-CN');
  const [aiSystemPrompt, setAiSystemPrompt] = useState('');
  const [aiTestResult, setAiTestResult] = useState<TestAiConnectionResponse | null>(null);

  useEffect(() => {
    if (!userAi) return;
    setAiOverrideEnabled(userAi.use_personal_override);
    if (userAi.personal) {
      setAiBaseUrl(userAi.personal.base_url || 'https://api.openai.com/v1');
      setAiApiKey('');
      setAiClearKey(false);
      setAiTranslateModel(userAi.personal.translate_model || 'gpt-4o-mini');
      setAiLookupModel(userAi.personal.lookup_model || '');
      setAiTargetLang(userAi.personal.target_lang || 'zh-CN');
      setAiSystemPrompt(userAi.personal.system_prompt || '');
    } else {
      setAiTargetLang(userAi.global_target_lang || 'zh-CN');
    }
  }, [userAi]);

  const [displayName, setDisplayName] = useState(user.display_name);
  const [currentPassword, setCurrentPassword] = useState('');
  const [newPassword, setNewPassword] = useState('');

  const savePrefsMut = useMutation({
    mutationFn: (p: ReaderPrefs) => api.updateReaderPrefs(p),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['reader-prefs'] });
      pushToast('个人阅读排版偏好已保存', 'success');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const saveUserAiMut = useMutation({
    mutationFn: (enabledOverride: boolean) =>
      api.updateUserAiSettings(
        enabledOverride
          ? {
              enabled: true,
              base_url: aiBaseUrl.trim(),
              api_key: aiApiKey.trim() ? aiApiKey.trim() : undefined,
              clear_api_key: aiClearKey,
              translate_model: aiTranslateModel.trim(),
              lookup_model: aiLookupModel.trim() || null,
              target_lang: aiTargetLang.trim() || 'zh-CN',
              system_prompt: aiSystemPrompt.trim() || null,
            }
          : { enabled: false },
      ),
    onSuccess: (res) => {
      qc.setQueryData(['user-ai-settings'], res);
      setAiApiKey('');
      setAiClearKey(false);
      pushToast(
        res.use_personal_override
          ? '个人 AI 接口覆盖配置已加密保存'
          : '已切换为复用管理员全局 AI 配置',
        'success',
      );
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const testUserAiMut = useMutation({
    mutationFn: () =>
      api.testUserAiConfig({
        base_url: aiBaseUrl.trim() || undefined,
        api_key: aiApiKey.trim() || undefined,
        model: aiTranslateModel.trim() || undefined,
      }),
    onSuccess: (res) => {
      setAiTestResult(res);
      if (res.ok) {
        pushToast(`连通性测试通过（${res.latency_ms}ms）`, 'success');
      } else {
        pushToast(res.error || '连接测试失败', 'error');
      }
    },
    onError: (e: Error) => {
      setAiTestResult(null);
      pushToast(e.message, 'error');
    },
  });

  const saveMeMut = useMutation({
    mutationFn: () =>
      api.updateMe({
        display_name: displayName,
        current_password: newPassword ? currentPassword : undefined,
        new_password: newPassword || undefined,
      }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['auth-status'] });
      setCurrentPassword('');
      setNewPassword('');
      pushToast('账号设置已更新', 'success');
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const logoutMut = useMutation({
    mutationFn: () => api.logout(),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ['auth-status'] });
      navigate({ to: '/login' });
    },
  });

  const handleTogglePersonalAi = (checked: boolean) => {
    setAiOverrideEnabled(checked);
    setAiTestResult(null);
    if (!checked && userAi?.use_personal_override) {
      saveUserAiMut.mutate(false);
    }
  };

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--bg-canvas)] lg:flex-row">
      <aside className="flex shrink-0 gap-1.5 overflow-x-auto border-b border-[var(--border-hairline)] bg-[var(--bg-sidebar)] p-3 lg:w-[232px] lg:flex-col lg:border-b-0 lg:border-r lg:p-4">
        <button
          type="button"
          onClick={() => navigate({ to: '/' })}
          className="inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-[12.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)] lg:mb-3"
        >
          <ArrowLeft className="h-3.5 w-3.5" />
          返回书库
        </button>

        <div className="hidden px-2 pb-1 text-[11px] font-semibold uppercase tracking-[0.06em] text-[var(--ink-muted)] lg:block">
          个人设置
        </div>

        {(
          [
            ['reader', '默认阅读偏好', Type],
            ['ai', '个人 AI 覆盖', Sparkles],
            ['account', '账号与安全', Lock],
          ] as const
        ).map(([key, label, Icon]) => (
          <button
            key={key}
            type="button"
            onClick={() => navigate({ search: { tab: key } })}
            className={`inline-flex shrink-0 items-center gap-2 rounded-lg px-2.5 py-2 text-[13.5px] transition ${
              activeTab === key
                ? 'bg-[var(--bg-surface)] font-medium text-[var(--ink-primary)] shadow-xs'
                : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]'
            }`}
          >
            <Icon className="h-4 w-4 opacity-75" />
            {label}
          </button>
        ))}

        {user.role === 'admin' && (
          <div className="mt-4 hidden border-t border-[var(--border-hairline)] pt-3 lg:block">
            <button
              type="button"
              onClick={() => navigate({ to: '/admin', search: { tab: 'books' } })}
              className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-[12.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            >
              <Settings className="h-3.5 w-3.5" />
              前往管理后台 →
            </button>
          </div>
        )}
      </aside>

      <main className="flex-1 overflow-y-auto p-4 pb-16 lg:p-8">
        {activeTab === 'reader' && (
          <section className="max-w-[680px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 shadow-xs">
            <h1 className="font-editorial text-[20px] font-semibold">个人默认阅读排版</h1>
            <p className="mt-1 text-[13px] text-[var(--ink-secondary)]">
              按用户账号持久化，跨桌面与手机浏览器自动生效。
            </p>

            <div
              className="font-editorial my-4 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-4"
              style={{
                fontSize: `${draftPrefs.font_size}px`,
                lineHeight: draftPrefs.line_height,
              }}
            >
              <div>
                A calm surface trusts the reader: controls rest beyond awareness until called
                forward.
              </div>
              <div className="mt-1.5 text-[0.91em] text-[var(--ink-secondary)]">
                静谧表层选择信任读者：控件安静退居注意力边缘，只待一次有意识的手势唤出。
              </div>
            </div>

            <div className="space-y-4">
              <div>
                <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                  默认阅读主题
                </label>
                <div className="grid grid-cols-4 gap-2">
                  {(
                    [
                      ['paper', '暖白', '#FAF8F4', '#211E1A'],
                      ['sepia', '羊皮', '#F3EBD8', '#2F271E'],
                      ['sage', '青绿', '#EDF2EC', '#1E2822'],
                      ['night', '墨夜', '#161513', '#DDD7CC'],
                    ] as const
                  ).map(([id, label, bg, fg]) => (
                    <button
                      key={id}
                      type="button"
                      onClick={() => setDraftPrefs((p) => ({ ...p, theme: id }))}
                      className="rounded-lg border-2 py-2 text-[12.5px] font-medium"
                      style={{
                        background: bg,
                        color: fg,
                        borderColor:
                          draftPrefs.theme === id ? 'var(--accent)' : 'var(--border-hairline)',
                      }}
                    >
                      {label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <div>
                  <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                    字号：{draftPrefs.font_size}px
                  </label>
                  <input
                    type="range"
                    min={14}
                    max={26}
                    value={draftPrefs.font_size}
                    onChange={(e) =>
                      setDraftPrefs((p) => ({ ...p, font_size: Number(e.target.value) }))
                    }
                    className="w-full"
                    style={{ accentColor: 'var(--accent)' }}
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                    行距：{draftPrefs.line_height.toFixed(2)}
                  </label>
                  <input
                    type="range"
                    min={1.45}
                    max={2.15}
                    step={0.05}
                    value={draftPrefs.line_height}
                    onChange={(e) =>
                      setDraftPrefs((p) => ({ ...p, line_height: Number(e.target.value) }))
                    }
                    className="w-full"
                    style={{ accentColor: 'var(--accent)' }}
                  />
                </div>
              </div>

              <div>
                <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                  默认双语模式
                </label>
                <div className="grid grid-cols-3 gap-2">
                  {(
                    [
                      ['original', '纯原文'],
                      ['dual', '逐段双语'],
                      ['translated', '纯译文'],
                    ] as const
                  ).map(([m, lbl]) => (
                    <button
                      key={m}
                      type="button"
                      onClick={() =>
                        setDraftPrefs((p) => ({ ...p, default_bilingual_mode: m }))
                      }
                      className={`rounded-md border py-1.5 text-[12.5px] font-medium ${
                        draftPrefs.default_bilingual_mode === m
                          ? 'border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]'
                          : 'border-[var(--border-hairline)] text-[var(--ink-secondary)]'
                      }`}
                    >
                      {lbl}
                    </button>
                  ))}
                </div>
              </div>

              <div className="flex justify-end pt-2">
                <button
                  type="button"
                  disabled={savePrefsMut.isPending}
                  onClick={() => savePrefsMut.mutate(draftPrefs)}
                  className="rounded-md px-4 py-2 text-[13px] font-medium transition hover:opacity-90"
                  style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                >
                  {savePrefsMut.isPending ? '保存中…' : '保存默认偏好'}
                </button>
              </div>
            </div>
          </section>
        )}

        {activeTab === 'ai' && (
          <section className="max-w-[680px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 shadow-xs">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div>
                <div className="flex items-center gap-2">
                  <KeyRound className="h-4 w-4 text-[var(--accent)]" />
                  <h1 className="font-editorial text-[20px] font-semibold">个人 AI 接口覆盖</h1>
                </div>
                <p className="mt-1 text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                  关闭时自动复用管理员配置的全局模型与 API Key；开启后仅本人发起的翻译与划词释义使用个人通道。
                </p>
              </div>
              <label className="inline-flex cursor-pointer items-center gap-2 rounded-full border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3 py-1.5 text-[12.5px] font-medium text-[var(--ink-primary)]">
                <input
                  type="checkbox"
                  checked={aiOverrideEnabled}
                  disabled={saveUserAiMut.isPending}
                  onChange={(e) => handleTogglePersonalAi(e.target.checked)}
                  style={{ accentColor: 'var(--accent)' }}
                />
                使用个人 Key
              </label>
            </div>

            {aiLoading ? (
              <div className="mt-5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] py-8 text-center text-[13px] text-[var(--ink-muted)]">
                正在读取 AI 配置…
              </div>
            ) : !aiOverrideEnabled ? (
              <div className="mt-5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-4 text-[13px] text-[var(--ink-secondary)]">
                {userAi?.global_configured ? (
                  <div className="flex flex-wrap items-center gap-2">
                    <CheckCircle2 className="h-4 w-4 shrink-0 text-[var(--success)]" />
                    <span>
                      当前正使用<strong className="text-[var(--ink-primary)]">管理员全局配置</strong>
                      （翻译模型：
                      <code className="mx-1 rounded bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[12px] text-[var(--ink-primary)]">
                        {userAi.global_translate_model || '未指定'}
                      </code>
                      · 划词模型：
                      <code className="mx-1 rounded bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[12px] text-[var(--ink-primary)]">
                        {userAi.global_lookup_model || userAi.global_translate_model || '自动复用'}
                      </code>
                      · 目标语言：{userAi.global_target_lang}）。
                    </span>
                  </div>
                ) : (
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span>
                      管理员尚未配置全局 AI 接口。你可以开启上方「使用个人 Key」独立配置，或联系管理员在后台启用。
                    </span>
                    {user.role === 'admin' && (
                      <button
                        type="button"
                        onClick={() => navigate({ to: '/admin', search: { tab: 'ai' } })}
                        className="rounded-md bg-[var(--accent-soft)] px-3 py-1 text-[12px] font-medium text-[var(--accent)] hover:opacity-90"
                      >
                        前往配置全局 AI →
                      </button>
                    )}
                  </div>
                )}
              </div>
            ) : (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  saveUserAiMut.mutate(true);
                }}
                className="mt-5 space-y-4"
              >
                <div>
                  <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                    Endpoint Base URL（OpenAI-Compatible）
                  </label>
                  <input
                    required
                    value={aiBaseUrl}
                    onChange={(e) => setAiBaseUrl(e.target.value)}
                    placeholder="https://api.openai.com/v1"
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>

                <div>
                  <div className="mb-1 flex items-center justify-between gap-2">
                    <label className="text-[12.5px] font-medium text-[var(--ink-secondary)]">
                      个人 API Key（AES-256-GCM 加密存储，Ollama 本地可留空）
                    </label>
                    {userAi?.personal?.has_api_key && !aiClearKey && (
                      <span className="inline-flex items-center gap-1.5 text-[11.5px] text-[var(--success)]">
                        已存：<code>{userAi.personal.api_key_masked}</code>
                        <button
                          type="button"
                          onClick={() => setAiClearKey(true)}
                          className="text-[var(--danger)] hover:underline"
                        >
                          清除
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
                      userAi?.personal?.has_api_key
                        ? '留空则保持当前已加密保存的 Key 不变'
                        : 'sk-...'
                    }
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div>
                    <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                      整章翻译模型
                    </label>
                    <input
                      required
                      value={aiTranslateModel}
                      onChange={(e) => setAiTranslateModel(e.target.value)}
                      placeholder="deepseek-chat / gpt-4o-mini"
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
                    目标翻译语言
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
                    自定义翻译系统提示词（可选）
                  </label>
                  <textarea
                    rows={3}
                    value={aiSystemPrompt}
                    onChange={(e) => setAiSystemPrompt(e.target.value)}
                    placeholder="留空则使用 Lecto 内置文学信达雅双语精读提示词…"
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] leading-relaxed outline-none focus:border-[var(--accent)]"
                  />
                </div>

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
                    disabled={testUserAiMut.isPending}
                    onClick={() => testUserAiMut.mutate()}
                    className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3.5 py-1.5 text-[12.5px] font-medium hover:bg-[var(--bg-subtle)] disabled:opacity-50"
                  >
                    <Zap className="h-3.5 w-3.5 text-[var(--accent)]" />
                    {testUserAiMut.isPending ? '测试中…' : '测试连接'}
                  </button>
                  <button
                    type="submit"
                    disabled={saveUserAiMut.isPending}
                    className="rounded-md px-4 py-1.5 text-[13px] font-medium transition hover:opacity-90 disabled:opacity-50"
                    style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                  >
                    {saveUserAiMut.isPending ? '保存中…' : '保存个人 AI 配置'}
                  </button>
                </div>
              </form>
            )}
          </section>
        )}

        {activeTab === 'account' && (
          <section className="max-w-[680px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 shadow-xs">
            <h1 className="font-editorial mb-4 text-[20px] font-semibold">账号与安全</h1>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                saveMeMut.mutate();
              }}
              className="space-y-3.5"
            >
              <div>
                <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                  用户名
                </label>
                <input
                  disabled
                  value={user.username}
                  className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-3 py-2 text-[13px] text-[var(--ink-muted)]"
                />
              </div>
              <div>
                <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                  显示名称
                </label>
                <input
                  required
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                />
              </div>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div>
                  <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                    当前密码（修改密码时填写）
                  </label>
                  <input
                    type="password"
                    value={currentPassword}
                    onChange={(e) => setCurrentPassword(e.target.value)}
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
                    新密码（留空则不修改）
                  </label>
                  <input
                    type="password"
                    minLength={6}
                    value={newPassword}
                    onChange={(e) => setNewPassword(e.target.value)}
                    className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] outline-none focus:border-[var(--accent)]"
                  />
                </div>
              </div>
              <div className="flex items-center justify-between pt-3">
                <button
                  type="button"
                  onClick={() => logoutMut.mutate()}
                  className="inline-flex items-center gap-1.5 rounded-md bg-[var(--danger-soft)] px-3.5 py-2 text-[13px] font-medium text-[var(--danger)]"
                >
                  <LogOut className="h-3.5 w-3.5" />
                  退出登录
                </button>
                <button
                  type="submit"
                  disabled={saveMeMut.isPending}
                  className="rounded-md px-4 py-2 text-[13px] font-medium transition hover:opacity-90"
                  style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
                >
                  {saveMeMut.isPending ? '保存中…' : '保存更改'}
                </button>
              </div>
            </form>
          </section>
        )}
      </main>
    </div>
  );
}
