# H47 | macOS 내부 설치본 검증

✅ 2026-12-13에 Apple Silicon Mac에서 서명하지 않은 내부 후보 앱을 ZIP으로 묶어 임시 Applications 폴더에 설치했다. 패키징 전후의 Electron 실행 파일, app.asar, Rust 바이너리 해시가 같았다. [설치 기록](installed.json)은 검증한 바이너리와 보관 파일의 SHA-256을 담고 있다.

- 설치한 Electron에서 Rust를 명시적으로 선택했다. 새 프로필의 연구 보관함 화면이 열렸고 설정 조회가 HTTP 200으로 끝났다.
- 실제 렌더러에서 합성 PDF를 HTTP로 업로드했다. 설치한 Rust PDF 자식 프로세스가 추출한 제목과 수식을 검사했다. 자식 프로세스의 문서와 업로드 후 DB에 기록된 문서의 SHA-256이 같았다.
- 오프라인 응답으로 분석을 실행했다. 완료율 100%와 screening, citation, visual, recipe, deep_dive 결과를 확인했다. 앱이 정상 종료한 뒤 SQLite quick_check가 통과했다.
- [별도 HTTP 검사](native-pdf.json)에서 같은 설치본으로 PDF 업로드 201, 다운로드 200, 원본 바이트 일치와 정상 종료를 확인했다.

이 검사는 합성 PDF 한 건과 재생 응답을 사용했다. 실제 모델 품질, 유료 요청, 서명, 공증, Gatekeeper 및 공개 업데이트 경로는 검증하지 않았다. 기존 사용자 프로필과 시스템 Applications는 변경하지 않았다.

## 재현

저장소 루트에서 macOS arm64, Python 3.11 이상과 Playwright, 프로젝트 빌드 의존성을 사용한다. 새로 생성하는 경로만 출력 폴더로 지정한다. ZIP 해시는 빌드와 압축 시각에 따라 달라질 수 있다.

```bash
set -e
work=$(mktemp -d)
SASOO_EXPORT_UI_FIXTURE="$work/export" cargo +1.94.1 test --locked --offline \
  --manifest-path sasoo/backend-rust/Cargo.toml --features pdf-xberg-native \
  --test development_runtime development_upload_completes_and_survives_normal_restart
SASOO_INTERNAL_RUST_DEFAULT=1 CSC_IDENTITY_AUTO_DISCOVERY=false pnpm --dir sasoo build:internal
python3 sasoo/scripts/verify-installed-mac.py \
  --app "sasoo/dist/internal/mac-arm64/Sasoo Internal.app" \
  --export "$work/export" --out "$work/install"
python3 sasoo/scripts/verify-installed-rust.py --http \
  --binary "$work/install/Applications/Sasoo Internal.app/Contents/Resources/backend-rust/sasoo-backend" \
  --out "$work/http"
```

## 내부 기본값과 Python 복귀

같은 ZIP 설치본에서 서버 선택 환경 변수를 제거하고 [세 번 실행한 결과](switch.json)를 기록했다. 첫 실행에서 Rust로 열고 설정에서 Python을 선택했다. 두 번째 실행에서 Python으로 열고 Rust를 다시 선택했다. 세 번째 실행에서 Rust로 열렸다. 각각 창 너비 1200 px와 800 px에서 선택 영역을 검사했다. 설정 오류는 없었고, 세 번 모두 설정 조회가 HTTP 200으로 끝났다. 백업 세 개가 SQLite quick_check를 통과했다.

```bash
python3 sasoo/scripts/verify-internal-electron-mac.py --rust-default \
  --app "$work/install/Applications/Sasoo Internal.app"
```

이 빌드는 격리된 프로필과 오프라인 응답을 사용한다. 일반 배포판의 기본 서버는 Python이다. 서명, 공증, Gatekeeper와 실제 유료 분석은 검증 범위에서 제외했다.
