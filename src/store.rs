use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use regex::RegexBuilder;
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use serde_norway::{Mapping, Value as YamlValue};
use time::{OffsetDateTime, macros::format_description};

use crate::clock::format_z;
use crate::error::Error;
use crate::frontmatter::{Document, join_document, split_document};

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ideas,
    Draft,
    Ready,
    Wip,
    Blocked,
    Done,
}

impl Status {
    pub const ALL: [Self; 6] = [
        Self::Ideas,
        Self::Draft,
        Self::Ready,
        Self::Wip,
        Self::Blocked,
        Self::Done,
    ];

    pub const ACTIVE: [Self; 4] = [Self::Draft, Self::Ready, Self::Wip, Self::Blocked];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ideas => "ideas",
            Self::Draft => "draft",
            Self::Ready => "ready",
            Self::Wip => "wip",
            Self::Blocked => "blocked",
            Self::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Result<Self, Error> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ideas" => Ok(Self::Ideas),
            "draft" => Ok(Self::Draft),
            "ready" => Ok(Self::Ready),
            "wip" => Ok(Self::Wip),
            "blocked" => Ok(Self::Blocked),
            "done" => Ok(Self::Done),
            other => Err(Error::Invalid(format!(
                "unknown status {other:?}; expected one of ideas, draft, ready, wip, blocked, done"
            ))),
        }
    }

    pub fn parse_filter(filter: &str) -> Result<Vec<Self>, Error> {
        let trimmed = filter.trim();
        if trimmed.is_empty() {
            return Err(Error::Invalid("status filter must not be blank".into()));
        }
        if trimmed.eq_ignore_ascii_case("all") {
            return Ok(Self::ALL.to_vec());
        }
        if trimmed.eq_ignore_ascii_case("active") {
            return Ok(Self::ACTIVE.to_vec());
        }
        let mut out = Vec::new();
        for part in trimmed.split(',') {
            let status = Self::parse(part)?;
            if !out.contains(&status) {
                out.push(status);
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StatusCounts {
    pub ideas: usize,
    pub draft: usize,
    pub ready: usize,
    pub wip: usize,
    pub blocked: usize,
    pub done: usize,
}

impl StatusCounts {
    fn increment(&mut self, status: Status) {
        match status {
            Status::Ideas => self.ideas += 1,
            Status::Draft => self.draft += 1,
            Status::Ready => self.ready += 1,
            Status::Wip => self.wip += 1,
            Status::Blocked => self.blocked += 1,
            Status::Done => self.done += 1,
        }
    }
}

#[derive(Clone, Debug)]
struct TaskRecord {
    id: String,
    status: Status,
    title: String,
    project: Option<String>,
    priority: i64,
    depends_on: Vec<String>,
    tags: Vec<String>,
    created_at: String,
    updated_at: String,
    extra: BTreeMap<String, YamlValue>,
    body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

#[derive(Clone, Debug)]
struct CachedEntry {
    stamp: FileStamp,
    record: TaskRecord,
}

#[derive(Default)]
struct Cache {
    by_path: HashMap<PathBuf, CachedEntry>,
    by_id: BTreeMap<String, PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskSummary {
    pub id: String,
    pub status: Status,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub priority: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unresolved_depends_on: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskView {
    pub id: String,
    pub status: Status,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub priority: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unresolved_depends_on: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub body: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskReceipt {
    pub ok: bool,
    pub id: String,
    pub status: Status,
    pub title: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct MoveReceipt {
    pub ok: bool,
    pub id: String,
    pub from: Status,
    pub status: Status,
    pub title: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchMatch {
    pub line: usize,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchHit {
    pub id: String,
    pub status: Status,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub priority: i64,
    pub updated_at: String,
    pub matches: Vec<SearchMatch>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ListPage {
    pub tasks: Vec<TaskSummary>,
    pub counts: StatusCounts,
    pub total: usize,
    pub next_offset: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    pub total: usize,
    pub next_offset: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct ListQuery {
    pub statuses: Option<Vec<Status>>,
    pub project: Option<String>,
    pub tag: Option<String>,
    pub ready_only: bool,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct SearchQuery {
    pub query: String,
    pub regex: bool,
    pub statuses: Option<Vec<Status>>,
    pub project: Option<String>,
    pub tag: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct CreateInput {
    pub id: Option<String>,
    pub title: String,
    pub body: String,
    pub status: Status,
    pub project: Option<String>,
    pub priority: i64,
    pub depends_on: Vec<String>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateInput {
    pub id: String,
    pub title: Option<String>,
    pub body: Option<String>,
    pub project: Option<Option<String>>,
    pub priority: Option<i64>,
    pub depends_on: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub status: Option<Status>,
    pub expected_status: Option<Status>,
}

#[derive(Clone, Debug)]
pub struct AppendInput {
    pub id: String,
    pub text: String,
    pub status: Option<Status>,
    pub expected_status: Option<Status>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &i64) -> bool {
    *value == 0
}

pub struct Store {
    root: PathBuf,
    cache: Mutex<Cache>,
    _process_lock: File,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        if path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty() {
            return Err(Error::Invalid("data directory must not be blank".into()));
        }
        fs::create_dir_all(path)?;
        let root = fs::canonicalize(path)?;
        let lock_path = root.join(".lock");
        reject_symlink(&lock_path)?;
        let process_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        process_lock.try_lock().map_err(|error| {
            Error::Conflict(format!(
                "task directory is already open or cannot be locked: {error}"
            ))
        })?;
        for status in Status::ALL {
            let dir = root.join(status.as_str());
            reject_symlink(&dir)?;
            fs::create_dir_all(dir)?;
        }
        let store = Self {
            root,
            cache: Mutex::new(Cache::default()),
            _process_lock: process_lock,
        };
        store.lock_and_sync(|_| Ok(()))?;
        Ok(store)
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn lock_and_sync<T>(&self, f: impl FnOnce(&mut Cache) -> Result<T, Error>) -> Result<T, Error> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| Error::Conflict("store lock poisoned".into()))?;
        sync_cache(&self.root, &mut cache)?;
        f(&mut cache)
    }

    pub fn list(&self, query: &ListQuery) -> Result<ListPage, Error> {
        self.lock_and_sync(|cache| {
            let mut counts = StatusCounts::default();
            let mut status_by_id: HashMap<&str, Status> = HashMap::with_capacity(cache.by_id.len());
            for (id, path) in &cache.by_id {
                if let Some(entry) = cache.by_path.get(path) {
                    counts.increment(entry.record.status);
                    status_by_id.insert(id.as_str(), entry.record.status);
                }
            }

            let wanted_statuses: Vec<Status> = if query.ready_only {
                vec![Status::Ready]
            } else {
                query
                    .statuses
                    .clone()
                    .unwrap_or_else(|| Status::ACTIVE.to_vec())
            };
            let project_filter = normalize_optional_filter(query.project.as_deref());
            let tag_filter = normalize_optional_filter(query.tag.as_deref());

            let mut matched: Vec<&TaskRecord> = cache
                .by_id
                .values()
                .filter_map(|path| cache.by_path.get(path).map(|entry| &entry.record))
                .filter(|record| wanted_statuses.contains(&record.status))
                .filter(|record| matches_project(record, project_filter.as_deref()))
                .filter(|record| matches_tag(record, tag_filter.as_deref()))
                .filter(|record| {
                    !query.ready_only || unresolved_deps(record, &status_by_id).is_empty()
                })
                .collect();

            sort_records(&mut matched);
            let total = matched.len();
            let offset = query.offset.min(total);
            let end = offset.saturating_add(query.limit).min(total);
            let tasks = matched[offset..end]
                .iter()
                .map(|record| to_summary(record, &status_by_id))
                .collect();
            let next_offset = (end < total).then_some(end);
            Ok(ListPage {
                tasks,
                counts,
                total,
                next_offset,
            })
        })
    }

    pub fn get_many(&self, ids: &[String]) -> Result<Vec<TaskView>, Error> {
        if ids.is_empty() {
            return Err(Error::Invalid("at least one id is required".into()));
        }
        for id in ids {
            check_id(id)?;
        }
        self.lock_and_sync(|cache| {
            let status_by_id = status_map(cache);
            let mut views = Vec::with_capacity(ids.len());
            for id in ids {
                let path = cache
                    .by_id
                    .get(id)
                    .ok_or_else(|| Error::NotFound(format!("task not found: {id}")))?;
                let record = &cache
                    .by_path
                    .get(path)
                    .ok_or_else(|| Error::NotFound(format!("task not found: {id}")))?
                    .record;
                views.push(to_view(record, &status_by_id));
            }
            Ok(views)
        })
    }

    pub fn search(&self, query: &SearchQuery) -> Result<SearchPage, Error> {
        let trimmed = query.query.trim();
        if trimmed.is_empty() {
            return Err(Error::Invalid("query must not be blank".into()));
        }
        let matcher = if query.regex {
            let regex = RegexBuilder::new(trimmed)
                .case_insensitive(true)
                .size_limit(1 << 20)
                .build()
                .map_err(|error| Error::Invalid(format!("invalid regex: {error}")))?;
            SearchMatcher::Regex(regex)
        } else {
            let terms: Vec<String> = trimmed.split_whitespace().map(str::to_lowercase).collect();
            SearchMatcher::Terms(terms)
        };

        self.lock_and_sync(|cache| {
            let wanted_statuses = query
                .statuses
                .clone()
                .unwrap_or_else(|| Status::ALL.to_vec());
            let project_filter = normalize_optional_filter(query.project.as_deref());
            let tag_filter = normalize_optional_filter(query.tag.as_deref());

            let mut records: Vec<&TaskRecord> = cache
                .by_id
                .values()
                .filter_map(|path| cache.by_path.get(path).map(|entry| &entry.record))
                .filter(|record| wanted_statuses.contains(&record.status))
                .filter(|record| matches_project(record, project_filter.as_deref()))
                .filter(|record| matches_tag(record, tag_filter.as_deref()))
                .collect();
            sort_records(&mut records);

            let mut hits = Vec::new();
            for record in records {
                if let Some(matches) = matcher.find_matches(record) {
                    hits.push(SearchHit {
                        id: record.id.clone(),
                        status: record.status,
                        title: record.title.clone(),
                        project: record.project.clone(),
                        tags: record.tags.clone(),
                        priority: record.priority,
                        updated_at: record.updated_at.clone(),
                        matches,
                    });
                }
            }

            let total = hits.len();
            let offset = query.offset.min(total);
            let end = offset.saturating_add(query.limit).min(total);
            let page_hits = hits.into_iter().skip(offset).take(query.limit).collect();
            Ok(SearchPage {
                hits: page_hits,
                total,
                next_offset: (end < total).then_some(end),
            })
        })
    }

    pub fn create(&self, input: CreateInput, now: OffsetDateTime) -> Result<TaskReceipt, Error> {
        let title = normalize_required_text("title", &input.title)?;
        let project = normalize_optional_text("project", input.project.as_deref())?;
        let tags = normalize_tags(&input.tags)?;

        self.lock_and_sync(|cache| {
            let id = match input.id {
                Some(explicit) => {
                    check_id(&explicit)?;
                    if cache.by_id.contains_key(&explicit) {
                        return Err(Error::Conflict(format!("task already exists: {explicit}")));
                    }
                    explicit
                }
                None => generate_id(&title, now, |candidate| cache.by_id.contains_key(candidate)),
            };
            let depends_on = normalize_depends_on(&id, &input.depends_on)?;
            let timestamp = format_z(now);
            let record = TaskRecord {
                id: id.clone(),
                status: input.status,
                title,
                project,
                priority: input.priority,
                depends_on,
                tags,
                created_at: timestamp.clone(),
                updated_at: timestamp,
                extra: BTreeMap::new(),
                body: normalize_body(&input.body),
            };
            let path = self.record_path(record.status, &id);
            write_record(&path, &record)?;
            insert_cache_entry(cache, path, record.clone())?;
            Ok(to_receipt(&record))
        })
    }

    pub fn update(&self, input: UpdateInput, now: OffsetDateTime) -> Result<TaskReceipt, Error> {
        check_id(&input.id)?;
        let title_patch = input
            .title
            .as_deref()
            .map(|value| normalize_required_text("title", value))
            .transpose()?;
        let project_patch = match &input.project {
            Some(Some(value)) => Some(normalize_optional_text("project", Some(value))?),
            Some(None) => Some(None),
            None => None,
        };
        let tags_patch = input.tags.as_deref().map(normalize_tags).transpose()?;
        let depends_patch = input
            .depends_on
            .as_deref()
            .map(|deps| normalize_depends_on(&input.id, deps))
            .transpose()?;

        self.lock_and_sync(|cache| {
            let old_path = cache
                .by_id
                .get(&input.id)
                .cloned()
                .ok_or_else(|| Error::NotFound(format!("task not found: {}", input.id)))?;
            let mut record = cache
                .by_path
                .get(&old_path)
                .ok_or_else(|| Error::NotFound(format!("task not found: {}", input.id)))?
                .record
                .clone();

            if let Some(expected) = input.expected_status
                && record.status != expected
            {
                return Err(Error::Conflict(format!(
                    "expected status {}, but {} is in {}",
                    expected.as_str(),
                    record.id,
                    record.status.as_str()
                )));
            }

            if let Some(title) = title_patch {
                record.title = title;
            }
            if let Some(body) = input.body {
                record.body = normalize_body(&body);
            }
            if let Some(project) = project_patch {
                record.project = project;
            }
            if let Some(priority) = input.priority {
                record.priority = priority;
            }
            if let Some(depends_on) = depends_patch {
                record.depends_on = depends_on;
            }
            if let Some(tags) = tags_patch {
                record.tags = tags;
            }
            if let Some(status) = input.status {
                record.status = status;
            }
            record.updated_at = format_z(now);

            let new_path = self.record_path(record.status, &record.id);
            persist_replacement(cache, &old_path, new_path, record.clone())?;
            Ok(to_receipt(&record))
        })
    }

    pub fn append(&self, input: &AppendInput, now: OffsetDateTime) -> Result<TaskReceipt, Error> {
        check_id(&input.id)?;
        let addition = input.text.trim();
        if addition.is_empty() {
            return Err(Error::Invalid("text must not be blank".into()));
        }

        self.lock_and_sync(|cache| {
            let old_path = cache
                .by_id
                .get(&input.id)
                .cloned()
                .ok_or_else(|| Error::NotFound(format!("task not found: {}", input.id)))?;
            let mut record = cache
                .by_path
                .get(&old_path)
                .ok_or_else(|| Error::NotFound(format!("task not found: {}", input.id)))?
                .record
                .clone();

            if let Some(expected) = input.expected_status
                && record.status != expected
            {
                return Err(Error::Conflict(format!(
                    "expected status {}, but {} is in {}",
                    expected.as_str(),
                    record.id,
                    record.status.as_str()
                )));
            }

            record.body = append_body(&record.body, addition);
            if let Some(status) = input.status {
                record.status = status;
            }
            record.updated_at = format_z(now);

            let new_path = self.record_path(record.status, &record.id);
            persist_replacement(cache, &old_path, new_path, record.clone())?;
            Ok(to_receipt(&record))
        })
    }

    pub fn move_many(
        &self,
        ids: &[String],
        to: Status,
        expected_status: Option<Status>,
        note: Option<&str>,
        now: OffsetDateTime,
    ) -> Result<Vec<MoveReceipt>, Error> {
        if ids.is_empty() {
            return Err(Error::Invalid("at least one id is required".into()));
        }
        let mut unique_ids = Vec::with_capacity(ids.len());
        let mut seen = HashSet::new();
        for id in ids {
            check_id(id)?;
            if seen.insert(id.as_str()) {
                unique_ids.push(id.clone());
            }
        }
        let clean_note = note.map(str::trim).filter(|text| !text.is_empty());

        self.lock_and_sync(|cache| {
            let mut planned = Vec::with_capacity(unique_ids.len());
            for id in &unique_ids {
                let old_path = cache
                    .by_id
                    .get(id)
                    .cloned()
                    .ok_or_else(|| Error::NotFound(format!("task not found: {id}")))?;
                let record = cache
                    .by_path
                    .get(&old_path)
                    .ok_or_else(|| Error::NotFound(format!("task not found: {id}")))?
                    .record
                    .clone();
                if let Some(expected) = expected_status
                    && record.status != expected
                {
                    return Err(Error::Conflict(format!(
                        "expected status {}, but {} is in {}",
                        expected.as_str(),
                        record.id,
                        record.status.as_str()
                    )));
                }
                planned.push((old_path, record));
            }

            let timestamp = format_z(now);
            let mut receipts = Vec::with_capacity(planned.len());
            for (old_path, mut record) in planned {
                let from = record.status;
                if let Some(note_text) = clean_note {
                    record.body = append_body(&record.body, note_text);
                }
                if from != to || clean_note.is_some() {
                    record.status = to;
                    record.updated_at.clone_from(&timestamp);
                    let new_path = self.record_path(to, &record.id);
                    persist_replacement(cache, &old_path, new_path, record.clone())?;
                }
                receipts.push(MoveReceipt {
                    ok: true,
                    id: record.id,
                    from,
                    status: record.status,
                    title: record.title,
                    updated_at: record.updated_at,
                });
            }
            Ok(receipts)
        })
    }

    pub fn delete(&self, id: &str) -> Result<Status, Error> {
        check_id(id)?;
        self.lock_and_sync(|cache| {
            let path = cache
                .by_id
                .get(id)
                .cloned()
                .ok_or_else(|| Error::NotFound(format!("task not found: {id}")))?;
            let status = cache
                .by_path
                .get(&path)
                .ok_or_else(|| Error::NotFound(format!("task not found: {id}")))?
                .record
                .status;
            reject_symlink(&path)?;
            fs::remove_file(&path)?;
            sync_parent(&path)?;
            cache.by_path.remove(&path);
            cache.by_id.remove(id);
            Ok(status)
        })
    }

    fn record_path(&self, status: Status, id: &str) -> PathBuf {
        self.root.join(status.as_str()).join(format!("{id}.md"))
    }
}

pub fn check_id(id: &str) -> Result<(), Error> {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 120 || id.contains("..") {
        return Err(Error::Invalid(format!(
            "id must match ^[a-z0-9][a-z0-9._-]{{0,119}}$ without '..': {id:?}"
        )));
    }
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let rest_ok = bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'));
    if first_ok && rest_ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!(
            "id must match ^[a-z0-9][a-z0-9._-]{{0,119}}$ without '..': {id:?}"
        )))
    }
}

pub(crate) fn sanitize_slug(input: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn generate_id(title: &str, now: OffsetDateTime, exists: impl Fn(&str) -> bool) -> String {
    const DATE_FMT: &[time::format_description::FormatItem<'static>] =
        format_description!("[year][month][day]");
    let date = now.format(DATE_FMT).unwrap_or_else(|_| "00000000".into());
    let slug = sanitize_slug(title, 32);
    loop {
        let suffix = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let candidate = if slug.is_empty() {
            format!("{date}-{suffix}")
        } else {
            format!("{date}-{slug}-{suffix}")
        };
        if !exists(&candidate) {
            return candidate;
        }
    }
}

fn normalize_required_text(field: &str, value: &str) -> Result<String, Error> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid(format!("{field} is required")));
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(Error::Invalid(format!("{field} must be a single line")));
    }
    Ok(trimmed.to_owned())
}

fn normalize_optional_text(field: &str, value: Option<&str>) -> Result<Option<String>, Error> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(Error::Invalid(format!("{field} must be a single line")));
    }
    Ok(Some(trimmed.to_owned()))
}

fn normalize_optional_filter(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_lowercase)
}

fn normalize_tags(tags: &[String]) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    for raw in tags {
        let tag = raw.trim().to_ascii_lowercase();
        if tag.is_empty() || tag.contains('\n') || tag.contains('\r') {
            return Err(Error::Invalid(format!("invalid tag: {raw:?}")));
        }
        if !out.contains(&tag) {
            out.push(tag);
        }
    }
    Ok(out)
}

fn normalize_depends_on(self_id: &str, deps: &[String]) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    for dep in deps {
        check_id(dep)?;
        if dep == self_id {
            return Err(Error::Invalid("task cannot depend on itself".into()));
        }
        if !out.contains(dep) {
            out.push(dep.clone());
        }
    }
    Ok(out)
}

fn normalize_body(body: &str) -> String {
    let trimmed = body.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

fn append_body(existing: &str, addition: &str) -> String {
    let base = existing.trim_end_matches(['\r', '\n']);
    let extra = addition.trim_matches(['\r', '\n']);
    if base.is_empty() {
        format!("{extra}\n")
    } else {
        format!("{base}\n\n{extra}\n")
    }
}

fn sync_cache(root: &Path, cache: &mut Cache) -> Result<(), Error> {
    let mut seen_paths = HashSet::new();
    let mut candidates: Vec<(PathBuf, Status, String, FileStamp)> = Vec::new();

    for status in Status::ALL {
        let dir = root.join(status.as_str());
        reject_symlink(&dir)?;
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "md") {
                continue;
            }
            reject_symlink(&path)?;
            let Some(id) = path
                .file_stem()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
            else {
                continue;
            };
            if id.starts_with('.') || check_id(&id).is_err() {
                continue;
            }
            let metadata = fs::metadata(&path)?;
            if !metadata.is_file() {
                continue;
            }
            let stamp = FileStamp {
                modified: metadata.modified().ok(),
                len: metadata.len(),
            };
            seen_paths.insert(path.clone());
            candidates.push((path, status, id, stamp));
        }
    }

    cache.by_path.retain(|path, _| seen_paths.contains(path));

    for (path, status, id, stamp) in candidates {
        let unchanged = cache
            .by_path
            .get(&path)
            .is_some_and(|cached| cached.stamp == stamp && cached.record.status == status);
        if unchanged {
            continue;
        }
        let record = read_record(&path, status, &id, stamp.modified)?;
        cache.by_path.insert(path, CachedEntry { stamp, record });
    }

    cache.by_id.clear();
    let mut ordered_paths: Vec<&PathBuf> = cache.by_path.keys().collect();
    ordered_paths.sort();
    for path in ordered_paths {
        let entry = &cache.by_path[path];
        let id = entry.record.id.clone();
        match cache.by_id.get(&id) {
            None => {
                cache.by_id.insert(id, path.clone());
            }
            Some(existing_path) => {
                let existing = &cache.by_path[existing_path];
                let newer = entry.record.updated_at > existing.record.updated_at;
                tracing::warn!(
                    id = %id,
                    existing = %existing_path.display(),
                    duplicate = %path.display(),
                    "duplicate task id across folders; keeping the newer record"
                );
                if newer {
                    cache.by_id.insert(id, path.clone());
                }
            }
        }
    }
    Ok(())
}

fn read_record(
    path: &Path,
    status: Status,
    id: &str,
    modified: Option<SystemTime>,
) -> Result<TaskRecord, Error> {
    let text = fs::read_to_string(path)?;
    let doc = split_document(&text)?;
    let mut extra = BTreeMap::new();
    let mut title = None;
    let mut project = None;
    let mut priority = 0_i64;
    let mut depends_on = Vec::new();
    let mut tags = Vec::new();
    let mut created_at = None;
    let mut updated_at = None;

    for (k, v) in doc.frontmatter {
        let Some(key) = k.as_str() else {
            continue;
        };
        match key {
            "title" => {
                if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    title = Some(s.to_owned());
                }
            }
            "project" => {
                if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    project = Some(s.to_owned());
                }
            }
            "priority" => {
                if let Some(n) = v.as_i64() {
                    priority = n;
                }
            }
            "depends_on" => {
                depends_on = parse_string_list(&v);
            }
            "tags" => {
                tags = parse_string_list(&v)
                    .into_iter()
                    .map(|tag| tag.to_ascii_lowercase())
                    .collect();
            }
            "created_at" => {
                if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    created_at = Some(s.to_owned());
                }
            }
            "updated_at" => {
                if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    updated_at = Some(s.to_owned());
                }
            }
            other => {
                extra.insert(other.to_owned(), v);
            }
        }
    }

    let fallback_time = modified
        .map(OffsetDateTime::from)
        .map_or_else(|| "1970-01-01T00:00:00Z".into(), format_z);
    let updated_at =
        updated_at.unwrap_or_else(|| created_at.clone().unwrap_or_else(|| fallback_time.clone()));
    let created_at = created_at.unwrap_or_else(|| updated_at.clone());
    let title = title
        .or_else(|| first_heading(&doc.body))
        .unwrap_or_else(|| id.to_owned());

    Ok(TaskRecord {
        id: id.to_owned(),
        status,
        title,
        project,
        priority,
        depends_on,
        tags,
        created_at,
        updated_at,
        extra,
        body: doc.body,
    })
}

fn parse_string_list(value: &YamlValue) -> Vec<String> {
    match value {
        YamlValue::String(single) => {
            let trimmed = single.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_owned()]
            }
        }
        YamlValue::Sequence(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::trim))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn first_heading(body: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let heading = rest.trim();
            if !heading.is_empty() {
                return Some(heading.to_owned());
            }
        }
    }
    None
}

fn write_record(path: &Path, record: &TaskRecord) -> Result<(), Error> {
    reject_symlink(path)?;
    let mut map = Mapping::new();
    map.insert(
        YamlValue::String("title".into()),
        YamlValue::String(record.title.clone()),
    );
    if let Some(project) = &record.project {
        map.insert(
            YamlValue::String("project".into()),
            YamlValue::String(project.clone()),
        );
    }
    if record.priority != 0 {
        map.insert(
            YamlValue::String("priority".into()),
            YamlValue::Number(record.priority.into()),
        );
    }
    if !record.depends_on.is_empty() {
        map.insert(
            YamlValue::String("depends_on".into()),
            YamlValue::Sequence(
                record
                    .depends_on
                    .iter()
                    .cloned()
                    .map(YamlValue::String)
                    .collect(),
            ),
        );
    }
    if !record.tags.is_empty() {
        map.insert(
            YamlValue::String("tags".into()),
            YamlValue::Sequence(record.tags.iter().cloned().map(YamlValue::String).collect()),
        );
    }
    map.insert(
        YamlValue::String("created_at".into()),
        YamlValue::String(record.created_at.clone()),
    );
    map.insert(
        YamlValue::String("updated_at".into()),
        YamlValue::String(record.updated_at.clone()),
    );
    for (k, v) in &record.extra {
        map.insert(YamlValue::String(k.clone()), v.clone());
    }
    let content = join_document(&Document {
        frontmatter: map,
        body: record.body.clone(),
    })?;
    atomic_write(path, content.as_bytes())
}

fn persist_replacement(
    cache: &mut Cache,
    old_path: &Path,
    new_path: PathBuf,
    record: TaskRecord,
) -> Result<(), Error> {
    write_record(&new_path, &record)?;
    if old_path != new_path {
        reject_symlink(old_path)?;
        fs::remove_file(old_path)?;
        sync_parent(old_path)?;
        cache.by_path.remove(old_path);
    }
    insert_cache_entry(cache, new_path, record)
}

fn insert_cache_entry(cache: &mut Cache, path: PathBuf, record: TaskRecord) -> Result<(), Error> {
    let metadata = fs::metadata(&path)?;
    let stamp = FileStamp {
        modified: metadata.modified().ok(),
        len: metadata.len(),
    };
    let id = record.id.clone();
    cache.by_id.insert(id, path.clone());
    cache.by_path.insert(path, CachedEntry { stamp, record });
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Io("record path has no parent".into()))?;
    let temporary = parent.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), Error> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        sync_parent(path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn sync_parent(path: &Path) -> Result<(), Error> {
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn reject_symlink(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::Invalid(format!(
            "symlinks are not supported: {}",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn status_map(cache: &Cache) -> HashMap<&str, Status> {
    let mut map = HashMap::with_capacity(cache.by_id.len());
    for (id, path) in &cache.by_id {
        if let Some(entry) = cache.by_path.get(path) {
            map.insert(id.as_str(), entry.record.status);
        }
    }
    map
}

fn unresolved_deps(record: &TaskRecord, statuses: &HashMap<&str, Status>) -> Vec<String> {
    record
        .depends_on
        .iter()
        .filter(|dep| statuses.get(dep.as_str()) != Some(&Status::Done))
        .cloned()
        .collect()
}

fn matches_project(record: &TaskRecord, filter: Option<&str>) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    record
        .project
        .as_deref()
        .is_some_and(|project| project.eq_ignore_ascii_case(filter))
}

fn matches_tag(record: &TaskRecord, filter: Option<&str>) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    record
        .tags
        .iter()
        .any(|tag| tag.eq_ignore_ascii_case(filter))
}

fn sort_records(records: &mut [&TaskRecord]) {
    records.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn to_summary(record: &TaskRecord, statuses: &HashMap<&str, Status>) -> TaskSummary {
    TaskSummary {
        id: record.id.clone(),
        status: record.status,
        title: record.title.clone(),
        project: record.project.clone(),
        priority: record.priority,
        depends_on: record.depends_on.clone(),
        unresolved_depends_on: unresolved_deps(record, statuses),
        tags: record.tags.clone(),
        updated_at: record.updated_at.clone(),
    }
}

fn to_view(record: &TaskRecord, statuses: &HashMap<&str, Status>) -> TaskView {
    TaskView {
        id: record.id.clone(),
        status: record.status,
        title: record.title.clone(),
        project: record.project.clone(),
        priority: record.priority,
        depends_on: record.depends_on.clone(),
        unresolved_depends_on: unresolved_deps(record, statuses),
        tags: record.tags.clone(),
        created_at: record.created_at.clone(),
        updated_at: record.updated_at.clone(),
        body: record.body.clone(),
    }
}

fn to_receipt(record: &TaskRecord) -> TaskReceipt {
    TaskReceipt {
        ok: true,
        id: record.id.clone(),
        status: record.status,
        title: record.title.clone(),
        updated_at: record.updated_at.clone(),
    }
}

enum SearchMatcher {
    Terms(Vec<String>),
    Regex(regex::Regex),
}

impl SearchMatcher {
    fn find_matches(&self, record: &TaskRecord) -> Option<Vec<SearchMatch>> {
        let header = format!(
            "{} {} {} {}",
            record.id,
            record.title,
            record.project.as_deref().unwrap_or(""),
            record.tags.join(" ")
        );
        match self {
            Self::Terms(terms) => {
                let haystack = format!("{header}\n{}", record.body).to_lowercase();
                if !terms.iter().all(|term| haystack.contains(term)) {
                    return None;
                }
                let mut snippets = Vec::new();
                for (index, line) in record.body.lines().enumerate() {
                    let lower = line.to_lowercase();
                    if terms.iter().any(|term| lower.contains(term)) {
                        snippets.push(SearchMatch {
                            line: index + 1,
                            text: truncate_line(line, 200),
                        });
                        if snippets.len() >= 3 {
                            break;
                        }
                    }
                }
                Some(snippets)
            }
            Self::Regex(regex) => {
                let header_hit = regex.is_match(&header);
                let mut snippets = Vec::new();
                for (index, line) in record.body.lines().enumerate() {
                    if regex.is_match(line) {
                        snippets.push(SearchMatch {
                            line: index + 1,
                            text: truncate_line(line, 200),
                        });
                        if snippets.len() >= 3 {
                            break;
                        }
                    }
                }
                if header_hit || !snippets.is_empty() {
                    Some(snippets)
                } else {
                    None
                }
            }
        }
    }
}

fn truncate_line(line: &str, max_chars: usize) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}...")
}
