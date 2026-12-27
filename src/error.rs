use thiserror::Error;

#[derive(Error, Debug)]
pub enum ZephyrError {
    #[error("java error: {0}")]
    JavaError(String),
    #[error("minecraft error: {0}")]
    MinecraftError(String),
}
