use eframe::egui::{self, Button, Id, Label, RichText, ScrollArea};

use crate::{
    api::{Kind, normalize_new_directory_path, normalize_new_note_path},
    workspace::{Job, name, parent},
};

use super::{
    Pending, Workspace, error_message,
    theme::{CONTROL, banner_frame, panel_frame, row, surfaces},
};

impl Workspace {
    pub(super) fn sidebar(&self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let pal = surfaces(ui.ctx());
        egui::Panel::left("folders")
            .exact_size(196.0)
            .frame(panel_frame(pal.sidebar, 12))
            .show(ui, |ui| {
                ui.label(RichText::new("폴더").size(11.5).strong().color(pal.muted));
                ui.add_space(8.0);
                ScrollArea::vertical()
                    .id_salt("folders-scroll")
                    .show(ui, |ui| {
                        let root_label = if self.root.is_empty() {
                            "작업공간"
                        } else {
                            name(&self.root)
                        };
                        if row(ui, root_label, self.at(&self.root), !busy) {
                            return Some((Job::Directory(self.root.clone()), Pending::Load));
                        }
                        for folder in &self.root_folders {
                            let selected = self.at(&folder.path)
                                || self
                                    .directory
                                    .path
                                    .strip_prefix(&folder.path)
                                    .is_some_and(|tail| tail.starts_with('/'));
                            if row(ui, &format!("›  {}", folder.name), selected, !busy) {
                                return Some((Job::Directory(folder.path.clone()), Pending::Load));
                            }
                        }
                        None
                    })
                    .inner
            })
            .inner
    }

    fn at(&self, path: &str) -> bool {
        self.search.is_none() && self.directory.path == path
    }

    pub(super) fn list(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        wide: bool,
        ime_composing: bool,
    ) -> Option<(Job, Pending)> {
        let pal = surfaces(ui.ctx());
        egui::Panel::left("documents")
            .resizable(true)
            .default_size(276.0)
            .size_range(218.0..=340.0)
            .frame(panel_frame(pal.list, 13))
            .show(ui, |ui| {
                if self.search.is_some() {
                    if ui
                        .add_enabled(!busy, Button::new("‹  폴더로 돌아가기"))
                        .clicked()
                    {
                        self.exit_search_to_folder();
                    }
                } else if self.directory.path != self.root
                    && let Some(parent) = parent(&self.directory.path)
                    && ui.add_enabled(!busy, Button::new("‹  상위 폴더")).clicked()
                {
                    return Some((Job::Directory(parent.into()), Pending::Load));
                }

                if self.search.is_none()
                    && let Some(prev) = &self.last_search
                {
                    let restore_label =
                        format!("↺ '{}' 검색 복원 ({}건)", prev.query, prev.results.len());
                    if ui
                        .add_enabled(
                            !busy,
                            Button::new(RichText::new(restore_label).size(12.0).color(pal.accent))
                                .min_size(egui::vec2(ui.available_width(), 26.0))
                                .truncate(),
                        )
                        .clicked()
                    {
                        self.restore_last_search();
                    }
                    ui.add_space(4.0);
                }

                let title = self.search.as_ref().map_or_else(
                    || {
                        if self.directory.path.is_empty() {
                            "작업공간"
                        } else {
                            name(&self.directory.path)
                        }
                    },
                    |_| "검색 결과",
                );
                ui.add(Label::new(RichText::new(title).size(18.0).strong()).truncate());
                if self.can_edit && self.search.is_none() {
                    let mut list_tool_action = None;
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                        ui.add_enabled_ui(!busy, |ui| {
                            if ui
                                .add(super::theme::primary(ui.ctx(), "+ 새 노트", w))
                                .on_hover_text(format!(
                                    "새 노트 ({})",
                                    crate::platform::shortcut_label("N")
                                ))
                                .clicked()
                            {
                                self.creating_note = !self.creating_note;
                                self.creating_folder = false;
                                self.showing_trash = false;
                                self.create_error = None;
                                self.focus_new_note = self.creating_note;
                            }
                            egui::containers::menu::MenuButton::from_button(
                                Button::new("폴더 ···").min_size(egui::vec2(w, CONTROL)),
                            )
                            .ui(ui, |ui| {
                                if ui.button("새 폴더 만들기").clicked() {
                                    self.creating_folder = true;
                                    self.creating_note = false;
                                    self.showing_trash = false;
                                    self.moving_folder = false;
                                    self.create_error = None;
                                    ui.close();
                                }
                                if !self.directory.path.is_empty()
                                    && self.directory.path != self.root
                                    && ui.button("현재 폴더 이동·이름 변경…").clicked()
                                {
                                    self.moving_folder = true;
                                    self.move_folder_target_path = self.directory.path.clone();
                                    self.creating_folder = false;
                                    self.creating_note = false;
                                    self.showing_trash = false;
                                    self.create_error = None;
                                    ui.close();
                                }
                                if ui
                                    .button(if self.showing_trash {
                                        "휴지통 닫기"
                                    } else {
                                        "휴지통 열기"
                                    })
                                    .clicked()
                                {
                                    self.showing_trash = !self.showing_trash;
                                    self.creating_note = false;
                                    self.creating_folder = false;
                                    self.moving_folder = false;
                                    if self.showing_trash {
                                        list_tool_action = Some((Job::ListTrash, Pending::Load));
                                    }
                                    ui.close();
                                }
                            });
                        });
                    });
                    if let Some(act) = list_tool_action {
                        return Some(act);
                    }
                }
                ui.separator();

                if self.creating_folder && self.can_edit && self.search.is_none() {
                    ui.add_space(6.0);
                    if let Some(act) = self.new_folder_form(ui, busy, ime_composing) {
                        return Some(act);
                    }
                }

                if self.moving_folder
                    && self.can_edit
                    && self.search.is_none()
                    && !self.directory.path.is_empty()
                    && self.directory.path != self.root
                {
                    ui.add_space(6.0);
                    if let Some(act) = self.move_folder_form(ui, busy, ime_composing) {
                        return Some(act);
                    }
                }

                if self.showing_trash && self.can_edit && self.search.is_none() {
                    ui.add_space(6.0);
                    if let Some(act) = self.trash_box(ui, busy) {
                        return Some(act);
                    }
                }

                if self.creating_note && self.can_edit && self.search.is_none() {
                    ui.add_space(8.0);
                    if let Some(create_action) = self.new_note_form(ui, busy, ime_composing) {
                        return Some(create_action);
                    }
                }

                if self.can_edit && !self.saved_draft_paths.is_empty() {
                    ui.add_space(8.0);
                    if let Some(draft_action) = self.saved_drafts_box(ui, busy) {
                        return Some(draft_action);
                    }
                }

                ui.add_space(10.0);
                let selected = self
                    .document
                    .as_ref()
                    .map(|session| session.document.path.as_str());
                ScrollArea::vertical()
                    .id_salt((
                        "docs-scroll",
                        &self.directory.path,
                        self.search.as_ref().map(|s| &s.query),
                    ))
                    .show(ui, |ui| {
                        if let Some(search) = &self.search {
                            ui.label(
                                RichText::new(format!(
                                    "{} · {}건",
                                    search.query,
                                    search.results.len()
                                ))
                                .color(pal.muted),
                            );
                            if search.results.is_empty() {
                                ui.label("일치하는 문서가 없습니다.");
                            }
                            for hit in &search.results {
                                if row(ui, &hit.title, selected == Some(hit.path.as_str()), !busy) {
                                    return Some((
                                        Job::Open {
                                            path: hit.path.clone(),
                                            anchor: None,
                                        },
                                        Pending::Load,
                                    ));
                                }
                                let caption = if hit.snippet.is_empty() {
                                    &hit.path
                                } else {
                                    &hit.snippet
                                };
                                ui.add(
                                    Label::new(RichText::new(caption).color(pal.muted).size(12.0))
                                        .truncate(),
                                );
                                ui.add_space(6.0);
                            }
                        } else {
                            let entries = self.directory.entries.iter().filter(|entry| {
                                !wide
                                    || self.directory.path != self.root
                                    || entry.kind == Kind::File
                            });
                            if entries.clone().next().is_none() {
                                ui.label("이 폴더에 문서가 없습니다.");
                            }
                            for entry in entries {
                                let is_folder = entry.kind == Kind::Directory;
                                let label = if is_folder {
                                    format!("›  {}", entry.name)
                                } else if self.has_draft_for(&entry.path) {
                                    format!("{} · 초안", entry.name)
                                } else {
                                    entry.name.clone()
                                };
                                if row(ui, &label, selected == Some(entry.path.as_str()), !busy) {
                                    let job = if is_folder {
                                        Job::Directory(entry.path.clone())
                                    } else {
                                        Job::Open {
                                            path: entry.path.clone(),
                                            anchor: None,
                                        }
                                    };
                                    return Some((job, Pending::Load));
                                }
                            }
                        }
                        None
                    })
                    .inner
            })
            .inner
    }

    fn new_folder_form(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        ime_composing: bool,
    ) -> Option<(Job, Pending)> {
        let mut folder_action = None;
        let pal = surfaces(ui.ctx());
        banner_frame(pal.banner, pal.border).show(ui, |ui| {
            ui.label(RichText::new("새 폴더").size(12.0).color(pal.muted));
            let resp = ui.add_enabled(
                !busy,
                super::theme::field(ui.ctx(), &mut self.new_folder_name)
                    .desired_width(ui.available_width())
                    .hint_text("폴더 이름"),
            );
            let enter = resp.lost_focus()
                && !ime_composing
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let submit = ui
                    .add_enabled(
                        !busy && !self.new_folder_name.trim().is_empty(),
                        Button::new("만들기"),
                    )
                    .clicked();
                if (submit || enter) && !busy && !self.new_folder_name.trim().is_empty() {
                    match normalize_new_directory_path(&self.directory.path, &self.new_folder_name)
                    {
                        Ok(path) => {
                            folder_action = Some((
                                Job::CreateDirectory {
                                    path,
                                    directory: self.directory.path.clone(),
                                },
                                Pending::Create,
                            ));
                        }
                        Err(err) => {
                            self.create_error =
                                Some(error_message(&err, true, Some(&Pending::Create)));
                        }
                    }
                }
                if ui.add_enabled(!busy, Button::new("취소")).clicked() {
                    self.creating_folder = false;
                    self.create_error = None;
                }
            });
        });
        folder_action
    }

    fn move_folder_form(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        ime_composing: bool,
    ) -> Option<(Job, Pending)> {
        let mut move_action = None;
        let pal = surfaces(ui.ctx());
        banner_frame(pal.banner, pal.border).show(ui, |ui| {
            ui.label(
                RichText::new("폴더 이동·이름 변경 (하위 링크 자동 갱신)")
                    .size(12.0)
                    .color(pal.muted),
            );
            let resp = ui.add_enabled(
                !busy,
                super::theme::field(ui.ctx(), &mut self.move_folder_target_path)
                    .desired_width(ui.available_width())
                    .hint_text("새 폴더 경로"),
            );
            let enter = resp.lost_focus()
                && !ime_composing
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let target = self.move_folder_target_path.trim().to_owned();
                let ready = !busy && !target.is_empty() && target != self.directory.path;
                if (ui.add_enabled(ready, Button::new("이동 실행")).clicked() || enter) && ready
                {
                    let from = self.directory.path.clone();
                    let next_dir = parent(&target).unwrap_or(&self.root).to_owned();
                    move_action = Some((
                        Job::Move {
                            from,
                            to: target,
                            directory: next_dir,
                        },
                        Pending::Load,
                    ));
                }
                if ui.add_enabled(!busy, Button::new("취소")).clicked() {
                    self.moving_folder = false;
                }
            });
        });
        move_action
    }

    fn trash_box(&self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut restore_action = None;
        let pal = surfaces(ui.ctx());
        banner_frame(pal.banner, pal.border).show(ui, |ui| {
            ui.label(
                RichText::new(format!("휴지통 · {}건", self.trash_entries.len()))
                    .size(12.0)
                    .color(pal.warning),
            );
            if self.trash_entries.is_empty() {
                ui.label(
                    RichText::new("휴지통이 비어 있습니다.")
                        .size(12.0)
                        .color(pal.muted),
                );
            }
            for entry in &self.trash_entries {
                ui.horizontal(|ui| {
                    ui.add(
                        Label::new(
                            RichText::new(&entry.original_path)
                                .size(12.0)
                                .color(pal.text),
                        )
                        .truncate(),
                    );
                    if ui.add_enabled(!busy, Button::new("복원")).clicked() {
                        restore_action = Some((
                            Job::RestoreTrash {
                                trashed_path: entry.trashed_path.clone(),
                                directory: self.directory.path.clone(),
                            },
                            Pending::Load,
                        ));
                    }
                });
            }
        });
        restore_action
    }

    fn new_note_form(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        ime_composing: bool,
    ) -> Option<(Job, Pending)> {
        let mut action = None;
        let pal = surfaces(ui.ctx());
        let input_id = Id::unique("new-note-name");
        banner_frame(pal.banner, pal.border).show(ui, |ui| {
            ui.label(
                RichText::new("새 Markdown 노트")
                    .size(12.0)
                    .color(pal.muted),
            );
            let response = ui.add_enabled(
                !busy,
                super::theme::field(ui.ctx(), &mut self.new_note_name)
                    .id(input_id)
                    .desired_width(ui.available_width())
                    .hint_text("이름 (예: 회의 메모)"),
            );
            if self.focus_new_note {
                self.focus_new_note = false;
                ui.memory_mut(|memory| memory.request_focus(input_id));
            }
            let enter = response.lost_focus()
                && !ime_composing
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let submit = ui
                    .add_enabled(
                        !busy && !self.new_note_name.trim().is_empty(),
                        Button::new("만들기"),
                    )
                    .clicked();
                if (submit || enter) && !busy {
                    match normalize_new_note_path(&self.directory.path, &self.new_note_name) {
                        Ok(path) => {
                            let title = name(&path).trim_end_matches(".md");
                            let content = format!("# {title}\n\n");
                            action = Some((
                                Job::Create {
                                    path,
                                    content,
                                    directory: self.directory.path.clone(),
                                },
                                Pending::Create,
                            ));
                        }
                        Err(error) => {
                            self.create_error =
                                Some(error_message(&error, true, Some(&Pending::Create)));
                        }
                    }
                }
                if ui.add_enabled(!busy, Button::new("취소")).clicked() {
                    self.creating_note = false;
                    self.create_error = None;
                }
            });
            if let Some(error) = &self.create_error {
                ui.colored_label(pal.error, RichText::new(error).size(12.0));
            }
        });
        action
    }

    fn saved_drafts_box(&self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut action = None;
        let pal = surfaces(ui.ctx());
        banner_frame(pal.banner, pal.border).show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "보관된 로컬 초안 · {}건",
                    self.saved_draft_paths.len()
                ))
                .size(12.0)
                .color(pal.warning),
            );
            for path in &self.saved_draft_paths {
                let selected = self
                    .document
                    .as_ref()
                    .is_some_and(|session| session.document.path == *path);
                if ui
                    .add_enabled(
                        !busy,
                        Button::selectable(selected, RichText::new(path).size(12.0))
                            .min_size(egui::vec2(ui.available_width(), 24.0))
                            .truncate(),
                    )
                    .on_hover_text(path)
                    .clicked()
                {
                    action = Some((
                        Job::Open {
                            path: path.clone(),
                            anchor: None,
                        },
                        Pending::Load,
                    ));
                }
            }
        });
        action
    }
}
