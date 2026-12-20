# Sasoo Rust 잔여 과업 A–D 무료 구현과 검증

✅ 요청한 A–D의 무료 구현과 검증을 완료했다. 실제 공급사 응답과 credential을 사용하는 검증은 별도 승인 대기다. 공급사 API 호출, 실제 credential 읽기, 논문 외부 전송은 0회다. 기본 backend, 설치본, packaging과 배포는 변경하지 않았다.

## 기준과 보존

- 작업 폴더 `/Users/dongj/dev/sasoo-rust-m1-execution-20261117`, branch `codex/rust-m1-execution-20261117`. 시작 HEAD `ec0efd514a2933ce32ba882f3ae7423ac20211e5`, 최종 제품 코드 HEAD `fca9236452c8f0f0a728100e1ac5a35c5d2f46f7`.
- 시작 시 추적 파일 변경은 없고 기존 계획서/검증 자료/venv 링크만 미추적이었다. 모든 worktree와 실행 중인 process/port를 확인했다. 다른 main worktree의 많은 변경과 기존 임시 detached worktree는 건드리지 않았다. [기준 기록](baseline.json)의 status capture는 협업 구현 직후이므로 최초 관측과 별도 표기했다.
- 원래 PDF 사본 10편의 전체 SHA-256은 작업 후 10/10 일치했다([보존 검사](input-preservation.json)). 원문 PDF, 사적 anchor/추출 본문, 실제 DB와 credential은 커밋하지 않았다. 독립 합성 PDF만 regression fixture로 추가했다.
- Rust 1.94.1, Darwin arm64, Node 26.13.0, pnpm 10.32.1에서 실행했다. CI의 Node 24/pnpm 10.34.5와 같은 조합의 실행은 아니다. dependency/lockfile 변경은 없다.

## 과업 결과

| 과업 | 완료한 내용 | 증거와 범위 |
| --- | --- | --- |
| A | 같은 owner DB로 목록/상세/PDF와 runtime 연결, 현재/이전 결과 분리, 미지원 UI 비활성화, 비용/토큰 Unknown 및 효율 Unsupported, 명시적 Electron 개발 선택 | [A 보고서](task-a/REPORT.md), [제품 화면/HTTP/DB 결과](task-a/verified-browser/browser-results.json), [Electron 관측](task-a/electron-smoke-observations.md). 합성 입력만 사용 |
| B | execution ID 취소, 오래된 ID 409, child 회수 후 terminal 확정, shutdown 접수 차단, durable outcome 재반영과 unknown 차단 | [B 보고서](task-b/REPORT.md). 실제 synthetic worker kill, DB busy, server 재시작 2회와 local HTTP fake. 실제 공급사 원격 취소 증거 아님 |
| C | 상첨자 정렬 결함 수정, profile v3/patch hash 갱신, 고정 본문 표본 품질 확인 | [C 보고서](task-c/REPORT.md), [해시](task-c/HASHES.json). 3편 12쪽 36/36 anchor, 검사한 순서/중복/수치 단위 오류 0. 전체 185쪽 품질 합격 아님 |
| D | actual validation 입력과 synthetic 분리, OpenAI/Gemini fake pipeline, upload/poll ledger, 소유권/admission/예약의 단일 트랜잭션, unknown 예약 유지와 외부 transport 무예산 차단 | [D 보고서](task-d/REPORT.md), [35 targeted 검사](task-d/targeted-tests.log), [승인안](task-d/APPROVAL_DRAFT.md), [coverage](task-d/coverage.csv). 실제 공급사/credential/validation child는 미실행 |

제품 브라우저의 최종 흐름은 Library → Workbench → PDF canvas/text 선택 → 합성 분석 1회 → 종합/레시피 → 목록 → 같은 논문 재진입 → Settings다. 1440×1000과 768×900에서 API 42개, POST 1개, console/page 오류 0, 비정상 API 응답 0, 외부 요청 0이었다. 화면 본문은 HTTP current_results, DB latest artifact의 내용 및 SHA-256과 일치했다. 최종 DB는 completed execution 1건, settled request 5건이다. 바이너리는 별도 사본으로 고정했고 [61개 소스 해시](task-a/verified-browser/build.json)가 현재 코드와 일치한다.

[1440 종합 화면](task-a/verified-browser/workbench-synthesis-1440.png), [768 종합 화면](task-a/verified-browser/workbench-synthesis-768.png), [Unknown 비용과 Unsupported 효율](task-a/verified-browser/settings-unknown-768.png).

## 최종 검사

| 검사 | 결과 | 로그 |
| --- | --- | --- |
| Rust 기본 전체, locked/offline | 275 passed, 0 failed, 5 ignored | [default](cargo-default-verified.log) |
| Rust native PDF 전체, locked/offline | 301 passed, 0 failed, 5 ignored | [native](cargo-native-verified.log) |
| Frontend TypeScript/lint/test/build | 431 tests passed, 나머지 exit 0 | [최종 frontend](task-a/cost-capability-frontend.log) |
| Electron/root 단위 검사 및 TS build | 325 tests passed, build exit 0 | [Electron](electron-final.log) |
| 실제 제품 browser | 전체 흐름 통과, HTTP/DB 일치 | [최종 browser](task-a/verified-browser/browser.log) |
| 독립 코드 검토 | 발견한 P2 두 건 수정 및 회귀 검사 | [검토 기록](REVIEW.md) |
| Git whitespace 및 입력 보존 | diff check 통과, PDF 10/10 해시 일치 | [checks](checks.json), [입력](input-preservation.json) |

ignored 5개 중 1개는 manual fixture exporter이며 실제 브라우저 준비 때 별도로 실행했다. 나머지는 frozen chat corpus/page text/page blocks 3개와 M1 corpus oracle 1개다. 입력 없이 passed로 계산하지 않았고 이번 PDF 표본으로 대체하지 않았다. 과업별 중간 로그의 검사 수는 작성 시점 차이로 최종 표와 다를 수 있다.

초기 전체 native 검사에서는 다른 기본 feature 검사 빌드가 공유 target 바이너리를 덮어 PDF child 검사 2개가 422로 실패했다. 당시 바이너리가 `--pdf-operation`을 인식하지 못하는 것을 직접 확인했다. 로그 [실패 기록](cargo-native-concurrent-binary.log)을 보존하고 기본/native 검사를 순차 실행하여 최종 전체 통과를 확인했다. 테스트나 기대값을 제거하지 않았다. 이후 브라우저 검증은 실행 파일 사본을 고정해 이 경합을 피했다.

전체 cargo fmt 검사는 기존 파일의 포맷 차이 때문에 통과하지 않았으며 무관한 대량 포맷 변경을 하지 않았다. 변경 diff의 whitespace 검사는 통과했다. 검증에 만든 Rust/Vite/Electron process만 종료했고 19871/5179/19872/5173 포트가 닫혔다([정리 기록](cleanup.json)).

## 코드 기준점

- `0be0280`: native PDF 상첨자 순서와 재현 fixture, C 증거.
- `7a7ee62`: 제품 Workbench capability, 취소 상태, Electron 개발 선택.
- `75651e1`: 같은 owner HTTP, 실제 취소/복구, provider validation 입력/원장/비용 경계.
- `fca9236`: 미지원 효율 지표를 0건으로 표시하지 않도록 보정.

원격 push, merge, 기본 backend 전환과 설치본 교체는 하지 않았다. 기존 미추적 인계 문서/검증 디렉터리/venv는 보존했다.

## 다음 승인 범위

[승인 검토본](task-d/APPROVAL_DRAFT.md)은 FourierSpaceDNN 6쪽 전체 PDF와 v3 추출 본문 한 편만 대상으로 한다. OpenAI `gpt-6-luna` 1 run은 model 요청 최대 6회, 보수적 예약 USD 1.368 / 앱 상한 1.40이다. Gemini `gemini-3.8-flash` 1 run은 model 최대 6회 + upload 2회 + poll 3회, 예약 USD 9.640752 / 앱 상한 9.65다. 둘 다 실행하면 최대 17 HTTP 요청, 앱 상한 USD 11.05, 자동 재시도 0, 동시 실행 1이다.

이 비용은 평균 청구 예측이 아니라 model context 한도를 사용한 보수적 예약이다. 실제 토큰 사용량과 공급사 청구의 절대 상한은 확인하지 않았다. 승인 대상 credential source는 문서에 명시한 기존 개발 DB 한 파일뿐이다. 내용과 keychain은 열지 않았고, 승인 후에도 key/epoch/hash 조건이 맞지 않으면 전송 없이 중단한다. 실호출 또는 credential 준비는 현재 승인된 작업이 아니다.

실제 공급사 10편 × 2 provider × 8 stage coverage 160개 셀은 140개 not_run, visualization 20개 unsupported다. fake 응답으로 이를 완료 처리하지 않았다. 실제 validation child와 credential, 실제 공급사 응답/비용/화면 대조는 승인 후 별도 증거가 필요하다. Windows process 복구는 보수적으로 차단하며 실검증하지 않았다.

학습 메모: 요청 접수, child 종료, 결과 저장, 비용 확정은 서로 다른 상태다. `execution_id`와 원장으로 소유권을 묶고 HTTP/DB/화면을 함께 대조하면 취소 경합과 과거 결과의 오표시를 찾을 수 있다. 합성 성공을 실제 PDF 또는 공급사 품질의 증거로 바꾸지 않는 것이 재사용할 원칙이다.
