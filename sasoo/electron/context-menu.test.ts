import { describe, expect, it, vi } from 'vitest';
import { buildContextMenuTemplate } from './context-menu';

const defaultEditFlags = {
  canUndo: false,
  canRedo: false,
  canCut: false,
  canCopy: false,
  canPaste: false,
  canDelete: false,
  canSelectAll: true,
  canEditRichly: false,
};

describe('buildContextMenuTemplate', () => {
  it('returns an empty menu for blank non-editable right-clicks', () => {
    const items = buildContextMenuTemplate(
      { isEditable: false, selectionText: '   ', editFlags: defaultEditFlags, linkURL: '' },
      vi.fn(),
    );
    expect(items).toEqual([]);
  });

  it('includes copy and select all when text is selected outside inputs', () => {
    const items = buildContextMenuTemplate(
      { isEditable: false, selectionText: 'Selected paper text', editFlags: defaultEditFlags, linkURL: '' },
      vi.fn(),
    );
    expect(items.map((item) => [item.label, item.role])).toEqual([
      ['복사', 'copy'],
      ['모두 선택', 'selectAll'],
    ]);
  });

  it('includes cut, copy, paste, and select all with editFlags in editable fields', () => {
    const items = buildContextMenuTemplate(
      {
        isEditable: true,
        selectionText: 'draft',
        editFlags: { ...defaultEditFlags, canCut: true, canCopy: true, canPaste: false, canSelectAll: true },
        linkURL: '',
      },
      vi.fn(),
    );
    expect(items.map((item) => ({ label: item.label, role: item.role, type: item.type, enabled: item.enabled }))).toEqual([
      { label: '잘라내기', role: 'cut', type: undefined, enabled: true },
      { label: '복사', role: 'copy', type: undefined, enabled: true },
      { label: '붙여넣기', role: 'paste', type: undefined, enabled: false },
      { label: undefined, role: undefined, type: 'separator', enabled: undefined },
      { label: '모두 선택', role: 'selectAll', type: undefined, enabled: true },
    ]);
  });

  it('adds link copy only for http and https URLs', () => {
    const onCopyLink = vi.fn();
    const valid = buildContextMenuTemplate(
      { isEditable: false, selectionText: 'Paper', editFlags: defaultEditFlags, linkURL: 'https://example.org/paper' },
      onCopyLink,
    );
    expect(valid.at(-2)?.type).toBe('separator');
    const copyLinkItem = valid.at(-1);
    expect(copyLinkItem?.label).toBe('링크 주소 복사');
    (copyLinkItem?.click as (() => void))();
    expect(onCopyLink).toHaveBeenCalledWith('https://example.org/paper');

    for (const url of ['javascript:alert(1)', 'file:///etc/passwd', 'not-a-url']) {
      const rejected = buildContextMenuTemplate(
        { isEditable: false, selectionText: '', editFlags: defaultEditFlags, linkURL: url },
        onCopyLink,
      );
      expect(rejected).toEqual([]);
    }
  });
});
