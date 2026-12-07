#![no_std]
use soroban_sdk::{
    contract, contractimpl, contracttype, symbol_short,
    Address, Env, Map, Symbol,
};

// ── Storage keys ──────────────────────────────────────────────────────────────
const ADMIN: Symbol = symbol_short!("ADMIN");
const CAP_RATIO: Symbol = symbol_short!("CAP_RATIO");  // min solvency bps
const LOCKED: Symbol = symbol_short!("LOCKED");        // total locked for active policies

// ── Data types ────────────────────────────────────────────────────────────────

/// A depositor's ledger entry.
#[contracttype]
#[derive(Clone)]
pub struct Deposit {
    pub depositor: Address,
    pub amount: i128,
    pub deposited_at: u64,
}

/// Solvency snapshot returned to callers.
#[contracttype]
#[derive(Clone)]
pub struct SolvencyReport {
    pub total_deposited: i128,
    pub total_locked: i128,
    pub free_capital: i128,
    /// Ratio of free capital to locked liability, in basis-points (10000 = 100%).
    pub solvency_ratio_bps: i128,
    pub is_solvent: bool,
}

// ── Storage helpers ───────────────────────────────────────────────────────────

fn get_deposits(env: &Env) -> Map<Address, Deposit> {
    env.storage()
        .persistent()
        .get(&symbol_short!("DEPS"))
        .unwrap_or(Map::new(env))
}

fn set_deposits(env: &Env, map: &Map<Address, Deposit>) {
    env.storage().persistent().set(&symbol_short!("DEPS"), map);
}

fn get_total(env: &Env) -> i128 {
    env.storage()
        .persistent()
        .get(&symbol_short!("TOTAL"))
        .unwrap_or(0i128)
}

fn set_total(env: &Env, v: i128) {
    env.storage().persistent().set(&symbol_short!("TOTAL"), &v);
}

fn get_locked(env: &Env) -> i128 {
    env.storage().instance().get(&LOCKED).unwrap_or(0i128)
}

fn set_locked(env: &Env, v: i128) {
    env.storage().instance().set(&LOCKED, &v);
}

fn min_ratio(env: &Env) -> i128 {
    env.storage().instance().get(&CAP_RATIO).unwrap_or(15_000i128)
}

// ── Contract ──────────────────────────────────────────────────────────────────

#[contract]
pub struct RiskPool;

#[contractimpl]
impl RiskPool {
    // ── Admin ─────────────────────────────────────────────────────────────

    /// `min_solvency_bps`: minimum free-capital / locked ratio in bps.
    /// Default 15000 (150 %). Must be >= 10000 (100 %).
    pub fn initialize(env: Env, admin: Address, min_solvency_bps: i128) {
        if env.storage().instance().has(&ADMIN) {
            panic!("already initialized");
        }
        admin.require_auth();
        if min_solvency_bps < 10_000 {
            panic!("min_solvency_bps must be >= 10000");
        }
        env.storage().instance().set(&ADMIN, &admin);
        env.storage().instance().set(&CAP_RATIO, &min_solvency_bps);
    }

    pub fn set_min_solvency(env: Env, min_solvency_bps: i128) {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();
        if min_solvency_bps < 10_000 {
            panic!("min_solvency_bps must be >= 10000");
        }
        env.storage().instance().set(&CAP_RATIO, &min_solvency_bps);
    }

    pub fn get_admin(env: Env) -> Address {
        env.storage().instance().get(&ADMIN).expect("not initialized")
    }

    // ── Deposits ──────────────────────────────────────────────────────────

    /// Record a capital deposit for `depositor`. Actual token transfer is
    /// expected to have occurred before this call (the backend/oracle layer
    /// confirms the on-chain balance before invoking).
    pub fn deposit(env: Env, depositor: Address, amount: i128) {
        depositor.require_auth();
        if amount <= 0 {
            panic!("amount must be positive");
        }

        let mut deps = get_deposits(&env);
        let existing = deps
            .get(depositor.clone())
            .map(|d| d.amount)
            .unwrap_or(0);
        let entry = Deposit {
            depositor: depositor.clone(),
            amount: existing + amount,
            deposited_at: env.ledger().timestamp(),
        };
        deps.set(depositor, entry);
        set_deposits(&env, &deps);
        set_total(&env, get_total(&env) + amount);
    }

    /// Withdraw capital. Rejected if it would breach the solvency guardrail.
    pub fn withdraw(env: Env, depositor: Address, amount: i128) {
        depositor.require_auth();
        if amount <= 0 {
            panic!("amount must be positive");
        }

        let mut deps = get_deposits(&env);
        let entry = deps.get(depositor.clone()).expect("no deposit found");
        if entry.amount < amount {
            panic!("insufficient balance");
        }

        // Solvency check: would the remaining free capital still cover locked?
        let total_after = get_total(&env) - amount;
        let locked = get_locked(&env);
        let free_after = total_after - locked;
        if locked > 0 {
            let ratio_after = (free_after * 10_000) / locked;
            if ratio_after < min_ratio(&env) {
                panic!("withdrawal would breach solvency guardrail");
            }
        }

        let updated = Deposit {
            depositor: depositor.clone(),
            amount: entry.amount - amount,
            deposited_at: entry.deposited_at,
        };
        deps.set(depositor, updated);
        set_deposits(&env, &deps);
        set_total(&env, get_total(&env) - amount);
    }

    pub fn get_deposit(env: Env, depositor: Address) -> Deposit {
        get_deposits(&env).get(depositor).expect("no deposit found")
    }

    pub fn total_deposited(env: Env) -> i128 {
        get_total(&env)
    }

    // ── Locking (called by payout-engine) ────────────────────────────────

    /// Lock capital against an active policy's potential payout.
    /// Only the admin (payout-engine proxy) may call this.
    pub fn lock_capital(env: Env, amount: i128) {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();
        if amount <= 0 {
            panic!("amount must be positive");
        }
        let total = get_total(&env);
        let new_locked = get_locked(&env) + amount;
        if new_locked > total {
            panic!("insufficient pool capital to lock");
        }
        set_locked(&env, new_locked);
    }

    /// Release a lock (policy expired or cancelled).
    pub fn unlock_capital(env: Env, amount: i128) {
        let admin: Address = env.storage().instance().get(&ADMIN).expect("not initialized");
        admin.require_auth();
        let locked = get_locked(&env);
        if amount > locked {
            panic!("unlock amount exceeds locked capital");
        }
        set_locked(&env, locked - amount);
    }

    // ── Solvency ──────────────────────────────────────────────────────────

    pub fn solvency_report(env: Env) -> SolvencyReport {
        let total = get_total(&env);
        let locked = get_locked(&env);
        let free = total - locked;
        let ratio = if locked == 0 {
            i128::MAX // no liabilities → infinitely solvent
        } else {
            (free * 10_000) / locked
        };
        let is_solvent = locked == 0 || ratio >= min_ratio(&env);
        SolvencyReport {
            total_deposited: total,
            total_locked: locked,
            free_capital: free,
            solvency_ratio_bps: if locked == 0 { 0 } else { ratio },
            is_solvent,
        }
    }

    pub fn is_solvent(env: Env) -> bool {
        RiskPool::solvency_report(env).is_solvent
    }

    pub fn version(_env: Env) -> u32 {
        2
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use soroban_sdk::{testutils::Address as _, Address, Env};

    fn setup() -> (Env, RiskPoolClient<'static>, Address) {
        let env = Env::default();
        env.mock_all_auths();
        let cid = env.register_contract(None, RiskPool);
        let client = RiskPoolClient::new(&env, &cid);
        let admin = Address::generate(&env);
        client.initialize(&admin, &15_000i128);
        (env, client, admin)
    }

    #[test]
    fn test_deposit_and_total() {
        let (env, client, _) = setup();
        let dep = Address::generate(&env);
        client.deposit(&dep, &1_000_000i128);
        assert_eq!(client.total_deposited(), 1_000_000);
        assert_eq!(client.get_deposit(&dep).amount, 1_000_000);
    }

    #[test]
    fn test_solvency_no_liabilities() {
        let (env, client, _) = setup();
        let dep = Address::generate(&env);
        client.deposit(&dep, &5_000_000i128);
        assert!(client.is_solvent());
    }

    #[test]
    fn test_lock_and_solvency() {
        let (env, client, _) = setup();
        let dep = Address::generate(&env);
        client.deposit(&dep, &10_000_000i128);
        // Lock 5M → free=5M, locked=5M → ratio=10000 bps (100%), below 15000 guardrail
        client.lock_capital(&5_000_000i128);
        assert!(!client.is_solvent());
        // Add more capital
        let dep2 = Address::generate(&env);
        client.deposit(&dep2, &10_000_000i128);
        // Now free=15M, locked=5M → ratio=30000 bps → solvent
        assert!(client.is_solvent());
    }

    #[test]
    #[should_panic(expected = "withdrawal would breach solvency guardrail")]
    fn test_withdraw_blocked_by_solvency() {
        let (env, client, _) = setup();
        let dep = Address::generate(&env);
        client.deposit(&dep, &10_000_000i128);
        client.lock_capital(&5_000_000i128);
        // free would become 0 after withdraw 10M → breach
        client.withdraw(&dep, &9_000_000i128);
    }
}
