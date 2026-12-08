# 일반 Rust 개발 모드의 PDF 업로드와 결과 재열기

2026-12-08, macOS arm64와 Electron 43.8.7. Electron의 `SASOO_DEV_BACKEND=rust` 모드에서 개발용 Rust 실행 파일을 시작했다. 전용 root의 SQLite, PDF 파일 및 Electron 프로필을 두 실행에서 공유했다. 입력은 저장소의 1페이지 합성 PDF다. 이 PDF와 native 추출에 고정한 합성 공급사 응답을 오프라인으로 재생했다.

| 관측 | 결과 |
| --- | --- |
| PDF 업로드 및 분석 요청 | HTTP 200, 202. PDF.js에서 업로드한 1페이지를 렌더링했다. |
| 분석 결과 | SQLite 실행과 HTTP 분석 코어는 `completed`. 최신 결과 6개와 완료 manifest의 SHA-256이 디스크의 파일과 일치했다. 원장에 오프라인 재생 5건이 저장됐다. |
| 종료 및 재실행 | 두 실행 모두 Electron 종료 코드 0과 Rust 포트 폐쇄를 확인했다. Electron PID 70253 → 70586, Rust 서버 PID 70257 → 70591. |
| 연구 보관함에서 다시 열기 | 논문 ID 1, 추출 버전 `bd46bfa0-6db8-4ba7-be10-e29be5baba2e`, 분석 실행 `d357d3e2-ee7b-4b82-9c7d-c31d20b49a1a`가 일치했다. 종합 문장이 두 실행의 화면과 HTTP에서 일치했고 결과와 manifest 파일 해시도 같았다. 재열기 중 API POST 0건. |
| 화면과 오류 | Workbench 전체 상태는 `Partial`이다. 별도 시각화 생성은 미지원이다. 두 실행에서 렌더러 예외 0건. |

[Electron 재실행 후 화면](electron-reopened.png), [HTTP, SQLite 및 파일 검산 기록](electron-reopen.json).

Rust 기본 테스트 284건, native PDF 테스트 311건, Electron 단위 테스트 330건이 통과했다. Rust 두 suite의 실패는 0건이고 기존 ignored 테스트는 각각 5건이다. SQLite quick check는 정상이고, 완료 manifest의 버전 집합과 DB의 최신 결과 버전 집합이 일치했다.

## 재현

아래 Rust 통합 테스트가 업로드와 분석 완료, 서버 재실행 후 조회를 검사한다. cassette 누락 시 실행 행을 만들지 않음, 대기 중 cassette 변경 시 worker 호출을 막음, 기존 논문의 명시적 재분석, 분석 중 정상 종료 후 이전 결과 유지와 재분석도 검사한다.

```bash
cargo test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml \
  --features pdf-xberg-native --test development_runtime
```

Electron 검증용 root를 만들려면 아직 생성되지 않은 절대 경로를 `SASOO_EXPORT_UI_FIXTURE`로 지정해 위 테스트를 실행한다. 업로드할 PDF는 `sasoo/backend-rust/tests/fixtures/stage/synthetic-figure.pdf`다. 앱 실행 전 프런트엔드와 Electron을 빌드하고, 사용 가능한 loopback 포트를 선택한다.

```bash
pnpm --dir sasoo build:frontend
pnpm --dir sasoo build:electron
SASOO_DEV_BACKEND=rust SASOO_RUST_ISOLATED_ROOT=/absolute/path/to/fixture \
  SASOO_RUST_DEV_PORT=18765 pnpm --dir sasoo start
```

검증 범위는 macOS 개발용 Electron과 오프라인 공급사 응답이다. Windows PDF child 실행과 설치본, 실제 공급사 응답과 과금, 실제 논문 corpus의 PDF 품질 평가는 이번에 실행하지 않았다.
