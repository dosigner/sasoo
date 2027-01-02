import type { Recipe } from './api';
import { parseRecipeParameters } from './evidence';
import type {
  FlowBoard,
  FlowEdge,
  FlowEvidenceStatus,
  FlowExplorerSpec,
  FlowNode,
  FlowNodeDetail,
  FlowRegionTone,
} from './flowExplorerTypes';
import { stripRecipeStepNumber } from './recipeSteps';
import { S } from './strings';

/** The Rust recipe stage reports relations for the first 16 steps (analysis/flow.rs). */
const MAX_STEPS = 16;
const TONES: FlowRegionTone[] = ['primary', 'network', 'foundation', 'output'];
const ROOT = 'root';

interface RawNode {
  step: number;
  title: string;
  group: string;
  inputs: string[];
  outputs: string[];
  parameters: string[];
  quote: string;
  page: number | null;
  evidence: string;
}

interface Relation {
  from: number;
  to: number;
  label: string;
  feedback: boolean;
}

const text = (value: unknown) => (typeof value === 'string' ? value.trim() : '');
const texts = (value: unknown) => (Array.isArray(value) ? value.map(text).filter(Boolean) : []);
const records = (value: unknown) =>
  (Array.isArray(value) ? value : []).filter(
    (v): v is Record<string, unknown> => typeof v === 'object' && v !== null,
  );
/** Shorten a text, but never in the middle of a `$...$` formula. */
const clip = (value: string, max: number) => {
  if (value.length <= max) return value;
  const cut = value.slice(0, max - 1);
  const open = (cut.match(/\$/g)?.length ?? 0) % 2 === 1;
  return `${(open ? cut.slice(0, cut.lastIndexOf('$')) : cut).trimEnd()}…`;
};

/** Evidence of one step. A page from a mismatched quote is a claim, so it gets no link. */
function evidenceOf(node: RawNode | undefined): { status: FlowEvidenceStatus; statusLabel: string } {
  const labels = S.recipe.evidence.status;
  if (!node) return { status: 'missing', statusLabel: labels.UNVERIFIED_NO_QUOTE };
  switch (node.evidence) {
    case 'verified':
      return { status: 'reported', statusLabel: labels.VERIFIED };
    case 'page_mismatch':
      return { status: 'derived', statusLabel: labels.UNVERIFIED_PAGE_MISMATCH };
    case 'inferred':
      return { status: 'inferred', statusLabel: S.deepDive.basis.inferred };
    case 'unverified':
      return node.quote
        ? { status: 'missing', statusLabel: labels.UNVERIFIED_NOT_FOUND }
        : { status: 'missing', statusLabel: labels.UNVERIFIED_NO_QUOTE };
    default:
      return { status: 'missing', statusLabel: labels.UNVERIFIED_NOT_RUN };
  }
}

/** Longest-path rows. An edge that closes a cycle does not push its target down. */
function assignRows(ids: string[], relations: { from: string; to: string; feedback: boolean }[]) {
  const forward = relations.filter((r) => !r.feedback);
  const open = new Set<string>();
  const done: string[] = [];
  const closing = new Set<(typeof forward)[number]>();
  const visit = (id: string) => {
    open.add(id);
    for (const r of forward) {
      if (r.from !== id || done.includes(r.to)) continue;
      if (open.has(r.to)) closing.add(r);
      else visit(r.to);
    }
    open.delete(id);
    done.unshift(id);
  };
  // The earliest step opens a cycle, so the later edge is the one that returns.
  for (const id of ids) if (!done.includes(id)) visit(id);

  const rows = new Map(ids.map((id) => [id, 0]));
  for (const id of done) {
    for (const r of forward) {
      if (r.from === id && !closing.has(r)) rows.set(r.to, Math.max(rows.get(r.to)!, rows.get(id)! + 1));
    }
  }
  // A step without any relation is not a starting point. Put it below the connected ones.
  const last = Math.max(0, ...rows.values());
  const connected = new Set(relations.flatMap((r) => [r.from, r.to]));
  for (const id of ids) if (!connected.has(id)) rows.set(id, last + 1);
  return rows;
}

/** Give every edge a route that stays out of the cards. */
function routeBoard(nodes: FlowNode[], edges: FlowEdge[]) {
  const rows = assignRows(
    nodes.map((n) => n.id),
    edges.map((e) => ({ from: e.from, to: e.to, feedback: !!e.feedback })),
  );
  const placed = nodes.map((n) => ({ ...n, layer: rows.get(n.id)! }));
  const adjacent = (e: FlowEdge) => rows.get(e.to)! === rows.get(e.from)! + 1;
  let detour = 0;
  const routed = edges.map((edge): FlowEdge => {
    if (!adjacent(edge)) return { ...edge, fromSide: 'b', toSide: 't', detour: detour++ };
    // Sources in the same row turn at different heights, so their lines do not merge.
    const row = rows.get(edge.from)!;
    const sources = nodes.filter((n) => rows.get(n.id) === row && edges.some((e) => e.from === n.id && adjacent(e)));
    const spread = Math.min(12, 44 / sources.length);
    const index = sources.findIndex((n) => n.id === edge.from);
    return { ...edge, fromSide: 'b', toSide: 't', lane: (index - (sources.length - 1) / 2) * spread };
  });
  return { nodes: placed, edges: routed };
}

/** Build the explorer map from the saved recipe. Returns null when the recipe has no relations. */
export function recipeFlowSpec(recipe: Recipe | null): FlowExplorerSpec | null {
  const data = recipe?.recipe;
  const flow = data?.flow as { nodes?: unknown; edges?: unknown } | undefined;
  const allSteps = Array.isArray(data?.steps) ? data.steps.map(text) : [];
  if (!data || !flow || allSteps.length === 0) return null;
  const count = Math.min(allSteps.length, MAX_STEPS);
  const inRange = (n: unknown): n is number => Number.isInteger(n) && (n as number) >= 1 && (n as number) <= count;

  const relations = records(flow.edges).flatMap((e): Relation[] =>
    inRange(e.from) && inRange(e.to) && e.from !== e.to
      ? [{ from: e.from, to: e.to, label: text(e.label), feedback: e.kind === 'feedback' }]
      : [],
  );
  if (relations.length === 0) return null;

  const raw = new Map<number, RawNode>();
  for (const n of records(flow.nodes)) {
    if (!inRange(n.step) || raw.has(n.step)) continue;
    raw.set(n.step, {
      step: n.step,
      title: text(n.title),
      group: text(n.group),
      inputs: texts(n.inputs),
      outputs: texts(n.outputs),
      parameters: texts(n.parameters),
      quote: text(n.evidence_quote),
      page: Number.isInteger(n.evidence_page) && (n.evidence_page as number) > 0 ? (n.evidence_page as number) : null,
      evidence: text(n.evidence_status),
    });
  }

  const steps = Array.from({ length: count }, (_, i) => i + 1);
  const body = (step: number) => stripRecipeStepNumber(allSteps[step - 1]);
  const title = (step: number) => `${step}. ${raw.get(step)?.title || clip(body(step), 24)}`;
  const stepId = (step: number) => `step-${step}`;

  // A group becomes its own map only if it holds several steps and is not the whole method.
  const members = new Map<string, number[]>();
  for (const step of steps) {
    const group = raw.get(step)?.group;
    if (group) members.set(group, [...(members.get(group) ?? []), step]);
  }
  const groups = [...members].filter(([, list]) => list.length > 1 && list.length < count);
  const groupOf = new Map(groups.flatMap(([, list], i) => list.map((step) => [step, i] as const)));
  const boardOf = (step: number) => (groupOf.has(step) ? `group-${groupOf.get(step)}` : ROOT);
  const names = [...members.keys()];
  const tone = (group: string | undefined): FlowRegionTone =>
    group ? TONES[names.indexOf(group) % TONES.length] : 'neutral';

  const stepNode = (step: number): FlowNode => ({
    id: stepId(step),
    title: title(step),
    summary: clip(body(step), 90),
    region: tone(raw.get(step)?.group),
    ...evidenceOf(raw.get(step)),
    order: step,
  });
  const edgesOf = (ids: (step: number) => string | null): FlowEdge[] => {
    const merged = new Map<string, { from: string; to: string; feedback: boolean; labels: string[] }>();
    for (const r of relations) {
      const from = ids(r.from);
      const to = ids(r.to);
      if (!from || !to || from === to) continue;
      const key = `${from}>${to}>${r.feedback}`;
      const entry = merged.get(key) ?? { from, to, feedback: r.feedback, labels: [] };
      if (r.label && !entry.labels.includes(r.label)) entry.labels.push(r.label);
      merged.set(key, entry);
    }
    return [...merged.values()].map(({ from, to, feedback, labels }) => ({
      from,
      to,
      feedback,
      dashed: feedback,
      label: labels.length > 1 ? `${clip(labels[0], 18)} 외 ${labels.length - 1}개` : clip(labels[0] ?? '', 24) || undefined,
    }));
  };

  const boards: Record<string, FlowBoard> = {};
  groups.forEach(([name, list], i) => {
    const id = `group-${i}`;
    const outside = relations.filter((r) => list.includes(r.from) !== list.includes(r.to));
    boards[id] = {
      id,
      parentId: ROOT,
      title: name,
      subtitle: `단계 ${list.length}개예요. 상자를 누르면 그 단계의 입력, 출력, 근거를 볼 수 있어요.`,
      region: tone(name),
      kind: 'subflow',
      sections: [],
      ...routeBoard(
        list.map(stepNode),
        edgesOf((step) => (list.includes(step) ? stepId(step) : null)),
      ),
      notes: outside.length
        ? [{
            id: `${id}-outside`,
            title: '다른 구역과 이어지는 곳',
            body: '',
            tone: 'gray',
            bullets: outside.map((r) =>
              `${title(r.from)} → ${title(r.to)}${r.label ? ` (${r.label})` : ''}${r.feedback ? ', 되돌아감' : ''}`),
          }]
        : undefined,
    };
  });

  const groupNode = ([name, list]: [string, number[]], i: number): FlowNode => {
    const verified = list.filter((step) => raw.get(step)?.evidence === 'verified').length;
    return {
      id: `group-${i}`,
      targetBoardId: `group-${i}`,
      title: name,
      summary: clip(list.map(title).join(', '), 110),
      region: tone(name),
      status: 'reported',
      badge: { label: `${S.recipe.evidence.status.VERIFIED} ${verified}/${list.length}`, tone: tone(name) },
      order: list[0],
    };
  };
  const name = text(data.title) || '방법 지도';
  boards[ROOT] = {
    id: ROOT,
    parentId: null,
    title: '방법 지도',
    subtitle: clip(text(data.objective) || name, 160),
    region: 'neutral',
    kind: groups.length ? 'root' : 'subflow',
    sections: [],
    ...routeBoard(
      [...groups.map(groupNode), ...steps.filter((s) => !groupOf.has(s)).map(stepNode)].sort((a, b) => a.order! - b.order!),
      edgesOf((step) => (groupOf.has(step) ? boardOf(step) : stepId(step))),
    ),
    notes: allSteps.length > count
      ? [{
          id: 'root-rest',
          title: '지도에 없는 단계',
          body: `이 지도는 처음 ${count}개 단계만 보여줘요. 나머지 ${allSteps.length - count}개는 레시피 탭에 있어요.`,
          tone: 'gray',
        }]
      : undefined,
  };

  const parameters = parseRecipeParameters(data.parameters);
  const inferred = new Set(
    records(data.parameters).filter((p) => p.source_tag === 'inferred').map((p) => text(p.name)),
  );
  const details: Record<string, FlowNodeDetail> = {};
  for (const step of steps) {
    const node = raw.get(step);
    const evidence = evidenceOf(node);
    const links = relations.flatMap((r) => {
      const kind = r.feedback ? ' (되돌아감)' : '';
      if (r.to === step) return [[`앞 단계${kind}`, title(r.from), r.label || '기록 없음']];
      if (r.from === step) return [[`다음 단계${kind}`, title(r.to), r.label || '기록 없음']];
      return [];
    });
    const quoteSource =
      evidence.status === 'reported' && node?.page ? `p.${node.page}`
        : node?.page ? `모델이 적은 쪽 번호 p.${node.page}, ${evidence.statusLabel}` : evidence.statusLabel;
    details[stepId(step)] = {
      id: stepId(step),
      parentBoardId: boardOf(step),
      title: title(step),
      subtitle: node?.group || undefined,
      oneLiner: body(step),
      region: tone(node?.group),
      ...evidence,
      io: node && (node.inputs.length || node.outputs.length)
        ? {
            inputTitle: node.inputs.join(', ') || '기록 없음',
            inputSub: '',
            outputTitle: node.outputs.join(', ') || '기록 없음',
            outputSub: '',
          }
        : undefined,
      rows: parameters
        .filter((p) => node?.parameters.includes(p.name.trim()))
        .map((p) => ({
          label: p.name,
          value: [p.value, p.unit].filter(Boolean).join(' ')
            + (inferred.has(p.name.trim()) ? ` (${S.recipe.evidence.status.UNVERIFIED_INFERRED})` : ''),
        })),
      compareTable: links.length
        ? { title: '이어지는 단계', headers: ['방향', '단계', '전달되는 것'], rows: links }
        : undefined,
      refs: node?.quote
        ? [{ note: node.quote, location: quoteSource, page: evidence.status === 'reported' ? node.page ?? undefined : undefined }]
        : [],
    };
  }

  return {
    schemaVersion: '1.0',
    paperTitle: name,
    paperMeta: '',
    disclaimer: S.recipe.evidence.disclaimer,
    rootBoardId: ROOT,
    boards,
    details,
  };
}
