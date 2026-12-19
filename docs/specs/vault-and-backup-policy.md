# Vault · 경로 · 백업 정책

- 상태: Accepted (Local-first 확장 설계 포함)
- 갱신: 2026-12-19
- 관련 결정: [ADR-003](../architecture/decisions.md#adr-003-git은-version-history와-감사-로그로-사용한다) · [ADR-007](../architecture/decisions.md#adr-007-mvp는-단일-활성-vault를-사용한다)

---

## 경로 정책

KnowledgeOS API와 domain layer는 사용자 입력 경로를 OS 경로로 즉시 변환하지 않고, `/` 구분자를 사용하는 UTF-8 상대 경로로 검증해 `CanonicalPath` / `MarkdownPath` value object로 변환한다. 여기서 canonical은 `std::fs::canonicalize`가 아니라 filesystem 접근 전 하나의 허용된 lexical 표현만 유지한다는 뜻이다.

Axum은 wildcard route(`{*path}`)에서 URL을 한 번 percent-decode한 문자열을 domain parser에 전달하며, 애플리케이션은 다시 decode하지 않는다.

### 허용 규칙

- `knowledge/` 기준 상대 경로만 허용하며 separator는 `/`만 사용한다.
- Unicode·한글·ASCII 공백·`_`·`-`를 허용하며 Unicode normalization을 자동 변환하지 않고 입력 code point를 보존한다.
- `_trash`, `_attachments`, `_templates` 같은 underscore system directory를 허용한다.
- Markdown file API는 마지막 segment가 소문자 `.md`로 끝나야 한다.
- 전체 path는 UTF-8 기준 1,024 bytes 이하, 각 segment는 255 bytes 이하.

### 거부 규칙

위험한 입력을 조용히 정규화하지 않고 오류를 반환한다.

- 빈 path, 빈 segment(`//`), Unix 절대 경로(`/etc/passwd`), Windows 드라이브 경로(`C:/...`)
- `.` 또는 `..` segment, `\` Windows separator, `.`으로 시작하는 hidden segment
- NUL과 control character, decode 후에도 `%`가 남아 있는 경로
- 1,024 bytes 초과 전체 경로, 255 bytes 초과 segment, Markdown API의 비-`.md` 확장자

### Windows·macOS 동기화 경로 확장 (설계)

멀티 OS 동기화·import·snapshot 적용에서는 실제 경로 접근 전에 다음 이식성 규칙을 추가로 검증한다(기존 서버 canonical path에 아직 모두 구현된 상태는 아님).

- Windows 금지 문자 `< > : " | ? *`, 예약 장치명(`CON`, `PRN`, `AUX`, `NUL`, `COM1`~`COM9`, `LPT1`~`LPT9`, 확장자·superscript 포함), 끝의 공백/점, NTFS ADS 콜론 거부. [Microsoft 파일 이름 정책](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)
- 대상 OS·volume·Vault root의 경로 길이/인코딩 제약 확인.
- 동일 부모 아래 대소문자·Unicode normalization 동등성 충돌 검사: 원래 문자열을 보존하고 자동 병합·조용한 정규화 금지.
- 기존 Linux/Mac 파일 중 이식 불가능한 이름이나 충돌은 preflight 목록에 원문·경로와 함께 격리 표시하고 사용자 승인으로 이름을 변경한다.
- Windows junction·reparse point, OS별 ACL·원자 교체·case-only rename 및 첨부 캐시 파일명 이식성을 검증한다. 완료 조건은 [로드맵 교차 검증 표](../product/roadmap.md#교차-검증-표)를 따른다.

---

## Vault 경계 및 심볼릭링크 정책

프로세스 하나당 하나의 활성 Vault(`KNOWLEDGEOS_KNOWLEDGE_ROOT`)만 사용한다. 설정 변경은 프로세스 재시작 후 적용한다.

### 시작 계약

backend는 네트워크 소켓을 열기 전에 다음을 검증하며 실패 시 typed startup error로 종료한다.

- configured root 존재, regular directory 여부, canonicalize 가능, 디렉터리 열람 가능.
- 설정된 **root 자체는 symlink일 수 있으며** startup에서 한 번 canonicalize해 고정한다.
- **Vault 내부 descendant symlink는 대상이 Vault 내부이더라도 전부 거부한다.**

### 경로 해석 계약

- `resolve_existing`: 존재하는 file/directory의 모든 segment를 `symlink_metadata`로 검사해 follow 전에 symlink를 거부한다.
- `resolve_parent_for_create`: 생성 대상의 기존 parent chain과 target을 검사한다.
- 중간 segment는 실제 directory여야 하며 최종 canonical path는 활성 Vault root 내부여야 한다.
- 고위험 다중 사용자 환경에서 적대적 local process의 TOCTOU까지 방어해야 하면 Linux `openat2` 또는 capability handle을 별도 단계로 도입한다.

### Local-first 확장 (설계)

- 데스크톱은 독립형 로컬 Vault 또는 서버에 등록한 논리 Vault의 기기 사본을 연다. 같은 물리 root의 writer는 하나로 제한한다.
- 논리 동기화 `vault_id`와 로컬 보안 identity(`VaultIdentityStore`)를 명시적으로 연결해 잘못된 root와 타 계정 Vault의 결합을 거부한다. [식별자 계약](../architecture/data-and-sync.md#기기와-동기화-식별자)
- Secure Vault 복제는 [키 수명주기](key-lifecycle.md) 및 [Secure RAG](secure-rag.md)의 계약 검증 이후 사용한다.

---

## Git 버전 관리와 백업 정책

Git hosting service는 필수가 아니며, 로컬 커밋만으로는 동일 디스크 장애를 막지 못하므로 다음 세 계층을 분리한다.

1. **로컬 Vault Git snapshot**: 변경 추적, diff, rollback
2. **물리적으로 분리된 bare repository 복제**: 별도 disk, NAS 또는 원격 server
3. **선택적 encrypted offsite backup** (`restic` 등): 화재·도난·ransomware 대비

### Repository 경계

- **Application repository**: KnowledgeOS 코드·Docker·설계 문서. 사용자 Markdown 데이터를 포함하지 않는다.
- **Vault repository**: 사용자의 Markdown Vault와 `_trash/`. Application repository와 커밋 주기·권한·보존 정책을 분리한다.
- push 실패가 Markdown 저장 자체를 실패시켜서는 안 되며 재시도 가능한 운영 상태로 노출한다.
- Forgejo/Gitea는 브라우저 diff·다중 사용자 권한·PR/webhook 요구가 생길 때만 도입한다.

### 포함과 제외

- **포함**: lowercase `.md` 파일, 보존 대상 첨부파일, `_trash/`, Vault에 두기로 한 사용자 설정.
- **제외**: `.git/`, 임시 write 파일, lock 파일, `.knowledgeos/index.sqlite` 같은 재생성 가능한 인덱스·캐시, runtime log, **raw 인증 키 및 OS 자격증명**.

### Local-first 및 Object 복구 범위

기기 간 동기화는 백업의 대체가 아니다. 원본 파일과 영속 상태의 공통 복구 지점을 사용한다.

| 위치 | 보존 대상 |
| --- | --- |
| 중앙 서버 | Markdown·첨부·Object manifest·blob, PostgreSQL 권한·identity·확정 revision·receipt·변경 로그·tombstone, Vault 보안 상태 |
| 데스크톱 | 로컬 원본, SQLite 영속 identity·base/outbox/cursor·Object 카탈로그, journal·충돌 자료, 복구용 보안 metadata |
| Galaxy | 미게시 앱 내부 원본·첨부·동기화 작업 및 metadata |
| 웹 | 중앙 서버 미확정 IndexedDB 자료·초안의 내보내기/복구 수단 |

### 복구 검증 규칙

- 복원 전 writer를 중지하거나 일관된 snapshot을 사용한다.
- 정기적으로 별도 디렉터리에 복원해 원본 SHA-256, identity/revision, 권한, 미전송 작업을 확인하고 실제 파일 열기까지 검증한다.
- 서버 복원 이후 오래된 cursor와 pending 작업은 최신 상태를 대조한 뒤 전송한다. [Object 복구 계약](object-storage.md#공통-백업--복구-지점) · [Local-first 복구 계약](../architecture/data-and-sync.md#복구-계약)
