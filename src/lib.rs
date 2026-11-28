#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]

use axum::{Router, routing::get};
use tower_http::trace::TraceLayer;

pub mod clock;
pub mod error;
pub mod frontmatter;
pub mod logging;
pub mod mcp;
pub mod migrate;
pub mod port;
pub mod state;
pub mod store;

pub use clock::{Clock, SharedClock, SystemClock, format_z};
pub use error::Error;
pub use state::AppState;

async fn healthz() -> &'static str {
    "ok\n"
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .merge(mcp::endpoints(&state))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
