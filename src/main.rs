use std::{env, error::Error, path::PathBuf};

use task_server::{AppState, logging, migrate, port};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    logging::init();
    let args: Vec<String> = env::args().skip(1).collect();
    if let [cmd, src, dst] = args.as_slice()
        && cmd == "migrate-legacy"
    {
        let report = migrate::migrate_legacy_ledger(&PathBuf::from(src), &PathBuf::from(dst))?;
        println!(
            "migrated: ideas={} draft={} ready={} wip={} blocked={} done={} skipped={}",
            report.ideas,
            report.draft,
            report.ready,
            report.wip,
            report.blocked,
            report.done,
            report.skipped
        );
        return Ok(());
    }
    if !args.is_empty() {
        return Err(
            "usage: task-server | task-server migrate-legacy <ledger-dir> <tasks-dir>".into(),
        );
    }

    let address = std::net::SocketAddr::from(([0, 0, 0, 0], port::from_env()?));
    let state = AppState::from_env()?;
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!(%address, data_dir = %state.store.root().display(), "listening");
    axum::serve(listener, task_server::app(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
