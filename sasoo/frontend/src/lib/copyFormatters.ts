import type {
  Figure,
  Paper,
  Recipe,
  RecipeEvidence,
  ReviewMap,
  ReviewMapPart,
  SynthesisResult,
  Table,
} from '@/lib/api';
import type { DiscussionItem } from '@/hooks/useDiscussion';
import {
  attachEvidence,
  evidenceBadge,
  evidenceTarget,
  parseRecipeParameters,
  resolveDisplayStatus,
  type RecipeParameterRow,
} from '@/lib/evidence';
import type {
  GlossaryEntry,
  GuideSection,
  PrerequisiteEntry,
  ReadingGuide,
  TerminologyEntry,
} from '@/lib/readingGuide';
import {
  buildDeepDiveNarrative,
  readSummaryExtensions,
  type SectionAnswer,
  type TransferCheck,
} from '@/lib/summaryContent';
import { formatMetricValue } from '@/lib/synthesisBlocks';
import { stripRecipeStepNumber } from '@/lib/recipeSteps';
import { S } from '@/lib/strings';

const CODE_SPAN_SPLIT = /(```[\s\S]*?```|`[^`\n]*`)/g;
const HIGHLIGHT_SYNTAX =
  /==([^=\r\n](?:[^=\r\n]|=(?!=))*?)==|(?<![A-Za-z0-9_+])\+\+(?!\+)([^+\s\r\n](?:(?:[^+\r\n]|\+(?!\+))*?[^+\s\r\n])?)\+\+(?!\+)/g;

function stripHighlightSyntax(text: string): string {
  return text
    .split(CODE_SPAN_SPLIT)
    .map((part) => {
      if (part.startsWith('```') || (part.startsWith('`') && part.endsWith('`'))) {
        return part;
      }
      return part.replace(HIGHLIGHT_SYNTAX, (_match, markText?: string, underlineText?: string) => markText ?? underlineText ?? _match);
    })
    .join('');
}

function escapeCell(value: string): string {
  return value.replaceAll('|', '\\|').replace(/\r?\n/g, ' ').trim();
}

export function formatPaperCitation(paper: Pick<Paper, 'title' | 'authors' | 'year' | 'journal' | 'doi'>): string {
  const parts: string[] = [paper.title];
  if (paper.authors) parts.push(paper.authors);
  const venue = [paper.journal, paper.year ? String(paper.year) : ''].filter(Boolean).join(' ');
  if (venue) parts.push(venue);
  if (paper.doi) parts.push(`DOI: ${paper.doi}`);
  return parts.join('\n');
}

export function formatSectionAnswerText(answer: SectionAnswer): string {
  const lines = [
    `#### ${answer.section_title}`,
    `**질문:** ${answer.question}`,
    answer.answer,
  ];
  if (answer.explanation.trim()) {
    lines.push('', answer.explanation.trim());
  }
  if (answer.source_refs.length > 0) {
    lines.push('', `${S.deepDive.sourceRefs}: ${answer.source_refs.join(', ')}`);
  }
  return stripHighlightSyntax(lines.join('\n'));
}

export function formatTransferCheckText(check: TransferCheck): string {
  const lines = [
    `#### ${check.item}`,
    `${S.deepDive.basis[check.condition_basis]}`,
    check.paper_condition,
    '',
    `**${S.deepDive.transferSuggestion}**`,
    check.check_before_transfer,
  ];
  if (check.source_refs.length > 0) {
    lines.push('', `${S.deepDive.sourceRefs}: ${check.source_refs.join(', ')}`);
  }
  return stripHighlightSyntax(lines.join('\n'));
}

export function formatDeepDiveText(data: Record<string, unknown>): string {
  const narrative = buildDeepDiveNarrative(data);
  const extensions = readSummaryExtensions(data);
  const parts: string[] = [];

  if (narrative.main) parts.push(narrative.main);
  if (extensions.kind === 'current') {
    if (extensions.sectionAnswers.length > 0) {
      parts.push(
        `### ${S.deepDive.answers}\n\n${extensions.sectionAnswers.map(formatSectionAnswerText).join('\n\n')}`,
      );
    }
    if (extensions.transferChecks.length > 0) {
      parts.push(
        `### ${S.deepDive.transfer}\n\n${extensions.transferChecks.map(formatTransferCheckText).join('\n\n')}`,
      );
    }
  }
  if (narrative.additional) {
    parts.push(`### ${S.deepDive.additional}\n\n${narrative.additional}`);
  }
  return stripHighlightSyntax(parts.join('\n\n'));
}

export function formatSynthesisSummaryText(synthesis: SynthesisResult): string {
  const lines = [synthesis.problem_sentence, synthesis.method_sentence].filter(Boolean);
  const metrics = synthesis.key_metrics.slice(0, 3);
  if (metrics.length > 0) {
    lines.push('', ...metrics.map((m) => `- **${m.label}:** ${formatMetricValue(m)}`));
  }
  return lines.join('\n');
}

const asText = (v: unknown): string =>
  typeof v === 'string'
    ? v.trim()
    : Array.isArray(v)
      ? v.filter((x): x is string => typeof x === 'string').join('\n')
      : '';

export function formatProblemBlockText(deepDive: Record<string, unknown> | null): string {
  if (!deepDive) return '';
  const asIs = asText(deepDive.as_is);
  const toBe = asText(deepDive.to_be);
  const solution = asText(deepDive.solution);
  const parts: string[] = [];
  if (asIs) parts.push(`**${S.synthesis.asIs}**\n${asIs}`);
  if (toBe) parts.push(`**${S.synthesis.toBe}**\n${toBe}`);
  if (solution) parts.push(`**${S.synthesis.solution}**\n${solution}`);
  return stripHighlightSyntax(parts.join('\n\n'));
}

export function formatReproductionRowsText(
  rows: ReadonlyArray<{ name: string; value: string; notes: string }>,
  showNotes: boolean,
): string {
  if (rows.length === 0) return '';
  const header = showNotes
    ? `| ${S.synthesis.parameter} | ${S.synthesis.value} | ${S.synthesis.notes} |`
    : `| ${S.synthesis.parameter} | ${S.synthesis.value} |`;
  const divider = showNotes ? '| --- | --- | --- |' : '| --- | --- |';
  const body = rows.map((row) =>
    showNotes
      ? `| ${escapeCell(row.name)} | ${escapeCell(row.value)} | ${escapeCell(row.notes)} |`
      : `| ${escapeCell(row.name)} | ${escapeCell(row.value)} |`,
  );
  return [header, divider, ...body].join('\n');
}

export function formatRecipeParametersMarkdown(
  parameters: readonly RecipeParameterRow[],
  evidence?: RecipeEvidence | null,
): string {
  if (parameters.length === 0) return '';
  const anchored = attachEvidence([...parameters], evidence ?? null);
  const lines = [
    `| ${S.analysis.md.paramNum} | ${S.analysis.md.paramName} | ${S.analysis.md.paramValue} | ${S.analysis.md.paramNotes} | ${S.recipe.evidence.column} |`,
    '| --- | --- | --- | --- | --- |',
    ...anchored.map(({ row, anchor }) => {
      const status = resolveDisplayStatus(anchor);
      const label = evidenceBadge(status).label;
      const target = evidenceTarget(anchor);
      const evidenceText = target
        ? target.kind === 'candidate'
          ? `${label} (후보 p.${target.page})`
          : `${label} (p.${target.page})`
        : label;
      return `| ${row.index + 1} | ${escapeCell(row.name || '-')} | ${escapeCell(formatMetricValue(row) || '-')} | ${escapeCell(row.notes || '')} | ${escapeCell(evidenceText)} |`;
    }),
  ];
  return lines.join('\n');
}

export function formatRecipeText(recipe: Recipe): string {
  const data = recipe.recipe as Record<string, unknown>;
  const title = typeof data.title === 'string' && data.title.trim() ? data.title.trim() : S.recipe.title;
  const objective = typeof data.objective === 'string' ? data.objective.trim() : '';
  const materials = Array.isArray(data.materials) ? data.materials.filter((m): m is string => typeof m === 'string') : [];
  const steps = Array.isArray(data.steps) ? data.steps.filter((s): s is string => typeof s === 'string') : [];
  const criticalNotes = Array.isArray(data.critical_notes)
    ? data.critical_notes.filter((n): n is string => typeof n === 'string')
    : [];
  const missingInfo = Array.isArray(data.missing_info)
    ? data.missing_info.filter((m): m is string => typeof m === 'string')
    : [];
  const parameters = parseRecipeParameters(data.parameters);

  const sections: string[] = [`## ${title}`];
  if (objective) sections.push(`**${S.recipe.objective}** ${objective}`);
  if (materials.length > 0) {
    sections.push(`### ${S.recipe.materials}\n${materials.map((m) => `- ${m}`).join('\n')}`);
  }
  if (parameters.length > 0) {
    sections.push(`### ${S.recipe.parameters}\n${formatRecipeParametersMarkdown(parameters, recipe.evidence ?? null)}`);
  }
  if (steps.length > 0) {
    sections.push(
      `### ${S.recipe.steps}\n${steps.map((s, i) => `${i + 1}. ${stripRecipeStepNumber(s)}`).join('\n')}`,
    );
  }
  if (criticalNotes.length > 0) {
    sections.push(`### ${S.recipe.criticalNotes}\n${criticalNotes.map((n) => `- ${n}`).join('\n')}`);
  }
  if (missingInfo.length > 0) {
    sections.push(`### ${S.recipe.missingInfo}\n${missingInfo.map((m) => `- ${m}`).join('\n')}`);
  }
  return sections.join('\n\n');
}

export function formatTableCardText(table: Table): string {
  const parts: string[] = [];
  const header = [
    table.table_num || 'Table',
    typeof table.page_number === 'number' ? `(p.${table.page_number})` : '',
  ]
    .filter(Boolean)
    .join(' ');
  parts.push(header);
  if (table.caption) parts.push(table.caption);
  if (table.markdown_text) parts.push(table.markdown_text);
  return parts.join('\n\n');
}

export function formatFigureText(figure: Figure, explanation?: string | null): string {
  const header = [
    figure.figure_num || 'Figure',
    typeof figure.page_number === 'number' ? `(p.${figure.page_number})` : '',
  ]
    .filter(Boolean)
    .join(' ');
  const parts: string[] = [header];
  if (figure.caption) parts.push(figure.caption);
  const body = explanation?.trim() || figure.detailed_explanation?.trim();
  if (body) parts.push(body);
  return parts.join('\n\n');
}

export function formatGlossaryText(entries: readonly GlossaryEntry[]): string {
  return entries
    .map((entry) => `- **${entry.symbol}**${entry.page !== null ? ` (p.${entry.page})` : ''}: ${entry.meaning}`)
    .join('\n');
}

export function formatPrerequisiteText(entry: PrerequisiteEntry): string {
  const lines = [`#### ${entry.name}`];
  if (entry.primer) lines.push(entry.primer);
  if (entry.why) lines.push(`${S.readingGuide.prerequisitesWhy} ${entry.why}`);
  return lines.join('\n');
}

export function formatGuideSectionText(section: GuideSection): string {
  const header = `#### ${section.title}${section.page !== null ? ` (p.${section.page})` : ''}`;
  return section.body ? `${header}\n\n${section.body}` : header;
}

export function formatReadingGuideText(guide: ReadingGuide): string {
  if (!guide.parsed) return guide.raw;
  const parts: string[] = [];
  if (guide.glossary.length > 0) {
    parts.push(`### ${S.readingGuide.glossaryTitle}\n\n${formatGlossaryText(guide.glossary)}`);
  }
  if (guide.prerequisites.length > 0) {
    parts.push(
      `### ${S.readingGuide.prerequisitesTitle}\n\n${guide.prerequisites.map(formatPrerequisiteText).join('\n\n')}`,
    );
  }
  if (guide.sections.length > 0) {
    parts.push(
      `### ${S.readingGuide.sectionsTitle}\n\n${guide.sections.map(formatGuideSectionText).join('\n\n')}`,
    );
  }
  return parts.join('\n\n');
}

const termScopeLabel = (entry: TerminologyEntry): string =>
  entry.scope === 'paper' ? '이 논문' : entry.scope === 'field' ? '분야 기본' : '기존 표기 사전';

export function formatTerminologyEntryText(entry: TerminologyEntry): string {
  const title = entry.korean ? `${entry.term} (${entry.korean})` : entry.term;
  const meta = [termScopeLabel(entry), entry.page !== null ? `p.${entry.page}` : ''].filter(Boolean).join(' · ');
  return `${title}: ${entry.definition}${meta ? ` [${meta}]` : ''}`;
}

export function formatTerminologyListText(terms: readonly TerminologyEntry[]): string {
  return terms.map((entry) => `- ${formatTerminologyEntryText(entry)}`).join('\n');
}

export function formatTerminologyComparisonText(terms: readonly TerminologyEntry[]): string {
  if (terms.length === 0) return '';
  const header = `| 항목 | ${terms.map((t) => escapeCell(t.term)).join(' | ')} |`;
  const divider = `| --- | ${terms.map(() => '---').join(' | ')} |`;
  const rows = [
    `| 한국어 뜻 | ${terms.map((t) => escapeCell(t.korean || '설명 참고')).join(' | ')} |`,
    `| 설명 | ${terms.map((t) => escapeCell(t.definition)).join(' | ')} |`,
    `| 범위 | ${terms.map((t) => escapeCell(termScopeLabel(t))).join(' | ')} |`,
    `| 원문 | ${terms.map((t) => (t.page !== null ? `p.${t.page}` : '페이지 미확인')).join(' | ')} |`,
  ];
  return [header, divider, ...rows].join('\n');
}

export function formatReviewPartText(part: ReviewMapPart): string {
  const lines = [`#### ${part.title}${typeof part.page === 'number' ? ` (p.${part.page})` : ''}`];
  if (part.subfield) lines.push(part.subfield);
  if (part.summary?.trim()) lines.push(`**${S.reviewMap.summary}**\n${part.summary.trim()}`);
  if (part.development?.trim()) lines.push(`**${S.reviewMap.development}**\n${part.development.trim()}`);
  if (part.takeaway?.trim()) lines.push(`**${S.reviewMap.takeaway}**\n${part.takeaway.trim()}`);
  return lines.join('\n\n');
}

export function formatReviewMapText(reviewMap: ReviewMap): string {
  const parts: string[] = [];
  if (reviewMap.field_overview?.trim()) {
    parts.push(`### ${S.reviewMap.fieldTitle}\n\n${reviewMap.field_overview.trim()}`);
  }
  if (Array.isArray(reviewMap.parts) && reviewMap.parts.length > 0) {
    parts.push(`### ${S.reviewMap.partsTitle}\n\n${reviewMap.parts.map(formatReviewPartText).join('\n\n')}`);
  }
  if (Array.isArray(reviewMap.future_directions) && reviewMap.future_directions.length > 0) {
    parts.push(
      `### ${S.reviewMap.futureTitle}\n\n${reviewMap.future_directions
        .map((item) => `- **${S.reviewMap.need}:** ${item.need}\n  **${S.reviewMap.research}:** ${item.research}`)
        .join('\n')}`,
    );
  }
  if (Array.isArray(reviewMap.reading_paths) && reviewMap.reading_paths.length > 0) {
    parts.push(
      `### ${S.reviewMap.pathsTitle}\n\n${reviewMap.reading_paths
        .map(
          (path) =>
            `#### ${path.goal}\n${(Array.isArray(path.order) ? path.order : [])
              .map((title, idx) => `${idx + 1}. ${title}`)
              .join('\n')}`,
        )
        .join('\n\n')}`,
    );
  }
  return parts.join('\n\n');
}

export interface ExperimentPlanCopyContent {
  title?: string;
  objective?: string;
  equipment_checklist?: Array<{ name: string; specification?: string; essential?: boolean }>;
  materials_checklist?: Array<{ name: string; purity?: string; supplier?: string; quantity?: string; essential?: boolean }>;
  procedure_steps?: Array<{ step: number; title: string; description: string; duration?: string; critical_params?: string[] }>;
  warnings?: Array<{ type: string; severity: string; message: string }>;
  mentor_comments?: string[];
}

export function formatExperimentPlanText(content: ExperimentPlanCopyContent): string {
  const sections: string[] = [];
  if (content.title) sections.push(`## ${content.title}`);
  if (content.objective) sections.push(content.objective);
  if (content.warnings?.length) {
    sections.push(
      `### 주의사항\n${content.warnings.map((w) => `- [${w.severity}] ${w.type}: ${w.message}`).join('\n')}`,
    );
  }
  if (content.equipment_checklist?.length) {
    sections.push(
      `### 장비 체크리스트\n${content.equipment_checklist
        .map((eq) => `- ${eq.name}${eq.specification ? ` — ${eq.specification}` : ''}${eq.essential ? ' (필수)' : ''}`)
        .join('\n')}`,
    );
  }
  if (content.materials_checklist?.length) {
    sections.push(
      [
        '### 재료/시약 체크리스트',
        '| 재료 | 순도 | 필요량 | 공급처 |',
        '| --- | --- | --- | --- |',
        ...content.materials_checklist.map(
          (m) =>
            `| ${escapeCell(`${m.name}${m.essential ? ' *' : ''}`)} | ${escapeCell(m.purity || '-')} | ${escapeCell(m.quantity || '-')} | ${escapeCell(m.supplier || '-')} |`,
        ),
      ].join('\n'),
    );
  }
  if (content.procedure_steps?.length) {
    sections.push(
      `### 실험 절차\n${content.procedure_steps
        .map((s) => {
          const head = `${s.step}. **${s.title}**${s.duration ? ` (${s.duration})` : ''}`;
          const params = s.critical_params?.length ? `\n   - 주요 파라미터: ${s.critical_params.join(', ')}` : '';
          return `${head}\n   ${s.description}${params}`;
        })
        .join('\n')}`,
    );
  }
  if (content.mentor_comments?.length) {
    sections.push(`### 사수의 한마디\n${content.mentor_comments.map((c) => `> ${c}`).join('\n')}`);
  }
  return sections.join('\n\n');
}

export function formatChatTranscriptText(items: readonly DiscussionItem[]): string {
  return items
    .filter((item) => item.kind !== 'reset' && item.content.trim().length > 0)
    .map((item) => `${item.kind === 'user' ? '사용자' : '사수'}: ${item.content}`)
    .join('\n\n');
}
