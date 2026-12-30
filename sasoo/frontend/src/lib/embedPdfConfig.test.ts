import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  PDF_DARK_DIMMING_FILTER,
  PDF_DARK_DIMMING_STORAGE_KEY,
  SASOO_DISABLED_PDF_CATEGORIES,
  SASOO_EMBEDPDF_THEME,
  SASOO_KOREAN_LOCALE,
  evidenceBboxToEmbedPdfRect,
  getEvidenceHighlightStyle,
  readPdfDarkDimmingPreference,
  writePdfDarkDimmingPreference,
} from './embedPdfConfig';

function createMemoryStorage(): Storage {
  const store = new Map<string, string>();
  return {
    get length() {
      return store.size;
    },
    clear() {
      store.clear();
    },
    getItem(key: string) {
      return store.has(key) ? store.get(key)! : null;
    },
    key(index: number) {
      return [...store.keys()][index] ?? null;
    },
    removeItem(key: string) {
      store.delete(key);
    },
    setItem(key: string, value: string) {
      store.set(key, String(value));
    },
  };
}

describe('embedPdfConfig', () => {
  const hadWindow = typeof window !== 'undefined';
  const originalWindow = globalThis.window;

  beforeEach(() => {
    const storage = createMemoryStorage();
    if (!hadWindow) {
      Object.defineProperty(globalThis, 'window', {
        configurable: true,
        writable: true,
        value: { localStorage: storage },
      });
    } else {
      Object.defineProperty(window, 'localStorage', {
        configurable: true,
        writable: true,
        value: storage,
      });
    }
  });

  afterEach(() => {
    if (!hadWindow) {
      Object.defineProperty(globalThis, 'window', {
        configurable: true,
        writable: true,
        value: originalWindow,
      });
    }
  });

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
    expect(SASOO_EMBEDPDF_THEME.light?.background?.app).toBe('#EFEFF1');
    expect(SASOO_EMBEDPDF_THEME.dark?.accent?.primary).toBe('#9E82FA');
    expect(SASOO_EMBEDPDF_THEME.dark?.accent?.primaryForeground).toBe('#18181B');
    expect(SASOO_EMBEDPDF_THEME.dark?.foreground?.onAccent).toBe('#18181B');
    expect(SASOO_KOREAN_LOCALE.code).toBe('ko');
    const annotation = SASOO_KOREAN_LOCALE.translations.annotation as Record<string, string>;
    expect(annotation.ink).toBe('자유 필기');
  });

  it('disables non-reading toolbar clutter categories while preserving reading controls', () => {
    for (const clutter of [
      'mode-annotate',
      'mode-shapes',
      'mode-insert',
      'panel-comment',
      'capture',
      'document-print',
      'print',
    ]) {
      expect(SASOO_DISABLED_PDF_CATEGORIES).toContain(clutter);
    }
    for (const readingControl of [
      'zoom',
      'zoom-fit-width',
      'panel-search',
      'panel-sidebar',
      'pointer',
      'selection',
    ]) {
      expect(SASOO_DISABLED_PDF_CATEGORIES).not.toContain(readingControl);
    }
  });

  it('defaults dark paper dimming preference to OFF and persists opt-in state', () => {
    expect(PDF_DARK_DIMMING_FILTER).toContain('brightness(');
    expect(readPdfDarkDimmingPreference()).toBe(false);

    if (typeof window !== 'undefined') {
      writePdfDarkDimmingPreference(true);
      expect(window.localStorage.getItem(PDF_DARK_DIMMING_STORAGE_KEY)).toBe('on');
      expect(readPdfDarkDimmingPreference()).toBe(true);

      writePdfDarkDimmingPreference(false);
      expect(window.localStorage.getItem(PDF_DARK_DIMMING_STORAGE_KEY)).toBe('off');
      expect(readPdfDarkDimmingPreference()).toBe(false);
    }
  });

  it('returns brand-aligned evidence highlight styles for light and dark themes', () => {
    expect(getEvidenceHighlightStyle('light')).toEqual({
      color: '#683DCC',
      opacity: 0.14,
      strokeColor: '#683DCC',
      strokeWidth: 1.5,
    });
    expect(getEvidenceHighlightStyle('dark')).toEqual({
      color: '#9E82FA',
      opacity: 0.22,
      strokeColor: '#9E82FA',
      strokeWidth: 1.5,
    });
  });
});
