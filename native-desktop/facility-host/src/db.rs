use sqlx::{
    SqliteConnection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{error::Error, fs, io, path::Path, time::Duration};

pub const APPLICATION_ID: i64 = 0x534F_5053;
pub const SCHEMA_VERSION: i64 = 6;
pub const DATABASE_NAME: &str = "facility.sqlite3";

pub fn validate_facility_name(name: String) -> Result<String, io::Error> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 120 || name.chars().any(char::is_control) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Facility name must contain 1 to 120 characters and no control characters.",
        ));
    }
    Ok(trimmed.to_owned())
}

pub async fn open_database(data_dir: &Path) -> Result<SqlitePool, Box<dyn Error>> {
    fs::create_dir_all(data_dir)?;
    let options = SqliteConnectOptions::new()
        .filename(data_dir.join(DATABASE_NAME))
        .create_if_missing(true)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(3))
        .connect_with(options)
        .await?;

    // The writer lock makes initialization and migration atomic even if two starts race.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let app_id: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *tx)
        .await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await?;

    match (app_id, version) {
        (0, 0) => {
            let empty: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)")
                .fetch_one(&mut *tx)
                .await?;
            if !empty {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "The facility database path contains an unrelated database.",
                )
                .into());
            }
            sqlx::query(&format!("PRAGMA application_id = {APPLICATION_ID}"))
                .execute(&mut *tx)
                .await?;
        }
        // v4 was used by a separate review build with a different ticket schema.
        (APPLICATION_ID, 1..=3) | (APPLICATION_ID, 5..=SCHEMA_VERSION) => {}
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unsupported facility database version or database type.",
            )
            .into());
        }
    }

    if version < 2 {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS facility (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                name TEXT NOT NULL,
                initialized_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            ) STRICT",
        )
        .execute(&mut *tx)
        .await?;
    }

    if version < 3 {
        apply_v3_schema(&mut tx).await?;
    }

    if version < 5 {
        apply_scope_schema(&mut tx).await?;
    }

    if version < SCHEMA_VERSION {
        apply_scope_review(&mut tx).await?;
        sqlx::query(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(pool)
}

// One database owns exactly one tenant/site pair. Names are display values.
// A session from before the migration has no binding and must sign in again.
async fn apply_scope_schema(conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    for sql in [
        "CREATE TABLE site_identity (
            singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
            tenant_id TEXT NOT NULL, site_id TEXT NOT NULL
        ) STRICT",
        "INSERT INTO site_identity VALUES (1, lower(hex(randomblob(16))), lower(hex(randomblob(16))))",
        "ALTER TABLE staff_sessions ADD COLUMN tenant_id TEXT",
        "ALTER TABLE staff_sessions ADD COLUMN site_id TEXT",
        "UPDATE staff_sessions SET revoked_at = unixepoch() WHERE revoked_at IS NULL",
        "CREATE TABLE wings (
            id TEXT PRIMARY KEY DEFAULT (lower(hex(randomblob(16)))),
            name TEXT NOT NULL UNIQUE CHECK (name <> '*' AND length(trim(name)) > 0)
        ) STRICT",
        "ALTER TABLE residents ADD COLUMN wing_id TEXT REFERENCES wings(id)",
        "ALTER TABLE staff_users ADD COLUMN wing_id TEXT REFERENCES wings(id)",
        "INSERT INTO wings(name)
            SELECT unit_name FROM residents WHERE unit_name <> '*' AND trim(unit_name) <> ''
            UNION SELECT unit_scope FROM staff_users WHERE unit_scope <> '*' AND trim(unit_scope) <> ''",
        "UPDATE residents SET wing_id = (SELECT id FROM wings WHERE name = residents.unit_name)",
        "UPDATE staff_users SET wing_id = (SELECT id FROM wings WHERE name = staff_users.unit_scope)
            WHERE unit_scope <> '*'",
        // Legacy tickets lack trustworthy print-time wing IDs. Keep them
        // available only to site-wide staff. New tickets pin the original wing.
        "ALTER TABLE printed_tickets ADD COLUMN printed_wing_id TEXT REFERENCES wings(id)",
        "CREATE TRIGGER revoke_changed_access
            AFTER UPDATE OF active, role, unit_scope, wing_id, password_hash ON staff_users
            BEGIN
                UPDATE staff_sessions SET revoked_at = unixepoch()
                WHERE staff_id = NEW.id AND revoked_at IS NULL;
            END",
        "CREATE INDEX residents_wing ON residents(wing_id)",
        "CREATE INDEX tickets_by_packet ON printed_tickets(packet_id)",
        // A packet, including any historical tally, is indivisible. Omit empty,
        // mixed and unmapped packets from every wing-specific grant.
        "CREATE VIEW single_wing_packets AS
            SELECT t.packet_id, min(r.wing_id) AS wing_id
            FROM printed_tickets t LEFT JOIN residents r ON r.id = t.resident_id
            GROUP BY t.packet_id
            HAVING count(*) = count(CASE WHEN t.printed_wing_id = r.wing_id THEN 1 END)
               AND min(r.wing_id) = max(r.wing_id)",
    ] {
        sqlx::query(sql).execute(&mut *conn).await?;
    }
    Ok(())
}

// The legacy staff table defaulted to '*'. Only the setup event establishes
// that the facility deliberately provisioned its first administrator.
async fn apply_scope_review(conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    for sql in [
        "ALTER TABLE staff_users ADD COLUMN site_wide_approved INTEGER NOT NULL DEFAULT 0
            CHECK(site_wide_approved IN (0,1) AND
                  (site_wide_approved = 0 OR (unit_scope = '*' AND wing_id IS NULL)))",
        "UPDATE staff_users SET site_wide_approved = 1
            WHERE role = 'admin' AND active = 1 AND unit_scope = '*' AND wing_id IS NULL
              AND id = (SELECT actor_id FROM audit_log WHERE action = 'SETUP_INITIALIZE_ADMIN'
                        AND outcome = 'SUCCESS' AND actor_role = 'admin'
                        AND target_type = 'facility' AND target_id = '1' ORDER BY id LIMIT 1)",
        "UPDATE staff_sessions SET revoked_at = unixepoch() WHERE revoked_at IS NULL",
        "CREATE TRIGGER revoke_site_grant_change
            AFTER UPDATE OF site_wide_approved ON staff_users
            BEGIN
                UPDATE staff_sessions SET revoked_at = unixepoch()
                WHERE staff_id = NEW.id AND revoked_at IS NULL;
            END",
        "CREATE VIEW authorized_staff AS
            SELECT u.* FROM staff_users u LEFT JOIN wings w ON w.id = u.wing_id
            WHERE u.active = 1 AND (u.site_wide_approved = 1 OR w.name = u.unit_scope)",
    ] {
        sqlx::query(sql).execute(&mut *conn).await?;
    }
    Ok(())
}

async fn apply_v3_schema(conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    let statements = [
        "CREATE TABLE staff_users (
            id TEXT PRIMARY KEY,
            username TEXT NOT NULL UNIQUE,
            display_name TEXT NOT NULL,
            role TEXT NOT NULL CHECK (role IN ('admin', 'dietitian', 'kitchen_manager', 'cook', 'nurse')),
            unit_scope TEXT NOT NULL DEFAULT '*',
            password_hash TEXT NOT NULL,
            active INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE staff_sessions (
            token_hash TEXT PRIMARY KEY,
            staff_id TEXT NOT NULL REFERENCES staff_users(id),
            expires_at INTEGER NOT NULL,
            revoked_at INTEGER,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE audit_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            actor_id TEXT,
            actor_username TEXT NOT NULL,
            actor_role TEXT NOT NULL,
            action TEXT NOT NULL,
            target_type TEXT NOT NULL,
            target_id TEXT NOT NULL,
            outcome TEXT NOT NULL,
            detail_json TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TRIGGER audit_log_no_update
            BEFORE UPDATE ON audit_log
            BEGIN
                SELECT RAISE(ABORT, 'audit_log is append-only');
            END",
        "CREATE TRIGGER audit_log_no_delete
            BEFORE DELETE ON audit_log
            BEGIN
                SELECT RAISE(ABORT, 'audit_log is append-only');
            END",
        "CREATE TABLE residents (
            id TEXT PRIMARY KEY,
            resident_code TEXT NOT NULL UNIQUE,
            full_name TEXT NOT NULL,
            unit_name TEXT NOT NULL,
            room TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'discharged')),
            is_npo INTEGER NOT NULL DEFAULT 0 CHECK (is_npo IN (0, 1)),
            diet_type TEXT NOT NULL,
            food_texture TEXT NOT NULL,
            liquid_consistency TEXT NOT NULL DEFAULT 'Thin',
            allergies_json TEXT NOT NULL DEFAULT '[]',
            fluid_restriction_ml INTEGER,
            diet_order_version INTEGER NOT NULL DEFAULT 1,
            updated_by TEXT NOT NULL,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE diet_order_revisions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            resident_id TEXT NOT NULL REFERENCES residents(id),
            version INTEGER NOT NULL,
            is_npo INTEGER NOT NULL CHECK (is_npo IN (0, 1)),
            diet_type TEXT NOT NULL,
            food_texture TEXT NOT NULL,
            liquid_consistency TEXT NOT NULL,
            allergies_json TEXT NOT NULL,
            fluid_restriction_ml INTEGER,
            changed_by TEXT NOT NULL,
            change_reason TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE recipes (
            id TEXT PRIMARY KEY,
            recipe_version TEXT NOT NULL,
            name TEXT NOT NULL,
            portion_code TEXT NOT NULL,
            texture_code TEXT NOT NULL,
            iddsi_food_level INTEGER,
            iddsi_liquid_level INTEGER,
            allergens_json TEXT NOT NULL DEFAULT '[]',
            approved_diets_json TEXT NOT NULL DEFAULT '[\"Regular\"]',
            clinical_verified INTEGER NOT NULL DEFAULT 0 CHECK (clinical_verified IN (0, 1)),
            verified_by TEXT,
            verified_at TEXT,
            cost_cents INTEGER,
            calories REAL,
            protein_g REAL,
            carbs_g REAL,
            sugar_g REAL,
            sat_fat_g REAL,
            sodium_mg REAL,
            potassium_mg REAL,
            phosphorus_mg REAL,
            fluid_ml INTEGER,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE meal_packets (
            id TEXT PRIMARY KEY,
            service_date TEXT NOT NULL,
            meal TEXT NOT NULL,
            menu_revision INTEGER NOT NULL DEFAULT 1,
            recipe_ids_json TEXT NOT NULL DEFAULT '[]',
            status TEXT NOT NULL DEFAULT 'printed' CHECK (status IN ('printed', 'reconciled')),
            created_by TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE printed_tickets (
            ticket_id TEXT PRIMARY KEY,
            packet_id TEXT NOT NULL REFERENCES meal_packets(id),
            resident_id TEXT NOT NULL REFERENCES residents(id),
            menu_revision INTEGER NOT NULL,
            diet_order_version INTEGER NOT NULL,
            choices_revision INTEGER NOT NULL,
            choices_json TEXT NOT NULL,
            choice_labels_json TEXT NOT NULL,
            recipe_map_json TEXT NOT NULL,
            printed_by TEXT NOT NULL,
            printed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE ticket_returns (
            ticket_id TEXT PRIMARY KEY REFERENCES printed_tickets(ticket_id),
            marked_portions_json TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            ambiguous INTEGER NOT NULL DEFAULT 0 CHECK (ambiguous IN (0, 1)),
            entered_by TEXT NOT NULL,
            entered_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE ticket_reviews (
            ticket_id TEXT PRIMARY KEY REFERENCES printed_tickets(ticket_id),
            printed_diet_order_version INTEGER NOT NULL,
            reviewer_id TEXT NOT NULL REFERENCES staff_users(id),
            disposition TEXT NOT NULL CHECK (disposition IN ('verified', 'excluded_npo', 'excluded_no_meal')),
            verified_portions_json TEXT NOT NULL,
            safety_verdict TEXT NOT NULL,
            safety_message TEXT NOT NULL,
            reviewed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
        "CREATE TABLE production_tallies (
            id TEXT PRIMARY KEY,
            packet_id TEXT NOT NULL REFERENCES meal_packets(id),
            service_date TEXT NOT NULL,
            meal TEXT NOT NULL,
            tally_json TEXT NOT NULL,
            cost_json TEXT NOT NULL,
            released_by TEXT NOT NULL,
            released_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) STRICT",
    ];

    for sql in statements {
        sqlx::query(sql).execute(&mut *conn).await?;
    }
    Ok(())
}

pub async fn initialize_facility(pool: &SqlitePool, name: &str) -> Result<(), Box<dyn Error>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let result =
        sqlx::query("INSERT INTO facility (id, name) VALUES (1, ?) ON CONFLICT(id) DO NOTHING")
            .bind(name)
            .execute(&mut *tx)
            .await?;
    if result.rows_affected() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "This data directory already has a facility.",
        )
        .into());
    }
    append_audit(
        &mut tx,
        None,
        "local-operator",
        "operator",
        "FACILITY_INITIALIZED_CLI",
        "facility",
        "1",
        "SUCCESS",
        &serde_json::json!({ "facility_name": name }).to_string(),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn append_audit(
    conn: &mut SqliteConnection,
    actor_id: Option<&str>,
    actor_username: &str,
    actor_role: &str,
    action: &str,
    target_type: &str,
    target_id: &str,
    outcome: &str,
    detail_json: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO audit_log (
            actor_id, actor_username, actor_role, action, target_type, target_id, outcome, detail_json
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(actor_id)
    .bind(actor_username)
    .bind(actor_role)
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(outcome)
    .bind(detail_json)
    .execute(conn)
    .await?;
    Ok(())
}
#[cfg(test)]
mod migration_tests {
    use super::*;
    use sqlx::Connection;

    #[tokio::test]
    async fn v3_keeps_history_and_requires_new_site_bound_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join(DATABASE_NAME))
            .create_if_missing(true);
        let mut old = SqliteConnection::connect_with(&opts).await.unwrap();
        sqlx::query(&format!("PRAGMA application_id = {APPLICATION_ID}"))
            .execute(&mut old)
            .await
            .unwrap();
        sqlx::query("PRAGMA user_version = 3")
            .execute(&mut old)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE facility(id INTEGER PRIMARY KEY CHECK(id=1), name TEXT NOT NULL, initialized_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP) STRICT").execute(&mut old).await.unwrap();
        apply_v3_schema(&mut old).await.unwrap();
        for stmt in [
            "INSERT INTO facility(id,name) VALUES(1,'Synthetic test')",
            "INSERT INTO staff_users(id,username,display_name,role,unit_scope,password_hash) VALUES('staff','nurse1','Nurse','nurse','North','unused')",
            "INSERT INTO staff_sessions(token_hash,staff_id,expires_at) VALUES('old','staff',unixepoch()+3600)",
            "INSERT INTO residents(id,resident_code,full_name,unit_name,room,diet_type,food_texture,updated_by)
             VALUES ('r','R-101','Synthetic Resident A','North','101','Regular','Regular','staff'),
                    ('x','R-102','Synthetic Resident NPO','*','102','Regular','Regular','staff')",
            "INSERT INTO meal_packets(id,service_date,meal,created_by) VALUES('p','2026-12-13','Lunch','staff')",
            "INSERT INTO printed_tickets(ticket_id,packet_id,resident_id,menu_revision,diet_order_version,choices_revision,choices_json,choice_labels_json,recipe_map_json,printed_by)
             VALUES('t','p','r',1,1,1,'[]','[]','[]','staff')",
        ] { sqlx::query(stmt).execute(&mut old).await.unwrap(); }
        old.close().await.unwrap();
        let mut previous = None;
        for _ in 0..2 {
            let pool = open_database(dir.path()).await.unwrap();
            let ids:(String,String,String)=sqlx::query_as("SELECT tenant_id,site_id,r.wing_id FROM site_identity JOIN residents r ON r.id='r' JOIN staff_users u ON u.wing_id=r.wing_id").fetch_one(&pool).await.unwrap();
            if let Some(old_ids) = previous {
                assert_eq!(ids, old_ids);
            }
            previous = Some(ids);
            let counts: (i64, i64, i64, i64) = sqlx::query_as(
                "SELECT
                (SELECT count(*) FROM staff_sessions WHERE revoked_at IS NULL),
                (SELECT count(*) FROM residents WHERE wing_id IS NULL),
                (SELECT count(*) FROM printed_tickets),
                (SELECT count(*) FROM single_wing_packets)",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(counts, (0, 1, 1, 0));
            pool.close().await;
        }
    }
}
