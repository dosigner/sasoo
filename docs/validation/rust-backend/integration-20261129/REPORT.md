# Sasoo Rust 로컬 통합과 잔여 기능 (2026-11-29)

원격 제품 기준점 `5f5d21d`와 격리 Rust 실행 브랜치 `be7b501`을 `005dae8`에서 병합했다. 제품 기본 실행과 배포 대상은 Python이다. 아래 표는 개발자가 선택하는 격리 Rust Workbench에서 각 Python API에 도달할 수 있는 범위를 설명한다.

## 전환 순서

1. 실제 논문 분석 완료와 재진입. 기존 OpenAI 검증에서는 한 논문의 모델 응답 6개가 저장됐지만 최종 상태는 partial이고 최신 결과 발행은 0건이었다. 단계 결과, 최종 완료 기록, 최신 결과, HTTP와 Workbench에 같은 실행이 표시돼야 한다. Gemini 실응답 및 Windows 프로세스 복구는 별도 검증 대상이다.
2. PDF 입력과 라이브러리. 업로드, 추출, 재추출, 검색, 선택 문맥은 native 후보 경로가 있다. 업로드한 문서를 같은 Rust 런타임에서 분석하고 목록에 다시 들어오는 흐름, 메타데이터 수정과 삭제를 연결해야 한다.
3. 결과를 만드는 사용자 기능. 그림 설명과 스트리밍, 읽기 질문과 토론 변경, 시각화 생성/재생성, Mermaid, 실험 계획, 종합 재생성, 보고서 내보내기가 남아 있다. 저장 자료 조회와 생성 성공은 각각 검증한다.
4. 설정과 비용. 에이전트 목록은 고정 fixture이고, 설정 쓰기 및 개별 에이전트 조회는 미연결이다. 비용 원장과 합성 Unknown 표시는 구현돼 있다. 공급사별 알려진 사용량과 미확인 사용량을 합친 기간별/논문별 통계 및 효율을 실제 결과와 대조해야 한다.
5. 제품 전환. 기존 사용자 라이브러리 사본에서 Python/Rust 차등 검사, DB 백업과 Python 복귀, macOS/Windows 패키지와 CI를 검증해야 한다. 프로젝트 계획 6절의 Review 생략, 사용량 미확인, 빈 그림 설명, producer 종료/취소와 늦게 들어온 비용 계약도 포함한다.

## Python API 39개와 Rust 연결 상태

현재 Python 앱의 OpenAPI에서 동작 38개를 읽었다. 별도 정적 파일 동작 1개를 합치면 기존 inventory 39개와 메서드 및 경로가 일치한다. 분류는 Rust의 HTTP 분기와 서비스 코드 기준이다. 모든 동작을 실제 데이터로 실행한 결과는 아니다. 미연결 17개 외에도 합성, 저장 결과 조회, 부분 지원과 별도 후보 모드가 있으므로 나머지 22개를 전환 완료율로 계산할 수 없다.

| Python API | 상태 | 범위 |
|---|---|---|
| `GET /` | 기반 경로 | 기동 정보, health, 파일 응답, 종료 처리 |
| `GET /health` | 기반 경로 | 기동 정보, health, 파일 응답, 종료 처리 |
| `GET /static/library/{requested_path:path}` | 기반 경로 | 기동 정보, health, 파일 응답, 종료 처리 |
| `POST /shutdown` | 기반 경로 | 기동 정보, health, 파일 응답, 종료 처리 |
| `POST /api/papers/upload` | 별도 PDF 모드 | native PDF 후보 서버에서 업로드 지원. 합성 분석 서버와 함께 켤 수 없음. HTTP 403 |
| `GET /api/papers` | 읽기 연결 | 격리 DB 또는 fixture 조회. 새 자료 생성은 별도 |
| `GET /api/papers/{paper_id}` | 읽기 연결 | 격리 DB 또는 fixture 조회. 새 자료 생성은 별도 |
| `GET /api/papers/{paper_id}/pdf` | 읽기 연결 | 격리 DB 또는 fixture 조회. 새 자료 생성은 별도 |
| `PATCH /api/papers/{paper_id}` | 제품 경로 미연결 | 논문 제목 등 메타데이터 변경. HTTP 403 |
| `DELETE /api/papers/{paper_id}` | 제품 경로 미연결 | 논문 삭제와 연관 자료 정리. HTTP 403 |
| `POST /api/analysis/{paper_id}/run` | 격리 분석 | 합성 실행의 상태, 결과, 취소. 실제 공급사 완료 경로는 별도 |
| `POST /api/analysis/{paper_id}/cancel` | 격리 분석 | 합성 실행의 상태, 결과, 취소. 실제 공급사 완료 경로는 별도 |
| `GET /api/analysis/{paper_id}/status` | 격리 분석 | 합성 실행의 상태, 결과, 취소. 실제 공급사 완료 경로는 별도 |
| `GET /api/analysis/{paper_id}/results` | 격리 분석 | 합성 실행의 상태, 결과, 취소. 실제 공급사 완료 경로는 별도 |
| `GET /api/analysis/{paper_id}/figures` | 읽기 연결 | 격리 DB 또는 fixture 조회. 새 자료 생성은 별도 |
| `GET /api/analysis/{paper_id}/tables` | 읽기 연결 | 격리 DB 또는 fixture 조회. 새 자료 생성은 별도 |
| `GET /api/analysis/{paper_id}/recipe` | 저장 결과 조회 | 저장된 레시피, 종합 또는 실험 계획 조회 |
| `GET /api/analysis/{paper_id}/mermaid` | 제품 경로 미연결 | Mermaid 조회. HTTP 501 |
| `GET /api/analysis/{paper_id}/visualizations` | 제한 응답 | 합성 실행에서 현재 시각화는 unsupported. snapshot의 저장 결과는 읽을 수 있음. HTTP 200 (unsupported) |
| `POST /api/analysis/{paper_id}/mermaid/repair` | 제품 경로 미연결 | Mermaid 보정. HTTP 403 |
| `POST /api/analysis/{paper_id}/visualizations/{viz_id}/regenerate` | 제품 경로 미연결 | 시각화 재생성. HTTP 403 |
| `POST /api/analysis/{paper_id}/visualizations/{viz_id}/html-check` | 제품 경로 미연결 | 시각화 HTML 검사 결과 등록. HTTP 403 |
| `GET /api/analysis/{paper_id}/synthesis` | 저장 결과 조회 | 저장된 레시피, 종합 또는 실험 계획 조회 |
| `POST /api/analysis/{paper_id}/synthesis` | 제품 경로 미연결 | 종합 새로 생성. HTTP 403 |
| `GET /api/analysis/{paper_id}/report` | 제품 경로 미연결 | 보고서 생성/내보내기. HTTP 501 |
| `POST /api/analysis/{paper_id}/figures/{figure_id}/explain` | 제품 경로 미연결 | 그림 설명 생성. HTTP 403 |
| `POST /api/analysis/{paper_id}/figures/{figure_id}/explain/stream` | 제품 경로 미연결 | 그림 설명 스트리밍. HTTP 403 |
| `POST /api/analysis/{paper_id}/paperbanana` | 제품 경로 미연결 | PaperBanana 그림 생성. HTTP 403 |
| `POST /api/analysis/{paper_id}/experiment-plan` | 제품 경로 미연결 | 실험 계획 생성. HTTP 403 |
| `GET /api/analysis/{paper_id}/experiment-plan` | 저장 결과 조회 | 저장된 레시피, 종합 또는 실험 계획 조회. HTTP 404 |
| `POST /api/analysis/{paper_id}/chat` | 제품 경로 미연결 | 선택 구절 질문, 읽기 도움, 채팅 스트리밍. HTTP 403 |
| `GET /api/analysis/{paper_id}/discussion` | 읽기 연결 | 격리 DB 또는 fixture 조회. 새 자료 생성은 별도 |
| `POST /api/analysis/{paper_id}/discussion/reset` | 제품 경로 미연결 | 토론 초기화. HTTP 403 |
| `DELETE /api/analysis/{paper_id}/discussion` | 제품 경로 미연결 | 토론 삭제. HTTP 403 |
| `GET /api/settings` | 읽기 연결 | 격리 DB 또는 fixture 조회. 새 자료 생성은 별도. HTTP 200 |
| `PUT /api/settings` | 제품 경로 미연결 | 설정 변경 및 공급사 설정 저장. HTTP 403 |
| `GET /api/settings/cost` | 비용 부분 연결 | 합성 요청의 미확인 비용과 토큰 표시. 효율과 전체 실사용 집계 미완 |
| `GET /api/agents` | 읽기 연결 | 격리 DB 또는 fixture 조회. 새 자료 생성은 별도 |
| `GET /api/agents/{name}` | 제품 경로 미연결 | 개별 에이전트 상세. HTTP 501 |

분류 근거는 [Rust HTTP 진입점](../../../../sasoo/backend-rust/src/http/mod.rs), [라이브러리 조회](../../../../sasoo/backend-rust/src/http/library.rs), [분석](../../../../sasoo/backend-rust/src/http/analysis.rs), [PDF 후보](../../../../sasoo/backend-rust/src/http/pdf_candidate.rs), [Python API 목록](../../../../sasoo/contract-fixtures/rust-backend-v2/inventory.json)에 있다. 실제 공급사 결과는 [11월 17일 실행 기록](../approved-openai-20261117/REPORT.md)에 있다.

## 기존 미커밋 작업 대조

- 원래 main의 추적 수정 48개, M1 merged의 추적 수정 33개 모두 최초 병합본과 파일 내용이 달랐다. 이 수치는 기능 수가 아니다. 디렉터리 이름 또는 파일 전체 해시만으로 보존 여부를 판단할 수 없다.
- M1 merged에서 재현된 차이는 32글자 이상 같은 Unicode 알파벳 문자 반복 검사와 결과 완료 판정이었다. 기존 회귀 검사 8개를 통합본에 옮겼고, 수정 전 4개가 실패했다. 필수 레시피 목적이 반복 문자열인데 재시도 후 Valid가 되던 사례를 포함한다.
- M1 merged의 pipeline/factory, checkpoint 및 replay, queued UI 회귀 검사는 실행 브랜치의 worker/replay 구현과 파일 구성이 다르다. 동일한 보장을 제공하는지는 미확인이다. 원래 main의 채팅 검색, 선택 문맥, 그림 스트림 복구, PDF 선택 표시, UI 변경도 파일 단위로 덮어쓰지 않고 기존 폴더에 보존했다.
- `85ec92a`에는 본문 준비와 시각 자료 동기화를 함께 기다리는 Workbench polling 변경이 있다. 초기 Phase 17 계열과 함께 원래 가지에 보존했다. 이번 통합의 부모 커밋은 원격 제품과 M1 execution이다.

## 통합본에서 실행한 검사

- Darwin arm64에서 Rust 1.94.1과 잠긴 의존성을 사용했다. 기본과 native PDF 검사를 순서대로 실행했다. Python 암호문 호환 검사는 기존 backend 가상환경을 이 작업 폴더에 연결해 실행했다.
- UI와 HTTP 분류는 별도 검증이다. [제품 Workbench 검사](../remaining-work-20261117/task-a/browser_check.py)를 새 합성 fixture에서 실행했다. 1440×1000 및 768×900 화면, API 응답 42건, 오류 및 외부 요청 0건, 화면/HTTP/DB 내용 일치를 확인했다. 실행 시 공급사 호출은 0회였다. [검증 화면](workbench-1440.png)
- 표에서 HTTP 코드가 있는 행은 합성 fixture의 복사본에 직접 요청했다. 제품 미연결 17개 중 14개는 쓰기를 차단해 403, Mermaid/보고서/에이전트 상세 GET 3개는 501이었다. 실험 계획 GET의 404는 해당 fixture에 저장된 계획이 없는 경우다. 시각화 GET은 HTTP 200과 본문 unsupported를 함께 반환했다.
- frontend의 TypeScript, lint, build 및 테스트 431개와 Electron/root 테스트 325개, Electron TypeScript 빌드가 통과했다. Python은 빈 임시 DB에서 실제 FastAPI lifespan을 실행하고 TestClient로 health와 논문 목록 200을 확인했다.
- 패키징 파일 필터에 Rust 소스/빌드 산출물과 검증 입력이 포함되는 것을 재현했다. electron-builder의 설치된 파일 필터에서 변경 후 Rust 소스/바이너리와 contract fixture는 제외되고 Electron JS, frontend HTML은 포함된다. 릴리스 패키지 생성과 Windows 실행은 안 돌려 봤음.

최종 코드 `86c2c15` 기준 Rust 기본은 283 passed, native PDF는 309 passed였다. 각각 0 failed, 5 ignored다. 수동 fixture exporter는 브라우저 검사 준비 중 따로 실행했다. 고정 논문 검색, 페이지 확인, 선택 영역, M1 corpus 입력 대조 4개는 이번에 안 돌려 봤음. 중간에 기본/native 컴파일이 겹쳤을 때 native PDF child 검사 2개가 실패했고, 최종 검증은 두 전체 검사를 순차 실행했다.

재현할 때는 프로젝트 규칙대로 Python backend 가상환경을 먼저 준비하고 다음 명령을 순서대로 실행한다.

```bash
cargo +1.94.1 test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml
cargo +1.94.1 test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml --features pdf-xberg-native
```
