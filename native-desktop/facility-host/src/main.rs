mod api;
mod auth;
mod db;

use crate::db::{initialize_facility, open_database, validate_facility_name};
use std::{
    env,
    error::Error,
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};
use tokio::net::TcpListener;

const DEFAULT_PORT: u16 = 17_365;
const USAGE: &str = "Usage: shorelineops-facility-host --data-dir <directory> [--port <port> | --initialize-facility <name>]";

struct Options {
    data_dir: PathBuf,
    port: u16,
    facility_name: Option<String>,
}

impl Options {
    fn from_args() -> Result<Option<Self>, io::Error> {
        let mut args = env::args_os().skip(1);
        let mut data_dir = None;
        let mut port = None;
        let mut facility_name = None;
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, USAGE);
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--help" | "-h") => return Ok(None),
                Some("--data-dir") if data_dir.is_none() => {
                    data_dir = Some(PathBuf::from(
                        args.next()
                            .filter(|path| !path.is_empty())
                            .ok_or_else(invalid)?,
                    ));
                }
                Some("--port") if port.is_none() => {
                    port = Some(
                        args.next()
                            .and_then(|value| value.to_str()?.parse::<u16>().ok())
                            .ok_or_else(invalid)?,
                    );
                }
                Some("--initialize-facility") if facility_name.is_none() => {
                    facility_name = Some(
                        args.next()
                            .and_then(|value| value.into_string().ok())
                            .ok_or_else(invalid)?,
                    );
                }
                _ => return Err(invalid()),
            }
        }
        if port.is_some() && facility_name.is_some() {
            return Err(invalid());
        }
        Ok(Some(Self {
            data_dir: data_dir.ok_or_else(invalid)?,
            port: port.unwrap_or(DEFAULT_PORT),
            facility_name: facility_name.map(validate_facility_name).transpose()?,
        }))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let Some(options) = Options::from_args()? else {
        println!("{USAGE}");
        return Ok(());
    };
    if let Some(name) = options.facility_name {
        let pool = open_database(&options.data_dir).await?;
        initialize_facility(&pool, &name).await?;
        pool.close().await;
        println!("Facility initialized.");
        return Ok(());
    }
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, options.port)).await?;
    let pool = open_database(&options.data_dir).await?;

    println!(
        "ShorelineOps facility host listening on http://{}/api/v1/health",
        listener.local_addr()?
    );
    axum::serve(listener, api::router(pool.clone()))
        .with_graceful_shutdown(async {
            if let Err(error) = tokio::signal::ctrl_c().await {
                eprintln!("Could not install shutdown signal handler: {error}");
            }
        })
        .await?;
    pool.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    mod scope;
    use super::*;
    use crate::api::{Health, SetupStatus, health, setup_status};
    use crate::db::{APPLICATION_ID, DATABASE_NAME, SCHEMA_VERSION};
    use axum::{
        Json,
        body::{Body, to_bytes},
        extract::State,
        http::{Method, Request, StatusCode},
    };
    use serde_json::{Value, json};
    use sqlx::{Connection, sqlite::SqliteConnectOptions};
    use tower::ServiceExt;

    async fn json_request(
        app: &axum::Router,
        method: Method,
        uri: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(tok) = token {
            builder = builder.header("Authorization", format!("Bearer {tok}"));
        }
        let req = if let Some(payload) = body {
            builder
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap()
        } else {
            builder.body(Body::empty()).unwrap()
        };
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, parsed)
    }

    #[tokio::test]
    async fn version_one_migrates_and_only_one_initializer_can_claim_it() {
        let data_dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(data_dir.path().join(DATABASE_NAME))
            .create_if_missing(true);
        let mut connection = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
        sqlx::query(&format!("PRAGMA application_id = {APPLICATION_ID}"))
            .execute(&mut connection)
            .await
            .unwrap();
        sqlx::query("PRAGMA user_version = 1")
            .execute(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();

        let pool = open_database(data_dir.path()).await.unwrap();
        assert!(
            !setup_status(State(pool.clone()))
                .await
                .unwrap()
                .0
                .facility_initialized
        );
        let (first, second) = tokio::join!(
            initialize_facility(&pool, "First facility"),
            initialize_facility(&pool, "Second facility"),
        );
        assert_ne!(first.is_ok(), second.is_ok());
        pool.close().await;

        let pool = open_database(data_dir.path()).await.unwrap();
        let SetupStatus {
            facility_initialized,
            has_admin,
            ..
        } = setup_status(State(pool.clone())).await.unwrap().0;
        assert!(facility_initialized);
        assert!(!has_admin);
        let name: String = sqlx::query_scalar("SELECT name FROM facility")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            name,
            if first.is_ok() {
                "First facility"
            } else {
                "Second facility"
            }
        );
    }

    #[tokio::test]
    async fn blank_database_keeps_its_identity_across_restart() {
        let data_dir = tempfile::tempdir().unwrap();
        let pool = open_database(data_dir.path()).await.unwrap();
        assert!(data_dir.path().join(DATABASE_NAME).is_file());
        pool.close().await;

        let restarted = open_database(data_dir.path()).await.unwrap();
        let app_id: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&restarted)
            .await
            .unwrap();
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&restarted)
            .await
            .unwrap();
        assert_eq!((app_id, version), (APPLICATION_ID, SCHEMA_VERSION));
        let (status, Json(payload)): (StatusCode, Json<Health>) =
            health(State(restarted.clone())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(payload.api_version, api::API_VERSION);

        restarted.close().await;
        assert_eq!(
            health(State(restarted)).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn existing_unrelated_database_is_rejected() {
        let data_dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(data_dir.path().join(DATABASE_NAME))
            .create_if_missing(true);
        let mut connection = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
        sqlx::query("CREATE TABLE unrelated (id INTEGER)")
            .execute(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();

        assert!(open_database(data_dir.path()).await.is_err());
        let mut connection = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
        let app_id: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&mut connection)
            .await
            .unwrap();
        assert_eq!(app_id, 0);
        connection.close().await.unwrap();
    }

    #[tokio::test]
    async fn onboarding_roles_audit_immutability_and_paper_workflow_fail_closed() {
        let data_dir = tempfile::tempdir().unwrap();
        let pool = open_database(data_dir.path()).await.unwrap();
        let app = api::router(pool.clone());

        // Unauthenticated requests fail closed.
        let (status, _) = json_request(&app, Method::GET, "/api/v1/residents", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // Concurrent onboarding allows only one winner.
        let init_payload = json!({
            "facility_name": "Harborview Care",
            "admin_username": "admin1",
            "admin_display_name": "Facility Admin",
            "password": "AdminPassword123!"
        });
        let (r1, r2) = tokio::join!(
            json_request(
                &app,
                Method::POST,
                "/api/v1/setup/initialize",
                None,
                Some(init_payload.clone())
            ),
            json_request(
                &app,
                Method::POST,
                "/api/v1/setup/initialize",
                None,
                Some(init_payload)
            )
        );
        assert_ne!(r1.0 == StatusCode::OK, r2.0 == StatusCode::OK);

        // Admin signs in and creates dietitian + kitchen_manager + cook.
        let (status, auth_admin) = json_request(
            &app,
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({ "username": "admin1", "password": "AdminPassword123!" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let admin_tok = auth_admin["token"].as_str().unwrap().to_owned();

        let (status, _) = json_request(
            &app,
            Method::POST,
            "/api/v1/staff",
            Some(&admin_tok),
            Some(json!({
                "username": "rd1",
                "display_name": "Registered Dietitian",
                "role": "dietitian", "unit_scope": "*", "confirm_site_wide": true,
                "password": "DietitianPass123!"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, _) = json_request(
            &app,
            Method::POST,
            "/api/v1/staff",
            Some(&admin_tok),
            Some(json!({
                "username": "km1",
                "display_name": "Kitchen Manager",
                "role": "kitchen_manager", "unit_scope": "*", "confirm_site_wide": true,
                "password": "KitchenPass123!"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        // Admin is denied clinical resident creation.
        let (status, _) = json_request(
            &app,
            Method::POST,
            "/api/v1/residents",
            Some(&admin_tok),
            Some(json!({
                "resident_code": "R-100",
                "full_name": "Synthetic Resident A",
                "unit_name": "North",
                "room": "101",
                "is_npo": false,
                "diet_type": "Regular",
                "food_texture": "Regular",
                "liquid_consistency": "Thin",
                "allergies": [],
                "fluid_restriction_ml": null
            })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Dietitian and kitchen manager log in.
        let (_, auth_rd) = json_request(
            &app,
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({ "username": "rd1", "password": "DietitianPass123!" })),
        )
        .await;
        let rd_tok = auth_rd["token"].as_str().unwrap().to_owned();

        let (_, auth_km) = json_request(
            &app,
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({ "username": "km1", "password": "KitchenPass123!" })),
        )
        .await;
        let km_tok = auth_km["token"].as_str().unwrap().to_owned();

        // Create two residents: one Regular with Milk allergy, one NPO.
        let (status, res_a) = json_request(
            &app,
            Method::POST,
            "/api/v1/residents",
            Some(&rd_tok),
            Some(json!({
                "resident_code": "R-101",
                "full_name": "Synthetic Resident A",
                "unit_name": "North",
                "room": "101",
                "is_npo": false,
                "diet_type": "Regular",
                "food_texture": "Regular",
                "liquid_consistency": "Thin",
                "allergies": ["Milk"],
                "fluid_restriction_ml": null
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let res_a_id = res_a["id"].as_str().unwrap().to_owned();

        let (status, _) = json_request(
            &app,
            Method::POST,
            "/api/v1/residents",
            Some(&rd_tok),
            Some(json!({
                "resident_code": "R-102",
                "full_name": "Synthetic Resident NPO",
                "unit_name": "North",
                "room": "102",
                "is_npo": true,
                "diet_type": "Regular",
                "food_texture": "Regular",
                "liquid_consistency": "Thin",
                "allergies": [],
                "fluid_restriction_ml": null
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        // Kitchen manager creates two recipes: one safe, one with Butter (synonym of Milk).
        let (status, rcp_safe) = json_request(
            &app,
            Method::POST,
            "/api/v1/recipes",
            Some(&km_tok),
            Some(json!({
                "recipe_version": "cod-v1",
                "name": "Herb Baked Cod",
                "portion_code": "4oz",
                "texture_code": "regular",
                "iddsi_food_level": 7,
                "iddsi_liquid_level": null,
                "allergens": ["Fish"],
                "approved_diets": ["Regular"],
                "cost_cents": 275
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let rcp_safe_id = rcp_safe["id"].as_str().unwrap().to_owned();

        let (status, rcp_butter) = json_request(
            &app,
            Method::POST,
            "/api/v1/recipes",
            Some(&km_tok),
            Some(json!({
                "recipe_version": "mash-v1",
                "name": "Buttered Potato",
                "portion_code": "4oz",
                "texture_code": "regular",
                "iddsi_food_level": 7,
                "iddsi_liquid_level": null,
                "allergens": ["Butter"],
                "approved_diets": ["Regular"],
                "cost_cents": null
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let rcp_butter_id = rcp_butter["id"].as_str().unwrap().to_owned();

        // Kitchen manager cannot clinically verify recipes.
        let (status, _) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/recipes/{rcp_safe_id}/verify-clinical"),
            Some(&km_tok),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Dietitian verifies both recipes.
        for rid in [&rcp_safe_id, &rcp_butter_id] {
            let (status, verified) = json_request(
                &app,
                Method::POST,
                &format!("/api/v1/recipes/{rid}/verify-clinical"),
                Some(&rd_tok),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(verified["clinical_verified"], json!(true));
        }

        // Updating recipe resets clinical verification (tamper-reset).
        let (status, updated) = json_request(
            &app,
            Method::PUT,
            &format!("/api/v1/recipes/{rcp_safe_id}"),
            Some(&km_tok),
            Some(json!({
                "recipe_version": "cod-v1",
                "name": "Herb Baked Cod",
                "portion_code": "4oz",
                "texture_code": "regular",
                "iddsi_food_level": 7,
                "iddsi_liquid_level": null,
                "allergens": ["Fish"],
                "approved_diets": ["Regular"],
                "cost_cents": 280
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(updated["clinical_verified"], json!(false));

        let (status, _) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/recipes/{rcp_safe_id}/verify-clinical"),
            Some(&rd_tok),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // Print meal packet.
        let (status, packet) = json_request(
            &app,
            Method::POST,
            "/api/v1/packets",
            Some(&km_tok),
            Some(json!({
                "service_date": "2026-12-13",
                "meal": "Lunch",
                "menu_revision": 1,
                "recipe_ids": [rcp_safe_id, rcp_butter_id]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let packet_id = packet["id"].as_str().unwrap().to_owned();

        let (status, detail) = json_request(
            &app,
            Method::GET,
            &format!("/api/v1/packets/{packet_id}"),
            Some(&km_tok),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let tickets = detail["tickets"].as_array().unwrap();
        assert_eq!(tickets.len(), 2);

        let ticket_a = tickets
            .iter()
            .find(|t| t["resident_id"] == res_a_id)
            .unwrap();
        let ticket_npo = tickets.iter().find(|t| t["is_npo"] == json!(true)).unwrap();
        let tid_a = ticket_a["ticket_id"].as_str().unwrap().to_owned();
        let tid_npo = ticket_npo["ticket_id"].as_str().unwrap().to_owned();

        // Render printable paper HTML for ticket A.
        let (status, html_resp) = json_request(
            &app,
            Method::GET,
            &format!("/api/v1/packets/{packet_id}/tickets/{tid_a}/html"),
            Some(&km_tok),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(html_resp["html"].as_str().unwrap().contains(&tid_a));

        let safe_portion = ticket_a["choices"][0]["portion_key"].clone();
        let butter_portion = ticket_a["choices"][1]["portion_key"].clone();

        // Record paper return on ticket A.
        let (status, _) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/packets/{packet_id}/returns"),
            Some(&km_tok),
            Some(json!({
                "ticket_id": tid_a,
                "marked_portions": [safe_portion],
                "notes": "Circled cod",
                "ambiguous": false
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // Kitchen manager cannot approve ticket reviews.
        let (status, _) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/packets/{packet_id}/reviews"),
            Some(&km_tok),
            Some(json!({
                "ticket_id": tid_a,
                "printed_diet_order_version": 1,
                "disposition": "verified",
                "selected_portions": [safe_portion]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Dietitian review rejects Butter (Milk synonym) on resident A.
        let (status, err_resp) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/packets/{packet_id}/reviews"),
            Some(&rd_tok),
            Some(json!({
                "ticket_id": tid_a,
                "printed_diet_order_version": 1,
                "disposition": "verified",
                "selected_portions": [butter_portion]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err_resp["error"]
                .as_str()
                .unwrap()
                .contains("Allergen conflict")
        );

        // Dietitian review rejects verifying NPO resident.
        let (status, err_npo) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/packets/{packet_id}/reviews"),
            Some(&rd_tok),
            Some(json!({
                "ticket_id": tid_npo,
                "printed_diet_order_version": 1,
                "disposition": "verified",
                "selected_portions": [safe_portion]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(err_npo["error"].as_str().unwrap().contains("NPO"));

        // Dietitian approves safe cod for A, excludes NPO resident.
        let (status, _) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/packets/{packet_id}/reviews"),
            Some(&rd_tok),
            Some(json!({
                "ticket_id": tid_a,
                "printed_diet_order_version": 1,
                "disposition": "verified",
                "selected_portions": [safe_portion]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/packets/{packet_id}/reviews"),
            Some(&rd_tok),
            Some(json!({
                "ticket_id": tid_npo,
                "printed_diet_order_version": 1,
                "disposition": "excluded_npo",
                "selected_portions": []
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // Release kitchen counts and verify exact portion + food cost math.
        let (status, tally) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/packets/{packet_id}/release-tally"),
            Some(&km_tok),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(tally["verified_meals"], json!(1));
        assert_eq!(tally["excluded_tickets"], json!(1));
        assert_eq!(tally["portions"][0]["count"], json!(1));
        assert_eq!(tally["cost"]["known_cents"], json!(280));
        assert_eq!(tally["cost"]["cost_per_verified_meal_cents"], json!(280));

        // Diet order update after print makes the old packet stale on subsequent release.
        let (status, _) = json_request(
            &app,
            Method::PUT,
            &format!("/api/v1/residents/{res_a_id}/diet-order"),
            Some(&rd_tok),
            Some(json!({
                "is_npo": false,
                "diet_type": "Regular",
                "food_texture": "Pureed",
                "liquid_consistency": "Thin",
                "allergies": ["Milk"],
                "fluid_restriction_ml": null,
                "change_reason": "Swallow eval"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, stale_err) = json_request(
            &app,
            Method::POST,
            &format!("/api/v1/packets/{packet_id}/release-tally"),
            Some(&km_tok),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(stale_err["error"].as_str().unwrap().contains("StaleTicket"));

        // Audit log trigger blocks UPDATE and DELETE.
        assert!(
            sqlx::query("UPDATE audit_log SET outcome = 'TAMPERED' WHERE id = 1")
                .execute(&pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("DELETE FROM audit_log WHERE id = 1")
                .execute(&pool)
                .await
                .is_err()
        );

        // Logout revokes session token immediately.
        let (status, _) = json_request(
            &app,
            Method::POST,
            "/api/v1/auth/logout",
            Some(&admin_tok),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) =
            json_request(&app, Method::GET, "/api/v1/auth/me", Some(&admin_tok), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
