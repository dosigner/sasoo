# 과업 A: 제품 프런트엔드와 Electron 개발 선택

## 범위와 API 목록

제품 React 진입점은 `frontend/src/main.tsx`와 `App.tsx`로 유지했다. Electron 기본 backend도 Python이다. `SASOO_DEV_BACKEND=rust-synthetic`는 패키징되지 않은 개발 프로세스에서만 Rust를 선택한다. 이때 절대 경로의 격리 root, 내용이 `synthetic-only\n`인 `.sasoo-rust-isolated-fixture` marker, 사용 가능한 `SASOO_RUST_DEV_PORT`가 필요하다. 같은 두 환경변수로 Vite를 띄우면 proxy가 Electron 소유 Rust listener를 가리킨다.

| 제품 호출 | Rust 합성 상태 | 화면 동작 |
| --- | --- | --- |
| `GET /api/papers`, `/api/papers/{id}`, `/api/papers/{id}/pdf` | 연결됨 | Library, Workbench, PDF viewer에서 저장 상태 읽기 |
| `POST /api/analysis/{id}/run`, `GET status/results`, `POST cancel` | 연결됨 | 명시적 합성 실행, 현재 상태, execution ID가 일치하는 취소 |
| `GET /api/settings`, `/api/settings/cost`, `/api/agents` | 연결됨 | 설정, 비용, agent catalog 조회. 설정 수정은 비활성 |
| `GET /api/analysis/{id}/figures`, `/tables` | 연결됨 | status의 `saved_visuals_supported`가 참일 때만 저장된 그림과 표 조회 |
| `GET /api/analysis/{id}/recipe`, `/synthesis`, `/visualizations`, `/discussion` | 연결됨 | 현재 inline 결과와 저장 내용 조회 |
| `GET /api/analysis/{id}/experiment-plan` | 읽기 서비스만 있음 | Rust 화면에서는 선택 기능의 자동 조회를 건너뛰고 Unsupported 표시 |
| `GET /api/analysis/{id}/report` | 미연결 | Rust 화면에서 보고서 내보내기 비활성 |
| 업로드, 논문 삭제/수정, 설정 수정, 채팅 전송/초기화/삭제, 읽기 안내 생성, Figure 설명 생성, 별도 synthesis/experiment 생성 | 미연결 | 저장 내용 조회는 유지하고 생성/수정 컨트롤 비활성 또는 숨김 |

논문과 설정 응답의 `backend_mode`, `mutation_supported`, `generation_supported`로 미지원 UI를 제어한다. 분석 `runtime_state`로 Rust 실행 상태를 구분하고, `saved_visuals_supported`로 저장된 그림과 표 조회를 제한한다. 비용 화면은 `unknown_cost_count > 0`이면 알려진 비용 소계가 0이어도 총액을 `Unknown`으로 표시한다.

## 변경

- Home 업로드와 Library 삭제를 합성 Rust 모드에서 막았다. Library의 목록, 검색, 정렬, 필터, 저장된 논문 열기는 유지했다. `partial`과 `unknown` 상태에 다른 라벨을 붙였다.
- Workbench의 PDF와 저장된 분석/토의 조회를 유지했다. Agent 변경, 새 채팅, 읽기 안내와 용어 사전 생성, Figure 설명, 별도 synthesis/experiment 생성, 보고서 내보내기를 비활성화했다. 분석 확인 창은 합성 실행임을 명시한다. 취소 요청을 받으면 상태가 확정될 때까지 `Cancelling`을 표시한다.
- Settings에서 로컬 theme 선택은 유지하고 저장되는 설정 컨트롤을 비활성화했다.
- Electron 개발 선택은 기존 프로세스 manager, health proof, shutdown 계약을 재사용한다. Rust child에는 생성한 로컬 API/shutdown token과 최소 환경변수만 전달한다. 상위 프로세스의 공급사 credential은 전달하지 않는다. Rust 선택 시 임시 `userData` 디렉터리를 만든다. 패키징 앱은 Python 선택을 유지한다.

## 여기서 완료한 검사

- `sasoo/frontend`의 `pnpm tsc --noEmit`, `pnpm lint`, `pnpm build`: 통과. Vite 8.2.1 빌드 완료. 저장한 `frontend-build-pre-port-config.log`는 마지막 Vite 개발 포트 설정 변경 이전 실행이다. 해당 변경 뒤 production build는 안 돌려 봤음. TypeScript, lint, 실제 개발 서버와 Electron 셸은 변경 뒤 다시 확인했다.
- `sasoo/frontend`의 `pnpm vitest run --reporter=dot`: 50개 파일, 429개 검사 통과. 새 DOM 검사에서 Rust 채팅 전송, 보고서 내보내기, Library 삭제, 설정 수정 비활성화를 확인했다.
- `pnpm build:electron`, `pnpm vitest run electron/backend-process-launcher.test.ts`: 통과, launcher 검사 2개. Rust 실행 인수, 합성 root, child 환경에 상위 공급사 key가 없는 것을 확인했다.
- `git diff --check`: 통과.

원본 출력은 `frontend-tsc-lint-tests.log`, `frontend-build-pre-port-config.log`, `electron-launcher-tests.log`에 보존했다. 대화형 Electron 명령과 접근성 트리의 관측 발췌는 `electron-smoke-observations.md`에 기록했다. Electron screenshot은 저장하지 않았다.

## Electron 개발 셸 실제 실행

상위 과업의 전체 브라우저 경로 통과를 확인한 뒤, 새 합성 fixture root `/var/folders/tv/bvyx2h2x1817d915v2jhwhsm0000gn/T/sasoo-react-synthetic-rxl4xW`를 별도로 생성했다. 기존 부모 검증 root와 별개다. `SASOO_DEV_BACKEND=rust-synthetic SASOO_RUST_DEV_PORT=19872`로 Vite 5173을 시작하고, 같은 두 값에 새 root를 더해 `pnpm dev:electron`을 실행했다. Electron이 Rust listener 19872를 시작하고 health proof를 통과했다. Vite `/health`와 Rust 19872의 `instance_proof`가 같음을 확인했다. 따라서 화면이 다른 격리 서버의 응답을 읽는 문제를 배제했다.

Electron 실제 창의 접근성 상태에서 Home 업로드 `Unsupported`, Library 논문 1건, Workbench PDF 1쪽의 `Synthetic Study` 텍스트, disabled 보고서 내보내기, 저장된 토의 보기 launcher를 관측했다. 분석 확인 창은 `Rust synthetic execution`을 명시했고, 창에서 한 번 시작한 뒤 `Running → Partial`, 현재 요약 `요약입니다.`, recipe와 synthesis 상태, 사용량 `Unknown`을 관측했다. 새 root SQLite `runtime_executions`에는 paper 1의 `completed` 행 1개가 생겼다. 종이의 저장 status는 `pending`이고 runtime adapter가 화면의 현재 `Partial`을 표시했다. 이 결과는 합성 분석의 실제 Electron 개발 실행 증거이며 공급사 실행 증거는 아니다.

Electron과 Vite 검증 프로세스를 종료한 뒤 자체 포트 19872/5173이 닫힌 것을 확인했다. 부모의 19871/5179 listener는 유지했다. 임시 `userData` 디렉터리 `sasoo-rust-electron-yUREZ2`는 생성되었고 삭제하지 않았다.

## 증거 경계

전체 제품 브라우저 경로의 PDF range, console/network, viewport, DB 대조는 상위 과업 A의 실제 화면 검증으로 보고해야 한다. Rust 개발 선택은 release backend 전환이 아니다. 이 프런트엔드 과업에서는 공급사 호출이나 credential 조회를 실행하지 않았다. Electron 개발 셸의 DevTools console/network를 별도로 전수 검사하지는 않았다.
