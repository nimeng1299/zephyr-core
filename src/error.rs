use crate::api::download::error::DownloadError;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ZephyrError {
    #[error("download error: {0}")]
    DownloadError(DownloadError),
    #[error("java error: {0}")]
    JavaError(String),
    #[error("minecraft error: {0}")]
    MinecraftError(String),
}
