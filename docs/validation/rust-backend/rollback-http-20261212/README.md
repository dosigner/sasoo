# Rust 분석 결과를 Python에서 다시 여는 검증

✅ 격리된 라이브러리 하나에서 Rust가 분석을 완료한 뒤 롤백 CLI와 Python 서버를 차례로 두 번 실행했다. 두 번 모두 Python의 분석 상태는 completed 100%였다. [실행 증거](roundtrip.json)에 실행 파일과 검사 스크립트의 SHA-256, 단계별 결과와 이미지 해시를 남겼다.

| 항목 | Rust 종료 직후 | 첫 번째 변환과 Python 조회 | 두 번째 변환과 Python 조회 |
|---|---:|---:|---:|
| Python용 분석 결과 행 | 0 | 7 | 7 |
| Rust 실행 수 | 1 | 1 | 1 |
| Rust 요청 기록 수 | 7 | 7 | 7 |
| Rust 사용량 기록 수 | 7 | 7 | 7 |
| 논문 폴더에 저장된 시각화 PNG 수 | 0 | 1 | 1 |
| Python 비용 합계 | 해당 없음 | 0.001 USD | 0.001 USD |
| 금액 미확인 건수 | 해당 없음 | 1 | 1 |
| 입력 / 출력 토큰 | 해당 없음 | 5195 / 2163 | 5195 / 2163 |

- Rust 개발 서버에서 합성 PDF를 업로드했다. 해당 PDF에 연결된 오프라인 응답으로 분석을 실행한 뒤 정상 종료했다.
- 실제 롤백 CLI가 같은 DB와 라이브러리에 Python용 결과를 만들었다. 검사 스크립트는 DB에 직접 쓰거나 이미지 경로를 보정하지 않는다. 각 변환 전후에 SQLite 무결성을 확인하고, Python 서버를 종료한 후에도 결과 행과 사용량 수가 바뀌지 않았음을 검사했다.
- 원본 Python 진입점을 실행했다. 환경 파일, 운영체제 키 저장소, Python 외부 소켓 접근을 차단했다. 분석 상태, 결과, 레시피, 시각화, 비용, PDF, 정적 PNG는 실제 HTTP로 읽었다. Python의 분석 작업자나 조회 함수를 대체하지 않았다.
- screening, citation, visual, recipe, deep_dive의 JSON 값 5개가 Rust 결과와 같았다. Python 완료 검사에서는 이 5개와 synthesis, visualization이 completed였고 review_map은 skipped였다.
- Rust가 인라인으로 반환한 PNG와 Python 정적 URL에서 받은 1024 × 512 px PNG의 바이트가 일치했다. 두 번째 조회에서도 같은 파일을 받았다. 업로드한 PDF의 바이트도 일치했다.
- 두 번의 결과 행 해시는 같았다. 해시는 같은 실행 안에서 비교한다. 새 실행에서는 일회성 ID와 임시 경로 때문에 달라질 수 있다.

이 결과는 합성 논문 한 편에서 Python 전환을 반복해도 중복 집계되지 않았다는 증거다. 비용과 토큰은 합성 기록에서 읽었고 실제 청구를 확인하지 않았다. 기존 사용자 라이브러리, 다른 운영체제, 전환 사이의 새 분석이나 수정, 프로세스 강제 종료 후 복구는 검사하지 않았다.

## 재현

저장소 최상위에서 실행한다. 이전 [HTTP 비교 연구](../parity-20261212/README.md)의 서버 시작 및 요청 도우미와 동일한 종류의 합성 PDF를 사용한다. 기존 비교 결과 파일은 읽거나 수정하지 않는다.

```bash
set -e
export CARGO_TARGET_DIR=/tmp/sasoo-pdf-b09-clean
export CARGO_PROFILE_TEST_DEBUG=0
work=$(mktemp -d)
SASOO_EXPORT_UI_FIXTURE="$work/export" cargo +1.94.1 test --manifest-path sasoo/backend-rust/Cargo.toml --locked --offline --features pdf-xberg-native --test development_runtime development_upload_completes_and_survives_normal_restart
cargo +1.94.1 build --manifest-path sasoo/backend-rust/Cargo.toml --locked --offline --features pdf-xberg-native
sasoo/backend/.venv/bin/python -B sasoo/scripts/verify-python-rollback.py \
  --binary "$CARGO_TARGET_DIR/debug/sasoo-backend" \
  --export "$work/export" --out "$work/results"
```
