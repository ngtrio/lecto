import { useEffect, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useSearch } from '@tanstack/react-router';
import { ArrowLeft, CheckCircle2, KeyRound, Lock, LogOut, Settings, Sparkles, Type } from 'lucide-react';
import { AiConfigForm } from '@/components/AiConfigForm';
import { MODE_LABELS, useToastMutation } from '@/components/shared';
import { api, type AiConfigPatch, type ReaderPrefs, type TestAiConnectionResponse, type UserDto } from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';

export interface SettingsSearch {
  tab?: 'reader' | 'ai' | 'account';
}

export function SettingsPage({ user }: { user: UserDto }) {
  const search = useSearch({ from: '/settings' }) as SettingsSearch;
  const navigate = useNavigate({ from: '/settings' });
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  const activeTab = search.tab || 'reader';

  const { data: prefs } = useQuery({ queryKey: ['reader-prefs'], queryFn: () => api.getReaderPrefs() });
  const { data: userAi, isLoading: aiLoading } = useQuery({
    queryKey: ['user-ai-settings'],
    queryFn: () => api.getUserAiSettings(),
    enabled: activeTab === 'ai',
  });

  const [draftPrefs, setDraftPrefs] = useState<ReaderPrefs>({
    theme: 'paper', font: 'serif', font_size: 18, line_height: 1.78,
    layout: 'single', margin: 'medium', default_bilingual_mode: 'dual',
  });
  const [aiOverrideEnabled, setAiOverrideEnabled] = useState(false);
  const [aiTestResult, setAiTestResult] = useState<TestAiConnectionResponse | null>(null);
  const [account, setAccount] = useState({ displayName: user.display_name, currentPassword: '', newPassword: '' });

  useEffect(() => { if (prefs) setDraftPrefs(prefs); }, [prefs]);
  useEffect(() => { if (userAi) setAiOverrideEnabled(userAi.use_personal_override); }, [userAi]);

  const savePrefsMut = useToastMutation({
    mutationFn: (p: ReaderPrefs) => api.updateReaderPrefs(p),
    invalidate: [['reader-prefs']],
    successMessage: '个人阅读排版偏好已保存',
  });

  const saveUserAiMut = useToastMutation({
    mutationFn: (payload: AiConfigPatch & { enabled: boolean }) => api.updateUserAiSettings(payload),
    successMessage: (res) => (res.use_personal_override ? '个人 AI 接口覆盖配置已加密保存' : '已切换为复用管理员全局 AI 配置'),
    onSuccess: (res) => qc.setQueryData(['user-ai-settings'], res),
  });

  const testUserAiMut = useToastMutation({
    mutationFn: (req: { base_url?: string; api_key?: string; model?: string }) => api.testUserAiConfig(req),
    onSuccess: (res) => {
      setAiTestResult(res);
      pushToast(res.ok ? `连通性测试通过（${res.latency_ms}ms）` : res.error || '连接测试失败', res.ok ? 'success' : 'error');
    },
  });

  const saveMeMut = useToastMutation({
    mutationFn: () =>
      api.updateMe({
        display_name: account.displayName,
        current_password: account.newPassword ? account.currentPassword : undefined,
        new_password: account.newPassword || undefined,
      }),
    invalidate: [['auth-status']],
    successMessage: '账号设置已更新',
    onSuccess: () => setAccount((a) => ({ ...a, currentPassword: '', newPassword: '' })),
  });

  const logoutMut = useToastMutation({
    mutationFn: () => api.logout(),
    invalidate: [['auth-status']],
    onSuccess: () => navigate({ to: '/login' }),
  });

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--bg-canvas)] lg:flex-row">
      <aside className="flex shrink-0 gap-1.5 overflow-x-auto border-b border-[var(--border-hairline)] bg-[var(--bg-sidebar)] p-3 lg:w-[232px] lg:flex-col lg:border-b-0 lg:border-r lg:p-4">
        <button
          type="button"
          onClick={() => navigate({ to: '/' })}
          className="inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-[12.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)] lg:mb-3"
        >
          <ArrowLeft className="h-3.5 w-3.5" /> 返回书库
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
            <Icon className="h-4 w-4 opacity-75" /> {label}
          </button>
        ))}

        {user.role === 'admin' && (
          <div className="mt-4 hidden border-t border-[var(--border-hairline)] pt-3 lg:block">
            <button
              type="button"
              onClick={() => navigate({ to: '/admin', search: { tab: 'books' } })}
              className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-[12.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            >
              <Settings className="h-3.5 w-3.5" /> 前往管理后台 →
            </button>
          </div>
        )}
      </aside>

      <main className="flex-1 overflow-y-auto p-4 pb-16 lg:p-8">
        {activeTab === 'reader' && (
          <section className="max-w-[680px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 shadow-xs">
            <h1 className="font-editorial text-[20px] font-semibold">个人默认阅读排版</h1>
            <p className="mt-1 text-[13px] text-[var(--ink-secondary)]">按用户账号持久化，跨桌面与手机浏览器自动生效。</p>

            <div
              className="font-editorial my-4 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-4"
              style={{ fontSize: `${draftPrefs.font_size}px`, lineHeight: draftPrefs.line_height }}
            >
              <div>A calm surface trusts the reader: controls rest beyond awareness until called forward.</div>
              <div className="mt-1.5 text-[0.91em] text-[var(--ink-secondary)]">
                静谧表层选择信任读者：控件安静退居注意力边缘，只待一次有意识的手势唤出。
              </div>
            </div>

            <div className="space-y-4">
              <div>
                <label className="lecto-label">默认阅读主题</label>
                <div className="grid grid-cols-4 gap-2">
                  {([['paper', '暖白', '#FAF8F4', '#211E1A'], ['sepia', '羊皮', '#F3EBD8', '#2F271E'], ['sage', '青绿', '#EDF2EC', '#1E2822'], ['night', '墨夜', '#161513', '#DDD7CC']] as const).map(
                    ([id, label, bg, fg]) => (
                      <button
                        key={id}
                        type="button"
                        onClick={() => setDraftPrefs((p) => ({ ...p, theme: id }))}
                        className={`rounded-lg border-2 py-2 text-[12.5px] font-medium ${draftPrefs.theme === id ? 'border-[var(--accent)]' : 'border-[var(--border-hairline)]'}`}
                        style={{ background: bg, color: fg }}
                      >
                        {label}
                      </button>
                    ),
                  )}
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <div>
                  <label className="lecto-label">字号：{draftPrefs.font_size}px</label>
                  <input type="range" min={14} max={26} value={draftPrefs.font_size} onChange={(e) => setDraftPrefs((p) => ({ ...p, font_size: Number(e.target.value) }))} className="w-full accent-[var(--accent)]" />
                </div>
                <div>
                  <label className="lecto-label">行距：{draftPrefs.line_height.toFixed(2)}</label>
                  <input type="range" min={1.45} max={2.15} step={0.05} value={draftPrefs.line_height} onChange={(e) => setDraftPrefs((p) => ({ ...p, line_height: Number(e.target.value) }))} className="w-full accent-[var(--accent)]" />
                </div>
              </div>

              <div>
                <label className="lecto-label">默认双语模式</label>
                <div className="grid grid-cols-3 gap-2">
                  {(['original', 'dual', 'translated'] as const).map((m) => (
                    <button
                      key={m}
                      type="button"
                      onClick={() => setDraftPrefs((p) => ({ ...p, default_bilingual_mode: m }))}
                      className={`rounded-md border py-1.5 text-[12.5px] font-medium ${
                        draftPrefs.default_bilingual_mode === m
                          ? 'border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]'
                          : 'border-[var(--border-hairline)] text-[var(--ink-secondary)]'
                      }`}
                    >
                      {MODE_LABELS[m]}
                    </button>
                  ))}
                </div>
              </div>

              <div className="flex justify-end pt-2">
                <button
                  type="button"
                  disabled={savePrefsMut.isPending}
                  onClick={() => savePrefsMut.mutate(draftPrefs)}
                  className="lecto-btn-ink rounded-md px-4 py-2 text-[13px] font-medium transition hover:opacity-90 disabled:opacity-50"
                >
                  {savePrefsMut.isPending ? '保存中…' : '保存默认偏好'}
                </button>
              </div>
            </div>
          </section>
        )}

        {activeTab === 'ai' && (
          <section className="max-w-[680px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 shadow-xs">
            <div className="mb-5 flex flex-wrap items-start justify-between gap-3">
              <div>
                <div className="flex items-center gap-2">
                  <KeyRound className="h-4 w-4 text-[var(--accent)]" />
                  <h1 className="font-editorial text-[20px] font-semibold">个人 AI 接口覆盖</h1>
                </div>
                <p className="mt-1 text-[12.5px] leading-relaxed text-[var(--ink-secondary)]">
                  关闭时自动复用管理员配置的全局模型与 API Key；开启后仅本人发起的翻译与划词释义使用个人通道。
                </p>
              </div>
              <label className="inline-flex cursor-pointer items-center gap-2 rounded-full border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3 py-1.5 text-[12.5px] font-medium">
                <input
                  type="checkbox"
                  checked={aiOverrideEnabled}
                  disabled={saveUserAiMut.isPending}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setAiOverrideEnabled(checked);
                    setAiTestResult(null);
                    if (!checked && userAi?.use_personal_override) saveUserAiMut.mutate({ enabled: false });
                  }}
                  className="accent-[var(--accent)]"
                />
                使用个人 Key
              </label>
            </div>

            {aiLoading ? (
              <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] py-8 text-center text-[13px] text-[var(--ink-muted)]">
                正在读取 AI 配置…
              </div>
            ) : !aiOverrideEnabled ? (
              <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-4 text-[13px] text-[var(--ink-secondary)]">
                {userAi?.global_configured ? (
                  <div className="flex flex-wrap items-center gap-2">
                    <CheckCircle2 className="h-4 w-4 shrink-0 text-[var(--success)]" />
                    <span>
                      当前正使用<strong className="text-[var(--ink-primary)]">管理员全局配置</strong>
                      （翻译模型：<code className="mx-1 rounded bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[12px] text-[var(--ink-primary)]">{userAi.global_translate_model || '未指定'}</code>
                      · 划词模型：<code className="mx-1 rounded bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[12px] text-[var(--ink-primary)]">{userAi.global_lookup_model || userAi.global_translate_model || '自动复用'}</code>
                      · 目标语言：{userAi.global_target_lang}）。
                    </span>
                  </div>
                ) : (
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span>管理员尚未配置全局 AI 接口。你可以开启上方「使用个人 Key」独立配置，或联系管理员在后台启用。</span>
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
              <AiConfigForm
                initial={userAi?.personal}
                defaultTargetLang={userAi?.global_target_lang || 'zh-CN'}
                saving={saveUserAiMut.isPending}
                testing={testUserAiMut.isPending}
                testResult={aiTestResult}
                saveLabel="保存个人 AI 配置"
                onSave={(patch) => saveUserAiMut.mutate({ ...patch, enabled: true })}
                onTest={(req) => testUserAiMut.mutate(req)}
                onClearTest={() => setAiTestResult(null)}
              />
            )}
          </section>
        )}

        {activeTab === 'account' && (
          <section className="max-w-[680px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-6 shadow-xs">
            <h1 className="font-editorial mb-4 text-[20px] font-semibold">账号与安全</h1>
            <form onSubmit={(e) => { e.preventDefault(); saveMeMut.mutate(); }} className="space-y-3.5">
              <div>
                <label className="lecto-label">用户名</label>
                <input disabled value={user.username} className="lecto-input bg-[var(--bg-subtle)] text-[var(--ink-muted)]" />
              </div>
              <div>
                <label className="lecto-label">显示名称</label>
                <input required value={account.displayName} onChange={(e) => setAccount((a) => ({ ...a, displayName: e.target.value }))} className="lecto-input" />
              </div>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div>
                  <label className="lecto-label">当前密码（修改密码时填写）</label>
                  <input type="password" value={account.currentPassword} onChange={(e) => setAccount((a) => ({ ...a, currentPassword: e.target.value }))} className="lecto-input" />
                </div>
                <div>
                  <label className="lecto-label">新密码（留空则不修改）</label>
                  <input type="password" minLength={6} value={account.newPassword} onChange={(e) => setAccount((a) => ({ ...a, newPassword: e.target.value }))} className="lecto-input" />
                </div>
              </div>
              <div className="flex items-center justify-between pt-3">
                <button
                  type="button"
                  onClick={() => logoutMut.mutate()}
                  className="inline-flex items-center gap-1.5 rounded-md bg-[var(--danger-soft)] px-3.5 py-2 text-[13px] font-medium text-[var(--danger)]"
                >
                  <LogOut className="h-3.5 w-3.5" /> 退出登录
                </button>
                <button type="submit" disabled={saveMeMut.isPending} className="lecto-btn-ink rounded-md px-4 py-2 text-[13px] font-medium transition hover:opacity-90 disabled:opacity-50">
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
