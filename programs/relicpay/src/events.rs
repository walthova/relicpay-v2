//! On-chain events, indexed by the frontend via Anchor listeners.

use anchor_lang::prelude::*;

#[event]
pub struct AgreementCreated {
    pub agreement: Pubkey,
    pub buyer: Pubkey,
    pub merchant: Pubkey,
    pub total_price: u64,
    pub installment_count: u8,
    pub installment_amount: u64,
    pub product_id: String,
    pub merchant_name: String,
    pub yield_source: u8, // 0 = Simulated, 1 = KaminoLend
}

#[event]
pub struct InstallmentPaid {
    pub agreement: Pubkey,
    pub buyer: Pubkey,
    pub installment_number: u8,
    pub amount: u64,
    pub yield_accrued_so_far: u64,
}

#[event]
pub struct AgreementCompleted {
    pub agreement: Pubkey,
    pub buyer: Pubkey,
    pub merchant: Pubkey,
    pub total_paid: u64,
    pub yield_earned_by_buyer: u64,
}

#[event]
pub struct AgreementCancelled {
    pub agreement: Pubkey,
    pub buyer: Pubkey,
    pub merchant: Pubkey,
    pub refund_to_buyer: u64,
    pub fee_to_merchant: u64,
}

#[event]
pub struct YieldClaimed {
    pub agreement: Pubkey,
    pub buyer: Pubkey,
    pub yield_amount: u64,
}

#[event]
pub struct AgreementDefaulted {
    pub agreement: Pubkey,
    pub buyer: Pubkey,
    pub paid_installments: u8,
    pub merchant_recovered: u64,
}

#[event]
pub struct MerchantPaid {
    pub agreement: Pubkey,
    pub merchant: Pubkey,
    pub amount: u64,
}

#[event]
pub struct AgreementClosed {
    pub agreement: Pubkey,
    pub buyer: Pubkey,
}

#[event]
pub struct StakePoolInitialized {
    pub pool: Pubkey,
    pub authority: Pubkey,
    pub yield_rate_bps_annual: u16,
}

#[event]
pub struct Staked {
    pub user: Pubkey,
    pub amount: u64,
    pub new_total: u64,
    pub tier: u8,
}

#[event]
pub struct Unstaked {
    pub user: Pubkey,
    pub principal: u64,
    pub yield_paid: u64,
    pub remaining_staked: u64,
    pub tier: u8,
    pub yield_deferred: u64,
}

#[event]
pub struct PoolRateUpdated {
    pub pool: Pubkey,
    pub old_rate_bps: u16,
    pub new_rate_bps: u16,
}

#[event]
pub struct ProtocolConfigInitialized {
    pub config: Pubkey,
    pub authority: Pubkey,
}

#[event]
pub struct ProtocolPauseUpdated {
    pub config: Pubkey,
    pub paused: bool,
}

#[event]
pub struct RiskLimitsUpdated {
    pub config: Pubkey,
    pub max_agreement_deposit: u64,
    pub tvl_cap: u64,
}

#[event]
pub struct KaminoConfigInitialized {
    pub config: Pubkey,
    pub authority: Pubkey,
}

#[event]
pub struct KaminoConfigUpdated {
    pub config: Pubkey,
    pub enabled: bool,
    pub reserve: Pubkey,
}

// ── v2.1: Kamino CPI proof-of-concept (kamino_probe.rs) ──

#[event]
pub struct KaminoDepositProbeSucceeded {
    pub agreement: Pubkey,
    pub amount: u64,
}

#[event]
pub struct KaminoDepositProbeFallback {
    pub agreement: Pubkey,
    pub amount: u64,
}

#[event]
pub struct KaminoRedeemProbeSucceeded {
    pub agreement: Pubkey,
    pub amount: u64,
}

#[event]
pub struct KaminoRedeemProbeFallback {
    pub agreement: Pubkey,
    pub amount: u64,
}

// ── Agent BNPL (agent_mandate.rs) ──

#[event]
pub struct AgentMandateSet {
    pub mandate: Pubkey,
    pub owner: Pubkey,
    pub agent: Pubkey,
    pub per_purchase_cap: u64,
    pub period_cap: u64,
    pub delegated_allowance: u64,
}

#[event]
pub struct AgentMandateRevoked {
    pub mandate: Pubkey,
    pub owner: Pubkey,
    pub agent: Pubkey,
}

/// The on-chain audit record of every agent purchase.
#[event]
pub struct AgentPurchase {
    pub mandate: Pubkey,
    pub agreement: Pubkey,
    pub owner: Pubkey,
    pub agent: Pubkey,
    pub merchant: Pubkey,
    pub total_price: u64,
    pub owner_cosigned: bool,
    pub period_spent: u64,
}

// Lending-pool liquidity providers

#[event]
pub struct LendingPoolFunded {
    pub lending_pool: Pubkey,
    pub lender: Pubkey,
    pub amount: u64,
    pub shares_minted: u64,
    pub total_shares: u64,
    pub total_liquidity: u64,
}

#[event]
pub struct LendingPoolWithdrawn {
    pub lending_pool: Pubkey,
    pub lender: Pubkey,
    pub amount: u64,
    pub shares_burned: u64,
    pub total_shares: u64,
    pub total_liquidity: u64,
}

// Lending-pool security guards and authority rotation

#[event]
pub struct CreditPauseUpdated {
    pub config: Pubkey,
    /// Signing authority or guardian.
    pub authority: Pubkey,
    pub paused: bool,
}

#[event]
pub struct LendingPoolGuardsUpdated {
    pub lending_pool: Pubkey,
    pub authority: Pubkey,
    pub max_draw_amount: u64,
    pub max_utilization_bps: u16,
    pub min_draw_slot_gap: u64,
}

#[event]
pub struct CreditAuthorityProposed {
    pub config: Pubkey,
    pub current_authority: Pubkey,
    pub pending_authority: Option<Pubkey>,
}

#[event]
pub struct CreditAuthorityRotated {
    pub config: Pubkey,
    pub old_authority: Pubkey,
    pub new_authority: Pubkey,
    pub authority_epoch: u64,
}

#[event]
pub struct CreditGuardianProposed {
    pub config: Pubkey,
    pub current_guardian: Pubkey,
    pub pending_guardian: Option<Pubkey>,
}

#[event]
pub struct CreditGuardianRotated {
    pub config: Pubkey,
    pub old_guardian: Pubkey,
    pub new_guardian: Pubkey,
    pub guardian_epoch: u64,
}

#[event]
pub struct LendingPoolAuthorityProposed {
    pub lending_pool: Pubkey,
    pub current_authority: Pubkey,
    pub pending_authority: Option<Pubkey>,
}

#[event]
pub struct LendingPoolAuthorityRotated {
    pub lending_pool: Pubkey,
    pub old_authority: Pubkey,
    pub new_authority: Pubkey,
    pub authority_epoch: u64,
}
