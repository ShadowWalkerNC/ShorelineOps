use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SetupStatus {
    pub facility_initialized: bool,
    pub has_admin: bool,
    pub facility_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StaffUser {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub unit_scope: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AuthResponse {
    pub token: String,
    pub user: StaffUser,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StaffSummary {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub unit_scope: String,
    pub active: bool,
    #[serde(default)]
    pub scope_review_required: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub actor_username: String,
    pub actor_role: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub outcome: String,
    pub detail_json: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ResidentDto {
    pub id: String,
    pub resident_code: String,
    pub full_name: String,
    pub unit_name: String,
    pub room: String,
    pub status: String,
    pub is_npo: bool,
    pub diet_type: String,
    pub food_texture: String,
    pub liquid_consistency: String,
    pub allergies: Vec<String>,
    pub fluid_restriction_ml: Option<u32>,
    pub diet_order_version: u64,
}

#[derive(Clone, Debug, Deserialize)]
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

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PortionKeyDto {
    pub recipe_version: String,
    pub portion_code: String,
    pub texture_code: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TicketChoiceEntry {
    pub portion_key: PortionKeyDto,
    pub label: String,
    pub recipe_id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PacketSummary {
    pub id: String,
    pub service_date: String,
    pub meal: String,
    pub menu_revision: u64,
    pub status: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReturnInfo {
    pub marked_portions: Vec<PortionKeyDto>,
    pub notes: String,
    pub ambiguous: bool,
    pub entered_by: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReviewInfo {
    pub printed_diet_order_version: u64,
    pub reviewer_id: String,
    pub disposition: String,
    pub verified_portions: Vec<PortionKeyDto>,
    pub safety_verdict: String,
    pub safety_message: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TicketDetail {
    pub ticket_id: String,
    pub resident_id: String,
    pub resident_code: String,
    pub resident_name: String,
    pub room: String,
    pub unit_name: String,
    pub is_npo: bool,
    pub diet_type: String,
    pub food_texture: String,
    pub liquid_consistency: String,
    pub allergies: Vec<String>,
    pub printed_diet_order_version: u64,
    pub live_diet_order_version: u64,
    pub stale: bool,
    pub choices: Vec<TicketChoiceEntry>,
    pub ticket_return: Option<ReturnInfo>,
    pub ticket_review: Option<ReviewInfo>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PortionCountEntry {
    pub portion_key: PortionKeyDto,
    pub count: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FoodCostResponse {
    pub known_cents: u64,
    pub missing_portions: u32,
    pub verified_meals: u32,
    pub cost_per_verified_meal_cents: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TallyReleaseResponse {
    pub portions: Vec<PortionCountEntry>,
    pub verified_meals: u32,
    pub excluded_tickets: u32,
    pub cost: FoodCostResponse,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PacketDetail {
    pub packet: PacketSummary,
    pub tickets: Vec<TicketDetail>,
    pub latest_tally: Option<TallyReleaseResponse>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TicketHtmlResponse {
    pub ticket_id: String,
    pub html: String,
}

pub struct ManagedHost {
    base_url: String,
    child: Option<Child>,
}

impl ManagedHost {
    pub fn start_default() -> Result<Self, String> {
        if let Ok(explicit) = env::var("SHORELINEOPS_HOST_URL") {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                return Ok(Self {
                    base_url: trimmed.trim_end_matches('/').to_owned(),
                    child: None,
                });
            }
        }
        Self::spawn_in_dir(&default_data_dir())
    }

    pub fn spawn_in_dir(data_dir: &Path) -> Result<Self, String> {
        let host_bin = find_host_binary()?;
        let mut command = Command::new(&host_bin);
        command
            .arg("--data-dir")
            .arg(data_dir)
            .arg("--port")
            .arg("0")
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = command.spawn().map_err(|err| {
            format!(
                "Could not start facility host ({}): {err}",
                host_bin.display()
            )
        })?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Facility host stdout unavailable.".to_owned())?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(url) = extract_base_url(&line) {
                    let _ = tx.send(url);
                    break;
                }
            }
        });

        match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(base_url) => Ok(Self {
                base_url,
                child: Some(child),
            }),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                Err("Timed out waiting for the local facility host to listen.".to_owned())
            }
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

impl Drop for ManagedHost {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn default_data_dir() -> PathBuf {
    if let Ok(explicit) = env::var("SHORELINEOPS_DATA_DIR")
        && !explicit.trim().is_empty()
    {
        return PathBuf::from(explicit);
    }
    #[cfg(target_os = "windows")]
    {
        let base = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(env::temp_dir);
        return base.join("ShorelineOpsNative").join("facility");
    }
    #[cfg(not(target_os = "windows"))]
    {
        let base = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
            })
            .unwrap_or_else(env::temp_dir);
        base.join("shorelineops-native").join("facility")
    }
}

fn host_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "shorelineops-facility-host.exe"
    } else {
        "shorelineops-facility-host"
    }
}

fn find_host_binary() -> Result<PathBuf, String> {
    if let Ok(explicit) = env::var("SHORELINEOPS_FACILITY_HOST_BIN") {
        let candidate = PathBuf::from(explicit.trim());
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    let bin_name = host_binary_name();
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(bin_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
    }

    let dev_candidates = [
        PathBuf::from("native-desktop/facility-host/target/debug").join(bin_name),
        PathBuf::from("native-desktop/facility-host/target/release").join(bin_name),
        PathBuf::from("facility-host/target/debug").join(bin_name),
        PathBuf::from("facility-host/target/release").join(bin_name),
        PathBuf::from("../facility-host/target/debug").join(bin_name),
        PathBuf::from("../../facility-host/target/debug").join(bin_name),
    ];
    for candidate in dev_candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    Err(format!(
        "Could not locate {bin_name}. Build facility-host or set SHORELINEOPS_FACILITY_HOST_BIN."
    ))
}

fn extract_base_url(line: &str) -> Option<String> {
    let start = line.find("http://127.0.0.1:")?;
    let rest = &line[start..];
    let end = rest.find("/api/v1").unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

#[derive(Clone)]
pub struct ApiClient {
    host_header: String,
    addr: SocketAddr,
    token: Option<String>,
    unauthorized: Arc<AtomicBool>,
}

impl ApiClient {
    pub fn new(base_url: &str) -> Result<Self, String> {
        let trimmed = base_url.trim().trim_end_matches('/');
        let authority = trimmed
            .strip_prefix("http://")
            .ok_or_else(|| "Facility host URL must use http:// on loopback.".to_owned())?;
        let authority = authority.split('/').next().unwrap_or(authority);
        let addr: SocketAddr = authority
            .parse()
            .map_err(|err| format!("Invalid facility host address '{authority}': {err}"))?;
        if !addr.ip().is_loopback() {
            return Err("Unencrypted facility host connections are restricted to loopback.".into());
        }
        Ok(Self {
            host_header: authority.to_owned(),
            addr,
            token: None,
            unauthorized: Arc::default(),
        })
    }

    pub fn set_token(&mut self, token: Option<String>) {
        self.token = token;
        self.unauthorized = Arc::default();
    }

    pub fn session_rejected(&self) -> bool {
        self.unauthorized.load(Ordering::Relaxed)
    }

    pub fn setup_status(&self) -> Result<SetupStatus, String> {
        self.request_json("GET", "/api/v1/setup", Option::<&()>::None)
    }

    pub fn initialize_facility(
        &self,
        facility_name: &str,
        admin_username: &str,
        admin_display_name: &str,
        password: &str,
    ) -> Result<serde_json::Value, String> {
        #[derive(Serialize)]
        struct Body<'a> {
            facility_name: &'a str,
            admin_username: &'a str,
            admin_display_name: &'a str,
            password: &'a str,
        }
        self.request_json(
            "POST",
            "/api/v1/setup/initialize",
            Some(&Body {
                facility_name,
                admin_username,
                admin_display_name,
                password,
            }),
        )
    }

    pub fn login(&self, username: &str, password: &str) -> Result<AuthResponse, String> {
        #[derive(Serialize)]
        struct Body<'a> {
            username: &'a str,
            password: &'a str,
        }
        self.request_json(
            "POST",
            "/api/v1/auth/login",
            Some(&Body { username, password }),
        )
    }

    pub fn logout(&self) -> Result<(), String> {
        let _: serde_json::Value =
            self.request_json("POST", "/api/v1/auth/logout", Option::<&()>::None)?;
        Ok(())
    }

    pub fn list_staff(&self) -> Result<Vec<StaffSummary>, String> {
        self.request_json("GET", "/api/v1/staff", Option::<&()>::None)
    }

    pub fn create_staff(
        &self,
        username: &str,
        display_name: &str,
        role: &str,
        unit_scope: &str,
        password: &str,
    ) -> Result<StaffSummary, String> {
        #[derive(Serialize)]
        struct Body<'a> {
            username: &'a str,
            display_name: &'a str,
            role: &'a str,
            unit_scope: &'a str,
            confirm_site_wide: bool,
            password: &'a str,
        }
        self.request_json(
            "POST",
            "/api/v1/staff",
            Some(&Body {
                username,
                display_name,
                role,
                unit_scope,
                confirm_site_wide: unit_scope.trim() == "*",
                password,
            }),
        )
    }

    pub fn list_audit(&self) -> Result<Vec<AuditEntry>, String> {
        self.request_json("GET", "/api/v1/audit", Option::<&()>::None)
    }

    pub fn list_residents(&self) -> Result<Vec<ResidentDto>, String> {
        self.request_json("GET", "/api/v1/residents", Option::<&()>::None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_resident(
        &self,
        resident_code: &str,
        full_name: &str,
        unit_name: &str,
        room: &str,
        is_npo: bool,
        diet_type: &str,
        food_texture: &str,
        liquid_consistency: &str,
        allergies: Vec<String>,
        fluid_restriction_ml: Option<u32>,
    ) -> Result<ResidentDto, String> {
        #[derive(Serialize)]
        struct Body<'a> {
            resident_code: &'a str,
            full_name: &'a str,
            unit_name: &'a str,
            room: &'a str,
            is_npo: bool,
            diet_type: &'a str,
            food_texture: &'a str,
            liquid_consistency: &'a str,
            allergies: Vec<String>,
            fluid_restriction_ml: Option<u32>,
        }
        self.request_json(
            "POST",
            "/api/v1/residents",
            Some(&Body {
                resident_code,
                full_name,
                unit_name,
                room,
                is_npo,
                diet_type,
                food_texture,
                liquid_consistency,
                allergies,
                fluid_restriction_ml,
            }),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_diet_order(
        &self,
        resident_id: &str,
        is_npo: bool,
        diet_type: &str,
        food_texture: &str,
        liquid_consistency: &str,
        allergies: Vec<String>,
        fluid_restriction_ml: Option<u32>,
        change_reason: &str,
    ) -> Result<ResidentDto, String> {
        #[derive(Serialize)]
        struct Body<'a> {
            is_npo: bool,
            diet_type: &'a str,
            food_texture: &'a str,
            liquid_consistency: &'a str,
            allergies: Vec<String>,
            fluid_restriction_ml: Option<u32>,
            change_reason: &'a str,
        }
        self.request_json(
            "PUT",
            &format!("/api/v1/residents/{resident_id}/diet-order"),
            Some(&Body {
                is_npo,
                diet_type,
                food_texture,
                liquid_consistency,
                allergies,
                fluid_restriction_ml,
                change_reason,
            }),
        )
    }

    pub fn list_recipes(&self) -> Result<Vec<RecipeDto>, String> {
        self.request_json("GET", "/api/v1/recipes", Option::<&()>::None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_recipe(
        &self,
        recipe_version: &str,
        name: &str,
        portion_code: &str,
        texture_code: &str,
        iddsi_food_level: Option<u8>,
        iddsi_liquid_level: Option<u8>,
        allergens: Vec<String>,
        approved_diets: Vec<String>,
        cost_cents: Option<u64>,
    ) -> Result<RecipeDto, String> {
        #[derive(Serialize)]
        struct Body<'a> {
            recipe_version: &'a str,
            name: &'a str,
            portion_code: &'a str,
            texture_code: &'a str,
            iddsi_food_level: Option<u8>,
            iddsi_liquid_level: Option<u8>,
            allergens: Vec<String>,
            approved_diets: Vec<String>,
            cost_cents: Option<u64>,
        }
        self.request_json(
            "POST",
            "/api/v1/recipes",
            Some(&Body {
                recipe_version,
                name,
                portion_code,
                texture_code,
                iddsi_food_level,
                iddsi_liquid_level,
                allergens,
                approved_diets,
                cost_cents,
            }),
        )
    }

    pub fn verify_recipe_clinical(&self, recipe_id: &str) -> Result<RecipeDto, String> {
        self.request_json(
            "POST",
            &format!("/api/v1/recipes/{recipe_id}/verify-clinical"),
            Option::<&()>::None,
        )
    }

    pub fn list_packets(&self) -> Result<Vec<PacketSummary>, String> {
        self.request_json("GET", "/api/v1/packets", Option::<&()>::None)
    }

    pub fn create_packet(
        &self,
        service_date: &str,
        meal: &str,
        recipe_ids: Vec<String>,
    ) -> Result<PacketSummary, String> {
        #[derive(Serialize)]
        struct Body<'a> {
            service_date: &'a str,
            meal: &'a str,
            menu_revision: u64,
            recipe_ids: Vec<String>,
        }
        self.request_json(
            "POST",
            "/api/v1/packets",
            Some(&Body {
                service_date,
                meal,
                menu_revision: 1,
                recipe_ids,
            }),
        )
    }

    pub fn get_packet_detail(&self, packet_id: &str) -> Result<PacketDetail, String> {
        self.request_json(
            "GET",
            &format!("/api/v1/packets/{packet_id}"),
            Option::<&()>::None,
        )
    }

    pub fn get_ticket_html(
        &self,
        packet_id: &str,
        ticket_id: &str,
    ) -> Result<TicketHtmlResponse, String> {
        self.request_json(
            "GET",
            &format!("/api/v1/packets/{packet_id}/tickets/{ticket_id}/html"),
            Option::<&()>::None,
        )
    }

    pub fn record_return(
        &self,
        packet_id: &str,
        ticket_id: &str,
        marked_portions: Vec<PortionKeyDto>,
        notes: &str,
        ambiguous: bool,
    ) -> Result<(), String> {
        #[derive(Serialize)]
        struct Body<'a> {
            ticket_id: &'a str,
            marked_portions: Vec<PortionKeyDto>,
            notes: &'a str,
            ambiguous: bool,
        }
        let _: serde_json::Value = self.request_json(
            "POST",
            &format!("/api/v1/packets/{packet_id}/returns"),
            Some(&Body {
                ticket_id,
                marked_portions,
                notes,
                ambiguous,
            }),
        )?;
        Ok(())
    }

    pub fn submit_review(
        &self,
        packet_id: &str,
        ticket_id: &str,
        printed_diet_order_version: u64,
        disposition: &str,
        selected_portions: Vec<PortionKeyDto>,
    ) -> Result<ReviewInfo, String> {
        #[derive(Serialize)]
        struct Body<'a> {
            ticket_id: &'a str,
            printed_diet_order_version: u64,
            disposition: &'a str,
            selected_portions: Vec<PortionKeyDto>,
        }
        self.request_json(
            "POST",
            &format!("/api/v1/packets/{packet_id}/reviews"),
            Some(&Body {
                ticket_id,
                printed_diet_order_version,
                disposition,
                selected_portions,
            }),
        )
    }

    pub fn release_tally(&self, packet_id: &str) -> Result<TallyReleaseResponse, String> {
        self.request_json(
            "POST",
            &format!("/api/v1/packets/{packet_id}/release-tally"),
            Option::<&()>::None,
        )
    }

    fn request_json<B: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<&B>,
    ) -> Result<R, String> {
        if self.session_rejected() {
            return Err("Sign in again.".into());
        }
        let mut stream = TcpStream::connect_timeout(&self.addr, Duration::from_secs(3))
            .map_err(|err| format!("Could not reach facility host: {err}"))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

        let body_bytes = match body {
            Some(payload) => serde_json::to_vec(payload)
                .map_err(|err| format!("Failed to encode request: {err}"))?,
            None => Vec::new(),
        };

        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            self.host_header
        );
        if let Some(token) = &self.token {
            request.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        if !body_bytes.is_empty() {
            request.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body_bytes.len()
            ));
        }
        request.push_str("\r\n");

        stream
            .write_all(request.as_bytes())
            .and_then(|_| {
                if !body_bytes.is_empty() {
                    stream.write_all(&body_bytes)
                } else {
                    Ok(())
                }
            })
            .map_err(|err| format!("Failed sending request to facility host: {err}"))?;

        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|err| format!("Failed reading response from facility host: {err}"))?;

        let (status, payload) = parse_http_response(&raw)?;
        if status == 401 && self.token.is_some() {
            self.unauthorized.store(true, Ordering::Relaxed);
        }
        if (200..300).contains(&status) {
            serde_json::from_slice(&payload)
                .map_err(|err| format!("Invalid response from facility host: {err}"))
        } else {
            let error_msg = serde_json::from_slice::<serde_json::Value>(&payload)
                .ok()
                .and_then(|val| val.get("error").and_then(|v| v.as_str()).map(str::to_owned))
                .unwrap_or_else(|| format!("Facility host returned HTTP {status}."));
            Err(error_msg)
        }
    }
}

pub fn parse_http_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let header_end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "Malformed HTTP response from facility host.".to_owned())?;
    let header_text = std::str::from_utf8(&raw[..header_end])
        .map_err(|_| "Non-UTF-8 HTTP headers from facility host.".to_owned())?;
    let mut lines = header_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "Missing HTTP status line.".to_owned())?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("Invalid HTTP status line: {status_line}"))?;

    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = val.trim().parse::<usize>().ok();
            }
        }
    }

    let body_raw = &raw[header_end + 4..];
    let body = if chunked {
        decode_chunked(body_raw)?
    } else if let Some(len) = content_length {
        body_raw[..len.min(body_raw.len())].to_vec()
    } else {
        body_raw.to_vec()
    };
    Ok((status, body))
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            return Err("Malformed chunked HTTP response.".to_owned());
        };
        let size_str = std::str::from_utf8(&data[..pos])
            .map_err(|_| "Invalid chunk size.".to_owned())?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| format!("Invalid chunk length '{size_str}'."))?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err("Truncated chunked HTTP response.".to_owned());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parses_fixed_and_chunked_http_responses() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n{\"ok\":true}!!";
        let (status, body) = parse_http_response(raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"{\"ok\":true}!!");

        let chunked = b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let (status, body) = parse_http_response(chunked).unwrap();
        assert_eq!(status, 201);
        assert_eq!(body, b"hello world");
    }

    #[test]
    fn managed_host_starts_onboards_and_shuts_down_cleanly() {
        let host_bin = find_host_binary();
        if host_bin.is_err() {
            // Compiled host binary may not exist during pure library checks.
            return;
        }
        let temp_dir =
            env::temp_dir().join(format!("shoreline-client-host-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let host = ManagedHost::spawn_in_dir(&temp_dir).unwrap();
        let mut client = ApiClient::new(host.base_url()).unwrap();
        let status = client.setup_status().unwrap();
        assert!(!status.facility_initialized);
        assert!(!status.has_admin);

        client
            .initialize_facility(
                "Pine Cove Care",
                "admin",
                "System Admin",
                "SecurePassword123!",
            )
            .unwrap();
        let status_after = client.setup_status().unwrap();
        assert!(status_after.facility_initialized);
        assert!(status_after.has_admin);

        let auth = client.login("admin", "SecurePassword123!").unwrap();
        assert_eq!(auth.user.role, "admin");
        client.set_token(Some(auth.token));
        let staff = client.list_staff().unwrap();
        assert_eq!(staff.len(), 1);
        client.logout().unwrap();

        drop(host);
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
