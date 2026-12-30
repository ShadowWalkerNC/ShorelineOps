use crate::{
    auth::{
        Role, StaffIdentity, authenticate_headers, hash_password, random_hex, session_expiry_secs,
        sha256_hex, validate_password, verify_password,
    },
    db::{SCHEMA_VERSION, append_audit, validate_facility_name},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use shorelineops_core::{
    ExclusionReason, PortionKey, PrintedTicket, ReviewedDisposition, ReviewedTicket,
    TicketRevision,
    clinical::{
        RecipeClinicalSpec, RecipeNutrients, ResidentClinicalProfile, TraySafetyVerdict,
        evaluate_tray_safety, normalize_canonical_allergen,
    },
    estimate_food_cost,
    paper::render_meal_selection_ticket,
    reconcile,
};
use sqlx::{Row, SqlitePool};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

pub const API_VERSION: u8 = 1;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }

    fn unprocessable(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, message)
    }

    fn internal(err: impl std::fmt::Display) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
    }
}

impl From<(StatusCode, &'static str)> for ApiError {
    fn from((status, message): (StatusCode, &'static str)) -> Self {
        Self::new(status, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}

fn require_wing(actor: &StaffIdentity, wing: Option<&str>) -> Result<(), ApiError> {
    if actor.wing_id.is_some() && actor.wing_id.as_deref() != wing {
        return Err(ApiError::forbidden("Outside assigned wing."));
    }
    Ok(())
}

// Only site-wide staff can register a new wing. A scoped caller can supply a
// label for the existing wire format, never an assignment or an authority ID.
async fn resolve_wing(
    conn: &mut sqlx::SqliteConnection,
    actor: &StaffIdentity,
    name: &str,
) -> Result<String, ApiError> {
    if name.is_empty() || name == "*" || name.chars().any(char::is_control) {
        return Err(ApiError::bad_request("A specific wing is required."));
    }
    if actor.wing_id.is_none() {
        sqlx::query("INSERT INTO wings(name) VALUES (?) ON CONFLICT(name) DO NOTHING")
            .bind(name)
            .execute(&mut *conn)
            .await
            .map_err(ApiError::internal)?;
    }
    let wing: Option<String> = sqlx::query_scalar("SELECT id FROM wings WHERE name = ?")
        .bind(name)
        .fetch_optional(conn)
        .await
        .map_err(ApiError::internal)?;
    require_wing(actor, wing.as_deref())?;
    wing.ok_or_else(|| ApiError::forbidden("Outside assigned wing."))
}

async fn require_packet(
    conn: &mut sqlx::SqliteConnection,
    actor: &StaffIdentity,
    packet: &str,
) -> Result<(), ApiError> {
    if actor.wing_id.is_some() {
        let wing: Option<String> =
            sqlx::query_scalar("SELECT wing_id FROM single_wing_packets WHERE packet_id = ?")
                .bind(packet)
                .fetch_optional(conn)
                .await
                .map_err(ApiError::internal)?;
        require_wing(actor, wing.as_deref())?;
    }
    Ok(())
}

pub fn router(pool: SqlitePool) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/setup", get(setup_status))
        .route("/api/v1/setup/initialize", post(setup_initialize))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/me", get(me))
        .route("/api/v1/staff", get(list_staff).post(create_staff))
        .route("/api/v1/staff/{id}/deactivate", post(deactivate_staff))
        .route("/api/v1/staff/{id}/review-scope", post(review_scope))
        .route("/api/v1/residents/{id}", get(get_resident))
        .route("/api/v1/audit", get(list_audit))
        .route(
            "/api/v1/residents",
            get(list_residents).post(create_resident),
        )
        .route(
            "/api/v1/residents/{id}/diet-order",
            put(update_resident_diet_order),
        )
        .route("/api/v1/recipes", get(list_recipes).post(create_recipe))
        .route("/api/v1/recipes/{id}", put(update_recipe))
        .route(
            "/api/v1/recipes/{id}/verify-clinical",
            post(verify_recipe_clinical),
        )
        .route("/api/v1/packets", get(list_packets).post(create_packet))
        .route("/api/v1/packets/{id}", get(get_packet_detail))
        .route(
            "/api/v1/packets/{id}/tickets/{ticket_id}/html",
            get(get_ticket_html),
        )
        .route("/api/v1/packets/{id}/returns", post(record_return))
        .route("/api/v1/packets/{id}/reviews", post(submit_review))
        .route("/api/v1/packets/{id}/release-tally", post(release_tally))
        .with_state(pool)
}

#[derive(Serialize)]
pub struct Health {
    pub status: &'static str,
    pub api_version: u8,
}

pub async fn health(State(pool): State<SqlitePool>) -> (StatusCode, Json<Health>) {
    let available = matches!(
        tokio::time::timeout(
            Duration::from_secs(3),
            sqlx::query_scalar::<_, i64>("PRAGMA user_version").fetch_one(&pool),
        )
        .await,
        Ok(Ok(SCHEMA_VERSION))
    );
    let (code, status) = if available {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    };
    (
        code,
        Json(Health {
            status,
            api_version: API_VERSION,
        }),
    )
}

#[derive(Serialize)]
pub struct SetupStatus {
    pub facility_initialized: bool,
    pub has_admin: bool,
    pub facility_name: Option<String>,
}

pub async fn setup_status(State(pool): State<SqlitePool>) -> Result<Json<SetupStatus>, StatusCode> {
    let facility_name: Option<String> = tokio::time::timeout(
        Duration::from_secs(3),
        sqlx::query_scalar("SELECT name FROM facility WHERE id = 1").fetch_optional(&pool),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let has_admin: bool = tokio::time::timeout(
        Duration::from_secs(3),
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM staff_users WHERE role = 'admin')")
            .fetch_one(&pool),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    Ok(Json(SetupStatus {
        facility_initialized: facility_name.is_some(),
        has_admin,
        facility_name,
    }))
}

#[derive(Deserialize)]
pub struct SetupInitializeRequest {
    pub facility_name: String,
    pub admin_username: String,
    pub admin_display_name: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct SetupInitializeResponse {
    pub facility_name: String,
    pub admin_username: String,
}

fn validate_username(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.len() < 2
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
    {
        return Err(ApiError::bad_request(
            "Username must be 2 to 64 ASCII letters, numbers, '.', '_', or '-'.",
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}

async fn setup_initialize(
    State(pool): State<SqlitePool>,
    Json(req): Json<SetupInitializeRequest>,
) -> Result<Json<SetupInitializeResponse>, ApiError> {
    let username = validate_username(&req.admin_username)?;
    let display_name = req.admin_display_name.trim().to_owned();
    if display_name.is_empty() || display_name.chars().any(char::is_control) {
        return Err(ApiError::bad_request("Admin display name is required."));
    }
    validate_password(&req.password).map_err(ApiError::bad_request)?;
    let password_hash = hash_password(&req.password).map_err(ApiError::internal)?;

    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;

    let existing_users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM staff_users")
        .fetch_one(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    if existing_users > 0 {
        return Err(ApiError::conflict(
            "Facility onboarding has already been completed.",
        ));
    }

    let existing_facility: Option<String> =
        sqlx::query_scalar("SELECT name FROM facility WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await
            .map_err(ApiError::internal)?;

    let facility_name = match existing_facility {
        Some(name) => name,
        None => {
            let validated = validate_facility_name(req.facility_name)
                .map_err(|err| ApiError::bad_request(err.to_string()))?;
            sqlx::query("INSERT INTO facility (id, name) VALUES (1, ?)")
                .bind(&validated)
                .execute(&mut *tx)
                .await
                .map_err(ApiError::internal)?;
            validated
        }
    };

    let admin_id = format!("usr-{}", random_hex(8).map_err(ApiError::internal)?);
    sqlx::query(
        "INSERT INTO staff_users (id, username, display_name, role, unit_scope, password_hash, active, site_wide_approved)
         VALUES (?, ?, ?, 'admin', '*', ?, 1, 1)",
    )
    .bind(&admin_id)
    .bind(&username)
    .bind(&display_name)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    append_audit(
        &mut tx,
        Some(&admin_id),
        &username,
        "admin",
        "SETUP_INITIALIZE_ADMIN",
        "facility",
        "1",
        "SUCCESS",
        &serde_json::json!({ "facility_name": facility_name }).to_string(),
    )
    .await
    .map_err(ApiError::internal)?;

    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Json(SetupInitializeResponse {
        facility_name,
        admin_username: username,
    }))
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    pub token: String,
    pub user: StaffIdentity,
}

async fn login(
    State(pool): State<SqlitePool>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let username = req.username.trim().to_ascii_lowercase();
    let row = sqlx::query(
        "SELECT id, username, display_name, role, unit_scope, wing_id, password_hash, active
         FROM staff_users WHERE username = ?",
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await
    .map_err(ApiError::internal)?;

    let Some(row) = row else {
        let mut tx = pool.begin().await.map_err(ApiError::internal)?;
        append_audit(
            &mut tx,
            None,
            &username,
            "unknown",
            "AUTH_LOGIN_FAILED",
            "staff_session",
            &username,
            "DENIED",
            "{}",
        )
        .await
        .map_err(ApiError::internal)?;
        tx.commit().await.map_err(ApiError::internal)?;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "Invalid username or password.",
        ));
    };

    let active: i64 = row.get("active");
    let stored_hash: String = row.get("password_hash");
    if active != 1 || !verify_password(&req.password, &stored_hash) {
        let user_id: String = row.get("id");
        let role_str: String = row.get("role");
        let mut tx = pool.begin().await.map_err(ApiError::internal)?;
        append_audit(
            &mut tx,
            Some(&user_id),
            &username,
            &role_str,
            "AUTH_LOGIN_FAILED",
            "staff_session",
            &user_id,
            "DENIED",
            "{}",
        )
        .await
        .map_err(ApiError::internal)?;
        tx.commit().await.map_err(ApiError::internal)?;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "Invalid username or password.",
        ));
    }

    let role_raw: String = row.get("role");
    let role = Role::parse(&role_raw).ok_or_else(|| ApiError::internal("Invalid stored role"))?;
    let user = StaffIdentity {
        id: row.get("id"),
        username: row.get("username"),
        display_name: row.get("display_name"),
        role,
        unit_scope: row.get("unit_scope"),
        wing_id: row.get("wing_id"),
    };

    let token = random_hex(32).map_err(ApiError::internal)?;
    let token_hash = sha256_hex(token.as_bytes());
    let expires_at = session_expiry_secs();

    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let inserted = sqlx::query(
        "INSERT INTO staff_sessions (token_hash, staff_id, expires_at, tenant_id, site_id)
        SELECT ?, u.id, ?, site.tenant_id, site.site_id
        FROM authorized_staff u CROSS JOIN site_identity site
        WHERE u.id = ? AND u.active = 1 AND u.password_hash = ? AND u.role = ?
          AND u.unit_scope = ? AND u.wing_id IS ?",
    )
    .bind(&token_hash)
    .bind(expires_at)
    .bind(&user.id)
    .bind(&stored_hash)
    .bind(user.role.as_str())
    .bind(&user.unit_scope)
    .bind(&user.wing_id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    if inserted.rows_affected() != 1 {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "Staff access unavailable.",
        ));
    }

    append_audit(
        &mut tx,
        Some(&user.id),
        &user.username,
        user.role.as_str(),
        "AUTH_LOGIN",
        "staff_session",
        &user.id,
        "SUCCESS",
        "{}",
    )
    .await
    .map_err(ApiError::internal)?;

    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Json(AuthResponse { token, user }))
}

async fn logout(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (user, token_hash) = authenticate_headers(&mut tx, &headers).await?;
    let now = crate::auth::now_epoch_secs();
    sqlx::query("UPDATE staff_sessions SET revoked_at = ? WHERE token_hash = ?")
        .bind(now)
        .bind(&token_hash)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    append_audit(
        &mut tx,
        Some(&user.id),
        &user.username,
        user.role.as_str(),
        "AUTH_LOGOUT",
        "staff_session",
        &user.id,
        "SUCCESS",
        "{}",
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn me(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
) -> Result<Json<StaffIdentity>, ApiError> {
    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let (user, _) = authenticate_headers(&mut tx, &headers).await?;
    Ok(Json(user))
}

#[derive(Serialize)]
struct StaffSummary {
    id: String,
    username: String,
    display_name: String,
    role: String,
    unit_scope: String,
    active: bool,
    scope_review_required: bool,
}

#[derive(Deserialize)]
struct CreateStaffRequest {
    username: String,
    display_name: String,
    role: String,
    unit_scope: Option<String>,
    #[serde(default)]
    confirm_site_wide: bool,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeReview {
    unit_scope: String,
    reason: String,
}

async fn review_scope(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ScopeReview>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if actor.wing_id.is_some() || !actor.role.can_manage_staff() || actor.id == id {
        return Err(ApiError::forbidden(
            "Another site administrator must review access.",
        ));
    }
    let reason = req.reason.trim();
    if reason.is_empty() || reason.chars().count() > 240 || reason.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "A short access review reason is required.",
        ));
    }
    let scope = req.unit_scope.trim();
    let wing = if scope == "*" {
        None
    } else {
        Some(resolve_wing(&mut tx, &actor, scope).await?)
    };
    let result = sqlx::query(
        "UPDATE staff_users SET unit_scope = ?, wing_id = ?, site_wide_approved = ?
         WHERE id = ? AND active = 1 AND unit_scope = '*' AND wing_id IS NULL AND site_wide_approved = 0"
    ).bind(scope).bind(wing).bind(scope == "*").bind(&id)
        .execute(&mut *tx).await.map_err(ApiError::internal)?;
    if result.rows_affected() != 1 {
        return Err(ApiError::conflict("Account is not awaiting scope review."));
    }
    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "STAFF_SCOPE_REVIEW",
        "staff_user",
        &id,
        "SUCCESS",
        &serde_json::json!({"unit_scope": scope, "reason": reason}).to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Json(serde_json::json!({"ok":true})))
}

async fn deactivate_staff(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if !actor.role.can_manage_staff() || actor.wing_id.is_some() || actor.id == id {
        return Err(ApiError::forbidden(
            "Site administrator required. Cannot deactivate yourself.",
        ));
    }
    // The database trigger revokes every session in this same transaction.
    let result = sqlx::query("UPDATE staff_users SET active = 0 WHERE id = ? AND active = 1")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    if result.rows_affected() != 1 {
        return Err(ApiError::not_found("Active staff account not found."));
    }
    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "STAFF_DEACTIVATE",
        "staff_user",
        &id,
        "SUCCESS",
        "{}",
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Json(serde_json::json!({"ok":true})))
}

async fn list_staff(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
) -> Result<Json<Vec<StaffSummary>>, ApiError> {
    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let (user, _) = authenticate_headers(&mut tx, &headers).await?;
    if user.wing_id.is_some() || !user.role.can_manage_staff() {
        return Err(ApiError::forbidden(
            "Only facility administrators may view or manage staff accounts.",
        ));
    }
    let rows = sqlx::query(
        "SELECT id, username, display_name, role, unit_scope, active,
                (unit_scope = '*' AND site_wide_approved = 0) AS scope_review_required
         FROM staff_users ORDER BY username ASC",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(
        rows.into_iter()
            .map(|row| StaffSummary {
                id: row.get("id"),
                username: row.get("username"),
                display_name: row.get("display_name"),
                role: row.get("role"),
                unit_scope: row.get("unit_scope"),
                active: row.get::<i64, _>("active") == 1,
                scope_review_required: row.get("scope_review_required"),
            })
            .collect(),
    ))
}

async fn create_staff(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Json(req): Json<CreateStaffRequest>,
) -> Result<(StatusCode, Json<StaffSummary>), ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if actor.wing_id.is_some() || !actor.role.can_manage_staff() {
        return Err(ApiError::forbidden(
            "Only facility administrators may create staff accounts.",
        ));
    }
    let username = validate_username(&req.username)?;
    let display_name = req.display_name.trim().to_owned();
    if display_name.is_empty() || display_name.chars().any(char::is_control) {
        return Err(ApiError::bad_request("Display name is required."));
    }
    let role =
        Role::parse(&req.role).ok_or_else(|| ApiError::bad_request("Invalid staff role."))?;
    let unit_scope = req.unit_scope.as_deref().unwrap_or("").trim().to_owned();
    // Earlier desktop builds prefilled '*'. Require an explicit indication
    // from a client that supports scope confirmation.
    if (unit_scope == "*") != req.confirm_site_wide {
        return Err(ApiError::bad_request(
            "Confirm site-wide access or specify one wing.",
        ));
    }
    let wing_id = if unit_scope == "*" {
        None
    } else {
        Some(resolve_wing(&mut tx, &actor, &unit_scope).await?)
    };
    let password_hash = hash_password(&req.password).map_err(ApiError::bad_request)?;
    let staff_id = format!("usr-{}", random_hex(8).map_err(ApiError::internal)?);

    let res = sqlx::query(
        "INSERT INTO staff_users (id, username, display_name, role, unit_scope, wing_id, password_hash, active, site_wide_approved)
         VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?)",
    )
    .bind(&staff_id)
    .bind(&username)
    .bind(&display_name)
    .bind(role.as_str())
    .bind(&unit_scope)
    .bind(&wing_id)
    .bind(&password_hash)
    .bind(unit_scope == "*")
    .execute(&mut *tx)
    .await;

    if let Err(err) = res {
        if err.to_string().contains("UNIQUE") {
            return Err(ApiError::conflict("Username already exists."));
        }
        return Err(ApiError::internal(err));
    }

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "STAFF_CREATE",
        "staff_user",
        &staff_id,
        "SUCCESS",
        &serde_json::json!({ "username": username, "role": role.as_str(), "unit_scope": unit_scope })
            .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    Ok((
        StatusCode::CREATED,
        Json(StaffSummary {
            id: staff_id,
            username,
            display_name,
            role: role.as_str().to_owned(),
            unit_scope,
            active: true,
            scope_review_required: false,
        }),
    ))
}

#[derive(Serialize)]
struct AuditEntry {
    id: i64,
    actor_username: String,
    actor_role: String,
    action: String,
    target_type: String,
    target_id: String,
    outcome: String,
    detail_json: String,
    created_at: String,
}

async fn list_audit(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
) -> Result<Json<Vec<AuditEntry>>, ApiError> {
    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let (user, _) = authenticate_headers(&mut tx, &headers).await?;
    if user.wing_id.is_some() || !user.role.can_view_audit() {
        return Err(ApiError::forbidden(
            "Role is not permitted to view audit records.",
        ));
    }
    let rows = sqlx::query(
        "SELECT id, actor_username, actor_role, action, target_type, target_id, outcome, detail_json, created_at
         FROM audit_log ORDER BY id DESC LIMIT 200",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(
        rows.into_iter()
            .map(|row| AuditEntry {
                id: row.get("id"),
                actor_username: row.get("actor_username"),
                actor_role: row.get("actor_role"),
                action: row.get("action"),
                target_type: row.get("target_type"),
                target_id: row.get("target_id"),
                outcome: row.get("outcome"),
                detail_json: row.get("detail_json"),
                created_at: row.get("created_at"),
            })
            .collect(),
    ))
}

#[derive(Serialize)]
struct ResidentDto {
    id: String,
    resident_code: String,
    full_name: String,
    unit_name: String,
    room: String,
    status: String,
    is_npo: bool,
    diet_type: String,
    food_texture: String,
    liquid_consistency: String,
    allergies: Vec<String>,
    fluid_restriction_ml: Option<u32>,
    diet_order_version: u64,
}

#[derive(Deserialize)]
struct CreateResidentRequest {
    resident_code: String,
    full_name: String,
    unit_name: String,
    room: String,
    is_npo: bool,
    diet_type: String,
    food_texture: String,
    liquid_consistency: String,
    allergies: Vec<String>,
    fluid_restriction_ml: Option<u32>,
}

#[derive(Deserialize)]
struct UpdateDietOrderRequest {
    is_npo: bool,
    diet_type: String,
    food_texture: String,
    liquid_consistency: String,
    allergies: Vec<String>,
    fluid_restriction_ml: Option<u32>,
    status: Option<String>,
    change_reason: String,
}

fn row_to_resident(row: &sqlx::sqlite::SqliteRow) -> Result<ResidentDto, ApiError> {
    let allergies_raw: String = row.get("allergies_json");
    let allergies: Vec<String> =
        serde_json::from_str(&allergies_raw).map_err(ApiError::internal)?;
    let fluid_raw: Option<i64> = row.get("fluid_restriction_ml");
    let version_raw: i64 = row.get("diet_order_version");
    Ok(ResidentDto {
        id: row.get("id"),
        resident_code: row.get("resident_code"),
        full_name: row.get("full_name"),
        unit_name: row.get("unit_name"),
        room: row.get("room"),
        status: row.get("status"),
        is_npo: row.get::<i64, _>("is_npo") == 1,
        diet_type: row.get("diet_type"),
        food_texture: row.get("food_texture"),
        liquid_consistency: row.get("liquid_consistency"),
        allergies,
        fluid_restriction_ml: fluid_raw.and_then(|v| u32::try_from(v).ok()),
        diet_order_version: u64::try_from(version_raw).unwrap_or(1),
    })
}

async fn get_resident(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<ResidentDto>, ApiError> {
    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    let row = scoped_resident(&mut tx, &actor, &id).await?;
    row_to_resident(&row).map(Json)
}

async fn scoped_resident(
    conn: &mut sqlx::SqliteConnection,
    actor: &StaffIdentity,
    id: &str,
) -> Result<sqlx::sqlite::SqliteRow, ApiError> {
    sqlx::query("SELECT * FROM residents WHERE id = ?1 AND (?2 IS NULL OR wing_id = ?2)")
        .bind(id)
        .bind(&actor.wing_id)
        .fetch_optional(conn)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            if actor.wing_id.is_some() {
                ApiError::forbidden("Outside assigned wing.")
            } else {
                ApiError::not_found("Resident not found.")
            }
        })
}

async fn list_residents(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
) -> Result<Json<Vec<ResidentDto>>, ApiError> {
    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    let rows = sqlx::query(
        "SELECT id, resident_code, full_name, unit_name, room, status, is_npo,
                diet_type, food_texture, liquid_consistency, allergies_json,
                fluid_restriction_ml, diet_order_version
         FROM residents WHERE (?1 IS NULL OR wing_id = ?1) ORDER BY room ASC, full_name ASC",
    )
    .bind(&actor.wing_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    rows.iter()
        .map(row_to_resident)
        .collect::<Result<Vec<_>, _>>()
        .map(Json)
}

async fn create_resident(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Json(req): Json<CreateResidentRequest>,
) -> Result<(StatusCode, Json<ResidentDto>), ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if !actor.role.can_edit_residents() {
        return Err(ApiError::forbidden(
            "Only clinical dietitians or nurses may create or modify resident diet orders.",
        ));
    }
    if req.resident_code.trim().is_empty()
        || req.full_name.trim().is_empty()
        || req.unit_name.trim().is_empty()
        || req.room.trim().is_empty()
        || req.diet_type.trim().is_empty()
        || req.food_texture.trim().is_empty()
        || req.liquid_consistency.trim().is_empty()
    {
        return Err(ApiError::bad_request(
            "All resident clinical fields are required.",
        ));
    }

    let wing_id = resolve_wing(&mut tx, &actor, req.unit_name.trim()).await?;
    let id = format!("res-{}", random_hex(8).map_err(ApiError::internal)?);
    let allergies: Vec<String> = req
        .allergies
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let allergies_json = serde_json::to_string(&allergies).map_err(ApiError::internal)?;

    let insert = sqlx::query(
        "INSERT INTO residents (
            id, resident_code, full_name, unit_name, room, status, is_npo,
            diet_type, food_texture, liquid_consistency, allergies_json,
            fluid_restriction_ml, diet_order_version, updated_by, wing_id
        ) VALUES (?, ?, ?, ?, ?, 'active', ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&id)
    .bind(req.resident_code.trim())
    .bind(req.full_name.trim())
    .bind(req.unit_name.trim())
    .bind(req.room.trim())
    .bind(i64::from(req.is_npo))
    .bind(req.diet_type.trim())
    .bind(req.food_texture.trim())
    .bind(req.liquid_consistency.trim())
    .bind(&allergies_json)
    .bind(req.fluid_restriction_ml.map(i64::from))
    .bind(&actor.id)
    .bind(&wing_id)
    .execute(&mut *tx)
    .await;

    if let Err(err) = insert {
        if err.to_string().contains("UNIQUE") {
            return Err(ApiError::conflict("Resident code already exists."));
        }
        return Err(ApiError::internal(err));
    }

    sqlx::query(
        "INSERT INTO diet_order_revisions (
            resident_id, version, is_npo, diet_type, food_texture, liquid_consistency,
            allergies_json, fluid_restriction_ml, changed_by, change_reason
        ) VALUES (?, 1, ?, ?, ?, ?, ?, ?, ?, 'Initial clinical order')",
    )
    .bind(&id)
    .bind(i64::from(req.is_npo))
    .bind(req.diet_type.trim())
    .bind(req.food_texture.trim())
    .bind(req.liquid_consistency.trim())
    .bind(&allergies_json)
    .bind(req.fluid_restriction_ml.map(i64::from))
    .bind(&actor.id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "RESIDENT_CREATE",
        "resident",
        &id,
        "SUCCESS",
        &serde_json::json!({ "resident_code": req.resident_code.trim(), "diet_type": req.diet_type.trim() })
            .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    Ok((
        StatusCode::CREATED,
        Json(ResidentDto {
            id,
            resident_code: req.resident_code.trim().to_owned(),
            full_name: req.full_name.trim().to_owned(),
            unit_name: req.unit_name.trim().to_owned(),
            room: req.room.trim().to_owned(),
            status: "active".to_owned(),
            is_npo: req.is_npo,
            diet_type: req.diet_type.trim().to_owned(),
            food_texture: req.food_texture.trim().to_owned(),
            liquid_consistency: req.liquid_consistency.trim().to_owned(),
            allergies,
            fluid_restriction_ml: req.fluid_restriction_ml,
            diet_order_version: 1,
        }),
    ))
}

async fn update_resident_diet_order(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateDietOrderRequest>,
) -> Result<Json<ResidentDto>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if !actor.role.can_edit_residents() {
        return Err(ApiError::forbidden(
            "Only clinical dietitians or nurses may modify diet orders.",
        ));
    }
    if req.change_reason.trim().is_empty()
        || req.diet_type.trim().is_empty()
        || req.food_texture.trim().is_empty()
        || req.liquid_consistency.trim().is_empty()
    {
        return Err(ApiError::bad_request(
            "Diet type, texture, liquid consistency, and change reason are required.",
        ));
    }

    let allergies: Vec<String> = req
        .allergies
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let allergies_json = serde_json::to_string(&allergies).map_err(ApiError::internal)?;

    let row = scoped_resident(&mut tx, &actor, &id).await?;
    let status = req
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| row.get("status"));
    if !matches!(status, "active" | "discharged") {
        return Err(ApiError::bad_request("Invalid resident status."));
    }

    let next_version = row.get::<i64, _>("diet_order_version") + 1;
    sqlx::query(
        "UPDATE residents
         SET status = ?, is_npo = ?, diet_type = ?, food_texture = ?, liquid_consistency = ?,
             allergies_json = ?, fluid_restriction_ml = ?, diet_order_version = ?,
             updated_by = ?, updated_at = CURRENT_TIMESTAMP
         WHERE id = ?",
    )
    .bind(status)
    .bind(i64::from(req.is_npo))
    .bind(req.diet_type.trim())
    .bind(req.food_texture.trim())
    .bind(req.liquid_consistency.trim())
    .bind(&allergies_json)
    .bind(req.fluid_restriction_ml.map(i64::from))
    .bind(next_version)
    .bind(&actor.id)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    sqlx::query(
        "INSERT INTO diet_order_revisions (
            resident_id, version, is_npo, diet_type, food_texture, liquid_consistency,
            allergies_json, fluid_restriction_ml, changed_by, change_reason
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(next_version)
    .bind(i64::from(req.is_npo))
    .bind(req.diet_type.trim())
    .bind(req.food_texture.trim())
    .bind(req.liquid_consistency.trim())
    .bind(&allergies_json)
    .bind(req.fluid_restriction_ml.map(i64::from))
    .bind(&actor.id)
    .bind(req.change_reason.trim())
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "DIET_ORDER_UPDATE",
        "resident",
        &id,
        "SUCCESS",
        &serde_json::json!({
            "diet_order_version": next_version,
            "is_npo": req.is_npo,
            "diet_type": req.diet_type.trim(),
            "food_texture": req.food_texture.trim(),
            "reason": req.change_reason.trim()
        })
        .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;

    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Json(ResidentDto {
        id,
        resident_code: row.get("resident_code"),
        full_name: row.get("full_name"),
        unit_name: row.get("unit_name"),
        room: row.get("room"),
        status: status.to_owned(),
        is_npo: req.is_npo,
        diet_type: req.diet_type.trim().to_owned(),
        food_texture: req.food_texture.trim().to_owned(),
        liquid_consistency: req.liquid_consistency.trim().to_owned(),
        allergies,
        fluid_restriction_ml: req.fluid_restriction_ml,
        diet_order_version: u64::try_from(next_version).unwrap_or(1),
    }))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecipeDto {
    pub id: String,
    pub recipe_version: String,
    pub name: String,
    pub portion_code: String,
    pub texture_code: String,
    pub iddsi_food_level: Option<u8>,
    pub iddsi_liquid_level: Option<u8>,
    pub allergens: Vec<String>,
    pub approved_diets: Vec<String>,
    pub clinical_verified: bool,
    pub verified_by: Option<String>,
    pub cost_cents: Option<u64>,
    pub calories: Option<f64>,
    pub protein_g: Option<f64>,
    pub carbs_g: Option<f64>,
    pub sugar_g: Option<f64>,
    pub sat_fat_g: Option<f64>,
    pub sodium_mg: Option<f64>,
    pub potassium_mg: Option<f64>,
    pub phosphorus_mg: Option<f64>,
    pub fluid_ml: Option<u32>,
}

#[derive(Deserialize)]
struct RecipeUpsertRequest {
    recipe_version: String,
    name: String,
    portion_code: String,
    texture_code: String,
    iddsi_food_level: Option<u8>,
    iddsi_liquid_level: Option<u8>,
    allergens: Vec<String>,
    approved_diets: Vec<String>,
    cost_cents: Option<u64>,
    calories: Option<f64>,
    protein_g: Option<f64>,
    carbs_g: Option<f64>,
    sugar_g: Option<f64>,
    sat_fat_g: Option<f64>,
    sodium_mg: Option<f64>,
    potassium_mg: Option<f64>,
    phosphorus_mg: Option<f64>,
    fluid_ml: Option<u32>,
}

fn row_to_recipe(row: &sqlx::sqlite::SqliteRow) -> Result<RecipeDto, ApiError> {
    let allergens_raw: String = row.get("allergens_json");
    let diets_raw: String = row.get("approved_diets_json");
    let food_lvl: Option<i64> = row.get("iddsi_food_level");
    let liquid_lvl: Option<i64> = row.get("iddsi_liquid_level");
    let cost_raw: Option<i64> = row.get("cost_cents");
    let fluid_raw: Option<i64> = row.get("fluid_ml");
    Ok(RecipeDto {
        id: row.get("id"),
        recipe_version: row.get("recipe_version"),
        name: row.get("name"),
        portion_code: row.get("portion_code"),
        texture_code: row.get("texture_code"),
        iddsi_food_level: food_lvl.and_then(|v| u8::try_from(v).ok()),
        iddsi_liquid_level: liquid_lvl.and_then(|v| u8::try_from(v).ok()),
        allergens: serde_json::from_str(&allergens_raw).map_err(ApiError::internal)?,
        approved_diets: serde_json::from_str(&diets_raw).map_err(ApiError::internal)?,
        clinical_verified: row.get::<i64, _>("clinical_verified") == 1,
        verified_by: row.get("verified_by"),
        cost_cents: cost_raw.and_then(|v| u64::try_from(v).ok()),
        calories: row.get("calories"),
        protein_g: row.get("protein_g"),
        carbs_g: row.get("carbs_g"),
        sugar_g: row.get("sugar_g"),
        sat_fat_g: row.get("sat_fat_g"),
        sodium_mg: row.get("sodium_mg"),
        potassium_mg: row.get("potassium_mg"),
        phosphorus_mg: row.get("phosphorus_mg"),
        fluid_ml: fluid_raw.and_then(|v| u32::try_from(v).ok()),
    })
}

async fn list_recipes(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
) -> Result<Json<Vec<RecipeDto>>, ApiError> {
    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let _ = authenticate_headers(&mut tx, &headers).await?;
    let rows = sqlx::query("SELECT * FROM recipes ORDER BY name ASC, texture_code ASC")
        .fetch_all(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    rows.iter()
        .map(row_to_recipe)
        .collect::<Result<Vec<_>, _>>()
        .map(Json)
}

async fn create_recipe(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Json(req): Json<RecipeUpsertRequest>,
) -> Result<(StatusCode, Json<RecipeDto>), ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if actor.wing_id.is_some() || !actor.role.can_edit_recipes() {
        return Err(ApiError::forbidden(
            "Only kitchen managers or dietitians may create recipes.",
        ));
    }
    if req.recipe_version.trim().is_empty()
        || req.name.trim().is_empty()
        || req.portion_code.trim().is_empty()
        || req.texture_code.trim().is_empty()
    {
        return Err(ApiError::bad_request(
            "Recipe name, version, portion code, and texture code are required.",
        ));
    }

    let id = format!("rcp-{}", random_hex(8).map_err(ApiError::internal)?);
    let allergens_json = serde_json::to_string(&req.allergens).map_err(ApiError::internal)?;
    let diets = if req.approved_diets.is_empty() {
        vec!["Regular".to_owned()]
    } else {
        req.approved_diets
    };
    let diets_json = serde_json::to_string(&diets).map_err(ApiError::internal)?;

    sqlx::query(
        "INSERT INTO recipes (
            id, recipe_version, name, portion_code, texture_code, iddsi_food_level, iddsi_liquid_level,
            allergens_json, approved_diets_json, clinical_verified, verified_by, verified_at,
            cost_cents, calories, protein_g, carbs_g, sugar_g, sat_fat_g, sodium_mg,
            potassium_mg, phosphorus_mg, fluid_ml
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, NULL, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(req.recipe_version.trim())
    .bind(req.name.trim())
    .bind(req.portion_code.trim())
    .bind(req.texture_code.trim())
    .bind(req.iddsi_food_level.map(i64::from))
    .bind(req.iddsi_liquid_level.map(i64::from))
    .bind(&allergens_json)
    .bind(&diets_json)
    .bind(req.cost_cents.and_then(|v| i64::try_from(v).ok()))
    .bind(req.calories)
    .bind(req.protein_g)
    .bind(req.carbs_g)
    .bind(req.sugar_g)
    .bind(req.sat_fat_g)
    .bind(req.sodium_mg)
    .bind(req.potassium_mg)
    .bind(req.phosphorus_mg)
    .bind(req.fluid_ml.map(i64::from))
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "RECIPE_CREATE",
        "recipe",
        &id,
        "SUCCESS",
        &serde_json::json!({ "name": req.name.trim(), "recipe_version": req.recipe_version.trim() })
            .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    let row = sqlx::query("SELECT * FROM recipes WHERE id = ?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .map_err(ApiError::internal)?;
    Ok((StatusCode::CREATED, Json(row_to_recipe(&row)?)))
}

async fn update_recipe(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<RecipeUpsertRequest>,
) -> Result<Json<RecipeDto>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if actor.wing_id.is_some() || !actor.role.can_edit_recipes() {
        return Err(ApiError::forbidden(
            "Only kitchen managers or dietitians may update recipes.",
        ));
    }
    if req.recipe_version.trim().is_empty()
        || req.name.trim().is_empty()
        || req.portion_code.trim().is_empty()
        || req.texture_code.trim().is_empty()
    {
        return Err(ApiError::bad_request(
            "Recipe name, version, portion code, and texture code are required.",
        ));
    }

    let allergens_json = serde_json::to_string(&req.allergens).map_err(ApiError::internal)?;
    let diets = if req.approved_diets.is_empty() {
        vec!["Regular".to_owned()]
    } else {
        req.approved_diets
    };
    let diets_json = serde_json::to_string(&diets).map_err(ApiError::internal)?;

    let res = sqlx::query(
        "UPDATE recipes
         SET recipe_version = ?, name = ?, portion_code = ?, texture_code = ?,
             iddsi_food_level = ?, iddsi_liquid_level = ?, allergens_json = ?,
             approved_diets_json = ?, clinical_verified = 0, verified_by = NULL, verified_at = NULL,
             cost_cents = ?, calories = ?, protein_g = ?, carbs_g = ?, sugar_g = ?,
             sat_fat_g = ?, sodium_mg = ?, potassium_mg = ?, phosphorus_mg = ?, fluid_ml = ?,
             updated_at = CURRENT_TIMESTAMP
         WHERE id = ?",
    )
    .bind(req.recipe_version.trim())
    .bind(req.name.trim())
    .bind(req.portion_code.trim())
    .bind(req.texture_code.trim())
    .bind(req.iddsi_food_level.map(i64::from))
    .bind(req.iddsi_liquid_level.map(i64::from))
    .bind(&allergens_json)
    .bind(&diets_json)
    .bind(req.cost_cents.and_then(|v| i64::try_from(v).ok()))
    .bind(req.calories)
    .bind(req.protein_g)
    .bind(req.carbs_g)
    .bind(req.sugar_g)
    .bind(req.sat_fat_g)
    .bind(req.sodium_mg)
    .bind(req.potassium_mg)
    .bind(req.phosphorus_mg)
    .bind(req.fluid_ml.map(i64::from))
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("Recipe not found."));
    }

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "RECIPE_UPDATE_RESET_VERIFICATION",
        "recipe",
        &id,
        "SUCCESS",
        &serde_json::json!({ "recipe_version": req.recipe_version.trim(), "clinical_verified": false })
            .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    let row = sqlx::query("SELECT * FROM recipes WHERE id = ?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(row_to_recipe(&row)?))
}

async fn verify_recipe_clinical(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<RecipeDto>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if actor.wing_id.is_some() || !actor.role.can_verify_clinical_recipes() {
        return Err(ApiError::forbidden(
            "Only a registered dietitian may clinically verify recipes.",
        ));
    }

    let row = sqlx::query("SELECT * FROM recipes WHERE id = ?")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("Recipe not found."))?;
    let recipe = row_to_recipe(&row)?;

    if recipe.iddsi_food_level.is_none() && recipe.iddsi_liquid_level.is_none() {
        return Err(ApiError::unprocessable(
            "Recipe must declare an IDDSI food or liquid level before clinical verification.",
        ));
    }
    if let Some(unmapped) = recipe
        .allergens
        .iter()
        .find(|item| normalize_canonical_allergen(item).is_none())
    {
        return Err(ApiError::unprocessable(format!(
            "Allergen '{unmapped}' does not map to a canonical allergen group."
        )));
    }

    sqlx::query(
        "UPDATE recipes SET clinical_verified = 1, verified_by = ?, verified_at = CURRENT_TIMESTAMP WHERE id = ?",
    )
    .bind(&actor.id)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "RECIPE_CLINICAL_VERIFY",
        "recipe",
        &id,
        "SUCCESS",
        &serde_json::json!({ "verified_by": actor.id, "recipe_version": recipe.recipe_version })
            .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    let updated = sqlx::query("SELECT * FROM recipes WHERE id = ?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(row_to_recipe(&updated)?))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PortionKeyDto {
    recipe_version: String,
    portion_code: String,
    texture_code: String,
}

impl From<&PortionKey> for PortionKeyDto {
    fn from(value: &PortionKey) -> Self {
        Self {
            recipe_version: value.recipe_version.clone(),
            portion_code: value.portion_code.clone(),
            texture_code: value.texture_code.clone(),
        }
    }
}

impl From<&PortionKeyDto> for PortionKey {
    fn from(value: &PortionKeyDto) -> Self {
        Self {
            recipe_version: value.recipe_version.clone(),
            portion_code: value.portion_code.clone(),
            texture_code: value.texture_code.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TicketChoiceEntry {
    portion_key: PortionKeyDto,
    label: String,
    recipe_id: String,
}

#[derive(Serialize)]
struct PacketSummary {
    id: String,
    service_date: String,
    meal: String,
    menu_revision: u64,
    status: String,
    created_at: String,
}

#[derive(Deserialize)]
struct CreatePacketRequest {
    service_date: String,
    meal: String,
    menu_revision: Option<u64>,
    recipe_ids: Vec<String>,
}

async fn list_packets(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
) -> Result<Json<Vec<PacketSummary>>, ApiError> {
    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    let rows = sqlx::query(
        "SELECT id, service_date, meal, menu_revision, status, created_at
         FROM meal_packets WHERE ?1 IS NULL OR id IN
          (SELECT packet_id FROM single_wing_packets WHERE wing_id = ?1)
          ORDER BY created_at DESC",
    )
    .bind(&actor.wing_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(
        rows.into_iter()
            .map(|row| PacketSummary {
                id: row.get("id"),
                service_date: row.get("service_date"),
                meal: row.get("meal"),
                menu_revision: u64::try_from(row.get::<i64, _>("menu_revision")).unwrap_or(1),
                status: row.get("status"),
                created_at: row.get("created_at"),
            })
            .collect(),
    ))
}

async fn create_packet(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Json(req): Json<CreatePacketRequest>,
) -> Result<(StatusCode, Json<PacketSummary>), ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if !actor.role.can_print_packets() {
        return Err(ApiError::forbidden(
            "Only kitchen managers or dietitians may generate meal packets.",
        ));
    }
    if req.service_date.trim().is_empty() || req.meal.trim().is_empty() || req.recipe_ids.is_empty()
    {
        return Err(ApiError::bad_request(
            "Service date, meal, and at least one recipe are required.",
        ));
    }
    let menu_revision = req.menu_revision.unwrap_or(1);

    let mut choices = Vec::with_capacity(req.recipe_ids.len());
    let mut seen_keys = BTreeSet::new();
    for recipe_id in &req.recipe_ids {
        let row = sqlx::query("SELECT * FROM recipes WHERE id = ?")
            .bind(recipe_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(|| ApiError::bad_request(format!("Recipe '{recipe_id}' was not found.")))?;
        let recipe = row_to_recipe(&row)?;
        let key = PortionKey {
            recipe_version: recipe.recipe_version.clone(),
            portion_code: recipe.portion_code.clone(),
            texture_code: recipe.texture_code.clone(),
        };
        if !seen_keys.insert(key.clone()) {
            return Err(ApiError::bad_request(
                "Selected recipes must have distinct (recipe_version, portion_code, texture_code) keys.",
            ));
        }
        let label = format!(
            "{} ({}, {})",
            recipe.name, recipe.portion_code, recipe.texture_code
        );
        choices.push(TicketChoiceEntry {
            portion_key: PortionKeyDto::from(&key),
            label,
            recipe_id: recipe.id,
        });
    }

    let residents = sqlx::query(
        "SELECT id, diet_order_version, wing_id FROM residents WHERE status = 'active' AND (?1 IS NULL OR wing_id = ?1) ORDER BY room ASC",
    )
    .bind(&actor.wing_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    if residents.is_empty() {
        return Err(ApiError::unprocessable(
            "No active residents exist to generate a meal packet.",
        ));
    }

    let packet_id = format!("pkt-{}", random_hex(6).map_err(ApiError::internal)?);
    let recipe_ids_json = serde_json::to_string(&req.recipe_ids).map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO meal_packets (id, service_date, meal, menu_revision, recipe_ids_json, status, created_by)
         VALUES (?, ?, ?, ?, ?, 'printed', ?)",
    )
    .bind(&packet_id)
    .bind(req.service_date.trim())
    .bind(req.meal.trim())
    .bind(i64::try_from(menu_revision).unwrap_or(1))
    .bind(&recipe_ids_json)
    .bind(&actor.id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    let portion_keys: Vec<PortionKeyDto> = choices.iter().map(|c| c.portion_key.clone()).collect();
    let choices_json = serde_json::to_string(&portion_keys).map_err(ApiError::internal)?;
    let recipe_map_json = serde_json::to_string(&choices).map_err(ApiError::internal)?;
    let labels_pairs: Vec<(PortionKeyDto, String)> = choices
        .iter()
        .map(|c| (c.portion_key.clone(), c.label.clone()))
        .collect();
    let choice_labels_json = serde_json::to_string(&labels_pairs).map_err(ApiError::internal)?;

    for res_row in &residents {
        let resident_id: String = res_row.get("id");
        let diet_order_version: i64 = res_row.get("diet_order_version");
        let ticket_id = format!(
            "TKT-{}",
            random_hex(6)
                .map_err(ApiError::internal)?
                .to_ascii_uppercase()
        );
        sqlx::query(
            "INSERT INTO printed_tickets (
                ticket_id, packet_id, resident_id, menu_revision, diet_order_version,
                choices_revision, choices_json, choice_labels_json, recipe_map_json, printed_by, printed_wing_id
            ) VALUES (?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?)",
        )
        .bind(&ticket_id)
        .bind(&packet_id)
        .bind(&resident_id)
        .bind(i64::try_from(menu_revision).unwrap_or(1))
        .bind(diet_order_version)
        .bind(&choices_json)
        .bind(&choice_labels_json)
        .bind(&recipe_map_json)
        .bind(&actor.id)
        .bind(res_row.get::<Option<String>, _>("wing_id"))
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    }

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "PACKET_CREATE",
        "meal_packet",
        &packet_id,
        "SUCCESS",
        &serde_json::json!({
            "service_date": req.service_date.trim(),
            "meal": req.meal.trim(),
            "ticket_count": residents.len()
        })
        .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    let row = sqlx::query("SELECT created_at FROM meal_packets WHERE id = ?")
        .bind(&packet_id)
        .fetch_one(&pool)
        .await
        .map_err(ApiError::internal)?;
    Ok((
        StatusCode::CREATED,
        Json(PacketSummary {
            id: packet_id,
            service_date: req.service_date.trim().to_owned(),
            meal: req.meal.trim().to_owned(),
            menu_revision,
            status: "printed".to_owned(),
            created_at: row.get("created_at"),
        }),
    ))
}

#[derive(Serialize)]
struct ReturnInfo {
    marked_portions: Vec<PortionKeyDto>,
    notes: String,
    ambiguous: bool,
    entered_by: String,
}

#[derive(Serialize)]
struct ReviewInfo {
    printed_diet_order_version: u64,
    reviewer_id: String,
    disposition: String,
    verified_portions: Vec<PortionKeyDto>,
    safety_verdict: String,
    safety_message: String,
}

#[derive(Serialize)]
struct TicketDetail {
    ticket_id: String,
    resident_id: String,
    resident_code: String,
    resident_name: String,
    room: String,
    unit_name: String,
    is_npo: bool,
    diet_type: String,
    food_texture: String,
    liquid_consistency: String,
    allergies: Vec<String>,
    printed_diet_order_version: u64,
    live_diet_order_version: u64,
    stale: bool,
    choices: Vec<TicketChoiceEntry>,
    ticket_return: Option<ReturnInfo>,
    ticket_review: Option<ReviewInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PortionCountEntry {
    portion_key: PortionKeyDto,
    count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct FoodCostResponse {
    known_cents: u64,
    missing_portions: u32,
    verified_meals: u32,
    cost_per_verified_meal_cents: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TallyReleaseResponse {
    portions: Vec<PortionCountEntry>,
    verified_meals: u32,
    excluded_tickets: u32,
    cost: FoodCostResponse,
}

#[derive(Serialize)]
struct PacketDetail {
    packet: PacketSummary,
    tickets: Vec<TicketDetail>,
    latest_tally: Option<TallyReleaseResponse>,
}

async fn get_packet_detail(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(packet_id): Path<String>,
) -> Result<Json<PacketDetail>, ApiError> {
    let mut tx = pool.begin().await.map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    require_packet(&mut tx, &actor, &packet_id).await?;
    let packet_row = sqlx::query(
        "SELECT id, service_date, meal, menu_revision, status, created_at FROM meal_packets WHERE id = ?",
    )
    .bind(&packet_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::not_found("Meal packet not found."))?;

    let packet = PacketSummary {
        id: packet_row.get("id"),
        service_date: packet_row.get("service_date"),
        meal: packet_row.get("meal"),
        menu_revision: u64::try_from(packet_row.get::<i64, _>("menu_revision")).unwrap_or(1),
        status: packet_row.get("status"),
        created_at: packet_row.get("created_at"),
    };

    let rows = sqlx::query(
        "SELECT t.ticket_id, t.resident_id, t.diet_order_version AS printed_version, t.recipe_map_json,
                r.resident_code, r.full_name, r.room, r.unit_name, r.is_npo, r.diet_type,
                r.food_texture, r.liquid_consistency, r.allergies_json,
                r.diet_order_version AS live_version,
                ret.marked_portions_json, ret.notes, ret.ambiguous, ret.entered_by,
                rev.printed_diet_order_version AS rev_printed_version, rev.reviewer_id,
                rev.disposition, rev.verified_portions_json, rev.safety_verdict, rev.safety_message
         FROM printed_tickets t
         JOIN residents r ON r.id = t.resident_id
         LEFT JOIN ticket_returns ret ON ret.ticket_id = t.ticket_id
         LEFT JOIN ticket_reviews rev ON rev.ticket_id = t.ticket_id
         WHERE t.packet_id = ?
         ORDER BY r.room ASC, t.ticket_id ASC",
    )
    .bind(&packet_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    let mut tickets = Vec::with_capacity(rows.len());
    for row in rows {
        let printed_ver = u64::try_from(row.get::<i64, _>("printed_version")).unwrap_or(1);
        let live_ver = u64::try_from(row.get::<i64, _>("live_version")).unwrap_or(1);
        let allergies: Vec<String> = serde_json::from_str(row.get::<&str, _>("allergies_json"))
            .map_err(ApiError::internal)?;
        let choices: Vec<TicketChoiceEntry> =
            serde_json::from_str(row.get::<&str, _>("recipe_map_json"))
                .map_err(ApiError::internal)?;

        let marked_raw: Option<String> = row.get("marked_portions_json");
        let ticket_return = match marked_raw {
            Some(raw) => Some(ReturnInfo {
                marked_portions: serde_json::from_str(&raw).map_err(ApiError::internal)?,
                notes: row.get("notes"),
                ambiguous: row.get::<i64, _>("ambiguous") == 1,
                entered_by: row.get("entered_by"),
            }),
            None => None,
        };

        let disposition_raw: Option<String> = row.get("disposition");
        let ticket_review = match disposition_raw {
            Some(disposition) => Some(ReviewInfo {
                printed_diet_order_version: u64::try_from(row.get::<i64, _>("rev_printed_version"))
                    .unwrap_or(1),
                reviewer_id: row.get("reviewer_id"),
                disposition,
                verified_portions: serde_json::from_str(
                    row.get::<&str, _>("verified_portions_json"),
                )
                .map_err(ApiError::internal)?,
                safety_verdict: row.get("safety_verdict"),
                safety_message: row.get("safety_message"),
            }),
            None => None,
        };

        tickets.push(TicketDetail {
            ticket_id: row.get("ticket_id"),
            resident_id: row.get("resident_id"),
            resident_code: row.get("resident_code"),
            resident_name: row.get("full_name"),
            room: row.get("room"),
            unit_name: row.get("unit_name"),
            is_npo: row.get::<i64, _>("is_npo") == 1,
            diet_type: row.get("diet_type"),
            food_texture: row.get("food_texture"),
            liquid_consistency: row.get("liquid_consistency"),
            allergies,
            printed_diet_order_version: printed_ver,
            live_diet_order_version: live_ver,
            stale: printed_ver != live_ver,
            choices,
            ticket_return,
            ticket_review,
        });
    }

    let tally_row = sqlx::query(
        "SELECT tally_json, cost_json FROM production_tallies
         WHERE packet_id = ? ORDER BY released_at DESC, rowid DESC LIMIT 1",
    )
    .bind(&packet_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    let latest_tally = if let Some(trow) = tally_row {
        let mut parsed: TallyReleaseResponse =
            serde_json::from_str(trow.get::<&str, _>("tally_json")).map_err(ApiError::internal)?;
        parsed.cost =
            serde_json::from_str(trow.get::<&str, _>("cost_json")).map_err(ApiError::internal)?;
        Some(parsed)
    } else {
        None
    };

    Ok(Json(PacketDetail {
        packet,
        tickets,
        latest_tally,
    }))
}

async fn get_ticket_html(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path((packet_id, ticket_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    require_packet(&mut tx, &actor, &packet_id).await?;
    let row = sqlx::query(
        "SELECT p.service_date, p.meal, t.menu_revision, t.diet_order_version,
                t.choices_revision, t.choices_json, t.choice_labels_json
         FROM printed_tickets t
         JOIN meal_packets p ON p.id = t.packet_id
         WHERE t.packet_id = ? AND t.ticket_id = ?",
    )
    .bind(&packet_id)
    .bind(&ticket_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::not_found("Printed ticket not found."))?;

    let choices_dto: Vec<PortionKeyDto> =
        serde_json::from_str(row.get::<&str, _>("choices_json")).map_err(ApiError::internal)?;
    let labels_dto: Vec<(PortionKeyDto, String)> =
        serde_json::from_str(row.get::<&str, _>("choice_labels_json"))
            .map_err(ApiError::internal)?;

    let choices: BTreeSet<PortionKey> = choices_dto.iter().map(PortionKey::from).collect();
    let choice_labels: BTreeMap<PortionKey, String> = labels_dto
        .iter()
        .map(|(k, v)| (PortionKey::from(k), v.clone()))
        .collect();

    let printed_ticket = PrintedTicket {
        id: ticket_id.clone(),
        revision: TicketRevision {
            menu: u64::try_from(row.get::<i64, _>("menu_revision")).unwrap_or(1),
            diet_order: u64::try_from(row.get::<i64, _>("diet_order_version")).unwrap_or(1),
            choices: u64::try_from(row.get::<i64, _>("choices_revision")).unwrap_or(1),
        },
        choices,
    };

    let html = render_meal_selection_ticket(
        &printed_ticket,
        row.get("service_date"),
        row.get("meal"),
        &choice_labels,
    )
    .map_err(|err| ApiError::unprocessable(format!("Ticket markup error: {err:?}")))?;

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "TICKET_HTML_RENDERED",
        "printed_ticket",
        &ticket_id,
        "SUCCESS",
        &serde_json::json!({ "packet_id": packet_id }).to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    Ok(Json(
        serde_json::json!({ "ticket_id": ticket_id, "html": html }),
    ))
}

#[derive(Deserialize)]
struct RecordReturnRequest {
    ticket_id: String,
    marked_portions: Vec<PortionKeyDto>,
    notes: String,
    ambiguous: bool,
}

async fn record_return(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(packet_id): Path<String>,
    Json(req): Json<RecordReturnRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if !actor.role.can_enter_returns() {
        return Err(ApiError::forbidden("Role cannot record paper returns."));
    }

    require_packet(&mut tx, &actor, &packet_id).await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM printed_tickets WHERE packet_id = ? AND ticket_id = ?)",
    )
    .bind(&packet_id)
    .bind(&req.ticket_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    if !exists {
        return Err(ApiError::not_found("Ticket not found in packet."));
    }

    let marked_json = serde_json::to_string(&req.marked_portions).map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO ticket_returns (ticket_id, marked_portions_json, notes, ambiguous, entered_by)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(ticket_id) DO UPDATE SET
            marked_portions_json = excluded.marked_portions_json,
            notes = excluded.notes,
            ambiguous = excluded.ambiguous,
            entered_by = excluded.entered_by,
            entered_at = CURRENT_TIMESTAMP",
    )
    .bind(&req.ticket_id)
    .bind(&marked_json)
    .bind(req.notes.trim())
    .bind(i64::from(req.ambiguous))
    .bind(&actor.id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "RETURN_RECORDED",
        "printed_ticket",
        &req.ticket_id,
        "SUCCESS",
        &serde_json::json!({
            "packet_id": packet_id,
            "ambiguous": req.ambiguous,
            "marked_count": req.marked_portions.len()
        })
        .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct SubmitReviewRequest {
    ticket_id: String,
    printed_diet_order_version: u64,
    disposition: String,
    selected_portions: Vec<PortionKeyDto>,
}

fn recipe_to_clinical(recipe: &RecipeDto) -> RecipeClinicalSpec {
    let nutrients =
        if recipe.calories.is_some() || recipe.sodium_mg.is_some() || recipe.carbs_g.is_some() {
            Some(RecipeNutrients {
                calories: recipe.calories,
                protein_g: recipe.protein_g,
                carbs_g: recipe.carbs_g,
                fat_g: Some(0.0),
                sat_fat_g: recipe.sat_fat_g,
                sodium_mg: recipe.sodium_mg,
                potassium_mg: recipe.potassium_mg,
                phosphorus_mg: recipe.phosphorus_mg,
                fiber_g: Some(0.0),
                sugar_g: recipe.sugar_g,
            })
        } else {
            None
        };

    RecipeClinicalSpec {
        name: recipe.name.clone(),
        iddsi_food_level: recipe.iddsi_food_level,
        iddsi_liquid_level: recipe.iddsi_liquid_level,
        allergens: recipe.allergens.clone(),
        approved_diets: recipe.approved_diets.clone(),
        clinical_verified: recipe.clinical_verified,
        verified_by: recipe.verified_by.clone(),
        nutrients,
        fluid_ml: recipe.fluid_ml,
    }
}

async fn submit_review(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(packet_id): Path<String>,
    Json(req): Json<SubmitReviewRequest>,
) -> Result<Json<ReviewInfo>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if !actor.role.can_review_tickets() {
        return Err(ApiError::forbidden(
            "Only a registered dietitian may approve or exclude paper ticket selections.",
        ));
    }
    if !matches!(
        req.disposition.as_str(),
        "verified" | "excluded_npo" | "excluded_no_meal"
    ) {
        return Err(ApiError::bad_request("Invalid review disposition."));
    }

    require_packet(&mut tx, &actor, &packet_id).await?;
    let ticket_row = sqlx::query(
        "SELECT t.ticket_id, t.resident_id, t.diet_order_version, t.recipe_map_json,
                r.status, r.is_npo, r.diet_type, r.food_texture, r.liquid_consistency,
                r.allergies_json, r.fluid_restriction_ml, r.diet_order_version AS live_version
         FROM printed_tickets t
         JOIN residents r ON r.id = t.resident_id
         WHERE t.packet_id = ? AND t.ticket_id = ?",
    )
    .bind(&packet_id)
    .bind(&req.ticket_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::not_found("Ticket not found in packet."))?;

    let printed_version =
        u64::try_from(ticket_row.get::<i64, _>("diet_order_version")).unwrap_or(1);
    let live_version = u64::try_from(ticket_row.get::<i64, _>("live_version")).unwrap_or(1);
    if req.printed_diet_order_version != printed_version || printed_version != live_version {
        append_audit(
            &mut tx,
            Some(&actor.id),
            &actor.username,
            actor.role.as_str(),
            "TICKET_REVIEW_BLOCKED",
            "printed_ticket",
            &req.ticket_id,
            "HOLD",
            &serde_json::json!({
                "reason": "StaleTicket",
                "printed_version": printed_version,
                "live_version": live_version
            })
            .to_string(),
        )
        .await
        .map_err(ApiError::internal)?;
        tx.commit().await.map_err(ApiError::internal)?;
        return Err(ApiError::unprocessable(
            "Diet order changed since ticket was printed. Reprint or reconcile on the current version.",
        ));
    }

    let (verified_portions, safety_verdict, safety_message) = if req.disposition == "verified" {
        if req.selected_portions.is_empty() {
            return Err(ApiError::unprocessable(
                "At least one portion must be verified, or choose an exclusion disposition.",
            ));
        }

        let choices: Vec<TicketChoiceEntry> =
            serde_json::from_str(ticket_row.get::<&str, _>("recipe_map_json"))
                .map_err(ApiError::internal)?;

        let mut foods = Vec::new();
        let mut beverages = Vec::new();
        let mut seen = BTreeSet::new();
        for portion_dto in &req.selected_portions {
            let key = PortionKey::from(portion_dto);
            if !seen.insert(key.clone()) {
                return Err(ApiError::unprocessable(
                    "Duplicate portions cannot be verified on one ticket.",
                ));
            }
            let matched = choices
                .iter()
                .find(|entry| PortionKey::from(&entry.portion_key) == key)
                .ok_or_else(|| {
                    ApiError::unprocessable("Selected portion was not on the printed ticket.")
                })?;

            let recipe_row = sqlx::query("SELECT * FROM recipes WHERE id = ?")
                .bind(&matched.recipe_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(ApiError::internal)?
                .ok_or_else(|| ApiError::unprocessable("Referenced recipe no longer exists."))?;
            let recipe = row_to_recipe(&recipe_row)?;
            let spec = recipe_to_clinical(&recipe);
            if spec.iddsi_liquid_level.is_some() && spec.iddsi_food_level.is_none() {
                beverages.push(spec);
            } else {
                foods.push(spec);
            }
        }

        let allergies: Vec<String> =
            serde_json::from_str(ticket_row.get::<&str, _>("allergies_json"))
                .map_err(ApiError::internal)?;
        let fluid_raw: Option<i64> = ticket_row.get("fluid_restriction_ml");
        let resident_profile = ResidentClinicalProfile {
            active: ticket_row.get::<&str, _>("status") == "active",
            is_npo: ticket_row.get::<i64, _>("is_npo") == 1,
            diet_type: ticket_row.get("diet_type"),
            food_texture: ticket_row.get("food_texture"),
            liquid_consistency: ticket_row.get("liquid_consistency"),
            allergies,
            fluid_restriction_ml: fluid_raw.and_then(|v| u32::try_from(v).ok()),
            diet_order_version: live_version,
        };

        match evaluate_tray_safety(&resident_profile, printed_version, &foods, &beverages, 0) {
            TraySafetyVerdict::Clear => (
                req.selected_portions.clone(),
                "CLEAR".to_owned(),
                "Current clinical tray safety verified.".to_owned(),
            ),
            TraySafetyVerdict::Hold { code, message } => {
                append_audit(
                    &mut tx,
                    Some(&actor.id),
                    &actor.username,
                    actor.role.as_str(),
                    "TICKET_REVIEW_BLOCKED",
                    "printed_ticket",
                    &req.ticket_id,
                    "HOLD",
                    &serde_json::json!({ "code": format!("{code:?}"), "message": message })
                        .to_string(),
                )
                .await
                .map_err(ApiError::internal)?;
                tx.commit().await.map_err(ApiError::internal)?;
                return Err(ApiError::unprocessable(message));
            }
        }
    } else if req.disposition == "excluded_npo" {
        (
            Vec::new(),
            "EXCLUDED_NPO".to_owned(),
            "Excluded from oral service (NPO).".to_owned(),
        )
    } else {
        (
            Vec::new(),
            "EXCLUDED_NO_MEAL".to_owned(),
            "Excluded (no meal required).".to_owned(),
        )
    };

    let verified_json = serde_json::to_string(&verified_portions).map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO ticket_reviews (
            ticket_id, printed_diet_order_version, reviewer_id, disposition,
            verified_portions_json, safety_verdict, safety_message
        ) VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(ticket_id) DO UPDATE SET
            printed_diet_order_version = excluded.printed_diet_order_version,
            reviewer_id = excluded.reviewer_id,
            disposition = excluded.disposition,
            verified_portions_json = excluded.verified_portions_json,
            safety_verdict = excluded.safety_verdict,
            safety_message = excluded.safety_message,
            reviewed_at = CURRENT_TIMESTAMP",
    )
    .bind(&req.ticket_id)
    .bind(i64::try_from(printed_version).unwrap_or(1))
    .bind(&actor.id)
    .bind(&req.disposition)
    .bind(&verified_json)
    .bind(&safety_verdict)
    .bind(&safety_message)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "TICKET_REVIEW_RECORDED",
        "printed_ticket",
        &req.ticket_id,
        "SUCCESS",
        &serde_json::json!({
            "packet_id": packet_id,
            "disposition": req.disposition,
            "safety_verdict": safety_verdict
        })
        .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    Ok(Json(ReviewInfo {
        printed_diet_order_version: printed_version,
        reviewer_id: actor.id,
        disposition: req.disposition,
        verified_portions,
        safety_verdict,
        safety_message,
    }))
}

async fn release_tally(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Path(packet_id): Path<String>,
) -> Result<Json<TallyReleaseResponse>, ApiError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::internal)?;
    let (actor, _) = authenticate_headers(&mut tx, &headers).await?;
    if !actor.role.can_release_tally() {
        return Err(ApiError::forbidden(
            "Only kitchen managers or dietitians may release kitchen production tallies.",
        ));
    }

    require_packet(&mut tx, &actor, &packet_id).await?;
    let packet_row = sqlx::query("SELECT service_date, meal FROM meal_packets WHERE id = ?")
        .bind(&packet_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("Meal packet not found."))?;
    let service_date: String = packet_row.get("service_date");
    let meal: String = packet_row.get("meal");

    let ticket_rows = sqlx::query(
        "SELECT t.ticket_id, t.menu_revision, t.diet_order_version, t.choices_revision,
                t.choices_json, t.recipe_map_json,
                r.diet_order_version AS live_version,
                rev.printed_diet_order_version AS rev_printed_version,
                rev.reviewer_id, rev.disposition, rev.verified_portions_json
         FROM printed_tickets t
         JOIN residents r ON r.id = t.resident_id
         LEFT JOIN ticket_reviews rev ON rev.ticket_id = t.ticket_id
         WHERE t.packet_id = ?",
    )
    .bind(&packet_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    let mut printed = Vec::with_capacity(ticket_rows.len());
    let mut current = BTreeMap::new();
    let mut reviewed = Vec::new();
    let mut recipe_ids = BTreeSet::new();
    let mut portion_to_recipe = BTreeMap::new();

    for row in ticket_rows {
        let ticket_id: String = row.get("ticket_id");
        let menu_rev = u64::try_from(row.get::<i64, _>("menu_revision")).unwrap_or(1);
        let printed_ver = u64::try_from(row.get::<i64, _>("diet_order_version")).unwrap_or(1);
        let choices_rev = u64::try_from(row.get::<i64, _>("choices_revision")).unwrap_or(1);
        let live_ver = u64::try_from(row.get::<i64, _>("live_version")).unwrap_or(1);

        let choices_dto: Vec<PortionKeyDto> =
            serde_json::from_str(row.get::<&str, _>("choices_json")).map_err(ApiError::internal)?;
        let recipe_map: Vec<TicketChoiceEntry> =
            serde_json::from_str(row.get::<&str, _>("recipe_map_json"))
                .map_err(ApiError::internal)?;
        for entry in recipe_map {
            recipe_ids.insert(entry.recipe_id.clone());
            portion_to_recipe.insert(PortionKey::from(&entry.portion_key), entry.recipe_id);
        }

        printed.push(PrintedTicket {
            id: ticket_id.clone(),
            revision: TicketRevision {
                menu: menu_rev,
                diet_order: printed_ver,
                choices: choices_rev,
            },
            choices: choices_dto.iter().map(PortionKey::from).collect(),
        });
        current.insert(
            ticket_id.clone(),
            TicketRevision {
                menu: menu_rev,
                diet_order: live_ver,
                choices: choices_rev,
            },
        );

        let disposition_opt: Option<String> = row.get("disposition");
        if let Some(disposition_raw) = disposition_opt {
            let rev_ver = u64::try_from(row.get::<i64, _>("rev_printed_version")).unwrap_or(1);
            let reviewer_id: String = row.get("reviewer_id");
            let verified_dto: Vec<PortionKeyDto> =
                serde_json::from_str(row.get::<&str, _>("verified_portions_json"))
                    .map_err(ApiError::internal)?;
            let disposition = match disposition_raw.as_str() {
                "verified" => ReviewedDisposition::Verified(
                    verified_dto.iter().map(PortionKey::from).collect(),
                ),
                "excluded_npo" => ReviewedDisposition::Excluded(ExclusionReason::NoOralService),
                _ => ReviewedDisposition::Excluded(ExclusionReason::NoMealRequired),
            };
            reviewed.push(ReviewedTicket {
                id: ticket_id,
                printed_revision: TicketRevision {
                    menu: menu_rev,
                    diet_order: rev_ver,
                    choices: choices_rev,
                },
                reviewer_id,
                disposition,
            });
        }
    }

    let tally = reconcile(&printed, &current, &reviewed)
        .map_err(|err| ApiError::unprocessable(format!("Cannot release tally: {err:?}")))?;

    let mut recipe_costs = BTreeMap::new();
    for recipe_id in recipe_ids {
        if let Some(cost_raw) =
            sqlx::query_scalar::<_, Option<i64>>("SELECT cost_cents FROM recipes WHERE id = ?")
                .bind(&recipe_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(ApiError::internal)?
                .flatten()
            && let Ok(cost) = u64::try_from(cost_raw)
        {
            recipe_costs.insert(recipe_id, cost);
        }
    }

    let mut portion_costs = BTreeMap::new();
    for (portion, recipe_id) in portion_to_recipe {
        if let Some(cost) = recipe_costs.get(&recipe_id) {
            portion_costs.insert(portion, *cost);
        }
    }

    let cost = estimate_food_cost(&tally, &portion_costs)
        .map_err(|err| ApiError::unprocessable(format!("Cost calculation error: {err:?}")))?;

    let cost_resp = FoodCostResponse {
        known_cents: cost.known_cents,
        missing_portions: cost.missing_portions,
        verified_meals: cost.verified_meals,
        cost_per_verified_meal_cents: cost.cost_per_verified_meal_cents(),
    };

    let response = TallyReleaseResponse {
        portions: tally
            .portions
            .iter()
            .map(|(k, v)| PortionCountEntry {
                portion_key: PortionKeyDto::from(k),
                count: *v,
            })
            .collect(),
        verified_meals: tally.verified_meals,
        excluded_tickets: tally.excluded_tickets,
        cost: cost_resp.clone(),
    };

    let tally_id = format!("tly-{}", random_hex(6).map_err(ApiError::internal)?);
    let tally_json = serde_json::to_string(&response).map_err(ApiError::internal)?;
    let cost_json = serde_json::to_string(&cost_resp).map_err(ApiError::internal)?;

    sqlx::query(
        "INSERT INTO production_tallies (id, packet_id, service_date, meal, tally_json, cost_json, released_by)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&tally_id)
    .bind(&packet_id)
    .bind(&service_date)
    .bind(&meal)
    .bind(&tally_json)
    .bind(&cost_json)
    .bind(&actor.id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    sqlx::query("UPDATE meal_packets SET status = 'reconciled' WHERE id = ?")
        .bind(&packet_id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;

    append_audit(
        &mut tx,
        Some(&actor.id),
        &actor.username,
        actor.role.as_str(),
        "TALLY_RELEASED",
        "production_tally",
        &tally_id,
        "SUCCESS",
        &serde_json::json!({
            "packet_id": packet_id,
            "verified_meals": tally.verified_meals,
            "excluded_tickets": tally.excluded_tickets
        })
        .to_string(),
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    Ok(Json(response))
}
