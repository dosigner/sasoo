# Rust M1 통합 검증 기록, 2026-11-16

- 기준 커밋: `50dd243c5aec7d2620c23db3a6d28eea9b5c613a`. `7813af5`, `fec4caf`의 후손이다. 작업 브랜치는 `codex/sasoo-rust-m1-integration-20261116`이다.
- 개발자 전용 격리 worktree에서 작업했다. 공급사 호출, 사용자 라이브러리와 운영 DB는 사용하지 않았다. Python 호환 fixture용 가상환경 링크는 원래 작업 공간의 venv를 가리키는 미추적 파일이다.
- `analysis::stage`와 `analysis::document_context`를 한 번만 등록했다. 기존 호출부의 `analysis::screening` 경로는 재내보내기로 유지했다.
- 항상 false를 반환하던 반복 검사에 고정 버전 `flate2` 1.1.11의 `zlib-rs`, 압축 수준 6을 적용했다. 공백 없는 한글 반복에 관한 기존 Python fixture는 일치한다.
- 알려진 동등성 차이: 결정적으로 생성한 2,000바이트 ASCII 입력 중 난수형 접두어가 77바이트인 사례는 로컬 Python zlib 1.2.12에서 99바이트로 압축되어 반복으로 판정되지만 Rust에서는 반복이 아니라고 판정한다. 접두어 길이 73부터 81까지 9개를 비교했으며 이 한 사례의 판정이 달랐다. 반례는 `compression_ratio_boundary_documents_python_difference`에 남겼다. 압축 판정의 완전한 동등성을 주장하지 않는다.
- `run_phase`는 실행 전 gateway가 선언한 `CommitScope`, 문서와 설정 및 입력의 SHA-256, 취소 신호를 확인한다. 이는 단계 진입 검사이며 원자적인 공급사 admission, 저장 발행 fence 또는 gateway가 선언한 범위를 실제 강제한다는 증거가 아니다. 향후 실제 gateway는 원장 작업을 이 범위에 연결하고 전송 직전에 현재 권한을 확인해야 한다.
- 초기 전체 오프라인 검사는 기본 구성 188개 통과와 3개 무시, `pdf-xberg-native` 구성 213개 통과와 3개 무시였다. 최종 취소 및 압축 경계 검사 추가 후 관련 테스트 6개는 두 구성에서 각각 통과했다. 로그는 `/tmp/sasoo-m1-final-focused.log`, `/tmp/sasoo-m1-final-native-focused.log`다.

## 원자적 claim 조각

- `runtime::supervisor::claim_next`는 SQLite immediate transaction 하나에서 claim을 만들고 기존 generation과 시도 횟수를 증가시키며 새 시도를 기록한다. 현재 소유자, 종료 진행 여부, 취소, 원본과 epoch, 삭제 표시, 시도 횟수, 전체 활성 실행 수를 검사한다. 미해결 이전 시도는 자동으로 재claim하지 않는다. 현재 이전 시도로 허용하는 상태는 `spawn_failed`뿐이다. 향후 spawn 구현은 자식 프로세스가 생성되지 않았음을 확인한 경우에만 이 상태를 써야 한다. 불명확하거나 모순된 이력은 보수적으로 차단한다. W09 정상 종료 후 시도 횟수 처리와 이 조건을 맞춘 뒤 해당 기능을 켜야 한다.
- 합성 SQLite 데이터로 정원 1개에 대한 두 소유자 연결의 동시 claim, 기존 generation 승계, 취소와 소유권 상실, 시도 상한, backoff와 미해결 시도, 원본 변경과 삭제, 시도 INSERT 오류 주입에 따른 롤백을 검사했다. claim은 HTTP, 프로세스 생성, worker 신원 확인, 복구 루프에 연결되지 않았다. claim만으로 worker 시작을 증명할 수 없다.
- 첫 claim 구현 후 기본 전체 검사는 193개 통과와 3개 무시였다. 이후 원본과 삭제 검사 및 모순 이력 차단 조건을 추가했다. 마지막 claim 대상 검사는 기본 구성과 native 구성에서 각각 5개 통과했다. 전체 검사는 이 마지막 변경 후 다시 돌리지 않았다. 로그는 `/tmp/sasoo-m1-claim-final.log`, `/tmp/sasoo-m1-claim-native.log`다.
- 남은 작업: 실제 원장 gateway와 전송 admission, W02 프로세스 소유권과 spawn, W05 발행 fence, W06 그래프와 완료 판정 및 checkpoint, W10 격리 HTTP, recipe evidence, fixture 기반 그래프 재생, GUI 검증. 원문 텍스트 선택과 재시도 정책은 출처와 미확인 결과 처리 조건을 검토한 뒤 정해야 한다. 유료 응답 기록, 운영 전환과 사용자 corpus 사용은 별도 허가 및 gate가 필요하다.
