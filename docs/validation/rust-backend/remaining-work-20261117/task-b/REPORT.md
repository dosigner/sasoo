# Task B: Rust 분석 취소와 로컬 복구

## 결과

✅ 격리 synthetic Rust listener가 `execution_id`를 받는 취소 요청을 처리한다. 현재 실행의 반복 취소는 같은 상태를 반환한다. 이전 실행 ID로 새 실행을 취소하면 HTTP 409를 반환하고 새 실행은 queued로 남는다. status와 results의 status에 현재 실행 ID가 포함된다.

✅ queued 취소는 attempt, child process, provider request를 만들지 않았다. running 취소는 소유한 worker의 stdin pipe를 닫는다. supervisor는 child 종료를 확인할 때까지 실행을 active로 유지하고, 전송이 없으면 `cancelled`, 결과가 불명인 요청이 있으면 `needs_reconciliation`을 기록한다. UI는 취소 중인 실행 ID와 active status에서 `Cancelling`을 표시한 뒤 polling한 terminal 상태를 따른다.

✅ 재시작 시 owner lock과 worker PID 검사로 이전 child가 살아 있으면 takeover를 거부한다. 종료된 worker의 prepared request는 usage event 없이 incomplete로 기록한다. dispatched 또는 unknown 요청은 reconciliation 상태로 막는다. durable spool은 request ID를 기준으로 SQLite에 다시 적용하며 transport를 호출하지 않는다. 재시작을 반복해도 usage event가 중복되지 않았다.

## 검증 증거와 범위

작업 기준 HEAD는 `ec0efd514a2933ce32ba882f3ae7423ac20211e5`였고, 같은 worktree에서 다른 과업의 미커밋 변경도 진행 중이었다. Rust와 Cargo는 모두 1.94.1이었다. 아래 targeted 명령은 HOME과 PATH 외의 상속 환경 변수를 지우고 offline으로 실행했다.

```bash
env -i HOME=/Users/dongj PATH=/Users/dongj/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin cargo test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml --test analysis_http --test synthetic_server_binary --test claim_spawn --test publish_fencing --test ledger
```

[Rust targeted log](rust-targeted.log): 63 passed, 1 ignored, 0 failed. ignored 1건은 수동 React fixture export다. `synthetic_server_binary`의 실제 process 검사 결과는 다음과 같다.

| 조건 | 직접 확인한 결과 |
| --- | --- |
| queued 취소, 반복, 이전 ID | HTTP 200, 200, 409, attempt 0개, request 0개, 다음 실행은 queued 유지 |
| worker 등록 후 전송 전 취소 | 실제 child PID 종료, cancelled attempt 1개, request 0개 |
| fake 전송 후 응답 전 취소 | 실제 child PID 종료를 확인한 뒤에야 runtime이 `cancelling`에서 나감, request 1개 unknown 유지, `runtime_latest` 0개 |
| publication 직전 취소 | stage checkpoint 6개 이상 존재한 뒤 취소, 이전 `runtime_latest` version ID 불변, 이전 screening은 `previous_results`에서만 확인 |
| durable spool, DB busy, worker kill, server restart | SQLite write lock으로 outcome 반영 차단, request가 `dispatched`이고 usage 0건일 때 immutable spool 파일 존재 확인, 실제 worker 종료, 재시작 후 request `settled`, usage event 1건, request와 attempt 각 1건, 두 번째 재시작에도 수량 불변 |
| 이전 worker PID가 살아 있음 | 별도 child가 살아 있는 동안 takeover 거부, child 회수 뒤 `recovery_pending`으로 재시작, prepared request는 incomplete와 usage 0건으로 정리 |
| active 상태에서 정상 shutdown | 인증된 shutdown으로 `quiescing=1`, owned child 종료 뒤 server 종료, 불명 요청은 `needs_reconciliation` 유지 |

`ledger` suite의 **별도 local HTTP fake 검사**도 통과했다. fake 서버가 요청 1건을 수신하고 응답을 보류한 뒤 취소하자 unknown outcome과 예약액이 남았고 자동 재전송은 0건이었다. 이는 provider gateway 검사이며 원격 공급사의 실제 작업 중단을 증명하지 않는다.

[Frontend DOM log](frontend-dom.log): Rust 분석 DOM 검사 9/9 통과. terminal polling보다 취소 HTTP 응답이 늦게 도착하는 경합도 포함했다. [TypeScript log](frontend-tsc.log): `pnpm exec tsc --noEmit` 종료 코드 0. 이 증거는 DOM과 타입 검사이며 실제 제품 브라우저 화면 검사는 아니다.

초기 process 검사에서 child PID가 아직 살아 있는데 worker가 DB를 먼저 `needs_reconciliation`으로 바꾸는 조기 owner 해제 오류를 재현했다. 수정 후 terminal 확정은 supervisor의 wait/reap 뒤로 이동했으며, 통과한 process 검사가 그 순서를 확인한다.

Rust targeted log SHA-256은 `6fffdf489cd97d263bb842cd9b93e750f6ea3cb9c3fef895fe933c2020b85cc6`이다. 보고 시점의 주요 소스 SHA-256은 `recovery.rs`가 `af69970d76a5574d90ac658df15da4d8adc61e5fa433fe088751706f844c3c8f`, `synthetic_server_binary.rs`가 `6218c44f9c5e137e89aeffba9e0028dc0bb2ffd77a053aa0a2ce746e6b765996`이다. 공유 `worker.rs`와 `gateway.rs`는 Task D 편집이 계속돼 고정된 Task B 기준 해시로 사용하지 않았다.

## 경계와 남은 위험

공급사 credential 조회, 실제 공급사 endpoint 호출, 논문 원문의 외부 전송은 실행하지 않았다. 입력은 격리 임시 root의 synthetic PDF와 local fake 응답이다. 로컬 transport future 종료를 원격 공급사 작업의 중단으로 해석할 수 없다.

복구는 저장된 request outcome을 재적용하지만 중단된 분석 전체를 자동 재개하거나 완료하지 않는다. `recovery_pending`과 `needs_reconciliation`은 화면에 표시하고 새 분석을 막는다. Windows에서는 이전 active worker의 process identity 검사가 없어 재시작을 보수적으로 차단한다. Windows process 검사는 안 돌려 봤음. Rust 전체 suite와 실제 브라우저 검사는 이 Task B targeted log의 범위 밖이며 별도 보고가 필요하다.

변경: 실행 ID 기반 취소 API와 status, child 소유권을 지키는 취소와 shutdown, spool 복구, frontend 취소 상태, process 및 DOM 검사.
검증: targeted Rust 63건, frontend DOM 9건, TypeScript 검사 통과.
남은 위험: 원격 결과 불명은 계속 차단하며, Windows의 이전 active worker 재시작은 process 검사 구현 전까지 차단.
