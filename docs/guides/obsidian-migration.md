# Obsidian Vault 전환 가이드

- 상태: Initial Copy Completed · Production Cutover Pending
- 갱신: 2026-12-23
- Source: `/data/AppData/obsidian` · Target: `/data/AppData/knowledgeos/vault`

## 원칙

KnowledgeOS application source repository에 사용자 문서를 복사하지 않는다. 운영 Vault는 `/data/AppData/knowledgeos/vault`로 분리하고 container에서 `/data/knowledge`로 mount한다.

- application source와 사용자 데이터의 backup·release 주기를 분리한다.
- hidden application metadata를 KnowledgeOS filesystem API 경계 밖으로 분리한다.
- 원본 Vault를 수정하지 않고 보존해 전환 실패 시 즉시 rollback할 수 있게 한다.
- 1차 import에서 상대 경로를 유지해 Markdown link와 embed 손상을 최소화한다.

## Target Layout 및 분류

```text
/data/AppData/knowledgeos/
├── import-archive/       # rollback용 hidden app state archive (0700/0600, API 미노출)
├── state/
│   └── index.sqlite
└── vault/
    ├── _attachments/
    ├── _templates/
    ├── _trash/obsidian/  # Obsidian .trash/ 분리 (자동 복원 금지)
    ├── ai/
    ├── daily/
    ├── imports/obsidian/ # 모든 non-hidden 활성 콘텐츠 상대 경로 그대로 복제
    ├── inbox/
    ├── projects/
    └── references/
```

- **활성 Vault 제외 대상**: `.obsidian/`, `.smart-env/`, `.stfolder*`, `.DS_Store`, `.silverbullet.auth.json` (필요한 rollback metadata는 `import-archive/`에 timestamp snapshot으로 보관).
- 1차 migration에서는 디렉터리명을 임의로 바꾸지 않는다.

## 전환 단계

### Phase 1: Initial Copy 및 안전한 재실행

```bash
./scripts/migrate-obsidian-vault.sh --dry-run
./scripts/migrate-obsidian-vault.sh --execute
./scripts/migrate-obsidian-vault.sh --verify
```

- `--dry-run`은 실제 대상 디렉터리(`imports/obsidian/`, `_trash/obsidian/`)가 존재하면 해당 대상과 SHA-256을 사전 비교해 신규 파일과 수정 충돌을 함께 보고한다.
- `--execute` 재실행 시 활성 노트 또는 휴지통에 대상만 수정된 파일(해시 불일치)이 있으면 **기본적으로 중단(exit 3)** 하여 대상 편집본을 덮어쓰지 않는다.
- 기존 대상 편집본을 유지하면서 신규 파일만 반영하고 충돌한 원본 사본을 따로 보존하려면 `./scripts/migrate-obsidian-vault.sh --execute --preserve-target`를 사용한다. 충돌 원본은 `${TARGET_ROOT}/import-conflicts/<timestamp>/{active,trash}/`에 `0700/0600` 권한으로 분리 저장된다.

- 초기 복제 결과: 활성 콘텐츠 43개(`imports/obsidian/`), 기존 휴지통 7개(`_trash/obsidian/`), hidden entry 0개, source·target checksum 일치 확인. source `/data/AppData/obsidian`은 무손실 유지.
- 2026-12-13 Mac mini(arm64) 합성 Vault 검증: 한글·공백 경로, 동명 노트, YAML, 링크, PNG, PDF, Canvas·Bases·Excalidraw 파일 8개 SHA-256 일치 확인.
- 2026-12-23 현재 원본 재검증에서 기존 이전본에 빠진 파일 2개를 확인했다. 별도 임시 경로에 다시 복제한 52개 파일은 체크섬이 일치했다. 활성 콘텐츠는 Markdown 44개와 Obsidian Bases(`.base`) 1개다. Markdown 파일명 1개에 Windows 금지 문자 `>`가 있으므로 다음 사본에서 이식 가능한 이름과 참조 링크를 함께 검토한다. `.base` 원본은 파일 사본에 보존되며, KnowledgeOS 동기화 스냅샷의 지원 범위는 Markdown과 지원 첨부 형식이다. Bases 문서의 일상 사용 여부와 전환 방법을 확인한 뒤 운영 Vault를 전환한다.
- 같은 날 합성 Vault와 SQLite 상태를 백엔드 종료 후 별도 디렉터리에 복구했다. 백엔드를 다시 실행한 뒤 Vault ID, Markdown·PDF의 엔티티 ID·리비전·해시·원본 바이트, reader 계정의 폴더 범위가 보존됨을 동기화 API로 확인했다.

### Phase 2: Content Review

#### Obsidian 대체 완료 기준

Mac에서 기존 Vault 사본을 열고 일상적인 노트 작업을 이어갈 수 있어야 한다.

| 작업 | 사본에서 확인할 결과 |
| --- | --- |
| 노트 작성과 저장 | 한글·공백 경로에서 생성, 편집, `⌘S` 저장과 재열람이 동작한다. YAML 속성과 본문의 링크 구문을 유지한다. 외부 수정과 충돌하면 최신 원본과 Mac 초안을 모두 보존하며 앱 재실행 후 초안을 복구한다. |
| 탐색과 연결 | 한글 검색으로 노트를 찾고, 상대 Markdown 링크와 `[[wikilink]]`에서 대상 노트·제목으로 이동한다. 동명 노트를 구분하고 백링크에서 참조한 노트로 이동한다. |
| 첨부파일 | 상대 링크와 `![[첨부]]`로 연결된 이미지·PDF를 열고 원본 바이트를 보존한다. |
| 파일 정리 | 폴더를 만들고 노트나 폴더를 이동·이름 변경한 뒤 기존 링크가 유효한지 확인한다. 휴지통으로 보낸 노트를 복원할 수 있다. |
| 전환과 복구 | 사본의 대표 문서를 Mac과 기존 Obsidian에서 각각 열고 저장 결과를 비교한다. Canvas·Bases·Excalidraw와 플러그인 의존 문서는 사용 여부를 확인하고 필요한 열람·편집 기능이 준비될 때 전환한다. Ubuntu 호스팅 사본의 HTTPS 연결과 원본 복귀 절차를 확인한다. |

참고: [Obsidian 내부 링크](https://obsidian.md/help/links) · [첨부 삽입](https://obsidian.md/help/embeds) · [속성](https://obsidian.md/help/properties) · [백링크](https://obsidian.md/help/plugins/backlinks)

### Phase 3: Write Freeze 및 Final Sync

1. Obsidian, Syncthing과 AI writer를 일시 중지한다(SilverBullet은 2026-08-15 퇴역 완료).
2. source Vault snapshot 생성 → `--dry-run`으로 실제 대상과의 차이·충돌 사전 확인 → 충돌이 없으면 `--execute` 및 `--verify`, 대상 수정본이 있으면 `--execute --preserve-target`로 두 버전의 SHA-256을 보존한 뒤 수동 병합 → application state archive 생성.
3. k3s 정식 배포 정의에서 검증한 Vault 저장소와 영속 상태를 연결한다. 운영 계정의 Vaultwarden·ExternalSecret 연결, 모니터링 등록, 중앙 DB와 파일의 일관된 백업 및 격리 복원을 확인한다. 합성 Vault 리허설 절차는 [k3s 가이드](../../deploy/k3s/README.md)를 따른다.

### Phase 4: Cutover Validation

- root Tree API와 nested Unicode path 조회, Markdown read/hash 확인
- create, update, move(링크 갱신), trash와 restore
- search rebuild와 결과 검증, external change notification과 conflict flow
- mobile deep link와 editor 동작

## Local-first 전환 추가 조건 (설계)

중앙/로컬 사본을 등록하기 전 [이식 가능한 경로 정책](../specs/vault-and-backup-policy.md#windowsmacos-동기화-경로-확장-설계)으로 원본의 case 충돌, Windows 예약명·파일 길이·Unicode 이름을 확인한다. 문제 파일의 hash·경로를 보존하고 사용자 확인 후 이식 가능한 이름과 링크로 반영한다. 운영 Vault 전환은 [로드맵 교차 검증 표](../product/roadmap.md#교차-검증-표) 통과 및 별도 승인 후 수행한다.

## Rollback 및 데이터 안전 규칙

- KnowledgeOS writer를 중지하고 전환 이후 작성 및 미동기화 작업을 먼저 보존한다. 원본 Vault와 기존 writer의 복귀를 확인한 뒤 Obsidian 및 관련 동기화를 재개한다.
- migration script는 source를 수정하거나 target 파일을 삭제하지 않는다(copy → checksum → cutover).
- archive에 인증 파일이 포함될 수 있으므로 권한을 `0700/0600`으로 제한한다.
