import { Menu, clipboard, type ContextMenuParams, type MenuItemConstructorOptions, type WebContents } from 'electron';

type ContextMenuInput = Pick<ContextMenuParams, 'isEditable' | 'selectionText' | 'editFlags' | 'linkURL'>;

function isCopyableWebUrl(raw: string): boolean {
  if (!raw) return false;
  try {
    const parsed = new URL(raw);
    return parsed.protocol === 'http:' || parsed.protocol === 'https:';
  } catch {
    return false;
  }
}

export function buildContextMenuTemplate(
  params: ContextMenuInput,
  onCopyLink: (url: string) => void,
): MenuItemConstructorOptions[] {
  const items: MenuItemConstructorOptions[] = [];

  if (params.isEditable) {
    items.push(
      { label: '잘라내기', role: 'cut', enabled: params.editFlags.canCut },
      { label: '복사', role: 'copy', enabled: params.editFlags.canCopy },
      { label: '붙여넣기', role: 'paste', enabled: params.editFlags.canPaste },
      { type: 'separator' },
      { label: '모두 선택', role: 'selectAll', enabled: params.editFlags.canSelectAll },
    );
  } else if (params.selectionText.trim().length > 0) {
    items.push(
      { label: '복사', role: 'copy' },
      { label: '모두 선택', role: 'selectAll' },
    );
  }

  if (isCopyableWebUrl(params.linkURL)) {
    if (items.length > 0) {
      items.push({ type: 'separator' });
    }
    items.push({
      label: '링크 주소 복사',
      click: () => onCopyLink(params.linkURL),
    });
  }

  return items;
}

export function attachContextMenu(contents: WebContents): void {
  contents.on('context-menu', (_event, params) => {
    const template = buildContextMenuTemplate(params, (url) => {
      clipboard.writeText(url);
    });
    if (template.length === 0) return;
    Menu.buildFromTemplate(template).popup();
  });
}
