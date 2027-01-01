use eframe::egui::{self, Button, Layout, RichText};

use crate::workspace::Job;

use super::{
    Pending, Workspace,
    theme::{panel_frame, surfaces},
};

impl Workspace {
    pub(super) fn sync_panel(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut action = None;
        let open_doc = self.document.as_ref().map(|s| s.document.path.clone());
        let pal = surfaces(ui.ctx());
        egui::Panel::top("sync-panel")
            .frame(panel_frame(pal.banner, 14))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Portable Vault 양방향 동기화").strong());
                    if let Some(addr) = &self.sync_status.connected_address {
                        let seq = self.sync_status.last_seq.unwrap_or(0);
                        ui.label(
                            RichText::new(format!("연결됨: {addr} (cursor #{seq})"))
                                .size(12.0)
                                .color(pal.muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("닫기").clicked() {
                            self.showing_sync = false;
                        }
                    });
                });
                if let Some(summary) = &self.sync_status.last_summary {
                    ui.label(RichText::new(summary).size(12.0).color(pal.muted));
                }
                if let Some(err) = &self.sync_error {
                    ui.colored_label(pal.error, err);
                }
                ui.add_space(6.0);
                ui.add_enabled_ui(!busy, |ui| {
                    if self.sync_status.connected_address.is_none() || self.sync_status.auth_expired
                    {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("서버:");
                            ui.add(
                                super::theme::field(ui.ctx(), &mut self.sync_address)
                                    .desired_width(140.0),
                            );
                            ui.label("계정:");
                            ui.add(
                                super::theme::field(ui.ctx(), &mut self.sync_account)
                                    .desired_width(90.0),
                            );
                            ui.label("비밀번호 또는 로그인 키:");
                            ui.add(
                                super::theme::field(ui.ctx(), &mut self.sync_key)
                                    .password(true)
                                    .desired_width(130.0),
                            );
                            ui.label("기기:");
                            ui.add(
                                super::theme::field(ui.ctx(), &mut self.sync_device_name)
                                    .desired_width(120.0),
                            );
                            let ready = !self.sync_address.trim().is_empty()
                                && !self.sync_account.trim().is_empty()
                                && !self.sync_key.trim().is_empty();
                            if ui
                                .add_enabled(ready, Button::new("중앙 서버 연결 및 동기화"))
                                .clicked()
                            {
                                let key = std::mem::take(&mut self.sync_key);
                                action = Some((
                                    Job::ConnectSync {
                                        address: self.sync_address.trim().to_owned(),
                                        account: self.sync_account.trim().to_owned(),
                                        key,
                                        device_name: self.sync_device_name.trim().to_owned(),
                                        directory: self.directory.path.clone(),
                                        open_document: open_doc.clone(),
                                    },
                                    Pending::Sync,
                                ));
                            }
                        });
                    } else {
                        ui.horizontal(|ui| {
                            if ui.button("지금 동기화").clicked() {
                                action = Some((
                                    Job::RunSync {
                                        directory: self.directory.path.clone(),
                                        open_document: open_doc.clone(),
                                    },
                                    Pending::Sync,
                                ));
                            }
                        });
                    }
                    if !self.sync_status.conflicts.is_empty() {
                        ui.add_space(8.0);
                        ui.colored_label(
                            pal.warning,
                            format!(
                                "해결이 필요한 동기화 충돌 {}건 (원본과 로컬 편집 모두 보존됨)",
                                self.sync_status.conflicts.len()
                            ),
                        );
                        for conflict in self.sync_status.conflicts.clone() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&conflict.path).strong());
                                ui.label(
                                    RichText::new(format!("({})", conflict.reason))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                                if ui.button("로컬 유지 후 재전송").clicked() {
                                    action = Some((
                                        Job::ResolveSyncConflict {
                                            entity_id: conflict.entity_id.clone(),
                                            keep_local: true,
                                            directory: self.directory.path.clone(),
                                            open_document: open_doc.clone(),
                                        },
                                        Pending::Sync,
                                    ));
                                }
                                if ui.button("서버 버전 적용").clicked() {
                                    action = Some((
                                        Job::ResolveSyncConflict {
                                            entity_id: conflict.entity_id.clone(),
                                            keep_local: false,
                                            directory: self.directory.path.clone(),
                                            open_document: open_doc.clone(),
                                        },
                                        Pending::Sync,
                                    ));
                                }
                            });
                        }
                    }
                });
            });
        action
    }
}
