# 공급사 검증 승인안, 실행 전 검토본

**상태: 무료 준비 완료, 외부 전송 및 credential 접근 미승인.** 이 문서만으로 호출하지 않는다. 사용자에게 아래의 정확한 범위를 별도로 승인받고, 실행 직전에 입력과 frozen config를 다시 대조한다. 하나라도 바뀌면 중단하고 새 범위를 검토받는다.

## 최초 후보와 품질 경계

✅ 최초 후보는 `2019_FourierSpaceDNN_optics`의 *Fourier-space Diffractive Deep Neural Network.pdf* 한 편이다. 전체 PDF SHA-256 `51c07295d668d5004c2bebb8b7844325740655004b931663e86fafb4b9c14b1a`, 크기 1,663,190 bytes, 6쪽. Rust `xberg-native-pdf` 1.3.10, revision `2b2d4186e7b0db959c15150008564ee41aa73d62`, `text-layer-v3` 설정 SHA-256 `07bca66c4dea604f0d18414d992bbb32bb529da2f3704b65fd6ebd2b5db03b5b`로 뽑은 full-text 25,207 bytes의 SHA-256은 `779aff9ba0556dd2d343a383f4182e0a6d5381295b26b778e359ee2f3c636fd5`, `document.json` SHA-256은 `2a259e976872e688b909419103a3c90d7279d01ff2a5a328dbac177c06aeeee1`이다. `options.json` 파일 자체 해시는 `57961a4184e76e186e6b0c7335c523f76335a3efda12306ca5da30a5d94d8d33`이며 ConfigInput의 `options_hash`에는 설정 SHA-256을 쓴다.

✅ PDF 품질 검사는 OpticalComm, FourierSpaceDNN, GR00T N1에서 고정한 12쪽의 본문 anchor 36/36 보존, 페이지 안 순서 위반 0, 중복 0, 검사한 수치/단위 손상 0이었다. Fourier 4쪽 상첨자 이동은 v3에서 수정해 재대조했다. 이 결과는 **12쪽 표본에만** 해당한다. 전체 185쪽 품질, 표/OCR/수식 LaTeX 품질 증거는 아니다. [C 보고서](../task-c/REPORT.md), [C 해시 목록](../task-c/HASHES.json).

## 전송과 실행 범위

| 항목 | OpenAI 1 run | Gemini 1 run |
| --- | --- | --- |
| 정확한 model/API | `gpt-6-luna`, `POST https://api.openai.com/v1/responses` | `gemini-3.8-flash`, `POST https://generativelanguage.googleapis.com/v1beta/interactions` |
| PDF | 6쪽 원본 전체를 `input_file.file_data` base64, `detail=high`로 chain 시작 요청에 첨부. 최악 6회 첨부 | 같은 원본 전체를 Files API에 1회 업로드. 시작 metadata 1회와 bytes finalize 1회, 이후 URI를 모델 요청에 사용 |
| 텍스트와 추가 정보 | v3 추출 본문과 단계 prompt, 앞 단계 결과. 아래 epoch 1 config의 `profile={}`, `focus={}`, custom persona 비활성 | 동일. Files API에서 처리 상태를 최대 3회 GET |
| model 요청 상한 | screening 1, citation 최대 1, visual 1, recipe 1, deep_dive 1, review_map 또는 synthesis 1, 합계 최대 6 | 같은 단계, 최대 6 |
| 추가 HTTP 상한 | 없음 | upload 2, file 상태 조회 3. 전체 최대 11 HTTP 요청 |
| 재시도와 병렬성 | 자동 재시도 0, validation run 동시 실행 1 | 자동 재시도 0, validation run 동시 실행 1 |
| 상태 저장 | screening/citation은 `store=false`; chain 단계는 `store=true`, 이전 response ID를 참조할 수 있음 | 같은 의도, `previous_interaction_id` 사용 |

🔶 단계 수의 최대치는 현재 `run_pipeline` 분기와 `single_attempt=1`에서 계산했다. 실제 screening/인용 판단에 따라 citation이 local-only로 끝나거나 review_map이 synthesis를 대체한다. 모델 요청 본문은 승인된 config/source가 고정된 뒤 request SHA-256을 원장에 기록한다. Gemini의 upload URL은 공급사가 반환하므로 URL 자체는 로그에 저장하지 않고 method/URL/body 해시를 기록한다. [OpenAI PDF 입력 문서](https://developers.openai.com/api/docs/guides/file-inputs), [Gemini PDF/Files 문서](https://ai.google.dev/gemini-api/docs/document-processing).

## 비용 예약, USD

✅ 공식 가격과 model 한도는 **2026-11-17 12:24 UTC**에 확인했다. `gpt-6-luna` Standard는 기본 입력 $0.10, 출력 $0.50 per 1M tokens이며, 272,000 input tokens 초과 요청은 전체 요청에 입력 2배와 출력 1.5배가 적용된다. 따라서 이 실행은 처음부터 장문 요율 **입력 $0.20, 출력 $0.75**를 예약한다. 모델의 input context 1,050,000 tokens를 매 요청 입력 상한으로, API에 보내는 `max_output_tokens` 24,000을 출력 상한으로 둔다. [OpenAI model/장문 요율](https://developers.openai.com/api/docs/models/gpt-6-luna), [OpenAI 가격표](https://developers.openai.com/api/docs/pricing).

✅ `gemini-3.8-flash` Standard는 2026-12-31까지 입력 $0.75, thinking 포함 출력 $3.75 per 1M tokens이다. 모델 input 한도 1,048,576 tokens, 요청 output 상한 24,000 tokens를 사용한다. PDF `DOCUMENT` modality도 입력 요율로 계산한다. Files API 자체는 공식 문서상 무료지만, 앱의 admission은 upload/status 요청에도 모델 요청 1회분을 보수적으로 예약한다. [Gemini 가격표](https://ai.google.dev/gemini-api/docs/pricing), [Gemini 모델 한도](https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash), [Files API](https://ai.google.dev/gemini-api/docs/document-processing).

| 공급사 | 요청당 예약식 | 요청 수 | 예약 합계 | 앱 실행 상한 |
| --- | ---: | ---: | ---: | ---: |
| OpenAI | 1,050,000 × 0.20 / 1M + 24,000 × 0.75 / 1M = **$0.228** | 6 | **$1.368** | **$1.40** |
| Gemini | 1,048,576 × 0.75 / 1M + 24,000 × 3.75 / 1M = **$0.876432** | 11, upload/poll 포함 | **$9.640752** | **$9.65** |
| 두 run 합계 |  | 최대 17 HTTP 요청 | **$11.008752** | **$11.05** |

🔶 이는 실제 비용 예상 평균이 아니라 **앱 내부의 보수적 예약 한도**다. Known usage는 원본 reservation과 별도 usage event에 남긴다. Unknown remote outcome은 예약을 반환하지 않고 추가 전송을 중단한다. 보고된 token 수가 예약 상한보다 크면 `over_budget`으로 중단한다. 공급사의 응답 전 처리, 청구 정책 변경, 앱 밖 호출까지 통제하는 절대 청구 상한은 아니다. 가격 또는 model 한도가 승인 직전에 달라지면 이 표를 갱신하고 새 승인 없이 실행하지 않는다.

## frozen config, credential과 중단 조건

✅ 검토용 canonical config는 [OpenAI epoch 1](config-openai-epoch1.json), SHA-256 `9ef65f75eae6eba8ed256aa18d0bd05307c64b237dcb7f1a663b71a75316cf28`, [Gemini epoch 1](config-gemini-epoch1.json), SHA-256 `f2922b7f281c9e14eadd4c82ad3fd477b3ac469844d150e000204a57c85e39ab`이다. 두 파일은 위 논문/추출 설정, 빈 profile/focus, 비활성 custom persona, `single_attempt=1`, 각 공급사의 정확한 model을 고정한다. `secret_refs.epoch=1`은 **새 격리 validation DB에 해당 provider credential을 한 번 저장한 경우에만** 맞는 값이다. 실제 epoch가 다르면 이 config로 보내지 않는다.

✅ metadata만 확인한 credential source 후보는 `/Users/dongj/dev/논문_사수_개발중/sasoo/backend/library/sasoo.db` **한 파일**이다. 개발 기본 경로이며 존재한다. 생산 기본 경로 `/Users/dongj/Library/Application Support/Sasoo/sasoo.db`는 존재하지 않았다. DB 내용, 저장된 key/epoch, OS keychain은 열지 않았다. 이 후보가 현재 활성 앱의 credential source인지도 미확인이다. 승인 후 이 한 파일을 read-only로 열어 선택한 공급사 key만 기존 `CredentialManager::read_secret(provider)`로 읽는다. 승인은 이 후보 파일만 대상으로 하며 다른 DB를 검색하거나 읽는 권한으로 확대하지 않는다. 새 격리 validation root에서 `CredentialManager::apply_secret_update(SecretUpdate::Set, expected_epoch=0)`로 선택한 key를 암호화해 저장하고 반환 epoch=1을 확인한다. 기존 OS keychain service `sasoo-desktop`, account `fernet-key`는 이때에만 접근한다. plaintext key 파일, env, child stdio, 로그 또는 보고서에 key를 넣지 않는다. 이 준비는 아직 실행하지 않았고 source에 key가 없거나 읽을 수 없으면 호출도 중단한다. [기존 credential API](../../../../../sasoo/backend-rust/src/storage/credentials.rs)는 같은 정책의 근거다.

🔶 실행 순서: 승인된 별도 root 생성과 marker 설정 → 승인된 PDF/text/document 사본을 `validation/<execution_id>/`에 배치 → 선택 공급사 credential 1개만 격리 DB에 저장 → 위 config와 epoch/해시 대조 → `accept_run`/`claim_next(max_active=1,max_attempts=1)` → manifest에 사용자 승인 참조, 입력 해시, 요율/상한을 넣고 SHA-256 고정 → `spawn_validation_claim`에 정확한 manifest hash 전달 → worker가 `load_validation_input`과 credential epoch를 재확인하고 전송. 출처, settings revision, PDF, config, model, 단가, 상한 중 하나라도 달라지면 전송 전 멈춘다. 이 순서는 아직 실제 credential이나 공급사로 실행하지 않았다.

❓ 실호출 전 남은 필수 조건(명시 승인 후에만 수행): 위 source DB에서 선택 key의 존재/가독성 확인, 격리 DB에 선택 key를 저장한 뒤 epoch 1 확인, 실제 `accept_run`으로 생성한 execution과 manifest hash 고정. 현재 두 config 파일은 이 조건에 맞춘 **검토용 템플릿**이며 manifest의 `approval_ref`를 꾸며 넣지 않았다. 사용자가 정확한 범위를 승인하기 전에는 key 조회, PDF 외부 전송, 유료 호출을 하지 않는다.

## 중단과 보관

✅ 예산 부족, 잘못된 model/가격/입력 hash, credential epoch 불일치, PDF 품질 회귀, cancellation, remote outcome unknown, 3회 안에 `ACTIVE`가 되지 않는 Gemini file, 미지원 API 상태에서 추가 호출을 중단한다. 요청별 local ID, redacted method/URL/body hash, remote response ID, finish/usage 상태, 원장/DB 상태를 격리 root의 `validation-spool`과 `analysis-artifacts`에 남긴다. Secret header 값은 저장하지 않는다. 실제 응답을 받은 후에만 UI/HTTP/DB 대조를 수행하고 10편 전체로 일반화하지 않는다.

**승인 요청 문구 후보:** “위 FourierSpaceDNN PDF 1편만, 명시된 OpenAI와 Gemini model 각각 최대 1 run, 총 17 HTTP 요청/앱 예약 상한 USD 11.05, 자동 재시도 0, 동시 실행 1로 검증하고, 선택한 두 provider credential을 위 범위의 격리 DB에 준비할 수 있도록 승인해줘.” 이 승인에는 지정한 source DB의 선택 key 조회와 격리 저장 준비가 포함된다. 준비 중 key가 없거나 epoch/config/hash 조건이 맞지 않으면 외부 호출 없이 중단한다.
