pub mod detect;
pub mod install;
pub mod launch;
mod paths;
mod rules;
pub mod version;

fn invalid(message: impl Into<String>) -> crate::error::ZephyrError {
    crate::error::ZephyrError::MinecraftError(message.into())
}
