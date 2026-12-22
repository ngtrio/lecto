import { useEffect, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import { createRootRoute, createRoute, createRouter, Navigate, Outlet, useLocation } from '@tanstack/react-router';
import { APP_THEME_COLORS, setDocumentThemeColor } from '@/components/shared';
import { ToastHost } from '@/components/ToastHost';
import { api, type UserDto } from '@/lib/api/client';
import { AdminPage, type AdminSearch } from '@/routes/AdminPage';
import { InviteAcceptPage, LoginPage, SetupPage } from '@/routes/AuthPages';
import { LibraryPage, type LibrarySearch } from '@/routes/LibraryPage';
import { ReaderPage } from '@/routes/ReaderPage';
import { SettingsPage, type SettingsSearch } from '@/routes/SettingsPage';
import { useUiStore } from '@/stores/uiStore';

const str = (v: unknown) => (typeof v === 'string' ? v : undefined);
const oneOf = <T extends string>(v: unknown, list: readonly T[]): T | undefined =>
  typeof v === 'string' && (list as readonly string[]).includes(v) ? (v as T) : undefined;
const useAuthStatus = () => useQuery({ queryKey: ['auth-status'], queryFn: api.authStatus, retry: false });

function RootLayout() {
  const theme = useUiStore((s) => s.theme);
  const { pathname } = useLocation();
  const { data: status, isLoading } = useAuthStatus();

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    setDocumentThemeColor(APP_THEME_COLORS[theme]);
  }, [theme]);

  if (isLoading) return <div className="flex h-full items-center justify-center bg-[var(--bg-canvas)] text-sm text-[var(--ink-muted)]">正在连接 Lecto…</div>;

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
    getParentRoute, path: '/',
    validateSearch: (r: Record<string, unknown>): LibrarySearch => ({ status: str(r.status), lang: str(r.lang), q: str(r.q), sort: str(r.sort), book: str(r.book), view: oneOf(r.view, ['list', 'grid'] as const) }),
    component: withUser((user) => <LibraryPage user={user} />),
  }),
  createRoute({ getParentRoute, path: '/setup', component: SetupPage }),
  createRoute({ getParentRoute, path: '/login', component: LoginPage }),
  createRoute({ getParentRoute, path: '/invite/$token', component: InviteAcceptPage }),
  createRoute({ getParentRoute, path: '/settings', validateSearch: (r: Record<string, unknown>): SettingsSearch => ({ tab: oneOf(r.tab, ['account', 'reader'] as const) }), component: withUser((user) => <SettingsPage user={user} />) }),
  createRoute({ getParentRoute, path: '/admin', validateSearch: (r: Record<string, unknown>): AdminSearch => ({ tab: oneOf(r.tab, ['ai', 'users', 'books'] as const), edit: str(r.edit) }), component: withUser(() => <AdminPage />) }),
  createRoute({ getParentRoute, path: '/read/$bookId', validateSearch: (r: Record<string, unknown>): { href?: string; anchor?: string } => ({ href: str(r.href), anchor: str(r.anchor) }), component: withUser(() => <ReaderPage />) }),
]);

export const router = createRouter({ routeTree });
declare module '@tanstack/react-router' { interface Register { router: typeof router; } }
