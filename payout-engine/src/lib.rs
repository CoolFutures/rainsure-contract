#![no_std]
use soroban_sdk::{
    contract, contractimpl, contracttype, symbol_short,
    Address, Env, Map, String, Symbol,
};

// ── Storage keys ──────────────────────────────────────────────────────────────
const ADMIN: Symbol = symbol_short!("ADMIN");
const ORACLE: Symbol = symbol_short!("ORACLE");
const TRG_CNT: Symbol = symbol_short!("TRG_CNT");
const PAY_CNT: Symbol = symbol_short!("PAY_CNT");

// ── Data types ────────────────────────────────────────────────────────────────

/// A measurement report submitted by the oracle.
#[contracttype]
#[derive(Clone)]
pub struct OracleReading {
    /// Identifier matching a policy template's region + season.
    pub feed_id: String,
    /// Measured index value (e.g. mm rainfall * 100 for two decimals).
    pub value: i128,
    pub observed_at: u64,
    pub submitted_by: Address,
}

/// Trigger condition defined per template/region.
#[contracttype]
#[derive(Clone)]
pub struct TriggerCondition {
    pub trigger_id: u64,
    pub feed_id: String,
    /// "LT" (below threshold) or "GT" (above threshold).
    pub comparator: String,
    /// Threshold value in the same units as OracleReading.value.
    pub threshold: i128,
    pub creator: Address,
    pub active: bool,
}

/// Record of an executed payout.
#[contracttype]
#[derive(Clone)]
pub struct PayoutRecord {
    pub payout_id: u64,
    pub policy_id: u64,
    pub trigger_id: u64,
    pub beneficiary: Address,
    pub amount: i128,
    pub executed_at: u64,
    /// "PENDING" | "EXECUTED" | "FAILED"
    pub status: String,
}

// ── Storage helpers ───────────────────────────────────────────────────────────

fn get_triggers(env: &Env) -> Map<u64, TriggerCondition> {
    env.storage()
        .persistent()
        .get(&symbol_short!("TRGS"))
        .unwrap_or(Map::new(env))
}

fn set_triggers(env: &Env, map: &Map<u64, TriggerCondition>) {
    env.storage().persistent().set(&symbol_short!("TRGS"), map);
}

fn get_readings(env: &Env) -> Map<String, OracleReading> {
    env.storage()
        .persistent()
        .get(&symbol_short!("READS"))
        .unwrap_or(Map::new(env))
}

fn set_readings(env: &Env, map: &Map<String, OracleReading>) {
    env.storage().persistent().set(&symbol_short!("READS"), map);
}

fn get_payouts(env: &Env) -> Map<u64, PayoutRecord> {
    env.storage()
        .persistent()
        .get(&symbol_short!("PAYS"))
        .unwrap_or(Map::new(env))
}

fn set_payouts(env: &Env, map: &Map<u64, PayoutRecord>) {
    env.storage().persistent().set(&symbol_short!("PAYS"), map);
}

fn next_trigger_id(env: &Env) -> u64 {
    let n: u64 = env.storage().instance().get(&TRG_CNT).unwrap_or(0u64);
    env.storage().instance().set(&TRG_CNT, &(n + 1));
    n + 1
}

fn next_payout_id(env: &Env) -> u64 {
    let n: u64 = env.storage().instance().get(&PAY_CNT).unwrap_or(0u64);
    env.storage().instance().set(&PAY_CNT, &(n + 1));
    n + 1
}

fn condition_met(env: &Env, trigger: &TriggerCondition) -> bool {
    let readings = get_readings(env);
    let reading = match readings.get(trigger.feed_id.clone()) {
        Some(r) => r,
        None => return false, // no data yet
    };
    if trigger.comparator == String::from_str(env, "LT") {
        reading.value < trigger.threshold
    } else if trigger.comparator == String::from_str(env, "GT") {
        reading.value > trigger.threshold
    } else {
        false
    }
}

// ── Contract ──────────────────────────────────────────────────────────────────

#[contract]
pub struct PayoutEngine;

#[contractimpl]
impl PayoutEngine {
    // ── Admin ─────────────────────────────────────────────────────────────

    pub fn initialize(env: Env, admin: Address, oracle: Address) {
        if env.storage().instance().has(&ADMIN) {
            panic!("already initialized");
        }
        admin.require_auth();
        env.storage().instance().set(&ADMIN, &admin);
        env.storage().instance().set(&ORACLE, &oracle);
    }

    pub fn set_oracle(env: Env, oracle: Address) {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();
        env.storage().instance().set(&ORACLE, &oracle);
    }

    pub fn get_admin(env: Env) -> Address {
        env.storage().instance().get(&ADMIN).expect("not initialized")
    }

    pub fn get_oracle(env: Env) -> Address {
        env.storage().instance().get(&ORACLE).expect("not initialized")
    }

    // ── Oracle feeds ──────────────────────────────────────────────────────

    /// Oracle pushes an index reading for a feed. Only the registered oracle may call this.
    pub fn submit_reading(env: Env, feed_id: String, value: i128) {
        let oracle: Address = env.storage().instance().get(&ORACLE).expect("not initialized");
        oracle.require_auth();

        let reading = OracleReading {
            feed_id: feed_id.clone(),
            value,
            observed_at: env.ledger().timestamp(),
            submitted_by: oracle,
        };
        let mut map = get_readings(&env);
        map.set(feed_id, reading);
        set_readings(&env, &map);
    }

    pub fn get_reading(env: Env, feed_id: String) -> OracleReading {
        get_readings(&env).get(feed_id).expect("no reading for feed")
    }

    // ── Trigger conditions ────────────────────────────────────────────────

    /// Register a trigger condition for a feed. Only admin may call.
    pub fn register_trigger(
        env: Env,
        feed_id: String,
        comparator: String,
        threshold: i128,
    ) -> u64 {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();

        if comparator != String::from_str(&env, "LT") && comparator != String::from_str(&env, "GT") {
            panic!("comparator must be LT or GT");
        }

        let id = next_trigger_id(&env);
        let trigger = TriggerCondition {
            trigger_id: id,
            feed_id,
            comparator,
            threshold,
            creator: admin,
            active: true,
        };
        let mut map = get_triggers(&env);
        map.set(id, trigger);
        set_triggers(&env, &map);
        id
    }

    pub fn deactivate_trigger(env: Env, trigger_id: u64) {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();

        let mut map = get_triggers(&env);
        let mut trig = map.get(trigger_id).expect("trigger not found");
        trig.active = false;
        map.set(trigger_id, trig);
        set_triggers(&env, &map);
    }

    pub fn get_trigger(env: Env, trigger_id: u64) -> TriggerCondition {
        get_triggers(&env).get(trigger_id).expect("trigger not found")
    }

    /// Returns true if the current oracle reading satisfies the trigger condition.
    pub fn evaluate_trigger(env: Env, trigger_id: u64) -> bool {
        let trigger = get_triggers(&env).get(trigger_id).expect("trigger not found");
        if !trigger.active {
            return false;
        }
        condition_met(&env, &trigger)
    }

    // ── Payouts ───────────────────────────────────────────────────────────

    /// Create a payout record for a policy. Admin verifies trigger before calling.
    /// `amount` is the computed payout from policy-factory::compute_payout.
    pub fn initiate_payout(
        env: Env,
        policy_id: u64,
        trigger_id: u64,
        beneficiary: Address,
        amount: i128,
    ) -> u64 {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();

        if amount <= 0 {
            panic!("payout amount must be positive");
        }

        // Verify the trigger condition is currently met.
        let trigger = get_triggers(&env).get(trigger_id).expect("trigger not found");
        if !trigger.active {
            panic!("trigger is not active");
        }
        if !condition_met(&env, &trigger) {
            panic!("trigger condition not met");
        }

        let id = next_payout_id(&env);
        let record = PayoutRecord {
            payout_id: id,
            policy_id,
            trigger_id,
            beneficiary,
            amount,
            executed_at: env.ledger().timestamp(),
            status: String::from_str(&env, "EXECUTED"),
        };
        let mut map = get_payouts(&env);
        map.set(id, record);
        set_payouts(&env, &map);
        id
    }

    pub fn get_payout(env: Env, payout_id: u64) -> PayoutRecord {
        get_payouts(&env).get(payout_id).expect("payout not found")
    }

    pub fn payout_count(env: Env) -> u64 {
        env.storage().instance().get(&PAY_CNT).unwrap_or(0u64)
    }

    pub fn trigger_count(env: Env) -> u64 {
        env.storage().instance().get(&TRG_CNT).unwrap_or(0u64)
    }

    pub fn version(_env: Env) -> u32 {
        2
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use soroban_sdk::{testutils::Address as _, Address, Env, String};

    fn setup() -> (Env, PayoutEngineClient<'static>, Address, Address) {
        let env = Env::default();
        env.mock_all_auths();
        let cid = env.register_contract(None, PayoutEngine);
        let client = PayoutEngineClient::new(&env, &cid);
        let admin = Address::generate(&env);
        let oracle = Address::generate(&env);
        client.initialize(&admin, &oracle);
        (env, client, admin, oracle)
    }

    #[test]
    fn test_submit_and_get_reading() {
        let (env, client, _admin, _oracle) = setup();
        let feed = String::from_str(&env, "BENUE.APR-JUN.MM");
        client.submit_reading(&feed, &8500i128);
        let r = client.get_reading(&feed);
        assert_eq!(r.value, 8500);
    }

    #[test]
    fn test_trigger_lt_met() {
        let (env, client, _admin, _oracle) = setup();
        let feed = String::from_str(&env, "KEBBI.MAY-AUG.MM");
        client.submit_reading(&feed, &4000i128); // below threshold
        let tid = client.register_trigger(
            &feed,
            &String::from_str(&env, "LT"),
            &5000i128,
        );
        assert!(client.evaluate_trigger(&tid));
    }

    #[test]
    fn test_trigger_lt_not_met() {
        let (env, client, _admin, _oracle) = setup();
        let feed = String::from_str(&env, "KEBBI.MAY-AUG.MM");
        client.submit_reading(&feed, &6000i128); // above threshold
        let tid = client.register_trigger(
            &feed,
            &String::from_str(&env, "LT"),
            &5000i128,
        );
        assert!(!client.evaluate_trigger(&tid));
    }

    #[test]
    fn test_initiate_payout() {
        let (env, client, _admin, _oracle) = setup();
        let feed = String::from_str(&env, "BENUE.APR-JUN.MM");
        client.submit_reading(&feed, &3000i128);
        let tid = client.register_trigger(
            &feed,
            &String::from_str(&env, "LT"),
            &5000i128,
        );
        let beneficiary = Address::generate(&env);
        let pid = client.initiate_payout(&1u64, &tid, &beneficiary, &900_000i128);
        let record = client.get_payout(&pid);
        assert_eq!(record.amount, 900_000);
        assert_eq!(record.status, String::from_str(&env, "EXECUTED"));
    }

    #[test]
    #[should_panic(expected = "trigger condition not met")]
    fn test_payout_blocked_when_condition_not_met() {
        let (env, client, _admin, _oracle) = setup();
        let feed = String::from_str(&env, "TEST.FEED");
        client.submit_reading(&feed, &8000i128); // well above threshold
        let tid = client.register_trigger(
            &feed,
            &String::from_str(&env, "LT"),
            &5000i128,
        );
        let beneficiary = Address::generate(&env);
        client.initiate_payout(&1u64, &tid, &beneficiary, &500_000i128);
    }
}
