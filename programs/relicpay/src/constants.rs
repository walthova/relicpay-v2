//! Protocol-wide constants. Economics here must stay in sync with the
//! whitepaper and the browser extension's tier table.

/// PDA seeds
pub const SEED_AGREEMENT: &[u8] = b"agreement";
pub const SEED_ESCROW: &[u8] = b"escrow";
pub const SEED_STAKE_POOL: &[u8] = b"stake_pool";
pub const SEED_POOL_VAULT: &[u8] = b"pool_vault";
pub const SEED_USER_STAKE: &[u8] = b"user_stake";
pub const SEED_PROTOCOL_CONFIG: &[u8] = b"protocol_config";
pub const SEED_KAMINO_CONFIG: &[u8] = b"kamino_config";
pub const SEED_KAMINO_COLLATERAL: &[u8] = b"kamino_collateral";
pub const SEED_AGENT_MANDATE: &[u8] = b"agent_mandate";
pub const SEED_MANDATE_GENERATION: &[u8] = b"mandate_generation";
pub const SEED_CREDIT_CONFIG: &[u8] = b"credit_config";
pub const SEED_CREDIT_LINE: &[u8] = b"credit_line";
pub const SEED_CREDIT_DRAW: &[u8] = b"credit_draw";
pub const SEED_LENDING_POOL: &[u8] = b"lending_pool";
pub const SEED_LENDING_VAULT: &[u8] = b"lending_vault";
pub const SEED_LENDER_POSITION: &[u8] = b"lender_position";
pub const SEED_COLLATERAL_STRATEGY: &[u8] = b"collateral_strategy";
pub const SEED_STRATEGY_COLLATERAL_VAULT: &[u8] = b"strategy_collateral_vault";

/// Installment bounds
pub const MIN_INSTALLMENTS: u8 = 2;
pub const MAX_INSTALLMENTS: u8 = 12;

/// Solana's maximum byte length for a single PDA seed.
pub const MAX_PRODUCT_ID_LEN: usize = 32;
pub const MAX_MERCHANT_NAME_LEN: usize = 64;

/// Buyer cancellation fee paid to the merchant: 10%
pub const CANCEL_FEE_BPS: u64 = 1_000;

/// Grace period past a missed due date before anyone may trigger default
pub const GRACE_PERIOD_SECONDS: i64 = 7 * 24 * 60 * 60;

/// Legacy simulated demo rate required by the frozen v1 characterization suite.
/// The pool authority can set the simulation rate explicitly via `update_pool_rate`.
pub const DEFAULT_YIELD_RATE_BPS: u16 = 300;

/// Safety cap on the stake pool's simulated rate, in basis points.
pub const MAX_YIELD_RATE_BPS: u16 = 2_000;

/// Yield math denominators
pub const BPS_DIVISOR: u128 = 10_000;
pub const SECONDS_PER_YEAR: u128 = 31_536_000;

/// Discount tier thresholds (USDC, 6 decimals).
/// Tier bps → browser extension price reduction: 0 / 50 / 100 / 200 / 300
pub const TIER_1_MIN: u64 = 10_000_000; //  $10 → 0.5% off
pub const TIER_2_MIN: u64 = 50_000_000; //  $50 → 1.0% off
pub const TIER_3_MIN: u64 = 200_000_000; // $200 → 2.0% off
pub const TIER_4_MIN: u64 = 500_000_000; // $500 → 3.0% off

/// Agent BNPL: most merchants an owner can allow-list on one mandate.
/// Every mandate must name at least one approved merchant.
pub const MAX_MANDATE_MERCHANTS: usize = 8;

/// Agent BNPL: most in-window commitments a mandate stores for the rolling
/// period cap. `max_purchases_per_period` cannot exceed this, so the log
/// always has room for every purchase the count cap still allows.
pub const MAX_MANDATE_WINDOW_PURCHASES: usize = 64;

/// Hard protocol ceiling on agent credit-line loan-to-value (80% = 8,000 bps).
pub const MAX_LTV_BPS: u16 = 8_000;
