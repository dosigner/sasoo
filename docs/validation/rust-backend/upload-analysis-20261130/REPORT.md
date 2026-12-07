# 실제 PDF 업로드와 Rust 분석 요청 연결

2026-11-30 macOS 개발용 Electron에서 Fourier-space Diffractive Deep Neural Network PDF를 파일 입력으로 선택하고 ‘PDF 업로드 후 분석’을 눌렀다. 검증용 Rust 서버는 기존 제품의 업로드, 인증, PDF 추출, 분석 입력 검증 및 결과 조회 코드를 사용한다. 일반 설치본의 백엔드 기본값은 Python이다.

## 유료 호출 전 확인

| 확인 항목 | 실제 관측 |
|---|---|
| 업로드 | multipart POST에서 HTTP 200, 논문 ID 1. 원본과 보관함 사본의 SHA-256이 같았다. |
| 추출 | native PDF child가 6쪽 중 6쪽에서 본문을 추출했다. 응답의 추출 버전이 SQLite의 현재 버전과 같았고, 문서 JSON 파일의 SHA-256이 카탈로그의 값과 같았다. |
| 자동 연결 | 업로드 응답 뒤 Electron이 같은 포트로 POST /api/analysis/1/run을 전송했다. 두 요청 시점 모두 Rust HTTP 서버 PID는 49751이었다. |
| 모델 호출 | 무료 모드에서는 입력 검증 직후 HTTP 402를 반환했다. 같은 DB의 runtime_executions 및 runtime_requests는 모두 0건이었다. |

[업로드 및 DB 대조 결과](free.json)

분석용 입력은 업로드한 논문 ID에서 찾은 현재 추출 버전과 그 PDF로 만든다. 이번 검증 진입점은 이전 검증과 동일한 PDF와 모델, 예산으로 한 번만 실행하도록 범위를 지정한다. 업로드가 성공한 뒤 분석 요청이 실패해도 UI는 이미 받은 논문 ID를 유지한다.

코드 커밋 `63acc85` 기준 Rust 1.94.1 기본 284개, native PDF 310개, 검증 진입점 2개가 통과했다. 기본/native 각각 ignored 5개다. 프런트엔드 테스트 431개, Electron/root 테스트 327개, frontend build/lint와 Electron TypeScript 빌드가 통과했다.

## 승인된 실제 모델 실행

같은 6쪽 PDF를 Electron의 파일 입력에 올리고 ‘PDF 업로드 후 분석’을 한 번 눌렀다. 업로드는 HTTP 200, 자동 분석 요청은 HTTP 202였다. 두 응답의 논문 ID, PDF SHA-256, 추출 버전이 같았다. 업로드부터 Workbench 종합 확인까지 Rust HTTP 서버 PID는 48759였다. PDF 추출과 분석은 이 서버가 시작한 worker에서 실행했다.

- 새 execution 1개와 attempt 1개에서 gpt-6-luna 요청 6건을 실행했다. 6건 모두 completed 및 settled_known이고 미확정 요청은 0건이었다.
- 스크리닝, 인용, 시각 분석, 레시피, 심층 분석, 종합의 파일 해시를 대조했다. 6개 모두 Valid였고 DB의 최신 버전 집합이 완료 기록과 일치했다. 분석 코어는 completed, 별도 시각화 생성이 미지원이라 전체 상태는 Partial이었다.
- Workbench에 실제로 표시된 종합 문장과 DB가 가리키는 저장 파일의 문장 SHA-256이 일치했다. 앱을 종료하고 같은 라이브러리를 읽기 전용으로 다시 연 뒤에도 같은 실행과 문장이 표시됐고 모델 요청 수는 6건이었다.
- 입력 92,996 tokens, 출력 18,288 tokens, cached 0이었다. 이전 검증에 기록한 단가 기준 추정 비용은 USD 0.0184436이다. 공급사 청구서와의 대조는 안 돌려 봤음.
- 최초 UI 시도는 키체인 접근 대기 중 검증 도구의 제한시간에 도달했다. 그 시도의 DB에서 실행 및 모델 요청 0건을 확인한 다음 화면 대기 제한을 풀었다. 새 승인으로 유료 분석을 실행한 횟수는 총 1회였다.

[실행 및 화면 대조 기록](live.json)
