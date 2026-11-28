use std::{env, path::PathBuf, sync::Arc};

use crate::{
    Error,
    clock::{Clock, SystemClock},
    store::Store,
};

pub const DEFAULT_DATA_DIR: &str = "data/tasks";

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub clock: Arc<dyn Clock>,
}

impl AppState {
    #[must_use]
    pub fn new(store: Store) -> Self {
        Self {
            store: Arc::new(store),
            clock: Arc::new(SystemClock),
        }
    }

    pub fn from_env() -> Result<Self, Error> {
        Self::from_vars(|key| env::var(key).ok())
    }

    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let data_dir =
            PathBuf::from(get("APP_DATA_DIR").unwrap_or_else(|| DEFAULT_DATA_DIR.into()));
        let store = Store::open(data_dir)?;
        Ok(Self::new(store))
    }

    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }
}
