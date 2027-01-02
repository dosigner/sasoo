import { useMemo, useState } from 'react';
import type {
  FlowMiniWidget,
  FlowQuizWidget,
  FlowSliderFormulaWidget,
  FlowStepperWidget,
} from '@/lib/flowExplorerTypes';
import { FlowText } from './FlowText';

function SliderFormulaView({ widget }: { widget: FlowSliderFormulaWidget }) {
  const [values, setValues] = useState<Record<string, number>>(() => {
    const init: Record<string, number> = {};
    for (const inp of widget.inputs) init[inp.id] = inp.defaultValue;
    return init;
  });

  const computed = useMemo(() => {
    if (widget.preset === 'ot_interpolation') {
      const t = values.t ?? 0.5;
      const x0 = values.x0 ?? -0.8;
      const x1 = values.x1 ?? 0.6;
      const smin = values.smin ?? 0.01;
      const xt = (1 - (1 - smin) * t) * x0 + t * x1;
      const ut = x1 - (1 - smin) * x0;
      const toX = (tt: number) => 60 + tt * 360;
      const toY = (v: number) => 160 - Math.max(-2.2, Math.min(2.2, v)) * 52;
      const yStart = toY(x0);
      const yEnd = toY(x1 + smin * x0);
      const px = toX(t);
      const py = toY(xt);
      // Curved reference (conceptual VP diffusion bend)
      const curvePts = Array.from({ length: 21 }, (_, idx) => {
        const u = idx / 20;
        const alpha = Math.sin((u * Math.PI) / 2);
        const sigma = Math.cos((u * Math.PI) / 2);
        const yv = alpha * x1 + sigma * x0;
        return `${toX(u).toFixed(1)},${toY(yv).toFixed(1)}`;
      }).join(' ');

      return {
        svg: (
          <svg viewBox="0 0 460 310" role="img" aria-label="OT 직선 경로와 위치 시각화">
            <rect x="40" y="28" width="396" height="244" rx="10" fill="var(--fe-paper)" stroke="var(--fe-hair)" />
            <line x1="60" y1={toY(0)} x2="420" y2={toY(0)} stroke="var(--fe-hair)" strokeDasharray="5 5" />
            <polyline points={curvePts} fill="none" stroke="var(--fe-ink2)" strokeWidth="2" strokeDasharray="6 5" opacity="0.65" />
            <line x1={toX(0)} y1={yStart} x2={toX(1)} y2={yEnd} stroke="var(--fe-d)" strokeWidth="4" strokeLinecap="round" />
            <line x1={px} y1="66" x2={px} y2="232" stroke="var(--fe-ink2)" strokeWidth="1.5" strokeDasharray="4 4" />
            <circle cx={toX(0)} cy={yStart} r="7" fill="var(--fe-paper)" stroke="var(--fe-d)" strokeWidth="2.5" />
            <circle cx={toX(1)} cy={yEnd} r="7" fill="var(--fe-paper)" stroke="var(--fe-output-d)" strokeWidth="2.5" />
            <circle cx={px} cy={py} r="9" fill="var(--fe-d)" />
            <text x="60" y="294" fontSize="13" fill="var(--fe-ink2)">t = 0 (x₀)</text>
            <text x="366" y="294" fontSize="13" fill="var(--fe-ink2)">t = 1 (x₁)</text>
            <text x="64" y="52" fontSize="12.5" fill="var(--fe-d)" fontWeight="650">실선: OT 직선 경로</text>
            <text x="215" y="52" fontSize="12.5" fill="var(--fe-ink2)">점선: 곡선 확산 경로 비교</text>
            <text x="64" y="254" fontSize="13.5" fill="var(--fe-ink)" fontFamily="monospace">
              x_t = {xt.toFixed(3)} · u_t = {ut >= 0 ? `+${ut.toFixed(3)}` : ut.toFixed(3)}
            </text>
          </svg>
        ),
        verdictTitle: `t = ${t.toFixed(2)}에서 위치 x_t = ${xt.toFixed(3)}`,
        verdictBody: `목표 속도 u_t = ${ut.toFixed(3)}로 t가 바뀌어도 속도가 일정해요. 그래서 신경망 학습 분산이 낮아집니다.`,
        bad: false,
      };
    }

    if (widget.preset === 'ode_nfe_tradeoff') {
      const nfe = Math.max(4, values.nfe ?? 20);
      const curv = values.curv ?? 0.2;
      // 2D toy curve: exact y(t) = t + curv * sin(pi * t), Euler integration vs exact
      const exactPts: string[] = [];
      for (let i = 0; i <= 40; i++) {
        const u = i / 40;
        const x = 60 + u * 350;
        const y = 240 - (u + curv * 0.45 * Math.sin(Math.PI * u)) * 145;
        exactPts.push(`${x.toFixed(1)},${y.toFixed(1)}`);
      }
      const steps = Math.min(20, Math.max(3, Math.round(nfe / 4)));
      const dt = 1 / steps;
      const eulerPts: string[] = [];
      let yNum = 0;
      for (let i = 0; i <= steps; i++) {
        const u = i * dt;
        const x = 60 + u * 350;
        const y = 240 - yNum * 145;
        eulerPts.push(`${x.toFixed(1)},${y.toFixed(1)}`);
        const slope = 1 + curv * 0.45 * Math.PI * Math.cos(Math.PI * u);
        yNum += slope * dt;
      }
      const exactEnd = 1;
      const absErr = Math.abs(yNum - (1 + curv * 0.45 * Math.PI * Math.cos(Math.PI) * dt) - exactEnd);
      const scaledErr = (curv * 1.8) / Math.pow(nfe / 4, 1.15);
      const bad = scaledErr > 0.22;

      return {
        svg: (
          <svg viewBox="0 0 460 310" role="img" aria-label="ODE 스텝 수와 곡률에 따른 궤적 비교">
            <rect x="40" y="28" width="396" height="244" rx="10" fill="var(--fe-paper)" stroke="var(--fe-hair)" />
            <polyline points={exactPts.join(' ')} fill="none" stroke="var(--fe-ink2)" strokeWidth="2.5" strokeDasharray="6 5" />
            <polyline points={eulerPts.join(' ')} fill="none" stroke={bad ? 'var(--fe-danger-d)' : 'var(--fe-d)'} strokeWidth="3.5" />
            <circle cx="60" cy="240" r="6" fill="var(--fe-d)" />
            <circle cx="410" cy="95" r="7" fill="var(--fe-output-d)" />
            <text x="60" y="54" fontSize="12.5" fill="var(--fe-ink2)">점선: 참 궤적 · 실선: 수치 적분 궤적</text>
            <text x="60" y="294" fontSize="13" fill="var(--fe-ink2)">x(0) 출발</text>
            <text x="364" y="294" fontSize="13" fill="var(--fe-ink2)">x(1) 도착</text>
            <text x="60" y="260" fontSize="13" fill={bad ? 'var(--fe-danger-d)' : 'var(--fe-ink)'} fontFamily="monospace">
              NFE = {nfe} · 상대 적분 오차 지수 ≈ {(scaledErr + absErr * 0.05).toFixed(3)}
            </text>
          </svg>
        ),
        verdictTitle: bad ? '곡률 대비 스텝이 부족해 궤적이 어긋나요' : '직선에 가까워 적은 NFE로도 안정적이에요',
        verdictBody: bad
          ? `곡률 ${curv.toFixed(1)}에서는 NFE ${nfe}회로 꺾임을 따라가기 어려워요. 곡률을 낮추거나(OT) NFE를 늘려 보세요.`
          : `곡률 ${curv.toFixed(1)}, NFE ${nfe}회에서 참 궤적을 가깝게 따라갑니다.`,
        bad,
      };
    }

    // pixel_bpd_shift
    const rawBpd = values.raw_bpd ?? -4.0;
    const halfRange = Math.max(0.5, values.half_range ?? 1.0);
    const scaleFactor = 256 / (2 * halfRange);
    const shift = Math.log2(scaleFactor);
    const trueBpd = rawBpd + shift;
    const bad = trueBpd <= 0;

    return {
      svg: (
        <svg viewBox="0 0 460 310" role="img" aria-label="좌표 변환에 따른 BPD 보정 막대 비교">
          <rect x="40" y="28" width="396" height="244" rx="10" fill="var(--fe-paper)" stroke="var(--fe-hair)" />
          <line x1="64" y1="168" x2="412" y2="168" stroke="var(--fe-line)" strokeWidth="1.5" />
          <rect x="92" y={rawBpd >= 0 ? 168 - rawBpd * 18 : 168} width="76" height={Math.min(110, Math.abs(rawBpd) * 18)} rx="6" fill="var(--fe-ink2)" opacity="0.65" />
          <rect x="200" y={168 - Math.min(115, shift * 14)} width="76" height={Math.min(115, shift * 14)} rx="6" fill="var(--fe-inferred-d)" />
          <rect x="308" y={trueBpd >= 0 ? 168 - Math.min(115, trueBpd * 18) : 168} width="76" height={Math.min(110, Math.abs(trueBpd) * 18)} rx="6" fill={bad ? 'var(--fe-danger-d)' : 'var(--fe-output-d)'} />
          <text x="130" y="294" textAnchor="middle" fontSize="12.5" fill="var(--fe-ink2)">정규화 NLL</text>
          <text x="238" y="294" textAnchor="middle" fontSize="12.5" fill="var(--fe-inferred-d)">+log₂(256/2R)</text>
          <text x="346" y="294" textAnchor="middle" fontSize="12.5" fill="var(--fe-ink)" fontWeight="650">최종 BPD</text>
          <text x="130" y="54" textAnchor="middle" fontSize="13.5" fontFamily="monospace" fill="var(--fe-ink)">{rawBpd.toFixed(2)}</text>
          <text x="238" y="54" textAnchor="middle" fontSize="13.5" fontFamily="monospace" fill="var(--fe-inferred-d)">+{shift.toFixed(2)}</text>
          <text x="346" y="54" textAnchor="middle" fontSize="14.5" fontFamily="monospace" fontWeight="650" fill={bad ? 'var(--fe-danger-d)' : 'var(--fe-output-d)'}>{trueBpd.toFixed(2)}</text>
        </svg>
      ),
      verdictTitle: `보정 후 최종 BPD = ${trueBpd.toFixed(2)} bits/dim`,
      verdictBody: `구간 [0, 255] → [-${halfRange}, +${halfRange}] 축소 배율이 ${scaleFactor.toFixed(0)}배라서 야코비안 보정 +${shift.toFixed(2)}가 붙어요.`,
      bad,
    };
  }, [values, widget.preset]);

  return (
    <div className="fe-stage">
      <div className="fe-stage-fig">{computed.svg}</div>
      <div className="fe-stage-say">
        <h2><FlowText text={widget.heading} /></h2>
        <p style={{ margin: 0 }}><FlowText text={widget.lead} /></p>
        {widget.inputs.map((inp) => {
          const val = values[inp.id] ?? inp.defaultValue;
          return (
            <label key={inp.id} className="fe-slider-row">
              <span className="fe-slider-head">
                <span>{inp.label}</span>
                <output>
                  {val}
                  {inp.unit ? ` ${inp.unit}` : ''}
                </output>
              </span>
              <input
                type="range"
                min={inp.min}
                max={inp.max}
                step={inp.step}
                value={val}
                onChange={(e) =>
                  setValues((prev) => ({ ...prev, [inp.id]: Number(e.target.value) }))
                }
              />
            </label>
          );
        })}
        <div className={`fe-res-box ${computed.bad ? 'fe-res-bad' : ''}`} aria-live="polite">
          <b>{computed.verdictTitle}</b>
          <span>{computed.verdictBody}</span>
        </div>
        {widget.footnote && <p className="fe-footnote">{widget.footnote}</p>}
      </div>
    </div>
  );
}

function StepperView({ widget }: { widget: FlowStepperWidget }) {
  const [stepIdx, setStepIdx] = useState(0);
  const step = widget.steps[stepIdx] ?? widget.steps[0];
  if (!step) return null;

  return (
    <div className="fe-stage">
      <div className="fe-stage-fig">
        <svg viewBox="0 0 460 310" role="img" aria-label={widget.heading}>
          <rect x="24" y="24" width="412" height="262" rx="12" fill="var(--fe-paper)" stroke="var(--fe-hair)" />
          {widget.steps.map((st, idx) => {
            const x = 44 + idx * 96;
            const active = idx === stepIdx;
            const done = idx < stepIdx;
            return (
              <g key={st.label}>
                {idx > 0 && (
                  <line
                    x1={x - 18}
                    y1="108"
                    x2={x}
                    y2="108"
                    stroke={done || active ? 'var(--fe-d)' : 'var(--fe-hair)'}
                    strokeWidth="3"
                  />
                )}
                <rect
                  x={x}
                  y="76"
                  width="78"
                  height="64"
                  rx="10"
                  fill={active ? 'var(--fe-d)' : done ? 'var(--fe-c)' : 'var(--fe-s)'}
                  stroke="var(--fe-d)"
                  strokeWidth="2"
                />
                <text
                  x={x + 39}
                  y="113"
                  textAnchor="middle"
                  fontSize="12.5"
                  fontWeight="650"
                  fill={active ? '#ffffff' : 'var(--fe-ink)'}
                >
                  {st.label}
                </text>
              </g>
            );
          })}
          <rect x="44" y="166" width="372" height="96" rx="10" fill="var(--fe-s)" stroke="var(--fe-d)" strokeWidth="1.5" />
          <text x="64" y="198" fontSize="15.5" fontWeight="650" fill="var(--fe-ink)">
            {step.title}
          </text>
          {(step.metrics ?? []).map((m, i) => (
            <text
              key={m.label}
              x={64 + i * 170}
              y="234"
              fontSize="13.5"
              fontFamily="monospace"
              fill="var(--fe-d)"
              fontWeight="650"
            >
              {m.label}: {m.value}
            </text>
          ))}
        </svg>
      </div>
      <div className="fe-stage-say">
        <h2><FlowText text={widget.heading} /></h2>
        <p style={{ margin: 0 }}><FlowText text={widget.lead} /></p>
        <div className="fe-chips" role="group" aria-label="단계 선택">
          {widget.steps.map((st, idx) => (
            <button
              key={st.label}
              type="button"
              aria-pressed={idx === stepIdx}
              onClick={() => setStepIdx(idx)}
            >
              {st.label}
            </button>
          ))}
        </div>
        <div className="fe-res-box" aria-live="polite">
          <b><FlowText text={step.title} /></b>
          <span><FlowText text={step.description} /></span>
        </div>
        {widget.codeLines && widget.codeLines.length > 0 && (
          <ul className="fe-code-lines" aria-label="핵심 의사코드">
            {widget.codeLines.map((line, i) => (
              <li
                key={i}
                className={step.highlightLines?.includes(i) ? 'fe-code-on' : ''}
              >
                {line}
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

function QuizView({ widget }: { widget: FlowQuizWidget }) {
  const [selected, setSelected] = useState<number | null>(null);
  const picked = selected !== null ? widget.options[selected] : null;

  return (
    <div className="fe-stage">
      <div className="fe-stage-fig">
        <svg viewBox="0 0 460 310" role="img" aria-label="개념 확인 퀴즈 상태">
          <rect x="34" y="34" width="392" height="242" rx="14" fill="var(--fe-paper)" stroke="var(--fe-hair)" />
          <circle
            cx="230"
            cy="132"
            r="46"
            fill={
              picked === null
                ? 'var(--fe-c)'
                : picked.correct
                  ? 'var(--fe-output-c)'
                  : 'var(--fe-danger-bg)'
            }
            stroke={
              picked === null
                ? 'var(--fe-d)'
                : picked.correct
                  ? 'var(--fe-output-d)'
                  : 'var(--fe-danger-d)'
            }
            strokeWidth="3"
          />
          <text
            x="230"
            y="144"
            textAnchor="middle"
            fontSize="34"
            fontWeight="700"
            fill={
              picked === null
                ? 'var(--fe-d)'
                : picked.correct
                  ? 'var(--fe-output-d)'
                  : 'var(--fe-danger-d)'
            }
          >
            {picked === null ? '?' : picked.correct ? '✓' : '✕'}
          </text>
          <text x="230" y="218" textAnchor="middle" fontSize="15" fontWeight="650" fill="var(--fe-ink)">
            {picked === null
              ? '오른쪽에서 답을 골라 보세요'
              : picked.correct
                ? '핵심 원리를 정확히 짚었어요'
                : '다른 보기를 눌러 이유를 비교해 보세요'}
          </text>
        </svg>
      </div>
      <div className="fe-stage-say">
        <h2><FlowText text={widget.heading} /></h2>
        <p style={{ margin: 0 }}><FlowText text={widget.prompt} /></p>
        <div className="fe-chips" role="group" aria-label="퀴즈 선택지">
          {widget.options.map((opt, idx) => (
            <button
              key={opt.label}
              type="button"
              aria-pressed={selected === idx}
              onClick={() => setSelected(idx)}
            >
              <FlowText text={opt.label} />
            </button>
          ))}
        </div>
        <div
          className={`fe-res-box ${picked && !picked.correct ? 'fe-res-bad' : ''}`}
          aria-live="polite"
        >
          <b>{picked ? (picked.correct ? '맞아요' : '다시 생각해 보세요') : '답을 골라 보세요'}</b>
          <span>
            {picked ? (
              <FlowText text={picked.explanation} />
            ) : (
              '틀려도 왜 그런지 바로 설명해 드려요.'
            )}
          </span>
        </div>
      </div>
    </div>
  );
}

export function FlowWidgetStage({ widgets }: { widgets: FlowMiniWidget[] }) {
  const [activeIdx, setActiveIdx] = useState(0);
  const current = widgets[activeIdx] ?? widgets[0];
  if (!current) return null;

  return (
    <div>
      {widgets.length > 1 && (
        <div className="fe-stage-tabs" role="group" aria-label="장면 선택">
          {widgets.map((w, idx) => (
            <button
              key={`${w.tabLabel}-${idx}`}
              type="button"
              aria-current={idx === activeIdx ? 'step' : undefined}
              onClick={() => setActiveIdx(idx)}
            >
              {idx + 1}. {w.tabLabel}
            </button>
          ))}
        </div>
      )}
      {current.kind === 'slider_formula' && <SliderFormulaView widget={current} />}
      {current.kind === 'stepper' && <StepperView widget={current} />}
      {current.kind === 'quiz' && <QuizView widget={current} />}
    </div>
  );
}
