use std::fs;

use task_server::{
    Error,
    migrate::migrate_legacy_ledger,
    store::{AppendInput, CreateInput, ListQuery, SearchQuery, Status, Store, UpdateInput},
};
use time::macros::datetime;

#[test]
fn lifecycle_crud_append_and_minimal_frontmatter() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let t0 = datetime!(2026-11-28 10:00 UTC);

    let created = store
        .create(
            CreateInput {
                id: Some("fix-backup".into()),
                title: "Move task backup to R2".into(),
                body: "Sync task directory nightly.".into(),
                status: Status::Ready,
                project: Some("sunny-side/home-server".into()),
                priority: 2,
                depends_on: Vec::new(),
                tags: vec!["Homeserver".into(), "r2".into(), "r2".into()],
            },
            t0,
        )
        .unwrap();
    assert_eq!(created.id, "fix-backup", "explicit id is preserved");
    assert_eq!(created.status, Status::Ready, "created directly in ready");

    let ready_file = dir.path().join("ready/fix-backup.md");
    assert!(ready_file.is_file(), "file is stored under status folder");
    let raw = fs::read_to_string(&ready_file).unwrap();
    assert!(
        raw.contains("title: Move task backup to R2"),
        "frontmatter holds title"
    );
    assert!(
        !raw.contains("depends_on:"),
        "empty optional fields are omitted"
    );

    let t1 = datetime!(2026-11-28 10:05 UTC);
    let moved = store
        .move_many(
            &["fix-backup".into()],
            Status::Wip,
            Some(Status::Ready),
            None,
            t1,
        )
        .unwrap();
    assert_eq!(moved[0].from, Status::Ready, "reports previous folder");
    assert_eq!(moved[0].status, Status::Wip, "moved to wip");
    assert!(!ready_file.exists(), "old folder file is removed");
    assert!(
        dir.path().join("wip/fix-backup.md").is_file(),
        "new folder file exists"
    );

    let conflict = store.move_many(
        &["fix-backup".into()],
        Status::Wip,
        Some(Status::Ready),
        None,
        t1,
    );
    assert!(
        matches!(conflict, Err(Error::Conflict(_))),
        "expected_status rejects concurrent claim"
    );

    let t2 = datetime!(2026-11-28 10:10 UTC);
    let done = store
        .append(
            &AppendInput {
                id: "fix-backup".into(),
                text: "## Result\n- commit abc1234\n- tests passed".into(),
                status: Some(Status::Done),
                expected_status: Some(Status::Wip),
            },
            t2,
        )
        .unwrap();
    assert_eq!(done.status, Status::Done, "append moves to done atomically");

    let view = &store.get_many(&["fix-backup".into()]).unwrap()[0];
    assert_eq!(
        view.tags,
        vec!["homeserver", "r2"],
        "tags are lowercased and deduplicated"
    );
    assert!(
        view.body
            .contains("Sync task directory nightly.\n\n## Result\n- commit abc1234"),
        "append preserves original body with a blank line separator"
    );

    let deleted_from = store.delete("fix-backup").unwrap();
    assert_eq!(deleted_from, Status::Done, "delete returns previous folder");
    assert!(
        matches!(
            store.get_many(&["fix-backup".into()]),
            Err(Error::NotFound(_))
        ),
        "deleted task is gone"
    );
}

#[test]
fn ready_only_respects_multiple_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let now = datetime!(2026-11-28 11:00 UTC);

    for (id, status, deps) in [
        ("dep-a", Status::Done, vec![]),
        ("dep-b", Status::Wip, vec![]),
        (
            "task-blocked-dep",
            Status::Ready,
            vec!["dep-a".into(), "dep-b".into()],
        ),
        ("task-ready", Status::Ready, vec!["dep-a".into()]),
    ] {
        store
            .create(
                CreateInput {
                    id: Some(id.into()),
                    title: id.into(),
                    body: String::new(),
                    status,
                    project: None,
                    priority: 0,
                    depends_on: deps,
                    tags: Vec::new(),
                },
                now,
            )
            .unwrap();
    }

    let page = store
        .list(&ListQuery {
            ready_only: true,
            limit: 50,
            ..ListQuery::default()
        })
        .unwrap();
    let ids: Vec<&str> = page.tasks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["task-ready"],
        "only tasks with all deps in done are runnable"
    );
    assert_eq!(
        page.counts.ready, 2,
        "counts still report total ready files"
    );
    assert_eq!(page.counts.done, 1, "counts report done files");

    let waiting = &store.get_many(&["task-blocked-dep".into()]).unwrap()[0];
    assert_eq!(
        waiting.unresolved_depends_on,
        vec!["dep-b"],
        "unresolved_depends_on lists non-done prerequisites"
    );
}

#[test]
fn search_supports_and_terms_regex_and_snippets() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let now = datetime!(2026-11-28 12:00 UTC);

    store
        .create(
            CreateInput {
                id: Some("r2-sync".into()),
                title: "Cloudflare R2 backup".into(),
                body: "First line\nUpload tar.gz to bucket\nFinal check".into(),
                status: Status::Done,
                project: Some("sunny-side/home-server".into()),
                priority: 1,
                depends_on: Vec::new(),
                tags: vec!["backup".into()],
            },
            now,
        )
        .unwrap();
    store
        .create(
            CreateInput {
                id: Some("idea-ui".into()),
                title: "Drop frontend".into(),
                body: "Remove Svelte files and portal link".into(),
                status: Status::Ideas,
                project: Some("sunny-side/task-server".into()),
                priority: 0,
                depends_on: Vec::new(),
                tags: vec!["slim".into()],
            },
            now,
        )
        .unwrap();

    let and_page = store
        .search(&SearchQuery {
            query: "cloudflare tar.gz".into(),
            regex: false,
            statuses: None,
            project: None,
            tag: None,
            limit: 20,
            offset: 0,
        })
        .unwrap();
    assert_eq!(
        and_page.total, 1,
        "AND search matches across title and body"
    );
    assert_eq!(and_page.hits[0].id, "r2-sync", "hits done task by default");
    assert_eq!(
        and_page.hits[0].matches[0].line, 2,
        "reports 1-based line number"
    );

    let regex_page = store
        .search(&SearchQuery {
            query: "svelte|bucket".into(),
            regex: true,
            statuses: None,
            project: None,
            tag: None,
            limit: 20,
            offset: 0,
        })
        .unwrap();
    assert_eq!(
        regex_page.total, 2,
        "regex matches both tasks across folders"
    );

    let bad_regex = store.search(&SearchQuery {
        query: "[unclosed".into(),
        regex: true,
        statuses: None,
        project: None,
        tag: None,
        limit: 20,
        offset: 0,
    });
    assert!(
        matches!(bad_regex, Err(Error::Invalid(_))),
        "invalid regex returns invalid error"
    );
}

#[test]
fn detects_external_hand_edits_and_preserves_unknown_frontmatter() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();

    fs::write(
        dir.path().join("ideas/hand-note.md"),
        "# Hand written idea\nNo frontmatter here.\n",
    )
    .unwrap();
    let note = &store.get_many(&["hand-note".into()]).unwrap()[0];
    assert_eq!(note.status, Status::Ideas, "detects hand-dropped markdown");
    assert_eq!(
        note.title, "Hand written idea",
        "falls back to first H1 heading"
    );

    fs::write(
        dir.path().join("draft/custom-meta.md"),
        "---\ntitle: Keep extra\ncustom_owner: ops\n---\nInitial\n",
    )
    .unwrap();
    store
        .update(
            UpdateInput {
                id: "custom-meta".into(),
                project: Some(Some("sunny-side/task-server".into())),
                ..UpdateInput::default()
            },
            datetime!(2026-11-28 13:00 UTC),
        )
        .unwrap();
    let updated_raw = fs::read_to_string(dir.path().join("draft/custom-meta.md")).unwrap();
    assert!(
        updated_raw.contains("custom_owner: ops"),
        "unknown frontmatter fields survive server updates"
    );
}

#[test]
fn rejects_traversal_ids_and_double_open() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    assert!(
        matches!(Store::open(dir.path()), Err(Error::Conflict(_))),
        "second store open fails process lock"
    );
    for bad in [
        "",
        "../escape",
        "a/b",
        ".hidden",
        "Upper",
        "with space",
        "a..b",
    ] {
        let err = store.create(
            CreateInput {
                id: Some(bad.into()),
                title: "bad".into(),
                body: String::new(),
                status: Status::Draft,
                project: None,
                priority: 0,
                depends_on: Vec::new(),
                tags: Vec::new(),
            },
            datetime!(2026-11-28 13:00 UTC),
        );
        assert!(
            matches!(err, Err(Error::Invalid(_))),
            "rejected invalid id {bad:?}"
        );
    }
}

#[test]
fn migrates_legacy_ledger_preserving_reports_and_ideas() {
    let legacy = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    for sub in ["tasks", "idea", "runs"] {
        fs::create_dir_all(legacy.path().join(sub)).unwrap();
    }

    fs::write(
        legacy.path().join("runs/42.md"),
        "---\nid: 42\ntask_id: done-1\n---\nVerified all checks passed.\n",
    )
    .unwrap();
    fs::write(
        legacy.path().join("tasks/done-1.md"),
        "---\nid: done-1\ntitle: Completed work\nstatus: done\nproduct_id: sunny-side/task-server\nexecution_target: homeserver\nreport_id: 42\nupdated_at: 2026-11-20T00:00:00Z\n---\nOriginal spec.\n",
    )
    .unwrap();
    fs::write(
        legacy.path().join("tasks/ready-1.md"),
        "---\nid: ready-1\ntitle: Next step\nstatus: ready\nproduct_id: sunny-side/home-server\ndepends_on: done-1\npriority: 5\n---\nDo the thing.\n",
    )
    .unwrap();
    fs::write(
        legacy.path().join("idea/abc.md"),
        "---\nid: abc\ntitle: Rough thought\narchived: false\n---\nIdea notes.\n",
    )
    .unwrap();

    let report = migrate_legacy_ledger(legacy.path(), dest.path()).unwrap();
    assert_eq!(report.done, 1, "one done task migrated");
    assert_eq!(report.ready, 1, "one ready task migrated");
    assert_eq!(report.ideas, 1, "one active idea migrated");

    let store = Store::open(dest.path()).unwrap();
    let done = &store.get_many(&["done-1".into()]).unwrap()[0];
    assert_eq!(
        done.project.as_deref(),
        Some("sunny-side/task-server"),
        "product becomes project"
    );
    assert!(
        done.tags.contains(&"homeserver".to_owned()),
        "non-default target becomes tag"
    );
    assert!(
        done.body
            .contains("Original spec.\n\n## 結果\n\nVerified all checks passed."),
        "run report markdown is merged into done task body"
    );

    let ready = &store.get_many(&["ready-1".into()]).unwrap()[0];
    assert_eq!(
        ready.depends_on,
        vec!["done-1"],
        "dependency is preserved as array"
    );
    assert!(
        ready.unresolved_depends_on.is_empty(),
        "done dependency is resolved"
    );

    let ideas = store
        .list(&ListQuery {
            statuses: Some(vec![Status::Ideas]),
            limit: 10,
            ..ListQuery::default()
        })
        .unwrap();
    assert_eq!(ideas.total, 1, "idea appears in ideas folder");
}
