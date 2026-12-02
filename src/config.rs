use laravel::config::Section;

/// Configuration for audit logging.
///
/// Two fields only: the audits table name and the database connection name.
/// Both default to the framework defaults (`"audits"` and the application's
/// default connection).
#[derive(Clone, Section)]
pub struct AuditConfig {
    /// The table that stores audit rows.
    #[section(default = "audits")]
    pub table: String,

    /// The database connection to write audit rows to. `None` means the
    /// application's default connection.
    pub connection: Option<String>,
}

impl std::fmt::Debug for AuditConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuditConfig")
            .field("table", &self.table)
            .field("connection", &self.connection)
            .finish()
    }
}
