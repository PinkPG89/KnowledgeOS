use std::path::PathBuf;

use eframe::egui::{self, Layout, RichText};

use crate::{
    api::AttachmentData,
    attachments::{AttachmentCache, decode_png_rgba, open_with_system_viewer},
};

use super::{
    Workspace,
    theme::{banner_frame, surfaces},
};

pub(super) struct AttachmentPreview {
    pub(super) data: AttachmentData,
    pub(super) texture: Option<egui::TextureHandle>,
    pub(super) saved_path: Option<PathBuf>,
    pub(super) notice: Option<String>,
    pub(super) error: Option<String>,
}

pub(super) struct AttachmentViewerAction {
    pub(super) close: bool,
    pub(super) open_external: bool,
}

impl Workspace {
    pub(crate) fn apply_attachment(
        &mut self,
        attachment: AttachmentData,
        launch_external: bool,
        ctx: Option<&egui::Context>,
        cache: Option<&AttachmentCache>,
    ) {
        self.disambiguation = None;
        self.link_notice = None;
        let texture = if attachment.content_type == "image/png" {
            ctx.and_then(|ctx| {
                let (size, rgba) = decode_png_rgba(&attachment.bytes)?;
                let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                Some(ctx.load_texture(
                    format!("attachment:{}:{}", attachment.path, attachment.sha256),
                    image,
                    egui::TextureOptions::LINEAR,
                ))
            })
        } else {
            None
        };
        let mut preview = AttachmentPreview {
            data: attachment,
            texture,
            saved_path: None,
            notice: None,
            error: None,
        };
        if launch_external {
            self.open_attachment_externally(&mut preview, cache);
        }
        self.active_attachment = Some(preview);
    }

    pub(super) fn open_attachment_externally(
        &self,
        preview: &mut AttachmentPreview,
        cache: Option<&AttachmentCache>,
    ) {
        let Some(store) = cache else {
            preview.error = Some("첨부 임시 저장 경로를 찾을 수 없습니다.".into());
            return;
        };
        match store.materialize(&self.origin, &self.account, &preview.data) {
            Ok(path) => {
                preview.saved_path = Some(path.clone());
                match open_with_system_viewer(&path) {
                    Ok(()) => {
                        preview.notice = Some(format!(
                            "시스템 뷰어로 열었습니다. 원본 바이트를 그대로 보존했습니다: {}",
                            path.display()
                        ));
                        preview.error = None;
                    }
                    Err(_) => {
                        preview.error = Some(format!(
                            "원본 파일을 저장했지만 시스템 뷰어를 실행하지 못했습니다: {}",
                            path.display()
                        ));
                    }
                }
            }
            Err(_) => {
                preview.error = Some("첨부 원본 파일을 로컬에 저장하지 못했습니다.".into());
            }
        }
    }
}

pub(super) fn render_attachment_preview(
    ui: &mut egui::Ui,
    preview: &AttachmentPreview,
) -> AttachmentViewerAction {
    let mut close = false;
    let mut open_external = false;
    let pal = surfaces(ui.ctx());

    ui.add_space(8.0);
    banner_frame(pal.banner, pal.accent).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("첨부 · {}", preview.data.path))
                    .strong()
                    .color(pal.accent),
            );
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("닫기").clicked() {
                    close = true;
                }
                if ui.button("시스템 뷰어로 열기").clicked() {
                    open_external = true;
                }
                if ui.button("SHA-256 복사").clicked() {
                    ui.ctx().copy_text(preview.data.sha256.clone());
                }
            });
        });
        let short_hash: String = preview.data.sha256.chars().take(23).collect();
        ui.label(
            RichText::new(format!(
                "{} · {} bytes · {short_hash}…",
                preview.data.content_type,
                preview.data.bytes.len()
            ))
            .size(12.5)
            .color(pal.muted),
        );
        if let Some(texture) = &preview.texture {
            ui.add_space(6.0);
            let [width, height] = texture.size();
            let max_w = ui.available_width().clamp(120.0, 560.0);
            let max_h = 260.0_f32;
            let scale = (max_w / width.max(1) as f32)
                .min(max_h / height.max(1) as f32)
                .min(1.0);
            let draw_size = egui::vec2(width as f32 * scale, height as f32 * scale);
            ui.image((texture.id(), draw_size));
        } else if preview.data.content_type == "application/pdf" {
            let valid_header = preview.data.bytes.starts_with(b"%PDF-");
            ui.add_space(4.0);
            ui.label(
                RichText::new(if valid_header {
                    "PDF 원본 바이트가 무결성 검증과 함께 준비되었습니다. '시스템 뷰어로 열기'로 Preview에서 열람하세요."
                } else {
                    "PDF 파일을 불러왔습니다. '시스템 뷰어로 열기'로 열람하세요."
                })
                .size(13.0)
                .color(pal.text),
            );
        }
        if let Some(notice) = &preview.notice {
            ui.label(RichText::new(notice).size(12.0).color(pal.accent));
        }
        if let Some(err) = &preview.error {
            ui.label(RichText::new(err).size(12.0).color(pal.error));
        }
    });

    AttachmentViewerAction {
        close,
        open_external,
    }
}
