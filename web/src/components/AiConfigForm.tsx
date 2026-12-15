import { useEffect, useState, type FormEvent } from 'react';
import { Check, Loader2, PlugZap, Trash2 } from 'lucide-react';
import type { AiConfigDto, AiConfigPatch, TestAiConnectionResponse } from '@/lib/api/client';
import { TARGET_LANG_OPTIONS } from './shared';

interface AiConfigFormProps {
  initial?: AiConfigDto | null;
  defaultTargetLang?: string;
  saving: boolean;
  testing: boolean;
  testResult: TestAiConnectionResponse | null;
  onSave: (patch: AiConfigPatch) => void;
  onTest: (req: { base_url?: string; api_key?: string; model?: string }) => void;
  onClearTest?: () => void;
  saveLabel?: string;
}

export function AiConfigForm({
  initial,
  defaultTargetLang = 'zh-CN',
  saving,
  testing,
  testResult,
  onSave,
  onTest,
  onClearTest,
  saveLabel = '保存配置',
}: AiConfigFormProps) {
  const [baseUrl, setBaseUrl] = useState('https://api.openai.com/v1');
  const [apiKey, setApiKey] = useState('');
  const [clearApiKey, setClearApiKey] = useState(false);
  const [translateModel, setTranslateModel] = useState('gpt-4o-mini');
  const [lookupModel, setLookupModel] = useState('');
  const [targetLang, setTargetLang] = useState(defaultTargetLang);
  const [systemPrompt, setSystemPrompt] = useState('');

  useEffect(() => {
    if (!initial) {
      setTargetLang(defaultTargetLang);
      return;
    }
    setBaseUrl(initial.base_url || 'https://api.openai.com/v1');
    setTranslateModel(initial.translate_model || 'gpt-4o-mini');
    setLookupModel(initial.lookup_model ?? '');
    setTargetLang(initial.target_lang || defaultTargetLang);
    setSystemPrompt(initial.system_prompt ?? '');
    setApiKey('');
    setClearApiKey(false);
  }, [initial, defaultTargetLang]);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    onClearTest?.();
    onSave({
      base_url: baseUrl.trim(),
      api_key: apiKey.trim() || undefined,
      clear_api_key: clearApiKey,
      translate_model: translateModel.trim(),
      lookup_model: lookupModel.trim() || undefined,
      target_lang: targetLang,
      system_prompt: systemPrompt.trim() || undefined,
    });
  };

  return (
    <form onSubmit={submit} className="space-y-4">
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <div className="sm:col-span-2">
          <label className="lecto-label">OpenAI-Compatible Base URL</label>
          <input
            required
            value={baseUrl}
            onChange={(e) => setBaseUrl(e.target.value)}
            placeholder="https://api.openai.com/v1 或 http://localhost:11434/v1"
            className="lecto-input font-mono text-[12.5px]"
          />
          <p className="mt-1 text-[11px] text-[var(--ink-muted)]">
            兼容 OpenAI / DeepSeek / Qwen / Gemini / OpenRouter / 本地 Ollama（自动追加 /chat/completions）
          </p>
        </div>

        <div className="sm:col-span-2">
          <div className="mb-1 flex items-center justify-between">
            <label className="text-[12px] font-medium text-[var(--ink-secondary)]">API Key（AES-256-GCM 加密存储）</label>
            {initial?.has_api_key && (
              <button
                type="button"
                onClick={() => { setClearApiKey((v) => !v); setApiKey(''); }}
                className={`inline-flex items-center gap-1 rounded px-2 py-0.5 text-[11px] ${
                  clearApiKey ? 'bg-[var(--danger-soft)] text-[var(--danger)]' : 'text-[var(--ink-muted)] hover:bg-[var(--bg-subtle)]'
                }`}
              >
                <Trash2 className="h-3 w-3" />
                {clearApiKey ? '保存时将清空密钥' : '清空已存密钥'}
              </button>
            )}
          </div>
          <input
            type="password"
            value={apiKey}
            onChange={(e) => { setApiKey(e.target.value); setClearApiKey(false); }}
            placeholder={
              initial?.has_api_key
                ? `已配置 (${initial.api_key_masked}) — 留空则保持不变`
                : 'sk-...（本地 Ollama 可留空）'
            }
            className="lecto-input font-mono text-[12.5px]"
          />
        </div>

        <div>
          <label className="lecto-label">整章/双语翻译模型</label>
          <input
            required
            value={translateModel}
            onChange={(e) => setTranslateModel(e.target.value)}
            placeholder="deepseek-chat / gpt-4o-mini / gemini-2.5-flash"
            className="lecto-input font-mono text-[12.5px]"
          />
        </div>

        <div>
          <label className="lecto-label">划词释义模型（可选，留空复用翻译模型）</label>
          <input
            value={lookupModel}
            onChange={(e) => setLookupModel(e.target.value)}
            placeholder="例如 gpt-4o-mini / qwen-turbo"
            className="lecto-input font-mono text-[12.5px]"
          />
        </div>

        <div>
          <label className="lecto-label">默认目标语言</label>
          <select value={targetLang} onChange={(e) => setTargetLang(e.target.value)} className="lecto-input">
            {TARGET_LANG_OPTIONS.map((o) => (
              <option key={o.value} value={o.value}>{o.label}</option>
            ))}
          </select>
        </div>

        <div className="sm:col-span-2">
          <label className="lecto-label">
            全局翻译风格 Prompt（可选 · 当前版本 v{initial?.prompt_version ?? 1}，修改后自动递增缓存版本）
          </label>
          <textarea
            rows={3}
            value={systemPrompt}
            onChange={(e) => setSystemPrompt(e.target.value)}
            placeholder="例如：文风克制雅致，保留技术专有名词，对话自然流畅…"
            className="lecto-input text-[12.5px]"
          />
        </div>
      </div>

      {testResult && (
        <div
          className={`rounded-xl border px-3.5 py-2.5 text-[12.5px] ${
            testResult.ok
              ? 'border-[var(--success)]/35 bg-[var(--success-soft)] text-[var(--success)]'
              : 'border-[var(--danger)]/35 bg-[var(--danger-soft)] text-[var(--danger)]'
          }`}
        >
          <div className="flex items-center justify-between font-medium">
            <span>{testResult.ok ? `连接成功 · ${testResult.model}` : `连接失败 · ${testResult.model}`}</span>
            <span className="font-mono text-[11px]">{testResult.latency_ms} ms</span>
          </div>
          {testResult.ok && testResult.reply_preview && (
            <p className="mt-1 text-[11.5px] opacity-90">模型响应：{testResult.reply_preview}</p>
          )}
          {!testResult.ok && testResult.error && (
            <p className="mt-1 break-all text-[11.5px]">{testResult.error}</p>
          )}
        </div>
      )}

      <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
        <button
          type="button"
          disabled={testing || !baseUrl.trim() || !translateModel.trim()}
          onClick={() =>
            onTest({
              base_url: baseUrl.trim(),
              api_key: apiKey.trim() || undefined,
              model: translateModel.trim(),
            })
          }
          className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3.5 py-2 text-[12.5px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-subtle)] disabled:opacity-50"
        >
          {testing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <PlugZap className="h-3.5 w-3.5" />}
          测试连接
        </button>

        <button
          type="submit"
          disabled={saving}
          className="lecto-btn-ink inline-flex items-center gap-1.5 rounded-lg px-4 py-2 text-[13px] font-medium transition hover:opacity-90 disabled:opacity-50"
        >
          {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Check className="h-3.5 w-3.5" />}
          {saveLabel}
        </button>
      </div>
    </form>
  );
}
