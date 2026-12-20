# 과업 A: 전체 Workbench와 격리 Rust 연결

✅ 제품의 실제 `main.tsx`/`App.tsx`에서 Library → Workbench → PDF → 합성 분석 → 종합/레시피 → 목록 → 같은 논문 재진입을 검증했다. 패널 전용 validation HTML을 사용하지 않았다. 격리 Rust 서버를 명시적으로 선택하는 Electron 개발 셸에서도 합성 실행을 확인했다. 설치본과 기본 backend는 변경하지 않았다.

## 구현과 이유

- 기존 `PaperService::ensure_idle`, rollback-journal 전용 reader, DB writer lock, synthetic marker, 인증과 파일 경계 검증은 유지했다. `LibraryReader::with_runtime`이 `AnalysisService`의 기존 owner `Db`를 공유한다. 새 writer를 열거나 기존 guard를 해제하지 않았다.
- 목록 필터와 집계는 현재 execution 상태를 사용하고, 상세 상태는 분석 API의 판정과 맞춘다. 현재 core만 완료된 실행은 `Partial`이다. 재분석의 결과와 이전 저장 결과는 분리한다. 직접 recipe/synthesis 조회도 현재 실행에서만 읽는다.
- 설정 조회는 synthetic 환경의 DB mapper만 사용한다. OS keychain이나 실제 credential 복호화는 없다. 합성 credential marker를 실제 key 손상으로 표시하지 않는다.
- 비용에는 known subtotal과 unknown 요청 수를 구분한다. 비용과 토큰 합계를 확정하지 못한 요청이 있으면 null/Unknown이다. 단계별 호출/캐시 효율 집계는 null/Unsupported로 표시하며 0건으로 꾸미지 않는다. 합성 응답의 usage 수치를 실제 청구로 해석하지 않는다.
- 제품 capability가 업로드, 삭제, 설정 저장, 새 채팅, 읽기 안내와 그림 설명 생성, 별도 종합 생성, 보고서 생성을 비활성화한다. PDF, 저장된 대화와 분석 본문은 읽을 수 있다.

상세 목록은 [API-INVENTORY.md](API-INVENTORY.md), UI/Electron 변경은 [frontend.md](frontend.md)를 참조한다.

## 실제 listener와 회귀 검사

`workbench_reads_share_runtime_owner_and_keep_current_status`는 실제 Rust 프로세스를 띄워 아래를 확인했다. 결과는 [cost-capability-http.log](cost-capability-http.log)에 있다.

- 인증 없는 목록 요청 401, bearer가 있는 필수 읽기 200.
- 실제 합성 PDF의 byte range 0–4 요청은 206이고 `%PDF-`를 반환.
- library 밖 경로와 private extraction JSON 접근 거부.
- run 202 뒤 실제 child 실행 완료. 목록/상세는 `runtime_state=completed`, `status=partial`. status=partial 필터 total=1, completed_count=0.
- 원장 5건은 unknown 비용으로 표시. recipe/synthesis는 current_results와 일치.
- 기존 idle reader는 active/WAL runtime root를 계속 거부. 같은 root의 두 번째 서버도 owner lock 때문에 시작 거부.

기존 files_contract 7개, library_http 5개, papers_contract 8개가 통과했다([read-regression.log](read-regression.log)). 초기 새 테스트는 기존 reader가 `get_paper` 이전의 open 단계에서 WAL guard로 거부한다는 사실을 잘못 가정해 실패했다. 테스트를 open 또는 get 단계의 거부로 수정했으며 guard는 변경하지 않았다. 최초 로그 [http-test.log](http-test.log)를 보존했다.

## 실제 브라우저 증거

- Chromium headless, 1440×1000 및 768×900. 독립 브라우저 context이며 외부 URL은 차단했다.
- 실행 스크립트 [browser_check.py](browser_check.py), 결과 [browser-results.json](verified-browser/browser-results.json), binary/source identity [build.json](verified-browser/build.json).
- API 요청 42개, 분석 POST 1개. API 비정상 상태 0, console/page 오류 0, 외부 요청 0.
- PDF 1쪽의 실제 canvas와 text layer를 열고 `Synthetic Study` 선택, separator keyboard 동작을 확인했다. 한 쪽짜리 fixture이므로 다음 페이지 버튼은 disabled다. 다쪽 PDF 페이지 이동의 별도 브라우저 검증으로 일반화하지 않는다.
- 완료 후 화면의 synthesis 본문을 HTTP `current_results.synthesis`와 대조했다. DB latest가 가리키는 파일의 SHA-256과 JSON 본문도 일치했다. DB completed execution 1개, settled requests 5개.
- 좁은 viewport의 document scrollWidth=768, innerWidth=768. PDF pane 안에서는 기존 zoom/scroll 동작을 유지한다.
- 초기 자동화 시도는 중복된 버튼 이름, SPA 전환 뒤의 실제 목록 렌더 대기, 서버 준비 대기가 부족해 실패했다. 제품 오류는 관측되지 않았고 selector 범위를 명시한 뒤 새 fixture에서 전체 흐름을 다시 검증했다. 실패 로그와 당시 proxy 연결 거부 기록을 보존했다. URL 변경뿐 아니라 실제 table 렌더를 기다리고 로컬 읽기 API 준비를 확인하도록 검증 스크립트를 고쳤다.

[1440 종합 화면](verified-browser/workbench-synthesis-1440.png), [768 종합 화면](verified-browser/workbench-synthesis-768.png), [목록의 Partial](verified-browser/library-partial-1440.png), [설정 화면](verified-browser/settings-unknown-768.png).

## 증거 한계

모든 분석 본문은 synthetic response다. 실제 논문의 분석 품질, 실제 공급사 응답, 실제 청구 비용 증거가 아니다. Electron 개발 실행의 상세 관측은 frontend.md에 별도로 기록했고, DevTools console/network 전수 수집은 브라우저에서만 수행했다. 기본 Python 선택, 사용자 library/설치본, packaging/release는 범위 밖이다.

학습 메모: 실행 소유권과 읽기 가능 여부는 별개다. 기존 owner connection을 공유하면 guard를 없애지 않고 active runtime을 읽을 수 있다. 검증은 화면 상태만 보지 말고 현재 execution ID, HTTP 응답, DB artifact hash를 함께 맞춰야 한다. 과거 성공을 현재 상태로 사용하는 것이 가장 중요한 함정이다.

최종 비용 capability 보정 후 frontend TypeScript/lint/build와 431 tests가 다시 통과했다([로그](cost-capability-frontend.log)). 제품 코드 commit은 `fca9236`이며, verified-browser/build.json의 61개 소스 해시로 해당 화면 증거를 고정했다.
