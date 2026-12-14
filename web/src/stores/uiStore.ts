import { create } from 'zustand';

export interface ToastItem {
  id: string;
  message: string;
  tone?: 'default' | 'error' | 'success';
}

interface UiState {
  theme: 'light' | 'dark';
  mobileSidebarOpen: boolean;
  toasts: ToastItem[];
  setTheme: (theme: 'light' | 'dark') => void;
  toggleTheme: () => void;
  setMobileSidebarOpen: (open: boolean) => void;
  pushToast: (message: string, tone?: ToastItem['tone']) => void;
  dismissToast: (id: string) => void;
}

function loadInitialTheme(): 'light' | 'dark' {
  if (typeof window === 'undefined') return 'light';
  const stored = window.localStorage.getItem('lecto-theme');
  if (stored === 'dark' || stored === 'light') return stored;
  return 'light';
}

export const useUiStore = create<UiState>((set) => ({
  theme: loadInitialTheme(),
  mobileSidebarOpen: false,
  toasts: [],
  setTheme: (theme) => {
    if (typeof window !== 'undefined') {
      window.localStorage.setItem('lecto-theme', theme);
      document.documentElement.setAttribute('data-theme', theme);
    }
    set({ theme });
  },
  toggleTheme: () =>
    set((s) => {
      const next = s.theme === 'light' ? 'dark' : 'light';
      if (typeof window !== 'undefined') {
        window.localStorage.setItem('lecto-theme', next);
        document.documentElement.setAttribute('data-theme', next);
      }
      return { theme: next };
    }),
  setMobileSidebarOpen: (open) => set({ mobileSidebarOpen: open }),
  pushToast: (message, tone = 'default') => {
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    set((s) => ({ toasts: [...s.toasts, { id, message, tone }] }));
    window.setTimeout(() => {
      set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
    }, 3000);
  },
  dismissToast: (id) =>
    set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),
}));
