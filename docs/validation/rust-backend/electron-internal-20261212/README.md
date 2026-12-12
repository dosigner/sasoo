# H46 내부 빌드 전환 검증

✅ 2026-12-12 macOS arm64에서 Electron 43.8.7 내부 앱을 실행했다. 서명은 생략했다. Python 3.14 PyInstaller 번들과 Rust 1.94.1 개발용 바이너리(pdf-xberg-native)를 함께 넣었다. [실행 결과와 SHA-256](mac-arm64.json)은 검사한 빌드에만 적용한다.

| 실행 순서 | SASOO_BACKEND | 확인한 서버 | 보관함 화면 | 인증된 GET /api/settings | HTTP 종료 후 서버 코드 |
|---|---|---|---|---|---|
| 1 | python | Python | 표시 | 200 | 0 |
| 2 | rust | Rust | 표시 | 200 | 0 |
| 3 | 해제 | Python | 표시 | 200 | 0 |

검사 스크립트가 새 임시 폴더에 개발용 표시 파일 두 개를 만들었다. 세 번 모두 같은 폴더와 Electron 프로필을 사용했다. Rust 시작 전과 Python 복귀 전 백업 두 개에서 receipt.json 존재와 SQLite quick_check 통과를 확인했다. 테스트 종료 후 스크립트가 자체 생성한 임시 폴더를 정리했다.

## 재현

macOS arm64, 프로젝트 의존성, Python Playwright 모듈이 필요하다. 아래 명령은 sasoo 디렉터리에서 실행한다. 기존 Python 빌드 출력이 있으면 build:backend가 정리하므로 별도 작업 폴더를 사용한다.

```sh
pnpm test:unit electron
CSC_IDENTITY_AUTO_DISCOVERY=false pnpm build:internal
python3 scripts/verify-internal-electron-mac.py
```

내부 앱의 실행 폴더는 SASOO_RUST_ISOLATED_ROOT로 지정한다. 이 폴더는 격리한 복사본 전용이다. SASOO_BACKEND를 변경하려면 먼저 앱을 완전히 종료한다. 잘못된 값이나 격리 표시 파일 오류가 있으면 시작을 중지한다. 기존 DB가 있으면 Python 실행 전에 Rust의 --prepare-python-rollback 검사를 통과해야 한다. 내부 앱에서는 자동 업데이트를 끈다. 공개 앱의 Python 기본값은 유지한다.

개발용 Electron에서는 PDF 기능이 없는 Rust 바이너리로 오류 안내도 확인했다. Electron의 showErrorBox 호출을 기록한 결과 SASOO_BACKEND=python으로 재시작하라는 문구를 전달했고 다른 서버를 자동으로 실행하지 않았다. 패키지의 실패 대화상자는 별도로 확인하지 않았다.

❓ Windows와 Linux 패키지, 서명, 정식 Python 3.12 배포 빌드, 실제 사용자 라이브러리, 유료 공급사 요청은 안 돌려 봤음.
