# task-server

Headless Rust MCP server over a 6-folder Markdown task directory.

## Layout and ownership

- `APP_DATA_DIR` (default `data/tasks`) stores plain Markdown files under six fixed folders:
  `ideas/`, `draft/`, `ready/`, `wip/`, `blocked/`, `done/`.
- Each file is `<id>.md` with minimal YAML frontmatter (`title`, optional `project`, `priority`,
  `depends_on`, `tags`, plus `created_at`/`updated_at`). Unknown frontmatter keys survive edits.
  Plain Markdown files without frontmatter are also readable.
- `store::Store` owns `.lock` single-process exclusion, atomic writes (`.tmp` + `fsync` + `rename`),
  symlink rejection, ID validation, incremental mtime/size cache synchronization, and full-text search.
- `mcp` exposes eight tools on `/mcp` (Streamable HTTP): `task_list`, `task_get`, `task_search`,
  `task_create`, `task_update`, `task_append`, `task_move`, `task_delete`.
- `GET /healthz` is the only non-MCP HTTP endpoint. There is no web UI or REST API.
- `task-server migrate-legacy <ledger-dir> <tasks-dir>` performs a read-only one-time migration
  from the old `ledger/` layout into an empty destination directory.

## Checks

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked
```

Run these locally before committing; GitHub Actions builds and publishes tagged releases only.
