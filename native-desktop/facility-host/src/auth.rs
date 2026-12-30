use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use std::time::{SystemTime, UNIX_EPOCH};

const PBKDF2_ITERATIONS: u32 = 100_000;
const SESSION_TTL_SECS: i64 = 8 * 60 * 60;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Dietitian,
    KitchenManager,
    Cook,
    Nurse,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Dietitian => "dietitian",
            Self::KitchenManager => "kitchen_manager",
            Self::Cook => "cook",
            Self::Nurse => "nurse",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "admin" => Some(Self::Admin),
            "dietitian" => Some(Self::Dietitian),
            "kitchen_manager" => Some(Self::KitchenManager),
            "cook" => Some(Self::Cook),
            "nurse" => Some(Self::Nurse),
            _ => None,
        }
    }

    pub fn can_manage_staff(self) -> bool {
        matches!(self, Self::Admin)
    }

    pub fn can_view_audit(self) -> bool {
        matches!(self, Self::Admin | Self::Dietitian | Self::KitchenManager)
    }

    pub fn can_edit_residents(self) -> bool {
        matches!(self, Self::Dietitian | Self::Nurse)
    }

    pub fn can_edit_recipes(self) -> bool {
        matches!(self, Self::Dietitian | Self::KitchenManager)
    }

    pub fn can_verify_clinical_recipes(self) -> bool {
        matches!(self, Self::Dietitian)
    }

    pub fn can_print_packets(self) -> bool {
        matches!(self, Self::Dietitian | Self::KitchenManager)
    }

    pub fn can_enter_returns(self) -> bool {
        matches!(
            self,
            Self::Dietitian | Self::KitchenManager | Self::Cook | Self::Nurse
        )
    }

    pub fn can_review_tickets(self) -> bool {
        matches!(self, Self::Dietitian)
    }

    pub fn can_release_tally(self) -> bool {
        matches!(self, Self::Dietitian | Self::KitchenManager)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StaffIdentity {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: Role,
    pub unit_scope: String,
    #[serde(skip)]
    pub wing_id: Option<String>,
}

pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub fn session_expiry_secs() -> i64 {
    now_epoch_secs().saturating_add(SESSION_TTL_SECS)
}

pub fn random_hex(bytes_len: usize) -> Result<String, String> {
    let mut buf = vec![0_u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|err| format!("Random generator unavailable: {err}"))?;
    Ok(hex::encode(buf))
}

pub fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    hex::encode(digest)
}

pub fn validate_password(password: &str) -> Result<(), &'static str> {
    if password.chars().count() < 12 || password.chars().any(char::is_control) {
        return Err("Password must be at least 12 characters and contain no control characters.");
    }
    Ok(())
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut k_pad = [0_u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        k_pad[..32].copy_from_slice(&hashed);
    } else {
        k_pad[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36_u8; BLOCK_SIZE];
    let mut opad = [0x5c_u8; BLOCK_SIZE];
    for idx in 0..BLOCK_SIZE {
        ipad[idx] ^= k_pad[idx];
        opad[idx] ^= k_pad[idx];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut block_input = Vec::with_capacity(salt.len() + 4);
    block_input.extend_from_slice(salt);
    block_input.extend_from_slice(&1_u32.to_be_bytes());

    let mut u = hmac_sha256(password, &block_input);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for (dst, src) in out.iter_mut().zip(u.iter()) {
            *dst ^= *src;
        }
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn hash_password(password: &str) -> Result<String, String> {
    validate_password(password).map_err(str::to_owned)?;
    let mut salt = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(|err| format!("Random generator unavailable: {err}"))?;
    let derived = pbkdf2_hmac_sha256(password.as_bytes(), &salt, PBKDF2_ITERATIONS);
    Ok(format!(
        "pbkdf2_sha256${}${}${}",
        PBKDF2_ITERATIONS,
        hex::encode(salt),
        hex::encode(derived)
    ))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2_sha256" {
        return false;
    }
    let Ok(iterations) = parts[1].parse::<u32>() else {
        return false;
    };
    if !(10_000..=1_000_000).contains(&iterations) {
        return false;
    }
    let Ok(salt) = hex::decode(parts[2]) else {
        return false;
    };
    let Ok(expected) = hex::decode(parts[3]) else {
        return false;
    };
    let actual = pbkdf2_hmac_sha256(password.as_bytes(), &salt, iterations);
    constant_time_eq(&actual, &expected)
}

pub fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let token = raw.strip_prefix("Bearer ")?.trim();
    if token.is_empty() {
        return None;
    }
    Some(token)
}

pub async fn authenticate_headers(
    conn: &mut SqliteConnection,
    headers: &HeaderMap,
) -> Result<(StaffIdentity, String), (StatusCode, &'static str)> {
    let token = extract_bearer_token(headers)
        .ok_or((StatusCode::UNAUTHORIZED, "Authentication required."))?;
    let token_hash = sha256_hex(token.as_bytes());
    let now = now_epoch_secs();

    let row = sqlx::query(
        "SELECT u.id, u.username, u.display_name, u.role, u.unit_scope, u.active,
                u.wing_id, s.expires_at, s.revoked_at
         FROM staff_sessions s
         JOIN authorized_staff u ON u.id = s.staff_id
         JOIN site_identity site ON site.tenant_id = s.tenant_id AND site.site_id = s.site_id
         WHERE s.token_hash = ?",
    )
    .bind(&token_hash)
    .fetch_optional(conn)
    .await
    .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "Session lookup failed."))?
    .ok_or((StatusCode::UNAUTHORIZED, "Invalid or expired session."))?;

    let active: i64 = row.get("active");
    let expires_at: i64 = row.get("expires_at");
    let revoked_at: Option<i64> = row.get("revoked_at");
    if active != 1 || revoked_at.is_some() || expires_at <= now {
        return Err((StatusCode::UNAUTHORIZED, "Invalid or expired session."));
    }

    let role_raw: String = row.get("role");
    let role =
        Role::parse(&role_raw).ok_or((StatusCode::UNAUTHORIZED, "Unsupported staff role."))?;

    Ok((
        StaffIdentity {
            id: row.get("id"),
            username: row.get("username"),
            display_name: row.get("display_name"),
            role,
            unit_scope: row.get("unit_scope"),
            wing_id: row.get("wing_id"),
        },
        token_hash,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_and_verify_roundtrip() {
        let hash = hash_password("StrongPass123!").unwrap();
        assert!(verify_password("StrongPass123!", &hash));
        assert!(!verify_password("WrongPassword1!", &hash));
        assert!(hash_password("short").is_err());
    }
}
