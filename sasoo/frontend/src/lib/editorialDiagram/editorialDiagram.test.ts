import { describe, expect, it } from 'vitest';
import {
  buildStandaloneEditorialHtml,
  extractDirectEditorialSvg,
  parseMermaidToIr,
  renderEditorialDiagram,
  resolvePalette,
} from './index';
import { measureTextWidth } from './tokens';

const SASOO_FLOWCHART = `flowchart TD
    A("논문 입력"):::data ==> B["전처리"]:::process
    B --> C{"품질 충족?"}:::decision
    C -->|"예"| D[["모델 학습"]]:::process
    C -.->|"아니오"| B
    D --o E[("결과 DB")]:::data
    D ==> F["성능 평가"]:::measure
    F --x G["과적합 사례"]:::caution
    F ==> H(("최종 모델")):::result
    subgraph SG1["학습 루프"]
        B
        C
        D
    end
    style SG1 fill:transparent,stroke:#8b5cf6,stroke-width:1.5px,stroke-dasharray:5 5
    linkStyle 0,3 stroke:#4a9eff,stroke-width:2.5px
    classDef data fill:#1e3a5f,stroke:#4a9eff,stroke-width:2px,color:#e8f4ff
    classDef process fill:#3b2a5f,stroke:#a78bfa,stroke-width:2px,color:#f3e8ff
    classDef measure fill:#134e4a,stroke:#2dd4bf,stroke-width:2px,color:#e0fffb
    classDef decision fill:#5f4a1e,stroke:#fbbf24,stroke-width:2px,color:#fff7e0
    classDef result fill:#1e5f3a,stroke:#34d399,stroke-width:2px,color:#e0fff0
    classDef caution fill:#5f1e2a,stroke:#fb7185,stroke-width:2px,color:#ffe8ec`;

const SASOO_SEQUENCE = `sequenceDiagram
    autonumber
    participant U as 연구자
    participant V as Vision Encoder
    participant P as Action Policy
    U->>V: RGB 관측 + 자연어 지시
    alt 토큰 유효
        V->>P: 시각-언어 임베딩 전달
        P->>P: 행동 청크 디코딩
        P-->>U: 제어 궤적 반환
    else 재인코딩 필요
        V-)U: 경고 이벤트
    end
    Note over V,P: 7B 오픈소스 VLA 추론 루프`;

const STATE_MACHINE = `stateDiagram-v2
    [*] --> Idle
    Idle --> Extracting : PDF 업로드
    state Processing {
        Extracting --> Analyzing : 텍스트 확보
        Analyzing --> Synthesizing : 심층 완료
    }
    Synthesizing --> Ready : 검증 통과
    Ready --> [*]`;

const ER_MODEL = `erDiagram
    PAPER ||--o{ FIGURE : contains
    PAPER ||--o{ ANALYSIS_RUN : has
    PAPER {
        int id PK
        string title
        int year
    }
    FIGURE {
        int id PK
        int paper_id FK
        int page_number
    }`;

describe('editorialDiagram (cathrynlavery/diagram-design)', () => {
  it('extracts IR from Sasoo flowchart, discards Mermaid rainbow styling, and enforces editorial invariants', () => {
    const parsed = parseMermaidToIr(SASOO_FLOWCHART);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;

    expect(parsed.diagram.kind).toBe('flowchart');
    expect(parsed.diagram.direction).toBe('TD');
    expect(parsed.diagram.discarded.styleDirectives).toBeGreaterThanOrEqual(8);

    const rendered = renderEditorialDiagram(SASOO_FLOWCHART, {
      skin: 'sasoo',
      mode: 'light',
      title: '학습 파이프라인',
      idPrefix: 'train-flow',
    });
    expect('svg' in rendered).toBe(true);
    if (!('svg' in rendered)) return;

    const { svg } = rendered;
    // Discarded legacy Mermaid rainbow colors must never leak into SVG
    expect(svg).not.toContain('#1e3a5f');
    expect(svg).not.toContain('#fbbf24');
    expect(svg).not.toContain('#fb7185');
    expect(svg).not.toContain('drop-shadow');
    expect(svg).not.toContain('feDropShadow');

    // Focal node cap <= 2
    expect(rendered.focalCount).toBeGreaterThanOrEqual(1);
    expect(rendered.focalCount).toBeLessThanOrEqual(2);

    // Accessible SVG contract (§12): <title> appears before <defs>, prefixed IDs
    expect(svg).toContain('role="img"');
    expect(svg).toContain('aria-labelledby="train-flow-title train-flow-desc"');
    expect(svg.indexOf('<title id="train-flow-title">')).toBeLessThan(svg.indexOf('<defs>'));
    expect(svg).toContain('<desc id="train-flow-desc">');

    // Arrows are painted before node boxes
    const lastPathIdx = svg.lastIndexOf('<path d="M ');
    const firstNodeLabelIdx = svg.indexOf('논문 입력');
    expect(lastPathIdx).toBeGreaterThan(-1);
    expect(firstNodeLabelIdx).toBeGreaterThan(lastPathIdx);

    // Every connector L segment (excluding <defs> marker glyphs) is strictly orthogonal — zero diagonals
    const svgWithoutDefs = svg.replace(/<defs>[\s\S]*?<\/defs>/, '');
    const pathMatches = [...svgWithoutDefs.matchAll(/<path d="(M [^"]+)"/g)];
    expect(pathMatches.length).toBeGreaterThanOrEqual(7);
    for (const [, d] of pathMatches) {
      let curX = 0;
      let curY = 0;
      for (const token of d.match(/[MLHVQ][^MLHVQ]*/g) ?? []) {
        const cmd = token[0];
        const nums = token
          .slice(1)
          .trim()
          .split(/[\s,]+/)
          .map(Number);
        if (cmd === 'M') {
          [curX, curY] = nums;
        } else if (cmd === 'L') {
          const [nx, ny] = nums;
          expect(nx === curX || ny === curY).toBe(true);
          curX = nx;
          curY = ny;
        } else if (cmd === 'Q') {
          curX = nums[2];
          curY = nums[3];
        }
      }
    }

    // Subgraph zone & legend strip present
    expect(svg).toContain('학습 루프');
    expect(svg).toContain('LEGEND');
  });

  it('renders sequenceDiagram with lifelines, alt/else fragment, autonumber, open async marker, and notes', () => {
    const rendered = renderEditorialDiagram(SASOO_SEQUENCE, {
      skin: 'editorial',
      mode: 'light',
      title: 'VLA 추론 시퀀스',
      idPrefix: 'vla-seq',
    });
    expect('svg' in rendered).toBe(true);
    if (!('svg' in rendered)) return;

    expect(rendered.kind).toBe('sequenceDiagram');
    expect(rendered.svg).toContain('ALT');
    expect(rendered.svg).toContain('[토큰 유효]');
    expect(rendered.svg).toContain('[재인코딩 필요]');
    expect(rendered.svg).toContain('1. RGB 관측 + 자연어 지시');
    expect(rendered.svg).toContain('7B 오픈소스 VLA 추론 루프');
    expect(rendered.svg).toContain('vla-seq-arrow-open');
    expect(rendered.svg).toContain('#BF4520'); // Editorial burnt-tangerine accent
  });

  it('renders stateDiagram-v2 and erDiagram cleanly', () => {
    const stateOut = renderEditorialDiagram(STATE_MACHINE, { skin: 'sasoo', mode: 'dark' });
    expect('svg' in stateOut).toBe(true);
    if ('svg' in stateOut) {
      expect(stateOut.kind).toBe('stateDiagram-v2');
      expect(stateOut.svg).toContain('#0F0F12');
      expect(stateOut.svg).toContain('<circle');
      expect(stateOut.svg).toContain('PROCESSING');
    }

    const erOut = renderEditorialDiagram(ER_MODEL, { skin: 'sasoo', mode: 'light' });
    expect('svg' in erOut).toBe(true);
    if ('svg' in erOut) {
      expect(erOut.kind).toBe('erDiagram');
      expect(erOut.svg).toContain('PAPER');
      expect(erOut.svg).toContain('int id #');
      expect(erOut.svg).toContain('int paper_id →');
    }
  });

  it('builds offline-safe standalone single-file HTML without external requests or scripts', () => {
    const rendered = renderEditorialDiagram(SASOO_FLOWCHART, {
      skin: 'editorial',
      mode: 'light',
      title: 'Offline Export Check',
    });
    expect('svg' in rendered).toBe(true);
    if (!('svg' in rendered)) return;

    const html = buildStandaloneEditorialHtml({
      svg: rendered.svg,
      title: 'Offline Export Check',
      eyebrow: rendered.eyebrow,
      palette: resolvePalette('editorial', 'light'),
    });
    expect(html).toContain('<!DOCTYPE html>');
    expect(html).toContain('<svg ');
    expect(html).not.toMatch(/<script\b/i);
    expect(html).not.toContain('fonts.googleapis.com');
  });

  it('sanitizes direct editorial SVG/HTML passthrough against script and event injection', () => {
    const unsafe = `<!doctype html><html><body><h1>Title</h1><svg viewBox="0 0 600 320" onclick="alert(1)"><script>evil()</script><rect width="600" height="320" fill="#f5f5f5"/><a href="javascript:alert(2)"><text x="20" y="40">Safe</text></a></svg></body></html>`;
    const direct = extractDirectEditorialSvg(unsafe);
    expect(direct).not.toBeNull();
    expect(direct!.svg).not.toContain('<script');
    expect(direct!.svg).not.toContain('onclick=');
    expect(direct!.svg).not.toContain('javascript:');
    expect(direct!.svg).toContain('Safe');
  });

  it('budgets full-width Korean syllables at 1.0em and Latin characters at 0.60em/0.62em', () => {
    expect(measureTextWidth('사수', 12, 'sans')).toBeCloseTo(24, 5);
    expect(measureTextWidth('API', 10, 'mono')).toBeCloseTo(18.6, 5);
    expect(measureTextWidth('주문 v2.1', 12, 'sans')).toBeGreaterThan(50);
  });
});
