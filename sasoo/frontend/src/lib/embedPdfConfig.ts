import type { Locale, Rect, ThemeConfig } from '@embedpdf/react-pdf-viewer';

/**
 * Focused reading mode: disable editing/clutter toolbar categories while keeping
 * zoom, fit-width, search, sidebar (outline/thumbnails), text selection, pan,
 * export, and programmatic citation annotations intact.
 */
export const SASOO_DISABLED_PDF_CATEGORIES: readonly string[] = [
  'document-open',
  'document-close',
  'document-protect',
  'document-print',
  'print',
  'capture',
  'document-capture',
  'redaction',
  'mode-redact',
  'form',
  'mode-form',
  'mode-annotate',
  'mode-shapes',
  'mode-insert',
  'panel-comment',
];

export const PDF_DARK_DIMMING_STORAGE_KEY = 'sasoo:pdf-dark-dimming';

/**
 * Subtle opt-in dark-mode paper dimming filter.
 * Preserves chart/figure colors without inversion while reducing white-page glare.
 */
export const PDF_DARK_DIMMING_FILTER = 'brightness(0.86) contrast(1.04)';

export function readPdfDarkDimmingPreference(): boolean {
  if (typeof window === 'undefined') return false;
  try {
    const storage = window.localStorage;
    if (!storage || typeof storage.getItem !== 'function') return false;
    return storage.getItem(PDF_DARK_DIMMING_STORAGE_KEY) === 'on';
  } catch {
    return false;
  }
}

export function writePdfDarkDimmingPreference(enabled: boolean): void {
  if (typeof window === 'undefined') return;
  try {
    const storage = window.localStorage;
    if (!storage || typeof storage.setItem !== 'function') return;
    storage.setItem(PDF_DARK_DIMMING_STORAGE_KEY, enabled ? 'on' : 'off');
  } catch {
    // Ignore restricted storage environments.
  }
}

export interface EvidenceHighlightStyle {
  color: string;
  opacity: number;
  strokeColor: string;
  strokeWidth: number;
}

/**
 * Brand-aligned AI evidence citation highlight colors for EmbedPDF annotations.
 */
export function getEvidenceHighlightStyle(theme: 'light' | 'dark'): EvidenceHighlightStyle {
  if (theme === 'dark') {
    return {
      color: '#9E82FA',
      opacity: 0.22,
      strokeColor: '#9E82FA',
      strokeWidth: 1.5,
    };
  }
  return {
    color: '#683DCC',
    opacity: 0.14,
    strokeColor: '#683DCC',
    strokeWidth: 1.5,
  };
}

/**
 * Sasoo 디자인 토큰(#EFEFF1 / #FFFFFF / #683DCC, 다크 #0A0A0B / #17171A / #9E82FA)을
 * EmbedPDF Shadow DOM 테마에 그대로 매핑한다.
 */
export const SASOO_EMBEDPDF_THEME: Omit<ThemeConfig, 'preference'> = {
  light: {
    background: {
      app: '#EFEFF1',
      surface: '#FFFFFF',
      surfaceAlt: '#EFEFF1',
      elevated: '#FFFFFF',
      overlay: 'rgba(24, 24, 27, 0.42)',
      input: '#FFFFFF',
    },
    foreground: {
      primary: '#18181B',
      secondary: '#52525B',
      muted: '#686872',
      disabled: '#A1A1AA',
      onAccent: '#FFFFFF',
    },
    border: {
      default: '#E4E4E7',
      subtle: '#EFEFF1',
      strong: '#D4D4D8',
    },
    accent: {
      primary: '#683DCC',
      primaryHover: '#5221B6',
      primaryActive: '#461B9E',
      primaryLight: 'rgba(104, 61, 204, 0.1)',
      primaryForeground: '#FFFFFF',
    },
    interactive: {
      hover: '#EFEFF1',
      active: '#E4E4E7',
      selected: 'rgba(104, 61, 204, 0.12)',
      focus: '#683DCC',
      focusRing: 'rgba(104, 61, 204, 0.25)',
    },
    state: {
      error: '#B91C1C',
      errorLight: 'rgba(220, 38, 38, 0.1)',
      warning: '#A04B08',
      warningLight: 'rgba(217, 119, 6, 0.12)',
      success: '#16783A',
      successLight: 'rgba(22, 163, 74, 0.12)',
      info: '#683DCC',
      infoLight: 'rgba(104, 61, 204, 0.1)',
    },
  },
  dark: {
    background: {
      app: '#0A0A0B',
      surface: '#17171A',
      surfaceAlt: '#202024',
      elevated: '#202024',
      overlay: 'rgba(0, 0, 0, 0.65)',
      input: '#17171A',
    },
    foreground: {
      primary: '#F4F4F5',
      secondary: '#A1A1AA',
      muted: '#8A8A94',
      disabled: '#52525B',
      onAccent: '#18181B',
    },
    border: {
      default: '#2A2A30',
      subtle: '#202024',
      strong: '#3F3F46',
    },
    accent: {
      primary: '#9E82FA',
      primaryHover: '#B09CFC',
      primaryActive: '#8B6BF7',
      primaryLight: 'rgba(158, 130, 250, 0.16)',
      primaryForeground: '#18181B',
    },
    interactive: {
      hover: '#202024',
      active: '#2A2A30',
      selected: 'rgba(158, 130, 250, 0.18)',
      focus: '#9E82FA',
      focusRing: 'rgba(158, 130, 250, 0.3)',
    },
    state: {
      error: '#EF5A5A',
      errorLight: 'rgba(239, 90, 90, 0.16)',
      warning: '#F59E0B',
      warningLight: 'rgba(245, 158, 11, 0.16)',
      success: '#34C77B',
      successLight: 'rgba(52, 199, 123, 0.16)',
      info: '#9E82FA',
      infoLight: 'rgba(158, 130, 250, 0.16)',
    },
  },
};

export const SASOO_KOREAN_LOCALE: Locale = {
  code: 'ko',
  name: '한국어',
  translations: {
    search: {
      placeholder: '본문 검색',
      caseSensitive: '대소문자 구분',
      wholeWord: '단어 단위',
      resultsFound: '{count}개 일치',
      page: '{page}쪽',
    },
    zoom: {
      in: '확대',
      out: '축소',
      fitWidth: '너비 맞춤',
      fitPage: '페이지 맞춤',
      marquee: '영역 확대',
      menu: '배율 메뉴',
      level: '배율 ({level}%)',
      dragTip: '드래그해 확대할 영역을 선택하세요',
    },
    pan: {
      toggle: '손바닥 이동',
    },
    pointer: {
      toggle: '텍스트 선택',
    },
    capture: {
      screenshot: '영역 캡처',
      dragTip: '드래그해 캡처할 영역을 선택하세요',
      title: '캡처 미리보기',
      download: '저장',
      cancel: '취소',
    },
    document: {
      menu: '문서 메뉴',
      open: '열기',
      close: '닫기',
      print: '인쇄',
      protect: '보안',
      export: 'PDF 내보내기',
      fullscreen: '전체 화면',
      loading: 'PDF를 불러오는 중...',
    },
    emptyState: {
      title: '열린 문서가 없어요',
      description: 'PDF 문서를 불러오면 여기에 표시돼요.',
      descriptionMulti: '여러 문서를 탭으로 볼 수 있어요.',
      openButton: '문서 열기',
      supportedFormats: '지원 형식: PDF',
    },
    passwordPrompt: {
      title: '암호가 필요해요',
      required: '이 PDF는 암호로 보호되어 있어요. 암호를 입력해 주세요.',
      incorrect: '암호가 맞지 않아요. 다시 입력해 주세요.',
      incorrectWarning: '암호가 일치하지 않아요.',
      label: '암호',
      placeholder: '문서 암호 입력',
      open: '열기',
      opening: '여는 중...',
      cancel: '취소',
      close: '닫기',
    },
    documentError: {
      title: 'PDF를 열지 못했어요',
      unknown: '알 수 없는 오류가 발생했어요.',
      errorCode: '오류 코드: {code}',
      close: '닫기',
    },
    panel: {
      sidebar: '사이드바',
      search: '검색',
      comment: '메모·주석',
      thumbnails: '미리보기',
      outline: '목차',
      annotationStyle: '필기 스타일',
      redaction: '가리기',
    },
    menu: {
      viewControls: '보기 설정',
      zoomControls: '배율 설정',
      moreOptions: '더 보기',
    },
    outline: {
      title: '목차',
      loading: '목차를 불러오는 중...',
      noOutline: '목차가 없는 문서예요',
      noBookmarks: '이 문서에는 북마크가 없어요',
    },
    page: {
      settings: '페이지 보기',
      single: '한 페이지',
      twoOdd: '두 페이지 (홀수)',
      twoEven: '두 페이지 (짝수)',
      vertical: '세로 스크롤',
      horizontal: '가로 스크롤',
      spreadMode: '페이지 배치',
      scrollLayout: '스크롤 방향',
      rotation: '회전',
      next: '다음 페이지',
      previous: '이전 페이지',
    },
    rotate: {
      clockwise: '시계 방향 회전',
      counterClockwise: '반시계 방향 회전',
    },
    selection: {
      copy: '선택 복사',
    },
    mode: {
      view: '보기',
      annotate: '필기',
      shapes: '도형',
      form: '양식',
      redact: '가리기',
      insert: '삽입',
    },
    annotation: {
      text: '메모',
      highlight: '형광펜',
      strikeout: '취소선',
      underline: '밑줄',
      squiggly: '물결 밑줄',
      rectangle: '사각형',
      circle: '원',
      line: '선',
      arrow: '화살표',
      polygon: '다각형',
      polyline: '꺾은선',
      ink: '자유 필기',
      inkHighlighter: '자유 형광펜',
      stamp: '스탬프',
      caret: '삽입 기호',
      insertText: '텍스트 삽입',
      replaceText: '텍스트 교체',
      freeText: '텍스트 상자',
      square: '사각형',
      style: '필기 스타일',
      styles: '{type} 스타일',
      defaults: '{type} 기본값',
      color: '색상',
      opacity: '투명도',
      blendMode: '혼합 모드',
      strokeWidth: '선 굵기',
      strokeColor: '선 색상',
      borderStyle: '테두리 스타일',
      fillColor: '채우기 색상',
      fontSize: '글자 크기',
      fontFamily: '글꼴',
      textAlign: '가로 정렬',
      verticalAlign: '세로 정렬',
      lineEnding: '선 끝 모양',
      lineStart: '시작점',
      lineEnd: '끝점',
      font: '글꼴',
      fontColor: '글자 색상',
      backgroundColor: '배경 색상',
      noStyles: '변경할 스타일이 없어요.',
      noStylesStamp: '스탬프에는 스타일 옵션이 없어요.',
      selectAnnotation: '주석을 선택하면 스타일을 바꿀 수 있어요.',
      deleteSelected: '선택한 주석 삭제',
      deleteAllSelected: '선택 삭제',
      multiSelect: '{count}개 주석 선택됨',
      group: '묶기',
      ungroup: '묶기 해제',
      moreTools: '도구 더 보기',
      addLink: '링크 추가',
      removeLink: '링크 제거',
      gotoLink: '링크로 이동',
      comment: '코멘트',
      callout: '말풍선',
      redact: '가리기',
      overlayText: '덮어쓸 텍스트',
      overlayTextPlaceholder: '예: 비공개',
      rotation: '회전',
    },
    insert: {
      image: '이미지',
      rubberStamp: '스탬프',
    },
    history: {
      undo: '실행 취소',
      redo: '다시 실행',
    },
    comments: {
      page: '{page}쪽',
      commentCount: '메모 {count}개',
      commentCountPlural: '메모 {count}개',
      addComment: '메모 입력...',
      addReply: '답글 입력...',
      showAllAnnotations: '모든 주석 펼치기',
      closeAllAnnotations: '모든 주석 접기',
      save: '저장',
      cancel: '취소',
      edit: '수정',
      delete: '삭제',
      showMore: '더 보기',
      showLess: '접기',
      emptyState: '형광펜이나 필기를 추가하면 여기에 메모가 모여요.',
    },
    blendMode: {
      normal: '보통',
      multiply: '곱하기',
      screen: '스크린',
      overlay: '오버레이',
      darken: '어둡게',
      lighten: '밝게',
      colorDodge: '색상 닷지',
      colorBurn: '색상 번',
      hardLight: '하드 라이트',
      softLight: '소프트 라이트',
      difference: '차이',
      exclusion: '제외',
      hue: '색조',
      saturation: '채도',
      color: '색상',
      luminosity: '광도',
    },
    print: {
      title: '인쇄 설정',
      loading: '문서를 준비하는 중...',
      pages: '인쇄할 페이지',
      all: '전체 페이지',
      current: '현재 페이지 ({currentPage}쪽)',
      specify: '페이지 지정',
      specifyEG: '예: 1-3, 5, 8-10',
      total: '전체 {totalPages}쪽',
      annotation: '필기·주석 포함',
      printing: '인쇄 중...',
      print: '인쇄',
      cancel: '취소',
    },
    common: {
      close: '닫기',
      back: '뒤로',
      cancel: '취소',
    },
    link: {
      title: '링크 삽입',
      url: 'URL',
      page: '페이지',
      enterUrl: 'URL 입력',
      enterPage: '페이지 번호 입력',
      pageRange: '1쪽 ~ {totalPages}쪽',
      link: '연결',
    },
    stamp: {
      title: '스탬프',
      allStamps: '모든 스탬프',
      export: '스탬프 내보내기',
      emptyState: '선택한 보관함에 스탬프가 없어요.',
      createFromSelected: '스탬프 만들기',
      createFromGroup: '그룹으로 스탬프 만들기',
      library: {
        custom: '사용자 스탬프',
      },
    },
    signature: {
      title: '서명',
      createNew: '새 서명 만들기',
      createNewWithInitials: '서명 및 이니셜 만들기',
      placeSignature: '서명',
      placeInitials: '이니셜',
      remove: '서명 삭제',
      emptyState: '저장된 서명이 없어요.',
      create: {
        title: '서명 만들기',
        draw: '그리기',
        type: '입력',
        upload: '업로드',
        signatureLabel: '서명',
        initialsLabel: '이니셜',
        clear: '지우기',
        typePlaceholder: '예: 홍길동',
        initialsPlaceholder: '예: HK',
        uploadPlaceholder: '이미지를 클릭하거나 끌어다 놓으세요',
        font: '글꼴',
        color: '색상',
        cancel: '취소',
        save: '저장',
      },
    },
  },
};

/**
 * Sasoo 백엔드의 PDF 포인트 좌표 bbox [x0, y0, x1, y1] (좌하단 원점)을
 * EmbedPDF 페이지 좌표 Rect (좌상단 원점)으로 변환한다.
 */
export function evidenceBboxToEmbedPdfRect(
  bbox: readonly number[] | null | undefined,
  pageWidth: number,
  pageHeight: number,
): Rect | null {
  if (!Array.isArray(bbox) || bbox.length !== 4 || bbox.some((n) => !Number.isFinite(n))) {
    return null;
  }
  if (!Number.isFinite(pageWidth) || !Number.isFinite(pageHeight) || pageWidth <= 0 || pageHeight <= 0) {
    return null;
  }
  const x0 = Math.min(bbox[0], bbox[2]);
  const x1 = Math.max(bbox[0], bbox[2]);
  const y0 = Math.min(bbox[1], bbox[3]);
  const y1 = Math.max(bbox[1], bbox[3]);
  const width = x1 - x0;
  const height = y1 - y0;
  if (width <= 0 || height <= 0) return null;

  const topY = pageHeight - y1;
  const clampedX = Math.max(0, Math.min(x0, pageWidth));
  const clampedY = Math.max(0, Math.min(topY, pageHeight));
  const clampedW = Math.min(width, pageWidth - clampedX);
  const clampedH = Math.min(height, pageHeight - clampedY);
  if (clampedW <= 0 || clampedH <= 0) return null;

  return {
    origin: { x: clampedX, y: clampedY },
    size: { width: clampedW, height: clampedH },
  };
}
