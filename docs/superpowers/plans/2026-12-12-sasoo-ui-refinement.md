# Sasoo에서 원문과 분석을 함께 읽기 위한 UI 정리안

2026-12-12 (2026-12-13 구현 및 검증 완료) | 구현 완료 | 현재 작업본 기준

**첫 변경은 Workbench 분석 탭 한 곳으로 한정한다.** 탭을 한 줄에 두고, 패널을 줄여도 선택한 탭이 보이게 한다. 같은 논문과 창 크기에서 첫 본문이 시작하는 위치, 탭의 발견 가능성, 키보드 이동을 변경 전후로 비교한다.

## 화면 구성

🔶 아래는 배치 제안이다. 수치는 구현 후 조정할 초기값이다.

```text
Home       PDF를 놓거나 파일 선택                       [PDF 선택]
           최근 논문                                  전체 보기
           제목 / 최근 날짜 / 분석 상태                 기존 보조 정보

Library    [논문 검색                       ] [필터] [정렬] [보기]
           연도 2025 ×    분석 완료 ×                  전체 해제
           제목                            분야   날짜   상태

Workbench  기존 헤더와 PDF 표시 제어
           PDF 원문       │ 분석 중  3/6   현재 단계      [단계 보기]
                          │ 요약   …   용어 사전   그림   표   …  〉
                          │ ━━━
                          │ 분석 본문과 원문 근거
                          │                 [토의 열기]
```

분석 단계와 필터 값은 예시다. 기존 탐색창, PDF 분할 비율과 드래그 및 키보드 조절 방식, 토의창의 열기/닫기 방식은 유지한다. 새 고정 열을 추가하지 않는다.

## 디자인 기준

- [Google Gemini Frontend Design](https://github.com/google-gemini/demolab/tree/main/skills/gemini-frontend-design)에서 도구 화면을 바로 작업 내용으로 시작하고 글자 크기와 강조색으로 위계를 만드는 원칙을 채택한다. 기존 패널 안의 구획은 여백과 가는 선으로 나눈다.
- ✅ 현재 밝은 배경 #F7F7F8, 표면 #FFFFFF, 강조 #683DCC, 어두운 테마 강조 #9E82FA를 유지한다. Lucian의 page/surface/ink/line/accent는 각각 기존 bg/surface/fg/border/accent에 연결한다. 전역 테마를 추가하지 않는다.
- 🔶 새로 손대는 조작부만 제목 18px/600, 본문과 입력 14px, 보조 정보 13px로 시작한다. 간격은 아이콘과 글자 8px, 조작 그룹 12px, 구획 16px. 논문 본문, 수식, 코드, PDF 배율은 유지한다. 일반 글자 대비 4.5:1 이상을 확인한다.
- 1024×680은 Electron 최소 창이다. 1280×800, 1440×900에서도 패널 실제 너비에 맞춰 동작한다. 좁으면 Library 검색창을 한 줄로 분리하고, 분석 탭만 가로 스크롤한다. 화면 전체 가로 스크롤은 허용하지 않는다.
- Gemini CLI 제안에서 단일 밑줄 탭과 전송/중지 병행을 채택했다. 제안의 고정 사이드바 폭, 분할 비율 변경, 임의 보라색 Beam은 제외했다. 실제 코드와 패키지 옵션을 우선한다.

## 변경 목록과 구현 순서

아래 파일 위치는 다음 경로 기준이다. 줄 번호는 작업본에서 확인한 시작점이다.

```text
sasoo/frontend/src/
```

### 1. P0 분석 탭을 한 줄로 정리

[Lucian #048 Swipe-linked underline tabs](https://lucianlabs.dev/en/uxui-prompt/#048)

```text
components/AnalysisPanel.tsx:798,932,1026
components/workbench/AnalysisTabs.tsx   신규
components/ui/SelectionIndicator.tsx    재사용 검토
index.css:514                          공통 segmented-control 유지
```

✅ 현재 버튼 그룹은 줄바꿈을 허용한다. Review 지도와 Synthesis 중 하나만 표시하므로 한 번에 7개다.

🔶 탭 정의와 선택 함수는 부모에 남겨 요약 스크롤 복원과 인용 이동을 보존한다. 자식은 목록, 선택 키, 선택 콜백을 받는다. 목록에만 아래 스타일을 적용한다.

```css
.analysis-tabs { display: flex; min-width: 0; overflow-x: auto; }
.analysis-tabs > button { flex: none; white-space: nowrap; border-bottom: 2px solid transparent; }
.analysis-tabs > button[aria-pressed="true"] { border-color: rgb(var(--accent)); }
```

기존 버튼과 aria-pressed를 유지하고 Tab, Shift+Tab, Enter, Space로 조작한다. 키보드 포커스와 선택 상태를 구분한다. 선택 변경과 ResizeObserver 통지 때 탭 바 내부에서만 가려진 만큼 이동한다. 양 끝은 더 볼 항목이 있을 때만 페이드와 이동 버튼을 표시한다. 기존 선택 배경은 이 영역에서만 빼고 밑줄 하나만 그린다. 본문 스와이프는 텍스트 선택과 충돌하므로 제외한다.

**통과 조건** 375px 패널에서 마지막 탭까지 마우스와 키보드로 접근 가능하다. PDF 접기/복귀, 인용으로 탭 변경, 요약 복귀 후 선택과 읽던 위치가 유지된다. 변경 전 두 줄이던 폭에서 본문 시작점이 위로 이동한다.

✅ **실측 결과 (2026-12-13)**: 373px 좁은 패널에서 탭 줄 수 `2줄 → 1줄`, 탭 높이 `86px → 36px`, 첫 본문 시작점 `228px → 165px` (`-63px`). 일반 창(`1024×680`, `1280×800`, `1440×900`)에서도 `188px → 165px` (`-23px`), 전체 가로 스크롤 `0`. 키보드 `Tab`/`Shift+Tab`/`Enter` 마지막 탭(`레시피`) 이동·포커스 구분, PDF 접기/복귀, 인용 이동 후 요약 스크롤 복원(`508px`) 확인. (`docs/validation/ui-refinement-2026-12-12-tabs/`)

### 2. P0 진행 상태와 결과 탐색 분리

[Lucian #454 Agent task steps](https://lucianlabs.dev/en/uxui-prompt/#454)

```text
components/AnalysisPanel.tsx:948–1024
components/ProgressTracker.tsx:44
```

✅ 현재 진행 단계 버튼과 단계별 산출물 확인이 별도로 존재한다. 완료 시 축약 표시도 이미 있다.

🔶 실행 중에는 상태, 실제 완료 수/전체 수, 현재 작업과 단계 보기 버튼을 먼저 둔다. 상세를 펼치면 기존 단계 버튼을 세로로 배치한다. 실패와 다음 조치는 접힌 상태에서도 노출한다. 완료 후 축약과 산출물 확인은 유지한다. 여러 단계가 동시에 실행되면 한 단계만 실행 중인 것처럼 쓰지 않는다. 진행률은 기존 progressRatio를 사용한다. 데모 타이머는 제외한다.

**통과 조건** 대기, 실행, 건너뜀, 부분 완료, 실패, 완료를 각각 확인한다. 기존 단계 이동과 재시도 경로가 살아 있고 산출물 누락이 성공으로 표시되지 않는다.

✅ **실측 결과 (2026-12-13)**: 6개 상태 모두 검증 완료. 375px 동시 실행 헤더 `227px → 143px` (`-84px`), 1024px 실행 `171px → 128px` (`-43px`), 부분 완료/산출물 누락 `245px → 170px` (`-75px`), 대기 `173px → 120px` (`-53px`), 실패 `171px → 152px` (`-19px`, 접힌 상태에서도 실패 단계·원인·재분석 안내 노출). 동시 실행 시 복수 단계명 표기(`인용 분석 · 시각 자료 (2개 동시)`), 세로 단계 클릭 이동(`phaseJumpOk: true`), 건너뛴 단계 연결선 중립 회색 분리 확인. (`docs/validation/ui-refinement-2026-12-12-progress/`)

### 3. P1 Home의 PDF 선택 동작 통합

[Lucian #032 Drag-and-drop upload](https://lucianlabs.dev/en/uxui-prompt/#032)

```text
pages/Home.tsx:133–179
components/home/UploadPanel.tsx:121,214–278
components/home/RecentPaperRow.tsx
```

✅ 미선택 상태에서 헤더 버튼과 아래 점선 영역이 파일 선택을 제공한다. 업로드 100% 뒤 파싱 단계가 있다.

🔶 클릭 가능한 점선 영역 안에 안내와 PDF 선택 문구를 함께 배치한다. 버튼 안에는 span만 사용하고 파일 입력은 밖에 둔다. 처음에는 파일 형식과 제한 안내를 노출하고 재방문 시 세로 여백을 줄인다. 파일 선택 후에는 파일명, 크기, 기존 설정과 실행 동작을 유지한다. 드래그 강조는 레이아웃 크기를 바꾸지 않는다.

**통과 조건** 클릭 한 번에 선택창 한 번, 키보드 선택, 드롭, 취소, 잘못된 파일, 재시도를 확인한다. 파싱 중에 분석 완료를 표시하지 않는다. 재방문 시 최소 창에서 최근 논문 첫 행이 보이는지 확인한다.

✅ **실측 결과 (2026-12-13)**: 미선택 버튼 수 `2개 → 1개`(내부 `span`/SVG만 사용, `<input type="file">` 외부 분리). 업로드 영역 높이 `278px → 116px`(첫 방문, `-162px`) / `88px`(재방문, `-190px`). 재방문 최소 창(`1024×680`)에서 최근 논문 첫 행 하단이 `643px → 381px`(`-262px`)로 올라와 상위 3개 행 전체가 한 화면에 노출. 드래그 중 레이아웃 크기 불변(`732×62px → 732×62px`), 파싱 중 `분석 완료` 미표시 확인. (`docs/validation/ui-refinement-2026-12-12-p1/`)

### 4. P1 Library에서 조건 하나씩 해제

[Lucian #092 Empty search that loosens filters](https://lucianlabs.dev/en/uxui-prompt/#092)

```text
pages/Library.tsx:290,334,390,480,596–635
hooks/usePapers.ts:153–164
components/ui/ContentState.tsx
```

🔶 검색 바로 아래에 적용 중인 조건만 해제 버튼으로 표시한다. 검색 결과가 없을 때도 같은 행을 유지한다. 빈 서재에는 PDF 추가, 검색 결과 없음에는 전체 해제, 오류에는 다시 시도를 제공한다. 기존 ContentState의 단일 액션을 재사용한다. 선택한 필터가 없으면 행 높이도 없앤다.

```tsx
// Keep other filters and reset pagination through usePapers.
setFilters({ year: undefined });
// Clear both the field and the debounced query.
setSearchValue('');
setSearch('');
```

태그는 선택한 값만 제거한다. 현재 페이지 자료로 조건 해제 후 전체 결과 수를 추정하지 않는다. 삭제 대기 중인 마지막 행이 숨겨진 경우와 서버 결과 0건을 구분한다.

**통과 조건** 검색 입력 직후 해제해도 이전 검색어가 돌아오지 않는다. 개별 해제 시 다른 조건과 정렬이 유지되고 1페이지로 돌아간다. 오류, 로딩, 삭제 취소, 빈 서재에서 잘못된 해제 안내가 나오지 않는다.

✅ **실측 결과 (2026-12-13)**: 조건 미적용 시 칩 행 높이 `0px`, 조건 적용 및 0건 검색 시 `43px` 유지(`검색 "..."`, `연도 2025`, `분석 완료` + `전체 해제`). 0건 상태에서 검색 칩만 해제하면 `연도 2025`·`분석 완료`와 정렬이 유지된 채 1페이지 결과 복구, `usePapers.ts`의 300ms 디바운스 타이머 즉시 취소로 입력 직후 해제 시 이전 검색어 복귀 없음. `760×680` 좁은 폭에서 검색창 1줄 분리 및 가로 오버플로 `0`, 빈 서재(`PDF 추가`)·오류(`다시 시도`)·삭제 대기 마지막 행 구분 확인. (`docs/validation/ui-refinement-2026-12-12-p1/`)

### 5. P2 토의 입력창의 긴 대기 표시

[Lucian #452 AI prompt box](https://lucianlabs.dev/en/uxui-prompt/#452) / [Libraries.dev Border Beam](https://libraries.dev/beam) / [npm 1.4.1](https://www.npmjs.com/package/border-beam/v/1.4.1)

```text
components/ChatPanel.tsx:100,226,263,409,569,711
index.css:1551–1563,2089
```

✅ 이미 112px까지 자동 확장되고 답변 중 추가 질문이 가능하다. 헤더 Orb와 메시지 작성 중 표시가 있다. 입력창 포커스는 외부 그림자를 사용한다.

🔶 기본안은 입력 크기와 버튼 정렬만 다듬는다. Beam은 별도 실험으로 헤더 Orb의 thinking 동작을 대체한다. 답변을 기다리는 동안 입력창 아래 가는 선만 움직인다. 메시지의 상태 텍스트는 남기고 중복 점멸은 멈춘다. 전송과 중지는 독립 버튼으로 유지한다.

```tsx
// Proposed UI only. Keep the wrapper mounted to preserve focus.
<div className="discussion-input-shell">
  <BorderBeam size="line" colorVariant="ocean" strength={0.4}
    theme={resolvedTheme} active={showBeam}>
    <div className="chat-composer">{/* Existing input and buttons */}</div>
  </BorderBeam>
</div>
```

resolvedTheme은 앱에서 결정한 light/dark 값이다. showBeam은 창과 토의가 보이고 실제 busy가 3초를 넘으며 모션 감소가 꺼져 있을 때만 참이다. 중지, 종료, 오류, 논문 전환, 닫기에서 타이머를 해제한다. 포커스 링은 클리핑 밖의 shell에 둔다. 포커스와 입력값이 유지돼야 한다. 위 코드는 설계 예시이며 두 변수는 구현 시 연결한다.

| Beam 후보 | 결정 | 이유 |
|---|---|---|
| 토의 입력 하단 | **채택·적용** | 긴 응답 대기(>3초)를 입력 위치에서 확인. 다크 `strength=0.4`, 라이트 `0.72` 보정 |
| Home 파싱 중 파일 영역 | **채택·적용** | 업로드 100% 이후 실제 진행률을 모르는 긴 파싱(>3초)에만 `useLongWaitBeam` 공유 훅으로 적용. 중복 `.shimmer-label` 제거, 업로드 진행률 바 구간(0–99%)은 비활성 |
| 분석 진행 바, PDF, 표 행, 전송 버튼 | 제외 | 수치와 겹치거나 읽기와 조작을 방해 |

✅ `border-beam@1.4.1` 설치 및 적용 완료 (`sasoo/frontend/package.json`, 공용 훅 `hooks/useLongWaitBeam.ts`).

```bash
cd sasoo/frontend
pnpm add border-beam@1.4.1
```

**통과 조건** 짧은 응답에는 효과가 없고 중지 후 사라진다. 한글 조합 입력, Shift+Enter, 추가 질문, 읽기 전용, 선택 인용, 포커스 링을 확인한다. 동일 PDF 스크롤과 채팅 중 성능을 전후 비교해 프레임 저하나 잘림이 있으면 효과를 제외한다.

✅ **실측 결과 (2026-12-13)**: 입력 글자 크기 `12px → 14px`, 메시지 대기 점멸 점 `3개 → 0개`("답변을 작성하고 있어요" 텍스트로 통일), 포커스 링 외부 `.discussion-input-shell` 유지(`overflow: visible`, 잘림 없음). 3초 미만 짧은 응답·중지·모션 감소·숨김 탭·오류·논문 전환 시 즉시 비활성. PDF 동시 스크롤 성능 `8.39ms (119.2 fps) → 8.45ms (118.3 fps)`, p95 `8.4ms` 동일(프레임 저하 없음). Home 대안 역시 업로드 중(`0–99%`) 및 3초 미만 파싱에서 비활성, 3초 초과 파싱에서만 하단 라인 활성 확인. (`docs/validation/ui-refinement-2026-12-12-p2/`)

## 실행 및 검증

1. 각 변경을 독립적으로 적용한다. 같은 테스트 데이터에서 변경 전후 화면을 저장한다. 실제 개인 서재와 유료 모델 호출 없이 격리된 상태별 응답을 사용한다.
2. 기존 DOM 테스트에 탭 노출, 단계 이동, 파일 선택, 필터 해제, 답변 중 동시 조작 사례를 추가한다. 레이아웃과 클리핑은 실제 Chromium/Electron에서 확인한다.
3. 최소 창과 두 일반 창에서 밝은/어두운 테마를 확인한다. 375px는 패널 단독 검사에 사용한다. 키보드 전용, 모션 감소, 콘솔 오류, PDF 스크롤과 포커스 유지를 기록한다.
4. Lucian 코드를 직접 이식할 때 원본 MIT 고지를 유지한다. 데모 데이터나 자동 완료 로직은 가져오지 않는다.

```bash
cd sasoo/frontend
pnpm exec tsc --noEmit
pnpm test
pnpm lint
pnpm build
```

## 구현·검증 요약 (2026-12-13)

- **자동 검증**: `pnpm exec tsc --noEmit` 통과, `pnpm test` **62개 파일 / 499개 테스트** 통과, `pnpm lint`(`--max-warnings 0`) 통과, `pnpm build` 통과, Electron 단위 테스트 **8개 파일 / 37개 테스트** 통과.
- **대비 검증 (WCAG AA ≥ 4.5:1)**: 밝은/어두운 테마 주요 텍스트 토큰 전 조합 `5.15:1`–`18.00:1`, CTA 버튼 `6.71:1`(라이트) / `5.93:1`(다크) 확인.
- **실제 macOS Electron vibrancy 점검 및 미세 조정**:
  1. macOS vibrancy 위 플로팅 토의 카드(`.platform-darwin .chat-floating-card`) 투명도를 `0.72/0.66 → 0.88/0.90`(`--vibrancy-chat-card-tint`, `prefers-reduced-transparency: reduce` 시 `1.0` 복구)로 상향해 다크 모드에서 뒤쪽 분석 본문 비침을 제거.
  2. 다크 모드 토의 입력 포커스 링(`.dark .discussion-input-shell:focus-within`) 대비를 `border 0.78 / shadow 0.22`로 보강.
  3. 세로 단계 목록에서 건너뛴 단계(`skipped`)의 연결선을 초록색(`success`)에서 중립 경계선(`border`)으로 분리.
  4. `border-beam@1.4.1` `line` 프리셋의 라이트 모드 낮은 기본 불투명도(`strokeOpacity: 0.16` vs 다크 `1.14`)를 보정해 라이트 `strength=0.72` / 다크 `strength=0.4`로 균형 맞춤.
- **라이선스 고지**: Lucian UX/UI Prompt 이식 파일(`AnalysisTabs.tsx` #048, `ProgressTracker.tsx` #454, `UploadPanel.tsx` #032, `Library.tsx` #092, `ChatPanel.tsx` #452)에 MIT 라이선스 출처 주석 유지, 데모 데이터·가짜 타이머 미포함.
- **macOS 패키징 스모크 검증 (`Darwin arm64`)**: `sasoo/package.json`의 `build.files`에 `!backend-rust`, `!contract-fixtures`, `!docs`, `!graphify-out` 제외 규칙을 추가해 `app.asar` 크기 `7.1GB → 20MB`, `Sasoo-1.3.0-arm64-mac.zip` `3.0GB → 306MB`로 정상화. `pnpm verify:mac-artifact`(`latest-mac.yml` sha512/size 및 ZIP 압축 해제·`.app` 검사) 통과 및 `./dist/mac-arm64/Sasoo.app/Contents/MacOS/Sasoo` 번들 백엔드 기동·화면 렌더 스모크 확인(로컬 venv Python `3.14.6` 기준, 릴리스 정식 빌드는 CI Python `3.12` 기준).
