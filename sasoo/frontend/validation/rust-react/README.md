# Rust 분석 패널 격리 검증

제품 `AnalysisPanel`, `useAnalysis`, 스타일을 실제 Rust HTTP에 연결하는 수동 검증 진입점이다. 기본 앱 entrypoint와 Electron 설정에는 연결되지 않는다. 전체 앱의 library/settings/chat 검증을 대신하지 않는다.

저장소 루트에서 합성 fixture를 새로 생성한다. 출력의 `REACT_VALIDATION_ROOT` 값을 다음 명령에 사용한다. 이 테스트는 서버를 띄우지 않으며 실제 공급사를 호출하지 않는다.

```bash
cargo test --locked --offline --manifest-path sasoo/backend-rust/Cargo.toml --test synthetic_server_binary export_react_validation_fixture -- --ignored --exact --nocapture
```

환경을 비우고 생성된 합성 root로 서버를 띄운다. 포트가 사용 중이면 기존 서비스를 종료하지 말고 이 검증용 Vite proxy와 서버 포트를 함께 바꾼다.

```bash
env -i SASOO_RUST_ISOLATED_ROOT=<REACT_VALIDATION_ROOT> SASOO_RUST_SYNTHETIC_REPLAY=1 SASOO_API_TOKEN=synthetic-token SASOO_SHUTDOWN_TOKEN=synthetic-shutdown sasoo/backend-rust/target/debug/sasoo-backend --host 127.0.0.1 --port 19871
```

별도 터미널에서 frontend를 띄운다.

```bash
cd sasoo/frontend
pnpm exec vite --config validation/rust-react/vite.config.ts
```

브라우저에서 다음 주소를 연다.

```text
http://127.0.0.1:5179/validation/rust-react/index.html
```

`합성 분석 실행`을 누르면 실제 HTTP, supervisor, child, DB 경로를 실행하고 합성 공급사 응답을 재생한다. 완료 후 분석 상태는 `Partial`, 비용은 `Unknown`이어야 한다. 단계별 목록의 visualization은 `Unsupported`이고 종합 탭에서는 저장된 본문을 읽을 수 있다. 종합 별도 생성은 비활성화한다.

실행 기록과 브라우저 자동 검증 스크립트는 `docs/validation/rust-backend/react-validation-20261117-192239/REPORT.md`를 따른다. 상태 주입 검사는 생성한 합성 root에서만 수행한다. 주입 기록은 보존되므로 재검증할 때는 새 fixture를 생성한다. 실제 데이터 root, 실제 keychain 또는 provider key로 이 설정을 사용하지 않는다.
