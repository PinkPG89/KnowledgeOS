use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use serde::{Deserialize, Serialize};

use crate::api::is_valid_sha256_hash;

pub(crate) const DRAFT_SCHEMA_VERSION: u32 = 1;
const DRAFT_DIR_ENV: &str = "KNOWLEDGEOS_MACOS_DRAFT_DIR";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Draft {
    pub version: u32,
    pub origin: String,
    pub account: String,
    pub path: String,
    pub base_hash: String,
    pub content: String,
}

impl Draft {
    pub fn new(origin: &str, account: &str, path: &str, base_hash: &str, content: String) -> Self {
        Self {
            version: DRAFT_SCHEMA_VERSION,
            origin: origin.to_owned(),
            account: account.to_owned(),
            path: path.to_owned(),
            base_hash: base_hash.to_owned(),
            content,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DraftStore {
    root: PathBuf,
}

impl DraftStore {
    pub fn default_location() -> Option<Self> {
        if let Some(dir) = std::env::var_os(DRAFT_DIR_ENV)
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
                .join("drafts"),
        ))
    }

    pub fn in_dir(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn load(&self, origin: &str, account: &str, path: &str) -> Option<Draft> {
        let bytes = fs::read(self.entry_path(origin, account, path)).ok()?;
        let draft: Draft = serde_json::from_slice(&bytes).ok()?;
        if draft.version != DRAFT_SCHEMA_VERSION
            || draft.origin != origin
            || draft.account != account
            || draft.path != path
            || !is_valid_sha256_hash(&draft.base_hash)
        {
            return None;
        }
        Some(draft)
    }

    pub fn save(&self, draft: &Draft) -> io::Result<()> {
        if draft.version != DRAFT_SCHEMA_VERSION || !is_valid_sha256_hash(&draft.base_hash) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid draft metadata",
            ));
        }
        ensure_private_dir(&self.root)?;
        let target = self.entry_path(&draft.origin, &draft.account, &draft.path);
        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = self
            .root
            .join(format!(".draft-{}-{sequence}.tmp", std::process::id()));
        let bytes = serde_json::to_vec(draft)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let write_result = (|| -> io::Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            let mut file = options.open(&temp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&temp, &target)?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        write_result
    }

    pub fn remove(&self, origin: &str, account: &str, path: &str) -> io::Result<()> {
        match fs::remove_file(self.entry_path(origin, account, path)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub fn list_paths(&self, origin: &str, account: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut paths = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(draft) = serde_json::from_slice::<Draft>(&bytes) else {
                continue;
            };
            if draft.version == DRAFT_SCHEMA_VERSION
                && draft.origin == origin
                && draft.account == account
                && is_valid_sha256_hash(&draft.base_hash)
            {
                paths.push(draft.path);
            }
        }
        paths.sort();
        paths
    }

    fn entry_path(&self, origin: &str, account: &str, path: &str) -> PathBuf {
        let mut key = Vec::with_capacity(origin.len() + account.len() + path.len() + 2);
        key.extend_from_slice(origin.as_bytes());
        key.push(0);
        key.extend_from_slice(account.as_bytes());
        key.push(0);
        key.extend_from_slice(path.as_bytes());
        self.root.join(format!("{}.json", sha256_hex(&key)))
    }
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}

pub(crate) fn sha256_prefixed(input: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(input))
}

pub(crate) fn sha256_hex(input: &[u8]) -> String {
    let digest = sha256(input);
    let mut output = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

fn sha256(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((input.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(input);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (index, word) in chunk.chunks_exact(4).enumerate() {
            w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut out = [0u8; 32];
    for (index, word) in state.into_iter().enumerate() {
        out[index * 4..(index + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_standard_test_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_prefixed("한글".as_bytes()),
            "sha256:bd87f9bb68b67d2fa1cb82b6751820e946d5b1316d25d5fd96512fb4be44a2a8"
        );
    }

    #[test]
    fn draft_store_round_trips_and_isolates_accounts_and_origins() {
        let dir = std::env::temp_dir().join(format!(
            "knowledgeos-macos-draft-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let store = DraftStore::in_dir(dir.clone());
        let content = "---\ntitle: 회의 메모\ntags: [mac, sync]\n---\n\n[[연결 노트#섹션]] [상대](./ref.md)\n".to_owned();
        let hash = sha256_prefixed(b"# original\n");
        let draft = Draft::new(
            "http://127.0.0.1:3000",
            "editor",
            "team/notes/회의 메모.md",
            &hash,
            content.clone(),
        );
        store.save(&draft).unwrap();

        let reloaded = store
            .load("http://127.0.0.1:3000", "editor", "team/notes/회의 메모.md")
            .unwrap();
        assert_eq!(reloaded, draft);
        assert_eq!(reloaded.content, content);
        assert!(
            store
                .load("http://127.0.0.1:3000", "reader", "team/notes/회의 메모.md")
                .is_none()
        );
        assert!(
            store
                .load("http://127.0.0.1:3001", "editor", "team/notes/회의 메모.md")
                .is_none()
        );
        assert_eq!(
            store.list_paths("http://127.0.0.1:3000", "editor"),
            vec!["team/notes/회의 메모.md".to_owned()]
        );

        store
            .remove("http://127.0.0.1:3000", "editor", "team/notes/회의 메모.md")
            .unwrap();
        assert!(
            store
                .load("http://127.0.0.1:3000", "editor", "team/notes/회의 메모.md")
                .is_none()
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
