pub mod error;
pub mod pool;
pub mod progress;
pub mod settings;

pub use error::DownloadError;
pub use pool::{
    DownloadDestination, DownloadManager, DownloadOutput, DownloadPool, DownloadResult,
    DownloadTarget, DownloadTaskId, IntoDownloadValidation, download_to_file, download_to_memory,
    download_with_progress,
};
pub use progress::{DownloadHandle, DownloadProgress, DownloadStatus};
pub use settings::DownloadSettings;
