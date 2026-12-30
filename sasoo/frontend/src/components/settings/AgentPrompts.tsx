import { useEffect, useState } from 'react';
import { AppIcon } from '@/components/icons';
import { fetchAllAgents, type AgentMeta } from '@/lib/agents';
import type { AgentOverrides } from '@/lib/api';
import { SettingRow, SettingSection } from './SettingPrimitives';
import '@/styles/forms-controls.css';

const stages = [
  ['visual', '시각화'],
  ['recipe', '실험 절차'],
  ['deep_dive', '심층 분석'],
] as const;

export function AgentPrompts({ value, onChange }: {
  value: AgentOverrides;
  onChange: (overrides: AgentOverrides) => void;
}) {
  const [agents, setAgents] = useState<AgentMeta[] | null>(null);
  useEffect(() => {
    let cancelled = false;
    fetchAllAgents().then((data) => {
      if (!cancelled) setAgents(data.filter((agent) => agent.enabled));
    }).catch(() => {
      if (!cancelled) setAgents([]);
    });
    return () => { cancelled = true; };
  }, []);

  return (
    <SettingSection title="에이전트 지침" description="새 분석부터 적용해요. 입력 내용을 지우고 저장하면 기본 지침으로 돌아가요.">
      {agents?.length === 0 && (
        <p role="status" className="settings-row-block bg-surface text-sm text-fg-muted">
          사용 가능한 에이전트가 없어요.
        </p>
      )}
      {agents?.map((agent) => (
        <details key={agent.key} className="sasoo-disclosure bg-surface">
          <summary className="sasoo-disclosure-summary settings-row-block flex min-h-11 cursor-pointer items-center gap-2 text-sm font-medium text-fg transition-colors duration-150 hover:bg-surface-hover focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-accent">
            <AppIcon
              name="chevron-right"
              className="sasoo-disclosure-chevron h-4 w-4 shrink-0 text-fg-muted"
            />
            <span>{agent.nameKo || agent.name || agent.key}</span>
          </summary>
          <div className="divide-y divide-border/50 border-t border-border/50">
            {stages.map(([stage, label]) => {
              const id = `prompt-${agent.key}-${stage}`;
              return (
                <SettingRow key={stage} full label={label} labelFor={id}>
                  <textarea id={id} rows={4} className="input w-full" placeholder="기본 지침 사용"
                    value={value[agent.key]?.[stage] ?? ''}
                    onChange={(event) => {
                      const next = { ...value };
                      const prompts = { ...value[agent.key] };
                      if (event.target.value) prompts[stage] = event.target.value;
                      else delete prompts[stage];
                      if (Object.keys(prompts).length) next[agent.key] = prompts;
                      else delete next[agent.key];
                      onChange(next);
                    }}
                  />
                </SettingRow>
              );
            })}
          </div>
        </details>
      ))}
    </SettingSection>
  );
}
