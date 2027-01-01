// The file an upload sends, whichever host it goes to.

use futures_util::stream;
use reqwest::Body;
use std::io::{self, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const BLOCK: u64 = 1024 * 1024;
pub const TYPE: &str = "video/mp4";

// The file as it was when the upload started. It is opened for each block and never held, so a delete
// or a re-encode goes through, and a block of another file is never sent.
pub struct Source {
    path: PathBuf,
    pub len: u64,
    modified: Option<SystemTime>,
}

fn unreadable(e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "upload.file.gone".to_string(),
        io::ErrorKind::UnexpectedEof => "upload.file.changed".to_string(),
        _ => e.to_string(),
    }
}

impl Source {
    pub async fn open(path: PathBuf) -> Result<Source, String> {
        let found = tokio::fs::metadata(&path).await.map_err(unreadable)?;

        Ok(Source {
            path,
            len: found.len(),
            modified: found.modified().ok(),
        })
    }

    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();

        name.to_string_lossy().into_owned()
    }

    async fn read(&self, offset: u64, most: u64) -> Result<Vec<u8>, String> {
        let mut file = tokio::fs::File::open(&self.path)
            .await
            .map_err(unreadable)?;
        let found = file.metadata().await.map_err(unreadable)?;
        if found.len() != self.len || found.modified().ok() != self.modified {
            return Err("upload.file.changed".to_string());
        }

        let mut block = vec![0; most.min(self.len - offset) as usize];
        file.seek(SeekFrom::Start(offset))
            .await
            .map_err(unreadable)?;
        file.read_exact(&mut block).await.map_err(unreadable)?;

        Ok(block)
    }
}

// Told how many of the file's bytes are sent so far; it steps back when a host kept fewer.
pub type Sent = Arc<dyn Fn(u64) + Send + Sync>;

// A request's body: the file from `start` to `end`, read as it goes out. A read that fails breaks the
// request and leaves its reason in `broken`.
pub fn body(
    source: &Arc<Source>,
    start: u64,
    end: u64,
    sent: &Sent,
) -> (Body, Arc<Mutex<Option<String>>>) {
    let broken = Arc::new(Mutex::new(None));
    let blocks = stream::unfold(start, {
        let (source, sent, broken) = (source.clone(), sent.clone(), broken.clone());
        move |offset| {
            let (source, sent, broken) = (source.clone(), sent.clone(), broken.clone());
            async move {
                if offset >= end {
                    return None;
                }
                match source.read(offset, BLOCK.min(end - offset)).await {
                    Ok(block) => {
                        let next = offset + block.len() as u64;
                        sent(next);
                        Some((Ok(block), next))
                    }
                    Err(code) => {
                        *broken.lock().unwrap() = Some(code);
                        Some((Err(io::Error::other("unreadable")), end))
                    }
                }
            }
        }
    });

    (Body::wrap_stream(blocks), broken)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zipline_upload::tests::bytes;

    fn file(len: u64) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("PEAK a b.mp4");
        std::fs::write(&path, bytes(len)).unwrap();

        (dir, path)
    }

    #[test]
    fn a_file_replaced_or_deleted_during_the_upload_is_not_read_on() {
        let (dir, path) = file(10);
        tauri::async_runtime::block_on(async {
            let source = Source::open(path.clone()).await.unwrap();
            assert_eq!(source.read(2, 4).await, Ok(bytes(10)[2..6].to_vec()));

            // A re-encode renames its new file over the old one, also while a block is being read.
            let new = dir.path().join("new");
            std::fs::write(&new, bytes(11)).unwrap();
            let reading = std::fs::File::open(&path).unwrap();
            std::fs::rename(&new, &path).unwrap();
            drop(reading);
            let changed = Err("upload.file.changed".to_string());
            assert_eq!(source.read(2, 4).await, changed);

            let reading = std::fs::File::open(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            drop(reading);
            assert_eq!(source.read(2, 4).await, Err("upload.file.gone".to_string()));
        });
    }
}
