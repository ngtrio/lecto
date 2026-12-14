import { useEffect } from 'react';
import { useQuery } from '@tanstack/react-query';
import {
  createRootRoute,
  createRoute,
  createRouter,
  Outlet,
  useLocation,
  useNavigate,
} from '@tanstack/react-router';
import { api } from '@/lib/api/client';
import { ToastHost } from '@/components/ToastHost';
import { InviteAcceptPage, LoginPage, SetupPage } from '@/routes/AuthPages';
import { LibraryPage, type LibrarySearch } from '@/routes/LibraryPage';
import { AdminPage, type AdminSearch } from '@/routes/AdminPage';
import { SettingsPage, type SettingsSearch } from '@/routes/SettingsPage';
import { ReaderPage } from '@/routes/ReaderPage';
import { useUiStore } from '@/stores/uiStore';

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
    if (status.needs_setup && p !== '/setup') {
      navigate({ to: '/setup', replace: true });
      return;
    }
    if (!status.needs_setup && p === '/setup') {
      navigate({ to: status.user ? '/' : '/login', replace: true });
      return;
    }
    const isPublic = p === '/login' || p === '/setup' || p.startsWith('/invite/');
    if (!status.user && !isPublic) {
      navigate({ to: '/login', replace: true });
      return;
    }
    if (status.user && p === '/login') {
      navigate({ to: '/', replace: true });
      return;
    }
    if (status.user && p === '/admin' && status.user.role !== 'admin') {
      navigate({ to: '/', replace: true });
    }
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

function AuthenticatedLibrary() {
  const { data } = useQuery({
    queryKey: ['auth-status'],
    queryFn: () => api.authStatus(),
  });
  if (!data?.user) return null;
  return <LibraryPage user={data.user} />;
}

function AuthenticatedSettings() {
  const { data } = useQuery({
    queryKey: ['auth-status'],
    queryFn: () => api.authStatus(),
  });
  if (!data?.user) return null;
  return <SettingsPage user={data.user} />;
}

function AuthenticatedAdmin() {
  const { data } = useQuery({
    queryKey: ['auth-status'],
    queryFn: () => api.authStatus(),
  });
  if (!data?.user || data.user.role !== 'admin') return null;
  return <AdminPage />;
}

function AuthenticatedReader() {
  const { data } = useQuery({
    queryKey: ['auth-status'],
    queryFn: () => api.authStatus(),
  });
  if (!data?.user) return null;
  return <ReaderPage />;
}

const rootRoute = createRootRoute({
  component: RootLayout,
});

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/',
  validateSearch: (raw: Record<string, unknown>): LibrarySearch => ({
    status: typeof raw.status === 'string' ? raw.status : undefined,
    shelf: typeof raw.shelf === 'string' ? raw.shelf : undefined,
    tag: typeof raw.tag === 'string' ? raw.tag : undefined,
    lang: typeof raw.lang === 'string' ? raw.lang : undefined,
    q: typeof raw.q === 'string' ? raw.q : undefined,
    sort: typeof raw.sort === 'string' ? raw.sort : undefined,
    view: raw.view === 'list' ? 'list' : raw.view === 'grid' ? 'grid' : undefined,
    book: typeof raw.book === 'string' ? raw.book : undefined,
  }),
  component: AuthenticatedLibrary,
});

const setupRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/setup',
  component: SetupPage,
});

const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/login',
  component: LoginPage,
});

const inviteRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/invite/$token',
  component: InviteAcceptPage,
});

const settingsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/settings',
  validateSearch: (raw: Record<string, unknown>): SettingsSearch => ({
    tab:
      raw.tab === 'ai' || raw.tab === 'account' || raw.tab === 'reader'
        ? raw.tab
        : undefined,
  }),
  component: AuthenticatedSettings,
});

const adminRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/admin',
  validateSearch: (raw: Record<string, unknown>): AdminSearch => ({
    tab:
      raw.tab === 'ai' || raw.tab === 'users' || raw.tab === 'books'
        ? raw.tab
        : undefined,
    edit: typeof raw.edit === 'string' ? raw.edit : undefined,
  }),
  component: AuthenticatedAdmin,
});

const readRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/read/$bookId',
  validateSearch: (raw: Record<string, unknown>): { href?: string; cfi?: string } => ({
    href: typeof raw.href === 'string' ? raw.href : undefined,
    cfi: typeof raw.cfi === 'string' ? raw.cfi : undefined,
  }),
  component: AuthenticatedReader,
});

const routeTree = rootRoute.addChildren([
  indexRoute,
  setupRoute,
  loginRoute,
  inviteRoute,
  settingsRoute,
  adminRoute,
  readRoute,
]);

export const router = createRouter({ routeTree });

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router;
  }
}
