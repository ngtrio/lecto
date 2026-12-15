import { useEffect } from 'react';
import { useQuery } from '@tanstack/react-query';
import { createRootRoute, createRoute, createRouter, Outlet, useLocation, useNavigate } from '@tanstack/react-router';
import { api, type UserDto } from '@/lib/api/client';
import { ToastHost } from '@/components/ToastHost';
import { InviteAcceptPage, LoginPage, SetupPage } from '@/routes/AuthPages';
import { LibraryPage, type LibrarySearch } from '@/routes/LibraryPage';
import { AdminPage, type AdminSearch } from '@/routes/AdminPage';
import { SettingsPage, type SettingsSearch } from '@/routes/SettingsPage';
import { ReaderPage } from '@/routes/ReaderPage';
import { useUiStore } from '@/stores/uiStore';

const str = (v: unknown) => (typeof v === 'string' ? v : undefined);

function RootLayout() {
  const theme = useUiStore((s) => s.theme);
  const location = useLocation();
  const navigate = useNavigate();

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
  }, [theme]);

  const { data: status, isLoading } = useQuery({
    queryKey: ['auth-status'],
    queryFn: () => api.authStatus(),
    retry: false,
  });

  useEffect(() => {
    if (isLoading || !status) return;
    const p = location.pathname;
    const isPublic = p === '/login' || p === '/setup' || p.startsWith('/invite/');
    if (status.needs_setup && p !== '/setup') navigate({ to: '/setup', replace: true });
    else if (!status.needs_setup && p === '/setup') navigate({ to: status.user ? '/' : '/login', replace: true });
    else if (!status.user && !isPublic) navigate({ to: '/login', replace: true });
    else if (status.user && p === '/login') navigate({ to: '/', replace: true });
    else if (status.user && p === '/admin' && status.user.role !== 'admin') navigate({ to: '/', replace: true });
  }, [status, isLoading, location.pathname, navigate]);

  if (isLoading) {
    return (
      <div className="flex h-full items-center justify-center bg-[var(--bg-canvas)] text-sm text-[var(--ink-muted)]">
        正在连接 Lecto…
      </div>
    );
  }

  return (
    <div className="h-full w-full">
      <Outlet />
      <ToastHost />
    </div>
  );
}

function withAuth(render: (user: UserDto) => React.ReactNode, requireAdmin = false) {
  return function AuthGuard() {
    const { data } = useQuery({ queryKey: ['auth-status'], queryFn: () => api.authStatus() });
    if (!data?.user || (requireAdmin && data.user.role !== 'admin')) return null;
    return <>{render(data.user)}</>;
  };
}

const rootRoute = createRootRoute({ component: RootLayout });

const routeTree = rootRoute.addChildren([
  createRoute({
    getParentRoute: () => rootRoute,
    path: '/',
    validateSearch: (r: Record<string, unknown>): LibrarySearch => ({
      status: str(r.status), shelf: str(r.shelf), tag: str(r.tag), lang: str(r.lang),
      q: str(r.q), sort: str(r.sort), book: str(r.book),
      view: r.view === 'list' || r.view === 'grid' ? r.view : undefined,
    }),
    component: withAuth((user) => <LibraryPage user={user} />),
  }),
  createRoute({ getParentRoute: () => rootRoute, path: '/setup', component: SetupPage }),
  createRoute({ getParentRoute: () => rootRoute, path: '/login', component: LoginPage }),
  createRoute({ getParentRoute: () => rootRoute, path: '/invite/$token', component: InviteAcceptPage }),
  createRoute({
    getParentRoute: () => rootRoute,
    path: '/settings',
    validateSearch: (r: Record<string, unknown>): SettingsSearch => ({
      tab: r.tab === 'ai' || r.tab === 'account' || r.tab === 'reader' ? r.tab : undefined,
    }),
    component: withAuth((user) => <SettingsPage user={user} />),
  }),
  createRoute({
    getParentRoute: () => rootRoute,
    path: '/admin',
    validateSearch: (r: Record<string, unknown>): AdminSearch => ({
      tab: r.tab === 'ai' || r.tab === 'users' || r.tab === 'books' ? r.tab : undefined,
      edit: str(r.edit),
    }),
    component: withAuth(() => <AdminPage />, true),
  }),
  createRoute({
    getParentRoute: () => rootRoute,
    path: '/read/$bookId',
    validateSearch: (r: Record<string, unknown>): { href?: string; cfi?: string } => ({
      href: str(r.href), cfi: str(r.cfi),
    }),
    component: withAuth(() => <ReaderPage />),
  }),
]);

export const router = createRouter({ routeTree });

declare module '@tanstack/react-router' {
  interface Register { router: typeof router; }
}
