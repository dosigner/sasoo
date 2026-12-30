import { Fragment, useEffect, useId, useMemo, useRef, useState } from 'react';
import { Markdown, type MarkdownCitationOptions } from './Markdown';
import { SUMMARY_EMPHASIS_LIMITS, SECONDARY_EMPHASIS_LIMITS } from '@/lib/rehypeHighlightMark';
import { buildDeepDiveNarrative, readInputCoverage, readSummaryExtensions } from '@/lib/summaryContent';
import { S } from '@/lib/strings';
import { focusReadingTarget } from '@/lib/readingNavigation';
import { detectCitations } from '@/lib/citations';
import { withRoJosa } from '@/lib/josa';
import { CopyButton } from '@/components/ui';
import { formatDeepDiveText, formatSectionAnswerText, formatTransferCheckText } from '@/lib/copyFormatters';

interface DeepDiveSummaryProps {
  readonly data: Record<string, unknown>;
  readonly citations?: MarkdownCitationOptions;
}

function SourceReferences({ refs, citations }: {
  readonly refs: readonly string[];
  readonly citations?: MarkdownCitationOptions;
}) {
  return (
    <div data-summary-sources className="mt-2 flex flex-wrap items-baseline gap-x-1.5 text-xs text-fg-muted">
      <span className="shrink-0">{S.deepDive.sourceRefs}</span>
      <p className="m-0 inline text-xs text-fg-muted">{refs.map((ref, index) => {
        const match = detectCitations(ref).find((candidate) =>
          candidate.start === 0 && candidate.end === ref.length && candidate.type !== 'page',
        );
        return (
          <Fragment key={index}>
            {index > 0 && ', '}
            {match && citations && citations.isAllowed?.(match) ? (
              <button
                type="button"
                className="citation-chip"
                title={`${withRoJosa(ref)} 이동`}
                onClick={() => citations.onClick({ type: match.type, n: match.n })}
              >{ref}</button>
            ) : ref}
          </Fragment>
        );
      })}</p>
    </div>
  );
}

export function DeepDiveSummary({ data, citations }: DeepDiveSummaryProps) {
  const extensions = readSummaryExtensions(data);
  const narrative = buildDeepDiveNarrative(data);
  const coverage = readInputCoverage(data);
  const coverageCopy = S.deepDive.coverage[coverage.kind];
  const articleRef = useRef<HTMLElement>(null);
  const navRef = useRef<HTMLElement>(null);
  const [currentSection, setCurrentSection] = useState('main');
  const id = useId();
  const sourceCitations = useMemo<MarkdownCitationOptions | undefined>(() => citations && ({
    onClick: citations.onClick,
    isAllowed: (target) => target.type !== 'page' && (citations.isAllowed?.(target) ?? false),
  }), [citations]);
  const links = [
    ['main', S.deepDive.main], ['answers', S.deepDive.answersLink], ['transfer', S.deepDive.transferLink],
  ] as const;

  useEffect(() => {
    const panel = articleRef.current?.closest<HTMLElement>('[data-analysis-scroll]');
    if (!panel) return;
    const updateCurrentSection = () => {
      const threshold = panel.getBoundingClientRect().top + (navRef.current?.getBoundingClientRect().height ?? 0) + 28;
      let current = 'main';
      for (const [target] of links) {
        const element = articleRef.current?.querySelector<HTMLElement>(`[data-summary-anchor="${target}"]`);
        if (element && element.getBoundingClientRect().top <= threshold) current = target;
      }
      setCurrentSection(current);
    };
    panel.addEventListener('scroll', updateCurrentSection, { passive: true });
    window.addEventListener('resize', updateCurrentSection);
    updateCurrentSection();
    return () => {
      panel.removeEventListener('scroll', updateCurrentSection);
      window.removeEventListener('resize', updateCurrentSection);
    };
  }, [extensions.kind]);

  return (
    <article className="reading-prose" ref={articleRef} data-deep-dive-summary>
      <nav ref={navRef} aria-label={S.deepDive.navigation} className="sticky top-0 z-10 -mx-2 mb-6 flex flex-wrap items-center gap-x-5 gap-y-1 border-b border-border/50 bg-surface px-2 py-2 text-sm">
        {links.filter(([target]) => target === 'main' || extensions.kind === 'current').map(([target, label]) => (
          <button
            key={target}
            type="button"
            data-summary-link={target}
            aria-current={currentSection === target ? 'location' : undefined}
            className={`inline-flex min-h-8 items-center border-b-2 transition-colors focus-visible:outline-2 focus-visible:outline-accent ${
              currentSection === target
                ? 'border-accent font-semibold text-fg'
                : 'border-transparent text-fg-secondary hover:text-fg'
            }`}
            onClick={() => {
              const element = articleRef.current?.querySelector<HTMLElement>(`[data-summary-anchor="${target}"]`);
              if (element) {
                focusReadingTarget(element);
                setCurrentSection(target);
              }
            }}
          >
            {label}
          </button>
        ))}
        <CopyButton
          text={() => formatDeepDiveText(data)}
          label="심층 분석 전체 복사"
          textLabel="전체 복사"
          size="xs"
          className="ml-auto self-center"
        />
      </nav>
      {data.skipped !== true && (
        <aside
          data-summary-coverage={coverage.kind}
          role={coverage.kind === 'partial' ? 'alert' : 'status'}
          aria-label={coverageCopy.title}
          className={coverage.kind === 'partial'
            ? 'mb-4 rounded-control border border-warning/30 bg-warning/10 px-4 py-3 text-sm text-fg'
            : 'mb-4 text-sm text-fg-secondary'}
        >
          <p className="font-semibold">{coverageCopy.title}</p>
          <p>{coverageCopy.description}</p>
          {'missing' in coverage && coverage.missing.length > 0 && (
            <ul>{coverage.missing.map((missing, index) => <li key={index}>{missing}</li>)}</ul>
          )}
          {coverage.kind === 'partial' && coverage.missing.length === 0 && <p>{S.deepDive.unknownMissing}</p>}
        </aside>
      )}
      <section id={`${id}-main`} data-summary-anchor="main" tabIndex={-1} aria-label={S.deepDive.main} className="scroll-mt-16">
        <Markdown headingAnchors codeTools citations={citations} emphasisLimits={SUMMARY_EMPHASIS_LIMITS}>{narrative.main}</Markdown>
      </section>

      {extensions.kind === 'legacy' && data.skipped !== true && <p className="text-sm text-fg-secondary">{S.deepDive.legacy}</p>}
      {extensions.kind === 'invalid' && <p role="alert" className="text-danger">{extensions.message}</p>}
      {extensions.kind === 'current' && (
        <>
          <section className="reading-section-block" aria-labelledby={`${id}-answers`}>
            <h3 id={`${id}-answers`} data-summary-anchor="answers" tabIndex={-1} className="reading-section-title scroll-mt-16">{S.deepDive.answers}</h3>
            {extensions.sectionAnswers.length === 0 && <p data-summary-empty className="mt-3 text-sm text-fg-muted">{S.deepDive.empty}</p>}
            {extensions.sectionAnswers.length > 0 && (
              <div className="reading-hairline-list">
                {extensions.sectionAnswers.map((answer, index) => (
                  <article key={index} data-summary-answer={index} className="reading-hairline-row">
                    <div className="flex items-baseline justify-between gap-2">
                      <h4 tabIndex={-1} className="m-0 min-w-0 flex-1 text-xs font-medium text-fg-muted">{answer.section_title}</h4>
                      <CopyButton
                        text={() => formatSectionAnswerText(answer)}
                        label={`${answer.section_title} 복사`}
                        size="xs"
                      />
                    </div>
                    <div className="mt-1 mb-1.5 font-semibold text-fg"><Markdown codeTools citations={sourceCitations} emphasisLimits={SECONDARY_EMPHASIS_LIMITS}>{answer.question}</Markdown></div>
                    <Markdown codeTools citations={sourceCitations} emphasisLimits={SECONDARY_EMPHASIS_LIMITS}>{answer.answer}</Markdown>
                    <details className="reading-details mt-2">
                      <summary className="focus-visible:outline-2 focus-visible:outline-accent">
                        {S.deepDive.explanation}
                      </summary>
                      <div className="reading-details-body">
                        {answer.explanation && <Markdown codeTools citations={sourceCitations} emphasisLimits={SECONDARY_EMPHASIS_LIMITS}>{answer.explanation}</Markdown>}
                        <SourceReferences refs={answer.source_refs} citations={sourceCitations} />
                      </div>
                    </details>
                  </article>
                ))}
              </div>
            )}
          </section>
          <section className="reading-section-block" aria-labelledby={`${id}-transfer`}>
            <h3 id={`${id}-transfer`} data-summary-anchor="transfer" tabIndex={-1} className="reading-section-title scroll-mt-16">{S.deepDive.transfer}</h3>
            {extensions.transferChecks.length === 0 && <p data-summary-empty className="mt-3 text-sm text-fg-muted">{S.deepDive.empty}</p>}
            {extensions.transferChecks.length > 0 && (
              <div className="reading-hairline-list">
                {extensions.transferChecks.map((check, index) => (
                  <article key={index} className="reading-hairline-row">
                    <div className="flex flex-wrap items-baseline justify-between gap-2">
                      <h4 className="m-0 min-w-0 flex-1 text-base font-semibold leading-snug text-fg">{check.item}</h4>
                      <div className="flex shrink-0 items-center gap-3">
                        <span className={`reading-basis-label reading-basis-${check.condition_basis}`}>
                          {S.deepDive.basis[check.condition_basis]}
                        </span>
                        <CopyButton
                          text={() => formatTransferCheckText(check)}
                          label={`${check.item} 복사`}
                          size="xs"
                        />
                      </div>
                    </div>
                    <div className="mt-1.5">
                      <Markdown codeTools citations={sourceCitations} emphasisLimits={SECONDARY_EMPHASIS_LIMITS}>{check.paper_condition}</Markdown>
                    </div>
                    <div className="mt-2.5">
                      <p className="mb-1 text-xs font-semibold text-fg-secondary">→ {S.deepDive.transferSuggestion}</p>
                      <Markdown codeTools emphasisLimits={SECONDARY_EMPHASIS_LIMITS}>{check.check_before_transfer}</Markdown>
                    </div>
                    {check.source_refs.length > 0 && (
                      <SourceReferences refs={check.source_refs} citations={sourceCitations} />
                    )}
                  </article>
                ))}
              </div>
            )}
          </section>
        </>
      )}
      {narrative.additional && (
        <details data-summary-additional className="reading-details reading-section-block">
          <summary className="text-sm font-semibold text-fg focus-visible:outline-2 focus-visible:outline-accent">
            {S.deepDive.additional}
          </summary>
          <div className="reading-details-body">
            <Markdown headingAnchors codeTools citations={citations} emphasisLimits={SECONDARY_EMPHASIS_LIMITS}>{narrative.additional}</Markdown>
          </div>
        </details>
      )}
    </article>
  );
}
