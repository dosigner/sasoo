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
