import { describe, expect, it } from 'vitest';
import { consumeSseStream } from './sse';

async function collect(chunks: string[]): Promise<Array<{ event: string; data: string }>> {
  const encoder = new TextEncoder();
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(encoder.encode(chunk));
      controller.close();
    },
  });
  const events: Array<{ event: string; data: string }> = [];
  await consumeSseStream(stream, (event, data) => events.push({ event, data }));
  return events;
}

describe('consumeSseStream', () => {
  it('parses frames split across chunk boundaries, CRLF and comments', async () => {
    const events = await collect([
      ': heartbeat\r\n\r\nevent: delta\r\ndata: {"text":"你',
      '好"}\r\n\r\nevent: del',
      'ta\ndata: {"text":"!"}\n\n',
      'event: done\ndata: {"full_text":"你好!"}\n\n',
    ]);

    expect(events.map((e) => e.event)).toEqual(['delta', 'delta', 'done']);
    expect(JSON.parse(events[0].data)).toEqual({ text: '你好' });
    expect(JSON.parse(events[2].data)).toEqual({ full_text: '你好!' });
  });

  it('joins multi-line data fields', async () => {
    const events = await collect(['event: error\ndata: {"code":"UPSTREAM",\ndata: "message":"boom"}\n\n']);

    expect(events).toHaveLength(1);
    expect(events[0].event).toBe('error');
    expect(JSON.parse(events[0].data)).toEqual({ code: 'UPSTREAM', message: 'boom' });
  });
});
