import { create } from 'zustand';

export interface ToastItem {
  id: string;
  message: string;
  tone?: 'default' | 'error' | 'success';
}

interface UiState {
  theme: 'light' | 'dark';
  toasts: ToastItem[];
  toggleTheme: () => void;
  pushToast: (message: string, tone?: ToastItem['tone']) => void;
  dismissToast: (id: string) => void;
}

const initialTheme = (): 'light' | 'dark' =>
  typeof window !== 'undefined' && window.localStorage.getItem('lecto-theme') === 'dark' ? 'dark' : 'light';

export const useUiStore = create<UiState>((set) => ({
  theme: initialTheme(),
  toasts: [],
  toggleTheme: () =>
    set((s) => {
      const next = s.theme === 'light' ? 'dark' : 'light';
      if (typeof window !== 'undefined') window.localStorage.setItem('lecto-theme', next);
      return { theme: next };
    }),
  pushToast: (message, tone = 'default') => {
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    set((s) => ({ toasts: [...s.toasts, { id, message, tone }] }));
    window.setTimeout(() => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), 3000);
  },
  dismissToast: (id) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),
}));
