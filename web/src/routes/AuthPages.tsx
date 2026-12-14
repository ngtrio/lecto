import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate, useParams } from '@tanstack/react-router';
import { api } from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';

function AuthCardShell({
  title,
  subtitle,
  children,
}: {
  title: string;
  subtitle: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex min-h-full items-center justify-center bg-[var(--bg-canvas)] p-6">
      <div className="w-full max-w-[400px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-surface)] p-7 shadow-md">
        <div className="mb-5 flex items-center gap-2.5">
          <div
            className="font-editorial flex h-8 w-8 items-center justify-center rounded-lg text-[18px] font-bold"
            style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
          >
            L
          </div>
          <div>
            <div className="font-editorial text-[21px] font-semibold leading-none">Lecto</div>
            <div className="mt-0.5 text-[12px] text-[var(--ink-muted)]">
              轻量自托管书库与双语精读
            </div>
          </div>
        </div>
        <h1 className="font-editorial text-[19px] font-semibold text-[var(--ink-primary)]">
          {title}
        </h1>
        <p className="mb-5 mt-1 text-[13px] leading-relaxed text-[var(--ink-secondary)]">
          {subtitle}
        </p>
        {children}
      </div>
    </div>
  );
}

export function SetupPage() {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  const [username, setUsername] = useState('admin');
  const [displayName, setDisplayName] = useState('管理员');
  const [password, setPassword] = useState('');

  const mut = useMutation({
    mutationFn: () =>
      api.setupAdmin({ username, display_name: displayName, password }),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ['auth-status'] });
      pushToast('管理员账号已初始化，欢迎来到 Lecto！', 'success');
      navigate({ to: '/' });
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    mut.mutate();
  };

  return (
    <AuthCardShell
      title="欢迎启用 Lecto"
      subtitle="检测到首次启动。请先创建首位管理员账号，随后可在管理后台上传 EPUB 书籍与邀请家庭成员。"
    >
      <form onSubmit={onSubmit} className="space-y-3.5">
        <div>
          <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
            用户名
          </label>
          <input
            required
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13.5px] outline-none focus:border-[var(--accent)]"
          />
        </div>
        <div>
          <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
            显示名称
          </label>
          <input
            required
            value={displayName}
            onChange={(e) => setDisplayName(e.target.value)}
            className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13.5px] outline-none focus:border-[var(--accent)]"
          />
        </div>
        <div>
          <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
            密码（至少 6 位）
          </label>
          <input
            required
            type="password"
            minLength={6}
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            placeholder="设置强密码"
            className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13.5px] outline-none focus:border-[var(--accent)]"
          />
        </div>
        <button
          type="submit"
          disabled={mut.isPending}
          className="mt-2 w-full rounded-md py-2.5 text-[13.5px] font-medium transition hover:opacity-90 disabled:opacity-50"
          style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
        >
          {mut.isPending ? '正在创建…' : '创建管理员并进入书库'}
        </button>
      </form>
    </AuthCardShell>
  );
}

export function LoginPage() {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');

  const mut = useMutation({
    mutationFn: () => api.login({ username, password }),
    onSuccess: async (user) => {
      await qc.invalidateQueries({ queryKey: ['auth-status'] });
      pushToast(`欢迎回来，${user.display_name}`);
      navigate({ to: '/' });
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    mut.mutate();
  };

  return (
    <AuthCardShell
      title="登录你的书库"
      subtitle="使用管理员分配或受邀注册的账号登录。公开注册已关闭。"
    >
      <form onSubmit={onSubmit} className="space-y-3.5">
        <div>
          <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
            用户名
          </label>
          <input
            required
            autoFocus
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13.5px] outline-none focus:border-[var(--accent)]"
          />
        </div>
        <div>
          <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
            密码
          </label>
          <input
            required
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13.5px] outline-none focus:border-[var(--accent)]"
          />
        </div>
        <button
          type="submit"
          disabled={mut.isPending}
          className="mt-2 w-full rounded-md py-2.5 text-[13.5px] font-medium transition hover:opacity-90 disabled:opacity-50"
          style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
        >
          {mut.isPending ? '登录中…' : '登录'}
        </button>
      </form>
    </AuthCardShell>
  );
}

export function InviteAcceptPage() {
  const { token } = useParams({ from: '/invite/$token' });
  const navigate = useNavigate();
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);

  const [username, setUsername] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [password, setPassword] = useState('');

  const { data: invite, isLoading } = useQuery({
    queryKey: ['invite', token],
    queryFn: () => api.checkInvite(token),
  });

  const mut = useMutation({
    mutationFn: () =>
      api.acceptInvite(token, { username, display_name: displayName, password }),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ['auth-status'] });
      pushToast('账号已创建并登录，欢迎加入书库！', 'success');
      navigate({ to: '/' });
    },
    onError: (e: Error) => pushToast(e.message, 'error'),
  });

  if (isLoading) {
    return (
      <AuthCardShell title="验证邀请链接" subtitle="正在检查邀请有效性…">
        <div className="py-4 text-center text-sm text-[var(--ink-muted)]">请稍候…</div>
      </AuthCardShell>
    );
  }

  if (!invite?.valid) {
    return (
      <AuthCardShell
        title="邀请链接已失效"
        subtitle="该一次性邀请链接已被使用或已过期，请联系管理员重新生成。"
      >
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
      <form
        onSubmit={(e) => {
          e.preventDefault();
          mut.mutate();
        }}
        className="space-y-3.5"
      >
        <div>
          <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
            用户名
          </label>
          <input
            required
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13.5px] outline-none focus:border-[var(--accent)]"
          />
        </div>
        <div>
          <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
            显示名称
          </label>
          <input
            required
            value={displayName}
            onChange={(e) => setDisplayName(e.target.value)}
            className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13.5px] outline-none focus:border-[var(--accent)]"
          />
        </div>
        <div>
          <label className="mb-1.5 block text-[12.5px] font-medium text-[var(--ink-secondary)]">
            密码（至少 6 位）
          </label>
          <input
            required
            type="password"
            minLength={6}
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            className="w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2 text-[13.5px] outline-none focus:border-[var(--accent)]"
          />
        </div>
        <button
          type="submit"
          disabled={mut.isPending}
          className="mt-2 w-full rounded-md py-2.5 text-[13.5px] font-medium transition hover:opacity-90 disabled:opacity-50"
          style={{ background: 'var(--btn-ink)', color: 'var(--btn-ink-text)' }}
        >
          {mut.isPending ? '注册中…' : '创建账号并进入书库'}
        </button>
      </form>
    </AuthCardShell>
  );
}
