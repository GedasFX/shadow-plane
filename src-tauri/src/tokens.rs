// Where a host's sign-in is kept: Zipline's upload token, YouTube's refresh token.
pub trait Tokens {
    fn get(&self) -> Result<Option<String>, String>;
    fn set(&self, token: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

// Windows Credential Manager, under the app's identifier: a build with another one has its own token.
pub struct Credential {
    pub app: String,
    pub name: &'static str,
}

impl Credential {
    fn entry(&self) -> Result<keyring::Entry, String> {
        keyring::Entry::new(&self.app, self.name).map_err(|e| e.to_string())
    }
}

impl Tokens for Credential {
    fn get(&self) -> Result<Option<String>, String> {
        match self.entry()?.get_password() {
            Ok(token) => Ok(Some(token)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, token: &str) -> Result<(), String> {
        self.entry()?.set_password(token).map_err(|e| e.to_string())
    }

    fn delete(&self) -> Result<(), String> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}
