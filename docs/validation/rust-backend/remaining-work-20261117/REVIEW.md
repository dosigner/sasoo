# 독립 코드 검토와 수정

읽기 전용 검토는 A/B 실행 소유권, 취소와 복구, D 입력/전송/비용 경계를 대상으로 했다. 검토자는 소스와 테스트 본문을 확인했고 검사를 별도로 재실행하지 않았다. 실행 증거는 과업별 로그와 최종 전체 검사에 있다.

- P2: 취소 HTTP 응답보다 terminal polling이 먼저 도착하면 `Cancelling` 표시가 다시 켜지는 경합. 현재 cancel pending은 실행 ID에 묶고 active status에서만 파생한다. HTTP promise를 보류한 뒤 terminal로 rerender하는 DOM 회귀 검사 통과.
- P2: live admission이 running/cancelling만 세어 다른 needs_reconciliation 실행을 제외하던 틈. claim과 같은 active 상태 집합으로 맞췄다. 다른 미정산 실행이 있으면 전송/요청 생성 0, 동시 admission 두 개 중 permit 하나만 생성하는 회귀 검사 통과.
- 함께 확인한 수정: child 종료 전 terminal 상태를 확정하지 않음, ESRCH만 종료 PID로 인정, 실제 입력 root와 synthetic marker 분리, policy를 manifest SHA-256에 연결, wire digest 이중 해시 제거, 실제 source/text/options로 validation 문맥 생성.
- 최종 D delta에서 Gemini 파일 업로드/상태 조회가 같은 budget gateway를 통과하고, frozen provider/source 검증 뒤에만 GeminiFile을 RealDriver에 주입하는 것을 확인했다. 실제 keychain 또는 외부 요청으로 검토하지 않았다.

최종 읽기 전용 검토 범위에서 추가 blocking P1/P2는 발견되지 않았다. 결함 부재의 증명이나 실제 공급사 검증을 뜻하지 않는다.
