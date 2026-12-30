/// Deterministic clinical tray safety evaluation matching `server/src/engine/traySafety.ts`.
/// This module has zero external dependencies and always fails closed on unknown,
/// unverified, incomplete, or superseded clinical data.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TherapeuticDietContract {
    pub max_sodium_mg: Option<u32>,
    pub max_sat_fat_g: Option<u32>,
    pub max_carbs_g: Option<u32>,
    pub max_sugar_g: Option<u32>,
    pub max_potassium_mg: Option<u32>,
    pub max_phosphorus_mg: Option<u32>,
    pub min_protein_g: Option<u32>,
    pub min_calories: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecipeNutrients {
    pub calories: Option<f64>,
    pub protein_g: Option<f64>,
    pub carbs_g: Option<f64>,
    pub fat_g: Option<f64>,
    pub sat_fat_g: Option<f64>,
    pub sodium_mg: Option<f64>,
    pub potassium_mg: Option<f64>,
    pub phosphorus_mg: Option<f64>,
    pub fiber_g: Option<f64>,
    pub sugar_g: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResidentClinicalProfile {
    pub active: bool,
    pub is_npo: bool,
    pub diet_type: String,
    pub food_texture: String,
    pub liquid_consistency: String,
    pub allergies: Vec<String>,
    pub fluid_restriction_ml: Option<u32>,
    pub diet_order_version: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecipeClinicalSpec {
    pub name: String,
    pub iddsi_food_level: Option<u8>,
    pub iddsi_liquid_level: Option<u8>,
    pub allergens: Vec<String>,
    pub approved_diets: Vec<String>,
    pub clinical_verified: bool,
    pub verified_by: Option<String>,
    pub nutrients: Option<RecipeNutrients>,
    pub fluid_ml: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HoldCode {
    InactiveResident,
    NpoAlert,
    IncompleteClinicalData,
    SupersededOrder,
    UnknownTexture,
    UnknownLiquidConsistency,
    MissingSelection,
    TextureMismatch,
    LiquidConsistencyMismatch,
    AllergenConflict,
    UnverifiedAllergenData,
    UnverifiedDietSpec,
    NutrientDataIncomplete,
    DietConstraintViolation,
    FluidRestrictionExceeded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TraySafetyVerdict {
    Clear,
    Hold { code: HoldCode, message: String },
}

impl TraySafetyVerdict {
    pub fn is_clear(&self) -> bool {
        matches!(self, Self::Clear)
    }

    pub fn hold(code: HoldCode, message: impl Into<String>) -> Self {
        Self::Hold {
            code,
            message: message.into(),
        }
    }
}

pub fn normalize_canonical_allergen(raw: &str) -> Option<&'static str> {
    let token = raw.trim().to_ascii_lowercase();
    if token.is_empty() {
        return None;
    }
    match token.as_str() {
        "milk" | "dairy" | "lactose" | "casein" | "whey" | "butter" | "cheese" | "cream" => {
            Some("milk")
        }
        "eggs" | "egg" | "albumin" | "mayonnaise" => Some("eggs"),
        "fish" | "salmon" | "cod" | "tuna" | "tilapia" | "halibut" | "haddock" => Some("fish"),
        "crustacean shellfish"
        | "shellfish"
        | "shrimp"
        | "crab"
        | "lobster"
        | "prawn"
        | "crayfish" => Some("crustacean shellfish"),
        "tree nuts" | "tree nut" | "almond" | "almonds" | "walnut" | "walnuts" | "pecan"
        | "pecans" | "cashew" | "cashews" | "pistachio" | "pistachios" | "hazelnut"
        | "hazelnuts" | "macadamia" => Some("tree nuts"),
        "peanuts" | "peanut" | "arachis" => Some("peanuts"),
        "wheat" | "gluten" | "triticale" | "spelt" | "semolina" | "farina" => Some("wheat"),
        "soybeans" | "soybean" | "soy" | "soya" | "tofu" | "edamame" | "lecithin (soy)" => {
            Some("soybeans")
        }
        "sesame" | "tahini" | "sesame seeds" | "sesame oil" => Some("sesame"),
        "pork" | "bacon" | "ham" | "swine" => Some("pork"),
        "beef" | "veal" => Some("beef"),
        "poultry" | "chicken" | "turkey" => Some("poultry"),
        "citrus" | "orange" | "lemon" | "lime" | "grapefruit" => Some("citrus"),
        "strawberries" | "strawberry" => Some("strawberries"),
        "tomato" | "tomatoes" | "nightshade" => Some("tomato"),
        "corn" | "maize" => Some("corn"),
        "msg" | "monosodium glutamate" => Some("msg"),
        "sulfites" | "sulfite" | "sulphites" => Some("sulfites"),
        _ => None,
    }
}

pub fn iddsi_food_level(texture: &str) -> Option<u8> {
    match texture.trim() {
        "Regular" => Some(7),
        "Soft & Bite-Sized" => Some(6),
        "Mechanical Soft" | "Minced & Moist" => Some(5),
        "Pureed" => Some(4),
        _ => None,
    }
}

pub fn iddsi_liquid_level(consistency: &str) -> Option<u8> {
    match consistency.trim().to_ascii_lowercase().as_str() {
        "thin" | "level 0 thin" | "level 0" => Some(0),
        "slightly thick" | "level 1 slightly thick" | "level 1" => Some(1),
        "mildly thick" | "nectar-thick" | "nectar" | "level 2 mildly thick" | "level 2" => Some(2),
        "moderately thick" | "honey-thick" | "honey" | "level 3 moderately thick" | "level 3" => {
            Some(3)
        }
        "extremely thick" | "pudding-thick" | "pudding" | "level 4 extremely thick" | "level 4" => {
            Some(4)
        }
        _ => None,
    }
}

pub fn resolve_diet_contract(diet_type: &str) -> Option<TherapeuticDietContract> {
    let base = TherapeuticDietContract {
        max_sodium_mg: None,
        max_sat_fat_g: None,
        max_carbs_g: None,
        max_sugar_g: None,
        max_potassium_mg: None,
        max_phosphorus_mg: None,
        min_protein_g: None,
        min_calories: None,
    };
    match diet_type.trim().to_ascii_lowercase().as_str() {
        "low sodium" | "no added salt" | "nas" | "cardiac" | "heart healthy" => {
            Some(TherapeuticDietContract {
                max_sodium_mg: Some(600),
                max_sat_fat_g: Some(7),
                ..base
            })
        }
        "no concentrated sweets"
        | "ncs"
        | "carb-controlled"
        | "consistent carbohydrate"
        | "diabetic" => Some(TherapeuticDietContract {
            max_carbs_g: Some(65),
            max_sugar_g: Some(15),
            ..base
        }),
        "renal" => Some(TherapeuticDietContract {
            max_sodium_mg: Some(600),
            max_potassium_mg: Some(700),
            max_phosphorus_mg: Some(350),
            ..base
        }),
        "high protein" | "high calorie" | "fortified" => Some(TherapeuticDietContract {
            min_protein_g: Some(15),
            min_calories: Some(350),
            ..base
        }),
        _ => None,
    }
}

fn is_clinically_verified(recipe: &RecipeClinicalSpec) -> bool {
    recipe.clinical_verified
        && recipe
            .verified_by
            .as_deref()
            .is_some_and(|reviewer| !reviewer.trim().is_empty())
}

fn check_allergens(
    resident_allergies: &[String],
    has_unmapped_resident_allergy: bool,
    recipe: &RecipeClinicalSpec,
) -> Option<TraySafetyVerdict> {
    if resident_allergies.iter().any(|resident_allergen| {
        recipe.allergens.iter().any(|recipe_allergen| {
            let raw_match = resident_allergen
                .trim()
                .eq_ignore_ascii_case(recipe_allergen.trim());
            let canon_a = normalize_canonical_allergen(resident_allergen);
            let canon_b = normalize_canonical_allergen(recipe_allergen);
            raw_match || (canon_a.is_some() && canon_a == canon_b)
        })
    }) {
        return Some(TraySafetyVerdict::hold(
            HoldCode::AllergenConflict,
            format!("Allergen conflict on {}. Do not serve.", recipe.name),
        ));
    }

    if !resident_allergies.is_empty()
        && (has_unmapped_resident_allergy
            || !is_clinically_verified(recipe)
            || recipe
                .allergens
                .iter()
                .any(|item| normalize_canonical_allergen(item).is_none()))
    {
        return Some(TraySafetyVerdict::hold(
            HoldCode::UnverifiedAllergenData,
            "Allergy equivalence requires verified canonical recipe data. Hold tray.",
        ));
    }

    None
}

pub fn evaluate_tray_safety(
    resident: &ResidentClinicalProfile,
    printed_diet_order_version: u64,
    foods: &[RecipeClinicalSpec],
    beverages: &[RecipeClinicalSpec],
    consumed_today_ml: u32,
) -> TraySafetyVerdict {
    if !resident.active {
        return TraySafetyVerdict::hold(HoldCode::InactiveResident, "Resident is not active.");
    }
    if resident.is_npo {
        return TraySafetyVerdict::hold(HoldCode::NpoAlert, "NPO: All oral service is prohibited.");
    }
    if resident.diet_type.trim().is_empty()
        || resident.food_texture.trim().is_empty()
        || resident.liquid_consistency.trim().is_empty()
    {
        return TraySafetyVerdict::hold(
            HoldCode::IncompleteClinicalData,
            "Clinical data is incomplete. Hold tray.",
        );
    }
    if printed_diet_order_version != resident.diet_order_version {
        return TraySafetyVerdict::hold(
            HoldCode::SupersededOrder,
            "Orders changed since ticket print. Reprint or reconcile on current version.",
        );
    }
    let Some(target_food_level) = iddsi_food_level(&resident.food_texture) else {
        return TraySafetyVerdict::hold(
            HoldCode::UnknownTexture,
            "Unknown food texture. Hold tray.",
        );
    };
    let Some(target_liquid_level) = iddsi_liquid_level(&resident.liquid_consistency) else {
        return TraySafetyVerdict::hold(
            HoldCode::UnknownLiquidConsistency,
            "Unknown liquid consistency. Hold tray.",
        );
    };
    if foods.is_empty() {
        return TraySafetyVerdict::hold(
            HoldCode::MissingSelection,
            "At least one food item must be selected and verified.",
        );
    }

    let has_unmapped_resident_allergy = resident
        .allergies
        .iter()
        .any(|allergen| normalize_canonical_allergen(allergen).is_none());

    for food in foods {
        if food.iddsi_food_level != Some(target_food_level) {
            return TraySafetyVerdict::hold(
                HoldCode::TextureMismatch,
                format!(
                    "Recipe texture on {} does not match the order. Hold tray.",
                    food.name
                ),
            );
        }
        if let Some(hold) =
            check_allergens(&resident.allergies, has_unmapped_resident_allergy, food)
        {
            return hold;
        }
    }

    let fluid_restriction_ml = resident.fluid_restriction_ml.unwrap_or(0);
    let has_fluid_restriction = fluid_restriction_ml > 0;
    let is_thickened_liquid = target_liquid_level > 0;
    let has_non_water_beverage = beverages
        .iter()
        .any(|bev| !bev.name.trim().eq_ignore_ascii_case("Water"));

    if has_non_water_beverage || has_fluid_restriction || is_thickened_liquid {
        if is_thickened_liquid && beverages.is_empty() {
            return TraySafetyVerdict::hold(
                HoldCode::LiquidConsistencyMismatch,
                "Thickened liquid order requires a verified beverage specification. Hold tray.",
            );
        }
        for bev in beverages {
            if bev.name.trim().eq_ignore_ascii_case("Water")
                && !has_fluid_restriction
                && !is_thickened_liquid
            {
                continue;
            }
            if !is_clinically_verified(bev) {
                return TraySafetyVerdict::hold(
                    HoldCode::UnverifiedDietSpec,
                    "Restricted diet or beverage data requires verified recipe specifications. Hold tray.",
                );
            }
            if is_thickened_liquid && bev.iddsi_liquid_level != Some(target_liquid_level) {
                return TraySafetyVerdict::hold(
                    HoldCode::LiquidConsistencyMismatch,
                    format!(
                        "Beverage liquid consistency on {} does not match the order. Hold tray.",
                        bev.name
                    ),
                );
            }
            if let Some(hold) =
                check_allergens(&resident.allergies, has_unmapped_resident_allergy, bev)
            {
                return hold;
            }
        }
    }

    let is_restricted_diet = !resident.diet_type.trim().eq_ignore_ascii_case("Regular");
    if is_restricted_diet {
        let Some(contract) = resolve_diet_contract(&resident.diet_type) else {
            return TraySafetyVerdict::hold(
                HoldCode::UnverifiedDietSpec,
                "Restricted diet or beverage data requires verified recipe specifications. Hold tray.",
            );
        };

        let mut total_sodium = 0.0_f64;
        let mut total_sat_fat = 0.0_f64;
        let mut total_carbs = 0.0_f64;
        let mut total_sugar = 0.0_f64;
        let mut total_potassium = 0.0_f64;
        let mut total_phosphorus = 0.0_f64;
        let mut total_protein = 0.0_f64;
        let mut total_calories = 0.0_f64;

        for recipe in foods.iter().chain(beverages.iter()) {
            if !is_clinically_verified(recipe)
                || !recipe
                    .approved_diets
                    .iter()
                    .any(|diet| diet.trim().eq_ignore_ascii_case(resident.diet_type.trim()))
            {
                return TraySafetyVerdict::hold(
                    HoldCode::UnverifiedDietSpec,
                    "Restricted diet or beverage data requires verified recipe specifications. Hold tray.",
                );
            }
            let Some(nut) = &recipe.nutrients else {
                return TraySafetyVerdict::hold(
                    HoldCode::NutrientDataIncomplete,
                    "Nutrient data is incomplete. Hold tray.",
                );
            };
            let fields = [
                nut.calories,
                nut.protein_g,
                nut.carbs_g,
                nut.fat_g,
                nut.sat_fat_g,
                nut.sodium_mg,
                nut.potassium_mg,
                nut.phosphorus_mg,
                nut.fiber_g,
                nut.sugar_g,
            ];
            if fields
                .iter()
                .any(|val| !matches!(val, Some(v) if v.is_finite() && *v >= 0.0))
            {
                return TraySafetyVerdict::hold(
                    HoldCode::NutrientDataIncomplete,
                    "Nutrient data is incomplete. Hold tray.",
                );
            }
            total_calories += nut.calories.unwrap_or(0.0);
            total_protein += nut.protein_g.unwrap_or(0.0);
            total_carbs += nut.carbs_g.unwrap_or(0.0);
            total_sat_fat += nut.sat_fat_g.unwrap_or(0.0);
            total_sodium += nut.sodium_mg.unwrap_or(0.0);
            total_potassium += nut.potassium_mg.unwrap_or(0.0);
            total_phosphorus += nut.phosphorus_mg.unwrap_or(0.0);
            total_sugar += nut.sugar_g.unwrap_or(0.0);
        }

        let violated = contract
            .max_sodium_mg
            .is_some_and(|max| total_sodium > f64::from(max))
            || contract
                .max_sat_fat_g
                .is_some_and(|max| total_sat_fat > f64::from(max))
            || contract
                .max_carbs_g
                .is_some_and(|max| total_carbs > f64::from(max))
            || contract
                .max_sugar_g
                .is_some_and(|max| total_sugar > f64::from(max))
            || contract
                .max_potassium_mg
                .is_some_and(|max| total_potassium > f64::from(max))
            || contract
                .max_phosphorus_mg
                .is_some_and(|max| total_phosphorus > f64::from(max))
            || contract
                .min_protein_g
                .is_some_and(|min| total_protein < f64::from(min))
            || contract
                .min_calories
                .is_some_and(|min| total_calories < f64::from(min));

        if violated {
            return TraySafetyVerdict::hold(
                HoldCode::DietConstraintViolation,
                "Therapeutic diet nutrient ceiling exceeded. Hold tray.",
            );
        }
    }

    if has_fluid_restriction {
        let mut tray_fluid_ml: u32 = 0;
        for recipe in foods.iter().chain(beverages.iter()) {
            let Some(ml) = recipe.fluid_ml else {
                return TraySafetyVerdict::hold(
                    HoldCode::UnverifiedDietSpec,
                    "Restricted diet or beverage data requires verified recipe specifications. Hold tray.",
                );
            };
            if !is_clinically_verified(recipe) {
                return TraySafetyVerdict::hold(
                    HoldCode::UnverifiedDietSpec,
                    "Restricted diet or beverage data requires verified recipe specifications. Hold tray.",
                );
            }
            tray_fluid_ml = tray_fluid_ml.saturating_add(ml);
        }
        if !beverages.is_empty() && tray_fluid_ml == 0 {
            return TraySafetyVerdict::hold(
                HoldCode::UnverifiedDietSpec,
                "Restricted diet or beverage data requires verified recipe specifications. Hold tray.",
            );
        }
        if consumed_today_ml.saturating_add(tray_fluid_ml) > fluid_restriction_ml {
            return TraySafetyVerdict::hold(
                HoldCode::FluidRestrictionExceeded,
                "Fluid restriction allowance exceeded. Hold tray.",
            );
        }
    }

    TraySafetyVerdict::Clear
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regular_resident() -> ResidentClinicalProfile {
        ResidentClinicalProfile {
            active: true,
            is_npo: false,
            diet_type: "Regular".into(),
            food_texture: "Regular".into(),
            liquid_consistency: "Thin".into(),
            allergies: vec![],
            fluid_restriction_ml: None,
            diet_order_version: 1,
        }
    }

    fn verified_nutrients(sodium_mg: f64, potassium_mg: f64) -> RecipeNutrients {
        RecipeNutrients {
            calories: Some(420.0),
            protein_g: Some(28.0),
            carbs_g: Some(32.0),
            fat_g: Some(14.0),
            sat_fat_g: Some(4.0),
            sodium_mg: Some(sodium_mg),
            potassium_mg: Some(potassium_mg),
            phosphorus_mg: Some(210.0),
            fiber_g: Some(5.0),
            sugar_g: Some(6.0),
        }
    }

    fn regular_food(name: &str) -> RecipeClinicalSpec {
        RecipeClinicalSpec {
            name: name.into(),
            iddsi_food_level: Some(7),
            iddsi_liquid_level: None,
            allergens: vec![],
            approved_diets: vec!["Regular".into(), "Low Sodium".into(), "Renal".into()],
            clinical_verified: true,
            verified_by: Some("rd-1".into()),
            nutrients: Some(verified_nutrients(320.0, 410.0)),
            fluid_ml: Some(40),
        }
    }

    #[test]
    fn blocks_inactive_npo_superseded_and_unknown_orders() {
        let mut resident = regular_resident();
        let food = [regular_food("Baked Cod")];

        resident.active = false;
        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &food, &[], 0),
            TraySafetyVerdict::Hold {
                code: HoldCode::InactiveResident,
                ..
            }
        ));

        resident.active = true;
        resident.is_npo = true;
        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &food, &[], 0),
            TraySafetyVerdict::Hold {
                code: HoldCode::NpoAlert,
                ..
            }
        ));

        resident.is_npo = false;
        assert!(matches!(
            evaluate_tray_safety(&resident, 2, &food, &[], 0),
            TraySafetyVerdict::Hold {
                code: HoldCode::SupersededOrder,
                ..
            }
        ));

        resident.food_texture = "Experimental".into();
        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &food, &[], 0),
            TraySafetyVerdict::Hold {
                code: HoldCode::UnknownTexture,
                ..
            }
        ));
    }

    #[test]
    fn blocks_texture_mismatch_and_canonical_allergen_synonyms() {
        let mut resident = regular_resident();
        resident.food_texture = "Pureed".into();
        let mut food = regular_food("Mashed Potato");
        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &[food.clone()], &[], 0),
            TraySafetyVerdict::Hold {
                code: HoldCode::TextureMismatch,
                ..
            }
        ));

        food.iddsi_food_level = Some(4);
        food.allergens = vec!["Butter".into()];
        resident.allergies = vec!["Dairy".into()];
        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &[food.clone()], &[], 0),
            TraySafetyVerdict::Hold {
                code: HoldCode::AllergenConflict,
                ..
            }
        ));

        food.allergens = vec![];
        food.clinical_verified = false;
        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &[food.clone()], &[], 0),
            TraySafetyVerdict::Hold {
                code: HoldCode::UnverifiedAllergenData,
                ..
            }
        ));

        food.clinical_verified = true;
        assert_eq!(
            evaluate_tray_safety(&resident, 1, &[food], &[], 0),
            TraySafetyVerdict::Clear
        );
    }

    #[test]
    fn blocks_thickened_liquid_mismatch_therapeutic_ceilings_and_fluid_limits() {
        let mut resident = regular_resident();
        resident.diet_type = "Renal".into();
        resident.liquid_consistency = "Nectar-Thick".into();
        resident.fluid_restriction_ml = Some(1000);

        let food = regular_food("Herb Chicken");
        let mut bev = RecipeClinicalSpec {
            name: "Nectar Apple Juice".into(),
            iddsi_food_level: None,
            iddsi_liquid_level: Some(0),
            allergens: vec![],
            approved_diets: vec!["Renal".into()],
            clinical_verified: true,
            verified_by: Some("rd-1".into()),
            nutrients: Some(RecipeNutrients {
                calories: Some(90.0),
                protein_g: Some(0.0),
                carbs_g: Some(22.0),
                fat_g: Some(0.0),
                sat_fat_g: Some(0.0),
                sodium_mg: Some(20.0),
                potassium_mg: Some(120.0),
                phosphorus_mg: Some(15.0),
                fiber_g: Some(0.0),
                sugar_g: Some(18.0),
            }),
            fluid_ml: Some(120),
        };

        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &[food.clone()], &[bev.clone()], 500),
            TraySafetyVerdict::Hold {
                code: HoldCode::LiquidConsistencyMismatch,
                ..
            }
        ));

        bev.iddsi_liquid_level = Some(2);
        assert_eq!(
            evaluate_tray_safety(&resident, 1, &[food.clone()], &[bev.clone()], 500),
            TraySafetyVerdict::Clear
        );

        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &[food.clone()], &[bev.clone()], 900),
            TraySafetyVerdict::Hold {
                code: HoldCode::FluidRestrictionExceeded,
                ..
            }
        ));

        let mut salty = food;
        salty.nutrients = Some(verified_nutrients(750.0, 200.0));
        assert!(matches!(
            evaluate_tray_safety(&resident, 1, &[salty], &[bev], 200),
            TraySafetyVerdict::Hold {
                code: HoldCode::DietConstraintViolation,
                ..
            }
        ));
    }
}
