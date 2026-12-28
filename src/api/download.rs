pub mod error;
pub mod pool;
pub mod settings;

pub use error::DownloadError;
pub use pool::{
    DownloadDestination, DownloadManager, DownloadOutput, DownloadPool, DownloadResult,
    DownloadTarget, DownloadTaskId, IntoDownloadValidation, download_to_file, download_to_memory,
};
pub use settings::DownloadSettings;
