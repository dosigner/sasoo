# H45 | Python과 Rust의 HTTP 동작 비교

두 서버를 실제로 띄우고 합성 PDF 두 개와 각각 새로 만든 SQLite DB를 사용했다. [실행 결과](comparison.json)의 각 행은 한 쌍의 HTTP 요청이다. primary가 true인 행은 Python의 OpenAPI 38개와 정적 파일 경로 1개를 합친 기존 목록에 정확히 한 번씩 대응한다. 별도 요청으로 성공 후 저장 상태를 다시 읽고 분석 완료와 취소를 기다린다.

## 2026-12-12 실행 결과

✅ 비교 스크립트가 종료 코드 0으로 끝났다. 총 94쌍 가운데 기본 39쌍에서 양쪽 모두 성공했고 HTTP 상태 코드가 같았다. 인증 생략 39쌍과 나머지 16쌍은 별도 비교다. 두 서버 모두 종료 요청 후 정상 종료했다.

| 비교한 항목 | 일치 | 해석 |
|---|---:|---|
| 기본 HTTP 상태 | 39/39 | 2xx 및 해당 스트림의 정상 종료 |
| 인증 생략 | 39/39 | health만 200, 나머지 38개는 401 |
| Content-Type의 기본 형식 | 37/39 | 본문 없는 DELETE 204 두 건에서 Python은 JSON, Rust는 헤더 생략 |
| 응답 구조 | 14/39 | Rust 추가 필드, 생략 필드, null과 객체의 차이를 모두 포함 |
| 선택한 값 | 33/37 | 상태, ID, 자료 수, 해시 등. 204 두 건은 저장소로 검증 |
| SQLite와 HTTP 재조회 | 실패 0건 | 메모 변경, 테마, HTML 검사, Mermaid 저장, 실험 계획 수, 채팅 저장과 초기화, 취소, 삭제 등 |

✅ 무료 표지 이미지를 실제 URL로 내려받아 양쪽 모두 1200 × 1600 px PNG임을 확인했다. 두 PDF 조회 경로의 바이트는 업로드한 파일과 일치했다. 그림 설명은 캐시를 사용했다. 채팅은 각 서버가 흘려보낸 답변과 해당 서버가 저장한 답변이 일치했다. 두 답변의 문장 일치나 모델 품질은 검사하지 않았다. 레시피 원문은 양쪽 모두 이식한 원본과 같았고 재현성 판정은 unverified, 항목 수는 각각 5개였다.

### 확인된 차이

- 기본 설정 auto_analyze는 Python true, Rust false다. 테마를 dark로 변경하고 재조회한 결과는 같았다.
- 실험 계획 생성과 조회 두 건은 Python의 고정 응답이 procedure_steps만 포함한다. Rust의 로컬 계획은 다른 필드도 제공한다. 양쪽 모두 실험 계획 1개를 저장했다. 이 사례로 계획 내용의 호환성을 판정할 수 없다.
- 비용 합계는 Python 0 USD, Rust null이었다. 이전 단계의 비용을 Python에 이식하지 않았고 Rust의 오프라인 요청은 실제 청구를 입증하지 않는다. 두 수치를 같은 회계 조건에서 측정한 비용으로 해석할 수 없다.
- Rust의 그림 응답에서 resolver_version이 빠졌고 시각화 응답은 일부 선택 필드를 생략했다. 레시피의 evidence는 Python에서 null이었고 Rust에서는 객체였다. 모든 차이는 비교 JSON의 missing, added, changed_types에 남겼다.
- Rust 시각화 결과를 그대로 옮기면 Python은 error 87.5%, Rust는 completed 100%였다. Python 파일 경로와 계획 목록을 구성한 뒤 양쪽 모두 completed 100%였다. 저장 형식의 직접 호환성은 확인되지 않았다.
- 미등록 PDF 분석은 Python 400, Rust 402였다. Mermaid 보정은 키나 승인 없이 각각 502와 402, Python에만 고정 응답을 주면 200과 402였다. 양쪽에 대응하는 오프라인 응답을 주면 200과 200이었고 저장된 코드도 같았다. 실행 토큰을 붙인 이미지 요청은 Python이 무료 표지를 만들고 Rust가 승인 없이 생성을 차단해 200과 402였다.

### 기본 동작별 결과

경로와 자료형은 관측한 응답 기준이다. 선택값은 스크립트에서 실제 비교한 일부 값에 한정한다.

| 동작 | Python | Rust | 구조 | 선택값 |
|---|---:|---:|---|---|
| `GET /` | 200 | 200 | 같음 | 같음 |
| `GET /health` | 200 | 200 | 같음 | 같음 |
| `POST /api/papers/upload` | 201 | 201 | 차이 | 같음 |
| `GET /static/library/{requested_path:path}` | 200 | 200 | 같음 | 같음 |
| `GET /api/papers/{paper_id}/pdf` | 200 | 200 | 같음 | 같음 |
| `GET /api/papers` | 200 | 200 | 차이 | 같음 |
| `GET /api/papers/{paper_id}` | 200 | 200 | 차이 | 같음 |
| `PATCH /api/papers/{paper_id}` | 200 | 200 | 차이 | 같음 |
| `GET /api/settings` | 200 | 200 | 차이 | 차이 |
| `PUT /api/settings` | 200 | 200 | 차이 | 같음 |
| `GET /api/agents` | 200 | 200 | 같음 | 같음 |
| `GET /api/agents/{name}` | 200 | 200 | 같음 | 같음 |
| `POST /api/analysis/{paper_id}/run` | 202 | 202 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/status` | 200 | 200 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/results` | 200 | 200 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/figures` | 200 | 200 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/tables` | 200 | 200 | 같음 | 같음 |
| `GET /api/analysis/{paper_id}/recipe` | 200 | 200 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/mermaid` | 200 | 200 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/visualizations` | 200 | 200 | 차이 | 같음 |
| `POST /api/analysis/{paper_id}/visualizations/{viz_id}/html-check` | 200 | 200 | 차이 | 같음 |
| `POST /api/analysis/{paper_id}/visualizations/{viz_id}/regenerate` | 200 | 200 | 차이 | 같음 |
| `POST /api/analysis/{paper_id}/mermaid/repair` | 200 | 200 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/synthesis` | 200 | 200 | 차이 | 같음 |
| `POST /api/analysis/{paper_id}/synthesis` | 200 | 200 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/report` | 200 | 200 | 같음 | 같음 |
| `POST /api/analysis/{paper_id}/figures/{figure_id}/explain` | 200 | 200 | 같음 | 같음 |
| `POST /api/analysis/{paper_id}/figures/{figure_id}/explain/stream` | 200 | 200 | 같음 | 같음 |
| `POST /api/analysis/{paper_id}/paperbanana` | 200 | 200 | 같음 | 같음 |
| `POST /api/analysis/{paper_id}/experiment-plan` | 200 | 200 | 차이 | 차이 |
| `GET /api/analysis/{paper_id}/experiment-plan` | 200 | 200 | 차이 | 차이 |
| `POST /api/analysis/{paper_id}/chat` | 200 | 200 | 차이 | 같음 |
| `GET /api/analysis/{paper_id}/discussion` | 200 | 200 | 차이 | 같음 |
| `POST /api/analysis/{paper_id}/discussion/reset` | 200 | 200 | 차이 | 같음 |
| `DELETE /api/analysis/{paper_id}/discussion` | 204 | 204 | 같음 | DB 확인 |
| `GET /api/settings/cost` | 200 | 200 | 차이 | 차이 |
| `POST /api/analysis/{paper_id}/cancel` | 200 | 200 | 차이 | 같음 |
| `DELETE /api/papers/{paper_id}` | 204 | 204 | 같음 | DB 확인 |
| `POST /shutdown` | 200 | 200 | 같음 | 같음 |

## 결과를 읽는 법

- both_success는 양쪽 HTTP 2xx와 스트림인 경우 마지막 done만 확인한다. 두 서버가 같은 오류를 돌려주면 성공으로 집계하지 않는다.
- same_shape는 JSON 말단 필드의 경로와 자료형을 비교한다. 배열은 모든 항목에 등장한 자료형을 합치며 정수와 실수는 number로 처리한다. 추가 필드와 null 차이도 차이로 센다. missing은 Python에서만 관측한 경로이고 added는 Rust에서만 관측한 경로다. 값이 null인 필드가 객체로 바뀌면 상위 경로와 하위 경로가 각각 표시된다.
- values와 effects의 값은 Python, Rust 순서다. values는 각 동작에서 고른 의미 있는 값이고 effects는 재조회하거나 DB에서 확인한 상태다. 배열에 값이 없는 경우나 합성 데이터가 달라서 관측한 차이도 있으므로 스키마 차이 개수만으로 호환성을 판정할 수 없다.
- 인증 검사 39쌍은 인증 정보를 빼고 호출한다. health만 공개이고 나머지는 401이어야 한다. 실패 응답, 이미지 분기, 저장 형식 변환 전 결과 등 추가 비교는 primary 집계에서 제외한다.
- 스크립트는 비교 결과를 JSON으로 기록한 후 주요 검증 조건을 검사한다. 비교 파일의 존재만으로 검증 성공을 판단하지 않는다. 실행 종료 코드도 확인해야 한다.

## 검증 범위

- Python은 FastAPI 원본 라우터와 데이터베이스, PDF 파서, 보고서 표지 생성기를 사용한다. Python 자식 환경에서 dotenv와 외부 소켓 연결을 막고 OpenAlex 조회, 폴더 이름 생성, 시각 자료 백그라운드 갱신을 대체한다. Rust는 새 개발 전용 루트에 합성 응답 파일만 복사한다. 실제 공급사 키, 승인 파일, 기존 DB를 가져오지 않는다.
- Rust는 업로드된 PDF에 연결된 오프라인 응답을 재생해 분석을 완료한다. Python은 실행 접수와 취소 이벤트를 시험할 수 있게 작업자를 대체한다. Python의 독립적인 분석 성능이나 모델 결과는 검증하지 않았다. 두 서버의 조회를 비교할 때 Rust 결과를 Python DB의 단계별 행으로 넣는다. 그림 설명은 저장된 설명을 양쪽에 넣고 표는 같은 행을 추가한다.
- Rust 시각화 응답을 그대로 넣은 경우와 Python 저장 형식에 맞춘 경우를 구분한다. 후자는 PNG를 원본 바이트대로 저장하고 항목 번호와 도구 목록을 planned_items에 넣는다. 이 변환은 테스트 데이터 준비 단계에만 적용했다. 실제 라이브러리 이관 절차를 시험하지 않았다.
- Python에서는 Mermaid, 채팅, 실험 계획, HTML 재생성, 종합 재실행에 고정 응답 또는 저장된 행을 사용한다. Rust는 개발 모드의 오프라인 경로를 사용한다. 채팅 스트림의 meta, token, done과 저장된 답변 일치 여부를 검사한다. 캐시된 그림 설명의 done과 없는 그림의 error를 구분한다. 실제 유료 호출, 분석 품질, 청크 간 지연과 연결 중단은 검증하지 않았다.
- Mermaid 보정은 양쪽 미설정, Python만 고정 응답을 제공한 경우, 양쪽에 대응하는 응답을 제공한 경우를 분리한다. 마지막 요청 전 Python의 시각화 행을 복원하고 양쪽 원본 코드를 확인한다. 보정 후에는 다시 조회해 저장된 도식이 일치하는지 확인한다.
- PaperBanana 표지는 빈 JSON 객체로 생성한다. 반환 URL을 직접 불러 PNG 형식과 크기를 검사한다. run_token이 있는 Rust 요청은 승인된 유료 이미지 생성 경로에 해당해 별도 검사한다. 그림의 시각적 동일성은 검사하지 않았다.

## 재현 방법

저장소 최상위에서 macOS와 프로젝트 Python 가상환경을 사용한다. Rust 1.94.1의 의존성 캐시가 필요하다. 실행마다 새 디렉터리에 테스트 응답을 내보낸다.

```bash
set -e
export CARGO_TARGET_DIR=/tmp/sasoo-pdf-b09-clean
export CARGO_PROFILE_TEST_DEBUG=0
work=$(mktemp -d)
SASOO_EXPORT_UI_FIXTURE="$work/export" cargo +1.94.1 test --manifest-path sasoo/backend-rust/Cargo.toml --locked --offline --features pdf-xberg-native --test development_runtime development_upload_completes_and_survives_normal_restart
cargo +1.94.1 build --manifest-path sasoo/backend-rust/Cargo.toml --locked --offline --features pdf-xberg-native
sasoo/backend/.venv/bin/python -B sasoo/scripts/compare-backends.py \
  --binary "$CARGO_TARGET_DIR/debug/sasoo-backend" \
  --export "$work/export" --out "$work/results"
```
