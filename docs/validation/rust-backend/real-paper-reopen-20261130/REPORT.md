# 실제 논문 1편의 Rust 분석 및 Electron 재실행

2026-11-30에 Fourier-space Diffractive Deep Neural Network (6쪽)를 Rust worker와 OpenAI로 새로 분석했다. 동일한 저장 폴더로 Electron을 완전히 종료하고 다시 실행했다. 두 프로세스에서 현재 종합 결과가 같은 논문에 표시됐다. [검산 결과](verification.json)

| 항목 | 관측 |
|---|---|
| 입력 | Rust native PDF 추출을 새로 실행했다. PDF, 본문, 문서 JSON, 설정 해시가 기존에 지정한 값과 일치했다. |
| 호출 | gpt-6-luna 모델 응답 6건, 전부 completed. 원장 6건 settled, 사용량 6건 reported, 미확정 0건. 한 논문, 6회 한도, 자동 재시도 0, 앱 예산 상한 USD 1.40. |
| 분석 저장 | screening, citation, visual, recipe, deep_dive, synthesis 모두 Valid. 6개 파일의 SHA-256, DB 최신 버전 6개, 완료 manifest의 버전 집합과 execution ID가 일치했다. |
| 재실행 | Electron 43.8.7 및 Rust 서버의 PID가 모두 바뀌었다. 같은 프로필과 라이브러리를 사용했다. 두 실행 모두 Library에서 논문을 열고 종합 탭의 실제 DOM 문장과 HTTP 및 DB가 가리키는 저장 파일의 문장 SHA-256을 대조했다. 열람 중 기록된 POST, 오류 API 응답, 페이지 예외는 각각 0건이었다. |
| 제품 상태 | 실행 및 분석 코어는 completed. 별도 시각화 생성이 unsupported라 Workbench의 전체 상태는 Partial이다. 그림과 표의 독립 추출 품질 및 모델 해석의 과학적 정확성은 검증 범위 밖이다. |
| 사용량 | 입력 92,586 tokens, 출력 18,348 tokens, cached 0. 이전 승인 실행에 기록된 단가를 적용하면 USD 0.0184326이다. 공급사 청구서 대조는 안 돌려 봤음. 현재 설정/비용 화면의 실사용 집계는 아직 Unknown이다. |

## 다시 열기

개발 빌드의 Rust 결과 열람 모드는 로컬로 저장한 분석 DB와 산출물을 읽는다. 재실행에는 모델 키가 필요하지 않다. 원문, 모델 응답, 암호화된 키, 스크린샷은 사용자 전용 로컬 폴더에 보존했다. 이 실행의 로컬 폴더에는 결과를 다시 여는 command 파일과 첫 실행 및 재실행의 화면이 있다. 배포된 Sasoo는 Python 기본값을 유지한다.

이전 partial 실행의 상태를 수정하지 않았다. 이번 실행에서 worker가 원본 PDF와 본문, 설정, 단계별 입력, 검증 정책에 묶인 정산 상태를 확인한 뒤 최신 결과를 원자적으로 발행했다. 격리 개발 앱은 이 결과를 읽기 전용으로 연다.

코드 커밋 `04bee42` 기준 macOS arm64에서 Rust 1.94.1 기본 284개, native PDF 310개, frontend 431개, Electron/root 325개 테스트가 통과했다. Rust 전체 suite에는 각각 ignored 5개가 있다. frontend lint/build 및 Electron TypeScript 빌드가 통과했다. Windows와 배포 설치본 재실행은 안 돌려 봤음.
