//! Lightweight MCP adapter over folder-based Markdown tasks.
use std::sync::Arc;

use axum::Router;
use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, Implementation, ServerCapabilities, ServerInfo},
    schemars, tool, tool_handler, tool_router,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    AppState, Error,
    store::{AppendInput, CreateInput, ListQuery, SearchQuery, Status, UpdateInput},
};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskListArgs {
    /// Comma-separated folders (ideas, draft, ready, wip, blocked, done), or "active" / "all". Default: active (draft,ready,wip,blocked).
    #[serde(default, deserialize_with = "non_null")]
    pub status: Option<String>,
    /// Filter by project name (case-insensitive).
    #[serde(default, deserialize_with = "non_null")]
    pub project: Option<String>,
    /// Filter by tag (case-insensitive).
    #[serde(default, deserialize_with = "non_null")]
    pub tag: Option<String>,
    /// When true, return only ready tasks whose `depends_on` are all in done.
    #[serde(default, deserialize_with = "non_null")]
    pub ready_only: Option<bool>,
    /// Page size 1..=200 (default 50).
    #[serde(default, deserialize_with = "non_null")]
    pub limit: Option<usize>,
    /// Offset (default 0).
    #[serde(default, deserialize_with = "non_null")]
    pub offset: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskGetArgs {
    /// Single task id to read.
    #[serde(default, deserialize_with = "non_null")]
    pub id: Option<String>,
    /// Multiple task ids to read in one call (1..=20).
    #[serde(default, deserialize_with = "non_null")]
    pub ids: Option<Vec<String>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskSearchArgs {
    /// Search query (whitespace-separated AND terms, case-insensitive; or regex when regex=true).
    pub query: String,
    /// Treat query as a regular expression (case-insensitive). Default: false.
    #[serde(default, deserialize_with = "non_null")]
    pub regex: Option<bool>,
    /// Comma-separated folders or "active" / "all". Default: all folders.
    #[serde(default, deserialize_with = "non_null")]
    pub status: Option<String>,
    /// Filter by project name.
    #[serde(default, deserialize_with = "non_null")]
    pub project: Option<String>,
    /// Filter by tag.
    #[serde(default, deserialize_with = "non_null")]
    pub tag: Option<String>,
    /// Page size 1..=100 (default 20).
    #[serde(default, deserialize_with = "non_null")]
    pub limit: Option<usize>,
    /// Offset (default 0).
    #[serde(default, deserialize_with = "non_null")]
    pub offset: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskCreateArgs {
    /// Short single-line task title.
    pub title: String,
    /// Markdown body.
    #[serde(default, deserialize_with = "non_null")]
    pub body: Option<String>,
    /// Destination folder: ideas, draft (default), ready, wip, blocked, done.
    #[serde(default, deserialize_with = "non_null")]
    pub status: Option<Status>,
    /// Optional project name (e.g. sunny-side/home-server).
    #[serde(default, deserialize_with = "non_null")]
    pub project: Option<String>,
    /// Priority integer; higher runs first (default 0).
    #[serde(default, deserialize_with = "non_null")]
    pub priority: Option<i64>,
    /// Prerequisite task ids.
    #[serde(default, deserialize_with = "non_null")]
    pub depends_on: Option<Vec<String>>,
    /// Free-form tags (e.g. homeserver, game, release:minor).
    #[serde(default, deserialize_with = "non_null")]
    pub tags: Option<Vec<String>>,
    /// Optional explicit id slug (`^[a-z0-9][a-z0-9._-]{0,119}$`).
    #[serde(default, deserialize_with = "non_null")]
    pub id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskUpdateArgs {
    /// Task id to update.
    pub id: String,
    #[serde(default, deserialize_with = "non_null")]
    pub title: Option<String>,
    /// Replaces the whole Markdown body; prefer `task_append` when only adding notes/results.
    #[serde(default, deserialize_with = "non_null")]
    pub body: Option<String>,
    /// Set project name, or null to clear.
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Option<String>")]
    pub project: Option<Value>,
    #[serde(default, deserialize_with = "non_null")]
    pub priority: Option<i64>,
    #[serde(default, deserialize_with = "non_null")]
    pub depends_on: Option<Vec<String>>,
    #[serde(default, deserialize_with = "non_null")]
    pub tags: Option<Vec<String>>,
    /// Optional new folder to move the task into.
    #[serde(default, deserialize_with = "non_null")]
    pub status: Option<Status>,
    /// Optional guard: fail with conflict unless currently in this folder.
    #[serde(default, deserialize_with = "non_null")]
    pub expected_status: Option<Status>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskAppendArgs {
    /// Task id to append to.
    pub id: String,
    /// Markdown text appended to the end of the body.
    pub text: String,
    /// Optional new folder (e.g. done or blocked) applied atomically with the append.
    #[serde(default, deserialize_with = "non_null")]
    pub status: Option<Status>,
    /// Optional guard: fail with conflict unless currently in this folder.
    #[serde(default, deserialize_with = "non_null")]
    pub expected_status: Option<Status>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskMoveArgs {
    /// Single task id to move.
    #[serde(default, deserialize_with = "non_null")]
    pub id: Option<String>,
    /// Multiple task ids to move in one call (1..=50).
    #[serde(default, deserialize_with = "non_null")]
    pub ids: Option<Vec<String>>,
    /// Destination folder.
    pub to: Status,
    /// Optional guard: fail with conflict unless every target is currently in this folder.
    #[serde(default, deserialize_with = "non_null")]
    pub expected_status: Option<Status>,
    /// Optional Markdown note appended before moving.
    #[serde(default, deserialize_with = "non_null")]
    pub note: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskDeleteArgs {
    /// Task id to delete permanently.
    pub id: String,
}

fn non_null<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

fn validate_limit(limit: Option<usize>, default: usize, max: usize) -> Result<usize, Error> {
    let value = limit.unwrap_or(default);
    if !(1..=max).contains(&value) {
        return Err(Error::Invalid(format!("limit must be 1..={max}")));
    }
    Ok(value)
}

fn resolve_target_ids(
    id: Option<String>,
    ids: Option<Vec<String>>,
    max: usize,
) -> Result<(Vec<String>, bool), Error> {
    match (id, ids) {
        (Some(single), None) => Ok((vec![single], true)),
        (None, Some(many)) => {
            if many.is_empty() || many.len() > max {
                return Err(Error::Invalid(format!("ids must contain 1..={max} items")));
            }
            Ok((many, false))
        }
        (Some(_), Some(_)) => Err(Error::Invalid("specify either id or ids, not both".into())),
        (None, None) => Err(Error::Invalid("id or ids is required".into())),
    }
}

fn answer(result: Result<Value, Error>) -> CallToolResult {
    match result {
        Ok(value) => CallToolResult::structured(value),
        Err(error) => {
            let mut result = CallToolResult::structured(
                json!({"error": error.to_string(), "code": error.code()}),
            );
            result.is_error = Some(true);
            result
        }
    }
}

#[derive(Clone)]
struct Server {
    state: AppState,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl Server {
    fn new(state: AppState) -> Self {
        Self {
            state,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "List task summaries without bodies plus per-folder counts. Folders: ideas, draft, ready, wip, blocked, done (default: active = draft,ready,wip,blocked). Supports project, tag, ready_only (ready with all depends_on done), limit/offset."
    )]
    fn task_list(&self, Parameters(args): Parameters<TaskListArgs>) -> CallToolResult {
        answer((|| {
            let limit = validate_limit(args.limit, 50, 200)?;
            let statuses = args
                .status
                .as_deref()
                .map(Status::parse_filter)
                .transpose()?;
            let page = self.state.store.list(&ListQuery {
                statuses,
                project: args.project,
                tag: args.tag,
                ready_only: args.ready_only.unwrap_or(false),
                limit,
                offset: args.offset.unwrap_or(0),
            })?;
            Ok(serde_json::to_value(page)?)
        })())
    }

    #[tool(
        description = "Read full Markdown content and metadata for one task (id) or up to 20 tasks in one call (ids). Folder name is not required."
    )]
    fn task_get(&self, Parameters(args): Parameters<TaskGetArgs>) -> CallToolResult {
        answer((|| {
            let (ids, single) = resolve_target_ids(args.id, args.ids, 20)?;
            let mut views = self.state.store.get_many(&ids)?;
            if single {
                Ok(serde_json::to_value(views.remove(0))?)
            } else {
                Ok(json!({"tasks": views}))
            }
        })())
    }

    #[tool(
        description = "Full-text search across all folders (including ideas and done) by id, title, project, tags, and body. Returns matching summaries with line-numbered snippets."
    )]
    fn task_search(&self, Parameters(args): Parameters<TaskSearchArgs>) -> CallToolResult {
        answer((|| {
            let limit = validate_limit(args.limit, 20, 100)?;
            let statuses = args
                .status
                .as_deref()
                .map(Status::parse_filter)
                .transpose()?;
            let page = self.state.store.search(&SearchQuery {
                query: args.query,
                regex: args.regex.unwrap_or(false),
                statuses,
                project: args.project,
                tag: args.tag,
                limit,
                offset: args.offset.unwrap_or(0),
            })?;
            Ok(serde_json::to_value(page)?)
        })())
    }

    #[tool(
        description = "Create a Markdown task or idea in one call. Defaults to draft; pass status='ideas' or status='ready' directly when appropriate. Returns a compact receipt."
    )]
    fn task_create(&self, Parameters(args): Parameters<TaskCreateArgs>) -> CallToolResult {
        answer((|| {
            let receipt = self.state.store.create(
                CreateInput {
                    id: args.id,
                    title: args.title,
                    body: args.body.unwrap_or_default(),
                    status: args.status.unwrap_or(Status::Draft),
                    project: args.project,
                    priority: args.priority.unwrap_or(0),
                    depends_on: args.depends_on.unwrap_or_default(),
                    tags: args.tags.unwrap_or_default(),
                },
                self.state.clock.now(),
            )?;
            Ok(serde_json::to_value(receipt)?)
        })())
    }

    #[tool(
        description = "Update task metadata, replace body, and/or move folder. Pass project=null to clear project. Prefer task_append when only adding notes or completion results."
    )]
    fn task_update(&self, Parameters(args): Parameters<TaskUpdateArgs>) -> CallToolResult {
        answer((|| {
            let project = match args.project {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::String(s)) => Some(Some(s)),
                Some(_) => return Err(Error::Invalid("project must be a string or null".into())),
            };
            let receipt = self.state.store.update(
                UpdateInput {
                    id: args.id,
                    title: args.title,
                    body: args.body,
                    project,
                    priority: args.priority,
                    depends_on: args.depends_on,
                    tags: args.tags,
                    status: args.status,
                    expected_status: args.expected_status,
                },
                self.state.clock.now(),
            )?;
            Ok(serde_json::to_value(receipt)?)
        })())
    }

    #[tool(
        description = "Append Markdown text to the end of a task without resending its body. Optionally moves status atomically (e.g. append result + status='done' in one call)."
    )]
    fn task_append(&self, Parameters(args): Parameters<TaskAppendArgs>) -> CallToolResult {
        answer((|| {
            let receipt = self.state.store.append(
                &AppendInput {
                    id: args.id,
                    text: args.text,
                    status: args.status,
                    expected_status: args.expected_status,
                },
                self.state.clock.now(),
            )?;
            Ok(serde_json::to_value(receipt)?)
        })())
    }

    #[tool(
        description = "Move one task (id) or multiple tasks (ids) to another folder. Pass expected_status for conflict-safe claim (e.g. ready -> wip) and optional note to append."
    )]
    fn task_move(&self, Parameters(args): Parameters<TaskMoveArgs>) -> CallToolResult {
        answer((|| {
            let (ids, single) = resolve_target_ids(args.id, args.ids, 50)?;
            let mut moved = self.state.store.move_many(
                &ids,
                args.to,
                args.expected_status,
                args.note.as_deref(),
                self.state.clock.now(),
            )?;
            if single {
                Ok(serde_json::to_value(moved.remove(0))?)
            } else {
                Ok(json!({"ok": true, "moved": moved}))
            }
        })())
    }

    #[tool(description = "Permanently delete a task or idea Markdown file by id.")]
    fn task_delete(&self, Parameters(args): Parameters<TaskDeleteArgs>) -> CallToolResult {
        answer((|| {
            let from = self.state.store.delete(&args.id)?;
            Ok(json!({"ok": true, "id": args.id, "from": from, "deleted": true}))
        })())
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        )
    }
}

pub fn endpoints<S: Clone + Send + Sync + 'static>(state: &AppState) -> Router<S> {
    let handler = Server::new(state.clone());
    let service = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default().disable_allowed_hosts(),
    );
    Router::new().nest_service("/mcp", service)
}
