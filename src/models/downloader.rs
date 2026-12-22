use crate::cancel::CancelToken;
use anyhow::{bail, Context, Result};
use reqwest::blocking::{Client, Response};
use reqwest::StatusCode;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::catalog::{FileKind, ModelBundle, ModelFileSpec};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DownloadProgress {
    pub bundle_id: String,
    pub bundle_label: String,
    pub file_name: String,
    pub file_index: usize,
    pub file_count: usize,
    pub downloaded_in_bundle: u64,
    pub total_in_bundle: u64,
    pub overall_downloaded: u64,
    pub overall_total: u64,
    pub finished: bool,
}

impl DownloadProgress {
    pub fn fraction(&self) -> f32 {
        if self.overall_total == 0 {
            0.0
        } else {
            (self.overall_downloaded as f64 / self.overall_total as f64).clamp(0.0, 1.0) as f32
        }
    }

    pub fn summary_line(&self) -> String {
        if self.finished {
            "All selected models are ready.".to_string()
        } else {
            format!(
                "{} (file {}/{}) — {} of {}",
                self.bundle_label,
                self.file_index,
                self.file_count,
                crate::models::catalog::human_bytes(self.overall_downloaded),
                crate::models::catalog::human_bytes(self.overall_total)
            )
        }
    }
}

/// Build an HTTP client tuned for large, resumable Hugging Face downloads on Windows 10.
pub fn build_http_client() -> Result<Client> {
    Client::builder()
        .user_agent(concat!("Freedive/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(25))
        // Overall safety ceiling for very large files; cancel() is checked on every read chunk.
        .timeout(Duration::from_secs(4 * 3600))
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .context("initialize download HTTP client")
}

/// Fast readiness check used at startup and for enabling buttons (<5 ms per file).
pub fn file_ready(bundle_dir: &Path, spec: &ModelFileSpec) -> bool {
    let path = spec.path_in(bundle_dir);
    let marker = verified_marker(&path);
    let meta_len = fs::metadata(&path).map(|m| m.len()).ok();
    if meta_len != Some(spec.expected_size) {
        return false;
    }
    let verified_stamp = format!("{}\n{}", spec.expected_size, spec.sha256);
    if fs::read_to_string(&marker)
        .map(|s| s.trim() == verified_stamp)
        .unwrap_or(false)
    {
        return true;
    }
    // Manually imported files may not have a marker yet; still check cheap size + magic.
    meta_len.is_some_and(|l| l == spec.expected_size) && inspect_magic(&path, spec.kind).is_ok()
}

pub fn bundle_ready(models_root: &Path, bundle: &ModelBundle) -> bool {
    let dir = bundle.dir(models_root);
    bundle.files.iter().all(|f| file_ready(&dir, f))
}

/// Download missing or invalid files for each bundle sequentially, with HTTP Range resume,
/// SHA-256 verification, cancellation and atomic move from `.part` to the final path.
pub fn download_bundles<F>(
    bundles: &[ModelBundle],
    models_root: &Path,
    cancel: &CancelToken,
    progress: F,
) -> Result<()>
where
    F: Fn(DownloadProgress) + Send + Sync + 'static,
{
    download_bundles_with_base(bundles, models_root, cancel, progress, None)
}

pub fn download_bundles_with_base<F>(
    bundles: &[ModelBundle],
    models_root: &Path,
    cancel: &CancelToken,
    progress: F,
    base_override: Option<&str>,
) -> Result<()>
where
    F: Fn(DownloadProgress) + Send + Sync + 'static,
{
    fs::create_dir_all(models_root).with_context(|| format!("create {}", models_root.display()))?;
    let overall_total: u64 = bundles.iter().map(|b| b.total_bytes()).sum();
    let client = build_http_client()?;

    for bundle in bundles {
        let bdir = bundle.dir(models_root);
        fs::create_dir_all(&bdir)?;
        let mut done_in_bundle = 0u64;
        // Count files already complete and verified (with marker) toward progress immediately.
        for spec in &bundle.files {
            let p = spec.path_in(&bdir);
            if has_valid_marker(&p, spec) {
                done_in_bundle += spec.expected_size;
            }
        }

        for (idx, spec) in bundle.files.iter().enumerate() {
            if cancel.is_cancelled() {
                bail!("Model download cancelled.");
            }
            let final_path = spec.path_in(&bdir);
            if has_valid_marker(&final_path, spec) {
                progress(DownloadProgress {
                    bundle_id: bundle.id.clone(),
                    bundle_label: bundle.label.clone(),
                    file_name: spec.local_rel.clone(),
                    file_index: idx + 1,
                    file_count: bundle.files.len(),
                    downloaded_in_bundle: done_in_bundle,
                    total_in_bundle: bundle.total_bytes(),
                    overall_downloaded: total_files_done(bundles, models_root).min(overall_total),
                    overall_total,
                    finished: false,
                });
                continue;
            }

            // Delete an old unverified complete-sized file only after downloading to .part.
            let url = match base_override {
                Some(base) => format!("{}/{}", base.trim_end_matches('/'), spec.remote),
                None => spec.download_url(),
            };
            let prior_done_outside = done_before_current(bundles, models_root, bundle, idx);
            download_one(
                &client,
                &url,
                &final_path,
                spec,
                cancel,
                &mut |file_downloaded: u64, _file_total: Option<u64>| {
                    progress(DownloadProgress {
                        bundle_id: bundle.id.clone(),
                        bundle_label: bundle.label.clone(),
                        file_name: spec.local_rel.clone(),
                        file_index: idx + 1,
                        file_count: bundle.files.len(),
                        downloaded_in_bundle: done_in_bundle + file_downloaded.min(spec.expected_size),
                        total_in_bundle: bundle.total_bytes(),
                        overall_downloaded: (prior_done_outside + file_downloaded).min(overall_total),
                        overall_total,
                        finished: false,
                    });
                },
            )?;
            done_in_bundle += spec.expected_size;
        }
    }

    progress(DownloadProgress {
        bundle_id: "done".into(),
        bundle_label: "Models ready".into(),
        file_name: String::new(),
        file_index: 1,
        file_count: 1,
        downloaded_in_bundle: overall_total,
        total_in_bundle: overall_total,
        overall_downloaded: overall_total,
        overall_total,
        finished: true,
    });
    Ok(())
}

fn total_files_done(bundles: &[ModelBundle], models_root: &Path) -> u64 {
    bundles
        .iter()
        .flat_map(|b| b.files.iter().map(move |f| (b.dir(models_root), f)))
        .filter(|(d, f)| file_ready(d, f))
        .map(|(_, f)| f.expected_size)
        .sum()
}

fn done_before_current(bundles: &[ModelBundle], models_root: &Path, current: &ModelBundle, current_idx: usize) -> u64 {
    let mut sum = 0u64;
    for b in bundles {
        let dir = b.dir(models_root);
        for (i, f) in b.files.iter().enumerate() {
            if b.id != current.id {
                if has_valid_marker(&f.path_in(&dir), f) {
                    sum += f.expected_size;
                }
            } else if i < current_idx && has_valid_marker(&f.path_in(&dir), f) {
                sum += f.expected_size;
            }
        }
    }
    sum
}

fn verified_marker(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(".verified");
    PathBuf::from(s)
}

fn has_valid_marker(path: &Path, spec: &ModelFileSpec) -> bool {
    if fs::metadata(path).map(|m| m.len()).ok() != Some(spec.expected_size) {
        return false;
    }
    let stamp = format!("{}\n{}", spec.expected_size, spec.sha256);
    fs::read_to_string(verified_marker(path))
        .map(|s| s.trim() == stamp)
        .unwrap_or(false)
}

pub fn download_one(
    client: &Client,
    url: &str,
    final_path: &Path,
    spec: &ModelFileSpec,
    cancel: &CancelToken,
    on_bytes: &mut dyn FnMut(u64, Option<u64>),
) -> Result<()> {
    let part_path = part_path(final_path);
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent)?;
    }

    for attempt in 0..2u32 {
        let existing = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        let start_offset = if existing < spec.expected_size {
            existing
        } else {
            0
        };

        let mut req = client.get(url);
        if start_offset > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={start_offset}-"));
        }
        let resp = req
            .send()
            .with_context(|| format!("connect to Hugging Face for {}", spec.local_rel))?;
        let (mut response, append, begin_offset) = prepare_response(resp, start_offset)?;

        let file_total = spec.expected_size;
        let mut file = if append {
            OpenOptions::new().append(true).open(&part_path)?
        } else {
            File::create(&part_path)?
        };

        let mut received = begin_offset;
        let mut buf = vec![0u8; 128 * 1024];
        loop {
            if cancel.is_cancelled() {
                file.flush().ok();
                bail!("Download cancelled; progress saved for resume.");
            }
            let n = response.read(&mut buf).context("read model data")?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            received += n as u64;
            on_bytes(received.min(file_total), Some(file_total));
            // Guard runaway responses before writing unlimited data.
            if received > file_total.saturating_add(4 * 1024 * 1024) {
                file.flush().ok();
                bail!("Server sent more data than expected for {}", spec.local_rel);
            }
        }
        file.flush()?;
        file.sync_all().ok();
        drop(file);
        drop(response);

        if received != spec.expected_size {
            if attempt == 0 {
                // Partial stream or ignored Range: restart cleanly once.
                let _ = fs::remove_file(&part_path);
                continue;
            }
            bail!(
                "Downloaded size mismatch for {}: expected {} bytes, got {} bytes",
                spec.local_rel,
                spec.expected_size,
                received
            );
        }

        let hash = sha256_file_cancellable(&part_path, cancel)?;
        if !hash.eq_ignore_ascii_case(&spec.sha256) {
            let _ = fs::remove_file(&part_path);
            if attempt == 0 {
                continue;
            }
            bail!(
                "SHA-256 mismatch for {} — refusing corrupted or altered model data",
                spec.local_rel
            );
        }
        inspect_magic(&part_path, spec.kind)?;

        if final_path.exists() {
            fs::remove_file(final_path)?;
        }
        fs::rename(&part_path, final_path).with_context(|| {
            format!(
                "move verified download {} into {}",
                part_path.display(),
                final_path.display()
            )
        })?;
        let stamp = format!("{}\n{}", spec.expected_size, spec.sha256);
        fs::write(verified_marker(final_path), stamp)?;
        return Ok(());
    }

    bail!("Unable to complete download for {}", spec.local_rel)
}

fn part_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

fn prepare_response(resp: Response, start_offset: u64) -> Result<(Response, bool, u64)> {
    let status = resp.status();
    match status {
        StatusCode::PARTIAL_CONTENT if start_offset > 0 => Ok((resp, true, start_offset)),
        StatusCode::OK => Ok((resp, false, 0)),
        StatusCode::RANGE_NOT_SATISFIABLE => {
            bail!("Server refused resume range (HTTP 416); please retry download")
        }
        _ => {
            bail!("Download failed with HTTP status {status} for model file")
        }
    }
}

pub fn sha256_file_cancellable(path: &Path, cancel: &CancelToken) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        if cancel.is_cancelled() {
            bail!("Hash verification cancelled.");
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(to_hex(&hasher.finalize()))
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// Check format signatures so partial proxies or HTML error pages are never loaded by Candle.
pub fn inspect_magic(path: &Path, kind: FileKind) -> Result<()> {
    let mut f = File::open(path).with_context(|| format!("open {}", path.display()))?;
    match kind {
        FileKind::Gguf => {
            let mut magic = [0u8; 4];
            f.read_exact(&mut magic)?;
            if &magic != b"GGUF" {
                bail!("{} is not a valid GGUF file", path.display());
            }
        }
        FileKind::SafeTensors => {
            let mut header_len_buf = [0u8; 8];
            f.read_exact(&mut header_len_buf)?;
            let header_len = u64::from_le_bytes(header_len_buf);
            if header_len == 0 || header_len > 100_000_000 {
                bail!("{} has an invalid safetensors header length", path.display());
            }
            f.seek(SeekFrom::Start(8))?;
            let mut brace = [0u8; 1];
            f.read_exact(&mut brace)?;
            if brace[0] != b'{' {
                bail!("{} safetensors header does not start with '{{'", path.display());
            }
        }
        FileKind::TorchPt => {
            let mut sig = [0u8; 4];
            f.read_exact(&mut sig)?;
            if sig != [0x50, 0x4b, 0x03, 0x04] {
                bail!("{} is not a valid PyTorch zip archive (.pt/.pth)", path.display());
            }
        }
        FileKind::Json => {
            let text = fs::read_to_string(path)?;
            serde_json::from_str::<serde_json::Value>(&text)
                .map_err(|e| anyhow::anyhow!("{} is not valid JSON: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Copy user-supplied local files into the expected bundle layout (offline/air-gapped installs).
/// Locate one spec file inside an import folder (flat, nested `<dir_name>`/`<id>` subfolder, original HF
/// remote filenames like `whisper-small-q8_0.gguf` as well as local `model.gguf`) — ONLY returning files
/// whose byte size equals `spec.expected_size` (so a tiny.en `model.gguf` is never mistaken for small's).
pub fn find_source_file(bundle: &ModelBundle, spec: &ModelFileSpec, source_dir: &Path) -> Option<PathBuf> {
    let sub_cands = [
        source_dir.join(&bundle.dir_name),
        source_dir.join(&bundle.id),
        source_dir.to_path_buf(),
    ];
    let base = spec.remote.rsplit('/').next().unwrap_or(&spec.remote);
    let lrel_base = spec.local_rel.rsplit('/').next().unwrap_or(&spec.local_rel);
    for root in &sub_cands {
        let tries = [
            root.join(&spec.remote),
            root.join(&spec.local_rel),
            root.join(base),
            root.join(lrel_base),
        ];
        for c in tries {
            if c.is_file() && fs::metadata(&c).map(|m| m.len() == spec.expected_size).unwrap_or(false) {
                return Some(c);
            }
        }
    }
    None
}

pub fn import_local_files(bundle: &ModelBundle, models_root: &Path, source_dir: &Path) -> Result<usize> {
    if !source_dir.is_dir() {
        bail!("Import source folder does not exist: {}", source_dir.display());
    }
    let mut plan: Vec<(PathBuf, PathBuf, crate::models::catalog::FileKind, u64)> = Vec::new();
    let mut missing = Vec::new();
    for spec in &bundle.files {
        match find_source_file(bundle, spec, source_dir) {
            Some(src) => {
                inspect_magic(&src, spec.kind)?;
                let dst = spec.path_in(&bundle.dir(models_root));
                plan.push((src, dst, spec.kind, spec.expected_size));
            }
            None => missing.push(spec.local_rel.clone()),
        }
    }
    if !missing.is_empty() {
        bail!(
            "Import folder {} is missing {} file(s) for pack '{}': {}",
            source_dir.display(),
            missing.len(),
            bundle.label,
            missing.join(", ")
        );
    }
    let target_dir = bundle.dir(models_root);
    fs::create_dir_all(&target_dir)?;
    let mut copied = 0;
    for (src, dst, _, _) in &plan {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst).with_context(|| format!("copy {}", src.display()))?;
        copied += 1;
    }
    // Honesty rule: don't forge SHA-256 verified stamps on imported files — `file_ready` accepts
    // size + file magic, and `models verify` / `download` can still compute full SHA-256 hashes.
    for spec in &bundle.files {
        let dst = spec.path_in(&target_dir);
        let _ = fs::remove_file(verified_marker(&dst));
    }
    Ok(copied)
}

/// Keep `io` import used in error conversions across std versions.
#[allow(dead_code)]
fn _io_kind(e: &io::Error) -> io::ErrorKind {
    e.kind()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn test_spec(data: &[u8]) -> ModelFileSpec {
        ModelFileSpec {
            repo: "local/test".into(),
            revision: "0".repeat(40),
            remote: "model.gguf".into(),
            local_rel: "model.gguf".into(),
            expected_size: data.len() as u64,
            sha256: sha256_bytes(data),
            kind: FileKind::Gguf,
        }
    }

    fn serve_once(listener: TcpListener, payload: Vec<u8>, support_range: bool) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                handle_conn(&mut stream, &payload, support_range);
            }
        })
    }

    fn handle_conn(stream: &mut TcpStream, payload: &[u8], support_range: bool) {
        use std::io::BufRead;
        let reader = stream.try_clone().unwrap();
        let mut br = io::BufReader::new(reader);
        let mut first = String::new();
        let _ = br.read_line(&mut first);
        let mut range_start = None;
        loop {
            let mut line = String::new();
            if br.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            let low = line.to_ascii_lowercase();
            if let Some(r) = low.strip_prefix("range: bytes=") {
                range_start = r.trim().trim_end_matches('-').parse::<usize>().ok();
            }
        }
        if support_range {
            if let Some(start) = range_start {
                if start < payload.len() {
                    let body = &payload[start..];
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(head.as_bytes()).unwrap();
                    stream.write_all(body).unwrap();
                    stream.flush().ok();
                    return;
                }
            }
        }
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(payload).unwrap();
        stream.flush().ok();
    }

    #[test]
    fn resumes_partial_download_and_verifies_sha() {
        let mut data = b"GGUF".to_vec();
        data.extend((0..100_000u32).map(|i| (i % 251) as u8));
        let spec = test_spec(&data);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = serve_once(listener, data.clone(), true);

        let tmp = tempfile::tempdir().unwrap();
        let final_path = tmp.path().join("model.gguf");
        let p = part_path(&final_path);
        fs::write(&p, &data[..12_345]).unwrap();

        let client = Client::builder().build().unwrap();
        download_one(
            &client,
            &format!("http://{addr}/model.gguf"),
            &final_path,
            &spec,
            &CancelToken::new(),
            &mut |_, _| {},
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(fs::read(&final_path).unwrap(), data);
        assert!(has_valid_marker(&final_path, &spec));
        assert!(file_ready(tmp.path(), &spec));
    }

    #[test]
    fn restarts_cleanly_when_server_ignores_range() {
        let mut data = b"GGUF".to_vec();
        data.extend((0..50_000u32).map(|i| (i % 239) as u8));
        let spec = test_spec(&data);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = serve_once(listener, data.clone(), false);

        let tmp = tempfile::tempdir().unwrap();
        let final_path = tmp.path().join("model.gguf");
        fs::write(part_path(&final_path), b"GGUF garbage partial bytes").unwrap();

        let client = Client::builder().build().unwrap();
        download_one(
            &client,
            &format!("http://{addr}/model.gguf"),
            &final_path,
            &spec,
            &CancelToken::new(),
            &mut |_, _| {},
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(fs::read(&final_path).unwrap(), data);
    }

    #[test]
    fn rejects_corrupted_hash() {
        let mut data = b"GGUF".to_vec();
        data.extend(vec![7u8; 10_000]);
        let mut spec = test_spec(&data);
        spec.sha256 = "0".repeat(64);
        let listener1 = TcpListener::bind("127.0.0.1:0").unwrap();
        let l2 = TcpListener::bind("127.0.0.1:0").unwrap();
        // Two attempts in download_one.
        let listener_main = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener_main.local_addr().unwrap();
        drop(listener1);
        drop(l2);
        let handle = thread::spawn(move || {
            for stream in listener_main.incoming().take(2) {
                if let Ok(mut stream) = stream {
                    handle_conn(&mut stream, &data, false);
                }
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        let client = Client::builder().build().unwrap();
        let err = download_one(
            &client,
            &format!("http://{addr}/model.gguf"),
            &tmp.path().join("model.gguf"),
            &spec,
            &CancelToken::new(),
            &mut |_, _| {},
        )
        .unwrap_err();
        handle.join().unwrap();
        assert!(err.to_string().contains("SHA-256 mismatch"));
        assert!(!tmp.path().join("model.gguf").exists());
    }

    #[test]
    fn magic_checks_reject_html_pages() {
        let tmp = tempfile::tempdir().unwrap();
        let html = tmp.path().join("fake.gguf");
        fs::write(&html, b"<html>Access denied</html>").unwrap();
        assert!(inspect_magic(&html, FileKind::Gguf).is_err());
        let good_st = tmp.path().join("ok.safetensors");
        let header = b"{\"w\":{\"dtype\":\"F32\",\"shape\":[1],\"data_offsets\":[0,4]}}";
        let mut st = (header.len() as u64).to_le_bytes().to_vec();
        st.extend_from_slice(header);
        st.extend_from_slice(&[0u8; 4]);
        fs::write(&good_st, st).unwrap();
        inspect_magic(&good_st, FileKind::SafeTensors).unwrap();
    }
    #[test]
    fn import_local_files_accepts_flat_and_nested_layouts() {
        // Construct a synthetic bundle with pinned-equivalent fields via struct literal (ModelFileSpec fields are pub).
        let tmp_src = tempfile::tempdir().unwrap();
        let tmp_models = tempfile::tempdir().unwrap();
        // Use real voice_bundle() only for metadata? It needs 327MB real files — instead build a tiny custom ModelBundle!
        let bundle = ModelBundle {
            id: "demo".into(),
            label: "Demo Pack".into(),
            dir_name: "demo".into(),
            files: vec![
                ModelFileSpec {
                    repo: "r".into(), revision: "1".into(), remote: "voices/alpha.pt".into(),
                    local_rel: "voices/alpha.pt".into(), expected_size: 4,
                    sha256: "".into(), kind: FileKind::TorchPt,
                },
                ModelFileSpec {
                    repo: "r".into(), revision: "1".into(), remote: "model.gguf".into(),
                    local_rel: "model.gguf".into(), expected_size: 8,
                    sha256: "".into(), kind: FileKind::Gguf,
                },
            ],
        };
        // flat files: alpha.pt + model.gguf with valid magic headers!
        fs::write(tmp_src.path().join("alpha.pt"), [0x50, 0x4b, 0x03, 0x04]).unwrap();
        fs::write(tmp_src.path().join("model.gguf"), b"GGUF0000").unwrap();
        let n = import_local_files(&bundle, tmp_models.path(), tmp_src.path()).unwrap();
        assert_eq!(n, 2);
        assert!(tmp_models.path().join("demo/voices/alpha.pt").exists());
        assert!(bundle_ready(tmp_models.path(), &bundle));

        // HF-layout nested files (voices/alpha.pt) into a subfolder containing bundle dir_name
        let src2 = tmp_src.path().join("packed");
        fs::create_dir_all(src2.join("demo/voices")).unwrap();
        fs::write(src2.join("demo/voices/alpha.pt"), [0x50, 0x4b, 0x03, 0x04]).unwrap();
        fs::write(src2.join("demo/model.gguf"), b"GGUF0000").unwrap();
        let tmp_models2 = tempfile::tempdir().unwrap();
        let n2 = import_local_files(&bundle, tmp_models2.path(), &src2).unwrap();
        assert_eq!(n2, 2);

        // Missing a required file must fail BEFORE partial copy & NOT write markers.
        let src3 = tmp_src.path().join("partial");
        fs::create_dir_all(&src3).unwrap();
        fs::write(src3.join("alpha.pt"), [0x50, 0x4b, 0x03, 0x04]).unwrap();
        let tmp_models3 = tempfile::tempdir().unwrap();
        assert!(import_local_files(&bundle, tmp_models3.path(), &src3).is_err());
        assert!(!tmp_models3.path().join("demo/voices/alpha.pt").exists());
    }


    #[test]
    fn offline_import_maps_hf_gguf_filenames_to_local_model_gguf() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("hf-files");
        std::fs::create_dir_all(&src).unwrap();
        let models_root = tmp.path().join("models");

        // Simulate a user downloading the real GGUF & JSON files from Hugging Face with their original names:
        // `whisper-small-q8_0.gguf` (Candle gguf format = starts with "GGUF") + config.json + tokenizer.json.
        let gguf_data = {
            let mut v = b"GGUF".to_vec();
            v.extend_from_slice(&[3, 0, 0, 0]); // GGUF version 3 header bytes for magic check
            v
        };
        let cfg_json = br#"{"num_mel_bins":80,"vocab_size":51865}"#;
        let tok_json = br#"{"version":"1.0"}"#;
        std::fs::write(src.join("whisper-small-q8_0.gguf"), &gguf_data).unwrap();
        std::fs::write(src.join("config.json"), cfg_json).unwrap();
        std::fs::write(src.join("tokenizer.json"), tok_json).unwrap();

        let b = ModelBundle {
            id: "stt-small-multi".into(),
            label: "test bilingual small".into(),
            dir_name: "stt-small-multi",
            files: vec![
                ModelFileSpec {
                    repo: "oxide-lab/whisper-small-GGUF".into(),
                    revision: "0".repeat(40),
                    remote: "whisper-small-q8_0.gguf".into(),
                    local_rel: "model.gguf".into(),
                    expected_size: gguf_data.len() as u64,
                    sha256: sha256_bytes(&gguf_data),
                    kind: FileKind::Gguf,
                },
                ModelFileSpec {
                    repo: "openai/whisper-small".into(),
                    revision: "0".repeat(40),
                    remote: "config.json".into(),
                    local_rel: "config.json".into(),
                    expected_size: cfg_json.len() as u64,
                    sha256: sha256_bytes(cfg_json),
                    kind: FileKind::Json,
                },
                ModelFileSpec {
                    repo: "openai/whisper-small".into(),
                    revision: "0".repeat(40),
                    remote: "tokenizer.json".into(),
                    local_rel: "tokenizer.json".into(),
                    expected_size: tok_json.len() as u64,
                    sha256: sha256_bytes(tok_json),
                    kind: FileKind::Json,
                },
            ],
        };
        // Drop a decoy wrong-size model.gguf (like a tiny.en GGUF) into the same folder:
        // exact-size matching must STILL pick whisper-small-q8_0.gguf (258-byte exact) and never the decoy!
        std::fs::write(src.join("model.gguf"), b"GGUF-decoy-wrong-size").unwrap();
        assert_eq!(find_source_file(&b, &b.files[0], &src), Some(src.join("whisper-small-q8_0.gguf")));

        let n = import_local_files(&b, &models_root, &src).unwrap();
        assert_eq!(n, 3);
        assert!(b.dir(&models_root).join("model.gguf").is_file());
        assert!(!b.dir(&models_root).join("whisper-small-q8_0.gguf").exists());
        // Honest rule: import never fakes `.verified` markers.
        assert!(!verified_marker(&b.dir(&models_root).join("model.gguf")).exists());
    }
}
