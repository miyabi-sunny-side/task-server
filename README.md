# task-server

A headless MCP server that stores tasks and ideas as plain Markdown files across six status folders.

## Storage layout

`APP_DATA_DIR` (default `data/tasks`) holds one folder per status.

```text
tasks/
  ideas/     # Rough notes and ideas
  draft/     # Draft tasks waiting for refinement
  ready/     # Runnable tasks
  wip/       # In-progress tasks
  blocked/   # Blocked tasks
  done/      # Completed or closed tasks
```

Each task is a single `<id>.md` file with minimal YAML frontmatter and a Markdown body. Completion notes and block reasons are appended to the same file. Hand-edited Markdown files are picked up automatically on the next request.

## Run with Docker

```sh
docker run --name task-server \
  -p 127.0.0.1:3000:3000 \
  -v task-server-data:/app/data \
  ghcr.io/miyabi-sunny-side/task-server:latest
```

Connect your MCP client to `http://127.0.0.1:3000/mcp` (Streamable HTTP). `GET /healthz` returns `ok`.

The server has no built-in authentication. Publish it only on a trusted LAN or tailnet.

## Configuration

| Variable | Default | Description |
| --- | --- | --- |
| `APP_DATA_DIR` | `data/tasks` | Task root directory. Created automatically if missing. |
| `PORT` | `3000` | TCP port (`1` to `65535`). Listens on `0.0.0.0:${PORT}`. |
| `LOG_LEVEL` | `info` | One of `off`, `error`, `warn`, `info`, `debug`, `trace`. |

## MCP tools

| Tool | Purpose |
| --- | --- |
| `task_list` | List task summaries without bodies plus per-folder counts. Supports `status`, `project`, `tag`, and `ready_only` (ready tasks whose `depends_on` are all in `done`). |
| `task_get` | Read one task (`id`) or up to 20 tasks (`ids`) in one call. |
| `task_search` | Full-text search across all folders (AND terms or `regex: true`) with line-numbered snippets. |
| `task_create` | Create a Markdown task or idea in any folder (`draft` by default). |
| `task_update` | Update metadata, replace body, and/or move folder. |
| `task_append` | Append Markdown to the end of a file without resending the body, optionally moving its folder atomically. |
| `task_move` | Move one or more tasks to another folder with optional `expected_status` guard and `note`. |
| `task_delete` | Permanently delete a task file by `id`. |

## Run from source

Building from source requires Rust 1.96+.

```sh
git clone https://github.com/miyabi-sunny-side/task-server.git
cd task-server
APP_DATA_DIR=data/tasks cargo run --locked
```

## Migrating from the legacy ledger layout

Convert an existing `ledger/` directory (`tasks/`, `idea/`, `runs/`) into a new empty directory without modifying the source.

```sh
task-server migrate-legacy /path/to/ledger /path/to/tasks
```

## Backups

All task data resides in plain files under `APP_DATA_DIR`. Back up the directory with standard tools (for example, `tar` or `rclone` to R2/S3), excluding `.lock` and `.*.tmp`.

Licensed under [MIT](LICENSE).
