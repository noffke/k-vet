//! k-vet backend — single-user veterinary practice management.
//!
//! The binary in `main.rs` is a thin wrapper; everything lives here so integration tests
//! can drive the real router in-process against a `#[sqlx::test]` database.

use std::sync::{Arc, OnceLock};

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::routing::get;
use axum::{Router, middleware};
use sqlx::PgPool;
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;
use tower_sessions::cookie::SameSite;
use tower_sessions::cookie::time::Duration as CookieDuration;
use tower_sessions::{Expiry, SessionManagerLayer};

/// The release this build is running as.
///
/// Set as `ENV KVET_VERSION` by the image, from the `--build-arg` the release was built with,
/// so the running container can be asked what it is rather than inferred from the tag someone
/// typed. Outside an image — `cargo run`, the tests, the E2E binary — it is `dev`.
///
/// Deliberately not `CARGO_PKG_VERSION`: that value is baked into the committed `openapi.json`,
/// so tying it to the release would turn every release into a codegen-drift commit.
pub fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| std::env::var("KVET_VERSION").unwrap_or_else(|_| "dev".to_owned()))
}

/// The response header naming the release that answered. An open tab takes the first value it
/// sees as its own, and a different one later means a new release is running — so it offers to
/// reload (`k-vet-web/src/lib/version.ts`).
pub const VERSION_HEADER: HeaderName = HeaderName::from_static("x-kvet-version");

/// `version()` as a header value; `None`, and said once, for a release name a header cannot
/// carry — the app then runs without the update notice rather than not at all.
fn version_header_value() -> Option<HeaderValue> {
    match HeaderValue::from_str(version()) {
        Ok(value) => Some(value),
        Err(_) => {
            tracing::warn!(
                version = version(),
                "KVET_VERSION is not a valid header value; open tabs will not learn of updates"
            );
            None
        }
    }
}

pub mod api;
pub mod auth;
pub mod config;
pub mod dav;
pub mod domain;
pub mod error;
pub mod jobs;
pub mod mail;
pub mod maps;
pub mod metrics;
pub mod pdf;
pub mod session_store;
pub mod static_assets;

use crate::auth::LoginThrottle;
use crate::config::Config;
use crate::domain::files::AttachmentStore;
use crate::error::{AppError, AppResult};
use crate::mail::Mailer;
use crate::maps::MapsClient;

/// Sessions survive a restart of the binary and stay valid for two weeks of use.
const SESSION_LIFETIME_DAYS: i64 = 14;

/// The OpenAPI document — single source of truth for the generated TypeScript client.
///
/// `cargo run --bin export-openapi > openapi.json` writes it; CI regenerates and diffs.
#[derive(utoipa::OpenApi)]
#[openapi(
    info(
        title = "k-vet API",
        description = "Veterinary practice management — single user, self-hosted.",
        version = env!("CARGO_PKG_VERSION"),
    ),
    paths(
        auth::login,
        auth::logout,
        auth::session_info,
        api::attachments::upload,
        api::attachments::download,
        api::attachments::delete,
        api::attachments::thumbnail,
        api::appointments::list,
        api::appointments::create,
        api::appointments::detail,
        api::appointments::patch,
        api::appointments::delete,
        api::appointments::duplicate,
        api::patient_treatments::detail,
        api::patient_treatments::patch_record,
        api::patient_treatments::list_files,
        api::treatments::detail,
        api::treatments::add_patient,
        api::treatments::remove_patient,
        api::treatments::move_to_own_appointment,
        api::appointments::customer_suggestions,
        api::reminders::list,
        api::reminders::create,
        api::reminders::patch_reminder,
        api::reminders::delete,
        api::reminders::take,
        api::reminders::packing_list,
        api::treatments::apply_template,
        api::treatment_items::list,
        api::treatment_items::create,
        api::treatment_items::patch,
        api::travel_distance::recompute_km,
        api::price_quotes::create_quote,
        api::price_quotes::get_quote,
        api::price_quotes::patch_quote,
        api::price_quotes::delete_quote,
        api::price_quotes::list_open_quotes,
        api::price_quotes::list_customer_quotes,
        api::price_quotes::apply_quote,
        api::price_quotes::quote_distance,
        api::treatment_items::delete,
        api::treatment_items::bulk_delete,
        api::treatment_items::move_item,
        api::treatment_items::set_lots,
        api::address_check::check_address,
        api::customers::list,
        api::customers::create,
        api::customers::detail,
        api::customers::patch,
        api::customers::archive,
        api::customers::delete,
        api::customers::unarchive,
        api::customers::add_email,
        api::customers::patch_email,
        api::customers::delete_email,
        api::patients::list,
        api::patients::create,
        api::patients::detail,
        api::patients::patch,
        api::patients::archive,
        api::patients::delete,
        api::patients::unarchive,
        api::patients::list_files,
        api::patients::list_treatments,
        api::patients::patch_file,
        api::suppliers::list,
        api::suppliers::create,
        api::suppliers::detail,
        api::suppliers::patch,
        api::suppliers::archive,
        api::suppliers::delete,
        api::suppliers::unarchive,
        api::manufacturers::list,
        api::manufacturers::create,
        api::manufacturers::detail,
        api::manufacturers::patch,
        api::manufacturers::archive,
        api::manufacturers::delete,
        api::manufacturers::unarchive,
        api::drugs::list,
        api::drugs::create,
        api::drugs::detail,
        api::drugs::patch,
        api::drugs::archive,
        api::drugs::delete,
        api::drugs::unarchive,
        api::drugs::list_packagings,
        api::drugs::create_packaging,
        api::drugs::patch_packaging,
        api::drug_codes::add,
        api::drug_codes::delete,
        api::drug_codes::read_scan,
        api::drugs::delete_packaging,
        api::pricing::preview,
        api::lots::create_intake,
        api::lots::list,
        api::lots::detail,
        api::lots::delete,
        api::lots::create_correction,
        api::lots::correction_reasons,
        api::intake_drafts::create,
        api::intake_drafts::list,
        api::intake_drafts::get_one,
        api::intake_drafts::patch,
        api::intake_drafts::delete,
        api::intake_drafts::book,
        api::services::list,
        api::services::create,
        api::services::detail,
        api::services::patch,
        api::services::archive,
        api::services::delete,
        api::services::unarchive,
        api::templates::list,
        api::templates::create,
        api::templates::detail,
        api::templates::patch,
        api::templates::archive,
        api::templates::delete,
        api::templates::unarchive,
        api::templates::list_items,
        api::templates::create_item,
        api::templates::patch_item,
        api::templates::delete_item,
        api::templates::move_item,
        api::text_blocks::list,
        api::text_blocks::create,
        api::text_blocks::detail,
        api::text_blocks::patch,
        api::text_blocks::archive,
        api::text_blocks::delete,
        api::text_blocks::unarchive,
        api::picker::items,
        api::invoices::create_or_update,
        api::invoices::detail,
        api::invoices::pdf,
        api::invoices::accept,
        api::invoices::send,
        api::invoices::send_cancellation,
        api::invoices::mark_posted,
        api::invoices::cancel,
        api::invoices::list,
        api::invoices::submit,
        api::invoices::bulk_submit,
        api::invoices::pending_pdfs,
        api::mail_queue::retry,
        api::email_templates::list,
        api::email_templates::cancellation,
        api::mail_queue::remove,
        api::dashboard::get_dashboard,
        api::config::get_config,
        api::patients::races,
        api::settings::get_settings,
        api::settings::patch_settings,
    ),
    components(schemas(error::ProblemDetails, error::FieldError)),
    modifiers(&DescribeResponses),
    tags(
        (name = "auth", description = "Login and session"),
        (name = "attachments", description = "Uploaded files, photos and generated PDFs"),
        (name = "appointments", description = "Dated visits holding treatments"),
        (name = "treatments", description = "Treatment records and their billing lines"),
        (name = "customers", description = "Customers, their addresses and contact data"),
        (name = "patients", description = "The practice's animals"),
        (name = "pharmacy", description = "Drugs, packagings, prices and stock"),
        (name = "services", description = "GOT positions and self-defined services"),
        (name = "templates", description = "Reusable ordered sets of treatment lines"),
        (name = "picker", description = "Unified drug/service search"),
        (name = "textBlocks", description = "Reusable snippets for findings and reports"),
        (name = "invoices", description = "Invoice lifecycle"),
        (name = "quote", description = "Preisauskünfte: positions priced for a caller, kept with the customer"),
        (name = "dashboard", description = "Landing dashboard"),
        (name = "settings", description = "Practice settings"),
    )
)]
pub struct ApiDoc;

/// Gives every response a description — the status's reason phrase where the handler gave none.
///
/// OpenAPI 3.1 requires one on every response, and orval validates the document before it
/// generates anything. utoipa 5 wrote `""` for a bare `(status = 404)`; utoipa 6 leaves an empty
/// description out altogether, which made those responses invalid and the client ungeneratable.
struct DescribeResponses;

impl utoipa::Modify for DescribeResponses {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        for item in openapi.paths.paths.values_mut() {
            let operations = [
                &mut item.get,
                &mut item.put,
                &mut item.post,
                &mut item.delete,
                &mut item.options,
                &mut item.head,
                &mut item.patch,
                &mut item.trace,
            ];
            for operation in operations.into_iter().flatten() {
                for (status, response) in &mut operation.responses.responses {
                    if let utoipa::openapi::RefOr::T(response) = response
                        && response.description.is_empty()
                    {
                        response.description = status
                            .parse::<u16>()
                            .ok()
                            .and_then(|code| StatusCode::from_u16(code).ok())
                            .and_then(|code| code.canonical_reason())
                            .unwrap_or("Response")
                            .to_owned();
                    }
                }
            }
        }
    }
}

/// Shared, cheap-to-clone application state.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub files: Arc<AttachmentStore>,
    pub mailer: Arc<Mailer>,
    /// Google Maps, when `[maps] api_key` is set.
    pub maps: Option<Arc<MapsClient>>,
    pub login_throttle: Arc<LoginThrottle>,
    /// The phone calendar's last good login (`dav::require_basic`).
    pub dav_logins: Arc<dav::Logins>,
}

impl AppState {
    /// Builds the shared state. Must be called from within the Tokio runtime — the SMTP
    /// transport starts its connection pool here.
    pub fn new(pool: PgPool, config: Arc<Config>) -> AppResult<Self> {
        let files = Arc::new(AttachmentStore::new(config.storage.attachments_dir.clone()));
        let mailer = Arc::new(Mailer::from_config(&config)?);
        let maps = MapsClient::from_config(&config)?.map(Arc::new);
        Ok(Self {
            pool,
            config,
            files,
            mailer,
            maps,
            login_throttle: Arc::new(LoginThrottle::default()),
            dav_logins: Arc::new(dav::Logins::default()),
        })
    }
}

/// Applies the database migrations bundled with the binary.
pub async fn run_migrations(pool: &PgPool) -> AppResult<()> {
    sqlx::migrate!("./migrations")
        .run(pool)
        .await
        .map_err(|error| AppError::internal("applying migrations", error))
}

/// Assembles the whole application: `/api`, health, metrics and the embedded frontend.
pub async fn build_app(state: AppState) -> AppResult<Router> {
    // Installed here so the very first request is already counted.
    metrics::install();

    let store = session_store::PostgresSessionStore::new(state.pool.clone());

    let session_layer = SessionManagerLayer::new(store)
        .with_name(state.config.server.session_cookie.clone())
        .with_http_only(true)
        .with_same_site(SameSite::Lax)
        // The Pi is reached over TLS in production; behind plain HTTP the cookie must still work.
        .with_secure(state.config.server.base_url.starts_with("https://"))
        .with_expiry(Expiry::OnInactivity(CookieDuration::days(
            SESSION_LIFETIME_DAYS,
        )));

    let upload_limit = state.config.max_upload_bytes();

    // Unknown /api paths answer with a problem document instead of the SPA's index.html,
    // and the auth middleware covers that fallback too — an anonymous caller never learns
    // which API paths exist.
    let protected = api::protected_routes()
        .fallback(api_not_found)
        .layer(middleware::from_fn(auth::require_auth));

    let api = Router::new().nest("/auth", auth::routes()).merge(protected);
    // The phone's calendar signs in on every request, outside the session (`dav`).
    let dav = if state.config.dav.enabled {
        dav::routes(state.clone())
    } else {
        Router::new()
    };

    Ok(Router::new()
        .nest("/api", api)
        .merge(dav)
        .route("/healthz", get(healthz))
        // Scraped locally by Prometheus; no session, like the health probe.
        .route("/metrics", get(metrics::scrape))
        .fallback(static_assets::handler)
        // The frontend is served from disk now, so gzip the JS and CSS on the way out.
        .layer(CompressionLayer::new())
        // One limit for every body, the configured `[storage] max_upload_mb`. axum's own default
        // of 2 MB for an extracted body is switched off: it applies to multipart uploads too,
        // and refused every photo from a phone's camera as a malformed request.
        .layer(RequestBodyLimitLayer::new(upload_limit))
        .layer(DefaultBodyLimit::disable())
        .layer(session_layer)
        .layer(middleware::from_fn(metrics::track))
        .layer(TraceLayer::new_for_http())
        // Outermost, so every answer says which release gave it — the API's, a refusal, the
        // health probe, the frontend's files.
        .layer(SetResponseHeaderLayer::overriding(
            VERSION_HEADER,
            version_header_value(),
        ))
        .with_state(state))
}

/// How long the probe waits for the database before it says no.
const HEALTH_DATABASE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Health probe for the container health check and the monitoring timer
/// (`deploy/k-vet-health@.service`): "ok" only when the database answers, because a k-vet that
/// cannot reach it serves nothing the vet could use. No session required.
async fn healthz(State(state): State<AppState>) -> (StatusCode, &'static str) {
    let probe = sqlx::query_scalar!(r#"SELECT 1 AS "one!""#).fetch_one(&state.pool);
    match tokio::time::timeout(HEALTH_DATABASE_TIMEOUT, probe).await {
        Ok(Ok(_)) => (StatusCode::OK, "ok"),
        Ok(Err(error)) => {
            tracing::warn!(%error, "health probe: the database does not answer");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable")
        }
        Err(_) => {
            tracing::warn!("health probe: the database did not answer in time");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable")
        }
    }
}

async fn api_not_found() -> AppError {
    AppError::NotFound
}
