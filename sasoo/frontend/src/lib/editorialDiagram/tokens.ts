/**
 * cathrynlavery/diagram-design v2.6 semantic tokens, typography stacks,
 * and 4px-grid / per-character Korean+Latin width budget helpers.
 *
 * Offline-safe by default (no Google Fonts network requests inside Electron CSP).
 */

export type EditorialSkinId = 'sasoo' | 'editorial';
export type EditorialMode = 'light' | 'dark';
export type EditorialThemeKey =
  | 'sasoo-light'
  | 'sasoo-dark'
  | 'editorial-light'
  | 'editorial-dark';

export interface EditorialPalette {
  id: EditorialThemeKey;
  mode: EditorialMode;
  paper: string;
  paper2: string;
  cardFill: string;
  ink: string;
  muted: string;
  soft: string;
  rule: string;
  ruleSolid: string;
  accent: string;
  accentTint: string;
  accentBorderSoft: string;
  link: string;
  storeFill: string;
  inputFill: string;
  externalFill: string;
  externalStroke: string;
  optionalFill: string;
  optionalStroke: string;
  zoneFill: string;
  zoneStroke: string;
  lifelineStroke: string;
  activationFill: string;
  fragmentFill: string;
  fragmentStroke: string;
}

export const EDITORIAL_FONTS = {
  serif:
    "'Instrument Serif', 'Noto Serif KR', Georgia, 'AppleMyungjo', serif",
  sans:
    "'Geist', 'Pretendard Variable', 'Noto Sans KR', 'Apple SD Gothic Neo', 'Malgun Gothic', system-ui, sans-serif",
  mono:
    "'Geist Mono', ui-monospace, 'SFMono-Regular', Menlo, Monaco, Consolas, monospace",
} as const;

export const EDITORIAL_PALETTES: Record<EditorialThemeKey, EditorialPalette> = {
  'sasoo-light': {
    id: 'sasoo-light',
    mode: 'light',
    paper: '#F7F7F8',
    paper2: '#EFEFF2',
    cardFill: '#FFFFFF',
    ink: '#18181B',
    muted: '#52525B',
    soft: '#63636E',
    rule: 'rgba(24,24,27,0.12)',
    ruleSolid: '#D4D4D8',
    accent: '#683DCC',
    accentTint: 'rgba(104,61,204,0.08)',
    accentBorderSoft: 'rgba(104,61,204,0.45)',
    link: '#2E5AA8',
    storeFill: 'rgba(24,24,27,0.045)',
    inputFill: 'rgba(82,82,91,0.09)',
    externalFill: 'rgba(24,24,27,0.025)',
    externalStroke: 'rgba(24,24,27,0.30)',
    optionalFill: 'rgba(24,24,27,0.02)',
    optionalStroke: 'rgba(24,24,27,0.28)',
    zoneFill: 'rgba(24,24,27,0.022)',
    zoneStroke: 'rgba(24,24,27,0.14)',
    lifelineStroke: 'rgba(24,24,27,0.22)',
    activationFill: 'rgba(24,24,27,0.06)',
    fragmentFill: 'rgba(24,24,27,0.022)',
    fragmentStroke: 'rgba(24,24,27,0.22)',
  },
  'sasoo-dark': {
    id: 'sasoo-dark',
    mode: 'dark',
    paper: '#0F0F12',
    paper2: '#17171C',
    cardFill: '#18181D',
    ink: '#F4F4F5',
    muted: '#A1A1AA',
    soft: '#94949F',
    rule: 'rgba(244,244,245,0.12)',
    ruleSolid: 'rgba(161,161,170,0.28)',
    accent: '#9E82FA',
    accentTint: 'rgba(158,130,250,0.12)',
    accentBorderSoft: 'rgba(158,130,250,0.48)',
    link: '#739FDF',
    storeFill: 'rgba(244,244,245,0.06)',
    inputFill: 'rgba(161,161,170,0.12)',
    externalFill: 'rgba(244,244,245,0.035)',
    externalStroke: 'rgba(244,244,245,0.30)',
    optionalFill: 'rgba(244,244,245,0.025)',
    optionalStroke: 'rgba(244,244,245,0.26)',
    zoneFill: 'rgba(244,244,245,0.028)',
    zoneStroke: 'rgba(244,244,245,0.16)',
    lifelineStroke: 'rgba(244,244,245,0.24)',
    activationFill: 'rgba(244,244,245,0.08)',
    fragmentFill: 'rgba(244,244,245,0.04)',
    fragmentStroke: 'rgba(244,244,245,0.24)',
  },
  'editorial-light': {
    id: 'editorial-light',
    mode: 'light',
    paper: '#F5F5F5',
    paper2: '#ECECEC',
    cardFill: '#FFFFFF',
    ink: '#2D3142',
    muted: '#4F5D75',
    soft: '#5A6580',
    rule: 'rgba(45,49,66,0.12)',
    ruleSolid: '#BFC0C0',
    accent: '#BF4520',
    accentTint: 'rgba(191,69,32,0.08)',
    accentBorderSoft: 'rgba(191,69,32,0.45)',
    link: '#2E5AA8',
    storeFill: 'rgba(45,49,66,0.05)',
    inputFill: 'rgba(79,93,117,0.10)',
    externalFill: 'rgba(45,49,66,0.03)',
    externalStroke: 'rgba(45,49,66,0.30)',
    optionalFill: 'rgba(45,49,66,0.02)',
    optionalStroke: 'rgba(45,49,66,0.25)',
    zoneFill: 'rgba(45,49,66,0.02)',
    zoneStroke: 'rgba(45,49,66,0.14)',
    lifelineStroke: 'rgba(45,49,66,0.22)',
    activationFill: 'rgba(45,49,66,0.06)',
    fragmentFill: 'rgba(45,49,66,0.02)',
    fragmentStroke: 'rgba(45,49,66,0.22)',
  },
  'editorial-dark': {
    id: 'editorial-dark',
    mode: 'dark',
    paper: '#2D3142',
    paper2: '#393E53',
    cardFill: '#34394D',
    ink: '#F5F5F5',
    muted: '#BFC0C0',
    soft: '#949EB2',
    rule: 'rgba(245,245,245,0.12)',
    ruleSolid: 'rgba(191,192,192,0.25)',
    accent: '#F08A59',
    accentTint: 'rgba(240,138,89,0.10)',
    accentBorderSoft: 'rgba(240,138,89,0.48)',
    link: '#739FDF',
    storeFill: 'rgba(245,245,245,0.06)',
    inputFill: 'rgba(191,192,192,0.12)',
    externalFill: 'rgba(245,245,245,0.04)',
    externalStroke: 'rgba(245,245,245,0.30)',
    optionalFill: 'rgba(245,245,245,0.025)',
    optionalStroke: 'rgba(245,245,245,0.26)',
    zoneFill: 'rgba(245,245,245,0.03)',
    zoneStroke: 'rgba(245,245,245,0.16)',
    lifelineStroke: 'rgba(245,245,245,0.24)',
    activationFill: 'rgba(245,245,245,0.08)',
    fragmentFill: 'rgba(245,245,245,0.04)',
    fragmentStroke: 'rgba(245,245,245,0.24)',
  },
};

export function resolvePalette(
  skin: EditorialSkinId,
  mode: EditorialMode,
): EditorialPalette {
  const key = `${skin}-${mode}` as EditorialThemeKey;
  return EDITORIAL_PALETTES[key];
}

/** Snap any numeric coordinate or length up or to the nearest multiple of 4px. */
export function snap4(value: number): number {
  return Math.round(value / 4) * 4;
}

export function ceil4(value: number): number {
  return Math.ceil(value / 4) * 4;
}

const CJK_OR_HANGUL_RE = /[\u1100-\u11FF\u3000-\u9FFF\uAC00-\uD7AF\uF900-\uFAFF\uFF00-\uFFEF]/;

export function containsCjkOrHangul(text: string): boolean {
  return CJK_OR_HANGUL_RE.test(text);
}

function isWideCodePoint(cp: number): boolean {
  return (
    (cp >= 0x1100 && cp <= 0x115f) ||
    (cp >= 0x2e80 && cp <= 0x303e) ||
    (cp >= 0x3041 && cp <= 0x33ff) ||
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0x4e00 && cp <= 0xa4cf) ||
    (cp >= 0xac00 && cp <= 0xd7a3) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xfe10 && cp <= 0xfe6f) ||
    (cp >= 0xff00 && cp <= 0xff60) ||
    (cp >= 0xffe0 && cp <= 0xffe6)
  );
}

function isCombiningMark(cp: number): boolean {
  return (
    (cp >= 0x0300 && cp <= 0x036f) ||
    (cp >= 0x1ab0 && cp <= 0x1aff) ||
    (cp >= 0x20d0 && cp <= 0x20ff) ||
    (cp >= 0xfe20 && cp <= 0xfe2f)
  );
}

/**
 * Per-character width budget from diagram-design/references/style-guide.md:
 * - Wide/Hangul/CJK/full-width = 1.0em
 * - Nonspacing marks = 0em
 * - Latin/digits/punctuation = 0.60em (sans) or 0.62em (mono)
 */
export function measureTextWidth(
  text: string,
  fontSize: number,
  family: 'sans' | 'mono' = 'sans',
): number {
  const narrowAdvance = family === 'mono' ? 0.62 : 0.60;
  let units = 0;
  for (const ch of text) {
    const cp = ch.codePointAt(0) ?? 0;
    if (isCombiningMark(cp)) continue;
    if (isWideCodePoint(cp)) {
      units += 1.0;
    } else if (ch === ' ') {
      units += family === 'mono' ? 0.62 : 0.32;
    } else {
      units += narrowAdvance;
    }
  }
  return units * fontSize;
}

/**
 * Split multi-line labels (explicit `\n` plus soft wrap for overly long single lines)
 * while preserving concise readability.
 */
export function wrapLabelLines(
  text: string,
  maxWidthPx: number,
  fontSize: number,
  family: 'sans' | 'mono' = 'sans',
  maxLines = 3,
): string[] {
  const rawParagraphs = text
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean);
  if (rawParagraphs.length === 0) return [''];

  const lines: string[] = [];
  for (const para of rawParagraphs) {
    if (measureTextWidth(para, fontSize, family) <= maxWidthPx) {
      lines.push(para);
      continue;
    }
    const tokens = para.split(/(\s+)/).filter((part) => part.length > 0);
    let current = '';
    for (const token of tokens) {
      const candidate = current ? `${current}${token}` : token.trimStart();
      if (measureTextWidth(candidate, fontSize, family) <= maxWidthPx) {
        current = candidate;
      } else if (!current) {
        // Hard-break long unspaced token (e.g. long Korean compound or URL)
        let chunk = '';
        for (const ch of token.trim()) {
          const next = chunk + ch;
          if (chunk && measureTextWidth(next, fontSize, family) > maxWidthPx) {
            lines.push(chunk);
            chunk = ch;
          } else {
            chunk = next;
          }
        }
        current = chunk;
      } else {
        lines.push(current.trimEnd());
        current = token.trimStart();
      }
    }
    if (current.trim()) lines.push(current.trim());
  }

  if (lines.length <= maxLines) return lines;
  const clamped = lines.slice(0, maxLines);
  const last = clamped[maxLines - 1];
  clamped[maxLines - 1] = last.length > 2 ? `${last.slice(0, -1).trimEnd()}…` : `${last}…`;
  return clamped;
}

export function escapeXml(text: string): string {
  return text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

export function slugifyId(text: string, fallback = 'diagram'): string {
  const ascii = text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 32);
  return ascii || fallback;
}
