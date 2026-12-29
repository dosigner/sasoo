import { useEffect, useMemo, useState, type CSSProperties } from 'react';
import { Link } from 'react-router';
import { getResearchMap } from '@/lib/api';
import { buildResearchMap, type PaperType, type ResearchMapModel } from '@/lib/researchMap';
import { S } from '@/lib/strings';
import { Tooltip } from '@/components/ui';

const LINK = 'text-[13px] font-medium text-accent transition-colors hover:text-accent-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface';

/** 색은 하나만 쓴다. 유형은 모양으로 구별한다. */
function TypeMark({ type, small = false }: { type: PaperType; small?: boolean }) {
  return (
    <svg viewBox="0 0 14 14" className={`block text-accent ${small ? 'h-2.5 w-2.5' : 'h-3.5 w-3.5'}`} aria-hidden="true">
      {type === 'article' && <circle cx="7" cy="7" r="5" fill="currentColor" />}
      {type === 'review' && <rect x="2.5" y="2.5" width="9" height="9" rx="1" transform="rotate(45 7 7)" fill="currentColor" />}
      {type === 'conference' && <rect x="2.5" y="2.5" width="9" height="9" rx="1.5" className="fill-surface" stroke="currentColor" strokeWidth="2" />}
      {type === 'preprint' && <circle cx="7" cy="7" r="4.5" className="fill-surface" stroke="currentColor" strokeWidth="2" />}
    </svg>
  );
}

function MapTable({ map }: { map: ResearchMapModel }) {
  // 두 주제에 걸친 논문은 두 줄에 나온다. 하나를 가리키면 같은 논문을 함께 짚어 준다.
  const [active, setActive] = useState<number | null>(null);
  const lastYear = map.columns.filter(({ label }) => label !== S.researchMap.unknownYear).length - 1;
  // 한 칸에 논문이 많으면 줄이 너무 높아진다. 표식을 줄여 막는다.
  const small = map.rows.some(({ marks }) => map.columns.some(({ has }) => marks.filter(({ year }) => has(year)).length > 9));

  return (
    <table className="mt-5 w-full table-fixed border-collapse text-sm" onMouseLeave={() => setActive(null)}>
      <colgroup>
        <col className="w-36 lg:w-52" />
        {map.columns.map(({ label, name }) => (
          <col key={name} className={label === S.researchMap.unknownYear ? 'w-14' : undefined} />
        ))}
      </colgroup>
      <tbody>
        {map.rows.map(({ name, marks }, row) => (
          <tr key={`${row}-${name}`}>
            <th scope="row" className="h-9 pr-4 text-left font-normal">
              <span className={`flex items-baseline justify-between gap-3 ${marks.length > 0 ? 'text-fg' : 'text-fg-muted'}`}>
                <span className="truncate" title={name}>{name}</span>
                <span className="tabular-nums text-fg-muted">{marks.length}<span className="sr-only">편</span></span>
              </span>
            </th>
            {map.columns.map((column, index) => (
              <td
                key={column.name}
                className={`relative h-9 p-0 ${
                  column.label === S.researchMap.unknownYear
                    ? 'border-l border-dashed border-border'
                    : 'before:absolute before:inset-x-0 before:top-1/2 before:h-px before:bg-border/70'
                }`}
              >
                <div className="relative flex flex-wrap items-center justify-center py-1.5">
                  {marks.filter(({ year }) => column.has(year)).map((mark) => {
                    const details = `${column.name}, ${S.researchMap.types[mark.type]}`;
                    return (
                      <Tooltip
                        key={mark.id}
                        // 위나 아래에 띄우면 같은 연도 칸의 다른 줄에 있는 같은 논문을 가린다.
                        side="right"
                        className="max-w-72"
                        content={
                          <>
                            <div className="line-clamp-3 font-semibold">{mark.title}</div>
                            <div className="text-fg-muted">{details}</div>
                          </>
                        }
                      >
                        <Link
                          to={`/workbench/${mark.id}`}
                          aria-label={`${mark.title}, ${details}`}
                          onMouseEnter={() => setActive(mark.id)}
                          onFocus={() => setActive(mark.id)}
                          onBlur={() => setActive(null)}
                          className={`topic-mark rounded-full ${small ? 'p-px' : 'p-0.5'} focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent`}
                          style={{ '--i': index } as CSSProperties}
                        >
                          <span className={`block transition-[scale,opacity] duration-150 ${
                            active === null ? '' : active === mark.id ? 'scale-125' : 'opacity-35'
                          }`}>
                            <TypeMark type={mark.type} small={small} />
                          </span>
                        </Link>
                      </Tooltip>
                    );
                  })}
                </div>
              </td>
            ))}
          </tr>
        ))}
      </tbody>
      <tfoot>
        <tr>
          <th scope="col" className="sr-only">{S.researchMap.topic}</th>
          {map.columns.map(({ label, name }, index) => (
            <th key={name} scope="col" className="pt-1.5 text-2xs font-normal tabular-nums text-fg-muted">
              <span className="sr-only">{name}</span>
              {/* 좁은 화면에서도 네 자리 연도가 겹치지 않게 한 칸 건너 적는다. */}
              {(index > lastYear || (lastYear - index) % 2 === 0) && (
                <span aria-hidden="true" className="flex justify-center whitespace-nowrap"><span>{label}</span></span>
              )}
            </th>
          ))}
        </tr>
      </tfoot>
    </table>
  );
}

/** 분석한 논문이 어느 주제에 몰려 있고 어디가 비었는지 보여준다. 분석한 논문이 없거나 불러오지 못하면 숨긴다. */
export default function ResearchMap() {
  const [data, setData] = useState<Awaited<ReturnType<typeof getResearchMap>> | null>(null);

  useEffect(() => {
    let cancelled = false;
    getResearchMap()
      .then((next) => { if (!cancelled) setData(next); })
      .catch(() => { if (!cancelled) setData(null); });
    return () => { cancelled = true; };
  }, []);

  const map = useMemo(() => data && buildResearchMap(data.topics, data.papers), [data]);
  if (!data || !map) return null;

  return (
    <section aria-labelledby="research-map-title" className="card mt-4">
      <div className="flex items-baseline justify-between gap-3">
        <h2 id="research-map-title" className="text-[18px] font-semibold leading-snug tracking-tight text-fg">
          {S.researchMap.title}
        </h2>
        {data.topics.length > 0 && <Link to="/profile" className={LINK}>{S.researchMap.editTopics}</Link>}
      </div>
      <div className="mt-2 flex flex-wrap items-baseline justify-between gap-x-8 gap-y-3">
        <p className="flex items-baseline gap-1 text-fg">
          <span className="text-4xl font-semibold leading-none tracking-tight">{map.total}</span>
          <span className="text-base font-medium text-fg-secondary">편</span>
          {map.copies > 0 && <span className="ml-2 text-xs text-fg-muted">{S.researchMap.copies(map.copies)}</span>}
        </p>
        <ul className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-fg-secondary">
          {(Object.keys(S.researchMap.types) as PaperType[]).map((type) => (
            <li key={type} className="flex items-center gap-1.5">
              <TypeMark type={type} />
              {S.researchMap.types[type]}
              <span className="tabular-nums text-fg-muted">{map.types[type]}</span>
            </li>
          ))}
        </ul>
      </div>
      {data.topics.length > 0 ? (
        <MapTable map={map} />
      ) : (
        <p className="mt-5 border-t border-border/60 pt-4 text-sm leading-6 text-fg-muted">
          {S.researchMap.noTopics}{' '}
          <Link to="/profile" className={`${LINK} whitespace-nowrap`}>{S.researchMap.setTopics}</Link>
        </p>
      )}
    </section>
  );
}
