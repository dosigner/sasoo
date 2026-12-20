# 일반 Rust 개발 모드의 Workbench HTML 생성

2026-12-10, macOS arm64와 Electron 43.8.7. 격리 보관함에서 합성 PDF와 오프라인 응답으로 분석했다. Rust는 기존 Mermaid 흐름과 같은 분석 레시피 단계로 HTML 탐색기를 생성한다. 레시피에 표시할 단계가 없으면 심층 분석의 방법 요약을 한 항목으로 표시한다.

| 검증 | 결과 |
| --- | --- |
| 생성 | PDF 업로드 HTTP 200, 분석 HTTP 202. Workbench에서 `Completed`와 Mermaid 흐름도, Nano Banana 3 개념도, HTML 탐색기를 확인했다. |
| 조작 | 종합 카드와 확대 화면에서 방향키로 2단계, End 키로 3단계를 선택했다. 선택된 항목의 강조와 단계 표시가 함께 바뀌었다. 내부 실행 점검도 통과했다. |
| 격리 | iframe은 `sandbox="allow-scripts"`로 실행됐다. iframe의 origin은 `null`이었고 Electron 브리지에 접근할 수 없었다. 외부 요청과 렌더러 오류는 관측되지 않았다. |
| 저장과 재열기 | Electron과 Rust를 함께 종료하고 재실행했다. 연구 보관함에서 다시 열었을 때 같은 실행 ID와 HTML의 SHA-256 `3f0ccfc3bbc91f3744e18a07d27f09b58971fef501ecfda433d2c3240be1d088`을 확인했다. 디스크 산출물과 API 응답도 일치했다. 재열기 중 API POST 0건. |
| 이전 결과 | HTML 도입 전 실행의 Mermaid와 PNG를 같은 해시로 다시 열었다. 결과 항목은 기존 2개였고 API POST는 0건이었다. |
| 좁은 화면 | 1080×820 CSS px 화면에서 iframe 본문과 스크롤 폭이 모두 451 CSS px로, 가로 넘침이 없었다. |
| 공급사 요청 | 오프라인 원장은 6건으로 직전 이미지 포함 경로와 같았다. HTML용 모델 요청과 실제 유료 요청은 0건이었다. |

공개 시 Rust가 저장된 분석 단계와 실행 설정으로 HTML을 다시 만들고 저장할 산출물과 일치하는지 확인한다. 실행 점검은 화면 표시와 조작에 대한 브라우저 관측이다. 서버에 브라우저 점검을 기록하는 기능과 모델 기반 계산형 HTML 생성은 별도 범위다. Windows 설치본은 안 돌려 봤다. 확대 보기에서 iframe에 포커스가 있으면 Escape가 부모 창에 전달되지 않아 닫기 버튼으로 확인했다.

[재열기 화면](workbench-reopened.png), [확대 화면](html-expanded.png), [검산 기록](verification.json)
