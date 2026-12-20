//! TOML configuration (research R13).
//!
//! Everything the operator sets outside the UI lives here: credentials, database,
//! SMTP, invoice number pattern, VAT choices and travel expense rates. The shipped
//! `config.example.toml` documents every field in de-DE and en-US.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use rust_decimal::Decimal;
use serde::Deserialize;

/// Environment variable holding the path of the configuration file.
pub const CONFIG_PATH_ENV: &str = "KVET_CONFIG";
/// Fallback path when neither an argument nor the environment names a file.
pub const DEFAULT_CONFIG_PATH: &str = "/etc/k-vet/config.toml";
/// The templates folder. The image sets it for `docker-entrypoint.sh`, which seeds the folder
/// there, so the folder that is seeded and the folder that is read are one setting.
pub const TEMPLATES_DIR_ENV: &str = "KVET_TEMPLATES_DIR";
/// Where the container mounts the templates, when nothing says otherwise.
pub const DEFAULT_TEMPLATES_DIR: &str = "/etc/k-vet/templates";

/// Points both Google Maps APIs at another host. Only the tests and the E2E suite set it, at a
/// fake that answers like Google; production always talks to Google's own hosts.
pub const MAPS_ENDPOINT_ENV: &str = "KVET_MAPS_ENDPOINT";

/// The templates folder: `KVET_TEMPLATES_DIR` when it is set, else the container's.
pub fn templates_dir(env: Option<OsString>) -> PathBuf {
    env.filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from(DEFAULT_TEMPLATES_DIR), PathBuf::from)
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The two causes an operator meets on a first install get their own wording, because the
    /// fix for each is a different command on the host — and because this message is the only
    /// check there is: the container's entrypoint no longer looks at the file itself.
    #[error(
        "no configuration at {path} — start from config.example.toml (in the container image: \
         /usr/share/k-vet/config.example.toml), fill it in, and see docs/installation.md"
    )]
    Missing { path: PathBuf },
    #[error(
        "cannot read the configuration at {path}: permission denied — it must be readable by the \
         user this runs as (uid/gid 1000 in the container image: chown 1000:1000 on the host)"
    )]
    Unreadable { path: PathBuf },
    #[error("cannot read configuration file {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot parse configuration file {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub server: ServerConfig,
    pub auth: AuthConfig,
    pub database: DatabaseConfig,
    pub storage: StorageConfig,
    pub mail: MailConfig,
    pub invoice: InvoiceConfig,
    pub travel_expenses: TravelExpenseConfig,
    /// Optional: a `config.toml` written before this section existed still loads.
    #[serde(default)]
    pub pharmacy: PharmacyConfig,
    /// Optional as well: without it nothing is ever sent to Google.
    #[serde(default)]
    pub maps: MapsConfig,
    /// Optional: the appointments as a calendar on a phone (CalDAV at `/dav`); off without it.
    #[serde(default)]
    pub dav: DavConfig,
    /// Optional: archiving customers whose animals have all died; off without it.
    #[serde(default)]
    pub customers: CustomersConfig,
}

/// What happens to customers by themselves (2026-12-20).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomersConfig {
    /// Days after the last of a customer's animals died until the customer is archived. Unset,
    /// or 0, archives nobody: there is deliberately no default, so an existing installation
    /// keeps its customers as they are until the operator decides.
    #[serde(default)]
    pub archive_after_death_days: Option<u32>,
}

impl CustomersConfig {
    /// The delay when automatic archiving is on.
    pub fn archive_delay(&self) -> Option<u32> {
        self.archive_after_death_days.filter(|days| *days > 0)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "default_listen_address")]
    pub listen_address: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    /// Directory holding the built frontend (`k-vet-web/dist`), served with SPA fallback.
    /// In development the Vite dev server serves the UI instead and this path is unused.
    #[serde(default = "default_web_dir")]
    pub web_dir: PathBuf,
    /// Names this instance in the interface when it is not the practice's real one.
    ///
    /// Empty or absent on production, so nothing is drawn. Anywhere else — the staging
    /// instance on the same Pi, a laptop — it is what stops an invoice being written in the
    /// wrong window, which is a mistake with no trace afterwards because the record does not
    /// exist in the database anyone looks at.
    #[serde(default)]
    pub environment_label: Option<String>,
    /// Name of the session cookie.
    ///
    /// Browsers keep cookies per host, not per port, so two instances on the same Pi — prod
    /// on :8080, staging on :8081 — overwrite each other's login unless their names differ.
    #[serde(default = "default_session_cookie")]
    pub session_cookie: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    pub username: String,
    pub password_hash: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseConfig {
    pub url: String,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageConfig {
    pub attachments_dir: PathBuf,
    #[serde(default = "default_max_upload_mb")]
    pub max_upload_mb: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpTls {
    /// Upgrade a plain connection with STARTTLS (typically port 587).
    Starttls,
    /// Implicit TLS from the first byte (typically port 465).
    Tls,
    /// No transport encryption — only sensible for a local relay.
    None,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailConfig {
    pub smtp_host: String,
    #[serde(default = "default_smtp_port")]
    pub smtp_port: u16,
    #[serde(default = "default_smtp_tls")]
    pub smtp_tls: SmtpTls,
    #[serde(default)]
    pub smtp_username: String,
    #[serde(default)]
    pub smtp_password: String,
    pub from_address: String,
    #[serde(default)]
    pub from_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvoiceConfig {
    pub number_pattern: String,
    #[serde(default = "default_currency")]
    pub currency: String,
    #[serde(default = "default_vat_rates")]
    pub vat_rates: Vec<Decimal>,
    /// ISO 3166-1 alpha-2 used when a customer or the practice has no country of its own.
    /// A business preference rather than an invariant, so it lives here and not as a column
    /// default — the database stores NULL and this fills in.
    #[serde(default = "default_country")]
    pub default_country: String,
    /// Days between the invoice date and the due date. Pinned onto each invoice at creation,
    /// so changing it never moves the due date of an invoice already issued.
    #[serde(default = "default_payment_terms_days")]
    pub payment_terms_days: i64,
    #[serde(default, deserialize_with = "empty_path_as_none")]
    pub typst_template: Option<PathBuf>,
    /// The single email template of configurations written before `email_templates`. Still
    /// accepted, so such a configuration keeps starting, and ignored: the start-up log says so.
    #[serde(default, deserialize_with = "empty_path_as_none")]
    pub email_template: Option<PathBuf>,
    /// The invoice email templates the vet chooses from, in the order offered; the first is
    /// the default. Each is a file in the templates folder.
    #[serde(default = "default_email_templates")]
    pub email_templates: Vec<EmailTemplateConfig>,
    /// The mail that tells a customer an e-mailed invoice was cancelled, when no corrected
    /// invoice goes out with it (2026-12-20). A file in the templates folder like the invoice
    /// templates — one k-vet does not ship: the form says when it is missing.
    #[serde(default)]
    pub cancellation_email: CancellationEmailConfig,
    /// The templates folder — not set in the file: [`templates_dir`] resolves it when the
    /// configuration is loaded, and tests point it at a folder of their own.
    #[serde(skip, default = "default_templates_dir")]
    pub templates_dir: PathBuf,
}

/// One invoice email template: what the vet sees, its subject, and the file in the templates
/// folder that holds its text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmailTemplateConfig {
    pub name: String,
    /// A file name, not a path: the templates live in one folder, which the container mounts.
    pub file: String,
    /// The subject line, a minijinja template with the same variables as the text. Required —
    /// read as optional only so that a configuration from before it was here is told what to
    /// do (`validate_email_templates`) rather than given serde's "missing field".
    #[serde(default)]
    pub subject: Option<String>,
}

/// The subject of the template the container seeds — the first line its file used to carry.
pub const DEFAULT_EMAIL_SUBJECT: &str = "Ihre Rechnung {{ invoice_number }} – {{ practice_name }}";

/// The Storno mail's text: a file in the templates folder, and its subject — with the variables
/// of the invoice mail, filled from the cancelled invoice.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancellationEmailConfig {
    #[serde(default = "default_cancellation_file")]
    pub file: String,
    #[serde(default = "default_cancellation_subject")]
    pub subject: String,
}

impl Default for CancellationEmailConfig {
    fn default() -> Self {
        Self {
            file: default_cancellation_file(),
            subject: default_cancellation_subject(),
        }
    }
}

fn default_cancellation_file() -> String {
    "invoice-cancellation-email.txt".to_owned()
}

fn default_cancellation_subject() -> String {
    "Stornierung der Rechnung {{ invoice_number }} – {{ practice_name }}".to_owned()
}

/// Without a list, the one template the container seeds — which is what a configuration
/// written before the list was used, too.
fn default_email_templates() -> Vec<EmailTemplateConfig> {
    vec![EmailTemplateConfig {
        name: "Standard".to_owned(),
        file: "invoice-email.txt".to_owned(),
        subject: Some(DEFAULT_EMAIL_SUBJECT.to_owned()),
    }]
}

fn default_templates_dir() -> PathBuf {
    PathBuf::from(DEFAULT_TEMPLATES_DIR)
}

/// A plain file name: no folder of its own, nothing that leads out of the templates folder.
fn is_plain_file_name(file: &str) -> bool {
    !file.is_empty() && file != "." && file != ".." && !file.contains(['/', '\\'])
}

/// Deviations from the statutory drug price, decided per practice.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PharmacyConfig {
    /// Never price a Teilmenge below its share of the whole pack.
    ///
    /// Off by default, and deliberately so: it can exceed the statutory maximum. § 10 Abs. 1
    /// AMPreisV permits *höchstens* the § 4 surcharge of 100 % on the pro-rata listed price, and
    /// the floor can go well past that — a 10 ml human preparation listed at 1,00 EUR gives a 5 ml
    /// Teilmenge of 1,00 EUR under § 4, which the floor lifts to 4,57 EUR, a 357 % surcharge. Only
    /// switch it on where the practice has decided to.
    ///
    /// It only ever bites on human preparations: the veterinary bands stay below 100 %, so § 4
    /// already exceeds the pro-rata share there.
    #[serde(default)]
    pub subset_never_below_proportional: bool,
}

/// Google Maps Platform: the driving distance a Wegegeld line is prefilled with, and the check
/// whether a customer's address exists. The links to Google Maps need no key.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapsConfig {
    /// Empty: no request ever goes to Google.
    #[serde(default)]
    pub api_key: String,
    /// Not a key of the file: `KVET_MAPS_ENDPOINT`, read in [`Config::load`]; tests set it
    /// directly.
    #[serde(skip)]
    pub endpoint_override: Option<String>,
}

impl MapsConfig {
    /// Whether a key is configured, i.e. whether Google is ever asked.
    pub fn enabled(&self) -> bool {
        !self.api_key.trim().is_empty()
    }
}

/// The appointments as a calendar and the customers as an address book on the vet's phone,
/// served by k-vet itself over CalDAV and CardDAV at `/dav` and signed into with the k-vet
/// login. Off unless `enabled`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DavConfig {
    #[serde(default)]
    pub enabled: bool,
    /// The calendar's name on the phone.
    #[serde(default = "default_calendar_name")]
    pub calendar_name: String,
    /// The address book's name on the phone.
    #[serde(default = "default_addressbook_name")]
    pub addressbook_name: String,
    /// How long an appointment is in the calendar; k-vet keeps only its start.
    #[serde(default = "default_duration_minutes")]
    pub duration_minutes: u32,
    /// How far back the calendar reaches; everything ahead is in it.
    #[serde(default = "default_past_days")]
    pub past_days: u32,
    /// The practice's time zone: what a time without one, sent by the phone, means.
    #[serde(default = "default_time_zone")]
    pub time_zone: String,
}

impl Default for DavConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            calendar_name: default_calendar_name(),
            addressbook_name: default_addressbook_name(),
            duration_minutes: default_duration_minutes(),
            past_days: default_past_days(),
            time_zone: default_time_zone(),
        }
    }
}

fn default_calendar_name() -> String {
    "Praxis-Termine".to_owned()
}

fn default_addressbook_name() -> String {
    "Kunden".to_owned()
}

fn default_duration_minutes() -> u32 {
    60
}

fn default_past_days() -> u32 {
    90
}

fn default_time_zone() -> String {
    "Europe/Berlin".to_owned()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TravelExpenseConfig {
    pub rate_per_double_km: Decimal,
    pub minimum: Decimal,
}

impl Config {
    /// Reads and validates the configuration file at `path`.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|source| match source.kind() {
            std::io::ErrorKind::NotFound => ConfigError::Missing {
                path: path.to_path_buf(),
            },
            std::io::ErrorKind::PermissionDenied => ConfigError::Unreadable {
                path: path.to_path_buf(),
            },
            _ => ConfigError::Read {
                path: path.to_path_buf(),
                source,
            },
        })?;
        let mut config = Self::parse(&raw, path)?;
        config.invoice.templates_dir = templates_dir(std::env::var_os(TEMPLATES_DIR_ENV));
        config.maps.endpoint_override = std::env::var(MAPS_ENDPOINT_ENV)
            .ok()
            .filter(|value| !value.trim().is_empty());
        Ok(config)
    }

    /// Parses and validates configuration text. `path` is only used for error messages.
    pub fn parse(raw: &str, path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let config: Config = toml::from_str(raw).map_err(|source| ConfigError::Parse {
            path: path.as_ref().to_path_buf(),
            source,
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Resolves the configuration path: explicit argument, then `KVET_CONFIG`,
    /// then [`DEFAULT_CONFIG_PATH`].
    pub fn resolve_path(argument: Option<String>) -> PathBuf {
        if let Some(arg) = argument {
            return PathBuf::from(arg);
        }
        match std::env::var(CONFIG_PATH_ENV) {
            Ok(value) if !value.trim().is_empty() => PathBuf::from(value),
            _ => PathBuf::from(DEFAULT_CONFIG_PATH),
        }
    }

    /// Checks the invariants that are cheap to verify without touching the database.
    /// The invoice number pattern itself is validated by
    /// [`crate::domain::invoice_number::validate_pattern`] at startup.
    fn validate(&self) -> Result<(), ConfigError> {
        if self.auth.username.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "auth.username must not be empty".into(),
            ));
        }
        if !self.auth.password_hash.starts_with("$argon2") {
            return Err(ConfigError::Invalid(
                "auth.password_hash must be an argon2 hash (starting with `$argon2`)".into(),
            ));
        }
        if self.database.url.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "database.url must not be empty".into(),
            ));
        }
        if self.database.max_connections == 0 {
            return Err(ConfigError::Invalid(
                "database.max_connections must be greater than zero".into(),
            ));
        }
        if self.invoice.currency.trim().len() != 3 {
            return Err(ConfigError::Invalid(
                "invoice.currency must be a three-letter ISO 4217 code".into(),
            ));
        }
        if rust_iso3166::from_alpha2(&self.invoice.default_country.to_uppercase()).is_none() {
            return Err(ConfigError::Invalid(format!(
                "invoice.default_country must be an ISO 3166-1 alpha-2 country code, got `{}`",
                self.invoice.default_country,
            )));
        }
        if self.invoice.payment_terms_days < 0 {
            return Err(ConfigError::Invalid(
                "invoice.payment_terms_days must not be negative".into(),
            ));
        }
        if self.invoice.vat_rates.is_empty() {
            return Err(ConfigError::Invalid(
                "invoice.vat_rates must list at least one rate".into(),
            ));
        }
        if self
            .invoice
            .vat_rates
            .iter()
            .any(|rate| rate.is_sign_negative())
        {
            return Err(ConfigError::Invalid(
                "invoice.vat_rates must not contain negative rates".into(),
            ));
        }
        if self.travel_expenses.rate_per_double_km.is_sign_negative()
            || self.travel_expenses.minimum.is_sign_negative()
        {
            return Err(ConfigError::Invalid(
                "travel_expenses rates must not be negative".into(),
            ));
        }
        if !is_cookie_name(&self.server.session_cookie) {
            return Err(ConfigError::Invalid(format!(
                "server.session_cookie must be a non-empty cookie name without spaces or any of \
                 ()<>@,;:\\\"/[]?={{}}, got `{}`",
                self.server.session_cookie,
            )));
        }
        if self.storage.max_upload_mb == 0 {
            return Err(ConfigError::Invalid(
                "storage.max_upload_mb must be greater than zero".into(),
            ));
        }
        if self.dav.time_zone.parse::<chrono_tz::Tz>().is_err() {
            return Err(ConfigError::Invalid(format!(
                "dav.time_zone must be an IANA time zone such as `Europe/Berlin`, got `{}`",
                self.dav.time_zone,
            )));
        }
        if self.dav.duration_minutes == 0 {
            return Err(ConfigError::Invalid(
                "dav.duration_minutes must be greater than zero".into(),
            ));
        }
        self.validate_email_templates()
    }

    /// The list must be usable as a list: something to choose, each choice named once, each
    /// with a subject that parses, each file in the templates folder. A file that is not there
    /// yet is not a mistake in the configuration — it is a state of the folder, and the app
    /// shows it.
    fn validate_email_templates(&self) -> Result<(), ConfigError> {
        let templates = &self.invoice.email_templates;
        if templates.is_empty() {
            return Err(ConfigError::Invalid(
                "invoice.email_templates must list at least one template".into(),
            ));
        }
        let mut names = std::collections::HashSet::new();
        for template in templates {
            if template.name.trim().is_empty() {
                return Err(ConfigError::Invalid(
                    "invoice.email_templates: every template needs a name".into(),
                ));
            }
            if !names.insert(template.name.trim()) {
                return Err(ConfigError::Invalid(format!(
                    "invoice.email_templates: the name `{}` is used twice",
                    template.name
                )));
            }
            if !is_plain_file_name(&template.file) {
                return Err(ConfigError::Invalid(format!(
                    "invoice.email_templates: `{}` must be a file name in the templates folder, \
                     not a path",
                    template.file
                )));
            }
            // The subject was the file's first line until it moved here; a configuration from
            // before says nothing about it, and is told how to move it.
            let Some(subject) = template
                .subject
                .as_deref()
                .filter(|subject| !subject.trim().is_empty())
            else {
                return Err(ConfigError::Invalid(format!(
                    "invoice.email_templates: \"{name}\" has no subject. The subject is no longer \
                     the first line of the template file: copy the first line of {file} into \
                     subject = \"…\" next to name and file, then delete that line from the file",
                    name = template.name,
                    file = template.file,
                )));
            };
            if let Err(error) = minijinja::Environment::new().template_from_str(subject) {
                return Err(ConfigError::Invalid(format!(
                    "invoice.email_templates: the subject of \"{}\" is not a valid template: \
                     {error}",
                    template.name
                )));
            }
        }
        let cancellation = &self.invoice.cancellation_email;
        if !is_plain_file_name(&cancellation.file) {
            return Err(ConfigError::Invalid(format!(
                "invoice.cancellation_email: `{}` must be a file name in the templates folder, \
                 not a path",
                cancellation.file
            )));
        }
        if cancellation.subject.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "invoice.cancellation_email: the subject must not be empty".into(),
            ));
        }
        if let Err(error) = minijinja::Environment::new().template_from_str(&cancellation.subject) {
            return Err(ConfigError::Invalid(format!(
                "invoice.cancellation_email: the subject is not a valid template: {error}"
            )));
        }
        Ok(())
    }

    /// The socket the HTTP server binds to.
    pub fn listen_socket(&self) -> Result<SocketAddr, ConfigError> {
        let raw = format!("{}:{}", self.server.listen_address, self.server.port);
        raw.parse().map_err(|_| {
            ConfigError::Invalid(format!(
                "server.listen_address/port is not a valid socket: {raw}"
            ))
        })
    }

    /// Maximum accepted upload size in bytes.
    pub fn max_upload_bytes(&self) -> usize {
        usize::try_from(self.storage.max_upload_mb.saturating_mul(1024 * 1024))
            .unwrap_or(usize::MAX)
    }
}

fn default_listen_address() -> String {
    "127.0.0.1".to_owned()
}
fn default_port() -> u16 {
    8080
}
fn default_base_url() -> String {
    "http://localhost:8080".to_owned()
}
fn default_session_cookie() -> String {
    "kvet.sid".to_owned()
}
/// An RFC 6265 cookie name: an HTTP token, so visible ASCII without separators.
fn is_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&byte))
}
fn default_log_level() -> String {
    "info".to_owned()
}
fn default_web_dir() -> PathBuf {
    PathBuf::from("/usr/share/k-vet/web")
}
fn default_max_connections() -> u32 {
    5
}
fn default_max_upload_mb() -> u64 {
    25
}
fn default_smtp_port() -> u16 {
    587
}
fn default_smtp_tls() -> SmtpTls {
    SmtpTls::Starttls
}
fn default_country() -> String {
    "DE".to_owned()
}

fn default_payment_terms_days() -> i64 {
    14
}

fn default_currency() -> String {
    "EUR".to_owned()
}
fn default_vat_rates() -> Vec<Decimal> {
    vec![Decimal::from(19), Decimal::from(7)]
}

fn empty_path_as_none<'de, D>(deserializer: D) -> Result<Option<PathBuf>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(raw
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_says_where_to_start() {
        let error = Config::load("/nonexistent/k-vet/config.toml").expect_err("no file there");

        assert!(matches!(error, ConfigError::Missing { .. }), "{error:?}");
        let message = error.to_string();
        assert!(
            message.contains("/nonexistent/k-vet/config.toml"),
            "{message}"
        );
        assert!(message.contains("config.example.toml"), "{message}");
    }

    #[test]
    fn an_unreadable_file_says_whose_it_must_be() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, MINIMAL).expect("write config");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        // Root reads through any mode; there is nothing to observe then.
        if std::fs::read(&path).is_ok() {
            return;
        }

        let error = Config::load(&path).expect_err("unreadable");

        assert!(matches!(error, ConfigError::Unreadable { .. }), "{error:?}");
        assert!(error.to_string().contains("chown 1000:1000"), "{error}");
    }

    const MINIMAL: &str = r#"
        [auth]
        username = "tierarzt"
        password_hash = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA"
        [server]
        [database]
        url = "postgres://kvet:kvet@localhost/kvet"
        [storage]
        attachments_dir = "/var/lib/k-vet/attachments"
        [mail]
        smtp_host = "smtp.example.com"
        from_address = "praxis@example.com"
        [invoice]
        number_pattern = "{year}-{counter:4}"
        [travel_expenses]
        rate_per_double_km = "3.50"
        minimum = "13.00"
    "#;

    fn parse(raw: &str) -> Result<Config, ConfigError> {
        Config::parse(raw, "test.toml")
    }

    #[test]
    fn parses_minimal_config_and_applies_defaults() {
        let config = parse(MINIMAL).expect("minimal config parses");
        assert_eq!(config.server.listen_address, "127.0.0.1");
        assert_eq!(config.server.port, 8080);
        assert_eq!(config.server.log_level, "info");
        assert_eq!(config.server.web_dir, PathBuf::from("/usr/share/k-vet/web"));
        assert_eq!(config.database.max_connections, 5);
        assert_eq!(config.storage.max_upload_mb, 25);
        assert_eq!(config.mail.smtp_port, 587);
        assert_eq!(config.mail.smtp_tls, SmtpTls::Starttls);
        assert_eq!(config.invoice.currency, "EUR");
        assert_eq!(
            config.invoice.vat_rates,
            vec![Decimal::from(19), Decimal::from(7)]
        );
        assert_eq!(config.invoice.typst_template, None);
        assert_eq!(config.travel_expenses.minimum, Decimal::new(1300, 2));
    }

    #[test]
    fn shipped_example_config_is_valid() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../config.example.toml");
        let config = Config::load(path).expect("config.example.toml must stay loadable");
        assert_eq!(config.invoice.number_pattern, "{year}-{counter:4}");
        assert_eq!(
            config.travel_expenses.rate_per_double_km,
            Decimal::new(350, 2)
        );
        assert_eq!(config.invoice.vat_rates.len(), 2);
    }

    #[test]
    fn the_maps_section_is_optional_and_off_without_a_key() {
        let config = parse(MINIMAL).expect("a configuration without [maps] still loads");
        assert!(!config.maps.enabled());

        let raw = format!("{MINIMAL}\n[maps]\napi_key = \"AIza-test\"\n");
        let config = parse(&raw).expect("[maps] api_key parses");
        assert!(config.maps.enabled());
        assert_eq!(config.maps.endpoint_override, None);

        let raw = format!("{MINIMAL}\n[maps]\napi_key = \"  \"\n");
        assert!(!parse(&raw).expect("a blank key parses").maps.enabled());
    }

    #[test]
    fn customers_are_archived_only_when_the_delay_is_set() {
        let config = parse(MINIMAL).expect("a configuration without [customers] still loads");
        assert_eq!(config.customers.archive_after_death_days, None);
        assert_eq!(config.customers.archive_delay(), None, "no default: off");

        let raw = format!("{MINIMAL}\n[customers]\narchive_after_death_days = 7\n");
        let config = parse(&raw).expect("[customers] parses");
        assert_eq!(config.customers.archive_delay(), Some(7));

        let raw = format!("{MINIMAL}\n[customers]\narchive_after_death_days = 0\n");
        let config = parse(&raw).expect("0 parses");
        assert_eq!(config.customers.archive_delay(), None, "0 is off as well");
    }

    #[test]
    fn the_maps_endpoint_is_not_a_key_of_the_file() {
        // The override exists for tests only; the file cannot send the key elsewhere.
        let raw = format!("{MINIMAL}\n[maps]\nendpoint_override = \"http://127.0.0.1:1\"\n");
        assert!(parse(&raw).is_err());
    }

    #[test]
    fn rejects_unknown_keys() {
        let raw = format!("{MINIMAL}\n[unknown_section]\nfoo = 1\n");
        let error = parse(&raw).expect_err("unknown sections are a typo, not a feature");
        assert!(matches!(error, ConfigError::Parse { .. }), "got {error:?}");
    }

    #[test]
    fn rejects_missing_required_field() {
        let raw = MINIMAL.replace("url = \"postgres://kvet:kvet@localhost/kvet\"", "");
        let error = parse(&raw).expect_err("database.url is required");
        assert!(matches!(error, ConfigError::Parse { .. }), "got {error:?}");
    }

    #[test]
    fn rejects_plaintext_password() {
        let raw = MINIMAL.replace(
            "password_hash = \"$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA\"",
            "password_hash = \"hunter2\"",
        );
        let error = parse(&raw).expect_err("plaintext passwords are rejected");
        assert!(matches!(error, ConfigError::Invalid(_)), "got {error:?}");
    }

    /// Adds extra keys to the `[invoice]` section of [`MINIMAL`].
    fn with_invoice_keys(extra: &str) -> String {
        const ANCHOR: &str = "number_pattern = \"{year}-{counter:4}\"";
        MINIMAL.replace(ANCHOR, &format!("{ANCHOR}\n{extra}"))
    }

    #[test]
    fn rejects_empty_vat_rates() {
        let raw = with_invoice_keys("vat_rates = []");
        let error = parse(&raw).expect_err("at least one VAT rate is required");
        assert!(matches!(error, ConfigError::Invalid(_)), "got {error:?}");
    }

    #[test]
    fn rejects_bad_currency() {
        let raw = with_invoice_keys("currency = \"Euro\"");
        let error = parse(&raw).expect_err("currency must be an ISO code");
        assert!(matches!(error, ConfigError::Invalid(_)), "got {error:?}");
    }

    #[test]
    fn email_templates_are_offered_in_the_order_listed() {
        let raw = format!(
            "{MINIMAL}
            [[invoice.email_templates]]
            name = \"Standard\"
            file = \"invoice-email.txt\"
            subject = \"Rechnung {{{{ invoice_number }}}}\"
            [[invoice.email_templates]]
            name = \"Kurz\"
            file = \"invoice-email-kurz.txt\"
            subject = \"Rechnung {{{{ invoice_number }}}}\"
            "
        );
        let config = parse(&raw).expect("two templates");
        let names: Vec<_> = config
            .invoice
            .email_templates
            .iter()
            .map(|template| template.name.as_str())
            .collect();
        assert_eq!(names, ["Standard", "Kurz"], "the first is the default");
    }

    #[test]
    fn without_a_list_the_seeded_template_is_the_one() {
        let config = parse(MINIMAL).expect("minimal config parses");
        assert_eq!(
            config.invoice.email_templates,
            vec![EmailTemplateConfig {
                name: "Standard".to_owned(),
                file: "invoice-email.txt".to_owned(),
                subject: Some(DEFAULT_EMAIL_SUBJECT.to_owned()),
            }]
        );
        assert_eq!(
            config.invoice.templates_dir,
            PathBuf::from(DEFAULT_TEMPLATES_DIR)
        );
    }

    #[test]
    fn an_email_template_is_a_file_in_the_templates_folder_not_a_path() {
        for file in [
            "/etc/k-vet/mail.txt",
            "../mail.txt",
            "sub/mail.txt",
            "..",
            "",
        ] {
            let raw = format!(
                "{MINIMAL}
                [[invoice.email_templates]]
                name = \"Standard\"
                file = \"{file}\"
                subject = \"Rechnung {{{{ invoice_number }}}}\"
                "
            );
            let error = parse(&raw).expect_err("a path is refused");
            assert!(
                matches!(error, ConfigError::Invalid(_)),
                "{file}: {error:?}"
            );
        }
    }

    /// The subject moved out of the file's first line into the configuration (2026-11-17). An
    /// entry from before says nothing of it, and the start says where it went.
    #[test]
    fn an_email_template_needs_its_subject_here() {
        for subject_line in ["", "subject = \"  \""] {
            let raw = format!(
                "{MINIMAL}
                [[invoice.email_templates]]
                name = \"Kurz\"
                file = \"invoice-email-kurz.txt\"
                {subject_line}
                "
            );
            let error = parse(&raw).expect_err("a template without a subject is refused");
            let message = error.to_string();
            assert!(
                message.contains("\"Kurz\" has no subject")
                    && message.contains("copy the first line of invoice-email-kurz.txt"),
                "{message}"
            );
        }

        let broken = format!(
            "{MINIMAL}
            [[invoice.email_templates]]
            name = \"Kurz\"
            file = \"invoice-email-kurz.txt\"
            subject = \"Rechnung {{{{ invoice_number\"
            "
        );
        let error = parse(&broken).expect_err("a subject that does not parse is refused");
        assert!(
            error
                .to_string()
                .contains("the subject of \"Kurz\" is not a valid template"),
            "{error}"
        );
    }

    #[test]
    fn email_templates_need_a_name_used_once() {
        let unnamed = format!(
            "{MINIMAL}
            [[invoice.email_templates]]
            name = \" \"
            file = \"invoice-email.txt\"
            subject = \"Rechnung {{{{ invoice_number }}}}\"
            "
        );
        assert!(parse(&unnamed).is_err());
        let twice = format!(
            "{MINIMAL}
            [[invoice.email_templates]]
            name = \"Standard\"
            file = \"invoice-email.txt\"
            subject = \"Rechnung {{{{ invoice_number }}}}\"
            [[invoice.email_templates]]
            name = \"Standard\"
            file = \"invoice-email-kurz.txt\"
            subject = \"Rechnung {{{{ invoice_number }}}}\"
            "
        );
        assert!(parse(&twice).is_err());
        let none = with_invoice_keys("email_templates = []");
        assert!(parse(&none).is_err(), "there must be something to choose");
    }

    #[test]
    fn the_templates_folder_comes_from_the_environment_or_is_the_containers() {
        assert_eq!(
            templates_dir(Some(OsString::from("templates"))),
            PathBuf::from("templates")
        );
        assert_eq!(templates_dir(None), PathBuf::from(DEFAULT_TEMPLATES_DIR));
        assert_eq!(
            templates_dir(Some(OsString::new())),
            PathBuf::from(DEFAULT_TEMPLATES_DIR)
        );
        // Not a key of the file: one setting, the one the container seeds.
        let raw = with_invoice_keys("templates_dir = \"/srv/templates\"");
        assert!(parse(&raw).is_err());
    }

    #[test]
    fn empty_template_paths_become_none() {
        let raw = with_invoice_keys("typst_template = \"  \"\nemail_template = \"/tmp/mail.txt\"");
        let config = parse(&raw).expect("blank template path is allowed");
        assert_eq!(config.invoice.typst_template, None);
        assert_eq!(
            config.invoice.email_template,
            Some(PathBuf::from("/tmp/mail.txt"))
        );
    }

    #[test]
    fn the_frontend_directory_can_be_pointed_at_a_checkout() {
        let raw = MINIMAL.replace("[server]", "[server]\nweb_dir = \"/srv/k-vet/dist\"");
        let config = parse(&raw).expect("web_dir is a plain path");
        assert_eq!(config.server.web_dir, PathBuf::from("/srv/k-vet/dist"));
    }

    #[test]
    fn the_session_cookie_is_named_per_instance() {
        let config = parse(MINIMAL).expect("config parses");
        assert_eq!(config.server.session_cookie, "kvet.sid");

        let raw = MINIMAL.replace(
            "[server]",
            "[server]\nsession_cookie = \"kvet.sid.staging\"",
        );
        let config = parse(&raw).expect("a dotted name is a valid cookie name");
        assert_eq!(config.server.session_cookie, "kvet.sid.staging");
    }

    #[test]
    fn rejects_a_session_cookie_name_a_browser_would_not_keep() {
        for name in ["", "kvet sid", "kvet;sid", "kvet=sid", "kvet.süd"] {
            let raw = MINIMAL.replace(
                "[server]",
                &format!("[server]\nsession_cookie = \"{name}\""),
            );
            let error = parse(&raw).expect_err("not an RFC 6265 token");
            assert!(
                matches!(error, ConfigError::Invalid(_)),
                "{name:?}: got {error:?}"
            );
        }
    }

    #[test]
    fn resolves_listen_socket() {
        let config = parse(MINIMAL).expect("config parses");
        let socket = config.listen_socket().expect("valid socket");
        assert_eq!(socket.port(), 8080);
    }

    #[test]
    fn resolve_path_prefers_argument_over_environment() {
        let path = Config::resolve_path(Some("/tmp/explicit.toml".to_owned()));
        assert_eq!(path, PathBuf::from("/tmp/explicit.toml"));
    }
}
