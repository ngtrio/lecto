import { useUiStore } from '@/stores/uiStore';

const TONE_BG: Record<string, string> = { error: 'var(--danger)', success: 'var(--success)' };

export function ToastHost() {
  const { toasts, dismissToast } = useUiStore();
  if (!toasts.length) return null;

  return (
    <div className="pointer-events-none fixed inset-x-3 top-[max(0.75rem,env(safe-area-inset-top))] z-[70] flex flex-col items-center gap-2 sm:inset-x-auto sm:right-4 sm:top-4 sm:max-w-sm sm:items-end">
      {toasts.map((t) => (
        <div
          key={t.id}
          onClick={() => dismissToast(t.id)}
          className="pointer-events-auto max-w-full cursor-pointer break-words rounded-lg border px-3.5 py-2 text-[13px] shadow-lg transition"
          style={{ background: (t.tone && TONE_BG[t.tone]) ?? '#23201C', color: '#FAF8F4', borderColor: 'rgba(255,255,255,0.12)' }}
        >
          {t.message}
        </div>
      ))}
    </div>
  );
}
