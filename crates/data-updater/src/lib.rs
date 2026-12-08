pub mod runtime_bundle;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_types::{AssetSyncResult, AssetSyncStatus};

pub use runtime_bundle::{
    local_core_payload_hash, recover_runtime_update, run_runtime_update, run_runtime_update_if,
    seed_bundled_data, MetaEndpointNotFound,
};

/// Local user-state files stored in `data/` that remote updates must never overwrite.
pub const USER_PRIVATE_FILES: &[&str] = &[
    "user_settings.json",
    "overlay_layout.json",
    "main_window.json",
    "player_markers.json",
    "player_encounters.json",
    "augment_offer_stats.json",
    "match_offer_logs.json",
];

pub fn is_user_private_file(name: &str) -> bool {
    USER_PRIVATE_FILES
        .iter()
        .any(|file| file.eq_ignore_ascii_case(name))
}

/// Required model artifacts for full Chinese + neural card detection OCR.
pub const REQUIRED_MODEL_FILES: &[&str] = &[
    "ch_PP-OCRv4_rec_int8.onnx",
    "ppocr_keys_v1.txt",
    "own-card-detector.onnx",
    "own-card-detector.json",
];

/// Optional extra language/v5 model artifacts fetched when present remotely.
pub const OPTIONAL_MODEL_FILES: &[&str] = &[
    "PP-OCRv5_mobile_rec.onnx",
    "PP-OCRv5_mobile_rec_keys.txt",
    "korean_PP-OCRv5_mobile_rec.onnx",
    "korean_PP-OCRv5_mobile_rec_keys.txt",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestReport {
    pub version: String,
    pub report_date: String,
    pub expected_files: usize,
    pub present_files: usize,
    pub missing_files: Vec<String>,
    pub manifest_sha256: String,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn verify_manifest(data_dir: &Path) -> Result<ManifestReport> {
    let manifest_path = data_dir.join("manifest.json");
    let raw = fs::read(&manifest_path)?;
    let manifest_sha256 = sha256_hex(&raw);
    let json: serde_json::Value = serde_json::from_slice(&raw)?;

    let version = json
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let report_date = json
        .get("report_date")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();

    let files = extract_manifest_files(&json);

    let mut missing_files = Vec::new();
    let mut present_files = 0usize;
    for f in files.iter().filter(|name| !is_user_private_file(name)) {
        if data_dir.join(f).exists() {
            present_files += 1;
        } else {
            missing_files.push(f.clone());
        }
    }

    Ok(ManifestReport {
        version,
        report_date,
        expected_files: present_files + missing_files.len(),
        present_files,
        missing_files,
        manifest_sha256,
    })
}

fn extract_manifest_files(json: &serde_json::Value) -> Vec<String> {
    json.get("files")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn extract_manifest_hashes(json: &serde_json::Value) -> HashMap<String, String> {
    json.get("hashes")
        .or_else(|| json.get("file_hashes"))
        .and_then(|v| v.as_object())
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_lowercase())))
                .collect()
        })
        .unwrap_or_default()
}

fn extract_manifest_models(json: &serde_json::Value) -> Vec<String> {
    let listed: Vec<String> = json
        .get("models")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    if !listed.is_empty() {
        return listed;
    }
    REQUIRED_MODEL_FILES
        .iter()
        .chain(OPTIONAL_MODEL_FILES.iter())
        .map(|s| s.to_string())
        .collect()
}

/// Inspect local `data/` and `models/` readiness for offline recommendations and OCR.
pub fn inspect_asset_status(data_dir: &Path, model_dir: &Path) -> AssetSyncStatus {
    let report = verify_manifest(data_dir).ok();
    let (patch, report_date, expected_data_files, present_data_files, missing_data_files) =
        match report {
            Some(r) => (
                r.version,
                r.report_date,
                r.expected_files,
                r.present_files,
                r.missing_files,
            ),
            None => (
                "missing".to_string(),
                "unknown".to_string(),
                1,
                0,
                vec!["manifest.json".to_string()],
            ),
        };

    let mut missing_model_files = Vec::new();
    let mut present_model_files = 0usize;
    for name in REQUIRED_MODEL_FILES {
        if model_dir.join(name).is_file() {
            present_model_files += 1;
        } else {
            missing_model_files.push((*name).to_string());
        }
    }

    let ready_for_offline = expected_data_files > 0
        && missing_data_files.is_empty()
        && data_dir.join("champions.json").is_file();
    let ready_for_ocr = missing_model_files.is_empty();

    AssetSyncStatus {
        patch,
        report_date,
        data_dir: data_dir.display().to_string(),
        model_dir: model_dir.display().to_string(),
        expected_data_files,
        present_data_files,
        missing_data_files,
        expected_model_files: REQUIRED_MODEL_FILES.len(),
        present_model_files,
        missing_model_files,
        ready_for_offline,
        ready_for_ocr,
    }
}

/// True only for plain file names: no separators, no `..`, no drive letters.
/// Anything else could make `dir.join(name)` escape the target directory
/// (e.g. absolute paths, `C:\…`, `../x`).
fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.is_ascii()
        && !name.ends_with(['.', ' '])
        && !name
            .bytes()
            .any(|byte| byte.is_ascii_control() || b"<>\"|?*".contains(&byte))
        && !is_windows_device_name(name)
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && Path::new(name).file_name().and_then(|n| n.to_str()) == Some(name)
}

fn is_windows_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_extension("download.tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, dest)?;
    Ok(())
}

fn file_matches_hash(path: &Path, expected_hash: Option<&str>) -> bool {
    if !path.is_file() {
        return false;
    }
    let Some(expected) = expected_hash else {
        return fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false);
    };
    fs::read(path)
        .map(|bytes| sha256_hex(&bytes).eq_ignore_ascii_case(expected))
        .unwrap_or(false)
}

async fn fetch_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|_| anyhow!("网络连接异常"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!("数据服务响应异常 (HTTP {status})"));
    }
    Ok(resp.bytes().await?.to_vec())
}

/// Synchronize data JSONs and ONNX models from a remote static mirror / release URL.
///
/// Accepts either:
/// - `<base_url>/manifest.json` (flat layout, files at `<base_url>/<file>` and models at `<base_url>/models/<file>`)
/// - `<base_url>/data/manifest.json` (repo/release layout, files at `<base_url>/data/<file>` and models at `<base_url>/models/<file>`)
pub async fn sync_remote_assets(
    base_url: &str,
    data_dir: &Path,
    model_dir: &Path,
    include_models: bool,
) -> Result<AssetSyncResult> {
    sync_remote_assets_if(base_url, data_dir, model_dir, include_models, || true).await
}

struct LegacyStaging(PathBuf);

impl Drop for LegacyStaging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub async fn sync_remote_assets_if(
    base_url: &str,
    data_dir: &Path,
    model_dir: &Path,
    include_models: bool,
    can_install: impl FnOnce() -> bool,
) -> Result<AssetSyncResult> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(anyhow!("暂未配置数据更新服务，请稍后重试"));
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;
    let (manifest_bytes, data_base) =
        match fetch_bytes(&client, &format!("{trimmed}/data/manifest.json")).await {
            Ok(bytes) => (bytes, format!("{trimmed}/data")),
            Err(_) => {
                let bytes = fetch_bytes(&client, &format!("{trimmed}/manifest.json")).await?;
                (bytes, trimmed.to_string())
            }
        };
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| anyhow!("远程 manifest.json 解析失败: {e}"))?;
    let hashes = extract_manifest_hashes(&manifest);
    let mut names = HashSet::new();
    let mut install = Vec::new();
    for name in extract_manifest_files(&manifest) {
        if name == "manifest.json" || is_user_private_file(&name) {
            continue;
        }
        if !runtime_bundle::is_runtime_file_name(&name) || !names.insert(name.to_ascii_lowercase())
        {
            return Err(anyhow!("远程数据清单包含非法或重复的文件名: {name}"));
        }
        install.push(name);
    }
    if install.is_empty() {
        return Err(anyhow!("远程数据清单没有可同步的文件"));
    }

    fs::create_dir_all(data_dir)?;
    let lock = runtime_bundle::lock_data_dir(data_dir)?;
    runtime_bundle::recover_pending(data_dir)?;
    let staging = LegacyStaging(runtime_bundle::create_staging_dir(data_dir)?);
    let mut downloaded_data_files = Vec::new();
    let mut failed_files = Vec::new();
    let mut skipped_files = 0;
    for name in &install {
        let local = data_dir.join(name);
        let expected = hashes.get(name).map(String::as_str);
        if expected.is_some() && file_matches_hash(&local, expected) {
            fs::copy(&local, staging.0.join(name))?;
            skipped_files += 1;
            continue;
        }

        let url = format!("{data_base}/{name}");
        match fetch_bytes(&client, &url).await {
            Ok(bytes)
                if expected.is_none_or(|hash| sha256_hex(&bytes).eq_ignore_ascii_case(hash)) =>
            {
                fs::write(staging.0.join(name), bytes)?;
                downloaded_data_files.push(name.clone());
            }
            Ok(_) => failed_files.push(format!("{name} (sha256 mismatch)")),
            Err(err) => failed_files.push(format!("{name}: {err}")),
        }
    }

    if failed_files.is_empty() {
        let manifest_changed = fs::read(data_dir.join("manifest.json")).ok().as_deref()
            != Some(manifest_bytes.as_slice());
        if manifest_changed || !downloaded_data_files.is_empty() {
            if !can_install() {
                return Err(anyhow!("对局进行中，请在对局结束后更新数据"));
            }
            fs::write(staging.0.join("manifest.json"), &manifest_bytes)?;
            install.push("manifest.json".to_string());
            // Legacy mirrors can carry a subset of locally bundled data.
            runtime_bundle::commit_staged(data_dir, &staging.0, &install, false)?;
            if downloaded_data_files.is_empty() {
                downloaded_data_files.push("manifest.json".to_string());
            }
        }
    } else {
        downloaded_data_files.clear();
    }
    drop(staging);
    drop(lock);

    let downloaded_model_files = if include_models {
        let (downloaded, mut model_errors, skipped) =
            sync_model_files(&client, &format!("{trimmed}/models"), model_dir, &manifest).await?;
        failed_files.append(&mut model_errors);
        skipped_files += skipped;
        downloaded
    } else {
        Vec::new()
    };
    let status = inspect_asset_status(data_dir, model_dir);
    Ok(AssetSyncResult {
        source_url: String::new(),
        patch: status.patch.clone(),
        report_date: status.report_date.clone(),
        downloaded_data_files,
        downloaded_model_files,
        skipped_files,
        failed_files,
        status,
    })
}

/// Download any missing required/listed OCR model files from `<base_url>/models/<name>`.
/// Returns `(downloaded_models, failed_models, skipped_models)`.
pub async fn sync_missing_models(
    base_url: &str,
    data_dir: &Path,
    model_dir: &Path,
) -> Result<(Vec<String>, Vec<String>, usize)> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok((Vec::new(), Vec::new(), 0));
    }

    let manifest_json: serde_json::Value = fs::read(data_dir.join("manifest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(serde_json::Value::Null);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;
    sync_model_files(
        &client,
        &format!("{trimmed}/models"),
        model_dir,
        &manifest_json,
    )
    .await
}

async fn sync_model_files(
    client: &reqwest::Client,
    model_base: &str,
    model_dir: &Path,
    manifest_json: &serde_json::Value,
) -> Result<(Vec<String>, Vec<String>, usize)> {
    let model_hashes: HashMap<String, String> = manifest_json
        .get("model_hashes")
        .and_then(|v| v.as_object())
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_lowercase())))
                .collect()
        })
        .unwrap_or_default();

    let candidates = extract_manifest_models(manifest_json);
    let mut missing = Vec::new();
    let mut skipped = 0usize;
    for model_name in candidates {
        if !is_safe_file_name(&model_name) {
            continue;
        }
        let dest = model_dir.join(&model_name);
        let expected_hash = model_hashes.get(&model_name).map(String::as_str);
        if file_matches_hash(&dest, expected_hash) {
            skipped += 1;
        } else {
            missing.push(model_name);
        }
    }
    if missing.is_empty() {
        return Ok((Vec::new(), Vec::new(), skipped));
    }

    fs::create_dir_all(model_dir)?;
    let mut downloaded = Vec::new();
    let mut failed = Vec::new();

    for model_name in missing {
        let dest = model_dir.join(&model_name);
        let expected_hash = model_hashes.get(&model_name).map(String::as_str);
        let is_required = REQUIRED_MODEL_FILES.contains(&model_name.as_str());
        let url = format!("{model_base}/{model_name}");
        match fetch_bytes(client, &url).await {
            Ok(bytes) => {
                if let Some(exp) = expected_hash {
                    if !sha256_hex(&bytes).eq_ignore_ascii_case(exp) {
                        failed.push(format!("models/{model_name} (sha256 mismatch)"));
                        continue;
                    }
                }
                if let Err(err) = write_atomic(&dest, &bytes) {
                    if is_required {
                        failed.push(format!("models/{model_name}: {err}"));
                    }
                    continue;
                }
                downloaded.push(model_name);
            }
            Err(err) => {
                if is_required {
                    failed.push(format!("models/{model_name}: {err}"));
                }
            }
        }
    }

    Ok((downloaded, failed, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn rejects_unsafe_manifest_file_names() {
        assert!(is_safe_file_name("champions.json"));
        assert!(is_safe_file_name("ch_PP-OCRv4_rec_int8.onnx"));
        assert!(!is_safe_file_name("../evil.json"));
        assert!(!is_safe_file_name("..\\evil.json"));
        assert!(!is_safe_file_name("/etc/passwd"));
        assert!(!is_safe_file_name("\\server\\share"));
        assert!(!is_safe_file_name("C:\\Windows\\x.dll"));
        assert!(!is_safe_file_name("sub/dir.json"));
        assert!(!is_safe_file_name("sub\\dir.json"));
        assert!(!is_safe_file_name(""));
    }

    #[test]
    fn verifies_workspace_data_manifest() {
        let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap()
            .join("data");
        if !data_dir.join("manifest.json").exists() {
            // `/data/` is gitignored in CI; verify with a synthetic temp manifest instead.
            let tmp_dir = std::env::temp_dir().join("hexbox_manifest_test");
            let _ = fs::create_dir_all(&tmp_dir);
            fs::write(tmp_dir.join("sample.json"), b"{}").expect("write sample");
            fs::write(
                tmp_dir.join("manifest.json"),
                br#"{"version":"16.22","report_date":"2026-11-09","files":["sample.json"]}"#,
            )
            .expect("write manifest");
            let report = verify_manifest(&tmp_dir).expect("verify synthetic manifest");
            assert_eq!(report.expected_files, 1);
            assert_eq!(report.present_files, 1);
            assert!(report.missing_files.is_empty());
            let _ = fs::remove_dir_all(&tmp_dir);
            return;
        }
        let report = verify_manifest(&data_dir).expect("verify manifest");
        assert!(report.expected_files > 0);
        assert_eq!(report.present_files, report.expected_files);
        assert!(report.missing_files.is_empty());
    }

    #[tokio::test]
    async fn syncs_remote_manifest_data_and_models_with_sha256_check() {
        let champs_bytes = r#"[{"id":"22","hero":"寒冰射手"}]"#.as_bytes().to_vec();
        let champs_hash = sha256_hex(&champs_bytes);
        let model_bytes = b"fake-onnx-model".to_vec();
        let model_hash = sha256_hex(&model_bytes);
        let manifest_body = serde_json::json!({
            "version": "16.24",
            "report_date": "2026-11-25",
            "files": ["champions.json"],
            "hashes": { "champions.json": champs_hash },
            "models": ["ch_PP-OCRv4_rec_int8.onnx"],
            "model_hashes": { "ch_PP-OCRv4_rec_int8.onnx": model_hash }
        })
        .to_string()
        .into_bytes();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let new_champs = br#"[{"id":"1","hero":"Test champion"}]"#.to_vec();
        let partial_manifest = serde_json::json!({
            "version": "16.25",
            "files": ["champions.json", "augments_full.json"],
            "hashes": { "champions.json": sha256_hex(&new_champs) }
        })
        .to_string();
        let manifest_only = serde_json::json!({
            "version": "16.26",
            "files": ["champions.json"],
            "hashes": { "champions.json": sha256_hex(&champs_bytes) }
        })
        .to_string();
        let routes: HashMap<String, Vec<u8>> = HashMap::from([
            (
                "/partial/data/manifest.json".to_string(),
                partial_manifest.into_bytes(),
            ),
            ("/partial/data/champions.json".to_string(), new_champs),
            (
                "/manifest-only/data/manifest.json".to_string(),
                manifest_only.into_bytes(),
            ),
            ("/data/manifest.json".to_string(), manifest_body),
            ("/data/champions.json".to_string(), champs_bytes.clone()),
            ("/models/ch_PP-OCRv4_rec_int8.onnx".to_string(), model_bytes),
        ]);

        let server = tokio::spawn(async move {
            for _ in 0..12 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some(body) = routes.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                } else {
                    let _ = socket
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            }
        });

        let root = std::env::temp_dir().join(format!(
            "hexbox_sync_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data_dir = root.join("data");
        let model_dir = root.join("models");

        let res = sync_remote_assets(&format!("http://{addr}"), &data_dir, &model_dir, true)
            .await
            .expect("sync remote assets");
        assert_eq!(res.patch, "16.24");
        assert_eq!(res.downloaded_data_files, vec!["champions.json"]);
        assert_eq!(
            res.downloaded_model_files,
            vec!["ch_PP-OCRv4_rec_int8.onnx"]
        );
        assert!(res.failed_files.is_empty());
        assert!(data_dir.join("champions.json").exists());
        assert!(model_dir.join("ch_PP-OCRv4_rec_int8.onnx").exists());

        // Second sync should skip unchanged files via hash check.
        let res2 = sync_remote_assets(&format!("http://{addr}"), &data_dir, &model_dir, true)
            .await
            .expect("second sync skips");
        assert!(res2.downloaded_data_files.is_empty());
        assert!(res2.downloaded_model_files.is_empty());
        assert_eq!(res2.skipped_files, 2);

        let partial = sync_remote_assets(
            &format!("http://{addr}/partial"),
            &data_dir,
            &model_dir,
            false,
        )
        .await
        .expect("report uninstalled partial mirror without changing local data");
        assert_eq!(partial.patch, "16.24");
        assert!(partial.downloaded_data_files.is_empty());
        assert_eq!(partial.failed_files.len(), 1);
        assert_eq!(
            fs::read(data_dir.join("champions.json")).unwrap(),
            champs_bytes
        );

        let metadata = sync_remote_assets(
            &format!("http://{addr}/manifest-only"),
            &data_dir,
            &model_dir,
            false,
        )
        .await
        .expect("install updated metadata for unchanged files");
        assert_eq!(metadata.patch, "16.26");
        assert_eq!(metadata.downloaded_data_files, vec!["manifest.json"]);

        server.abort();
        let _ = fs::remove_dir_all(&root);
    }
}
