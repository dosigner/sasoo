# P0 저자 입력 및 비용 회귀 재생

기준은 2026-12-13 로보틱스 10편의 1차 자동 추출 결과다. 최신 저자 추출 개선 전의 회귀를 고정한다. 기준 파일은 PDF, 재생 입력 묶음, 보정 목록의 해시와 논문별 비교값만 담는다. PDF 본문, 이름, 실행 파일과 DB는 Git에 넣지 않는다.

|조건|기대값|
|---|---|
|raw, 업로드 자동 입력|Rust 저자 5/10, 자기인용 수와 비율 일치 7/10, 공통 필드 57/60|
|robot, 양쪽 저자 수정 API에 같은 목록 입력|자기인용 10/10, 공통 필드 60/60|
|previous, 기존 별도 표본|자기인용 10/10, 공통 필드 60/60|
|cost, 별도 고정 응답 59개|10편의 60단계, 입력 59,000토큰, 출력 11,800토큰, 추정액 0.011269 USD|

각 조건의 엄격한 해시 일치 수와 Rust 전용 검증 정보를 제외한 공통 필드 일치 수를 구분한다. raw의 P04, P08, P10에서 자기인용 수와 비율이 다르다. 57/60은 회귀 기준이고 G2 합격 기준은 미허용 차이 0건이다. 양쪽에서 저자가 누락되어 일치한 사례도 있다. 과학적 정확도나 실제 과금은 평가하지 않는다.

## 실행

macOS에서 저장소 루트 기준으로 실행한다. Rust 1.94.1, 오프라인 Cargo 캐시, 백엔드 의존성을 갖춘 Python, python3의 Playwright와 Chromium, 설치된 프론트엔드의 Mermaid가 필요하다. PY는 가상 환경의 Python 실행 파일, FRONT는 sasoo/frontend/node_modules가 있는 저장소 루트다. Python과 Rust 소스는 이 체크아웃에서 읽는다. 네 인수는 절대 경로를 쓴다.

SAMPLES는 기존 로보틱스 검증 폴더로 raw, robot, previous를 포함한다. COST는 기존 G2 핵심 분석 입력 폴더다. 각 묶음의 P01부터 P10까지 input.pdf와 cassette가 필요하다. robot에만 authors.txt가 필요하다. prepare.py는 지정한 입력만 새 임시 폴더로 복사하고 해시가 다르면 중단한다. 기존 실행 파일, 저장 결과와 DB는 사용하지 않는다.

```bash
cargo +1.94.1 test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml
cargo +1.94.1 test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml --features pdf-xberg-native
bash docs/validation/rust-backend/p0-replay/replay.sh "$SAMPLES" "$COST" "$PY" "$FRONT"
```

출력 첫 줄의 새 임시 폴더에서 commit, results.json, cost/P01/out/result.json 등의 기록을 확인한다. **P0 regression reproduced** 뒤에 **G2 FAIL**과 종료 코드 1이 나오는 것이 이 기준의 결과다. 종료 코드 1만으로 재현을 판정하지 않는다. 원시 실행 폴더에는 PDF와 개별 저자 정보가 있으므로 외부로 공유하지 않는다.

실제 PDF 업로드는 별도 개발 서버와 격리된 PDF 작업자로 실행한다. 이후 모델 요청은 합성 응답을 재생하며 외부 연결을 차단한다. 로보틱스 검사는 최초 생성, HTML 실패, 복구, 시간 초과, 재검사, 재열기를 양쪽에서 비교하고 저장 파일과 이미지 해시를 확인한다. 비용 검사는 시각화를 제외한 핵심 6단계만 사용하므로 전체 완료 판정과 분리해 API 합계, Python 단계별 값, Rust 저장값을 대조한다.
