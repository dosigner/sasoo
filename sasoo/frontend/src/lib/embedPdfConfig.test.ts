import { describe, expect, it } from 'vitest';
import {
  SASOO_EMBEDPDF_THEME,
  SASOO_KOREAN_LOCALE,
  evidenceBboxToEmbedPdfRect,
} from './embedPdfConfig';

describe('embedPdfConfig', () => {
  it('converts bottom-left PDF bbox coordinates to top-left EmbedPDF Rect', () => {
    const rect = evidenceBboxToEmbedPdfRect([50, 100, 250, 160], 600, 800);
    expect(rect).toEqual({
      origin: { x: 50, y: 640 },
      size: { width: 200, height: 60 },
    });
  });

  it('normalizes reversed coordinates and clamps to page bounds', () => {
    const rect = evidenceBboxToEmbedPdfRect([620, 820, 500, 760], 600, 800);
    expect(rect).toEqual({
      origin: { x: 500, y: 0 },
      size: { width: 100, height: 60 },
    });
  });

  it('rejects degenerate or non-finite boxes', () => {
    expect(evidenceBboxToEmbedPdfRect([10, 10, 10, 40], 600, 800)).toBeNull();
    expect(evidenceBboxToEmbedPdfRect([NaN, 10, 20, 40], 600, 800)).toBeNull();
    expect(evidenceBboxToEmbedPdfRect([10, 10, 20], 600, 800)).toBeNull();
    expect(evidenceBboxToEmbedPdfRect([10, 10, 20, 40], 0, 800)).toBeNull();
  });

  it('maps Sasoo light and dark accent tokens and provides Korean locale', () => {
    expect(SASOO_EMBEDPDF_THEME.light?.accent?.primary).toBe('#683DCC');
    expect(SASOO_EMBEDPDF_THEME.dark?.accent?.primary).toBe('#9E82FA');
    expect(SASOO_KOREAN_LOCALE.code).toBe('ko');
    const annotation = SASOO_KOREAN_LOCALE.translations.annotation as Record<string, string>;
    expect(annotation.ink).toBe('자유 필기');
  });
});
