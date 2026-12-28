import { useId, useMemo, useState, type ReactNode } from 'react';

import { Markdown } from '@/components/Markdown';
import { AppIcon } from '@/components/icons';
import { ContentState, CopyButton, Modal } from '@/components/ui';
import {
  formatGlossaryText,
  formatGuideSectionText,
  formatPrerequisiteText,
  formatReadingGuideText,
} from '@/lib/copyFormatters';
import { useSharedReadingGuide } from '@/lib/readingGuideContext';
import { S } from '@/lib/strings';
import { findSectionAnswerIndex, type SectionAnswer } from '@/lib/summaryContent';
import {
  glossarySearchTerm,
  type GlossaryEntry,
  type GuideSection,
  type PrerequisiteEntry,
} from '@/lib/readingGuide';

// 표기 사전 한 줄은 버튼 안에 들어가므로 문단 태그를 벗기고 인라인(수식 포함)으로만 그린다.
const INLINE_MARKDOWN = { p: ({ children }: { children?: ReactNode }) => <>{children}</> };

interface ReadingGuideTabProps {
  paperId: string | null;
  generationSupported?: boolean;
  generationUnavailableReason?: string;
  onJumpToPage?: (page: number) => void;
  onSearchInPdf?: (term: string, page: number | null) => void;
  sectionAnswers?: readonly SectionAnswer[];
  onOpenSummary?: (answerIndex: number | null) => void;
}

function formatCreatedAt(createdAt: number): string {
  return new Date(createdAt).toLocaleDateString('ko-KR', {
    year: 'numeric',
    month: 'long',
    day: 'numeric',
  });
}

function levelLabelOf(level: string | null | undefined): string | null {
  if (!level) return null;
  const levels = S.levels as Record<string, { label: string } | undefined>;
  return levels[level]?.label ?? null;
}

function SectionTitle({ title, hint, action }: { title: string; hint?: string; action?: ReactNode }) {
  return (
    <div className="mb-2 flex flex-wrap items-baseline gap-2">
      <h3 className="font-semibold text-fg">{title}</h3>
      {hint && <span className="text-sm font-normal text-fg-muted">{hint}</span>}
      {action && <div className="ml-auto self-center">{action}</div>}
    </div>
  );
}

function GlossaryList({
  entries,
  onJumpToPage,
  onSearchInPdf,
}: {
  entries: GlossaryEntry[];
  onJumpToPage?: (page: number) => void;
  onSearchInPdf?: (term: string, page: number | null) => void;
}) {
  const [filter, setFilter] = useState('');
  const visible = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    if (!needle) return entries;
    return entries.filter(
      (entry) =>
        entry.symbol.toLowerCase().includes(needle) ||
        entry.meaning.toLowerCase().includes(needle),
    );
  }, [entries, filter]);

  return (
    <section>
      <SectionTitle
        title={S.readingGuide.glossaryTitle}
        hint={S.readingGuide.glossaryHint}
        action={visible.length > 0 ? (
          <CopyButton text={() => formatGlossaryText(visible)} label="표기 사전 복사" size="xs" />
        ) : undefined}
      />
      <input
        type="search"
        value={filter}
        onChange={(event) => setFilter(event.target.value)}
        placeholder={S.readingGuide.glossaryFilter}
        aria-label={S.readingGuide.glossaryFilter}
        className="input min-h-8 py-1.5 text-sm"
      />
      {visible.length === 0 ? (
        <p className="mt-3 text-fg-muted">{S.readingGuide.glossaryEmpty}</p>
      ) : (
        <ul className="mt-2 list-none pl-0">
          {visible.map((entry, index) => {
            const term = glossarySearchTerm(entry.symbol);
            const canJump = term !== null || entry.page !== null;
            return (
              <li key={`${entry.symbol}-${index}`} className="group flex items-start gap-1">
                <button
                  type="button"
                  disabled={!canJump}
                  onClick={() => {
                    if (term) onSearchInPdf?.(term, entry.page);
                    else if (entry.page !== null) onJumpToPage?.(entry.page);
                  }}
                  className="flex min-h-8 min-w-0 flex-1 flex-wrap items-baseline gap-x-3 gap-y-1 px-2 py-1.5 text-left transition-colors duration-150 hover:bg-surface-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent disabled:cursor-default disabled:hover:bg-transparent"
                  style={{ borderRadius: 'var(--radius-control)' }}
                >
                  <span className="max-w-full font-mono text-sm font-semibold text-fg">
                    <Markdown terminology={false} components={INLINE_MARKDOWN}>{entry.symbol}</Markdown>
                  </span>
                  <span className="min-w-0 flex-1 font-normal text-fg">
                    <Markdown terminology={false} components={INLINE_MARKDOWN}>{entry.meaning}</Markdown>
                  </span>
                  {entry.page !== null && (
                    <span className="shrink-0 text-sm text-fg-muted tabular-nums">
                      {S.readingGuide.pageLabel(entry.page)}
                    </span>
                  )}
                </button>
                <CopyButton
                  text={`${entry.symbol}: ${entry.meaning}`}
                  label={`${entry.symbol} 복사`}
                  size="xs"
                  revealOnHover
                  className="mt-1"
                />
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

function PrerequisiteCards({ entries }: { entries: PrerequisiteEntry[] }) {
  return (
    <section>
      <SectionTitle title={S.readingGuide.prerequisitesTitle} />
      <div className="space-y-2">
        {entries.map((entry, index) => (
          <article
            key={`${entry.name}-${index}`}
            className="border border-border/45 bg-surface/40 px-3.5 py-3"
            style={{ borderRadius: 'var(--radius-surface)' }}
          >
            <div className="flex items-start justify-between gap-2">
              <h4 className="min-w-0 flex-1 font-semibold text-fg">{entry.name}</h4>
              <CopyButton text={() => formatPrerequisiteText(entry)} label={`${entry.name} 복사`} size="xs" />
            </div>
            {entry.primer && (
              <p className="mt-1.5 font-normal text-fg">
                {entry.primer}
              </p>
            )}
            {entry.why && (
              <p className="mt-1.5 text-fg">
                <span className="font-medium">{S.readingGuide.prerequisitesWhy}</span> {entry.why}
              </p>
            )}
          </article>
        ))}
      </div>
    </section>
  );
}

function SectionAccordion({
  sections,
  onJumpToPage,
  sectionAnswers = [],
  onOpenSummary,
}: {
  sections: GuideSection[];
  onJumpToPage?: (page: number) => void;
  sectionAnswers?: readonly SectionAnswer[];
  onOpenSummary?: (answerIndex: number | null) => void;
}) {
  return (
    <section>
      <SectionTitle title={S.readingGuide.sectionsTitle} />
      <div
        className="border border-border/45 bg-surface/40 px-3.5"
        style={{ borderRadius: 'var(--radius-surface)' }}
      >
        {sections.map((section, index) => {
          const page = section.page;
          const answerIndex = findSectionAnswerIndex(section.title, sectionAnswers);
          return (
            <details
              key={`${section.title}-${index}`}
              className="group/guide border-b border-border/45 last:border-b-0"
            >
              <summary className="flex min-h-8 cursor-pointer list-none items-center justify-between gap-2 py-2.5 focus-visible:outline-2 focus-visible:outline-accent [&::-webkit-details-marker]:hidden">
                <span className="min-w-0 font-semibold text-fg">{section.title}</span>
                <span className="flex shrink-0 items-center gap-1.5">
                  <CopyButton
                    text={() => formatGuideSectionText(section)}
                    label={`${section.title} 복사`}
                    size="xs"
                    preventDefault
                  />
                  {page !== null && (
                    <button
                      type="button"
                      title={S.readingGuide.pageJump(page)}
                      onClick={(event) => {
                        // summary 안의 클릭은 기본 동작이 아코디언 토글이라 막는다.
                        event.preventDefault();
                        event.stopPropagation();
                        onJumpToPage?.(page);
                      }}
                      className="min-h-8 px-1.5 py-0.5 text-sm text-fg-muted tabular-nums transition-colors duration-150 hover:text-accent focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent"
                      style={{ borderRadius: 'var(--radius-control)' }}
                    >
                      {S.readingGuide.pageLabel(page)}
                    </button>
                  )}
                  <AppIcon name="chevron-down" className="h-3.5 w-3.5 text-fg-muted group-open/guide:rotate-180" />
                </span>
              </summary>
              {section.body && (
                <div className="pb-1 [&_p:last-child]:mb-0">
                  <Markdown codeTools>{section.body}</Markdown>
                </div>
              )}
              {onOpenSummary && (
                <button
                  type="button"
                  onClick={() => onOpenSummary(answerIndex)}
                  className="mb-2 inline-flex min-h-8 items-center text-sm text-accent hover:underline focus-visible:outline-2 focus-visible:outline-accent"
                >
                  {answerIndex === null ? S.readingGuide.openSummary : S.readingGuide.openAnswer}
                </button>
              )}
            </details>
          );
        })}
      </div>
    </section>
  );
}

export default function ReadingGuideTab({
  paperId,
  generationSupported = true,
  generationUnavailableReason,
  onJumpToPage,
  onSearchInPdf,
  sectionAnswers,
  onOpenSummary,
}: ReadingGuideTabProps) {
  const { status, guide, meta, streamText, error, errorType, reload, levelMismatch, generate, cancel } =
    useSharedReadingGuide();
  const [confirmOpen, setConfirmOpen] = useState(false);
  const unavailableReasonId = useId();
  const unavailableCopy =
    generationUnavailableReason
    ?? '현재 실행 환경에서는 새 읽기 안내를 만들 수 없어 버튼이 비활성화되어 있어요. 저장된 안내가 있으면 그대로 볼 수 있어요.';

  const isRegenerate = Boolean(guide);
  const confirmModal = (
    <Modal open={confirmOpen} onClose={() => setConfirmOpen(false)} title={isRegenerate ? S.readingGuide.regenerateTitle : S.readingGuide.confirmTitle}>
      <h3 className="mb-2 text-lg font-semibold text-fg">
        {isRegenerate ? S.readingGuide.regenerateTitle : S.readingGuide.confirmTitle}
      </h3>
      <div className="mb-4 space-y-1 text-sm text-fg-muted">
        {isRegenerate && <p>{S.readingGuide.regenerateNotice}</p>}
        <p>{S.readingGuide.costNotice}</p>
      </div>
      <div className="flex gap-2">
        <button
          type="button"
          disabled={!generationSupported}
          onClick={() => {
            setConfirmOpen(false);
            void generate();
          }}
          className="btn-primary flex-1 py-2 text-sm"
        >
          {S.readingGuide.confirmCta}
        </button>
        <button
          type="button"
          onClick={() => setConfirmOpen(false)}
          className="btn-ghost flex-1 py-2 text-sm"
        >
          {S.readingGuide.close}
        </button>
      </div>
    </Modal>
  );

  if (status === 'loading') {
    return (
      <ContentState
        icon={(props) => <AppIcon name="library" {...props} />}
        title={S.readingGuide.loading}
        loading
        tone="muted"
      />
    );
  }

  if (status === 'generating') {
    return (
      <div className="reading-prose space-y-4">
        <div className="flex items-center justify-between gap-3">
          <span className="animate-fade-in"><span className="shimmer-label text-xs font-medium">{S.readingGuide.generating}</span></span>
          <button type="button" onClick={cancel} className="btn-ghost px-2.5 py-1 text-2xs">
            {S.readingGuide.cancel}
          </button>
        </div>
        {streamText && (
          <div>
            <Markdown codeTools>{streamText}</Markdown>
          </div>
        )}
      </div>
    );
  }

  if (status === 'error') {
    return (
      <>
        {confirmModal}
        <ContentState
          icon={(props) => <AppIcon name="error" {...props} />}
          title={S.readingGuide.errorTitle}
          description={error ?? undefined}
          actionLabel={S.readingGuide.retry}
          onAction={errorType === 'load' ? reload : () => setConfirmOpen(true)}
          tone="error"
        />
      </>
    );
  }

  if (status === 'empty' || !guide) {
    return (
      <>
        {confirmModal}
        <div className="workbench-tab-heading">
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <AppIcon name="library" className="h-4 w-4 text-accent" />
              <h3 className="text-lg font-semibold text-fg">{S.readingGuide.title}</h3>
            </div>
            <p className="mt-1 text-sm text-fg-secondary">{S.readingGuide.intro}</p>
          </div>
          <button
            type="button"
            onClick={() => setConfirmOpen(true)}
            disabled={!paperId || !generationSupported}
            aria-describedby={!generationSupported ? unavailableReasonId : undefined}
            title={!generationSupported ? unavailableCopy : undefined}
            className="btn-primary h-8 shrink-0 px-3 text-xs"
          >
            {S.readingGuide.generate}
          </button>
        </div>
        <div className="workbench-empty-state mt-4 gap-2">
          <AppIcon name="library" className="h-7 w-7 text-accent" />
          <p className="text-sm font-medium text-fg">{S.readingGuide.emptyTitle}</p>
          <p
            id={!generationSupported ? unavailableReasonId : undefined}
            className="max-w-sm text-xs leading-relaxed text-fg-muted"
          >
            {generationSupported ? S.readingGuide.costNotice : unavailableCopy}
          </p>
        </div>
      </>
    );
  }

  const metaLine = meta
    ? S.readingGuide.metaLine(
        formatCreatedAt(meta.createdAt),
        levelLabelOf(meta.level),
        meta.costUsd !== null ? `$${meta.costUsd.toFixed(3)}` : null,
      )
    : null;

  return (
    <div className="space-y-5">
      {confirmModal}

      <div className="workbench-tab-heading">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <AppIcon name="library" className="h-4 w-4 text-accent" />
            <h3 className="text-lg font-semibold text-fg">{S.readingGuide.title}</h3>
          </div>
          <p className="mt-1 text-xs text-fg-muted">{S.readingGuide.intro}</p>
          {metaLine && (
            <p className="text-xs text-fg-muted">
              {metaLine}
              {levelMismatch && (
                <span className="ml-2 text-fg-secondary">{S.readingGuide.levelMismatch}</span>
              )}
            </p>
          )}
          {!guide.parsed && (
            <p className="text-2xs text-fg-muted">{S.readingGuide.rawFallback}</p>
          )}
          {!generationSupported && (
            <p id={unavailableReasonId} className="mt-1 text-xs text-fg-muted">
              {unavailableCopy}
            </p>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <CopyButton
            text={() => formatReadingGuideText(guide)}
            label="읽기 안내 전체 복사"
            textLabel="복사"
          />
          <button
            type="button"
            onClick={() => setConfirmOpen(true)}
            disabled={!generationSupported}
            aria-describedby={!generationSupported ? unavailableReasonId : undefined}
            title={!generationSupported ? unavailableCopy : undefined}
            className="btn-ghost h-8 shrink-0 px-2.5 text-2xs"
          >
            {S.readingGuide.regenerate}
          </button>
        </div>
      </div>

      <div className="reading-prose space-y-5">
      {!guide.parsed ? (
        <div>
          <Markdown codeTools>{guide.raw}</Markdown>
        </div>
      ) : (
        <>
          {guide.glossary.length > 0 && (
            <GlossaryList
              entries={guide.glossary}
              onJumpToPage={onJumpToPage}
              onSearchInPdf={onSearchInPdf}
            />
          )}
          {guide.prerequisites.length > 0 && (
            <PrerequisiteCards entries={guide.prerequisites} />
          )}
          {guide.sections.length > 0 && (
            <SectionAccordion
              sections={guide.sections}
              onJumpToPage={onJumpToPage}
              sectionAnswers={sectionAnswers}
              onOpenSummary={onOpenSummary}
            />
          )}
        </>
      )}
      </div>
    </div>
  );
}
