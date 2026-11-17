# Electron 개발 셸 실제 관측

이 문서는 대화형 실행에서 관측한 터미널 출력과 macOS 접근성 트리의 핵심 행을 옮긴 것이다. 원본 터미널 PTY 전체 transcript와 전체 접근성 트리 파일은 저장하지 않았다. Electron screenshot도 저장하지 않았다. 제품 브라우저 screenshot은 같은 폴더의 별도 PNG 파일이다.

## 실행 경계

- 새로운 fixture 생성 명령: `cargo test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml --test synthetic_server_binary export_react_validation_fixture -- --ignored --nocapture`. 실제 출력은 `electron-fixture-export.log`에 저장했다. 출력 root: `/var/folders/tv/bvyx2h2x1817d915v2jhwhsm0000gn/T/sasoo-react-synthetic-rxl4xW`.
- Vite 개발 서버 명령: `SASOO_DEV_BACKEND=rust-synthetic SASOO_RUST_DEV_PORT=19872 pnpm dev:frontend`. 터미널에서 `VITE v8.2.1 ready in 103 ms`, `Local: http://127.0.0.1:5173/` 관측.
- Electron 명령: `SASOO_DEV_BACKEND=rust-synthetic SASOO_RUST_DEV_PORT=19872 SASOO_RUST_ISOLATED_ROOT=/var/folders/tv/bvyx2h2x1817d915v2jhwhsm0000gn/T/sasoo-react-synthetic-rxl4xW pnpm dev:electron`. 터미널에서 `[Main] Selected backend port 19872`, `[PythonManager] FastAPI server is ready`, `[Main] Rust synthetic backend started successfully` 관측. `PythonManager`와 `FastAPI`는 기존 manager 로그의 이름이며 실행한 binary는 `sasoo/backend-rust/target/debug/sasoo-backend`였다.
- `http://127.0.0.1:5173/health`와 `http://127.0.0.1:19872/health`의 `instance_proof` 비교 출력: `vite_proxy_matches_electron_backend= True`. 이 비교에서는 token을 출력하지 않았다.
- `lsof`에서 5173은 Vite node, 19872는 Rust binary PID 47157의 listener로 관측. Electron 종료 뒤 자체 포트 5173/19872는 닫혔고 부모 작업의 5179/19871은 유지됐다.
- 임시 `userData` 디렉터리 `/var/folders/tv/bvyx2h2x1817d915v2jhwhsm0000gn/T/sasoo-rust-electron-yUREZ2` 생성 확인. 삭제하지 않았다.

## 실제 Electron 창의 접근성 트리 발췌

1. `Window: "Sasoo"`, `HTML 콘텐츠 Sasoo, URL: 127.0.0.1:5173/`에서 `논문 업로드`, `Unsupported: 이 격리 Rust 실행 모드에서는 새 논문을 업로드할 수 없어요`, 최근 논문 `synthetic` 1건을 관측.
2. `/#/library`에서 `총 1건 분석 완료 0건`, `synthetic 워크벤치 열기`를 관측. 삭제 버튼은 접근성 트리에 없었다.
3. `/#/workbench/1`에서 PDF page `1 / 1`, `Synthetic Study`, `Abstract: A synthetic visual fixture.`, `Figure 1. Synthetic line in a box.`를 관측. `보고서 내보내기`는 disabled였고 `저장된 토의 열기. 새 질문은 Unsupported` launcher가 보였다.
4. 분석 확인 창에 `합성 분석 실행 확인`, `Rust synthetic execution입니다. 실제 공급사 호출과 비용 청구는 없어요.`가 보였다. 확인 버튼을 한 번 눌렀다.
5. 화면 상태가 `Running`으로 바뀐 뒤 `Partial`이 됐다. `요약입니다.`, `비용: Unknown / 입력 토큰: Unknown / 출력 토큰: Unknown`, `사용량을 확인하지 못해요. 비용이 0이라는 뜻은 아니에요.`를 관측했다. 이는 합성 결과 표시다.
6. 새 root DB에서 `SELECT count(*), min(state), max(state) FROM runtime_executions WHERE paper_id=1`의 결과는 `1|completed|completed`였다. `papers.status`는 `pending`이므로 화면의 `Partial`은 현재 runtime adapter 상태를 반영한다.

## 별도 검사 출력

- `pnpm build:electron`: `tsc -p electron/tsconfig.json` 완료. 실행 중인 서버가 있었으므로 마지막 변경 뒤 Electron 개발 실행 자체도 같은 TS 소스를 컴파일했다.
- `pnpm vitest run electron/backend-process-launcher.test.ts --reporter=dot`: 1 file, 2 tests passed. 상세 출력은 `electron-launcher-tests.log`.
- `pnpm tsc --noEmit`, `pnpm lint`, `pnpm vitest run --reporter=dot`: 50 files, 429 tests passed. 상세 출력은 `frontend-tsc-lint-tests.log`.
- `pnpm build`: Vite 빌드 통과. 저장된 출력 `frontend-build-pre-port-config.log`는 마지막 Vite port config 변경 이전 실행이다. 마지막 config는 실제 Vite 개발 서버와 Electron 화면에서 검증했다. 변경 뒤 production build는 안 돌려 봤음.
