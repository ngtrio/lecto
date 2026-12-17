import { useEffect, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import { createRootRoute, createRoute, createRouter, Navigate, Outlet, useLocation } from '@tanstack/react-router';
import { api, type UserDto } from '@/lib/api/client';
import { APP_THEME_COLORS, setDocumentThemeColor } from '@/components/shared';
import { ToastHost } from '@/components/ToastHost';
import { InviteAcceptPage, LoginPage, SetupPage } from '@/routes/AuthPages';
import { LibraryPage, type LibrarySearch } from '@/routes/LibraryPage';
import { AdminPage, type AdminSearch } from '@/routes/AdminPage';
import { SettingsPage, type SettingsSearch } from '@/routes/SettingsPage';
import { ReaderPage } from '@/routes/ReaderPage';
import { useUiStore } from '@/stores/uiStore';

const str = (v: unknown) => (typeof v === 'string' ? v : undefined);
const useAuthStatus = () => useQuery({ queryKey: ['auth-status'], queryFn: api.authStatus, retry: false });

function RootLayout() {
  const theme = useUiStore((s) => s.theme);
  const { pathname } = useLocation();
  const { data: status, isLoading } = useAuthStatus();

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    setDocumentThemeColor(APP_THEME_COLORS[theme]);
  }, [theme]);

  if (isLoading) {
    return <div className="flex h-full items-center justify-center bg-[var(--bg-canvas)] text-sm text-[var(--ink-muted)]">正在连接 Lecto…</div>;
  }

  const redirect: '/' | '/login' | '/setup' | null = !status ? null
    : status.needs_setup ? (pathname === '/setup' ? null : '/setup')
    : pathname === '/setup' ? (status.user ? '/' : '/login')
    : !status.user ? (pathname === '/login' || pathname.startsWith('/invite/') ? null : '/login')
    : pathname === '/login' || (pathname === '/admin' && status.user.role !== 'admin') ? '/'
    : null;

  return (
    <div className="h-full w-full">
      {redirect ? <Navigate to={redirect} replace /> : <Outlet />}
      <ToastHost />
    </div>
  );
}

const withUser = (render: (user: UserDto) => ReactNode) => () => {
  const user = useAuthStatus().data?.user;
  return user ? render(user) : null;
};

const rootRoute = createRootRoute({ component: RootLayout });
const getParentRoute = () => rootRoute;

const routeTree = rootRoute.addChildren([
  createRoute({
    getParentRoute,
    path: '/',
    validateSearch: (r: Record<string, unknown>): LibrarySearch => ({
      status: str(r.status), lang: str(r.lang),
      q: str(r.q), sort: str(r.sort), book: str(r.book),
      view: r.view === 'list' || r.view === 'grid' ? r.view : undefined,
    }),
    component: withUser((user) => <LibraryPage user={user} />),
  }),
  createRoute({ getParentRoute, path: '/setup', component: SetupPage }),
  createRoute({ getParentRoute, path: '/login', component: LoginPage }),
  createRoute({ getParentRoute, path: '/invite/$token', component: InviteAcceptPage }),
  createRoute({
    getParentRoute,
    path: '/settings',
    validateSearch: (r: Record<string, unknown>): SettingsSearch => ({ tab: r.tab === 'account' || r.tab === 'reader' ? r.tab : undefined }),
    component: withUser((user) => <SettingsPage user={user} />),
  }),
  createRoute({
    getParentRoute,
    path: '/admin',
    validateSearch: (r: Record<string, unknown>): AdminSearch => ({
      tab: r.tab === 'ai' || r.tab === 'users' || r.tab === 'books' ? r.tab : undefined,
      edit: str(r.edit),
    }),
    component: withUser(() => <AdminPage />),
  }),
  createRoute({
    getParentRoute,
    path: '/read/$bookId',
    validateSearch: (r: Record<string, unknown>): { href?: string; anchor?: string } => ({ href: str(r.href), anchor: str(r.anchor) }),
    component: withUser(() => <ReaderPage />),
  }),
]);

export const router = createRouter({ routeTree });

declare module '@tanstack/react-router' {
  interface Register { router: typeof router; }
}
