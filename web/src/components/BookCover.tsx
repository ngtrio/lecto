import { useState } from 'react';

const PALETTES = [
  { bg: 'linear-gradient(155deg, #2D3E40 0%, #1B2729 100%)', light: false },
  { bg: 'linear-gradient(160deg, #E8DFD1 0%, #D7CBB8 100%)', light: true },
  { bg: 'linear-gradient(155deg, #6B4634 0%, #42281C 100%)', light: false },
  { bg: 'linear-gradient(155deg, #4B5B6B 0%, #2C3742 100%)', light: false },
  { bg: 'linear-gradient(155deg, #4F5D4E 0%, #2F3A2F 100%)', light: false },
  { bg: 'linear-gradient(160deg, #9A7B63 0%, #6A5240 100%)', light: false },
];

function hashIndex(seed: string): number {
  let h = 0;
  for (let i = 0; i < seed.length; i++) {
    h = (h * 31 + seed.charCodeAt(i)) >>> 0;
  }
  return h % PALETTES.length;
}

interface BookCoverProps {
  bookId: string;
  title: string;
  authors: string;
  language?: string;
  coverUrl?: string | null;
  compact?: boolean;
  className?: string;
}

export function BookCover({
  bookId,
  title,
  authors,
  language,
  coverUrl,
  compact = false,
  className = '',
}: BookCoverProps) {
  const [imgError, setImgError] = useState(false);
  const palette = PALETTES[hashIndex(bookId || title)];

  if (coverUrl && !imgError) {
    return (
      <div className={`relative h-full w-full overflow-hidden bg-[var(--bg-subtle)] ${className}`}>
        <img
          src={coverUrl}
          alt={title}
          loading="lazy"
          onError={() => setImgError(true)}
          className="h-full w-full object-cover"
        />
      </div>
    );
  }

  return (
    <div
      className={`relative flex h-full w-full flex-col justify-between overflow-hidden select-none ${
        compact ? 'p-1.5' : 'p-3.5'
      } ${className}`}
      style={{
        background: palette.bg,
        color: palette.light ? '#24201B' : '#FAF8F4',
      }}
    >
      <div
        className="pointer-events-none absolute inset-1.5 rounded-[3px] border"
        style={{
          borderColor: palette.light
            ? 'rgba(36,32,27,0.18)'
            : 'rgba(255,255,255,0.22)',
        }}
      />
      <div
        className="pointer-events-none absolute inset-y-0 left-0 w-2.5"
        style={{
          background:
            'linear-gradient(90deg, rgba(0,0,0,0.22), rgba(255,255,255,0.08) 45%, transparent)',
        }}
      />
      <div className="relative z-10">
        {!compact && (
          <div className="text-[9.5px] uppercase tracking-[0.14em] opacity-70">
            {(language || 'EPUB').toUpperCase()}
          </div>
        )}
        <div
          className={`font-editorial font-semibold leading-snug ${
            compact
              ? 'line-clamp-3 text-[9px] leading-tight'
              : 'mt-1.5 line-clamp-4 text-[15px]'
          }`}
        >
          {title}
        </div>
        <div
          className={compact ? 'my-1 h-px w-3 opacity-40' : 'my-2 h-0.5 w-7 opacity-40'}
          style={{ background: 'currentColor' }}
        />
      </div>
      <div
        className={`relative z-10 truncate opacity-80 ${
          compact ? 'text-[7px]' : 'text-[10.5px]'
        }`}
      >
        {authors || 'Unknown Author'}
      </div>
    </div>
  );
}
