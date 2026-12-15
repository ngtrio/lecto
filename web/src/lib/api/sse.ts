import { fetchChecked } from './client';

export interface SseRawEvent {
  event: string;
  data: string;
}

export interface SseErrorEvent {
  code?: string;
  message: string;
  retryable?: boolean;
}

export interface LookupRequest {
  selected_text: string;
  sentence_context: string;
  book_title?: string;
  chapter_title?: string;
  target_lang?: string;
}

export interface LookupHandlers {
  onDelta?: (evt: { text: string }) => void;
  onDone?: (evt: { full_text: string; kind: string }) => void;
  onError?: (evt: SseErrorEvent) => void;
}

export async function consumeSseStream(
  stream: ReadableStream<Uint8Array>,
  onEvent: (evt: SseRawEvent) => void,
  signal?: AbortSignal,
): Promise<void> {
  const reader = stream.getReader();
  const decoder = new TextDecoder();
  let buf = '';
  let eventName = 'message';
  let dataLines: string[] = [];

  const flush = () => {
    if (dataLines.length > 0) {
      onEvent({ event: eventName || 'message', data: dataLines.join('\n') });
      dataLines = [];
    }
    eventName = 'message';
  };

  const processLine = (raw: string) => {
    const line = raw.endsWith('\r') ? raw.slice(0, -1) : raw;
    if (line === '') return flush();
    if (line.startsWith(':')) return;
    const colon = line.indexOf(':');
    const field = colon === -1 ? line : line.slice(0, colon);
    let val = colon === -1 ? '' : line.slice(colon + 1);
    if (val.startsWith(' ')) val = val.slice(1);
    if (field === 'event') eventName = val;
    else if (field === 'data') dataLines.push(val);
  };

  try {
    while (true) {
      if (signal?.aborted) break;
      const { value, done } = await reader.read();
      if (done) break;
      buf += decoder.decode(value, { stream: true });
      let nl: number;
      while ((nl = buf.indexOf('\n')) !== -1) {
        processLine(buf.slice(0, nl));
        buf = buf.slice(nl + 1);
      }
    }
    buf += decoder.decode();
    if (buf.length > 0) processLine(buf);
    flush();
  } finally {
    try { reader.releaseLock(); } catch { /* ignore */ }
  }
}

export async function streamLookup(
  bookId: string,
  req: LookupRequest,
  handlers: LookupHandlers,
  signal?: AbortSignal,
): Promise<void> {
  const res = await fetchChecked(`/api/v1/books/${encodeURIComponent(bookId)}/lookup`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream' },
    body: JSON.stringify(req),
    signal,
  });
  if (!res.body) throw new Error('浏览器未返回可读 SSE 流');

  await consumeSseStream(
    res.body,
    (evt) => {
      try {
        const parsed = JSON.parse(evt.data);
        if (evt.event === 'delta') handlers.onDelta?.(parsed);
        else if (evt.event === 'done') handlers.onDone?.(parsed);
        else if (evt.event === 'error') handlers.onError?.(parsed);
      } catch {
        if (evt.event === 'error') handlers.onError?.({ message: evt.data });
      }
    },
    signal,
  );
}
