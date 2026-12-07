#![no_std]
use soroban_sdk::{
    contract, contractimpl, contracttype, symbol_short,
    Address, Env, Map, String, Symbol,
};

// ── Storage keys ──────────────────────────────────────────────────────────────
const ADMIN: Symbol = symbol_short!("ADMIN");
const POL_CNT: Symbol = symbol_short!("POL_CNT");
const TMPL_CNT: Symbol = symbol_short!("TMPL_CNT");

// ── Data types ────────────────────────────────────────────────────────────────

/// Reusable product definition (crop/region/season).
#[contracttype]
#[derive(Clone)]
pub struct PolicyTemplate {
    pub template_id: u64,
    pub name: String,
    pub crop: String,
    pub region: String,
    /// Season code e.g. "MAR-MAY" or "ANNUAL".
    pub season: String,
    /// Premium as basis-points of insured value (100 = 1 %).
    pub premium_bps: u32,
    /// Payout as basis-points of insured value at trigger.
    pub payout_bps: u32,
    pub creator: Address,
    pub active: bool,
}

/// An individual enrolled policy.
#[contracttype]
#[derive(Clone)]
pub struct Policy {
    pub policy_id: u64,
    pub template_id: u64,
    pub holder: Address,
    /// Insured value in smallest token unit.
    pub insured_value: i128,
    /// Premium already collected (in smallest token unit).
    pub premium_paid: i128,
    pub enrolled_at: u64,
    /// "ACTIVE" | "TRIGGERED" | "EXPIRED" | "CANCELLED"
    pub status: String,
}

// ── Storage helpers ───────────────────────────────────────────────────────────

fn get_templates(env: &Env) -> Map<u64, PolicyTemplate> {
    env.storage()
        .persistent()
        .get(&symbol_short!("TMPLS"))
        .unwrap_or(Map::new(env))
}

fn set_templates(env: &Env, map: &Map<u64, PolicyTemplate>) {
    env.storage().persistent().set(&symbol_short!("TMPLS"), map);
}

fn get_policies(env: &Env) -> Map<u64, Policy> {
    env.storage()
        .persistent()
        .get(&symbol_short!("POLS"))
        .unwrap_or(Map::new(env))
}

fn set_policies(env: &Env, map: &Map<u64, Policy>) {
    env.storage().persistent().set(&symbol_short!("POLS"), map);
}

fn next_template_id(env: &Env) -> u64 {
    let n: u64 = env.storage().instance().get(&TMPL_CNT).unwrap_or(0u64);
    env.storage().instance().set(&TMPL_CNT, &(n + 1));
    n + 1
}

fn next_policy_id(env: &Env) -> u64 {
    let n: u64 = env.storage().instance().get(&POL_CNT).unwrap_or(0u64);
    env.storage().instance().set(&POL_CNT, &(n + 1));
    n + 1
}

// ── Contract ──────────────────────────────────────────────────────────────────

#[contract]
pub struct PolicyFactory;

#[contractimpl]
impl PolicyFactory {
    // ── Admin ─────────────────────────────────────────────────────────────

    pub fn initialize(env: Env, admin: Address) {
        if env.storage().instance().has(&ADMIN) {
            panic!("already initialized");
        }
        admin.require_auth();
        env.storage().instance().set(&ADMIN, &admin);
    }

    pub fn get_admin(env: Env) -> Address {
        env.storage().instance().get(&ADMIN).expect("not initialized")
    }

    // ── Templates ─────────────────────────────────────────────────────────

    /// Create a new product template. Only the admin may call this.
    pub fn create_template(
        env: Env,
        name: String,
        crop: String,
        region: String,
        season: String,
        premium_bps: u32,
        payout_bps: u32,
    ) -> u64 {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();

        if premium_bps == 0 || premium_bps > 10_000 {
            panic!("premium_bps must be 1–10000");
        }
        if payout_bps == 0 || payout_bps > 100_000 {
            panic!("payout_bps must be 1–100000");
        }

        let id = next_template_id(&env);
        let template = PolicyTemplate {
            template_id: id,
            name,
            crop,
            region,
            season,
            premium_bps,
            payout_bps,
            creator: admin,
            active: true,
        };

        let mut map = get_templates(&env);
        map.set(id, template);
        set_templates(&env, &map);
        id
    }

    /// Deactivate a template so no new policies can enroll under it.
    pub fn deactivate_template(env: Env, template_id: u64) {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();

        let mut map = get_templates(&env);
        let mut tmpl = map.get(template_id).expect("template not found");
        tmpl.active = false;
        map.set(template_id, tmpl);
        set_templates(&env, &map);
    }

    pub fn get_template(env: Env, template_id: u64) -> PolicyTemplate {
        get_templates(&env).get(template_id).expect("template not found")
    }

    pub fn template_count(env: Env) -> u64 {
        env.storage().instance().get(&TMPL_CNT).unwrap_or(0u64)
    }

    // ── Policies ──────────────────────────────────────────────────────────

    /// Enroll a new policy under an active template.
    /// `insured_value` and `premium_paid` are denominated in stroops (smallest unit).
    pub fn enroll_policy(
        env: Env,
        holder: Address,
        template_id: u64,
        insured_value: i128,
        premium_paid: i128,
    ) -> u64 {
        holder.require_auth();

        if insured_value <= 0 {
            panic!("insured_value must be positive");
        }

        let tmpl = get_templates(&env).get(template_id).expect("template not found");
        if !tmpl.active {
            panic!("template is not active");
        }

        // Verify premium covers the required amount (premium_bps / 10_000 * insured_value).
        let required_premium = (insured_value * tmpl.premium_bps as i128) / 10_000;
        if premium_paid < required_premium {
            panic!("insufficient premium");
        }

        let id = next_policy_id(&env);
        let policy = Policy {
            policy_id: id,
            template_id,
            holder,
            insured_value,
            premium_paid,
            enrolled_at: env.ledger().timestamp(),
            status: String::from_str(&env, "ACTIVE"),
        };

        let mut map = get_policies(&env);
        map.set(id, policy);
        set_policies(&env, &map);
        id
    }

    /// Mark a policy as TRIGGERED (called by payout-engine contract).
    pub fn mark_triggered(env: Env, policy_id: u64) {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();

        let mut map = get_policies(&env);
        let mut pol = map.get(policy_id).expect("policy not found");
        if pol.status != String::from_str(&env, "ACTIVE") {
            panic!("policy is not active");
        }
        pol.status = String::from_str(&env, "TRIGGERED");
        map.set(policy_id, pol);
        set_policies(&env, &map);
    }

    /// Cancel a policy (holder or admin).
    pub fn cancel_policy(env: Env, policy_id: u64, caller: Address) {
        caller.require_auth();
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");

        let mut map = get_policies(&env);
        let mut pol = map.get(policy_id).expect("policy not found");

        if caller != pol.holder && caller != admin {
            panic!("not authorized");
        }
        if pol.status != String::from_str(&env, "ACTIVE") {
            panic!("policy cannot be cancelled in current status");
        }
        pol.status = String::from_str(&env, "CANCELLED");
        map.set(policy_id, pol);
        set_policies(&env, &map);
    }

    pub fn get_policy(env: Env, policy_id: u64) -> Policy {
        get_policies(&env).get(policy_id).expect("policy not found")
    }

    /// Computed payout amount for a policy based on its template.
    pub fn compute_payout(env: Env, policy_id: u64) -> i128 {
        let pol = get_policies(&env).get(policy_id).expect("policy not found");
        let tmpl = get_templates(&env).get(pol.template_id).expect("template not found");
        (pol.insured_value * tmpl.payout_bps as i128) / 10_000
    }

    pub fn policy_count(env: Env) -> u64 {
        env.storage().instance().get(&POL_CNT).unwrap_or(0u64)
    }

    pub fn version(_env: Env) -> u32 {
        2
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use soroban_sdk::{testutils::Address as _, Address, Env, String};

    fn setup() -> (Env, PolicyFactoryClient<'static>, Address) {
        let env = Env::default();
        env.mock_all_auths();
        let contract_id = env.register_contract(None, PolicyFactory);
        let client = PolicyFactoryClient::new(&env, &contract_id);
        let admin = Address::generate(&env);
        client.initialize(&admin);
        (env, client, admin)
    }

    #[test]
    fn test_create_and_get_template() {
        let (env, client, _admin) = setup();
        let id = client.create_template(
            &String::from_str(&env, "Maize Basic"),
            &String::from_str(&env, "MAIZE"),
            &String::from_str(&env, "BENUE"),
            &String::from_str(&env, "APR-JUN"),
            &500u32,
            &8000u32,
        );
        assert_eq!(id, 1);
        let tmpl = client.get_template(&1);
        assert_eq!(tmpl.premium_bps, 500);
        assert!(tmpl.active);
    }

    #[test]
    fn test_enroll_and_compute_payout() {
        let (env, client, _admin) = setup();
        client.create_template(
            &String::from_str(&env, "Rice Standard"),
            &String::from_str(&env, "RICE"),
            &String::from_str(&env, "KEBBI"),
            &String::from_str(&env, "MAY-AUG"),
            &400u32,
            &9000u32,
        );
        let holder = Address::generate(&env);
        let insured = 10_000_000i128;
        let premium = (insured * 400) / 10_000; // 400 bps
        let pol_id = client.enroll_policy(&holder, &1, &insured, &premium);
        assert_eq!(pol_id, 1);

        let payout = client.compute_payout(&1);
        assert_eq!(payout, (insured * 9000) / 10_000);
    }

    #[test]
    #[should_panic(expected = "insufficient premium")]
    fn test_enroll_rejects_low_premium() {
        let (env, client, _admin) = setup();
        client.create_template(
            &String::from_str(&env, "T"),
            &String::from_str(&env, "CROP"),
            &String::from_str(&env, "REGION"),
            &String::from_str(&env, "S"),
            &500u32,
            &8000u32,
        );
        let holder = Address::generate(&env);
        client.enroll_policy(&holder, &1, &1_000_000, &1); // too low
    }

    #[test]
    fn test_cancel_policy() {
        let (env, client, _admin) = setup();
        client.create_template(
            &String::from_str(&env, "T"),
            &String::from_str(&env, "C"),
            &String::from_str(&env, "R"),
            &String::from_str(&env, "S"),
            &100u32,
            &8000u32,
        );
        let holder = Address::generate(&env);
        let pol_id = client.enroll_policy(&holder, &1, &1_000_000, &10_000);
        client.cancel_policy(&pol_id, &holder);
        let pol = client.get_policy(&pol_id);
        assert_eq!(pol.status, String::from_str(&env, "CANCELLED"));
    }
}
