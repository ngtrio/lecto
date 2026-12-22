import { useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useSearch } from '@tanstack/react-router';
import { ArrowLeft, Lock, LogOut, Settings, Type } from 'lucide-react';
import { Field, MODE_LABELS, useToastMutation } from '@/components/shared';
import { api, type ReaderPrefs, type UserDto } from '@/lib/api/client';
import { READER_THEME_LIST } from '@/lib/reader-engine';

export interface SettingsSearch { tab?: 'reader' | 'account'; }

const optionCls = (active: boolean) =>
  `rounded-md border py-1.5 text-[12.5px] font-medium ${active ? 'border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]' : 'border-[var(--border-hairline)] text-[var(--ink-secondary)]'}`;

export function SettingsPage({ user }: { user: UserDto }) {
  const search = useSearch({ from: '/settings' });
  const navigate = useNavigate({ from: '/settings' });
  const qc = useQueryClient();
  const activeTab = search.tab || 'reader';

  const { data: prefs } = useQuery({ queryKey: ['reader-prefs'], queryFn: api.getReaderPrefs });
  const [draft, setDraft] = useState<ReaderPrefs | null>(null);
  const draftPrefs = draft ?? prefs;
  const editPrefs = (patch: Partial<ReaderPrefs>) => setDraft((d) => ({ ...(d ?? prefs!), ...patch }));
  const [account, setAccount] = useState({ displayName: user.display_name, currentPassword: '', newPassword: '' });

  const savePrefsMut = useToastMutation({ mutationFn: api.updateReaderPrefs, successMessage: '个人阅读排版偏好已保存', onSuccess: (saved) => { qc.setQueryData(['reader-prefs'], saved); setDraft(null); } });
  const saveMeMut = useToastMutation({
    mutationFn: () => api.updateMe({ display_name: account.displayName, current_password: account.newPassword ? account.currentPassword : undefined, new_password: account.newPassword || undefined }),
    invalidate: [['auth-status']],
    successMessage: '账号设置已更新',
    onSuccess: () => setAccount((a) => ({ ...a, currentPassword: '', newPassword: '' })),
  });
  const logoutMut = useToastMutation({ mutationFn: api.logout, invalidate: [['auth-status']], onSuccess: () => navigate({ to: '/login' }) });

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--bg-canvas)] lg:flex-row">
      <aside className="no-scrollbar flex shrink-0 items-center gap-1.5 overflow-x-auto border-b border-[var(--border-hairline)] bg-[var(--bg-sidebar)] px-3 pb-2.5 pt-[calc(env(safe-area-inset-top)+10px)] lg:w-[232px] lg:flex-col lg:items-stretch lg:border-b-0 lg:border-r lg:p-4">
        <button type="button" onClick={() => navigate({ to: '/' })} className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-lg px-2 py-2 text-[12.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)] sm:px-2.5 lg:mb-3 lg:py-1.5">
          <ArrowLeft className="h-3.5 w-3.5" /> <span className="hidden sm:inline">返回</span>书库
        </button>
        <div className="hidden px-2 pb-1 text-[11px] font-semibold uppercase tracking-[0.06em] text-[var(--ink-muted)] lg:block">个人设置</div>
        {([['reader', '默认阅读偏好', Type], ['account', '账号与安全', Lock]] as const).map(([key, label, Icon]) => (
          <button key={key} type="button" onClick={() => navigate({ search: { tab: key } })} className={`inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-lg px-2.5 py-2 text-[13px] transition sm:gap-2 sm:text-[13.5px] ${activeTab === key ? 'bg-[var(--bg-surface)] font-medium text-[var(--ink-primary)] shadow-xs' : 'text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]'}`}>
            <Icon className="h-4 w-4 opacity-75" /> {label}
          </button>
        ))}
        {user.role === 'admin' && (
          <div className="ml-auto shrink-0 lg:ml-0 lg:mt-4 lg:border-t lg:border-[var(--border-hairline)] lg:pt-3">
            <button type="button" onClick={() => navigate({ to: '/admin', search: { tab: 'books' } })} className="inline-flex items-center gap-1.5 whitespace-nowrap rounded-lg px-2 py-2 text-[12.5px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)] lg:flex lg:w-full lg:gap-2 lg:px-2.5 lg:py-1.5">
              <Settings className="h-3.5 w-3.5" /> <span className="hidden lg:inline">前往</span>管理后台<span className="hidden lg:inline"> →</span>
            </button>
          </div>
        )}
      </aside>

      <main className="flex-1 overflow-y-auto p-3.5 pb-[calc(env(safe-area-inset-bottom)+48px)] sm:p-4 sm:pb-16 lg:p-8">
        {activeTab === 'reader' && !draftPrefs && <div className="py-16 text-center text-sm text-[var(--ink-muted)]">正在读取阅读偏好…</div>}

        {activeTab === 'reader' && draftPrefs && (
          <section className="lecto-card max-w-[680px]">
            <h1 className="font-editorial text-[19px] font-semibold sm:text-[20px]">个人默认阅读排版</h1>
            <p className="mt-1 text-[13px] text-[var(--ink-secondary)]">按用户账号持久化，跨桌面与手机浏览器自动生效。</p>
            <div className="font-editorial my-4 break-words rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3.5 sm:p-4" style={{ fontSize: `${draftPrefs.font_size}px`, lineHeight: draftPrefs.line_height }}>
              <div>A calm surface trusts the reader: controls rest beyond awareness until called forward.</div>
              <div className="mt-1.5 text-[0.91em] text-[var(--ink-secondary)]">静谧表层选择信任读者：控件安静退居注意力边缘，只待一次有意识的手势唤出。</div>
            </div>
            <div className="space-y-4">
              <Field label="默认阅读主题">
                <div className="grid grid-cols-4 gap-2">
                  {READER_THEME_LIST.map((t) => (
                    <button key={t.id} type="button" onClick={() => editPrefs({ theme: t.id })} className={`rounded-lg border-2 py-2 text-[12.5px] font-medium ${draftPrefs.theme === t.id ? 'border-[var(--accent)]' : 'border-[var(--border-hairline)]'}`} style={{ background: t.bg, color: t.ink }}>{t.label}</button>
                  ))}
                </div>
              </Field>
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                {([
                  ['font_size', `字号：${draftPrefs.font_size}px`, 14, 26, 1],
                  ['line_height', `行距：${draftPrefs.line_height.toFixed(2)}`, 1.45, 2.15, 0.05],
                ] as const).map(([key, label, min, max, step]) => (
                  <Field key={key} label={label}>
                    <input type="range" min={min} max={max} step={step} value={draftPrefs[key]} onChange={(e) => editPrefs({ [key]: Number(e.target.value) })} className="h-7 w-full accent-[var(--accent)] sm:h-auto" />
                  </Field>
                ))}
              </div>
              <Field label="默认双语模式">
                <div className="grid grid-cols-3 gap-2">
                  {(['original', 'dual', 'translated'] as const).map((m) => (
                    <button key={m} type="button" onClick={() => editPrefs({ default_bilingual_mode: m })} className={optionCls(draftPrefs.default_bilingual_mode === m)}>{MODE_LABELS[m]}</button>
                  ))}
                </div>
              </Field>
              <Field label="默认双语排版（桌面宽屏生效）">
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  {([['scroll', '单栏精读（逐段双语）'], ['parallel', '桌面左右对照（并排双栏）']] as const).map(([id, label]) => (
                    <button key={id} type="button" onClick={() => editPrefs({ layout: id })} className={`${optionCls(draftPrefs.layout === id)} px-3 py-2 sm:py-1.5`}>{label}</button>
                  ))}
                </div>
              </Field>
              <div className="flex justify-end pt-2">
                <button type="button" disabled={savePrefsMut.isPending} onClick={() => savePrefsMut.mutate(draftPrefs)} className="lecto-btn-primary w-full px-4 py-2.5 text-[13px] sm:w-auto sm:py-2">{savePrefsMut.isPending ? '保存中…' : '保存默认偏好'}</button>
              </div>
            </div>
          </section>
        )}

        {activeTab === 'account' && (
          <section className="lecto-card max-w-[680px]">
            <h1 className="font-editorial mb-4 text-[19px] font-semibold sm:text-[20px]">账号与安全</h1>
            <form onSubmit={(e) => { e.preventDefault(); saveMeMut.mutate(); }} className="space-y-3.5">
              <Field label="用户名"><input disabled value={user.username} className="lecto-input bg-[var(--bg-subtle)] text-[var(--ink-muted)]" /></Field>
              <Field label="显示名称"><input required value={account.displayName} onChange={(e) => setAccount((a) => ({ ...a, displayName: e.target.value }))} className="lecto-input" /></Field>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <Field label="当前密码（修改密码时填写）"><input type="password" value={account.currentPassword} onChange={(e) => setAccount((a) => ({ ...a, currentPassword: e.target.value }))} className="lecto-input" /></Field>
                <Field label="新密码（留空则不修改）"><input type="password" minLength={6} value={account.newPassword} onChange={(e) => setAccount((a) => ({ ...a, newPassword: e.target.value }))} className="lecto-input" /></Field>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2.5 pt-3">
                <button type="button" onClick={() => logoutMut.mutate()} className="inline-flex items-center gap-1.5 rounded-md bg-[var(--danger-soft)] px-3.5 py-2.5 text-[13px] font-medium text-[var(--danger)] sm:py-2"><LogOut className="h-3.5 w-3.5" /> 退出登录</button>
                <button type="submit" disabled={saveMeMut.isPending} className="lecto-btn-primary px-4 py-2.5 text-[13px] sm:py-2">{saveMeMut.isPending ? '保存中…' : '保存更改'}</button>
              </div>
            </form>
          </section>
        )}
      </main>
    </div>
  );
}
