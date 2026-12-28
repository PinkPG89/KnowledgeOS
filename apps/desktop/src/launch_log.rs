use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

static LOG: Mutex<Option<File>> = Mutex::new(None);

fn open(dir: &Path) -> std::io::Result<File> {
    fs::create_dir_all(dir)?;
    let path = dir.join("desktop.log");
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    if file.metadata()?.len() >= 1024 * 1024 {
        drop(file);
        fs::rename(&path, dir.join("desktop.previous.log"))?;
        return OpenOptions::new().create(true).append(true).open(path);
    }
    Ok(file)
}

pub(crate) fn init() {
    let file = crate::platform::app_data_dir()
        .and_then(|dir| open(&dir.join("logs")).ok())
        .or_else(|| open(&std::env::temp_dir().join("KnowledgeOS").join("logs")).ok());
    if let Ok(mut log) = LOG.lock() {
        *log = file;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Panic payloads can contain user data. Keep only the source location.
        if let Some(location) = info.location() {
            record(format_args!("panic at {location}"));
        } else {
            record(format_args!("panic"));
        }
        previous(info);
    }));
}

pub(crate) fn record(event: fmt::Arguments<'_>) {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let line = format!(
        "{}.{:03} pid={} version={} {}-{} {event}\n",
        time.as_secs(),
        time.subsec_millis(),
        std::process::id(),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    if let Ok(mut log) = LOG.lock()
        && let Some(file) = log.as_mut()
    {
        let _ = file.write_all(line.as_bytes());
    }
}
