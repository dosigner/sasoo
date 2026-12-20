# 격리 Rust 분석 core 완료 검증

- 기준 브랜치 `codex/rust-m1-execution-20261117`, 기준 커밋 `3562d4095f590fafc34cba3c42b848a94c8d30f1`. 이번 변경은 기본 Electron backend 전환과 실제 공급사 경로를 포함하지 않는다.
- `SASOO_RUST_SYNTHETIC_REPLAY=1`, loopback, API token, 전용 root marker 및 합성 자격 증명 marker가 필요한 실바이너리에서 `/run` → supervisor → 실제 child → 합성 replay → core 완료 manifest 및 atomic latest → HTTP 조회를 검증했다. 테스트가 별도로 claim/spawn을 호출하지 않는다. 기본 실행 모드는 분석 서비스를 활성화하지 않는다.
- 합성 PDF SHA-256 `a806afe94f4bb5af55bc53618575970509de35460dc1ef7178b94938f3a26f53`; 수동 표시한 synthetic visual inventory는 실제 추출 결과가 아니다. OpenAI replay 요청 본문의 inline PDF 바이트가 합성 PDF와 일치함을 확인했다. screening, citation, visual, recipe, deep_dive, synthesis 실행과 결과 스키마 검증은 완료됐으나 원문 정확성이나 공급사 품질의 증거는 아니다.
- 완료 manifest는 `analysis_core`만 가리킨다. 전체 HTTP `overall_status`는 미지원 visualization 때문에 partial이며 visualization을 성공 또는 임의 skip으로 표시하지 않는다. 이전 visualization 등 다른 실행의 결과는 보존하고 현재 실행과 구분한다.
- completion 전 source/config/text/visual/checkpoint identity, 검증된 단계, 최신 checkpoint, 미해결 원장, worker/attempt/generation fence를 확인한다. DB lock 대기 중 metadata/input hash, checkpoint 파일, source PDF를 바꾼 경합을 각각 거절하고 이전 latest와 원장을 보존했다. 동일 사용자 악의적 파일 조작에 대한 완전한 보호는 주장하지 않는다.
- 합성 accept는 기존 `papers.status`를 보존하며 진행 상태는 runtime 실행과 analysis 상태에서 확인한다. 기존 일반 accept의 동작은 유지한다.
- 기본 전체 검사 `cargo test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml`: 255개 통과, 3개 ignored. 로그 `/tmp/sasoo-core-completion-test.log`.
- native 검사는 먼저 `cargo build --locked --offline --features pdf-xberg-native --manifest-path sasoo/backend-rust/Cargo.toml`로 PDF child 바이너리를 빌드하고, `cargo test --locked --offline --features pdf-xberg-native --manifest-path sasoo/backend-rust/Cargo.toml`을 실행했다. 280개 통과, 3개 ignored. 로그 `/tmp/sasoo-core-completion-native-final.log`.
- native 검사 초기 시도는 PDF child 시험에서 실패했다. 해당 시험은 `target/debug/sasoo-backend`를 추측하고 test feature와 바이너리 feature 일치를 보장하지 않으며, 당시 바이너리는 `--pdf-operation`을 지원하지 않았다. native 바이너리 빌드 후 대상 시험과 전체 검사는 통과했으나 최초 실패의 세부 중단 이유는 미확인이다.
- 실제 논문과 공급사, React UI, 설치본 검사는 수행하지 않았다. 기존 사용자 데이터, 키 저장소, 유료 호출, 배포는 사용하지 않았다. 재시작 자동 복구, 예산 admission, checkpoint 재사용, 실시간 visual refresh와 visualization 생성, React nullable DTO는 별도 범위다.
