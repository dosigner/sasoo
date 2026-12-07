# Task D 무료 공급사 경로 검증

**결론:** 무료 구현과 격리 fake 검사는 완료했다. 실제 공급사 호출, OS credential 접근, PDF 외부 전송은 0회다. 실제 model 응답/청구/화면 비교와 10편 검증은 미실행이다. [승인 검토본](APPROVAL_DRAFT.md)의 범위에 별도 명시 승인이 있어야 진행할 수 있다.

## 기준과 변경

- 시작 기준 `ec0efd514a2933ce32ba882f3ae7423ac20211e5`, Rust `rustc/cargo 1.94.1`. 이 worktree는 A/B/C와 공유하며 이 보고서의 테스트 시점에는 다른 작업의 commit이 진행 중이었다. 본 보고서의 범위는 Task D 코드와 아래 targeted tests다.
- targeted 검증 시 HEAD `0be0280495c8a2e954b48a5a69c5e3d492e89f07`. Task D 핵심 source SHA-256: `runtime/gateway.rs` `2046ff60e0792182f47ca8b9d260499389acc31055d3f39236be9e207293427e`, `runtime/ledger.rs` `555dd0cd88fb86a212bb6d3fd79150b44d9ff6387cbd88da3e6c0e28058fb26a`, `runtime/validation_input.rs` `b86342449c083c6ac593231dac20bfdfd73f6a1983574efea1329da57f95aed1`. Targeted log SHA-256 `028450d2dd35263a800472423bd517ec9f3e3b8d39ecd8628bdfd57aaa9a4919`.
- ✅ `runtime/validation_input.rs`: synthetic marker와 별개인 `.sasoo-rust-validation-root`를 요구한다. `validation/<execution_id>/`의 manifest, PDF, full-text, document bytes를 전체 SHA-256, frozen config, worker owner/epoch와 대조한다. 사용자 승인 참조 문자열 자체는 권한이 아니며, 호출 권한은 별도 승인 절차에 남는다.
- ✅ `runtime/ledger.rs`와 `gateway.rs`: live 요청 준비, owner/frozen identity, 동시 unresolved 포함 실행 1개, 요청 수와 USD 예약, dispatch를 하나의 SQLite Immediate transaction에서 처리한다. 각 요청의 body SHA-256, 원래 예약액, pinned rates를 원장에 기록한다. Known usage는 원장 usage event와 permit 상태로 구분하고 예약 기록은 유지한다. 원격 결과 unknown, 보고 usage가 예약보다 큰 경우 이후 전송을 차단한다. live는 `single_attempt=1`, 자동 재시도 0이다.
- ✅ `providers/transport.rs`는 공식 OpenAI/Gemini endpoint만 허용하고 redirect를 따라가지 않는다. 외부 HTTPS transport를 budget 없는 gateway에 넣으면 전송 전에 거부한다. `providers/gemini.rs`는 승인된 최대 횟수 안에서 Files 상태를 `PROCESSING`에서 `ACTIVE`까지 조회한다. upload start/finalize/status 각 HTTP를 `GeminiFilesTransport`가 별도 ledger entry로 예약한다. URL 자체와 key header는 저장하지 않고 method, URL hash, body hash를 request spec에 묶는다.
- ✅ `runtime/supervisor.rs`의 `spawn_validation_claim` → `worker.rs` validation branch → `CredentialManager` → `LedgerGateway` → `RealDriver` → `finish_partial`까지 명시적 경로를 연결했다. 기존 synthetic replay/default worker 선택을 바꾸지 않았다. `RealDriver.with_validation_pdf`는 실제 PDF/text/options identity를 문맥 provenance에 넣는다. Gemini PDF URI는 validation에서만 local visual inventory 없이 직접 PDF 입력으로 보낼 수 있다. `finish_completed`의 현재 검증은 synthetic visual provenance 전용이라 실제 validation 결과는 정확히 `partial`로 저장한다. 이를 전체 Workbench 완성으로 표현하지 않는다.
- ✅ `analysis/citation.rs`는 frozen `single_attempt=1`을 따르도록 바꿨다. 원래 citation branch가 `false`를 고정해 live budget을 막던 누락이다.

## 검사 결과와 증거 층

| 검증 | 관측 |
| --- | --- |
| targeted Rust, `cargo test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml --test ledger --test provider_local_http --test validation_input --test provider_wire --test stage_citation` | ✅ [로그](targeted-tests.log): ledger 22, local HTTP 1, validation input 3, wire 6, citation 3, **35 passed/0 failed/0 ignored** |
| 서로 다른 input mode | ✅ validation marker만 있는 격리 root에서 loader가 hash와 worker fence를 대조하고, synthetic root validator는 거부. PDF/text 변조는 거부. Rust canonical config 템플릿 두 개의 bytes/hash 대조 |
| 전체 fake pipeline | ✅ OpenAI는 validation root → memory key/Fake transport → `RealDriver` 6 stage/5 model requests → `partial`. Gemini는 같은 경로에 Files upload 2/poll 2와 URI chain 5 model requests를 더해 `partial`. 이는 **in-process fake** 증거다 |
| 실제 HTTP fake | ✅ loopback Axum에 OpenAI inline PDF/chain/usage와 Gemini upload/poll/URI chain/usage를 전송. 허용되지 않은 URL은 local-only transport에서 거부. 공식 provider host에는 연결하지 않음 |
| 수신 뒤 취소 | ✅ loopback Axum이 요청을 받은 뒤 응답 전에 대기하자 gateway 취소로 `runtime_requests=outcome_unknown`, `runtime_permits=remote_unknown`, 수신 1회, 재전송 0. 실제 공급사 처리 중단을 뜻하지 않음 |
| admission 경합/복구 상태 | ✅ barrier 동시 호출 2개 중 permit 1개만 생성. 다른 `needs_reconciliation` 실행이 있으면 새 전송 0. 예약 초과, single_attempt 누락, config hash 불일치, 보고 usage 초과도 전송 전 또는 다음 전송에서 차단 |
| 실제 validation child, OS keychain, 외부 공급사, 실제 비용 | ❓ 안 돌려 봤음. 무료 검사는 memory credential과 fake만 사용. 별도 승인 전에는 실행하지 않음 |

`git diff --check`는 targeted 검증 시 출력 없이 종료했다. 전체 Rust default/native와 프런트 및 브라우저 검사는 통합 소유자가 별도 수행한다. 이 보고서의 fake 검사는 실제 공급사 응답이나 실제 user credential 사용의 증거가 아니다.

## 입력, 가격과 coverage

- ✅ 첫 후보 FourierSpaceDNN PDF, v3 text/document/options 및 고정 12쪽 품질 증거는 [C 보고서](../task-c/REPORT.md)와 [C 해시 목록](../task-c/HASHES.json)에 고정했다. 36/36 anchor와 숫자/단위 검사 0건 오류는 12쪽 표본 한정이다.
- ✅ 공식 가격/한도는 2026-11-17 12:24 UTC에 [OpenAI GPT-6 Luna](https://developers.openai.com/api/docs/models/gpt-6-luna), [OpenAI 가격](https://developers.openai.com/api/docs/pricing), [Gemini 3.8 Flash 가격](https://ai.google.dev/gemini-api/docs/pricing), [Gemini model 한도](https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash)에서 확인했다. 승인 직전 다시 확인해야 한다. 계산과 전송 범위는 [승인 검토본](APPROVAL_DRAFT.md)에 있다.
- ✅ 지정한 10편의 기존 승인 공급사 wire recording 후보를 `docs/validation/rust-backend/`와 승인 사본 `sasoo-m1-corpus/review-run/`의 파일명 범위에서 찾지 못했다. 기존 분석 JSON/텍스트와 Python adapter oracle fixture는 실제 10편 공급사 wire recording이 아니다. 이 검색은 다른 저장소/비공개 앱 기록의 부재를 증명하지 않는다.
- ✅ [coverage.csv](coverage.csv)는 10편 × 2 provider × 8 stage, 160개 셀이다. 실제 10편 provider 증거는 model stage 140개 `not_run`, Rust visualization 20개 `unsupported`. synthetic/local fake 결과를 해당 셀의 기존 recording/replay나 승인 수집으로 승격하지 않았다.

## 남은 경계

❓ 승인 후에도 정확한 기존 credential source가 활성 설정과 같은지, 격리 DB에 선택 key를 epoch 1로 안전하게 provision할 수 있는지 확인해야 한다. source DB의 존재만 metadata로 봤고 내용/key는 열지 않았다. epoch 또는 canonical config hash가 달라지면 현재 검토용 템플릿으로 전송하지 않는다.

❓ 앱의 예약액은 model context 한도와 현재 공식 가격에 기반한다. provider가 사용량을 늦게 청구하거나 가격을 바꾸면 공급사 청구의 절대 상한은 아니다. `runtime_permits.reservation_decimal`은 known usage 후에도 보수적으로 점유하므로 사용 가능한 잔여 예산을 과소평가할 수 있다. 현재 UI 비용 집계는 모든 live ledger usage를 정밀 가격으로 정산하지 않으며 실제 사용량/unknown은 원장과 별도 대조가 필요하다.

❓ 실제 validation worker **프로세스**를 credential 접근 없이 끝까지 실행한 검사는 없다. in-process pipeline와 source 연결 검사는 각각 다르다. 첫 실호출 전에 승인 manifest와 credential epoch, 원장 owner, source/config/request hash를 재확인하고, 최초 조합만 순차 실행해야 한다.
