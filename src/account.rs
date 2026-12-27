use crate::account::offline::OfflineAccount;
use crate::error::ZephyrError;

pub mod offline;

pub enum Account {
    Offline(OfflineAccount),
}

impl Account {
    pub fn test_user() -> Result<Self, ZephyrError> {
        Self::login_offline("Alex")
    }

    pub fn login_offline(username: &str) -> Result<Self, ZephyrError> {
        OfflineAccount::login_offline(username).map(Self::Offline)
    }
}
