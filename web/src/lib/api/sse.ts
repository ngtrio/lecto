import { fetchChecked } from './client';

export interface LookupRequest { selected_text: string; sentence_context: string; chapter_title?: string }
export interface LookupHandlers {
  onDelta: (evt: { text: string }) => void;
  onDone: (evt: { full_text: string }) => void;
  onError: (evt: { code?: string; message: string }) => void;
}

/** Minimal `text/event-stream` parser: dispatches one callback per complete SSE frame. */
export async function consumeSseStream(
  stream: ReadableStream<Uint8Array>,
  onEvent: (event: string, data: string) => void,
): Promise<void> {
  const reader = stream.getReader();
  const decoder = new TextDecoder();
  let buf = '';

  const dispatch = (frame: string) => {
    let event = 'message';
    const data: string[] = [];
    for (const line of frame.split(/\r?\n/)) {
      if (!line || line.startsWith(':')) continue;
      const i = line.indexOf(':');
      const field = i === -1 ? line : line.slice(0, i);
      const val = i === -1 ? '' : line[i + 1] === ' ' ? line.slice(i + 2) : line.slice(i + 1);
      if (field === 'event') event = val;
      else if (field === 'data') data.push(val);
    }
    if (data.length) onEvent(event, data.join('\n'));
  };

  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buf += decoder.decode(value, { stream: true });
    const frames = buf.split(/\r?\n\r?\n/);
    buf = frames.pop() ?? '';
    frames.forEach(dispatch);
  }
  buf += decoder.decode();
  if (buf.trim()) dispatch(buf);
}

export async function streamLookup(bookId: string, req: LookupRequest, handlers: LookupHandlers, signal: AbortSignal): Promise<void> {
  const res = await fetchChecked(`/api/v1/books/${encodeURIComponent(bookId)}/lookup`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream' },
    body: JSON.stringify(req),
    signal,
  });
  if (!res.body) throw new Error('浏览器未返回可读 SSE 流');
  await consumeSseStream(res.body, (event, data) => {
    try {
      const parsed = JSON.parse(data);
      if (event === 'delta') handlers.onDelta(parsed);
      else if (event === 'done') handlers.onDone(parsed);
      else if (event === 'error') handlers.onError(parsed);
    } catch {
      if (event === 'error') handlers.onError({ message: data });
    }
  });
}
