import { useState, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useNavigate, useParams } from '@tanstack/react-router';
import { BrandMark, Field, useToastMutation } from '@/components/shared';
import { api, type UserDto } from '@/lib/api/client';

function AuthCardShell({ title, subtitle, children }: { title: string; subtitle: string; children: ReactNode }) {
  return (
    <div className="flex h-full min-h-0 flex-col overflow-y-auto bg-[var(--bg-canvas)] px-4 pb-[calc(env(safe-area-inset-bottom)+24px)] pt-[calc(env(safe-area-inset-top)+24px)] sm:p-6">
      <div className="mx-auto my-auto w-full max-w-[400px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-5 shadow-md sm:p-7">
        <div className="mb-5 flex items-center gap-2.5">
          <BrandMark size="md" />
          <div>
            <div className="font-editorial text-[21px] font-semibold leading-none">Lecto</div>
            <div className="mt-0.5 text-[12px] text-[var(--ink-muted)]">轻量自托管书库与双语精读</div>
          </div>
        </div>
        <h1 className="font-editorial text-[19px] font-semibold text-[var(--ink-primary)]">{title}</h1>
        <p className="mb-5 mt-1 text-[13px] leading-relaxed text-[var(--ink-secondary)]">{subtitle}</p>
        {children}
      </div>
    </div>
  );
}

function CredentialsForm({
  register, initialUsername = '', initialDisplayName = '', passwordPlaceholder, submitLabel, pendingLabel, successMessage, onSubmit,
}: {
  register?: boolean; initialUsername?: string; initialDisplayName?: string; passwordPlaceholder?: string;
  submitLabel: string; pendingLabel: string; successMessage: string | ((user: UserDto) => string);
  onSubmit: (v: { username: string; display_name: string; password: string }) => Promise<UserDto>;
}) {
  const navigate = useNavigate();
  const [form, setForm] = useState({ username: initialUsername, display_name: initialDisplayName, password: '' });
  const mut = useToastMutation({ mutationFn: () => onSubmit(form), invalidate: [['auth-status']], successMessage, onSuccess: () => navigate({ to: '/' }) });

  return (
    <form onSubmit={(e) => { e.preventDefault(); mut.mutate(); }} className="space-y-3.5">
      <Field label="用户名"><input required autoFocus={!initialUsername} autoComplete="username" autoCapitalize="none" autoCorrect="off" spellCheck={false} value={form.username} onChange={(e) => setForm((f) => ({ ...f, username: e.target.value }))} className="lecto-input" /></Field>
      {register && <Field label="显示名称"><input required autoComplete="name" value={form.display_name} onChange={(e) => setForm((f) => ({ ...f, display_name: e.target.value }))} className="lecto-input" /></Field>}
      <Field label={register ? '密码（至少 6 位）' : '密码'}><input required type="password" autoComplete={register ? 'new-password' : 'current-password'} minLength={register ? 6 : undefined} value={form.password} onChange={(e) => setForm((f) => ({ ...f, password: e.target.value }))} placeholder={passwordPlaceholder} className="lecto-input" /></Field>
      <button type="submit" disabled={mut.isPending} className="lecto-btn-primary mt-2 w-full py-2.5 text-[13.5px]">{mut.isPending ? pendingLabel : submitLabel}</button>
    </form>
  );
}

export const SetupPage = () => (
  <AuthCardShell title="欢迎启用 Lecto" subtitle="检测到首次启动。请先创建首位管理员账号，随后可在管理后台上传 EPUB 书籍与邀请家庭成员。">
    <CredentialsForm register initialUsername="admin" initialDisplayName="管理员" passwordPlaceholder="设置强密码" submitLabel="创建管理员并进入书库" pendingLabel="正在创建…" successMessage="管理员账号已初始化，欢迎来到 Lecto！" onSubmit={api.setupAdmin} />
  </AuthCardShell>
);

export const LoginPage = () => (
  <AuthCardShell title="登录你的书库" subtitle="使用管理员分配或受邀注册的账号登录。公开注册已关闭。">
    <CredentialsForm submitLabel="登录" pendingLabel="登录中…" successMessage={(u) => `欢迎回来，${u.display_name}`} onSubmit={({ username, password }) => api.login({ username, password })} />
  </AuthCardShell>
);

export function InviteAcceptPage() {
  const { token } = useParams({ from: '/invite/$token' });
  const navigate = useNavigate();
  const { data: invite, isLoading } = useQuery({ queryKey: ['invite', token], queryFn: () => api.checkInvite(token) });
  if (isLoading) return <AuthCardShell title="验证邀请链接" subtitle="正在检查邀请有效性…"><div className="py-4 text-center text-sm text-[var(--ink-muted)]">请稍候…</div></AuthCardShell>;
  if (!invite?.valid) {
    return (
      <AuthCardShell title="邀请链接已失效" subtitle="该一次性邀请链接已被使用或已过期，请联系管理员重新生成。">
        <button type="button" onClick={() => navigate({ to: '/login' })} className="lecto-btn w-full py-2 text-[13px]">返回登录页</button>
      </AuthCardShell>
    );
  }
  return (
    <AuthCardShell title="接受家庭书库邀请" subtitle="创建你的专属账号：共享全站书籍与译文缓存，阅读进度、划线与书架完全独立。">
      <CredentialsForm register submitLabel="创建账号并进入书库" pendingLabel="注册中…" successMessage="账号已创建并登录，欢迎加入书库！" onSubmit={(v) => api.acceptInvite(token, v)} />
    </AuthCardShell>
  );
}
