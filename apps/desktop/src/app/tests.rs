use std::fs;

use eframe::egui;

use super::{
    InspectorTab, MarkdownTool, Pending, SaveState, Workspace, anchor_matches, apply_markdown_tool,
    apply_wikilink_completion, build_inline_styled_job, collect_wikilink_candidates,
    detect_unclosed_wikilink, find_matches_char_ranges, highlight_markdown_editor_job,
    replace_all_matches, replace_single_match, session::ViewMode, summarize_live_markdown,
    theme::apply_theme_mode, toggle_task_line_in_draft,
};
use crate::{
    api::{
        AttachmentData, Backlink, Directory, Document, DocumentMetadata, Entry, Error, Heading,
        Kind, LinkKind, LinkStatus, LinkTargetKind, ResolvedLink,
    },
    drafts::{DraftStore, sha256_prefixed},
    workspace::{Job, Reply},
};

fn temp_draft_store(label: &str) -> (std::path::PathBuf, DraftStore) {
    let dir = std::env::temp_dir().join(format!(
        "knowledgeos-macos-app-test-{label}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    (dir.clone(), DraftStore::in_dir(dir))
}

#[test]
fn clean_draft_recovers_after_restart_and_preserves_yaml_and_links() {
    let (dir, store) = temp_draft_store("clean-recover");
    let origin = "http://127.0.0.1:3000";
    let account = "editor";
    let path = "team/notes/회의 메모.md";
    let original =
        "---\ntitle: 회의 메모\ntags: [mac]\n---\n\n[[연결 문서#제목]] [상대](./ref.md)\n";
    let hash = sha256_prefixed(original.as_bytes());
    let edited = format!("{original}\n추가된 문장\n");

    let mut workspace = Workspace::new(
        origin.into(),
        account.into(),
        true,
        Directory {
            path: "team/notes".into(),
            entries: Vec::new(),
        },
        false,
        Some(&store),
    );
    workspace.apply(
        Reply::Document {
            document: Document {
                path: path.into(),
                content: original.into(),
                hash: hash.clone(),
            },
            metadata: None,
            anchor: None,
        },
        Some(Pending::Load),
        Some(&store),
    );
    let session = workspace.document.as_mut().unwrap();
    session.draft = edited.clone();
    session.save_state = SaveState::Dirty;
    workspace.persist_active_draft(Some(&store));

    // Simulate app restart with a fresh Workspace reading from the same DraftStore.
    let mut restarted = Workspace::new(
        origin.into(),
        account.into(),
        true,
        Directory {
            path: "team/notes".into(),
            entries: Vec::new(),
        },
        false,
        Some(&store),
    );
    assert_eq!(restarted.saved_draft_paths, vec![path.to_owned()]);
    restarted.apply(
        Reply::Document {
            document: Document {
                path: path.into(),
                content: original.into(),
                hash,
            },
            metadata: None,
            anchor: None,
        },
        Some(Pending::Load),
        Some(&store),
    );
    let recovered = restarted.document.as_mut().unwrap();
    assert!(recovered.recovered_draft.is_some());
    assert!(!recovered.recovery_conflict);
    assert_eq!(recovered.draft, original);
    assert!(!recovered.can_save(true, false, false));

    recovered.resume_recovered_draft();
    assert!(recovered.recovered_draft.is_none());
    assert_eq!(recovered.draft, edited);
    assert_eq!(recovered.save_state, SaveState::Dirty);
    assert!(recovered.can_save(true, false, false));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn conflict_preserves_disk_draft_and_blocks_blind_overwrite_after_restart() {
    let (dir, store) = temp_draft_store("conflict-recover");
    let origin = "http://127.0.0.1:3000";
    let account = "editor";
    let path = "team/notes/충돌 문서.md";
    let original = "# 충돌 문서\n초기 내용\n";
    let original_hash = sha256_prefixed(original.as_bytes());
    let local_draft = "# 충돌 문서\nMac 초안 내용\n";
    let external_disk = "# 충돌 문서\n외부에서 먼저 수정됨\n";
    let external_hash = sha256_prefixed(external_disk.as_bytes());

    let mut workspace = Workspace::new(
        origin.into(),
        account.into(),
        true,
        Directory {
            path: "team/notes".into(),
            entries: Vec::new(),
        },
        false,
        Some(&store),
    );
    workspace.apply(
        Reply::Document {
            document: Document {
                path: path.into(),
                content: original.into(),
                hash: original_hash.clone(),
            },
            metadata: None,
            anchor: None,
        },
        Some(Pending::Load),
        Some(&store),
    );
    workspace.document.as_mut().unwrap().draft = local_draft.into();
    workspace.apply_save_error(
        path,
        &Error::Conflict {
            current_hash: Some(external_hash.clone()),
        },
        "conflict".into(),
        Some(&store),
    );
    let active = workspace.document.as_ref().unwrap();
    assert_eq!(active.save_state, SaveState::Conflict);
    assert!(!active.can_save(true, false, false));
    assert_eq!(active.draft, local_draft);

    // Restart and reopen the externally modified file from server.
    let mut restarted = Workspace::new(
        origin.into(),
        account.into(),
        true,
        Directory {
            path: "team/notes".into(),
            entries: Vec::new(),
        },
        false,
        Some(&store),
    );
    restarted.apply(
        Reply::Document {
            document: Document {
                path: path.into(),
                content: external_disk.into(),
                hash: external_hash,
            },
            metadata: None,
            anchor: None,
        },
        Some(Pending::Load),
        Some(&store),
    );
    let recovered = restarted.document.as_mut().unwrap();
    assert!(recovered.recovered_draft.is_some());
    assert!(recovered.recovery_conflict);
    assert_eq!(recovered.document.content, external_disk);
    assert_eq!(recovered.draft, external_disk);

    recovered.resume_recovered_draft();
    assert_eq!(recovered.draft, local_draft);
    assert_eq!(recovered.draft_base_hash, original_hash);
    assert_eq!(recovered.save_state, SaveState::Conflict);
    assert!(!recovered.can_save(true, false, false));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ui_shortcuts_and_layouts_work_at_wide_and_narrow_sizes() {
    let (dir, store) = temp_draft_store("ui-shortcuts");
    let ctx = egui::Context::default();
    apply_theme_mode(&ctx, crate::ThemeMode::Dark);
    let original = "---\ntitle: 테스트\n---\n\n[[링크]]\n";
    let hash = sha256_prefixed(original.as_bytes());

    let mut workspace = Workspace::new(
        "http://127.0.0.1:3000".into(),
        "editor".into(),
        true,
        Directory {
            path: "team/notes".into(),
            entries: vec![Entry {
                kind: Kind::File,
                path: "team/notes/테스트.md".into(),
                name: "테스트.md".into(),
            }],
        },
        false,
        Some(&store),
    );
    workspace.apply(
        Reply::Document {
            document: Document {
                path: "team/notes/테스트.md".into(),
                content: original.into(),
                hash: hash.clone(),
            },
            metadata: None,
            anchor: None,
        },
        Some(Pending::Load),
        Some(&store),
    );

    let edited = format!("{original}\n수정본\n");
    workspace.set_active_draft_for_test(edited.clone());

    // Render wide (1160x740) and press Cmd+S -> dispatches Job::Save with base_hash.
    let mut save_action = None;
    let wide_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1160.0, 740.0),
        )),
        events: vec![egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
        ..Default::default()
    };
    let mut output = ctx.run_ui(wide_input, |ui| {
        save_action = workspace.show(ui, false, false, None, Some(&store), None);
    });
    output.textures_delta.clear();
    match save_action {
        Some((
            Job::Save {
                path,
                content,
                base_hash,
            },
            Pending::Save { .. },
        )) => {
            assert_eq!(path, "team/notes/테스트.md");
            assert_eq!(content, edited);
            assert_eq!(base_hash, hash);
        }
        _ => panic!("expected Cmd+S to dispatch Job::Save"),
    }

    // Render narrow (700x520) and press Cmd+N -> opens new note form.
    let narrow_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(700.0, 520.0),
        )),
        events: vec![egui::Event::Key {
            key: egui::Key::N,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
        ..Default::default()
    };
    let mut output = ctx.run_ui(narrow_input, |ui| {
        let _ = workspace.show(ui, false, false, None, Some(&store), None);
    });
    output.textures_delta.clear();
    assert!(workspace.creating_note);

    // Reader cannot save via Cmd+S or open create form via Cmd+N.
    workspace.can_edit = false;
    workspace.creating_note = false;
    let mut reader_action = None;
    let reader_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1160.0, 740.0),
        )),
        events: vec![
            egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            egui::Event::Key {
                key: egui::Key::N,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
        ],
        ..Default::default()
    };
    let mut output = ctx.run_ui(reader_input, |ui| {
        reader_action = workspace.show(ui, false, false, None, Some(&store), None);
    });
    output.textures_delta.clear();
    assert!(reader_action.is_none());
    assert!(!workspace.creating_note);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn link_navigation_disambiguation_anchors_and_attachments_flow() {
    let ctx = egui::Context::default();
    apply_theme_mode(&ctx, crate::ThemeMode::Dark);
    let content = "# 회의 메모\n\n## 핵심 안건\n\n- [[공통 노트#상세]]\n- [[#핵심 안건]]\n- ![[설계 도표.png]]\n";
    let metadata = DocumentMetadata {
        path: "team/notes/회의 메모.md".into(),
        title: "회의 메모".into(),
        tags: vec![],
        headings: vec![
            Heading {
                level: 1,
                text: "회의 메모".into(),
                anchor: "회의 메모".into(),
                line: 1,
            },
            Heading {
                level: 2,
                text: "핵심 안건".into(),
                anchor: "핵심 안건".into(),
                line: 3,
            },
        ],
        links: vec![
            ResolvedLink {
                kind: LinkKind::Wiki,
                raw: "[[공통 노트#상세]]".into(),
                target: "공통 노트".into(),
                anchor: Some("상세".into()),
                label: "공통 노트#상세".into(),
                target_kind: LinkTargetKind::Note,
                status: LinkStatus::Ambiguous,
                candidates: vec![
                    "team/notes/a/공통 노트.md".into(),
                    "team/notes/b/공통 노트.md".into(),
                ],
            },
            ResolvedLink {
                kind: LinkKind::Wiki,
                raw: "[[#핵심 안건]]".into(),
                target: String::new(),
                anchor: Some("핵심 안건".into()),
                label: "#핵심 안건".into(),
                target_kind: LinkTargetKind::Note,
                status: LinkStatus::Resolved,
                candidates: vec!["team/notes/회의 메모.md".into()],
            },
            ResolvedLink {
                kind: LinkKind::WikiEmbed,
                raw: "![[설계 도표.png]]".into(),
                target: "설계 도표.png".into(),
                anchor: None,
                label: "설계 도표.png".into(),
                target_kind: LinkTargetKind::Attachment,
                status: LinkStatus::Resolved,
                candidates: vec!["team/notes/_attachments/설계 도표.png".into()],
            },
        ],
        backlinks: vec![Backlink {
            path: "team/notes/a/공통 노트.md".into(),
            title: "공통 노트 A".into(),
            raw: "[[회의 메모#핵심 안건]]".into(),
            anchor: Some("핵심 안건".into()),
            ambiguous: false,
        }],
    };

    let mut workspace = Workspace::new(
        "http://127.0.0.1:3000".into(),
        "reader".into(),
        false,
        Directory {
            path: "team/notes".into(),
            entries: vec![],
        },
        false,
        None,
    );
    workspace.apply(
        Reply::Document {
            document: Document {
                path: "team/notes/회의 메모.md".into(),
                content: content.into(),
                hash: sha256_prefixed(content.as_bytes()),
            },
            metadata: Some(metadata),
            anchor: None,
        },
        Some(Pending::Load),
        None,
    );

    // Same-document heading anchor updates active_anchor without a network job.
    assert!(
        workspace
            .activate_link_raw_for_test("[[#핵심 안건]]")
            .is_none()
    );
    assert_eq!(workspace.active_anchor_for_test(), Some("핵심 안건"));
    assert!(anchor_matches("핵심 안건", "핵심-안건"));

    // Ambiguous wikilink opens disambiguation banner instead of guessing.
    assert!(
        workspace
            .activate_link_raw_for_test("[[공통 노트#상세]]")
            .is_none()
    );
    let disambiguation = workspace.disambiguation_for_test().expect("disambiguation");
    assert_eq!(disambiguation.candidates.len(), 2);
    assert_eq!(disambiguation.anchor.as_deref(), Some("상세"));

    // Choosing candidate #1 dispatches Job::Open with the exact path and heading anchor.
    match workspace.choose_disambiguation_for_test(1) {
        Some((
            Job::Open {
                path,
                anchor: Some(anchor),
            },
            Pending::Load,
        )) => {
            assert_eq!(path, "team/notes/b/공통 노트.md");
            assert_eq!(anchor, "상세");
        }
        _ => panic!("expected Job::Open for chosen disambiguation candidate"),
    }
    assert!(workspace.disambiguation_for_test().is_none());

    // Attachment embed dispatches Job::OpenAttachment and loads PNG preview with exact bytes.
    match workspace.activate_link_raw_for_test("![[설계 도표.png]]") {
        Some((Job::OpenAttachment { path, .. }, Pending::Load)) => {
            assert_eq!(path, "team/notes/_attachments/설계 도표.png");
        }
        _ => panic!("expected Job::OpenAttachment"),
    }
    let mut png_bytes = Vec::new();
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([180, 229, 207, 255]));
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let png_hash = sha256_prefixed(&png_bytes);
    workspace.apply_attachment(
        AttachmentData {
            path: "team/notes/_attachments/설계 도표.png".into(),
            content_type: "image/png".into(),
            sha256: png_hash.clone(),
            bytes: png_bytes.clone(),
        },
        false,
        Some(&ctx),
        None,
    );
    let active_attachment = workspace.active_attachment_for_test().expect("attachment");
    assert_eq!(active_attachment.bytes, png_bytes);
    assert_eq!(active_attachment.sha256, png_hash);

    // Render wide layout with active anchor, attachment preview, links, and backlinks.
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1160.0, 740.0),
            )),
            ..Default::default()
        },
        |ui| {
            let _ = workspace.show(ui, false, false, None, None, None);
        },
    );
    output.textures_delta.clear();
}

#[test]
fn reader_groups_properties_and_avoids_a_repeated_note_title() {
    use super::markdown_view::reader_parts;
    let source = "---\r\ntitle: 회의\r\n---\r\n\r\n# 회의\r\n본문";
    assert_eq!(reader_parts(source, "회의"), (Some("title: 회의"), "본문"));
    assert_eq!(
        reader_parts("# 제목\n다른 글", "파일"),
        (None, "# 제목\n다른 글")
    );
    for text in [
        "---\ntitle: 열린 속성\n본문",
        "---\n일반 문장\n---\n본문",
        "",
    ] {
        assert_eq!(reader_parts(text, "파일"), (None, text));
    }
}

#[test]
fn editor_syntax_highlighter_preserves_every_byte_and_assigns_keyword_colors() {
    let source = concat!(
        "---\r\n",
        "title: 한글 문서\r\n",
        "tags: [rust, 설계]\r\n",
        "---\r\n",
        "# 큰 제목 **강조** `코드`\n",
        "\n",
        "- [ ] TODO 항목 점검 #백엔드\n",
        "- [x] 완료된 항목 ==하이라이트== ~~취소선~~\n",
        "> [!WARNING] 주의 사항\n",
        "> [[내부 노트#섹션]] 및 [외부](https://example.com)\n",
        "\n",
        "```rust\n",
        "pub async fn load_note<'a>(path: &'a str) -> Result<usize, Error> {\n",
        "    // 한글 주석\n",
        "    let limit = 42;\n",
        "    println!(\"ok: {path}\");\n",
        "    Ok(limit)\n",
        "}\n",
        "```\n",
    );

    for mode in [crate::ThemeMode::Dark, crate::ThemeMode::Light] {
        let pal = super::theme::palette(mode);
        let job = highlight_markdown_editor_job(source, 640.0, pal);
        // Critical invariant: byte-exact match so cursor and Korean IME offsets never drift!
        assert_eq!(job.text, source);
        let distinct_colors: std::collections::HashSet<_> =
            job.sections.iter().map(|s| s.format.color).collect();
        assert!(
            distinct_colors.len() >= 7,
            "expected rich distinct keyword/syntax colors for {mode:?}, got {}",
            distinct_colors.len()
        );
        // Ensure foreground colors stay visually distinct from editor surface in both themes.
        assert!(job.sections.iter().all(|s| s.format.color != pal.editor));
    }
}

#[test]
fn inline_markdown_renderer_strips_raw_syntax_markers_and_styles_spans() {
    let raw = "일반 **굵은 한글** *기울임* ~~취소~~ ==강조== `cargo test` foo_bar_baz";
    for mode in [crate::ThemeMode::Dark, crate::ThemeMode::Light] {
        let pal = super::theme::palette(mode);
        let job = build_inline_styled_job(raw, 16.0, pal.text, false, 600.0, pal);
        assert!(!job.text.contains("**"));
        assert!(!job.text.contains("~~"));
        assert!(!job.text.contains("=="));
        assert!(!job.text.contains('`'));
        assert!(job.text.contains("굵은 한글"));
        assert!(job.text.contains("기울임"));
        assert!(job.text.contains("cargo test"));
        // Mid-word snake_case underscores must remain intact!
        assert!(job.text.contains("foo_bar_baz"));
        assert!(job.sections.iter().all(|s| s.format.color != pal.canvas));
    }
}

#[test]
fn markdown_toolbar_tools_and_task_toggle_handle_korean_multibyte_ranges() {
    let mut draft = "첫 줄 한글 텍스트\n두 번째 줄".to_owned();
    // Select "한글" (char indices 4..6) and toggle Bold on, then off.
    let sel = apply_markdown_tool(&mut draft, (4, 6), MarkdownTool::Bold);
    assert_eq!(draft, "첫 줄 **한글** 텍스트\n두 번째 줄");
    assert_eq!(sel, (6, 8));

    let sel_unwrapped = apply_markdown_tool(&mut draft, sel, MarkdownTool::Bold);
    assert_eq!(draft, "첫 줄 한글 텍스트\n두 번째 줄");
    assert_eq!(sel_unwrapped, (4, 6));

    // Toggle H2 heading on line 0, then upgrade to H1, then toggle H1 off.
    apply_markdown_tool(&mut draft, (2, 2), MarkdownTool::Heading2);
    assert!(draft.starts_with("## 첫 줄 한글 텍스트\n"));
    apply_markdown_tool(&mut draft, (2, 2), MarkdownTool::Heading1);
    assert!(draft.starts_with("# 첫 줄 한글 텍스트\n"));
    apply_markdown_tool(&mut draft, (2, 2), MarkdownTool::Heading1);
    assert!(draft.starts_with("첫 줄 한글 텍스트\n"));

    // Convert second line to a task item and toggle checkbox state in place.
    let end_char = draft.chars().count();
    apply_markdown_tool(&mut draft, (end_char, end_char), MarkdownTool::TaskList);
    assert!(draft.ends_with("\n- [ ] 두 번째 줄"));
    assert!(toggle_task_line_in_draft(&mut draft, 1));
    assert!(draft.ends_with("\n- [x] 두 번째 줄"));
    assert!(toggle_task_line_in_draft(&mut draft, 1));
    assert!(draft.ends_with("\n- [ ] 두 번째 줄"));

    let summary = summarize_live_markdown(
        "---\ntags: [설계]\n---\n# 개요\n- [x] 완료 #태그A\n- [ ] 대기\n",
        &[],
    );
    assert_eq!(summary.headings.len(), 1);
    assert_eq!(summary.tags, vec!["설계".to_owned(), "태그A".to_owned()]);
    assert_eq!((summary.tasks_done, summary.tasks_total), (1, 2));
}

#[test]
fn split_mode_toolbar_and_inspector_render_at_wide_and_minimum_windows() {
    let ctx = egui::Context::default();
    apply_theme_mode(&ctx, crate::ThemeMode::Dark);
    let content = concat!(
        "---\ntitle: 렌더링 점검\ntags: [ui, markdown]\n---\n\n",
        "# 렌더링 점검\n\n",
        "> [!NOTE] 콜아웃 제목\n> **굵게**, *기울임*, ==형광펜==, `인라인 코드` #데스크톱\n\n",
        "- [x] 첫 할 일\n- [ ] 둘째 할 일\n\n",
        "| 열 A | 열 B |\n| --- | ---: |\n| 값 1 | 100 |\n\n",
        "```rust\nfn main() { let x = 1; }\n```\n",
    );

    let mut workspace = Workspace::new(
        "http://127.0.0.1:3000".into(),
        "editor".into(),
        true,
        Directory {
            path: String::new(),
            entries: vec![],
        },
        true,
        None,
    );
    workspace.apply(
        Reply::Document {
            document: Document {
                path: "렌더링 점검.md".into(),
                content: content.into(),
                hash: sha256_prefixed(content.as_bytes()),
            },
            metadata: None,
            anchor: None,
        },
        Some(Pending::Load),
        None,
    );

    for mode in [ViewMode::Read, ViewMode::Edit, ViewMode::Split] {
        workspace.document.as_mut().unwrap().mode = mode;
        for tab in [
            None,
            Some(InspectorTab::Outline),
            Some(InspectorTab::AiDraft),
            Some(InspectorTab::Objects),
        ] {
            workspace.inspector_tab = tab;
            workspace.find_replace.open = true;
            workspace.find_replace.query = "할 일".into();
            for size in [egui::vec2(1160.0, 740.0), egui::vec2(700.0, 520.0)] {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ui| {
                        let _ = workspace.show(ui, false, false, None, None, None);
                    },
                );
                output.textures_delta.clear();
            }
        }
    }
}

#[test]
fn in_document_find_replace_and_wikilink_autocomplete_handle_korean_and_case() {
    let mut draft =
        "# 설계 개요\n\nKnowledgeOS 로컬 Vault와 knowledgeos 동기화\n참고: [[작".to_owned();
    let hits = find_matches_char_ranges(&draft, "KNOWLEDGEOS");
    assert_eq!(hits.len(), 2);

    let replaced_sel = replace_single_match(&mut draft, "knowledgeos", "KnowledgeOS 코어", 1);
    assert!(replaced_sel.is_some());
    assert!(draft.contains("KnowledgeOS 로컬 Vault와 KnowledgeOS 코어 동기화"));

    let total = replace_all_matches(&mut draft, "KnowledgeOS", "KOS");
    assert_eq!(total, 2);
    assert!(draft.contains("KOS 로컬 Vault와 KOS 코어 동기화"));

    let caret = draft.chars().count();
    let (open_idx, end_idx, query) = detect_unclosed_wikilink(&draft, caret).expect("unclosed [[");
    assert_eq!(query, "작");

    let entries = vec![
        Entry {
            kind: Kind::File,
            path: "작업 메모.md".into(),
            name: "작업 메모.md".into(),
        },
        Entry {
            kind: Kind::File,
            path: "설계 개요.md".into(),
            name: "설계 개요.md".into(),
        },
    ];
    let cands = collect_wikilink_candidates("설계 개요.md", &draft, query, &entries, &[], None);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].insert_target, "작업 메모");

    let new_caret =
        apply_wikilink_completion(&mut draft, open_idx, end_idx, &cands[0].insert_target);
    assert!(draft.ends_with("참고: [[작업 메모]]"));
    assert_eq!(new_caret, draft.chars().count());
}

#[test]
fn search_state_restores_after_folder_return_and_keeps_active_document() {
    let mut workspace = Workspace::new(
        "http://127.0.0.1:3000".into(),
        "editor".into(),
        true,
        Directory {
            path: "team/notes".into(),
            entries: vec![Entry {
                kind: Kind::File,
                path: "team/notes/동기화.md".into(),
                name: "동기화.md".into(),
            }],
        },
        false,
        None,
    );
    workspace.apply(
        Reply::Search(vec![crate::api::Match {
            path: "team/notes/동기화.md".into(),
            title: "동기화".into(),
            snippet: "오프라인 동기화 검증".into(),
        }]),
        Some(Pending::Search("동기화".into())),
        None,
    );
    workspace.apply(
        Reply::Document {
            document: Document {
                path: "team/notes/동기화.md".into(),
                content: "# 동기화\n본문\n".into(),
                hash: sha256_prefixed(
                    b"# \xeb\x8f\x99\xea\xb8\xb0\xed\x99\x94\n\xeb\xb3\xb8\xeb\xac\xb8\n",
                ),
            },
            metadata: None,
            anchor: None,
        },
        Some(Pending::Load),
        None,
    );
    assert!(workspace.search.is_some());
    assert_eq!(
        workspace
            .document
            .as_ref()
            .map(|d| d.document.path.as_str()),
        Some("team/notes/동기화.md")
    );

    workspace.exit_search_to_folder();
    assert!(workspace.search.is_none());
    assert!(workspace.last_search.is_some());
    assert_eq!(
        workspace
            .document
            .as_ref()
            .map(|d| d.document.path.as_str()),
        Some("team/notes/동기화.md")
    );

    workspace.restore_last_search();
    assert_eq!(
        workspace.search.as_ref().map(|s| s.query.as_str()),
        Some("동기화")
    );
    assert_eq!(workspace.query, "동기화");
    assert!(workspace.last_search.is_none());

    workspace.clear_search();
    assert!(workspace.query.is_empty());
    assert!(workspace.search.is_none());
    assert!(workspace.last_search.is_none());
}

#[test]
fn desktop_workspace_renders_cleanly_at_default_and_compact_sizes() {
    let ctx = egui::Context::default();
    apply_theme_mode(&ctx, crate::ThemeMode::Dark);
    let mut workspace = Workspace::new(
        "http://127.0.0.1:3000".into(),
        "editor".into(),
        true,
        Directory {
            path: "team/notes".into(),
            entries: vec![Entry {
                kind: Kind::File,
                path: "team/notes/시안.md".into(),
                name: "시안.md".into(),
            }],
        },
        true,
        None,
    );
    workspace.apply(
        Reply::Document {
            document: Document {
                path: "team/notes/시안.md".into(),
                content: "# 시안\n\n> [!NOTE] 확인\n> 작은 창 테스트\n".into(),
                hash: sha256_prefixed(b"test"),
            },
            metadata: None,
            anchor: None,
        },
        Some(Pending::Load),
        None,
    );
    for theme_mode in [crate::ThemeMode::Dark, crate::ThemeMode::Light] {
        super::theme::apply_theme_mode(&ctx, theme_mode);
        for (w, h, mode) in [
            (1160.0, 740.0, ViewMode::Read),
            (1160.0, 740.0, ViewMode::Split),
            (700.0, 520.0, ViewMode::Edit),
            (700.0, 520.0, ViewMode::Split),
        ] {
            workspace.document.as_mut().unwrap().mode = mode;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(w, h),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let _ = workspace.show(ui, false, false, None, None, None);
                },
            );
            output.textures_delta.clear();
        }
    }
}

#[test]
fn escape_prioritizes_find_bar_and_works_in_readonly_while_ime_blocks_shortcuts() {
    let ctx = egui::Context::default();
    apply_theme_mode(&ctx, crate::ThemeMode::Dark);
    let mut workspace = Workspace::new(
        "http://127.0.0.1:3000".into(),
        "editor".into(),
        true,
        Directory {
            path: "team".into(),
            entries: vec![],
        },
        true,
        None,
    );
    workspace.apply(
        Reply::Search(vec![crate::api::Match {
            path: "team/a.md".into(),
            title: "a".into(),
            snippet: "snippet".into(),
        }]),
        Some(Pending::Search("검색".into())),
        None,
    );
    workspace.find_replace.open = true;

    let press = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };

    // 1. Esc closes find_replace first without closing active search results.
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1160.0, 740.0),
            )),
            events: vec![press(egui::Key::Escape, egui::Modifiers::NONE)],
            ..Default::default()
        },
        |ui| {
            let _ = workspace.show(ui, false, false, None, None, None);
        },
    );
    out.textures_delta.clear();
    assert!(!workspace.find_replace.open);
    assert!(workspace.search.is_some());

    // 2. Read-only mode still allows Esc to exit search cleanly (stashing last_search).
    workspace.can_edit = false;
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1160.0, 740.0),
            )),
            events: vec![press(egui::Key::Escape, egui::Modifiers::NONE)],
            ..Default::default()
        },
        |ui| {
            let _ = workspace.show(ui, false, false, None, None, None);
        },
    );
    out.textures_delta.clear();
    assert!(workspace.search.is_none());
    assert!(workspace.last_search.is_some());

    // 3. Cmd+N is blocked while Korean IME composition is active.
    workspace.can_edit = true;
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1160.0, 740.0),
            )),
            events: vec![press(egui::Key::N, egui::Modifiers::COMMAND)],
            ..Default::default()
        },
        |ui| {
            let _ = workspace.show(ui, false, true, None, None, None);
        },
    );
    out.textures_delta.clear();
    assert!(!workspace.creating_note);
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn vault_picker_button_requests_a_dialog_without_opening_the_vault() {
    let ctx = egui::Context::default();
    let mut app =
        super::App::new(&ctx, crate::LaunchOption::Picker, crate::ThemeMode::Dark).unwrap();
    app.vault_path = "한글 Vault".into();
    let mut frame = |events| {
        let mut browse = false;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700.0, 520.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                browse = app.login(ui);
            },
        );
        output.textures_delta.clear();
        (browse, output)
    };
    let (requested, output) = frame(vec![]);
    assert!(!requested);
    let pos = output
        .shapes
        .iter()
        .find_map(|item| match &item.shape {
            egui::Shape::Text(text) if text.galley.text() == "폴더 선택…" => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            _ => None,
        })
        .expect("visible folder picker");
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![egui::Event::PointerMoved(pos), click(true)]);
    assert!(frame(vec![click(false)]).0);
    assert_eq!(app.vault_path, "한글 Vault");
    assert!(app.pending.is_none());
}
