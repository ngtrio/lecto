import { ApiError } from './client';

export interface SseRawEvent {
  event: string;
  data: string;
  id?: string;
}

export interface TranslatedBlockDto {
  block_index: number;
  source_hash: string;
  translated_text: string;
}

export interface TranslateChapterRequest {
  spine_href: string;
  force_retranslate?: boolean;
}

export interface CachedBlocksEvent {
  spine_href: string;
  total_blocks: number;
  blocks: TranslatedBlockDto[];
}

export interface BatchTranslatedEvent {
  spine_href: string;
  total_blocks: number;
  completed_blocks: number;
  blocks: TranslatedBlockDto[];
  failed_blocks?: number;
}

export interface TranslateDoneEvent {
  spine_href: string;
  total_blocks: number;
  completed_blocks: number;
  failed_blocks?: number;
  from_cache_only?: boolean;
}

export interface SseErrorEvent {
  code: string;
  message: string;
  retryable?: boolean;
  completed_blocks?: number;
  total_blocks?: number;
}

export interface ChapterTranslationHandlers {
  onCachedBlocks?: (payload: CachedBlocksEvent) => void;
  onBatchTranslated?: (payload: BatchTranslatedEvent) => void;
  onDone?: (payload: TranslateDoneEvent) => void;
  onError?: (payload: SseErrorEvent) => void;
}

export interface LookupRequest {
  selected_text: string;
  sentence_context: string;
  book_title?: string;
  chapter_title?: string;
  target_lang?: string;
}

export interface LookupDeltaEvent {
  text: string;
}

export interface LookupDoneEvent {
  full_text?: string;
  kind?: string;
}

export interface LookupHandlers {
  onDelta?: (payload: LookupDeltaEvent) => void;
  onDone?: (payload: LookupDoneEvent) => void;
  onError?: (payload: SseErrorEvent) => void;
}

/**
 * Parses a ReadableStream of UTF-8 Server-Sent Events and invokes `onEvent`
 * for each dispatched SSE frame.
 */
export async function consumeSseStream(
  stream: ReadableStream<Uint8Array>,
  onEvent: (evt: SseRawEvent) => void,
  signal?: AbortSignal,
): Promise<void> {
  const reader = stream.getReader();
  const decoder = new TextDecoder('utf-8');

  let buffer = '';
  let eventName = 'message';
  let eventId: string | undefined;
  let dataLines: string[] = [];

  const dispatch = () => {
    if (dataLines.length === 0) {
      eventName = 'message';
      eventId = undefined;
      return;
    }
    const data = dataLines.join('\n');
    const evt: SseRawEvent = {
      event: eventName || 'message',
      data,
      ...(eventId !== undefined ? { id: eventId } : {}),
    };
    eventName = 'message';
    eventId = undefined;
    dataLines = [];
    onEvent(evt);
  };

  const processLine = (rawLine: string) => {
    const line = rawLine.endsWith('\r') ? rawLine.slice(0, -1) : rawLine;
    if (line === '') {
      dispatch();
      return;
    }
    if (line.startsWith(':')) {
      return;
    }
    const colonIdx = line.indexOf(':');
    const field = colonIdx === -1 ? line : line.slice(0, colonIdx);
    let value = colonIdx === -1 ? '' : line.slice(colonIdx + 1);
    if (value.startsWith(' ')) {
      value = value.slice(1);
    }

    if (field === 'event') {
      eventName = value;
    } else if (field === 'data') {
      dataLines.push(value);
    } else if (field === 'id') {
      eventId = value;
    }
  };

  const onAbort = () => {
    reader.cancel().catch(() => {});
  };
  if (signal) {
    if (signal.aborted) {
      await reader.cancel().catch(() => {});
      return;
    }
    signal.addEventListener('abort', onAbort, { once: true });
  }

  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });

      let nlIdx = buffer.indexOf('\n');
      while (nlIdx !== -1) {
        const line = buffer.slice(0, nlIdx);
        buffer = buffer.slice(nlIdx + 1);
        processLine(line);
        nlIdx = buffer.indexOf('\n');
      }
    }

    buffer += decoder.decode();
    if (buffer.length > 0) {
      for (const line of buffer.split('\n')) {
        processLine(line);
      }
    }
    dispatch();
  } catch (err) {
    if (signal?.aborted) return;
    throw err;
  } finally {
    signal?.removeEventListener('abort', onAbort);
    reader.releaseLock();
  }
}

/**
 * Sends a POST JSON request with cookies and consumes an SSE response stream.
 * Throws `ApiError` if the HTTP status is non-2xx before streaming begins.
 */
export async function postSse(
  url: string,
  body: unknown,
  onEvent: (evt: SseRawEvent) => void,
  signal?: AbortSignal,
): Promise<void> {
  const res = await fetch(url, {
    method: 'POST',
    credentials: 'include',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'text/event-stream',
    },
    body: JSON.stringify(body),
    signal,
  });

  if (!res.ok) {
    let code = 'HTTP_ERROR';
    let message = `请求失败 (${res.status})`;
    try {
      const parsed = (await res.json()) as {
        error?: { code?: string; message?: string };
      };
      if (parsed?.error?.code) code = parsed.error.code;
      if (parsed?.error?.message) message = parsed.error.message;
    } catch {
      // ignore non-JSON error body
    }
    throw new ApiError(res.status, code, message);
  }

  if (!res.body) {
    throw new ApiError(500, 'EMPTY_STREAM', '服务端未返回 SSE 数据流');
  }

  await consumeSseStream(res.body, onEvent, signal);
}

function safeJsonParse<T>(raw: string): T | null {
  try {
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}

export async function streamChapterTranslation(
  bookId: string,
  req: TranslateChapterRequest,
  handlers: ChapterTranslationHandlers,
  signal?: AbortSignal,
): Promise<void> {
  const url = `/api/v1/admin/books/${encodeURIComponent(bookId)}/chapters/translate`;
  await postSse(
    url,
    req,
    (evt) => {
      if (evt.event === 'cached_blocks') {
        const parsed = safeJsonParse<CachedBlocksEvent>(evt.data);
        if (parsed) handlers.onCachedBlocks?.(parsed);
      } else if (evt.event === 'batch_translated') {
        const parsed = safeJsonParse<BatchTranslatedEvent>(evt.data);
        if (parsed) handlers.onBatchTranslated?.(parsed);
      } else if (evt.event === 'done') {
        const parsed = safeJsonParse<TranslateDoneEvent>(evt.data);
        if (parsed) handlers.onDone?.(parsed);
      } else if (evt.event === 'error') {
        const parsed = safeJsonParse<SseErrorEvent>(evt.data);
        handlers.onError?.(
          parsed ?? {
            code: 'SSE_ERROR',
            message: evt.data || '翻译过程中发生错误',
          },
        );
      }
    },
    signal,
  );
}

export async function streamLookup(
  bookId: string,
  req: LookupRequest,
  handlers: LookupHandlers,
  signal?: AbortSignal,
): Promise<void> {
  const url = `/api/v1/books/${encodeURIComponent(bookId)}/lookup`;
  await postSse(
    url,
    req,
    (evt) => {
      if (evt.event === 'delta') {
        const parsed = safeJsonParse<{ text?: string; content?: string }>(evt.data);
        const text = parsed?.text ?? parsed?.content ?? evt.data;
        handlers.onDelta?.({ text });
      } else if (evt.event === 'done') {
        const parsed = safeJsonParse<LookupDoneEvent>(evt.data);
        handlers.onDone?.(parsed ?? {});
      } else if (evt.event === 'error') {
        const parsed = safeJsonParse<SseErrorEvent>(evt.data);
        handlers.onError?.(
          parsed ?? {
            code: 'SSE_ERROR',
            message: evt.data || '划词释义请求失败',
          },
        );
      }
    },
    signal,
  );
}
