# 격리 분석 실행과 결과 공개 계획

**목표:** 격리 synthetic replay 서버에서 `/run`부터 child 실행과 검증된 analysis-core 결과의 원자적 공개까지 확인한다.

**구조:** 기존 queue claim, worker identity, ledger, 단계 실행기, immutable checkpoint를 재사용한다. 새 visualization 생성은 지원하지 않으며 analysis-core 완료와 전체 UI 완료를 구분한다.

**제약:** Rust 1.94.1, 합성 PDF와 응답만 사용, 실서버/사용자 DB/키/유료 공급사 접근 금지, 기존 성공 latest와 다른 worktree 변경 보존.

1. 격리 루트와 명시적 설정으로만 시작하는 실제 서버에 준비기와 supervisor를 연결한다. 실바이너리 loopback에서 POST 후 별도의 테스트 claim/spawn 없이 child 실행과 상태 조회를 검증한다.
2. Article/Letter와 Review별 필수 단계, skip 및 schema를 검사하고 현재 execution/attempt/generation/소유권, 원장과 파일 무결성을 확인한 뒤 latest 전부와 상태를 단일 transaction으로 공개한다. 미지원 visualization은 완료 또는 임의 skip으로 기록하지 않는다.
3. 실제 phase executor와 합성 입력을 사용해 완료 경로를 시험한다. 합성 문서와 full_text, PDF 제공 범위 및 visual provenance를 구분한다. 입력이나 단계가 partial이면 완료 승격을 거부한다.
4. 저장 실패, 취소, stale fence, 유효하지 않은 schema/skip, 불명 원격 결과에서 기존 latest와 원장이 보존됨을 확인한다. 전체 오프라인 Rust 테스트와 영향을 받는 집중 테스트를 실행한다.
5. 실제 논문, 외부 공급사, React와 설치본은 검증하지 않은 항목으로 남기고 다음 세션의 격리 및 승인 경계를 인계한다.
