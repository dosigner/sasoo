# Rust M1 합성 실행 검증, 2026-11-17

- 기준: `a3c3747ff1042e68ad854074621f1899b7887bff` (부모 `ecb8078293d963fb72e5f0149c8d818708cb4b6a`, `c18cdadebfd70a72037b79f559a5b58b32f411c0`), 브랜치 `codex/rust-m1-execution-20261117`.
- 다른 worktree의 미커밋 파일은 수정하지 않았다. 검증에는 합성 입력, 격리 SQLite, loopback과 replay만 사용했다. 기존 라이브러리, 실제 공급사, 유료 호출과 키 저장소는 사용하지 않았다.
- `analysis_http`는 테스트에 합성 supervisor와 준비기를 주입한다. POST 접수 뒤 claim, 실제 자식 프로세스와 단계 실행, checkpoint 및 HTTP 조회까지 확인한다. 기본 서버의 analysis service와 상시 supervisor는 연결되지 않았다.
- `full_replay`는 실제 별도 child에서 Article과 Review를 검증한다. Article에서는 screening, recipe, deep_dive, synthesis의 합성 공급사 응답 4개, 고유 request ID와 체인 ID를 확인한다. Review에서는 review_map과 skip 순서를 확인한다. citation은 로컬 처리이고 visual은 unavailable partial이다. 합성 입력 텍스트와 PDF 해시는 별도로 기록하며 이를 실제 PDF 추출의 동일성 증거로 삼지 않는다.
- `pipeline`, `pipeline_publication`, `publish_fencing`, `claim_spawn`, `ledger`는 조건부 병렬 barrier, 전송 오류와 별도 시각화 주입, 저장 실패, 취소, stale fence, 중복 spawn, 원장 및 이전 latest 보존을 각각 검증한다. 실제 visualization 생성기는 미지원이다.
- partial 결과는 실행 이력에 저장하고 이전 latest를 유지한다. 정상 completed의 일괄 최신 승격, checkpoint 재사용, 자동 재시작 복구, 상시 supervisor, 운영 예산 집계와 실제 visual refresh 연동은 미완료다. `single_attempt`는 합성 입력에서 frozen config와 옵션이 일치할 때만 사용한다.
- Python zlib와 zlib-rs 압축률 0.05 경계 반례는 기존 테스트로 보존되어 있다. 그 차이가 있는 입력에서 완전한 동등성을 주장하지 않는다. Review provider 오류 행의 사용량은 확인되지 않으면 Python의 0 대신 null로 기록한다.
- 기본 전체 검사: `cargo test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml`, 234개 통과, 3개 ignored. 로그: `/tmp/sasoo-rust-m1-execution-final.log`. 기존 real-corpus 의존 테스트 3개는 ignored다.
- native PDF feature 전체 검사: `cargo test --locked --offline --features pdf-xberg-native --manifest-path sasoo/backend-rust/Cargo.toml`, 259개 통과, 3개 ignored. 로그: `/tmp/sasoo-rust-m1-execution-native-final.log`. 동시 전체 검사 중 한 번 PDF child의 비정상 종료가 있었고, 단독 재실행은 통과했다. 원인은 확정하지 못했다. React 화면, 논문 10편 replay, 실제 공급사와 설치본은 검증하지 않았다.
- 미해결 원장 상태를 감지하면 partial 성공으로 마무리하지 않는다. 오류 경계에서 취소, 확인된 실패, 원격 결과 불명과 저장 복구 대기를 구분한다. 실행 중 DB 취소를 감지해 진행 중인 provider 호출을 즉시 중단하는 경로는 미완료다.
- 원장의 요청을 단계별 비용과 정확히 대조하는 기능은 아직 없다. 따라서 원장 요청이 있는 실행의 HTTP 사용량 총계는 null과 `usage_unknown=true`로 표시한다. 기존 React 타입의 null 호환성은 검증하지 않았다.
