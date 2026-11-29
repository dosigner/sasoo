# 과업 C: 승인 사본 PDF 본문 추출 품질

## 결론

✅ `text-layer-v3`에서 고정한 3편 12쪽의 본문 anchor 36/36개를 whitespace만 정규화해 찾았다. 각 쪽의 세 anchor는 화면에서 읽은 순서대로 한 번씩 나왔다. 이 표본에서 확인한 치명적 숫자/단위 손상, 의미를 바꾸는 본문 누락/순서 오류는 0건이다. 이는 선택한 12쪽의 본문 표본에 대한 합격이다. 10편 185쪽 전체의 품질 합격이나 실제 공급사 분석 성공을 뜻하지 않는다.

🔶 이전 `text-layer-v2`의 FourierSpaceDNN 물리 4쪽에서 `D2NN`의 `D2`가 같은 시각적 줄의 뒤쪽 문장으로 이동했다. PyMuPDF의 독립 텍스트 추출과 2배율 렌더에서 원래 위치를 확인했다. 원인은 vendor의 topological block 내부 정렬이 baseline의 약 0.0001 PDF user unit 차이를 엄격히 비교한 데 있었다. 같은 줄로 묶인 span을 row-aware Y/X 순서로 정렬하도록 수정했다. 원문에 의존하지 않는 두 단 합성 PDF 회귀 검사는 수정 전 실패, 수정 후 통과했다.

## 고정 표본과 방법

- 페이지와 시각적 선택 이유는 추출 점수 확인 전에 [SELECTION.md](SELECTION.md)에 고정했다. OpticalComm 30/41쪽과 GR00T N1 18/36쪽은 각각 결론 본문이 끝나는 물리 페이지다. 뒤쪽은 약어/참고문헌/저자 소개 또는 부록/참고문헌이므로 본문 말미로 선택했다.
- 승인 사본에서 물리 페이지 12개를 PyMuPDF 1.27.2.3으로 2배율 렌더한 후 `view_image`로 직접 판독했다. 이미지, PDF 원본, 본문 발췌, anchor 원문은 저장소 밖 `/tmp/sasoo-pdf-quality-20261117`에만 두었다. 개인 자료의 외부 전송은 하지 않았다.
- 본문 anchor는 각 페이지 3개, 총 36개다. 비교는 Python `str.split()` 뒤 공백 하나로 합치는 whitespace 정규화만 사용했다. 숫자, 부호, Greek 문자, 단위, 대소문자, 기호는 바꾸지 않았다. 페이지별 최초 위치와 출현 횟수로 보존, 순서, 중복을 확인했다.
- 최초 작성한 36개 중 3개는 수기 판독 기록의 문제였다. 한 개는 micro 문자 U+00B5와 U+03BC를 혼동했고, 한 개는 본문 중간의 인용을 기록에서 생략했으며, 한 개는 물결 표시를 U+007E로 기록했다. 렌더와 PyMuPDF를 다시 대조해 이 세 기록을 고쳤다. 원래 anchor, 정정 사유, 최종 anchor는 저장소 밖에 별도 보존했고 각 파일의 SHA-256은 [HASHES.json](HASHES.json)에 있다. 이를 추출 결과의 정규화나 합격 기준 변경으로 취급하지 않았다. 나머지 한 개는 실제 v2 추출 결함이며 원래 anchor를 유지했다.
- 최초 기록으로는 v2에서 32/36개가 일치했다. 세 수기 기록을 정정한 동일 페이지 표본은 v2에서 35/36개가 일치했고, v3에서 36/36개가 일치했다. 수정 전후의 실패 한 개는 FourierSpaceDNN 4쪽의 같은 anchor다.

| 문서 | 물리 페이지 | anchor | 누락 | 순서 위반 | 중복 | 검사한 숫자/단위 손상 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| OpticalComm Review | 3 | 3/3 | 0 | 0 | 0 | 0 |
| OpticalComm Review | 10 | 3/3 | 0 | 0 | 0 | 0 |
| OpticalComm Review | 20 | 3/3 | 0 | 0 | 0 | 0 |
| OpticalComm Review | 30 | 3/3 | 0 | 0 | 0 | 0 |
| FourierSpaceDNN | 1 | 3/3 | 0 | 0 | 0 | 0 |
| FourierSpaceDNN | 2 | 3/3 | 0 | 0 | 0 | 0 |
| FourierSpaceDNN | 4 | 3/3 | 0 | 0 | 0 | 0 |
| FourierSpaceDNN | 5 | 3/3 | 0 | 0 | 0 | 0 |
| GR00T N1 | 1 | 3/3 | 0 | 0 | 0 | 0 |
| GR00T N1 | 3 | 3/3 | 0 | 0 | 0 | 0 |
| GR00T N1 | 10 | 3/3 | 0 | 0 | 0 | 0 |
| GR00T N1 | 18 | 3/3 | 0 | 0 | 0 | 0 |

표의 손상 0은 확인한 anchor와 Fourier 4쪽의 결함 인접 본문에 한정한다. 특히 표 셀 전체, 그림 내부 텍스트, OCR, 수식 LaTeX 생성은 `text-layer-v3` 지원 범위 밖이다.

## 재추출과 검증

- ✅ 승인 사본 10편의 PDF 전체 SHA-256을 재확인하고 현 소스로 185쪽을 순차 재추출했다. 185/185쪽에 native 텍스트가 있었다. 각 PDF, v2/v3 full text, v3 page-text, 설정과 소스/합성 fixture의 전체 SHA-256은 [HASHES.json](HASHES.json)에 있다. 엔진은 `xberg-native-pdf 1.3.10`, upstream revision `2b2d4186e7b0db959c15150008564ee41aa73d62`, profile은 `text-layer-v3`, 문맥 builder는 `document-context-v4`다.
- ✅ v2와 v3의 텍스트 SHA-256은 5편에서 달랐고, 실제 바뀐 페이지는 17/185쪽이다. 변경 페이지와 페이지별 숫자, 부호, %, micro 문자의 문자 개수 비교 결과는 [DELTA_SUMMARY.json](DELTA_SUMMARY.json)에 있다. 그 문자 개수는 17쪽 모두 같았다. 이는 토큰의 위치와 본문 정확도를 보증하지 않으므로 고정 12쪽의 시각적 대조와 분리했다.
- ✅ 독립 합성 fixture의 targeted Rust 회귀 검사는 수정 전 0 passed / 1 failed, 수정 후 1 passed / 0 failed였다. `cargo build --locked --offline --features pdf-xberg-native --example pdf_probe` 성공. 최종 fixture를 재생성한 뒤 native feature 전체 `cargo test --locked --offline --features pdf-xberg-native`는 296 passed / 0 failed / 5 ignored였다. 현재 공유 worktree의 다른 과업 변경도 이 전체 검사에 포함됐다.
- 합성 fixture는 ReportLab 4.5.0의 [생성 스크립트](../../../../../sasoo/backend-rust/tests/fixtures/generate_superscript_two_column.py)로 만들었다. `invariant=1`로 두 번 재생성해 동일한 PDF SHA-256을 확인하고 렌더도 직접 확인했다. 수정 전 [실패 로그](targeted-red.log), 수정 후 [통과 로그](targeted-green.log), [native 전체 검사 요약 로그](native-suite-excerpt.log), [probe 빌드 로그](pdf-probe-build.log)를 보존했다. 전체 검사 요약은 실제 로그의 `Running`/`test result` 줄만 추린 것으로, 원문 PDF 본문은 담지 않았다.
- ✅ vendor 원본 해시는 `SASOO-PROVENANCE.json`에 남겨두고, `SASOO-reading-order.patch`에 v3 차이를 추가했다. `git apply --reverse --check`가 현재 vendor 소스에 성공했다. 새 patch SHA-256을 `NATIVE_SETTINGS`에 넣고 추출 profile을 v3으로 올렸다. v2 산출물은 덮어쓰지 않았다.

## 미실행 계약과 한계

- 기존 ignored 3개는 `SASOO_CHAT_PARITY_DIR` 아래의 `retrieval-results.json`, `selection-results.json`, `papers/<paper>/.document_context.json`과 독립 생성된 `SASOO_CHAT_PAGE_TEXT`, `SASOO_CHAT_PAGE_BLOCKS` JSON을 요구한다. 승인된 review-run library, 기존 무료 검증 출력, 현재 저장소에서 이 frozen 3편 입력 세트를 찾지 못했다. 따라서 ignored 상태로 두고 직접 실행하지 않았다. 이번 10편의 v3 출력으로 대체하지 않았다.
- 이번 표본의 36 anchor는 각 페이지 본문 전체를 전수 검사한 결과가 아니다. 이 평가를 전체 185쪽으로 일반화할 수 없다. 수식 배치와 구조화된 표가 중요한 공급사 분석 입력이라면 별도 검토가 필요하다.

## 학습 메모

같은 줄의 글자라도 PDF의 baseline 좌표에는 아주 작은 차이가 있을 수 있다. 두 단 block을 재배열할 때 Y만 엄격히 비교하면 앞 글자가 뒤로 밀린다. 독립 합성 fixture에서 수정 전 실패를 확인하고, 실제 페이지 렌더와 추출을 나란히 대조한 다음, 원문을 고치지 않고 정렬 규칙을 고쳐야 한다. 같은 텍스트의 Python/Rust 문맥 일치는 PDF 읽기 순서의 검증이 아니라는 점이 함정이다.
