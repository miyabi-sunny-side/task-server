use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde_norway::Value as YamlValue;
use time::OffsetDateTime;

use crate::error::Error;
use crate::frontmatter::split_document;
use crate::store::{CreateInput, Status, Store, check_id, sanitize_slug};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub ideas: usize,
    pub draft: usize,
    pub ready: usize,
    pub wip: usize,
    pub blocked: usize,
    pub done: usize,
    pub skipped: usize,
}

/// One-time migration from the legacy `ledger/` directory (`tasks/`, `idea/`, `runs/`)
/// into a fresh folder-based task directory (`ideas/`, `draft/`, `ready/`, `wip/`, `blocked/`, `done/`).
/// Never modifies the source directory and refuses a non-empty destination.
pub fn migrate_legacy_ledger(source: &Path, dest: &Path) -> Result<MigrationReport, Error> {
    if !source.is_dir() {
        return Err(Error::Invalid(format!(
            "legacy ledger directory does not exist: {}",
            source.display()
        )));
    }
    if dest.exists() {
        let mut entries = fs::read_dir(dest)?;
        if entries.next().transpose()?.is_some() {
            return Err(Error::Conflict(format!(
                "destination directory must be empty: {}",
                dest.display()
            )));
        }
    }

    let runs = load_legacy_runs(&source.join("runs"))?;
    let raw_tasks = load_markdown_files(&source.join("tasks"))?;
    let raw_ideas = load_markdown_files(&source.join("idea"))?;

    let mut used_ids = HashSet::new();
    let mut id_map = HashMap::new();
    for (stem, text) in &raw_tasks {
        let canonical = split_document(text)
            .ok()
            .and_then(|doc| yaml_str(&doc.frontmatter, "id").map(str::to_owned))
            .unwrap_or_else(|| stem.clone());
        let new_id = allocate_id(&canonical, &mut used_ids);
        id_map.insert(canonical, new_id.clone());
        id_map.entry(stem.clone()).or_insert(new_id);
    }

    let store = Store::open(dest)?;
    let mut report = MigrationReport::default();

    for (stem, text) in raw_tasks {
        migrate_task(
            &store,
            &stem,
            &text,
            &id_map,
            &mut used_ids,
            &runs,
            &mut report,
        )?;
    }
    for (old_id, text) in raw_ideas {
        migrate_idea(&store, &old_id, &text, &mut used_ids, &mut report)?;
    }

    Ok(report)
}

fn migrate_task(
    store: &Store,
    old_id: &str,
    text: &str,
    id_map: &HashMap<String, String>,
    used_ids: &mut HashSet<String>,
    runs: &HashMap<u64, String>,
    report: &mut MigrationReport,
) -> Result<(), Error> {
    let Ok(doc) = split_document(text) else {
        report.skipped += 1;
        return Ok(());
    };
    let fm = &doc.frontmatter;
    let canonical_id = yaml_str(fm, "id").unwrap_or(old_id);
    let new_id = id_map
        .get(canonical_id)
        .or_else(|| id_map.get(old_id))
        .cloned()
        .unwrap_or_else(|| allocate_id(canonical_id, used_ids));

    let (status, mut tags) = classify_legacy_task(fm);
    if let Some(target) = yaml_str(fm, "execution_target")
        && !target.eq_ignore_ascii_case("agent-hub")
    {
        tags.push(target.to_ascii_lowercase());
    }
    if let Some(level) = yaml_str(fm, "release_level") {
        tags.push(format!("release:{}", level.to_ascii_lowercase()));
    }

    let title = yaml_str(fm, "title")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(old_id)
        .replace(['\r', '\n'], " ");
    let project = yaml_str(fm, "product_id").map(str::to_owned);
    let priority = yaml_i64(fm, "priority").unwrap_or(0);
    let mut depends_on = Vec::new();
    if let Some(dep) = yaml_str(fm, "depends_on") {
        let mapped = id_map
            .get(dep)
            .cloned()
            .unwrap_or_else(|| sanitize_fallback_id(dep));
        if mapped != new_id && check_id(&mapped).is_ok() {
            depends_on.push(mapped);
        }
    }

    let mut body = doc.body.trim_end().to_owned();
    if let Some(report_text) = collect_report_text(fm, runs) {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str("## 結果\n\n");
        body.push_str(report_text.trim());
    }

    let created = yaml_str(fm, "updated_at")
        .or_else(|| yaml_str(fm, "created_at"))
        .and_then(parse_rfc3339)
        .unwrap_or_else(OffsetDateTime::now_utc);

    store.create(
        CreateInput {
            id: Some(new_id),
            title,
            body,
            status,
            project,
            priority,
            depends_on,
            tags,
        },
        created,
    )?;
    count_status(report, status);
    Ok(())
}

fn classify_legacy_task(fm: &serde_norway::Mapping) -> (Status, Vec<String>) {
    let archived = yaml_bool(fm, "archived");
    let kind = yaml_str(fm, "kind");
    let raw_status = yaml_str(fm, "status").unwrap_or("draft");

    let mut tags = Vec::new();
    let status = if archived || kind.is_some_and(|k| k != "normal") {
        tags.push("legacy".to_owned());
        Status::Done
    } else {
        match raw_status {
            "draft" => Status::Draft,
            "ready" => Status::Ready,
            "wip" => Status::Wip,
            "blocked" => Status::Blocked,
            "cancelled" => {
                tags.push("cancelled".to_owned());
                Status::Done
            }
            "dropped" => {
                tags.push("dropped".to_owned());
                Status::Done
            }
            _ => Status::Done,
        }
    };
    (status, tags)
}

fn migrate_idea(
    store: &Store,
    old_id: &str,
    text: &str,
    used_ids: &mut HashSet<String>,
    report: &mut MigrationReport,
) -> Result<(), Error> {
    let Ok(doc) = split_document(text) else {
        report.skipped += 1;
        return Ok(());
    };
    let fm = &doc.frontmatter;
    let archived = yaml_bool(fm, "archived");
    let status = if archived {
        Status::Done
    } else {
        Status::Ideas
    };
    let mut tags = Vec::new();
    if archived {
        tags.push("idea-archived".to_owned());
    }
    let id = allocate_id(&format!("idea-{old_id}"), used_ids);
    let title = yaml_str(fm, "title")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(old_id)
        .replace(['\r', '\n'], " ");
    let project = yaml_str(fm, "product_id").map(str::to_owned);
    let updated = yaml_str(fm, "updated_at")
        .or_else(|| yaml_str(fm, "created_at"))
        .and_then(parse_rfc3339)
        .unwrap_or_else(OffsetDateTime::now_utc);

    store.create(
        CreateInput {
            id: Some(id),
            title,
            body: doc.body,
            status,
            project,
            priority: 0,
            depends_on: Vec::new(),
            tags,
        },
        updated,
    )?;
    count_status(report, status);
    Ok(())
}

fn load_legacy_runs(dir: &Path) -> Result<HashMap<u64, String>, Error> {
    let mut map = HashMap::new();
    if !dir.is_dir() {
        return Ok(map);
    }
    for (stem, text) in load_markdown_files(dir)? {
        let Ok(id) = stem.parse::<u64>() else {
            continue;
        };
        if let Ok(doc) = split_document(&text)
            && !doc.body.trim().is_empty()
        {
            map.insert(id, doc.body);
        }
    }
    Ok(map)
}

fn load_markdown_files(dir: &Path) -> Result<Vec<(String, String)>, Error> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<_> = fs::read_dir(dir)?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .collect();
    paths.sort();

    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let text = fs::read_to_string(&path)?;
        files.push((stem.to_owned(), text));
    }
    Ok(files)
}

fn collect_report_text(fm: &serde_norway::Mapping, runs: &HashMap<u64, String>) -> Option<String> {
    if let Some(run_id) = yaml_u64(fm, "report_id")
        && let Some(body) = runs.get(&run_id)
    {
        return Some(body.clone());
    }
    let mut parts = Vec::new();
    if let Some(summary) = yaml_str(fm, "summary") {
        parts.push(summary.to_owned());
    }
    if let Some(verification) = yaml_str(fm, "verification") {
        parts.push(verification.to_owned());
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

fn allocate_id(raw: &str, used: &mut HashSet<String>) -> String {
    let base = sanitize_fallback_id(raw);
    if used.insert(base.clone()) {
        return base;
    }
    let mut n = 2_u32;
    loop {
        let suffix = format!("-{n}");
        let prefix_len = 120_usize.saturating_sub(suffix.len());
        let prefix: String = base.chars().take(prefix_len).collect();
        let candidate = format!("{prefix}{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

fn sanitize_fallback_id(raw: &str) -> String {
    let candidate = raw.trim().to_ascii_lowercase();
    if check_id(&candidate).is_ok() {
        return candidate;
    }
    let slug = sanitize_slug(raw, 100);
    if !slug.is_empty() && check_id(&slug).is_ok() {
        slug
    } else {
        format!("task-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
    }
}

fn yaml_str<'a>(map: &'a serde_norway::Mapping, key: &str) -> Option<&'a str> {
    map.get(YamlValue::String(key.into()))
        .and_then(YamlValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn yaml_bool(map: &serde_norway::Mapping, key: &str) -> bool {
    map.get(YamlValue::String(key.into()))
        .and_then(YamlValue::as_bool)
        .unwrap_or(false)
}

fn yaml_i64(map: &serde_norway::Mapping, key: &str) -> Option<i64> {
    map.get(YamlValue::String(key.into()))
        .and_then(YamlValue::as_i64)
}

fn yaml_u64(map: &serde_norway::Mapping, key: &str) -> Option<u64> {
    map.get(YamlValue::String(key.into()))
        .and_then(YamlValue::as_u64)
}

fn parse_rfc3339(text: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()
}

fn count_status(report: &mut MigrationReport, status: Status) {
    match status {
        Status::Ideas => report.ideas += 1,
        Status::Draft => report.draft += 1,
        Status::Ready => report.ready += 1,
        Status::Wip => report.wip += 1,
        Status::Blocked => report.blocked += 1,
        Status::Done => report.done += 1,
    }
}
