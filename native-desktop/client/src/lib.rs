#[cfg(not(target_os = "android"))]
pub mod host;
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod print;

#[cfg(not(target_os = "android"))]
mod desktop {
    use super::host::{
        ApiClient, AuditEntry, ManagedHost, PacketDetail, PacketSummary, PortionKeyDto, RecipeDto,
        ResidentDto, SetupStatus, StaffSummary, StaffUser,
    };
    use super::print;
    use eframe::egui;
    use std::{env, fs, path::PathBuf};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum WorkspaceTab {
        Residents,
        Recipes,
        PrintTickets,
        EnterReturns,
        ReviewSelections,
        KitchenCounts,
        StaffAndAudit,
    }

    impl WorkspaceTab {
        const ALL: [(Self, &'static str); 7] = [
            (Self::Residents, "Residents"),
            (Self::Recipes, "Recipes"),
            (Self::PrintTickets, "Print tickets"),
            (Self::EnterReturns, "Enter returns"),
            (Self::ReviewSelections, "Review selections"),
            (Self::KitchenCounts, "Kitchen counts"),
            (Self::StaffAndAudit, "Staff & Audit"),
        ];
    }

    pub struct DesktopApp {
        managed_host: Option<ManagedHost>,
        client: Option<ApiClient>,
        setup: Option<SetupStatus>,
        current_user: Option<StaffUser>,
        tab: WorkspaceTab,
        banner_error: String,
        banner_info: String,

        // Onboarding fields
        onboard_facility_name: String,
        onboard_username: String,
        onboard_display_name: String,
        onboard_password: String,

        // Login fields
        login_username: String,
        login_password: String,

        // Cached operational state
        residents: Vec<ResidentDto>,
        recipes: Vec<RecipeDto>,
        packets: Vec<PacketSummary>,
        selected_packet_id: Option<String>,
        packet_detail: Option<PacketDetail>,
        staff_list: Vec<StaffSummary>,
        audit_entries: Vec<AuditEntry>,

        // Resident form & revision form
        new_res_code: String,
        new_res_name: String,
        new_res_unit: String,
        new_res_room: String,
        new_res_npo: bool,
        new_res_diet: String,
        new_res_texture: String,
        new_res_liquid: String,
        new_res_allergies: String,
        new_res_fluid_ml: String,
        selected_resident_id: Option<String>,
        edit_res_npo: bool,
        edit_res_diet: String,
        edit_res_texture: String,
        edit_res_liquid: String,
        edit_res_allergies: String,
        edit_res_fluid_ml: String,
        edit_res_reason: String,

        // Recipe form
        new_rcp_version: String,
        new_rcp_name: String,
        new_rcp_portion: String,
        new_rcp_texture: String,
        new_rcp_food_level: String,
        new_rcp_liquid_level: String,
        new_rcp_allergens: String,
        new_rcp_diets: String,
        new_rcp_cost_cents: String,

        // Packet creation
        packet_date: String,
        packet_meal: String,
        packet_recipe_ids: Vec<String>,
        preview_ticket_html: String,
        print_status: String,

        // Return entry & review
        selected_ticket_id: Option<String>,
        return_portions: Vec<PortionKeyDto>,
        return_notes: String,
        return_ambiguous: bool,
        review_disposition: String,
        review_portions: Vec<PortionKeyDto>,

        // Staff form
        new_staff_username: String,
        new_staff_display: String,
        new_staff_role: String,
        new_staff_unit: String,
        new_staff_password: String,
    }

    impl DesktopApp {
        pub fn connect() -> Self {
            let mut app = Self::empty();
            app.reconnect_host();
            app
        }

        fn empty() -> Self {
            Self {
                managed_host: None,
                client: None,
                setup: None,
                current_user: None,
                tab: WorkspaceTab::Residents,
                banner_error: String::new(),
                banner_info: String::new(),
                onboard_facility_name: String::new(),
                onboard_username: String::new(),
                onboard_display_name: String::new(),
                onboard_password: String::new(),
                login_username: String::new(),
                login_password: String::new(),
                residents: Vec::new(),
                recipes: Vec::new(),
                packets: Vec::new(),
                selected_packet_id: None,
                packet_detail: None,
                staff_list: Vec::new(),
                audit_entries: Vec::new(),
                new_res_code: String::new(),
                new_res_name: String::new(),
                new_res_unit: String::new(),
                new_res_room: String::new(),
                new_res_npo: false,
                new_res_diet: String::new(),
                new_res_texture: String::new(),
                new_res_liquid: String::new(),
                new_res_allergies: String::new(),
                new_res_fluid_ml: String::new(),
                selected_resident_id: None,
                edit_res_npo: false,
                edit_res_diet: "Regular".into(),
                edit_res_texture: "Regular".into(),
                edit_res_liquid: "Thin".into(),
                edit_res_allergies: String::new(),
                edit_res_fluid_ml: String::new(),
                edit_res_reason: String::new(),
                new_rcp_version: String::new(),
                new_rcp_name: String::new(),
                new_rcp_portion: "standard".into(),
                new_rcp_texture: "regular".into(),
                new_rcp_food_level: "7".into(),
                new_rcp_liquid_level: String::new(),
                new_rcp_allergens: String::new(),
                new_rcp_diets: "Regular".into(),
                new_rcp_cost_cents: String::new(),
                packet_date: "2026-12-13".into(),
                packet_meal: "Lunch".into(),
                packet_recipe_ids: Vec::new(),
                preview_ticket_html: String::new(),
                print_status: String::new(),
                selected_ticket_id: None,
                return_portions: Vec::new(),
                return_notes: String::new(),
                return_ambiguous: false,
                review_disposition: "verified".into(),
                review_portions: Vec::new(),
                new_staff_username: String::new(),
                new_staff_display: String::new(),
                new_staff_role: "dietitian".into(),
                new_staff_unit: String::new(),
                new_staff_password: String::new(),
            }
        }

        fn clear_session(&mut self) {
            if let Some(client) = &mut self.client {
                client.set_token(None);
            }
            *self = Self {
                managed_host: self.managed_host.take(),
                client: self.client.take(),
                setup: self.setup.take(),
                ..Self::empty()
            };
        }

        fn clear_rejected_session(&mut self) -> bool {
            if self
                .client
                .as_ref()
                .is_some_and(ApiClient::session_rejected)
            {
                self.clear_session();
                self.banner_error = "Session ended. Sign in again.".into();
                return true;
            }
            false
        }

        fn start_session(&mut self, user: StaffUser) {
            self.tab = if user.role == "admin" && user.unit_scope == "*" {
                WorkspaceTab::StaffAndAudit
            } else {
                WorkspaceTab::Residents
            };
            self.current_user = Some(user);
        }

        fn can_edit_residents(&self) -> bool {
            matches!(
                self.current_user.as_ref().map(|user| user.role.as_str()),
                Some("dietitian" | "nurse")
            )
        }

        fn reconnect_host(&mut self) {
            self.banner_error.clear();
            match ManagedHost::start_default() {
                Ok(host) => match ApiClient::new(host.base_url()) {
                    Ok(client) => match client.setup_status() {
                        Ok(status) => {
                            if let Some(name) = &status.facility_name {
                                self.onboard_facility_name = name.clone();
                            }
                            self.setup = Some(status);
                            self.client = Some(client);
                            self.managed_host = Some(host);
                        }
                        Err(err) => {
                            self.banner_error = err;
                        }
                    },
                    Err(err) => {
                        self.banner_error = err;
                    }
                },
                Err(err) => {
                    self.banner_error = err;
                }
            }
        }

        fn replace_residents(&mut self, residents: Vec<ResidentDto>) {
            self.residents = residents;
            if self
                .selected_resident_id
                .as_ref()
                .is_some_and(|id| !self.residents.iter().any(|r| &r.id == id))
            {
                self.clear_order_editor();
            }
        }

        fn clear_order_editor(&mut self) {
            self.selected_resident_id = None;
            self.edit_res_npo = false;
            self.edit_res_diet.clear();
            self.edit_res_texture.clear();
            self.edit_res_liquid.clear();
            self.edit_res_allergies.clear();
            self.edit_res_fluid_ml.clear();
            self.edit_res_reason.clear();
        }

        fn refresh_workspace(&mut self) {
            let Some(client) = self.client.clone() else {
                return;
            };
            match client.list_residents() {
                Ok(rows) => self.replace_residents(rows),
                Err(err) => self.banner_error = err,
            }
            match client.list_recipes() {
                Ok(rows) => self.recipes = rows,
                Err(err) => self.banner_error = err,
            }
            match client.list_packets() {
                Ok(rows) => {
                    self.packets = rows;
                    if self
                        .selected_packet_id
                        .as_ref()
                        .is_some_and(|id| !self.packets.iter().any(|p| &p.id == id))
                    {
                        self.clear_packet();
                        self.selected_packet_id = None;
                    }
                    if self.selected_packet_id.is_none()
                        && let Some(first) = self.packets.first()
                    {
                        self.selected_packet_id = Some(first.id.clone());
                    }
                }
                Err(err) => self.banner_error = err,
            }
            if let Some(pid) = self.selected_packet_id.clone() {
                self.load_packet_detail(&pid);
            }
            if let Some(user) = &self.current_user {
                if user.role == "admin"
                    && user.unit_scope == "*"
                    && let Ok(staff) = client.list_staff()
                {
                    self.staff_list = staff;
                }
                if user.unit_scope == "*"
                    && matches!(
                        user.role.as_str(),
                        "admin" | "dietitian" | "kitchen_manager"
                    )
                    && let Ok(audit) = client.list_audit()
                {
                    self.audit_entries = audit;
                }
            }
        }

        fn clear_packet(&mut self) {
            self.packet_detail = None;
            self.selected_ticket_id = None;
            self.preview_ticket_html.clear();
            self.return_notes.clear();
            self.return_portions.clear();
            self.review_portions.clear();
            self.return_ambiguous = false;
        }

        fn load_packet_detail(&mut self, packet_id: &str) {
            if self
                .packet_detail
                .as_ref()
                .is_some_and(|d| d.packet.id != packet_id)
            {
                self.clear_packet();
            }
            let Some(client) = &self.client else {
                return;
            };
            match client.get_packet_detail(packet_id) {
                Ok(detail) => {
                    if self
                        .selected_ticket_id
                        .as_ref()
                        .is_none_or(|tid| !detail.tickets.iter().any(|t| &t.ticket_id == tid))
                    {
                        self.selected_ticket_id =
                            detail.tickets.first().map(|t| t.ticket_id.clone());
                    }
                    self.packet_detail = Some(detail);
                }
                Err(err) => {
                    self.clear_packet();
                    self.selected_packet_id = None;
                    self.banner_error = err;
                }
            }
        }

        fn render_header(&mut self, ui: &mut egui::Ui) {
            ui.horizontal_wrapped(|ui| {
                ui.heading("ShorelineOps");
                if let Some(setup) = &self.setup
                    && let Some(name) = &setup.facility_name
                {
                    ui.label(format!("Facility: {name}"));
                }
                if let Some(host) = &self.managed_host {
                    ui.label(format!("Host: {}", host.base_url()));
                }
                if let Some(user) = self.current_user.clone() {
                    ui.label(format!("Signed in: {} ({})", user.display_name, user.role));
                    if ui.button("Refresh").clicked() {
                        self.banner_error.clear();
                        self.banner_info.clear();
                        self.refresh_workspace();
                    }
                    if ui.button("Sign out").clicked() {
                        let logout = self.client.as_ref().map(ApiClient::logout);
                        self.clear_session();
                        if let Some(Err(_)) = logout {
                            self.banner_error =
                                "Signed out locally. The host did not confirm session revocation."
                                    .into();
                        } else {
                            self.banner_info = "Signed out.".into();
                        }
                    }
                }
            });
            if !self.banner_error.is_empty() {
                ui.colored_label(
                    egui::Color32::RED,
                    format!("Hold / Error: {}", self.banner_error),
                );
            }
            if !self.banner_info.is_empty() {
                ui.label(&self.banner_info);
            }
            ui.separator();
        }

        fn render_onboarding(&mut self, ui: &mut egui::Ui, setup: &SetupStatus) {
            ui.heading("Facility setup");
            ui.label("Create the local facility identity and initial administrator account. Passwords require at least 12 characters.");
            ui.add_space(6.0);
            egui::Grid::new("onboarding_grid")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Facility name:");
                    if setup.facility_initialized {
                        ui.label(setup.facility_name.as_deref().unwrap_or("Initialized"));
                    } else {
                        ui.text_edit_singleline(&mut self.onboard_facility_name);
                    }
                    ui.end_row();

                    ui.label("Administrator username:");
                    ui.text_edit_singleline(&mut self.onboard_username);
                    ui.end_row();

                    ui.label("Administrator display name:");
                    ui.text_edit_singleline(&mut self.onboard_display_name);
                    ui.end_row();

                    ui.label("Password (12+ chars):");
                    ui.add(egui::TextEdit::singleline(&mut self.onboard_password).password(true));
                    ui.end_row();
                });
            ui.add_space(6.0);
            if ui.button("Initialize facility and administrator").clicked() {
                self.banner_error.clear();
                self.banner_info.clear();
                if let Some(client) = &self.client {
                    match client.initialize_facility(
                        &self.onboard_facility_name,
                        &self.onboard_username,
                        &self.onboard_display_name,
                        &self.onboard_password,
                    ) {
                        Ok(_) => {
                            self.onboard_password.clear();
                            self.login_username = self.onboard_username.clone();
                            self.setup = client.setup_status().ok();
                            self.banner_info =
                                "Facility initialized. Sign in with your administrator credentials."
                                    .into();
                        }
                        Err(err) => self.banner_error = err,
                    }
                }
            }
        }

        fn render_login(&mut self, ui: &mut egui::Ui) {
            ui.heading("Staff sign in");
            ui.label("Sign in with your facility staff account.");
            ui.add_space(6.0);
            egui::Grid::new("login_grid").num_columns(2).show(ui, |ui| {
                ui.label("Username:");
                ui.text_edit_singleline(&mut self.login_username);
                ui.end_row();
                ui.label("Password:");
                ui.add(egui::TextEdit::singleline(&mut self.login_password).password(true));
                ui.end_row();
            });
            ui.add_space(6.0);
            if ui.button("Sign in").clicked() {
                self.banner_error.clear();
                self.banner_info.clear();
                let res = self
                    .client
                    .as_ref()
                    .ok_or_else(|| "Host not connected.".to_owned())
                    .and_then(|c| c.login(&self.login_username, &self.login_password));
                match res {
                    Ok(auth) => {
                        self.login_password.clear();
                        if let Some(client) = &mut self.client {
                            client.set_token(Some(auth.token));
                        }
                        self.start_session(auth.user);
                        self.refresh_workspace();
                    }
                    Err(err) => self.banner_error = err,
                }
            }
        }

        fn render_workspace(&mut self, ui: &mut egui::Ui) {
            ui.horizontal_wrapped(|ui| {
                for (tab, label) in WorkspaceTab::ALL {
                    if ui.selectable_label(self.tab == tab, label).clicked() {
                        self.tab = tab;
                    }
                }
            });
            ui.separator();

            match self.tab {
                WorkspaceTab::Residents => self.render_residents_tab(ui),
                WorkspaceTab::Recipes => self.render_recipes_tab(ui),
                WorkspaceTab::PrintTickets => self.render_print_tab(ui),
                WorkspaceTab::EnterReturns => self.render_returns_tab(ui),
                WorkspaceTab::ReviewSelections => self.render_reviews_tab(ui),
                WorkspaceTab::KitchenCounts => self.render_counts_tab(ui),
                WorkspaceTab::StaffAndAudit => self.render_staff_audit_tab(ui),
            }
        }

        fn render_residents_tab(&mut self, ui: &mut egui::Ui) {
            ui.heading("Residents & diet orders");
            let can_edit = self.can_edit_residents();
            if !can_edit {
                ui.label("Only a dietitian or nurse can enter resident orders. Sign out to switch accounts.");
            }
            for resident in &self.residents {
                ui.horizontal_wrapped(|ui| {
                    let selected =
                        self.selected_resident_id.as_deref() == Some(resident.id.as_str());
                    if ui
                        .add_enabled(
                            can_edit,
                            egui::Button::selectable(
                                selected,
                                format!(
                                    "{} · Rm {} · {} · {} · {} (v{})",
                                    resident.full_name,
                                    resident.room,
                                    if resident.is_npo {
                                        "NPO"
                                    } else {
                                        &resident.diet_type
                                    },
                                    resident.food_texture,
                                    resident.liquid_consistency,
                                    resident.diet_order_version
                                ),
                            ),
                        )
                        .clicked()
                    {
                        self.edit_res_reason.clear();
                        self.selected_resident_id = Some(resident.id.clone());
                        self.edit_res_npo = resident.is_npo;
                        self.edit_res_diet = resident.diet_type.clone();
                        self.edit_res_texture = resident.food_texture.clone();
                        self.edit_res_liquid = resident.liquid_consistency.clone();
                        self.edit_res_allergies = resident.allergies.join(", ");
                        self.edit_res_fluid_ml = resident
                            .fluid_restriction_ml
                            .map(|v| v.to_string())
                            .unwrap_or_default();
                    }
                    if !resident.allergies.is_empty() {
                        ui.label(format!("Allergies: {}", resident.allergies.join(", ")));
                    }
                });
            }

            if !can_edit {
                return;
            }
            if let Some(res_id) = self.selected_resident_id.clone() {
                ui.separator();
                ui.strong("Update selected resident diet order (clinical roles only)");
                egui::Grid::new("edit_diet_grid")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label("NPO (No oral service):");
                        ui.checkbox(&mut self.edit_res_npo, "NPO");
                        ui.end_row();
                        ui.label("Diet type:");
                        ui.text_edit_singleline(&mut self.edit_res_diet);
                        ui.end_row();
                        ui.label("Food texture:");
                        ui.text_edit_singleline(&mut self.edit_res_texture);
                        ui.end_row();
                        ui.label("Liquid consistency:");
                        ui.text_edit_singleline(&mut self.edit_res_liquid);
                        ui.end_row();
                        ui.label("Allergies (comma-separated):");
                        ui.text_edit_singleline(&mut self.edit_res_allergies);
                        ui.end_row();
                        ui.label("Fluid restriction (mL):");
                        ui.text_edit_singleline(&mut self.edit_res_fluid_ml);
                        ui.end_row();
                        ui.label("Change reason:");
                        ui.text_edit_singleline(&mut self.edit_res_reason);
                        ui.end_row();
                    });
                if ui.button("Save diet order revision").clicked() {
                    self.banner_error.clear();
                    self.banner_info.clear();
                    let Ok(fluid) = parse_fluid_limit(&self.edit_res_fluid_ml) else {
                        self.banner_error = INVALID_FLUID.into();
                        return;
                    };
                    let allergies = split_csv(&self.edit_res_allergies);
                    if let Some(client) = &self.client {
                        match client.update_diet_order(
                            &res_id,
                            self.edit_res_npo,
                            &self.edit_res_diet,
                            &self.edit_res_texture,
                            &self.edit_res_liquid,
                            allergies,
                            fluid,
                            &self.edit_res_reason,
                        ) {
                            Ok(saved) => {
                                self.clear_order_editor();
                                self.banner_info = format!(
                                    "Diet order revision {} saved.",
                                    saved.diet_order_version
                                );
                                self.refresh_workspace();
                            }
                            Err(err) => self.banner_error = err,
                        }
                    }
                }
            }

            ui.separator();
            ui.strong("Add resident (clinical roles only)");
            ui.label(
                "Enter the current authorized order. Saving does not approve meal selections.",
            );
            egui::Grid::new("new_resident_grid")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Resident code:");
                    ui.text_edit_singleline(&mut self.new_res_code);
                    ui.end_row();
                    ui.label("Full name:");
                    ui.text_edit_singleline(&mut self.new_res_name);
                    ui.end_row();
                    ui.label("Unit:");
                    ui.text_edit_singleline(&mut self.new_res_unit);
                    ui.end_row();
                    ui.label("Room:");
                    ui.text_edit_singleline(&mut self.new_res_room);
                    ui.end_row();
                    ui.label("NPO:");
                    ui.checkbox(&mut self.new_res_npo, "NPO");
                    ui.end_row();
                    ui.label("Diet type:");
                    ui.text_edit_singleline(&mut self.new_res_diet);
                    ui.end_row();
                    ui.label("Food texture:");
                    ui.text_edit_singleline(&mut self.new_res_texture);
                    ui.end_row();
                    ui.label("Liquid consistency:");
                    ui.text_edit_singleline(&mut self.new_res_liquid);
                    ui.end_row();
                    ui.label("Allergies (comma-separated):");
                    ui.text_edit_singleline(&mut self.new_res_allergies);
                    ui.end_row();
                    ui.label("Fluid restriction (mL):");
                    ui.text_edit_singleline(&mut self.new_res_fluid_ml);
                    ui.end_row();
                });
            if ui.button("Add resident").clicked() {
                self.banner_error.clear();
                self.banner_info.clear();
                let Ok(fluid) = parse_fluid_limit(&self.new_res_fluid_ml) else {
                    self.banner_error = INVALID_FLUID.into();
                    return;
                };
                let allergies = split_csv(&self.new_res_allergies);
                if let Some(client) = &self.client {
                    match client.create_resident(
                        &self.new_res_code,
                        &self.new_res_name,
                        &self.new_res_unit,
                        &self.new_res_room,
                        self.new_res_npo,
                        &self.new_res_diet,
                        &self.new_res_texture,
                        &self.new_res_liquid,
                        allergies,
                        fluid,
                    ) {
                        Ok(saved) => {
                            self.clear_new_resident();
                            self.banner_info = format!(
                                "Resident added. Diet order revision {} saved. Meal selections require dietitian review.",
                                saved.diet_order_version
                            );
                            self.refresh_workspace();
                        }
                        Err(err) => self.banner_error = err,
                    }
                }
            }
        }

        fn clear_new_resident(&mut self) {
            self.new_res_code.clear();
            self.new_res_name.clear();
            self.new_res_unit.clear();
            self.new_res_room.clear();
            self.new_res_npo = false;
            self.new_res_diet.clear();
            self.new_res_texture.clear();
            self.new_res_liquid.clear();
            self.new_res_allergies.clear();
            self.new_res_fluid_ml.clear();
        }

        fn render_recipes_tab(&mut self, ui: &mut egui::Ui) {
            ui.heading("Recipes & clinical verification");
            let mut verify_id: Option<String> = None;
            for rcp in &self.recipes {
                ui.horizontal_wrapped(|ui| {
                    let status = if rcp.clinical_verified {
                        "Verified"
                    } else {
                        "Unverified"
                    };
                    let cost_text = rcp
                        .cost_cents
                        .map(|c| format!("${:.2}", c as f64 / 100.0))
                        .unwrap_or_else(|| "Cost missing".into());
                    ui.label(format!(
                        "{} ({}) · {} / {} · {} · {}",
                        rcp.name,
                        rcp.recipe_version,
                        rcp.portion_code,
                        rcp.texture_code,
                        status,
                        cost_text
                    ));
                    if !rcp.clinical_verified && ui.button("Verify clinical (RD)").clicked() {
                        verify_id = Some(rcp.id.clone());
                    }
                });
            }
            if let Some(id) = verify_id {
                self.banner_error.clear();
                if let Some(client) = &self.client {
                    match client.verify_recipe_clinical(&id) {
                        Ok(_) => {
                            self.banner_info = "Recipe clinically verified.".into();
                            self.refresh_workspace();
                        }
                        Err(err) => self.banner_error = err,
                    }
                }
            }

            ui.separator();
            ui.strong("Add recipe");
            egui::Grid::new("new_recipe_grid")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Recipe version key:");
                    ui.text_edit_singleline(&mut self.new_rcp_version);
                    ui.end_row();
                    ui.label("Name:");
                    ui.text_edit_singleline(&mut self.new_rcp_name);
                    ui.end_row();
                    ui.label("Portion code:");
                    ui.text_edit_singleline(&mut self.new_rcp_portion);
                    ui.end_row();
                    ui.label("Texture code:");
                    ui.text_edit_singleline(&mut self.new_rcp_texture);
                    ui.end_row();
                    ui.label("IDDSI food level (4-7):");
                    ui.text_edit_singleline(&mut self.new_rcp_food_level);
                    ui.end_row();
                    ui.label("IDDSI liquid level (0-4):");
                    ui.text_edit_singleline(&mut self.new_rcp_liquid_level);
                    ui.end_row();
                    ui.label("Allergens (comma-separated):");
                    ui.text_edit_singleline(&mut self.new_rcp_allergens);
                    ui.end_row();
                    ui.label("Approved diets (comma-separated):");
                    ui.text_edit_singleline(&mut self.new_rcp_diets);
                    ui.end_row();
                    ui.label("Portion cost (cents, optional):");
                    ui.text_edit_singleline(&mut self.new_rcp_cost_cents);
                    ui.end_row();
                });
            if ui.button("Add recipe").clicked() {
                self.banner_error.clear();
                let food_lvl = self.new_rcp_food_level.trim().parse::<u8>().ok();
                let liquid_lvl = self.new_rcp_liquid_level.trim().parse::<u8>().ok();
                let cost = self.new_rcp_cost_cents.trim().parse::<u64>().ok();
                if let Some(client) = &self.client {
                    match client.create_recipe(
                        &self.new_rcp_version,
                        &self.new_rcp_name,
                        &self.new_rcp_portion,
                        &self.new_rcp_texture,
                        food_lvl,
                        liquid_lvl,
                        split_csv(&self.new_rcp_allergens),
                        split_csv(&self.new_rcp_diets),
                        cost,
                    ) {
                        Ok(_) => {
                            self.new_rcp_version.clear();
                            self.new_rcp_name.clear();
                            self.banner_info = "Recipe saved.".into();
                            self.refresh_workspace();
                        }
                        Err(err) => self.banner_error = err,
                    }
                }
            }
        }

        fn render_print_tab(&mut self, ui: &mut egui::Ui) {
            ui.heading("Print tickets");
            egui::Grid::new("packet_create_grid")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Service date (YYYY-MM-DD):");
                    ui.text_edit_singleline(&mut self.packet_date);
                    ui.end_row();
                    ui.label("Meal:");
                    ui.horizontal_wrapped(|ui| {
                        for meal in ["Breakfast", "Lunch", "Dinner"] {
                            ui.radio_value(&mut self.packet_meal, meal.to_owned(), meal);
                        }
                    });
                    ui.end_row();
                });
            ui.label("Select recipes for ticket choices:");
            for rcp in &self.recipes {
                let mut checked = self.packet_recipe_ids.contains(&rcp.id);
                if ui
                    .checkbox(
                        &mut checked,
                        format!("{} ({}, {})", rcp.name, rcp.portion_code, rcp.texture_code),
                    )
                    .changed()
                {
                    if checked {
                        self.packet_recipe_ids.push(rcp.id.clone());
                    } else {
                        self.packet_recipe_ids.retain(|id| id != &rcp.id);
                    }
                }
            }
            if ui.button("Create meal packet").clicked() {
                self.banner_error.clear();
                if let Some(client) = &self.client {
                    match client.create_packet(
                        &self.packet_date,
                        &self.packet_meal,
                        self.packet_recipe_ids.clone(),
                    ) {
                        Ok(pkt) => {
                            self.selected_packet_id = Some(pkt.id.clone());
                            self.banner_info = format!("Packet {} created.", pkt.id);
                            self.refresh_workspace();
                        }
                        Err(err) => self.banner_error = err,
                    }
                }
            }

            ui.separator();
            self.render_packet_selector(ui);
            let mut render_ticket_id: Option<String> = None;
            if let Some(detail) = &self.packet_detail {
                for ticket in &detail.tickets {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "Ticket {} · Rm {} · {} (v{})",
                            ticket.ticket_id,
                            ticket.room,
                            ticket.resident_name,
                            ticket.printed_diet_order_version
                        ));
                        if ui.button("Render printable HTML").clicked() {
                            render_ticket_id = Some(ticket.ticket_id.clone());
                        }
                    });
                }
            }
            if let Some(tid) = render_ticket_id
                && let (Some(client), Some(pid)) = (&self.client, &self.selected_packet_id)
            {
                match client.get_ticket_html(pid, &tid) {
                    Ok(resp) => {
                        let path = export_ticket_html(&tid, &resp.html);
                        self.preview_ticket_html = resp.html;
                        self.banner_info = match path {
                            Ok(saved) => format!("Ticket HTML saved to {}", saved.display()),
                            Err(err) => format!("Rendered HTML (file save failed: {err})"),
                        };
                    }
                    Err(err) => {
                        self.clear_packet();
                        self.banner_error = err;
                    }
                }
            }
            if !self.preview_ticket_html.is_empty() {
                ui.label("Last rendered ticket HTML (preview):");
                ui.add(
                    egui::TextEdit::multiline(&mut self.preview_ticket_html)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY),
                );
            }

            #[cfg(any(target_os = "windows", target_os = "linux"))]
            {
                ui.separator();
                if ui.button("Print platform test page").clicked() {
                    self.print_status = print::submit().unwrap_or_else(|message| message);
                }
                if !self.print_status.is_empty() {
                    ui.label(&self.print_status);
                }
            }
        }

        fn render_returns_tab(&mut self, ui: &mut egui::Ui) {
            ui.heading("Enter returns");
            self.render_packet_selector(ui);
            let Some(detail) = self.packet_detail.clone() else {
                ui.label("Select or create a meal packet first.");
                return;
            };
            self.render_ticket_selector(ui, &detail);
            let Some(ticket) = detail
                .tickets
                .iter()
                .find(|t| self.selected_ticket_id.as_deref() == Some(t.ticket_id.as_str()))
            else {
                return;
            };

            ui.label(format!(
                "Ticket {} · {} (Rm {}) · {}",
                ticket.ticket_id, ticket.resident_name, ticket.room, ticket.diet_type
            ));
            for choice in &ticket.choices {
                let mut marked = self.return_portions.contains(&choice.portion_key);
                if ui.checkbox(&mut marked, &choice.label).changed() {
                    if marked {
                        self.return_portions.push(choice.portion_key.clone());
                    } else {
                        self.return_portions.retain(|p| p != &choice.portion_key);
                    }
                }
            }
            ui.checkbox(&mut self.return_ambiguous, "Flag as ambiguous / illegible");
            ui.horizontal(|ui| {
                ui.label("Notes:");
                ui.text_edit_singleline(&mut self.return_notes);
            });
            if ui.button("Save paper return").clicked() {
                self.banner_error.clear();
                if let Some(client) = &self.client {
                    match client.record_return(
                        &detail.packet.id,
                        &ticket.ticket_id,
                        self.return_portions.clone(),
                        &self.return_notes,
                        self.return_ambiguous,
                    ) {
                        Ok(_) => {
                            self.banner_info = format!("Return saved for {}.", ticket.ticket_id);
                            self.load_packet_detail(&detail.packet.id);
                        }
                        Err(err) => self.banner_error = err,
                    }
                }
            }
        }

        fn render_reviews_tab(&mut self, ui: &mut egui::Ui) {
            ui.heading("Review selections (Dietitian)");
            self.render_packet_selector(ui);
            let Some(detail) = self.packet_detail.clone() else {
                ui.label("Select or create a meal packet first.");
                return;
            };
            self.render_ticket_selector(ui, &detail);
            let Some(ticket) = detail
                .tickets
                .iter()
                .find(|t| self.selected_ticket_id.as_deref() == Some(t.ticket_id.as_str()))
            else {
                return;
            };

            ui.label(format!(
                "Active order: {} · {} · {} · NPO={} · v{} (printed v{})",
                ticket.diet_type,
                ticket.food_texture,
                ticket.liquid_consistency,
                ticket.is_npo,
                ticket.live_diet_order_version,
                ticket.printed_diet_order_version
            ));
            if ticket.stale {
                ui.colored_label(
                    egui::Color32::RED,
                    "STALE TICKET: Diet order changed since print. Reprint before verifying.",
                );
            }
            if let Some(ret) = &ticket.ticket_return {
                ui.label(format!(
                    "Recorded paper return by {}: {} choice(s), ambiguous={}, notes='{}'",
                    ret.entered_by,
                    ret.marked_portions.len(),
                    ret.ambiguous,
                    ret.notes
                ));
            }
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.review_disposition, "verified".into(), "Verified");
                ui.radio_value(
                    &mut self.review_disposition,
                    "excluded_npo".into(),
                    "Exclude (NPO)",
                );
                ui.radio_value(
                    &mut self.review_disposition,
                    "excluded_no_meal".into(),
                    "Exclude (No meal required)",
                );
            });
            if self.review_disposition == "verified" {
                for choice in &ticket.choices {
                    let mut selected = self.review_portions.contains(&choice.portion_key);
                    if ui.checkbox(&mut selected, &choice.label).changed() {
                        if selected {
                            self.review_portions.push(choice.portion_key.clone());
                        } else {
                            self.review_portions.retain(|p| p != &choice.portion_key);
                        }
                    }
                }
            }
            if ui.button("Submit dietitian review").clicked() {
                self.banner_error.clear();
                let portions = if self.review_disposition == "verified" {
                    self.review_portions.clone()
                } else {
                    Vec::new()
                };
                if let Some(client) = &self.client {
                    match client.submit_review(
                        &detail.packet.id,
                        &ticket.ticket_id,
                        ticket.printed_diet_order_version,
                        &self.review_disposition,
                        portions,
                    ) {
                        Ok(rev) => {
                            self.banner_info = format!(
                                "Review saved ({}): {}",
                                rev.safety_verdict, rev.safety_message
                            );
                            self.load_packet_detail(&detail.packet.id);
                        }
                        Err(err) => self.banner_error = err,
                    }
                }
            }
        }

        fn render_counts_tab(&mut self, ui: &mut egui::Ui) {
            ui.heading("Kitchen counts & food cost");
            self.render_packet_selector(ui);
            let Some(detail) = self.packet_detail.clone() else {
                ui.label("Select or create a meal packet first.");
                return;
            };
            if ui.button("Release kitchen counts").clicked() {
                self.banner_error.clear();
                if let Some(client) = &self.client {
                    match client.release_tally(&detail.packet.id) {
                        Ok(_) => {
                            self.banner_info = "Kitchen counts reconciled and released.".into();
                            self.load_packet_detail(&detail.packet.id);
                        }
                        Err(err) => self.banner_error = err,
                    }
                }
            }
            if let Some(tally) = &detail.latest_tally {
                ui.separator();
                ui.label(format!(
                    "Verified meals: {} · Excluded tickets: {}",
                    tally.verified_meals, tally.excluded_tickets
                ));
                for entry in &tally.portions {
                    ui.label(format!(
                        "{} ({}, {}): {}",
                        entry.portion_key.recipe_version,
                        entry.portion_key.portion_code,
                        entry.portion_key.texture_code,
                        entry.count
                    ));
                }
                let avg = tally
                    .cost
                    .cost_per_verified_meal_cents
                    .map(|c| format!("${:.2}", c as f64 / 100.0))
                    .unwrap_or_else(|| "Unavailable (missing portion costs)".into());
                ui.label(format!(
                    "Known cost: ${:.2} · Missing cost portions: {} · Cost per verified meal: {}",
                    tally.cost.known_cents as f64 / 100.0,
                    tally.cost.missing_portions,
                    avg
                ));
            }
        }

        fn render_staff_audit_tab(&mut self, ui: &mut egui::Ui) {
            ui.heading("Staff & audit trail");
            if self
                .current_user
                .as_ref()
                .is_some_and(|u| u.role == "admin" && u.unit_scope == "*")
            {
                ui.label("For resident entry, set up an authorized dietitian or nurse. Sign out, then have them sign in and open Residents. Only a dietitian can verify recipes and review meal selections.");
                ui.strong("Create staff account");
                egui::Grid::new("staff_create_grid")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label("Username:");
                        ui.text_edit_singleline(&mut self.new_staff_username);
                        ui.end_row();
                        ui.label("Display name:");
                        ui.text_edit_singleline(&mut self.new_staff_display);
                        ui.end_row();
                        ui.label("Role:");
                        ui.horizontal_wrapped(|ui| {
                            for role in ["dietitian", "kitchen_manager", "cook", "nurse", "admin"] {
                                ui.radio_value(&mut self.new_staff_role, role.into(), role);
                            }
                        });
                        ui.end_row();
                        ui.label("Wing (enter * for all wings):");
                        ui.text_edit_singleline(&mut self.new_staff_unit);
                        ui.end_row();
                        ui.label("Password (12+ chars):");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_staff_password).password(true),
                        );
                        ui.end_row();
                    });
                if ui.button("Create staff account").clicked() {
                    self.banner_error.clear();
                    if let Some(client) = &self.client {
                        match client.create_staff(
                            &self.new_staff_username,
                            &self.new_staff_display,
                            &self.new_staff_role,
                            &self.new_staff_unit,
                            &self.new_staff_password,
                        ) {
                            Ok(_) => {
                                self.new_staff_username.clear();
                                self.new_staff_display.clear();
                                self.new_staff_password.clear();
                                self.new_staff_unit.clear();
                                self.banner_info = "Staff account created.".into();
                                self.refresh_workspace();
                            }
                            Err(err) => self.banner_error = err,
                        }
                    }
                }
                ui.separator();
                for s in &self.staff_list {
                    ui.label(format!(
                        "{} ({}) · role={} · unit={}",
                        s.display_name,
                        s.username,
                        s.role,
                        if !s.active {
                            "Inactive"
                        } else if s.scope_review_required {
                            "Blocked pending scope review"
                        } else {
                            &s.unit_scope
                        }
                    ));
                }
            }
            ui.separator();
            ui.strong("Recent audit entries");
            for entry in self.audit_entries.iter().take(25) {
                ui.label(format!(
                    "#{} [{}] {} ({}) -> {} {} ({})",
                    entry.id,
                    entry.created_at,
                    entry.actor_username,
                    entry.actor_role,
                    entry.action,
                    entry.target_id,
                    entry.outcome
                ));
            }
        }

        fn render_packet_selector(&mut self, ui: &mut egui::Ui) {
            let mut next_packet: Option<String> = None;
            ui.horizontal_wrapped(|ui| {
                ui.label("Packets:");
                for pkt in &self.packets {
                    let selected = self.selected_packet_id.as_deref() == Some(pkt.id.as_str());
                    if ui
                        .selectable_label(
                            selected,
                            format!(
                                "{} {} {} ({})",
                                pkt.service_date, pkt.meal, pkt.id, pkt.status
                            ),
                        )
                        .clicked()
                    {
                        next_packet = Some(pkt.id.clone());
                    }
                }
            });
            if let Some(pid) = next_packet {
                self.selected_packet_id = Some(pid.clone());
                self.load_packet_detail(&pid);
            }
        }

        fn render_ticket_selector(&mut self, ui: &mut egui::Ui, detail: &PacketDetail) {
            ui.horizontal_wrapped(|ui| {
                ui.label("Tickets:");
                for ticket in &detail.tickets {
                    let selected =
                        self.selected_ticket_id.as_deref() == Some(ticket.ticket_id.as_str());
                    let review_label = ticket
                        .ticket_review
                        .as_ref()
                        .map(|r| r.disposition.as_str())
                        .unwrap_or("unreviewed");
                    if ui
                        .selectable_label(
                            selected,
                            format!(
                                "{} · {} [{}]",
                                ticket.ticket_id, ticket.resident_name, review_label
                            ),
                        )
                        .clicked()
                    {
                        self.selected_ticket_id = Some(ticket.ticket_id.clone());
                        self.return_portions = ticket
                            .ticket_return
                            .as_ref()
                            .map(|r| r.marked_portions.clone())
                            .unwrap_or_default();
                        self.return_notes = ticket
                            .ticket_return
                            .as_ref()
                            .map(|r| r.notes.clone())
                            .unwrap_or_default();
                        self.return_ambiguous =
                            ticket.ticket_return.as_ref().is_some_and(|r| r.ambiguous);
                        self.review_portions = self.return_portions.clone();
                    }
                }
            });
            ui.separator();
        }
    }

    impl eframe::App for DesktopApp {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 48.0;
                self.render_header(ui);
                self.clear_rejected_session();
                if self.client.is_none() {
                    ui.heading("Facility host unavailable");
                    ui.label("Could not connect to the local facility host service.");
                    if ui.button("Retry connection").clicked() {
                        self.reconnect_host();
                    }
                    return;
                }
                let Some(setup) = self.setup.clone() else {
                    return;
                };
                if !setup.facility_initialized || !setup.has_admin {
                    self.render_onboarding(ui, &setup);
                } else if self.current_user.is_none() {
                    self.render_login(ui);
                } else {
                    self.render_workspace(ui);
                }
                if self.clear_rejected_session() {
                    ui.ctx().request_repaint();
                }
            });
        }
    }

    const INVALID_FLUID: &str =
        "Enter a positive whole number of mL, or leave blank for no restriction.";

    fn parse_fluid_limit(raw: &str) -> Result<Option<u32>, std::num::ParseIntError> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(None);
        }
        raw.parse::<std::num::NonZeroU32>().map(|ml| Some(ml.get()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn staff(role: &str) -> StaffUser {
            StaffUser {
                id: "test".into(),
                username: "test".into(),
                display_name: "Test staff".into(),
                role: role.into(),
                unit_scope: "*".into(),
            }
        }

        #[test]
        fn first_admin_manages_staff_and_only_clinical_roles_get_order_forms() {
            let mut app = DesktopApp::empty();
            assert!(!app.can_edit_residents());
            app.start_session(staff("admin"));
            assert!(app.tab == WorkspaceTab::StaffAndAudit);
            assert!(!app.can_edit_residents());
            for role in ["cook", "kitchen_manager", "unknown"] {
                app.start_session(staff(role));
                assert!(!app.can_edit_residents());
            }
            for role in ["dietitian", "nurse"] {
                app.start_session(staff(role));
                assert!(app.tab == WorkspaceTab::Residents);
                assert!(app.can_edit_residents());
            }
        }

        #[test]
        fn workspace_renders_the_correct_first_action_for_each_role() {
            let mut app = DesktopApp::empty();
            let ctx = egui::Context::default();
            let mut screen = |role: &str, tab: Option<WorkspaceTab>| {
                app.start_session(staff(role));
                if let Some(tab) = tab {
                    app.tab = tab;
                }
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    app.render_workspace(ui);
                });
                output
                    .shapes
                    .into_iter()
                    .filter_map(|s| match s.shape {
                        egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            assert!(screen("admin", None).contains("Create staff account"));
            assert!(!screen("admin", Some(WorkspaceTab::Residents)).contains("Add resident"));
            assert!(!screen("cook", None).contains("Add resident"));
            assert!(screen("nurse", None).contains("Add resident"));
            assert!(screen("dietitian", None).contains("Add resident"));
        }

        #[test]
        fn refresh_drops_a_draft_when_the_resident_leaves_scope() {
            let mut app = DesktopApp::empty();
            app.start_session(staff("nurse"));
            app.selected_resident_id = Some("test".into());
            app.edit_res_reason = "draft".into();
            app.edit_res_allergies = "Milk".into();
            app.edit_res_npo = true;
            app.replace_residents(Vec::new());
            assert!(app.selected_resident_id.is_none());
            assert!(app.edit_res_reason.is_empty() && app.edit_res_allergies.is_empty());
            assert!(!app.edit_res_npo);
        }

        #[test]
        fn rejected_session_clears_cached_work_on_the_next_host_response() {
            use std::io::{Read, Write};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let mut client =
                ApiClient::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            client.set_token(Some("synthetic-test".into()));
            let responder = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0; 1024];
                stream.read(&mut buf).unwrap();
                stream
                    .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            });
            let mut app = DesktopApp::empty();
            app.client = Some(client.clone());
            app.start_session(staff("nurse"));
            app.preview_ticket_html = "test".into();
            app.return_notes = "draft".into();
            app.load_packet_detail("test");
            assert!(app.packet_detail.is_none() && app.return_notes.is_empty());
            assert!(client.session_rejected());
            responder.join().unwrap();
            assert!(app.clear_rejected_session());
            assert!(app.current_user.is_none() && app.preview_ticket_html.is_empty());
            assert!(!app.client.unwrap().session_rejected());
        }

        #[test]
        fn new_order_starts_blank_and_sign_out_drops_unfinished_work() {
            let mut app = DesktopApp::empty();
            app.start_session(staff("nurse"));
            assert!(app.new_res_liquid.is_empty());
            app.new_res_npo = true;
            app.new_res_liquid = "Thin".into();
            app.new_res_allergies = "Milk".into();
            app.new_res_fluid_ml = "1000".into();
            app.new_res_room = "101".into();
            app.clear_new_resident();
            assert!(!app.new_res_npo);
            assert!(app.new_res_liquid.is_empty() && app.new_res_allergies.is_empty());
            assert!(app.new_res_fluid_ml.is_empty() && app.new_res_room.is_empty());
            assert!(app.can_edit_residents());

            app.selected_resident_id = Some("test".into());
            app.edit_res_reason = "draft".into();
            app.new_res_code = "R-101".into();
            app.return_notes = "draft".into();
            app.preview_ticket_html = "preview".into();
            app.clear_session();
            assert!(app.current_user.is_none() && app.selected_resident_id.is_none());
            assert!(app.new_res_code.is_empty() && app.edit_res_reason.is_empty());
            assert!(app.return_notes.is_empty() && app.preview_ticket_html.is_empty());
        }

        #[test]
        fn only_blank_fluid_input_means_no_restriction() {
            assert_eq!(parse_fluid_limit("  "), Ok(None));
            assert_eq!(parse_fluid_limit(" 1000 "), Ok(Some(1000)));
            for invalid in ["0", "-1", "1.5", "1,000", "1000 mL", "4294967296"] {
                assert!(parse_fluid_limit(invalid).is_err());
            }
        }
    }

    fn split_csv(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(|item| item.trim().to_owned())
            .filter(|item| !item.is_empty())
            .collect()
    }

    fn export_ticket_html(ticket_id: &str, html: &str) -> Result<PathBuf, String> {
        let dir = env::temp_dir().join("shorelineops-tickets");
        fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        let path = dir.join(format!("{ticket_id}.html"));
        fs::write(&path, html).map_err(|err| err.to_string())?;
        Ok(path)
    }

    pub fn run(options: eframe::NativeOptions) -> eframe::Result {
        eframe::run_native(
            "ShorelineOps",
            options,
            Box::new(|_| Ok(Box::new(DesktopApp::connect()))),
        )
    }
}

#[cfg(not(target_os = "android"))]
pub fn run(options: eframe::NativeOptions) -> eframe::Result {
    desktop::run(options)
}

#[cfg(target_os = "android")]
mod android_shell {
    use eframe::egui;

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    enum Meal {
        #[default]
        Breakfast,
        Lunch,
        Dinner,
    }

    impl Meal {
        const ALL: [Self; 3] = [Self::Breakfast, Self::Lunch, Self::Dinner];

        fn label(self) -> &'static str {
            match self {
                Self::Breakfast => "Breakfast",
                Self::Lunch => "Lunch",
                Self::Dinner => "Dinner",
            }
        }
    }

    #[derive(Default)]
    struct Worklist {
        meal: Meal,
    }

    impl eframe::App for Worklist {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 48.0;
                ui.heading("Tray worklist");
                ui.label("Platform proof · Facility connection required");
                ui.separator();

                ui.label("Meal");
                for meal in Meal::ALL {
                    if ui
                        .selectable_label(self.meal == meal, meal.label())
                        .clicked()
                    {
                        self.meal = meal;
                    }
                }

                ui.separator();
                ui.strong(format!("{} trays", self.meal.label()));
                ui.label(
                    "No trays loaded. Tray checks are unavailable until a facility is connected.",
                );
            });
        }
    }

    pub fn run(options: eframe::NativeOptions) -> eframe::Result {
        eframe::run_native(
            "ShorelineOps · Platform Proof",
            options,
            Box::new(|_| Ok(Box::new(Worklist::default()))),
        )
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    if let Err(error) = android_shell::run(eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    }) {
        eprintln!("ShorelineOps window could not start: {error}");
    }
}
