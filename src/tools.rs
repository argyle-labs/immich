use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use plugin_toolkit::prelude::*;

use crate::api::{CheckItem, CheckResult, Immich};
use crate::scan;

const CHECK_BATCH: usize = 1000;
const DEFAULT_HASH_CONCURRENCY: usize = 4;
const DEFAULT_MAX_FILES: usize = 100_000;
const MAX_SCAN_TIMEOUT_SECS: u64 = 3600;
const DEFAULT_TRASH_LIMIT: usize = 10_000;

#[orca::object(args)]
pub struct ImmichEndpointArgs {
    #[orca(description = "Immich instance name.")]
    #[arg(long)]
    pub name: String,
}

#[orca::object(eq)]
pub struct AssetStatsReport {
    pub images: u64,
    pub videos: u64,
    pub total: u64,
    pub trashed_images: u64,
    pub trashed_videos: u64,
    pub trashed_total: u64,
}

#[orca::tool(
    id = "01a26803-a001-7022-8b84-8cc8e783840d",
    domain = "immich",
    verb = "assets.stats",
    role = "read",
    description = "Asset counts owned by the API key's user, active and trashed."
)]
async fn immich_assets_stats(args: ImmichEndpointArgs, _ctx: &ToolCtx) -> Result<AssetStatsReport> {
    let c = crate::instance::connect(&args.name)?;
    let active = c.asset_statistics(false).await?;
    let trashed = c.asset_statistics(true).await?;
    Ok(AssetStatsReport {
        images: active.images,
        videos: active.videos,
        total: active.total,
        trashed_images: trashed.images,
        trashed_videos: trashed.videos,
        trashed_total: trashed.total,
    })
}

#[orca::object(eq)]
pub struct TrashedAsset {
    pub id: String,
    pub original_file_name: String,
    pub original_path: Option<String>,
    pub owner_id: Option<String>,
    #[orca(description = "Base64 SHA1, as Immich reports it.")]
    pub checksum: String,
    pub updated_at: Option<String>,
}

#[orca::object(eq)]
pub struct TrashList {
    pub count: usize,
    pub truncated: bool,
    pub assets: Vec<TrashedAsset>,
}

#[orca::object(args)]
pub struct TrashListArgs {
    #[orca(description = "Immich instance name.")]
    #[arg(long)]
    pub name: String,
    #[orca(description = "Maximum assets returned. Default 10000.")]
    #[arg(long)]
    pub limit: Option<usize>,
}

#[orca::tool(
    id = "01a26803-a001-70e6-ad40-3de4fe28e89d",
    domain = "immich",
    verb = "trash.list",
    role = "read",
    description = "Trashed assets visible to the API key's user (excludes locked-folder assets)."
)]
async fn immich_trash_list(args: TrashListArgs, _ctx: &ToolCtx) -> Result<TrashList> {
    let limit = args.limit.unwrap_or(DEFAULT_TRASH_LIMIT);
    let (raw, truncated) = crate::instance::connect(&args.name)?
        .trashed_assets(limit)
        .await?;
    let assets: Vec<TrashedAsset> = raw
        .into_iter()
        .map(|a| TrashedAsset {
            id: a.id,
            original_file_name: a.original_file_name,
            original_path: a.original_path,
            owner_id: a.owner_id,
            checksum: a.checksum,
            updated_at: a.updated_at,
        })
        .collect();
    Ok(TrashList {
        count: assets.len(),
        truncated,
        assets,
    })
}

#[orca::object(eq)]
pub struct CheckInput {
    #[orca(description = "Caller identifier (path or id) echoed back in the report.")]
    pub id: String,
    #[orca(description = "SHA1 of the file, hex or base64.")]
    pub sha1: String,
}

pub fn parse_check_input(s: &str) -> std::result::Result<CheckInput, String> {
    let t = s.trim();
    if t.starts_with('{') {
        return serde_json::from_str(t).map_err(|e| format!("item {t}: {e}"));
    }
    match t.rsplit_once('=') {
        Some((id, sha1)) if !id.is_empty() && !sha1.is_empty() => Ok(CheckInput {
            id: id.into(),
            sha1: sha1.into(),
        }),
        _ => Err(format!("item '{t}': expected <id>=<sha1> or a JSON object")),
    }
}

#[orca::object(args)]
pub struct AssetsCheckArgs {
    #[orca(description = "Immich instance name.")]
    #[arg(long)]
    pub name: String,
    #[orca(description = "Precomputed `<id>=<sha1>` or `{\"id\":..,\"sha1\":..}`. Repeatable.")]
    #[arg(long = "item", value_parser = parse_check_input, action = clap::ArgAction::Append)]
    #[orca(default)]
    pub items: Vec<CheckInput>,
}

#[orca::object(args)]
pub struct AssetsScanArgs {
    #[orca(description = "Immich instance name.")]
    #[arg(long)]
    pub name: String,
    #[orca(description = "Directory on this member under one of the instance's `scan_roots`.")]
    #[arg(long)]
    pub path: String,
    #[orca(description = "Files hashed in parallel, 1-16. Default 4.")]
    #[arg(long)]
    pub concurrency: Option<usize>,
    #[orca(description = "Maximum files walked, up to 1000000. Default 100000.")]
    #[arg(long)]
    pub max_files: Option<usize>,
    #[orca(description = "Overall time budget in seconds, up to 3600. Default 3600.")]
    #[arg(long)]
    pub timeout_secs: Option<u64>,
}

#[orca::object(eq)]
pub struct PresentAsset {
    pub id: String,
    pub sha1: String,
    pub asset_id: String,
    pub trashed: bool,
}

#[orca::object(eq)]
pub struct ImmichCheckFailure {
    pub id: String,
    pub error: String,
}

#[orca::object(eq)]
pub struct AssetsCheckReport {
    pub checked: usize,
    pub present_count: usize,
    pub trashed_count: usize,
    pub missing_count: usize,
    pub truncated: bool,
    pub present: Vec<PresentAsset>,
    pub missing: Vec<CheckInput>,
    pub failures: Vec<ImmichCheckFailure>,
}

pub fn classify(inputs: &[CheckInput], results: Vec<CheckResult>) -> AssetsCheckReport {
    let by_id: std::collections::HashMap<String, CheckResult> =
        results.into_iter().map(|r| (r.id.clone(), r)).collect();
    let mut present = Vec::new();
    let mut missing = Vec::new();
    let mut failures = Vec::new();
    for input in inputs {
        match by_id.get(&input.id) {
            Some(r) if r.reason.as_deref() == Some("duplicate") => present.push(PresentAsset {
                id: input.id.clone(),
                sha1: input.sha1.clone(),
                asset_id: r.asset_id.clone().unwrap_or_default(),
                trashed: r.is_trashed.unwrap_or(false),
            }),
            Some(r) if r.action == "accept" => missing.push(input.clone()),
            Some(r) => failures.push(ImmichCheckFailure {
                id: input.id.clone(),
                error: format!("{} {}", r.action, r.reason.as_deref().unwrap_or("")),
            }),
            None => failures.push(ImmichCheckFailure {
                id: input.id.clone(),
                error: "no result returned".into(),
            }),
        }
    }
    AssetsCheckReport {
        checked: inputs.len(),
        present_count: present.len(),
        trashed_count: present.iter().filter(|p| p.trashed).count(),
        missing_count: missing.len(),
        truncated: false,
        present,
        missing,
        failures,
    }
}

pub async fn check(c: &Immich, inputs: &[CheckInput]) -> Result<AssetsCheckReport> {
    let mut results = Vec::with_capacity(inputs.len());
    for chunk in inputs.chunks(CHECK_BATCH) {
        let items: Vec<CheckItem> = chunk
            .iter()
            .map(|i| CheckItem {
                id: i.id.clone(),
                checksum: i.sha1.clone(),
            })
            .collect();
        results.extend(c.bulk_upload_check(&items).await?);
    }
    Ok(classify(inputs, results))
}

pub fn reject_duplicate_ids(inputs: &[CheckInput]) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for i in inputs {
        if !seen.insert(i.id.as_str()) {
            bail!("duplicate item id '{}'", i.id);
        }
    }
    Ok(())
}

#[orca::tool(
    id = "01a26803-a001-79fa-8d69-04ac6182ce0c",
    domain = "immich",
    verb = "assets.check",
    role = "read",
    description = "Which items are already in Immich, by SHA1, flagging those only present in trash."
)]
async fn immich_assets_check(args: AssetsCheckArgs, _ctx: &ToolCtx) -> Result<AssetsCheckReport> {
    if args.items.is_empty() {
        bail!("pass at least one --item");
    }
    reject_duplicate_ids(&args.items)?;
    check(&crate::instance::connect(&args.name)?, &args.items).await
}

async fn run_scan(args: AssetsScanArgs, cancel: scan::Cancel) -> Result<AssetsCheckReport> {
    let instance = crate::instance::require(&args.name)?;
    let roots = scan::parse_roots(&instance.config.scan_roots).map_err(|e| anyhow!(e))?;
    let target = scan::resolve_scan_root(Path::new(&args.path), &roots).map_err(|e| anyhow!(e))?;
    let lock = Arc::new(scan::ScanLock::acquire().ok_or_else(|| anyhow!("scan in progress"))?);
    let root_fd = Arc::new(target.open().map_err(|_| anyhow!(scan::OUTSIDE_ROOTS))?);
    let root = target.path();
    let max_files = args
        .max_files
        .unwrap_or(DEFAULT_MAX_FILES)
        .min(scan::MAX_FILES_CAP);
    let (walk_fd, walk_cancel, walk_lock) = (root_fd.clone(), cancel.clone(), lock.clone());
    let walk = tokio::task::spawn_blocking(move || {
        let _lock = walk_lock;
        scan::walk_media(&walk_fd, max_files, scan::MAX_ENTRIES, &walk_cancel)
    })
    .await?;
    if walk.cancelled {
        bail!("scan cancelled");
    }
    let id_of = |rel: &Path| root.join(rel).display().to_string();
    let mut failures: Vec<ImmichCheckFailure> = walk
        .failures
        .iter()
        .map(|(p, error)| ImmichCheckFailure {
            id: id_of(p),
            error: error.clone(),
        })
        .collect();
    let concurrency = args.concurrency.unwrap_or(DEFAULT_HASH_CONCURRENCY);
    let mut inputs = Vec::new();
    for (rel, hashed) in
        scan::hash_all(root_fd, walk.files, concurrency, cancel.clone(), lock).await
    {
        let id = id_of(&rel);
        match hashed {
            Ok(sha1) => inputs.push(CheckInput { id, sha1 }),
            Err(error) => failures.push(ImmichCheckFailure { id, error }),
        }
    }
    if cancel.is_cancelled() {
        bail!("scan cancelled");
    }
    let mut report = check(&crate::instance::connect_to(&instance)?, &inputs).await?;
    report.failures.extend(failures);
    report.truncated = walk.truncated;
    Ok(report)
}

#[orca::tool(
    id = "01a26803-a001-7668-99c9-bbe7fe2730b7",
    domain = "immich",
    verb = "assets.scan",
    role = "admin",
    description = "Walk a member directory, hash media, and check which files are already in Immich."
)]
async fn immich_assets_scan(args: AssetsScanArgs, _ctx: &ToolCtx) -> Result<AssetsCheckReport> {
    let cancel = scan::Cancel::default();
    let _guard = scan::CancelOnDrop(cancel.clone());
    let secs = args
        .timeout_secs
        .unwrap_or(MAX_SCAN_TIMEOUT_SECS)
        .min(MAX_SCAN_TIMEOUT_SECS);
    plugin_toolkit::time::timeout(Duration::from_secs(secs), run_scan(args, cancel))
        .await
        .ok_or_else(|| anyhow!("immich.assets.scan exceeded {secs}s"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(id: &str, action: &str, reason: Option<&str>, trashed: Option<bool>) -> CheckResult {
        CheckResult {
            id: id.into(),
            action: action.into(),
            reason: reason.map(Into::into),
            asset_id: reason.map(|_| format!("asset-{id}")),
            is_trashed: trashed,
        }
    }

    fn input(id: &str) -> CheckInput {
        CheckInput {
            id: id.into(),
            sha1: format!("sha-{id}"),
        }
    }

    #[test]
    fn classify_splits_present_trashed_missing() {
        let inputs = [input("a"), input("b"), input("c"), input("d")];
        let report = classify(
            &inputs,
            vec![
                result("a", "reject", Some("duplicate"), Some(false)),
                result("b", "reject", Some("duplicate"), Some(true)),
                result("c", "accept", None, None),
            ],
        );
        assert_eq!(report.checked, 4);
        assert_eq!(report.present_count, 2);
        assert_eq!(report.trashed_count, 1);
        assert_eq!(report.missing_count, 1);
        assert_eq!(report.present[1].asset_id, "asset-b");
        assert_eq!(report.missing[0].id, "c");
        assert_eq!(report.failures[0].id, "d");
    }

    #[test]
    fn duplicate_ids_rejected() {
        assert!(reject_duplicate_ids(&[input("a"), input("b")]).is_ok());
        assert!(reject_duplicate_ids(&[input("a"), input("a")]).is_err());
    }

    #[test]
    fn parse_check_input_accepts_pair_and_json() {
        assert_eq!(parse_check_input("x/a=b.jpg=ff").unwrap().sha1, "ff");
        assert_eq!(
            parse_check_input(r#"{"id":"a","sha1":"ff"}"#).unwrap().id,
            "a"
        );
        assert!(parse_check_input("nope").is_err());
    }

    #[test]
    fn check_batches_requests() {
        use crate::testing::{block, serve, Reply};
        let calls = serve(
            |_, _, body| {
                let results: Vec<serde_json::Value> = body["assets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| serde_json::json!({"id": a["id"], "action": "accept"}))
                    .collect();
                Reply::ok(serde_json::json!({"results": results}))
            },
            || {
                let inputs: Vec<CheckInput> = (0..CHECK_BATCH + 1)
                    .map(|i| input(&i.to_string()))
                    .collect();
                let report =
                    block(check(&Immich::new("http://immich.test", "k"), &inputs)).unwrap();
                assert_eq!(report.missing_count, CHECK_BATCH + 1);
            },
        );
        assert_eq!(calls.len(), 2);
    }
}
