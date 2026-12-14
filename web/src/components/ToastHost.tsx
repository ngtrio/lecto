import { useUiStore } from '@/stores/uiStore';

export function ToastHost() {
  const toasts = useUiStore((s) => s.toasts);
  const dismiss = useUiStore((s) => s.dismissToast);

  if (toasts.length === 0) return null;

  return (
    <div className="pointer-events-none fixed right-4 top-4 z-[70] flex flex-col gap-2">
      {toasts.map((t) => (
        <div
          key={t.id}
          onClick={() => dismiss(t.id)}
          className="pointer-events-auto cursor-pointer rounded-lg border px-3.5 py-2 text-[13px] shadow-lg transition"
          style={{
            background:
              t.tone === 'error'
                ? 'var(--danger)'
                : t.tone === 'success'
                  ? 'var(--success)'
                  : '#23201C',
            color: '#FAF8F4',
            borderColor: 'rgba(255,255,255,0.12)',
          }}
        >
          {t.message}
        </div>
      ))}
    </div>
  );
}
