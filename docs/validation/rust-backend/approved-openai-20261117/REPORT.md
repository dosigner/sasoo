# 승인된 OpenAI 검증 준비

사용자의 `승인` 응답은 직전 추천안인 OpenAI `gpt-6-luna` 1 run, model HTTP 최대 6회, 앱 상한 USD 1.40, 자동 재시도 0, 동시 실행 1에 적용했다. Gemini 호출은 이번 범위에 포함하지 않았다.

- 현재 코드 HEAD 303039d, 기존 추적 파일 미커밋 변경 없음. 기존 미추적 자료 보존.
- 승인한 PDF, text, document, config 전체 SHA-256 4개가 모두 기존 승인안과 일치. 수치는 approval.json 참조.
- 공식 model 문서의 기본 $0.10/$0.50 per 1M 및 272K 초과 입력 2배/출력 1.5배 조건을 재확인했다. 예약 요율 $0.20/$0.75, 요청당 $0.228, 최대 6회 $1.368, 앱 상한 $1.40 유지.
- 지정한 개발 DB를 SQLite read-only로 열어 OpenAI setting의 존재와 암호화 marker만 확인했다. Gemini setting은 조회하지 않았다. legacy DB에 runtime epoch table이 없어 선택 provider만 읽는 read-only repository를 사용했다.
- Rust 1.94.1 preflight는 CredentialManager와 OsKeyStore로 암호화된 OpenAI key의 가독성을 확인했다. plaintext key와 ciphertext를 로그에 출력하지 않는다.
- macOS SecurityAgent 프로세스 시작과 keychain 호출 대기를 관측했다. 보안 인증 앱은 컴퓨터 자동화 도구가 접근을 거부했으며 우회하지 않았다. 사용자에게 OS 창의 직접 인증을 요청했다.
- keychain 조회 완료 후 승인된 OpenAI key만 격리 DB에 암호화해 epoch 1로 저장했다. 실제 validation worker로 승인한 최대 6요청의 한 run을 실행했다.
- preflight 무료 regression: 다른 provider 조회 거부, 원래 repository 쓰기 거부 1개 test 통과. preflight-test.log 참조.

실제 실행의 최종 상태와 응답/사용량은 results.json에 기록한다. 원문과 응답 본문은 저장소 밖 격리 root에만 보관한다.

## 실제 실행 결과

✅ 승인한 OpenAI 1 run을 실제 Rust validation worker process로 실행했다. 모델 요청은 정확히 6회였고 모두 model=`gpt-6-luna`, status=`completed`, 원장 `settled/complete`였다. usage event 6개 모두 reported, unresolved request 0개, 재시도 0회, worker exit success였다. runtime execution/attempt는 `partial`이다.

✅ screening/citation/visual/recipe/deep_dive/synthesis 각 1개의 저장 산출물과 SHA-256을 대조했다. 모두 schema verdict `Valid`다. 이는 필수 필드/저장 형식 검사이며 논문 해석의 과학적 정확성 판정이 아니다. 실제 응답 본문과 논문은 private root `/tmp/sasoo-approved-openai-20261117-one-run`에 보존했다. 저장소에는 request/response ID, usage, 결과 해시와 상태만 기록했다.

✅ 총 입력 93,704 tokens, 출력 17,992 tokens, cached input 0 tokens다. 모든 개별 요청이 272K input 이하이므로 기본 Standard $0.10/$0.50 per 1M 요율로 usage 기반 비용은 USD 0.0183664다. 공급사 invoice와 대조한 청구 확정 금액은 아니다. 요청당 보수적 예약 USD 0.228을 6개 유지해 총 USD 1.368이며 승인한 앱 상한 USD 1.40 이하다. 모든 permit은 settled_known이다. 결과는 results.json, 검산은 audit.py에 있다.

공식 요율: https://developers.openai.com/api/docs/models/gpt-6-luna (2026-11-17 재확인). OpenAI Responses API에 승인한 PDF/텍스트와 단계 입력을 전송했다. Gemini credential 조회와 호출은 하지 않았다.

## 실제로 남은 제한

`run_validation_inner`는 `finish_partial`로 끝나므로 completion manifest와 latest promotion은 만들지 않는다. runtime_latest는 0개이며 checkpoint 산출물 6개만 있다. 이를 전체 M1 completed로 보고하지 않았다. 실제 응답을 제품 Workbench의 HTTP/화면과 대조하는 검사는 이번 실행에서 안 돌려 봤음. 기존 synthetic GUI 결과는 실제 응답의 화면 증거로 사용하지 않았다.

원래 개발 DB는 selected key를 읽기 전용으로 조회했고 사용자 library 변경은 하지 않았다. 격리 root의 credential은 기존 CredentialManager로 암호화되어 저장됐다. key plaintext 파일/env/log는 만들지 않았다. 원문, 응답 본문, encrypted credential DB는 Git에 추가하지 않았다. child와 runner는 종료됐다.

학습 메모: 공급사 응답 completed, 저장 schema Valid, 앱 전체 completed는 서로 다른 판정이다. request/response ID와 usage event, artifact hash를 함께 대조해야 실제 호출의 성공 범위를 재현할 수 있다. 작은 usage 비용과 보수적인 예약액을 같은 숫자로 취급하면 안 된다.
