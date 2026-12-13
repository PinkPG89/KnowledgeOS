# GitHub 호스팅 후보

2026-12-08 GitHub 공개 저장소와 릴리스를 검토했다. SilverBullet 3.0.1의 격리 검증과 아래 비교는 참고 자료다. 제품 배포는 단일 KnowledgeOS 백엔드와 PostgreSQL을 사용한다. [호스팅 설계](hosting-redesign.md)

## Rust 서버 후보

| 후보 | 기술과 저장 구조 | KnowledgeOS에서 확인할 점 | 근거 |
| --- | --- | --- | --- |
| **SilverBullet 3.0.1** | Rust/Axum 서버, 디스크의 Markdown 원본, SHA-256 조건부 저장과 3방향 병합을 제공한다. | 합성 Vault의 동시 저장·권한·검색·복원이 통과했다. 이전에 퇴역한 2.9.0 기록을 보존한다. | [릴리스](https://github.com/silverbulletmd/silverbullet/releases/tag/3.0.1) · [격리 결과](hosting-redesign.md#silverbullet-301-격리-검증) · [2.9.0 퇴역 기록](silverbullet-decommission-plan.md) |
| **Librarium** | Rust·Actix Web·Tokio에 Vue를 사용한다. Markdown 원본을 디스크에 두고 `notify` 파일 감지, 충돌 백업, Tantivy 검색을 제공한다. | 동시 저장 검증에서 실패해 쓰기 서버 도입을 보류했다. | [README · `f230bc1`](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/README.md) · [격리 결과](hosting-redesign.md#호스팅-적합성-결과) |
| **RefMD** | Rust·Axum에 SQLx·PostgreSQL을 사용한다. Yjs 실시간 편집, Git 동기화, 사용자 권한을 제공하며 upstream은 beta로 표시한다. | 협업이 필요해질 때 Axum과 Yjs의 연결 방식을 참고한다. PostgreSQL 기반 협업 상태와 기존 Vault의 파일 원본 계약을 맞추려면 별도 검증이 필요하다. | [README](https://github.com/refmdio/refmd#readme) |

## 기능 비교용 Markdown 편집 서버

| 후보 | 원본과 제공 기능 | KnowledgeOS에서 확인할 점 | 근거 |
| --- | --- | --- | --- |
| **CollabMD** | 일반 폴더·Obsidian Vault·Git checkout의 파일을 사용한다. 브라우저 편집, Yjs 협업, 외부 파일 변경 반영, ripgrep 검색을 제공한다. | 기존 경로·첨부·frontmatter 보존과 양방향 변경 충돌을 먼저 검증한다. WebSocket과 인증도 확인한다. | [`v0.1.58` 릴리스](https://github.com/andes90/collabmd/releases/tag/v0.1.58) · [README](https://github.com/andes90/collabmd/blob/v0.1.58/README.md) |
| **Otter Wiki** | Markdown을 Git 저장소에 보관한다. 페이지 이력, 인증, 첨부, Docker 실행을 제공한다. | Wiki 페이지 경로 규칙과 Obsidian 링크·첨부 동작, 외부 Git 변경 반영을 확인한다. Git HTTP 기능은 upstream 문서상 실험적이다. | [`v2.28.0` README](https://github.com/redimp/otterwiki/blob/v2.28.0/README.md) · [릴리스](https://github.com/redimp/otterwiki/releases/tag/v2.28.0) |
| **WikiDocs** | DB 없이 Markdown 파일을 저장하며 Docker로 운영할 수 있다. | 기존 Vault를 dataset으로 넣고 다시 꺼낼 때 경로와 첨부를 얼마나 보존하는지 확인할 후순위 후보. | [`2.0.6` 릴리스](https://github.com/Zavy86/WikiDocs/releases/tag/2.0.6) · [README](https://github.com/Zavy86/WikiDocs#readme) |
| **Schist** | 폴더의 Markdown, 저장당 Git commit, wikilink, 전문 검색, passkey, 선택적 MCP를 제공한다. | 웹 로그인과 Git 이력 조합을 비교할 후순위 후보. 기존 Vault의 in-place 사용과 import/export 차이를 검증해야 한다. | [README](https://github.com/morrismorrison/schist#readme) |
| **Flatnotes** | 한 폴더의 Markdown과 재생성 가능한 검색 인덱스를 사용한다. 외부 파일 편집도 고려한다. | 기존 분석의 파일 저장·검색 기준군. 평면 폴더 모델은 중첩 Vault의 동작을 검증하기 어렵다. | [README](https://github.com/dullage/flatnotes#readme) · [기존 분석](reference-implementation-analysis.md#flatnotes-분석) |

## 다른 용도의 후보

| 역할 | 후보 | 검토 범위 |
| --- | --- | --- |
| Obsidian 다중 기기 동기화 | [PKV Sync](https://github.com/CyberKurry/pkv-sync#readme) | Vault별 bare Git 저장소와 충돌 복사본이 필요한 경우 비교한다. upstream은 서버가 내용을 읽을 수 있다고 명시하므로 Secure Vault 적용은 별도 판정이 필요하다. |
| 팀 편집·오프라인 동기화 | [Baalda 아키텍처](https://github.com/naveedharri/baalda/blob/main/docs/specs/00-architecture-overview.md) | 클라이언트의 Markdown·SQLite와 서버의 PostgreSQL·Yjs 상태를 관리하는 방식이다. 캡처 클라이언트와 서버의 재연결·복구 설계에 참고한다. |
| 선택한 Markdown 공개 | [Quartz](https://github.com/jackyzha0/quartz#readme) | 공개 승인된 Markdown으로 정적 사이트를 만든다. 링크, 검색 인덱스와 첨부까지 승인 범위에 있는지 패키지 단계에서 확인한다. |
| 앱 배포 관리 | [Coolify](https://github.com/coollabsio/coolify#readme) · [Dokploy](https://github.com/Dokploy/dokploy#readme) | 앱·컨테이너 배포 관리 후보다. Vault 저장 형식, 편집 충돌, 접근 정책은 서비스 설계에서 해결한다. |

## 배포 정의에서 확인한 차이

- **CollabMD** 기본 Compose는 인증 기본값이 `none`이고, 호스트 포트를 모든 인터페이스에 게시하는 형태다. 샘플은 PlantUML·Structurizr도 기동하며, CLI는 `cloudflared`가 있으면 Quick Tunnel을 시작할 수 있다. 자체 MCP는 Vault 조회와 편집을 지원하므로 실제 배포를 검토할 때 별도 접근 경계로 확인한다. [릴리스 Compose](https://github.com/andes90/collabmd/blob/v0.1.58/docker-compose.yml) · [릴리스 README](https://github.com/andes90/collabmd/blob/v0.1.58/README.md)
- **Otter Wiki**는 첫 등록 계정에 관리자 권한을 부여한다. PoC에서 초기 계정 등록과 접속 범위를 먼저 확인하고, Git 이력·첨부를 담는 저장소의 백업 범위를 확인한다. 공식 예제는 major 태그를 사용하므로 비교 시 태그와 이미지 digest를 고정한다. [릴리스 README](https://github.com/redimp/otterwiki/blob/v2.28.0/README.md)
- 조사한 Librarium commit, CollabMD와 Otter Wiki 릴리스의 LICENSE는 MIT이며, RefMD는 GPL-3.0을 명시한다. 코드 재사용 결정에는 대상 버전의 전이 의존성과 배포 조건을 추가로 확인한다. [Librarium LICENSE](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/LICENSE) · [RefMD License](https://github.com/refmdio/refmd#license) · [CollabMD LICENSE](https://github.com/andes90/collabmd/blob/v0.1.58/LICENSE) · [Otter Wiki LICENSE](https://github.com/redimp/otterwiki/blob/v2.28.0/LICENSE)

이 비교는 소스·공식 문서를 읽어 작성했다. 이미지 실행, Vault 왕복과 실기기 사용성 결과는 [미확인 항목](unknown.md)에서 관리한다.
