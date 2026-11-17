# 과업 A API 연결 범위

기준 HEAD ec0efd514a2933ce32ba882f3ae7423ac20211e5. 구현 위치는 http/library.rs, papers.rs, main.rs 및 제품 frontend. 아래는 격리 synthetic 서버에 한정한다.

| 제품 호출 | 시작 상태 | 현재 연결 방식 |
| --- | --- | --- |
| GET /api/papers, /api/papers/{id} | synthetic 서버 미연결, 기존 PaperService는 runtime 이력 거부 | 기존 owner Db 공유, 현재 execution 상태를 목록 필터/집계/상세에 반영 |
| GET /api/papers/{id}/pdf, /static/library/... | synthetic 서버 미연결 | 기존 AssetService 경계 검증과 Range 응답 재사용 |
| POST /api/analysis/{id}/run | 연결됨 | 기존 synthetic marker/config/hash 검증 유지 |
| GET status/results | 연결됨 | current_results/previous_results 분리 유지 |
| GET /api/settings | 서비스만 있음 | DB의 합성 marker만 표시, 복호화/keychain 접근 없는 기존 mapper |
| GET /api/settings/cost | 미연결 | 원장 요청 수와 unknown_count, 확정 비용 소계만 0, 총 비용은 Unknown |
| GET /api/agents | 미연결 | 검증된 fixture의 frozen catalog 읽기 |
| GET figures/tables/discussion | 서비스만 있음 | 저장 데이터 조회, 새 생성 없음 |
| GET recipe/synthesis | legacy 서비스만 있음 | 현재 runtime 결과만 반환, 이전 성공을 대체 반환하지 않음 |
| GET visualizations | legacy 서비스만 있음 | 현재 생성 Unsupported, 이전 결과는 results.previous_results에 보존 |
| chat/reading guide/figure explain/synthesis/report 생성, upload/delete/settings 변경 | 미지원 | 제품 capability에 따라 비활성화, 서버도 쓰기 거부 |

기존 PaperService.ensure_idle과 rollback DB 보호는 유지했다. runtime 조회는 기존 서버 owner의 Db를 주입하므로 별도 writer나 보호 해제에 의존하지 않는다. PDF 추출 manifest는 합성 fixture의 수작업 준비 상태이며 실제 PDF 추출 품질 증거가 아니다.
