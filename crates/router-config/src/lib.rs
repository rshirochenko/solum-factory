//! Typed configuration loaded from the environment.

pub mod error;

pub use error::ConfigError;

/// Runtime configuration for the router binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub port: u16,
    pub service_name: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: 8080,
            service_name: "router".to_string(),
        }
    }
}

impl Config {
    /// Load config from environment variables (`PORT`, optional `ROUTER_SERVICE_NAME`).
    ///
    /// # Errors
    /// Returns [`ConfigError::InvalidPort`] when `PORT` is set but not a valid `u16`.
    pub fn from_env() -> Result<Self, ConfigError> {
        let mut config = Self::default();

        if let Ok(port) = std::env::var("PORT") {
            config.port = port
                .parse()
                .map_err(|_| ConfigError::InvalidPort(port))?;
        }

        if let Ok(name) = std::env::var("ROUTER_SERVICE_NAME") {
            if !name.is_empty() {
                config.service_name = name;
            }
        }

        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_port_is_8080() {
        assert_eq!(Config::default().port, 8080);
    }
}
