# Workbench 계산형 HTML의 실제 OpenAI 응답 검증

2026-12-10, macOS arm64 및 Electron Workbench. 승인한 합성 식 `y = 2 * x + 1`과 계산기 지시문으로 GPT-6 Luna Responses API를 한 번 호출했다. 요청 본문 673바이트의 SHA-256은 Rust 계산기 재생 기록의 요청과 같았다. 출력 한도는 1,500토큰, 재시도는 0회였다.

| 검증 항목 | 관측 |
| --- | --- |
| 실제 응답 | HTTP 200, `completed`. 모델은 합성 원문의 식과 설명용 입력 범위 0~10, 기본값 1을 반환했다. |
| Rust 처리 | 실제 응답 원본을 계산기 단계에 넣고 나머지 여섯 응답은 기존 합성 기록을 재생했다. 공급사가 응답한 바이트와 Rust 원장의 저장 응답 SHA-256이 같았다. |
| Workbench | PDF 업로드 후 분석이 `Completed`로 끝났다. 종합 카드와 확대 화면에서 x=0, 1, 5, 10에 대해 y=1, 3, 11, 21을 표시했다. 네 점의 직접 대입값과 표시값이 일치했다. |
| 잘못된 입력 | 빈 값, -1, 11은 오류를 표시하고 이전 결과와 그래프를 숨겼다. 5를 다시 입력하면 11과 그래프가 복원됐다. |
| 재열기 | Electron과 Rust를 종료한 뒤 연구 보관함에서 열었다. 같은 실행 ID와 계산기 HTML SHA-256이 유지됐고 새 POST 요청 및 렌더러 오류는 각각 0건이었다. |
| 사용량 | 입력 111토큰과 출력 75토큰. OpenAI 공개 표준 요율 적용 결과 USD 0.0000486으로 추정했다. 청구서는 조회하지 않았다. |

실호출은 격리 검증 도구에서 진행했다. Workbench는 수집한 실제 응답으로 계산기를 생성했다. Workbench가 외부 API를 직접 호출하는 경로와 Windows 설치본은 이번 실행에서 검증하지 않았다.

[Workbench 재열기 화면](workbench-reopened.png), [검증 기록](verification.json), [OpenAI 모델과 표준 요율](https://developers.openai.com/api/docs/models/gpt-6-luna)
