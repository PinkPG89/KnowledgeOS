use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use crate::{api::AttachmentData, drafts::sha256_hex};

const ATTACHMENT_DIR_ENV: &str = "KNOWLEDGEOS_MACOS_ATTACHMENT_DIR";
const MAX_DECODED_IMAGE_PIXELS: u64 = 16_777_216;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub(crate) struct AttachmentCache {
    root: PathBuf,
}

impl AttachmentCache {
    pub fn default_location() -> Option<Self> {
        if let Some(dir) = std::env::var_os(ATTACHMENT_DIR_ENV)
            && !dir.is_empty()
        {
            return Some(Self::in_dir(PathBuf::from(dir)));
        }
        let home = std::env::var_os("HOME")?;
        Some(Self::in_dir(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("KnowledgeOS")
                .join("attachments"),
        ))
    }

    pub fn in_dir(root: PathBuf) -> Self {
        Self { root }
    }

    /// 원본 바이트를 계정·origin·경로·해시별 격리 디렉터리에 바이트 단위로 동일하게 기록합니다.
    pub fn materialize(
        &self,
        origin: &str,
        account: &str,
        attachment: &AttachmentData,
    ) -> io::Result<PathBuf> {
        let mut key = Vec::with_capacity(
            origin.len() + account.len() + attachment.path.len() + attachment.sha256.len() + 3,
        );
        key.extend_from_slice(origin.as_bytes());
        key.push(0);
        key.extend_from_slice(account.as_bytes());
        key.push(0);
        key.extend_from_slice(attachment.path.as_bytes());
        key.push(0);
        key.extend_from_slice(attachment.sha256.as_bytes());

        let bucket = self.root.join(sha256_hex(&key));
        ensure_private_dir(&bucket)?;

        let file_name = safe_file_name(&attachment.path);
        let target = bucket.join(file_name);
        if target.is_file() && fs::read(&target).is_ok_and(|existing| existing == attachment.bytes)
        {
            return Ok(target);
        }

        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = bucket.join(format!(".attachment-{}-{sequence}.tmp", std::process::id()));
        let write_result = (|| -> io::Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            let mut file = options.open(&temp)?;
            file.write_all(&attachment.bytes)?;
            file.sync_all()?;
            fs::rename(&temp, &target)?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        write_result?;
        Ok(target)
    }
}

pub(crate) fn open_with_system_viewer(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn().map(|_| ())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "system viewer launch is not supported on this platform",
        ))
    }
}

pub(crate) fn decode_png_rgba(bytes: &[u8]) -> Option<([usize; 2], Vec<u8>)> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    let pixels = u64::from(image.width()).saturating_mul(u64::from(image.height()));
    if pixels == 0 || pixels > MAX_DECODED_IMAGE_PIXELS {
        return None;
    }
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some((size, rgba.into_raw()))
}

fn safe_file_name(path: &str) -> &str {
    let candidate = path.rsplit('/').next().unwrap_or("attachment");
    if candidate.is_empty()
        || candidate == "."
        || candidate == ".."
        || candidate.starts_with('.')
        || candidate.contains(['/', '\\', '\0'])
    {
        "attachment"
    } else {
        candidate
    }
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::drafts::sha256_prefixed;

    #[test]
    fn materializes_exact_bytes_and_decodes_valid_png() {
        let dir = std::env::temp_dir().join(format!(
            "knowledgeos-macos-attachment-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = AttachmentCache::in_dir(dir.clone());

        let mut png_bytes = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([41, 70, 61, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();

        let attachment = AttachmentData {
            path: "team/notes/_attachments/설계 도표.png".into(),
            content_type: "image/png".into(),
            sha256: sha256_prefixed(&png_bytes),
            bytes: png_bytes.clone(),
        };

        let saved = cache
            .materialize("http://127.0.0.1:3000", "reader", &attachment)
            .unwrap();
        assert_eq!(
            saved.file_name().and_then(|name| name.to_str()),
            Some("설계 도표.png")
        );
        assert_eq!(fs::read(&saved).unwrap(), png_bytes);

        let (size, rgba) = decode_png_rgba(&png_bytes).expect("png decode");
        assert_eq!(size, [2, 2]);
        assert_eq!(rgba.len(), 2 * 2 * 4);

        let _ = fs::remove_dir_all(&dir);
    }
}
