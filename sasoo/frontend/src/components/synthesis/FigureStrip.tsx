import type { Figure, SynthesisFigureRef } from '@/lib/api';
import { getLibraryAssetUrl } from '@/lib/api';
import { S } from '@/lib/strings';
import '@/styles/tables-figures-audit.css';

const T = S.synthesis;
const OFFICIAL_FIGURE_NUMBER = /^(?:fig(?:ure)?\.?)\s*(\d+)/i;

function refFigureNumber(raw: string | null | undefined): string | null {
  return raw?.match(/\d+/)?.[0] ?? null;
}

/** Only match official Fig./Figure N labels — never collide with raw "Image N" assets. */
function officialFigureNumber(raw: string | null | undefined): string | null {
  const match = raw?.trim().match(OFFICIAL_FIGURE_NUMBER);
  return match?.[1] ?? null;
}

export function resolveResultFigures(refs: SynthesisFigureRef[], figures: Figure[]) {
  return refs
    .map((ref) => {
      const num = refFigureNumber(ref.figure_num);
      const fig = num ? figures.find((f) => officialFigureNumber(f.figure_num) === num) : undefined;
      return { ref, num, fig };
    })
    .filter((r): r is { ref: SynthesisFigureRef; num: string; fig: Figure } => !!r.num && !!r.fig?.file_path);
}

/** 그림 참조 스트립. 원본 크기로 그리지 않고 그림 탭으로 보낸다(스펙 §3.4). */
export function FigureStrip({
  refs,
  figures,
  onOpenFigure,
}: {
  refs: SynthesisFigureRef[];
  figures: Figure[];
  onOpenFigure: (anchor: string) => void;
}) {
  const rows = resolveResultFigures(refs, figures);
  if (rows.length === 0) return null;
  return (
    <div className="flex gap-3 overflow-x-auto pb-1">
      {rows.map(({ ref, num, fig }) => (
        <button
          key={num}
          type="button"
          onClick={() => onOpenFigure(`figure-${num}`)}
          className="group flex w-max shrink-0 flex-col items-start gap-1 text-left"
          title={T.openInFigures}
        >
          <div className="sasoo-figure-matte flex h-[140px] items-center justify-center p-1.5 transition group-hover:border-accent/60">
            <img
              src={getLibraryAssetUrl(fig.file_path)}
              alt={fig.caption ?? T.figureLabel(num)}
              className="h-full w-auto rounded-control object-contain"
              loading="lazy"
            />
          </div>
          <span className="text-2xs font-medium text-fg-secondary">{T.figureLabel(num)}</span>
          <span className="line-clamp-2 max-w-[240px] text-2xs text-fg-muted">{ref.interpretation}</span>
        </button>
      ))}
    </div>
  );
}
