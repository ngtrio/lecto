import { useEffect, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { Check, Loader2, PlugZap, Trash2 } from 'lucide-react';
import { api, type AiConfigDto, type TestAiConnectionResponse } from '@/lib/api/client';
import { useUiStore } from '@/stores/uiStore';
import { useToastMutation } from './shared';

const TARGET_LANG_OPTIONS = [
  { value: 'zh-CN', label: '简体中文 (zh-CN)' },
  { value: 'zh-TW', label: '繁體中文 (zh-TW)' },
  { value: 'ja', label: '日本語 (ja)' },
  { value: 'ko', label: '한국어 (ko)' },
  { value: 'en', label: 'English (en)' },
];

const formFrom = (c?: AiConfigDto) => ({
  baseUrl: c?.base_url || 'https://api.openai.com/v1',
  apiKey: '',
  clearApiKey: false,
  translateModel: c?.translate_model || 'gpt-4o-mini',
  lookupModel: c?.lookup_model ?? '',
  targetLang: c?.target_lang || 'zh-CN',
  systemPrompt: c?.system_prompt ?? '',
});

export function AiConfigForm({ initial }: { initial?: AiConfigDto }) {
  const qc = useQueryClient();
  const pushToast = useUiStore((s) => s.pushToast);
  const [form, setForm] = useState(() => formFrom(initial));
  const [testResult, setTestResult] = useState<TestAiConnectionResponse | null>(null);

  useEffect(() => { setForm(formFrom(initial)); }, [initial]);

  const set = (patch: Partial<typeof form>) => setForm((f) => ({ ...f, ...patch }));
  const baseUrl = form.baseUrl.trim();
  const translateModel = form.translateModel.trim();
  const apiKey = form.apiKey.trim() || undefined;

  const saveMut = useToastMutation({
    mutationFn: () =>
      api.adminUpdateAiConfig({
        base_url: baseUrl,
        api_key: apiKey,
        clear_api_key: form.clearApiKey,
        translate_model: translateModel,
        lookup_model: form.lookupModel.trim() || undefined,
        target_lang: form.targetLang,
        system_prompt: form.systemPrompt.trim() || undefined,
      }),
    invalidate: [['admin-book-workbench']],
    successMessage: '全局 AI 配置已 AES-256-GCM 加密保存',
    onSuccess: (res) => qc.setQueryData(['admin-ai-config'], res),
  });

  const testMut = useToastMutation({
    mutationFn: () => api.adminTestAiConfig({ base_url: baseUrl, api_key: apiKey, model: translateModel }),
    onSuccess: (res) => {
      setTestResult(res);
      pushToast(res.ok ? `全局 AI 连通性测试通过（${res.latency_ms}ms）` : res.error || '连通性测试失败', res.ok ? 'success' : 'error');
    },
  });

  return (
    <form onSubmit={(e) => { e.preventDefault(); setTestResult(null); saveMut.mutate(); }} className="space-y-4">
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <div className="sm:col-span-2">
          <label className="lecto-label">OpenAI-Compatible Base URL</label>
          <input required autoCapitalize="none" autoCorrect="off" spellCheck={false} value={form.baseUrl} onChange={(e) => set({ baseUrl: e.target.value })} placeholder="https://api.openai.com/v1 或 http://localhost:11434/v1" className="lecto-input font-mono sm:text-[12.5px]" />
          <p className="mt-1 text-[11px] text-[var(--ink-muted)]">兼容 OpenAI / DeepSeek / Qwen / Gemini / OpenRouter / 本地 Ollama（自动追加 /chat/completions）</p>
        </div>

        <div className="sm:col-span-2">
          <div className="mb-1 flex flex-wrap items-center justify-between gap-1.5">
            <label className="text-[12px] font-medium text-[var(--ink-secondary)]">API Key（AES-256-GCM 加密存储）</label>
            {initial?.has_api_key && (
              <button
                type="button"
                onClick={() => set({ clearApiKey: !form.clearApiKey, apiKey: '' })}
                className={`inline-flex items-center gap-1 rounded px-2 py-0.5 text-[11px] ${form.clearApiKey ? 'bg-[var(--danger-soft)] text-[var(--danger)]' : 'text-[var(--ink-muted)] hover:bg-[var(--bg-subtle)]'}`}
              >
                <Trash2 className="h-3 w-3" /> {form.clearApiKey ? '保存时将清空密钥' : '清空已存密钥'}
              </button>
            )}
          </div>
          <input
            type="password"
            value={form.apiKey}
            onChange={(e) => set({ apiKey: e.target.value, clearApiKey: false })}
            placeholder={initial?.has_api_key ? `已配置 (${initial.api_key_masked}) — 留空则保持不变` : 'sk-...（本地 Ollama 可留空）'}
            className="lecto-input font-mono sm:text-[12.5px]"
          />
        </div>

        <div>
          <label className="lecto-label">整章/双语翻译模型</label>
          <input required autoCapitalize="none" autoCorrect="off" spellCheck={false} value={form.translateModel} onChange={(e) => set({ translateModel: e.target.value })} placeholder="deepseek-chat / gpt-4o-mini / gemini-2.5-flash" className="lecto-input font-mono sm:text-[12.5px]" />
        </div>

        <div>
          <label className="lecto-label">划词释义模型（可选，留空复用翻译模型）</label>
          <input autoCapitalize="none" autoCorrect="off" spellCheck={false} value={form.lookupModel} onChange={(e) => set({ lookupModel: e.target.value })} placeholder="例如 gpt-4o-mini / qwen-turbo" className="lecto-input font-mono sm:text-[12.5px]" />
        </div>

        <div>
          <label className="lecto-label">默认目标语言</label>
          <select value={form.targetLang} onChange={(e) => set({ targetLang: e.target.value })} className="lecto-input">
            {TARGET_LANG_OPTIONS.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
          </select>
        </div>

        <div className="sm:col-span-2">
          <label className="lecto-label">全局翻译风格 Prompt（可选）</label>
          <textarea rows={3} value={form.systemPrompt} onChange={(e) => set({ systemPrompt: e.target.value })} placeholder="例如：文风克制雅致，保留技术专有名词，对话自然流畅…" className="lecto-input sm:text-[12.5px]" />
        </div>
      </div>

      {testResult && (
        <div className={`rounded-xl border px-3.5 py-2.5 text-[12.5px] ${testResult.ok ? 'border-[var(--success)]/35 bg-[var(--success-soft)] text-[var(--success)]' : 'border-[var(--danger)]/35 bg-[var(--danger-soft)] text-[var(--danger)]'}`}>
          <div className="flex flex-wrap items-center justify-between gap-1 font-medium">
            <span>{testResult.ok ? '连接成功' : '连接失败'} · {testResult.model}</span>
            <span className="font-mono text-[11px]">{testResult.latency_ms} ms</span>
          </div>
          {testResult.ok && testResult.reply_preview && <p className="mt-1 text-[11.5px] opacity-90">模型响应：{testResult.reply_preview}</p>}
          {!testResult.ok && testResult.error && <p className="mt-1 break-all text-[11.5px]">{testResult.error}</p>}
        </div>
      )}

      <div className="flex flex-col-reverse gap-2 pt-1 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between">
        <button
          type="button"
          disabled={testMut.isPending || !baseUrl || !translateModel}
          onClick={() => testMut.mutate()}
          className="inline-flex w-full items-center justify-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3.5 py-2.5 text-[12.5px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)] disabled:opacity-50 sm:w-auto sm:py-2"
        >
          {testMut.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <PlugZap className="h-3.5 w-3.5" />} 测试连接
        </button>
        <button
          type="submit"
          disabled={saveMut.isPending}
          className="lecto-btn-ink inline-flex w-full items-center justify-center gap-1.5 rounded-lg px-4 py-2.5 text-[13px] font-medium transition hover:opacity-90 disabled:opacity-50 sm:w-auto sm:py-2"
        >
          {saveMut.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Check className="h-3.5 w-3.5" />} 保存全局配置
        </button>
      </div>
    </form>
  );
}
