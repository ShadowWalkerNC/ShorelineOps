use super::*;

async fn call(
    app: &axum::Router,
    verb: Method,
    path: &str,
    token: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let (status, value) = json_request(
        app,
        verb.clone(),
        &format!("/api/v1/{path}"),
        Some(token),
        body,
    )
    .await;
    assert_eq!(status.as_u16(), expected, "{verb} {path}: {value}");
    value
}

async fn login(app: &axum::Router, name: &str) -> String {
    call(
        app,
        Method::POST,
        "auth/login",
        "test",
        Some(json!({"username":name,"password":"SyntheticTest123!"})),
        200,
    )
    .await["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn setup(pool: &sqlx::SqlitePool) -> (axum::Router, String) {
    let app = api::router(pool.clone());
    call(&app,Method::POST,"setup/initialize","test",Some(json!({"facility_name":"Synthetic test","admin_username":"admin1","admin_display_name":"Admin","password":"SyntheticTest123!"})),200).await;
    let adm = login(&app, "admin1").await;
    (app, adm)
}

async fn staff(app: &axum::Router, admin: &str, name: &str, role: &str, scope: &str) -> String {
    call(app, Method::POST,"staff",admin, Some(json!({"username":name,"display_name":role,"role":role,"unit_scope":scope,"confirm_site_wide":scope=="*","password":"SyntheticTest123!"})),201).await;
    login(app, name).await
}

fn order(unit: &str, code: &str) -> Value {
    json!({"resident_code":code,"full_name":"Synthetic Resident A","unit_name":unit,"room":"101","is_npo":false,"diet_type":"Regular","food_texture":"Regular","liquid_consistency":"Thin","allergies":["Milk"],"fluid_restriction_ml":null})
}

#[tokio::test]
async fn south_nurse_cannot_read_or_change_north() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open_database(dir.path()).await.unwrap();
    let (app, admin) = setup(&pool).await;
    let north = staff(&app, &admin, "north1", "nurse", "North").await;
    let south = staff(&app, &admin, "south1", "nurse", "South").await;
    let first = call(
        &app,
        Method::POST,
        "residents",
        &north,
        Some(order("North", "R-101")),
        201,
    )
    .await;
    let mut npo = order("North", "R-102");
    npo["is_npo"] = json!(true);
    call(&app, Method::POST, "residents", &north, Some(npo), 201).await;
    let list = call(&app, Method::GET, "residents", &south, None, 200).await;
    assert_eq!(
        list.as_array().unwrap().len(),
        0,
        "South nurse received North residents"
    );
    call(
        &app,
        Method::POST,
        "residents",
        &south,
        Some(order("North", "R-103")),
        403,
    )
    .await;
    let id = first["id"].as_str().unwrap();
    call(
        &app,
        Method::GET,
        &format!("residents/{id}"),
        &north,
        None,
        200,
    )
    .await;
    call(
        &app,
        Method::GET,
        &format!("residents/{id}"),
        &south,
        None,
        403,
    )
    .await;
    let path = format!("residents/{id}/diet-order");
    let mut update = order("South", "R-101");
    update["change_reason"] = json!("Test revision");
    call(&app, Method::PUT, &path, &south, Some(update.clone()), 403).await;
    let rows = call(&app, Method::GET, "residents", &north, None, 200).await;
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .all(|r| r["diet_order_version"] == 1)
    );
    update["unit_name"] = json!("North");
    call(&app, Method::PUT, &path, &north, Some(update.clone()), 200).await;
    call(
        &app,
        Method::POST,
        "residents",
        &south,
        Some(order("South", "R-103")),
        201,
    )
    .await;
    call(&app, Method::POST, "auth/logout", &south, None, 200).await;
    call(&app, Method::GET, "residents", &south, None, 401).await;
    pool.close().await;
    let pool = open_database(dir.path()).await.unwrap();
    let app = api::router(pool.clone());
    call(&app, Method::GET, "residents", &south, None, 401).await;
    let south = login(&app, "south1").await;
    let rows = call(&app, Method::GET, "residents", &south, None, 200).await;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["unit_name"], "South");
    call(&app, Method::PUT, &path, &south, Some(update), 403).await;
}
#[tokio::test]
async fn packet_reads_writes_and_history_require_the_entire_original_wing() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open_database(dir.path()).await.unwrap();
    let (app, admin) = setup(&pool).await;
    let all = staff(&app, &admin, "all1", "dietitian", "*").await;
    let north = staff(&app, &admin, "north1", "dietitian", "North").await;
    let south = staff(&app, &admin, "south1", "dietitian", "South").await;
    call(
        &app,
        Method::POST,
        "residents",
        &north,
        Some(order("North", "R-101")),
        201,
    )
    .await;
    call(
        &app,
        Method::POST,
        "residents",
        &south,
        Some(order("South", "R-102")),
        201,
    )
    .await;
    call(&app, Method::GET, "audit", &north, None, 403).await;
    let recipe=call(&app,Method::POST,"recipes",&all,Some(json!({
        "recipe_version":"cod-v1","name":"Herb Baked Cod","portion_code":"4oz","texture_code":"regular",
        "iddsi_food_level":7,"iddsi_liquid_level":null,"allergens":["Fish"],"approved_diets":["Regular"],"cost_cents":280
    })),201).await;
    let verify = format!("recipes/{}/verify-clinical", recipe["id"].as_str().unwrap());
    call(&app, Method::POST, &verify, &north, None, 403).await;
    call(&app, Method::POST, &verify, &all, None, 200).await;
    let payload = json!({"service_date":"2026-12-13","meal":"Lunch","menu_revision":1,"recipe_ids":[recipe["id"]]});
    let mixed = call(
        &app,
        Method::POST,
        "packets",
        &all,
        Some(payload.clone()),
        201,
    )
    .await;
    let mixed_path = format!("packets/{}", mixed["id"].as_str().unwrap());
    call(&app, Method::GET, &mixed_path, &north, None, 403).await;
    let pkt = call(&app, Method::POST, "packets", &north, Some(payload), 201).await;
    let path = format!("packets/{}", pkt["id"].as_str().unwrap());
    let list = call(&app, Method::GET, "packets", &north, None, 200).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let details = call(&app, Method::GET, &path, &north, None, 200).await;
    assert_eq!(details["tickets"].as_array().unwrap().len(), 1);
    let t = &details["tickets"][0];
    assert_eq!(t["unit_name"], "North");
    let tid = t["ticket_id"].as_str().unwrap();
    let html = format!("{path}/tickets/{tid}/html");
    let key = &t["choices"][0]["portion_key"];
    let returned = json!({"ticket_id":tid,"marked_portions":[key],"notes":"","ambiguous":false});
    let review = json!({"ticket_id":tid,"printed_diet_order_version":1,"disposition":"verified","selected_portions":[key]});
    for (user, status) in [(&south, 403), (&north, 200)] {
        call(&app, Method::GET, &path, user, None, status).await;
        call(&app, Method::GET, &html, user, None, status).await;
        call(
            &app,
            Method::POST,
            &format!("{path}/returns"),
            user,
            Some(returned.clone()),
            status,
        )
        .await;
        call(
            &app,
            Method::POST,
            &format!("{path}/reviews"),
            user,
            Some(review.clone()),
            status,
        )
        .await;
        call(
            &app,
            Method::POST,
            &format!("{path}/release-tally"),
            user,
            None,
            status,
        )
        .await;
    }
    // Simulate a later approved transfer. Neither wing inherits past packets.
    sqlx::query("UPDATE residents SET unit_name='South', wing_id=(SELECT id FROM wings WHERE name='South') WHERE unit_name='North'")
        .execute(&pool).await.unwrap();
    for user in [&north, &south] {
        assert_eq!(
            call(&app, Method::GET, "packets", user, None, 200).await,
            json!([])
        );
        call(&app, Method::GET, &path, user, None, 403).await;
        call(&app, Method::GET, &mixed_path, user, None, 403).await;
    }
    let history = call(&app, Method::GET, &path, &all, None, 200).await;
    assert_eq!(history["latest_tally"]["verified_meals"], 1);
}

#[tokio::test]
async fn site_and_tenant_binding_revocation_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open_database(dir.path()).await.unwrap();
    let (app, admin) = setup(&pool).await;
    let scoped = staff(&app, &admin, "scoped1", "admin", "South").await;
    call(&app, Method::GET, "staff", &scoped, None, 403).await;
    let payload = json!({"username":"test1","role":"nurse","display_name":"Test","password":"SyntheticTest123!"});
    call(
        &app,
        Method::POST,
        "staff",
        &scoped,
        Some(payload.clone()),
        403,
    )
    .await;
    call(&app, Method::POST, "staff", &admin, Some(payload), 400).await;
    let first = staff(&app, &admin, "nurse1", "nurse", "South").await;
    let second = login(&app, "nurse1").await;
    let me = call(&app, Method::GET, "auth/me", &first, None, 200).await;
    let id = me["id"].as_str().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let other_pool = open_database(other_dir.path()).await.unwrap();
    let (other, _) = setup(&other_pool).await;
    call(&other, Method::GET, "residents", &first, None, 401).await;
    for column in ["site_id", "tenant_id"] {
        let tok = login(&app, "nurse1").await;
        sqlx::query(&format!(
            "UPDATE staff_sessions SET {column}='different' WHERE token_hash=?"
        ))
        .bind(auth::sha256_hex(tok.as_bytes()))
        .execute(&pool)
        .await
        .unwrap();
        call(&app, Method::GET, "auth/me", &tok, None, 401).await;
    }
    let deactivate = format!("staff/{id}/deactivate");
    call(&app, Method::POST, &deactivate, &scoped, None, 403).await;
    call(&app, Method::POST, &deactivate, &admin, None, 200).await;
    for token in [&first, &second] {
        call(&app, Method::GET, "residents", token, None, 401).await;
        call(
            &app,
            Method::POST,
            "residents",
            token,
            Some(order("South", "R-101")),
            401,
        )
        .await;
    }
    pool.close().await;
    let pool = open_database(dir.path()).await.unwrap();
    let app = api::router(pool.clone());
    call(
        &app,
        Method::POST,
        "auth/login",
        "test",
        Some(json!({"username":"nurse1","password":"SyntheticTest123!"})),
        401,
    )
    .await;
    sqlx::query("UPDATE staff_users SET active=1 WHERE id=?")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    call(&app, Method::GET, "auth/me", &first, None, 401).await;
    let fresh = login(&app, "nurse1").await;
    sqlx::query("UPDATE staff_users SET unit_scope='*',wing_id=NULL WHERE id=?")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    call(&app, Method::GET, "auth/me", &fresh, None, 401).await;
}

#[tokio::test]
async fn default_wildcard_needs_an_independent_recorded_access_decision() {
    let dir = tempfile::tempdir().unwrap();
    let pool = open_database(dir.path()).await.unwrap();
    let (app, admin) = setup(&pool).await;
    let scoped = staff(&app, &admin, "scoped1", "admin", "South").await;
    let rd = staff(&app, &admin, "rd1", "dietitian", "*").await;
    let old_client = json!({
        "username":"olduser","display_name":"Test","role":"nurse",
        "unit_scope":"*","password":"SyntheticTest123!"
    });
    call(&app, Method::POST, "staff", &admin, Some(old_client), 400).await;
    // Simulate an old writer omitting unit_scope. A role alone cannot authorize it.
    for (name, role) in [("legacy1", "nurse"), ("legacy2", "admin")] {
        sqlx::query(
            "INSERT INTO staff_users(id,username,display_name,role,password_hash)
            SELECT ?,?,?,?,password_hash FROM staff_users WHERE username='admin1'",
        )
        .bind(name)
        .bind(name)
        .bind(name)
        .bind(role)
        .execute(&pool)
        .await
        .unwrap();
        call(
            &app,
            Method::POST,
            "auth/login",
            "test",
            Some(json!({"username":name,"password":"SyntheticTest123!"})),
            401,
        )
        .await;
    }
    let staff_list = call(&app, Method::GET, "staff", &admin, None, 200).await;
    assert_eq!(
        staff_list
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["scope_review_required"] == true)
            .count(),
        2
    );
    let path = "staff/legacy1/review-scope";
    let grant = json!({"unit_scope":"South","reason":"Synthetic assignment"});
    for denied in [&scoped, &rd] {
        call(&app, Method::POST, path, denied, Some(grant.clone()), 403).await;
    }
    for invalid in [
        json!({"unit_scope":"*","reason":" "}),
        json!({"unit_scope":"","reason":"Assignment"}),
    ] {
        call(&app, Method::POST, path, &admin, Some(invalid), 400).await;
    }
    call(&app, Method::POST, path, &admin, Some(grant.clone()), 200).await;
    call(&app, Method::POST, path, &admin, Some(grant), 409).await;
    let nurse = login(&app, "legacy1").await;
    let user = call(&app, Method::GET, "auth/me", &nurse, None, 200).await;
    assert_eq!(user["unit_scope"], "South");
    assert_eq!(user["role"], "nurse");
    call(
        &app,
        Method::POST,
        "residents",
        &nurse,
        Some(order("North", "R-101")),
        403,
    )
    .await;
    call(
        &app,
        Method::POST,
        "staff/legacy2/review-scope",
        &admin,
        Some(json!({"unit_scope":"*","reason":"Synthetic site administrator"})),
        200,
    )
    .await;
    let second = login(&app, "legacy2").await;
    call(&app, Method::GET, "staff", &second, None, 200).await;
    let reviews:i64=sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action='STAFF_SCOPE_REVIEW' AND actor_username='admin1' AND outcome='SUCCESS'").fetch_one(&pool).await.unwrap();
    assert_eq!(reviews, 2);
    sqlx::query("UPDATE staff_users SET site_wide_approved=0 WHERE username='legacy2'")
        .execute(&pool)
        .await
        .unwrap();
    call(&app, Method::GET, "auth/me", &second, None, 401).await;
    pool.close().await;
    let next = api::router(open_database(dir.path()).await.unwrap());
    call(&next, Method::GET, "auth/me", &second, None, 401).await;
    let fresh = login(&next, "legacy1").await;
    assert_eq!(
        call(&next, Method::GET, "auth/me", &fresh, None, 200).await["unit_scope"],
        "South"
    );
}
