import { useState, type FormEvent, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useNavigate, useParams } from '@tanstack/react-router';
import { BrandMark, useToastMutation } from '@/components/shared';
import { api, type UserDto } from '@/lib/api/client';

function AuthCardShell({ title, subtitle, children }: { title: string; subtitle: string; children: ReactNode }) {
  return (
    <div className="flex min-h-full items-center justify-center bg-[var(--bg-canvas)] p-6">
      <div className="w-full max-w-[400px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-7 shadow-md">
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
  includeDisplayName,
  initialUsername = '',
  initialDisplayName = '',
  minPasswordLength,
  passwordPlaceholder,
  submitLabel,
  pendingLabel,
  successMessage,
  onSubmit,
}: {
  includeDisplayName?: boolean;
  initialUsername?: string;
  initialDisplayName?: string;
  minPasswordLength?: number;
  passwordPlaceholder?: string;
  submitLabel: string;
  pendingLabel: string;
  successMessage: string | ((user: UserDto) => string);
  onSubmit: (v: { username: string; display_name: string; password: string }) => Promise<UserDto>;
}) {
  const navigate = useNavigate();
  const [username, setUsername] = useState(initialUsername);
  const [displayName, setDisplayName] = useState(initialDisplayName);
  const [password, setPassword] = useState('');

  const mut = useToastMutation({
    mutationFn: () => onSubmit({ username, display_name: displayName, password }),
    invalidate: [['auth-status']],
    successMessage,
    onSuccess: () => navigate({ to: '/' }),
  });

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    mut.mutate();
  };

  return (
    <form onSubmit={handleSubmit} className="space-y-3.5">
      <div>
        <label className="lecto-label">用户名</label>
        <input required autoFocus={!initialUsername} value={username} onChange={(e) => setUsername(e.target.value)} className="lecto-input" />
      </div>
      {includeDisplayName && (
        <div>
          <label className="lecto-label">显示名称</label>
          <input required value={displayName} onChange={(e) => setDisplayName(e.target.value)} className="lecto-input" />
        </div>
      )}
      <div>
        <label className="lecto-label">{minPasswordLength ? `密码（至少 ${minPasswordLength} 位）` : '密码'}</label>
        <input
          required
          type="password"
          minLength={minPasswordLength}
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          placeholder={passwordPlaceholder}
          className="lecto-input"
        />
      </div>
      <button type="submit" disabled={mut.isPending} className="lecto-btn-ink mt-2 w-full rounded-md py-2.5 text-[13.5px] font-medium transition hover:opacity-90 disabled:opacity-50">
        {mut.isPending ? pendingLabel : submitLabel}
      </button>
    </form>
  );
}

export function SetupPage() {
  return (
    <AuthCardShell
      title="欢迎启用 Lecto"
      subtitle="检测到首次启动。请先创建首位管理员账号，随后可在管理后台上传 EPUB 书籍与邀请家庭成员。"
    >
      <CredentialsForm
        includeDisplayName
        initialUsername="admin"
        initialDisplayName="管理员"
        minPasswordLength={6}
        passwordPlaceholder="设置强密码"
        submitLabel="创建管理员并进入书库"
        pendingLabel="正在创建…"
        successMessage="管理员账号已初始化，欢迎来到 Lecto！"
        onSubmit={(v) => api.setupAdmin(v)}
      />
    </AuthCardShell>
  );
}

export function LoginPage() {
  return (
    <AuthCardShell title="登录你的书库" subtitle="使用管理员分配或受邀注册的账号登录。公开注册已关闭。">
      <CredentialsForm
        submitLabel="登录"
        pendingLabel="登录中…"
        successMessage={(u) => `欢迎回来，${u.display_name}`}
        onSubmit={({ username, password }) => api.login({ username, password })}
      />
    </AuthCardShell>
  );
}

export function InviteAcceptPage() {
  const { token } = useParams({ from: '/invite/$token' });
  const navigate = useNavigate();
  const { data: invite, isLoading } = useQuery({ queryKey: ['invite', token], queryFn: () => api.checkInvite(token) });

  if (isLoading) {
    return (
      <AuthCardShell title="验证邀请链接" subtitle="正在检查邀请有效性…">
        <div className="py-4 text-center text-sm text-[var(--ink-muted)]">请稍候…</div>
      </AuthCardShell>
    );
  }

  if (!invite?.valid) {
    return (
      <AuthCardShell title="邀请链接已失效" subtitle="该一次性邀请链接已被使用或已过期，请联系管理员重新生成。">
        <button
          type="button"
          onClick={() => navigate({ to: '/login' })}
          className="w-full rounded-md border border-[var(--border-hairline)] py-2 text-[13px] font-medium hover:bg-[var(--bg-subtle)]"
        >
          返回登录页
        </button>
      </AuthCardShell>
    );
  }

  return (
    <AuthCardShell
      title="接受家庭书库邀请"
      subtitle="创建你的专属账号：共享全站书籍与译文缓存，阅读进度、划线与书架完全独立。"
    >
      <CredentialsForm
        includeDisplayName
        minPasswordLength={6}
        submitLabel="创建账号并进入书库"
        pendingLabel="注册中…"
        successMessage="账号已创建并登录，欢迎加入书库！"
        onSubmit={(v) => api.acceptInvite(token, v)}
      />
    </AuthCardShell>
  );
}
