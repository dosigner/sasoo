# 일반 Rust 개발 모드의 Workbench 이미지 생성

2026-12-09, macOS arm64와 Electron 43.8.7. 격리 보관함에서 1페이지 합성 PDF를 업로드했다. 기존 Mermaid 흐름을 입력으로 Gemini Interactions API의 `gemini-nano-banana-3`에 1K PNG 한 장을 요청하는 경로를 사용했다. 검증에서는 실제 전송을 합성 응답 재생으로 대체했다. [Google 이미지 생성 문서](https://aistudio.google.com/docs/image-generation)

| 검증 | 결과 |
| --- | --- |
| 업로드와 분석 | HTTP 200과 202, Workbench `Completed`. 종합 탭에 기존 흐름도와 Nano Banana 3 방법 개념도가 표시됐다. |
| 이미지 | 1024×512 PNG가 카드와 확대 화면에서 디코딩됐다. 파일, 분석 산출물, HTTP 응답, 렌더러의 PNG 해시가 모두 `be654e1251caed35a27e5110467d4a4aeeb852f4dbc93a42dfe451a036ce60e1`로 일치했다. |
| 재열기 | Electron과 Rust 서버를 종료하고 다시 실행했다. 연구 보관함에서 같은 실행 ID, Mermaid 및 이미지 해시를 확인했다. 재열기 중 API POST 0건, 렌더러 예외 0건. |
| PNG 저장 | Workbench의 그림 저장으로 내려받은 파일이 23,599바이트였고 원본과 SHA-256이 일치했다. |
| 공급사 요청 | 오프라인 원장 6건 중 정확히 1건이 Nano Banana 3 이미지 요청이었다. 유료 API 요청 0건. |

개발 실행의 재생 설정에서 `development_image_renderer=1`을 지정하고 해당 요청에 맞는 응답을 제공한다. 이 설정이 없는 이전 기록도 macOS Workbench에서 Mermaid 흐름도 단독 생성과 재열기를 확인했다. 테스트 코드는 `SASOO_EXPORT_UI_FIXTURE`에 새 경로를 넘겨 GUI 재현용 입력을 내보낼 수 있다.

검증은 이미지 요청 형식, PNG 검증과 저장, Workbench 표시를 포함한다. 실제 모델이 만든 이미지의 내용과 품질, 유료 사용량, Windows 설치본은 안 돌려 봤다.

[재열기 화면](workbench-reopened.png), [검산 기록](verification.json)
