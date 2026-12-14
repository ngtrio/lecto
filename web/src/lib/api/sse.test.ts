import { describe, expect, it } from 'vitest';
import { consumeSseStream, type SseRawEvent } from './sse';

function makeStream(chunks: string[]): ReadableStream<Uint8Array> {
  const encoder = new TextEncoder();
  return new ReadableStream({
    start(controller) {
      for (const chunk of chunks) {
        controller.enqueue(encoder.encode(chunk));
      }
      controller.close();
    },
  });
}

describe('consumeSseStream', () => {
  it('parses chunked SSE frames across boundaries and CRLF', async () => {
    const events: SseRawEvent[] = [];
    const stream = makeStream([
      ': heartbeat\r\n\r\nevent: cached_blocks\r\ndata: {"spine_href":"ch1.xhtml",',
      '"total_blocks":2,"blocks":[]}\r\n\r\nevent: batch_trans',
      'lated\ndata: {"spine_href":"ch1.xhtml","completed_blocks":1}\n\n',
      'event: delta\ndata: {"text":"你好"}\n\n',
      'event: done\ndata: {"spine_href":"ch1.xhtml","total_blocks":2,"completed_blocks":2}\n\n',
    ]);

    await consumeSseStream(stream, (evt) => events.push(evt));

    expect(events).toHaveLength(4);
    expect(events[0].event).toBe('cached_blocks');
    expect(JSON.parse(events[0].data)).toEqual({
      spine_href: 'ch1.xhtml',
      total_blocks: 2,
      blocks: [],
    });
    expect(events[1].event).toBe('batch_translated');
    expect(events[2].event).toBe('delta');
    expect(events[3].event).toBe('done');
  });

  it('handles multi-line data and error frames', async () => {
    const events: SseRawEvent[] = [];
    const stream = makeStream([
      'event: error\ndata: {"code":"NO_AI_KEY",\ndata: "message":"missing"}\n\n',
    ]);

    await consumeSseStream(stream, (evt) => events.push(evt));

    expect(events).toHaveLength(1);
    expect(events[0].event).toBe('error');
    expect(JSON.parse(events[0].data)).toEqual({
      code: 'NO_AI_KEY',
      message: 'missing',
    });
  });
});
