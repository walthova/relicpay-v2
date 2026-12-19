use anchor_lang::prelude::*;

pub mod constants;
pub mod credit;
pub mod errors;
pub mod events;
pub mod instructions;
pub mod math;
pub mod state;
mod strategy;

use instructions::*;

declare_id!("5GPVYpyzdosbzWcdttcCdziJVqUCCARf98J857C3T6Gi");

// ─── RELIC PAY v2 — Decentralized BNPL on Solana ─────────────────────────────
//
// Ground-up rebuild of the v1 contract. Behavior-compatible with the v1
// interface (same instructions and PDAs) and verified by
// the v1 characterization test suite, plus:
//
//   - Modular layout: state / errors / events / math / one file per instruction
//   - Checked arithmetic everywhere (MathOverflow instead of silent saturation)
//   - merchant_withdrawn flag blocks any double-withdraw path
//   - close_agreement: reclaim rent from settled agreements + empty escrows
//   - update_pool_rate: pool authority can tune the capped simulated demo rate
//
// ROLES:
//   BUYER    — buys today and pays over time
//   MERCHANT — paid in full automatically when the buyer completes payments
//   STAKER   — deposits USDC to unlock browser extension discount tiers
//   AGENT    — an AI agent buying for its owner inside an AgentMandate
//
// YIELD ENGINE:
//   Demo yield is simulated. Stake rewards are paid only from vault surplus.
//   The Kamino escrow adapter is separate from the stake pool; a stake yield
//   adapter and the yield agent are in development.

#[program]
pub mod relicpay {
    use super::*;

    pub fn create_agreement(
        ctx: Context<CreateAgreement>,
        total_price: u64,
        installment_count: u8,
        interval_seconds: i64,
        product_id: String,
        merchant_name: String,
    ) -> Result<()> {
        instructions::create_agreement::handler(
            ctx,
            total_price,
            installment_count,
            interval_seconds,
            product_id,
            merchant_name,
        )
    }

    pub fn pay_installment(ctx: Context<PayInstallment>) -> Result<()> {
        instructions::pay_installment::handler(ctx)
    }

    pub fn cancel_agreement(ctx: Context<CancelAgreement>) -> Result<()> {
        instructions::cancel_agreement::handler(ctx)
    }

    pub fn merchant_withdraw(ctx: Context<MerchantWithdraw>) -> Result<()> {
        instructions::merchant_withdraw::handler(ctx)
    }

    pub fn claim_yield(ctx: Context<ClaimYield>) -> Result<()> {
        instructions::claim_yield::handler(ctx)
    }

    pub fn trigger_default(ctx: Context<TriggerDefault>) -> Result<()> {
        instructions::trigger_default::handler(ctx)
    }

    /// v2: reclaim rent from a settled agreement (Completed/Cancelled/Defaulted).
    pub fn close_agreement(ctx: Context<CloseAgreement>) -> Result<()> {
        instructions::close_agreement::handler(ctx)
    }

    pub fn init_stake_pool(ctx: Context<InitStakePool>) -> Result<()> {
        instructions::init_stake_pool::handler(ctx)
    }

    pub fn stake_usdc(ctx: Context<StakeUsdc>, amount: u64) -> Result<()> {
        instructions::stake_usdc::handler(ctx, amount)
    }

    pub fn unstake_usdc(ctx: Context<UnstakeUsdc>, amount: u64) -> Result<()> {
        instructions::unstake_usdc::handler(ctx, amount)
    }

    /// Stake pool authority sets the capped simulated demo rate.
    pub fn update_pool_rate(ctx: Context<UpdatePoolRate>, new_rate_bps: u16) -> Result<()> {
        instructions::update_pool_rate::handler(ctx, new_rate_bps)
    }

    // ── v2.1: protocol-wide risk controls (ahead of real Kamino CPI yield) ──

    /// Creates the singleton ProtocolConfig PDA. Caller becomes governance authority.
    pub fn init_protocol_config(ctx: Context<InitProtocolConfig>) -> Result<()> {
        instructions::protocol_config::init_handler(ctx)
    }

    /// Governance-only emergency stop switch.
    pub fn set_protocol_paused(ctx: Context<SetProtocolPaused>, paused: bool) -> Result<()> {
        instructions::protocol_config::set_paused_handler(ctx, paused)
    }

    /// Governance-only per-agreement deposit cap and protocol-wide TVL cap.
    /// A value of 0 means unlimited.
    pub fn update_risk_limits(
        ctx: Context<UpdateRiskLimits>,
        max_agreement_deposit: u64,
        tvl_cap: u64,
    ) -> Result<()> {
        instructions::protocol_config::update_risk_limits_handler(
            ctx,
            max_agreement_deposit,
            tvl_cap,
        )
    }

    // ── v2.1: KaminoConfig — landing pad for real Kamino Lend CPI ──
    // (DEVELOPMENT_PLAN.md v2.1 items 1-3; see
    // docs/design/KAMINO_CPI_INTEGRATION.md). No instruction reads this
    // config yet — `enabled` defaults to false, so every existing code path
    // is unaffected until the CPI call itself is wired in a future session.

    /// Creates the singleton KaminoConfig PDA. Caller becomes governance authority.
    pub fn init_kamino_config(ctx: Context<InitKaminoConfig>) -> Result<()> {
        instructions::kamino_config::init_kamino_config_handler(ctx)
    }

    /// Governance-only: sets the target Kamino reserve/market accounts and
    /// the master enable switch. All-zero pubkeys + enabled=false (the
    /// post-init default) is always safe — no CPI is attempted.
    #[allow(clippy::too_many_arguments)]
    pub fn set_kamino_config(
        ctx: Context<SetKaminoConfig>,
        enabled: bool,
        kamino_program: Pubkey,
        lending_market: Pubkey,
        lending_market_authority: Pubkey,
        reserve: Pubkey,
        reserve_liquidity_supply: Pubkey,
        reserve_collateral_mint: Pubkey,
    ) -> Result<()> {
        instructions::kamino_config::set_kamino_config_handler(
            ctx,
            enabled,
            kamino_program,
            lending_market,
            lending_market_authority,
            reserve,
            reserve_liquidity_supply,
            reserve_collateral_mint,
        )
    }

    // ── v2.1: Kamino CPI proof-of-concept ──
    // Proves the manual-CPI + fallback-on-failure mechanics end to end
    // against a local mock Kamino program (see `instructions/kamino_probe.rs`
    // and `docs/design/KAMINO_CPI_INTEGRATION.md`). NOT wired into
    // create_agreement/pay_installment/merchant_withdraw — deliberately a
    // standalone probe; see kamino_probe.rs module doc for why.

    /// Moves USDC already sitting in an agreement's escrow into a Kamino
    /// (or mock-Kamino) reserve. Never fails the transaction on a CPI
    /// error — emits a fallback event instead.
    pub fn kamino_probe_deposit(ctx: Context<KaminoProbeDeposit>, amount: u64) -> Result<()> {
        instructions::kamino_probe::probe_deposit_handler(ctx, amount)
    }

    /// Redeems kTokens held by an agreement's escrow back into USDC.
    pub fn kamino_probe_redeem(ctx: Context<KaminoProbeRedeem>, amount: u64) -> Result<()> {
        instructions::kamino_probe::probe_redeem_handler(ctx, amount)
    }

    /// v2.1: single-transaction, Kamino-aware `merchant_withdraw`. If
    /// `escrow_usdc` alone doesn't cover `total_price`, redeems just enough
    /// `escrow_kamino_collateral` first (same CPI path as
    /// `kamino_probe_redeem`), then pays the merchant — collapsing the
    /// previous two-transaction "crank, then withdraw" flow into one. Purely
    /// additive: `merchant_withdraw` is untouched, and this degrades to the
    /// same behavior when an agreement never touched Kamino. See
    /// `merchant_withdraw_reconciled.rs`.
    pub fn merchant_withdraw_reconciled(ctx: Context<MerchantWithdrawReconciled>) -> Result<()> {
        instructions::merchant_withdraw_reconciled::handler(ctx)
    }

    /// v2.1: single-transaction, Kamino-aware `cancel_agreement`. Redeems the
    /// full `escrow_kamino_collateral` balance (if any) back into
    /// `escrow_usdc` first, then runs the same fee/refund split
    /// `cancel_agreement` does — so a buyer never needs to know a separate
    /// `kamino_probe_redeem` crank exists before they can cancel cleanly.
    /// Purely additive: `cancel_agreement` is untouched, and this degrades to
    /// the same behavior when an agreement never touched Kamino. See
    /// `cancel_agreement_reconciled.rs`.
    pub fn cancel_agreement_reconciled(ctx: Context<CancelAgreementReconciled>) -> Result<()> {
        instructions::cancel_agreement_reconciled::handler(ctx)
    }

    /// v2.1: `create_agreement` plus an inline Kamino deposit of the first
    /// installment (same fallback rules as `pay_installment_kamino`).
    /// Purely additive; see `create_agreement_kamino.rs`.
    pub fn create_agreement_kamino(
        ctx: Context<CreateAgreementKamino>,
        total_price: u64,
        installment_count: u8,
        interval_seconds: i64,
        product_id: String,
        merchant_name: String,
    ) -> Result<()> {
        instructions::create_agreement_kamino::handler(
            ctx,
            total_price,
            installment_count,
            interval_seconds,
            product_id,
            merchant_name,
        )
    }

    /// v2.1: `pay_installment` plus an inline Kamino deposit of the
    /// installment into the governance-approved reserve (falls back to raw
    /// USDC if Kamino is disabled or the reserve is paused). Purely
    /// additive; see `pay_installment_kamino.rs`.
    pub fn pay_installment_kamino(ctx: Context<PayInstallmentKamino>) -> Result<()> {
        instructions::pay_installment_kamino::handler(ctx)
    }

    /// v2.1: single-transaction, Kamino-aware `trigger_default`. Redeems the
    /// full `escrow_kamino_collateral` balance (if any) back into
    /// `escrow_usdc` first, then runs the same full-recovery transfer
    /// `trigger_default` does — so a liquidator/bot never needs to know a
    /// separate `kamino_probe_redeem` crank exists before it can recover a
    /// defaulted agreement's full value. Purely additive: `trigger_default`
    /// is untouched, and this degrades to the same behavior when an
    /// agreement never touched Kamino. See `trigger_default_reconciled.rs`.
    pub fn trigger_default_reconciled(ctx: Context<TriggerDefaultReconciled>) -> Result<()> {
        instructions::trigger_default_reconciled::handler(ctx)
    }

    // ── Agent BNPL: owner-set agent spending mandates (agent_mandate.rs) ──

    /// Owner lets one agent buy on their behalf inside `limits`, and
    /// delegates a bounded USDC allowance to the mandate PDA.
    pub fn create_agent_mandate(
        ctx: Context<CreateAgentMandate>,
        limits: MandateLimits,
    ) -> Result<()> {
        instructions::agent_mandate::create_handler(ctx, limits)
    }

    /// Owner changes an active mandate's limits and allowance.
    pub fn update_agent_mandate(
        ctx: Context<UpdateAgentMandate>,
        limits: MandateLimits,
    ) -> Result<()> {
        instructions::agent_mandate::update_handler(ctx, limits)
    }

    /// One-tap revoke: kills the mandate and pulls back the allowance.
    pub fn revoke_agent_mandate(ctx: Context<RevokeAgentMandate>) -> Result<()> {
        instructions::agent_mandate::revoke_handler(ctx)
    }

    /// Reclaims rent from a revoked mandate.
    pub fn close_agent_mandate(ctx: Context<CloseAgentMandate>) -> Result<()> {
        instructions::agent_mandate::close_handler(ctx)
    }

    pub fn open_agent_channel(
        ctx: Context<OpenAgentChannel>,
        amount: u64,
        salt: u64,
        open_slot: u64,
    ) -> Result<()> {
        instructions::agent_payment_channel::open(ctx, amount, salt, open_slot)
    }

    pub fn top_up_agent_channel(ctx: Context<TopUpAgentChannel>, amount: u64) -> Result<()> {
        instructions::agent_payment_channel::top_up(ctx, amount)
    }

    pub fn release_agent_channel_tvl(ctx: Context<ReleaseAgentChannelTvl>) -> Result<()> {
        instructions::agent_payment_channel::release_tvl(ctx)
    }

    pub fn request_agent_channel_close(ctx: Context<RequestAgentChannelClose>) -> Result<()> {
        instructions::agent_payment_channel::request_close(ctx)
    }

    pub fn recover_agent_channel_refund(ctx: Context<RecoverAgentChannelRefund>) -> Result<()> {
        instructions::agent_payment_channel::recover_refund(ctx)
    }

    /// The agent opens a BNPL agreement for its owner, inside the mandate.
    pub fn agent_create_agreement(
        ctx: Context<AgentCreateAgreement>,
        total_price: u64,
        installment_count: u8,
        interval_seconds: i64,
        product_id: String,
        merchant_name: String,
    ) -> Result<()> {
        instructions::agent_mandate::agent_purchase_handler(
            ctx,
            total_price,
            installment_count,
            interval_seconds,
            product_id,
            merchant_name,
        )
    }

    pub fn init_credit_config(ctx: Context<InitCreditConfig>) -> Result<()> {
        instructions::init_credit_config::init_credit_config_handler(ctx)
    }

    pub fn init_collateral_strategy(
        ctx: Context<InitCollateralStrategy>,
        allocator: Pubkey,
        max_deployed_bps: u16,
        min_liquid_buffer: u64,
    ) -> Result<()> {
        instructions::init_collateral_strategy::init_collateral_strategy_handler(
            ctx,
            allocator,
            max_deployed_bps,
            min_liquid_buffer,
        )
    }

    pub fn deploy_collateral(ctx: Context<DeployCollateral>, amount: u64) -> Result<()> {
        instructions::deploy_collateral::deploy_collateral_handler(ctx, amount)
    }

    pub fn recall_collateral(ctx: Context<RecallCollateral>, amount: u64) -> Result<()> {
        instructions::recall_collateral::recall_collateral_handler(ctx, amount)
    }

    pub fn acknowledge_strategy_loss(ctx: Context<AcknowledgeStrategyLoss>) -> Result<()> {
        instructions::acknowledge_strategy_loss::acknowledge_strategy_loss_handler(ctx)
    }

    pub fn update_strategy_limits(
        ctx: Context<UpdateStrategyLimits>,
        max_deployed_bps: u16,
        min_liquid_buffer: u64,
        deploy_paused: bool,
    ) -> Result<()> {
        instructions::update_strategy_limits::update_strategy_limits_handler(
            ctx,
            max_deployed_bps,
            min_liquid_buffer,
            deploy_paused,
        )
    }

    pub fn propose_strategy_allocator(
        ctx: Context<ProposeStrategyAllocator>,
        new_allocator: Option<Pubkey>,
    ) -> Result<()> {
        instructions::propose_strategy_allocator::propose_strategy_allocator_handler(
            ctx,
            new_allocator,
        )
    }

    pub fn accept_strategy_allocator(ctx: Context<AcceptStrategyAllocator>) -> Result<()> {
        instructions::accept_strategy_allocator::accept_strategy_allocator_handler(ctx)
    }

    pub fn update_credit_config(
        ctx: Context<UpdateCreditConfig>,
        ltv_bps: u16,
        paused: bool,
    ) -> Result<()> {
        instructions::update_credit_config::update_credit_config_handler(ctx, ltv_bps, paused)
    }

    pub fn init_lending_pool(ctx: Context<InitLendingPool>) -> Result<()> {
        instructions::init_lending_pool::init_lending_pool_handler(ctx)
    }

    pub fn fund_lending_pool(ctx: Context<FundLendingPool>, amount: u64) -> Result<()> {
        instructions::fund_lending_pool::fund_lending_pool_handler(ctx, amount)
    }

    pub fn withdraw_lending_pool(ctx: Context<WithdrawLendingPool>, amount: u64) -> Result<()> {
        instructions::withdraw_lending_pool::withdraw_lending_pool_handler(ctx, amount)
    }

    pub fn authorize_agent_credit(
        ctx: Context<AuthorizeAgentCredit>,
        expected_generation: u64,
    ) -> Result<()> {
        instructions::authorize_agent_credit::authorize_agent_credit_handler(
            ctx,
            expected_generation,
        )
    }

    pub fn agent_draw_credit(
        ctx: Context<AgentDrawCredit>,
        principal: u64,
        installment_count: u8,
        interval_seconds: i64,
        product_id: String,
    ) -> Result<()> {
        instructions::agent_draw_credit::handler(
            ctx,
            principal,
            installment_count,
            interval_seconds,
            product_id,
        )
    }

    pub fn repay_credit_draw(ctx: Context<RepayCreditDraw>, payment: u64) -> Result<()> {
        instructions::repay_credit_draw::handler(ctx, payment)
    }

    pub fn close_credit_draw(ctx: Context<CloseCreditDraw>) -> Result<()> {
        instructions::close_credit_draw::close_credit_draw_handler(ctx)
    }

    pub fn freeze_credit_default(ctx: Context<FreezeCreditDefault>) -> Result<()> {
        instructions::freeze_credit_default::freeze_handler(ctx)
    }

    pub fn settle_credit_default(ctx: Context<SettleCreditDefault>) -> Result<()> {
        instructions::settle_credit_default::settle_handler(ctx)
    }

    pub fn set_credit_paused(ctx: Context<SetCreditPaused>, paused: bool) -> Result<()> {
        instructions::set_credit_paused::set_credit_paused_handler(ctx, paused)
    }

    pub fn update_lending_pool_guards(
        ctx: Context<UpdateLendingPoolGuards>,
        max_draw_amount: u64,
        max_utilization_bps: u16,
        min_draw_slot_gap: u64,
    ) -> Result<()> {
        instructions::update_lending_pool_guards::update_lending_pool_guards_handler(
            ctx,
            max_draw_amount,
            max_utilization_bps,
            min_draw_slot_gap,
        )
    }

    pub fn propose_credit_authority(
        ctx: Context<ProposeCreditAuthority>,
        new_authority: Option<Pubkey>,
    ) -> Result<()> {
        instructions::propose_credit_authority::propose_credit_authority_handler(ctx, new_authority)
    }

    pub fn accept_credit_authority(ctx: Context<AcceptCreditAuthority>) -> Result<()> {
        instructions::accept_credit_authority::accept_credit_authority_handler(ctx)
    }

    pub fn propose_credit_guardian(
        ctx: Context<ProposeCreditGuardian>,
        new_guardian: Option<Pubkey>,
    ) -> Result<()> {
        instructions::propose_credit_guardian::propose_credit_guardian_handler(ctx, new_guardian)
    }

    pub fn accept_credit_guardian(ctx: Context<AcceptCreditGuardian>) -> Result<()> {
        instructions::accept_credit_guardian::accept_credit_guardian_handler(ctx)
    }

    pub fn propose_lending_pool_authority(
        ctx: Context<ProposeLendingPoolAuthority>,
        new_authority: Option<Pubkey>,
    ) -> Result<()> {
        instructions::propose_lending_pool_authority::propose_lending_pool_authority_handler(
            ctx,
            new_authority,
        )
    }

    pub fn accept_lending_pool_authority(ctx: Context<AcceptLendingPoolAuthority>) -> Result<()> {
        instructions::accept_lending_pool_authority::accept_lending_pool_authority_handler(ctx)
    }
}
