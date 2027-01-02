//! Agent BNPL: an owner lets an AI agent buy now, pay later on their behalf,
//! inside limits the owner sets, with the owner keeping their own keys.
//!
//! ON-CHAIN SHAPE:
//!   - `AgentMandate` PDA (seeds: "agent_mandate" + owner + agent) records
//!     the limits and a bounded log of commitments still inside the rolling
//!     spending window.
//!   - The owner's USDC account delegates a bounded SPL allowance to the
//!     mandate PDA. Funds never leave the owner's wallet until the agent
//!     actually buys. Revoke accepts any owner token account and clears its
//!     allowance only if its delegate still points at this mandate.
//!   - `agent_create_agreement` opens an ordinary `BnplAgreement` with
//!     `buyer = owner`, so pay_installment / cancel / default / close all
//!     work unchanged and stay in the owner's hands.
//!
//! LIMITS ENFORCED ON EVERY AGENT PURCHASE:
//!   per-purchase cap, rolling period cap (on the full `total_price` the owner
//!   is committing to, not just the first installment), purchases per rolling
//!   window, approved merchants, expiry, and an owner co-sign above a threshold.
//!   A commitment counts until `period_seconds` have elapsed since it was
//!   recorded, so spending the cap at the end of a window cannot reopen a
//!   second full cap at the next boundary.
//!
//! Each mandate is permanently bound to one owner USDC account. An SPL token
//! account has a single delegate, so a second mandate on the same account
//! replaces the first one's allowance.

use anchor_lang::prelude::*;
use anchor_lang::solana_program::program_option::COption;
use anchor_spl::token::{self, Approve, Revoke, Token, TokenAccount, Transfer};

use super::authorize_agent_credit::initialize_credit_generation;
use crate::constants::*;
use crate::errors::RelicPayError;
use crate::events::{AgentMandateRevoked, AgentMandateSet, AgentPurchase};
use crate::instructions::create_agreement::{
    finish_agreement, init_agreement, AgreementParams, ProductIdSeed,
};
use crate::state::{AgentMandate, BnplAgreement, MandateCommitment, MandateGeneration};

/// Owner-chosen limits, shared by create and update.
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct MandateLimits {
    pub per_purchase_cap: u64,
    pub period_cap: u64,
    pub period_seconds: i64,
    pub max_purchases_per_period: u16,
    pub approval_threshold: u64,
    pub expires_at: i64,
    pub delegated_allowance: u64,
    pub allowed_merchants: Vec<Pubkey>,
}

fn validate(limits: &MandateLimits, now: i64) -> Result<()> {
    require!(
        limits.per_purchase_cap > 0
            && limits.period_cap >= limits.per_purchase_cap
            && limits.period_seconds > 0
            && limits.max_purchases_per_period > 0
            && (limits.max_purchases_per_period as usize) <= MAX_MANDATE_WINDOW_PURCHASES
            && limits.delegated_allowance > 0
            && !limits.allowed_merchants.is_empty()
            && limits.allowed_merchants.len() <= MAX_MANDATE_MERCHANTS
            && (limits.expires_at == 0 || limits.expires_at > now),
        RelicPayError::InvalidMandate
    );
    Ok(())
}

fn apply_limits(mandate: &mut AgentMandate, limits: MandateLimits) {
    mandate.per_purchase_cap = limits.per_purchase_cap;
    mandate.period_cap = limits.period_cap;
    mandate.period_seconds = limits.period_seconds;
    mandate.max_purchases_per_period = limits.max_purchases_per_period;
    mandate.approval_threshold = limits.approval_threshold;
    mandate.expires_at = limits.expires_at;
    mandate.delegated_allowance = limits.delegated_allowance;
    mandate.allowed_merchants = limits.allowed_merchants;
}

/// Points the owner's USDC allowance at the mandate PDA and emits the
/// resulting limits.
fn approve_and_emit<'info>(
    mandate: &AgentMandate,
    mandate_info: AccountInfo<'info>,
    owner: AccountInfo<'info>,
    owner_usdc: AccountInfo<'info>,
    token_program: AccountInfo<'info>,
) -> Result<()> {
    token::approve(
        CpiContext::new(
            token_program,
            Approve {
                to: owner_usdc,
                delegate: mandate_info.clone(),
                authority: owner,
            },
        ),
        mandate.delegated_allowance,
    )?;

    emit!(AgentMandateSet {
        mandate: mandate_info.key(),
        owner: mandate.owner,
        agent: mandate.agent,
        per_purchase_cap: mandate.per_purchase_cap,
        period_cap: mandate.period_cap,
        delegated_allowance: mandate.delegated_allowance,
    });
    Ok(())
}

// ─── create_agent_mandate ────────────────────────────────────────────────────

pub fn create_handler(ctx: Context<CreateAgentMandate>, limits: MandateLimits) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    validate(&limits, now)?;

    let generation = &mut ctx.accounts.mandate_generation.generation;
    *generation = generation
        .checked_add(1)
        .ok_or(RelicPayError::MathOverflow)?;
    let mandate = &mut ctx.accounts.mandate;
    initialize_credit_generation(&mandate.to_account_info(), *generation)?;
    mandate.owner = ctx.accounts.owner.key();
    mandate.agent = ctx.accounts.agent.key();
    apply_limits(mandate, limits);
    mandate.revoked = false;
    mandate.period_start = now;
    mandate.period_spent = 0;
    mandate.period_purchases = 0;
    mandate.total_purchases = 0;
    mandate.total_spent = 0;
    mandate.created_at = now;
    mandate.bump = ctx.bumps.mandate;
    mandate.owner_usdc = ctx.accounts.owner_usdc.key();
    mandate.window = Vec::new();

    approve_and_emit(
        &ctx.accounts.mandate,
        ctx.accounts.mandate.to_account_info(),
        ctx.accounts.owner.to_account_info(),
        ctx.accounts.owner_usdc.to_account_info(),
        ctx.accounts.token_program.to_account_info(),
    )
}

#[derive(Accounts)]
pub struct CreateAgentMandate<'info> {
    #[account(
        init,
        payer = owner,
        space = AgentMandate::SIZE,
        seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), agent.key().as_ref()],
        bump
    )]
    pub mandate: Account<'info, AgentMandate>,

    #[account(mut)]
    pub owner: Signer<'info>,

    /// CHECK: The agent's signing key. Stored only; it signs later purchases.
    pub agent: UncheckedAccount<'info>,

    #[account(mut, token::authority = owner)]
    pub owner_usdc: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
    #[account(
        init_if_needed,
        payer = owner,
        space = 8 + MandateGeneration::INIT_SPACE,
        seeds = [SEED_MANDATE_GENERATION, mandate.key().as_ref()],
        bump
    )]
    pub mandate_generation: Account<'info, MandateGeneration>,
}

// ─── update_agent_mandate ────────────────────────────────────────────────────

pub fn update_handler(ctx: Context<UpdateAgentMandate>, limits: MandateLimits) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    validate(&limits, now)?;

    let mandate = &mut ctx.accounts.mandate;
    require!(!mandate.revoked, RelicPayError::MandateRevoked);
    apply_limits(mandate, limits);

    approve_and_emit(
        &ctx.accounts.mandate,
        ctx.accounts.mandate.to_account_info(),
        ctx.accounts.owner.to_account_info(),
        ctx.accounts.owner_usdc.to_account_info(),
        ctx.accounts.token_program.to_account_info(),
    )
}

#[derive(Accounts)]
pub struct UpdateAgentMandate<'info> {
    #[account(
        mut,
        seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), mandate.agent.as_ref()],
        bump = mandate.bump,
        has_one = owner,
    )]
    pub mandate: Account<'info, AgentMandate>,

    pub owner: Signer<'info>,

    #[account(
        mut,
        token::authority = owner,
        address = mandate.owner_usdc @ RelicPayError::MandateTokenAccountMismatch,
    )]
    pub owner_usdc: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
}

// ─── revoke_agent_mandate ────────────────────────────────────────────────────

/// Revoke kills the mandate and clears any delegation on the passed owner
/// token account that points at it. Terminal: create a new mandate to re-enable.
/// Agreements the agent already opened stay with the owner as normal.
pub fn revoke_handler(ctx: Context<RevokeAgentMandate>) -> Result<()> {
    let mandate = &mut ctx.accounts.mandate;
    mandate.revoked = true;
    mandate.delegated_allowance = 0;

    // Only clear the token delegate if it still points at this mandate, so
    // revoking an old mandate never kills a newer one's allowance.
    if ctx.accounts.owner_usdc.delegate == COption::Some(mandate.key()) {
        token::revoke(CpiContext::new(
            ctx.accounts.token_program.to_account_info(),
            Revoke {
                source: ctx.accounts.owner_usdc.to_account_info(),
                authority: ctx.accounts.owner.to_account_info(),
            },
        ))?;
    }

    emit!(AgentMandateRevoked {
        mandate: mandate.key(),
        owner: mandate.owner,
        agent: mandate.agent,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct RevokeAgentMandate<'info> {
    #[account(
        mut,
        seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), mandate.agent.as_ref()],
        bump = mandate.bump,
        has_one = owner,
    )]
    pub mandate: Account<'info, AgentMandate>,

    pub owner: Signer<'info>,

    #[account(mut, token::authority = owner)]
    pub owner_usdc: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
}

// ─── close_agent_mandate ─────────────────────────────────────────────────────

/// Reclaims rent from a revoked mandate.
pub fn close_handler(ctx: Context<CloseAgentMandate>) -> Result<()> {
    require!(
        ctx.accounts.mandate.revoked,
        RelicPayError::MandateNotRevoked
    );
    Ok(())
}

#[derive(Accounts)]
pub struct CloseAgentMandate<'info> {
    #[account(
        mut,
        close = owner,
        seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), mandate.agent.as_ref()],
        bump = mandate.bump,
        has_one = owner,
    )]
    pub mandate: Account<'info, AgentMandate>,

    #[account(mut)]
    pub owner: Signer<'info>,
}

pub(super) fn record_purchase(
    mandate: &mut AgentMandate,
    total_price: u64,
    merchant: Pubkey,
    owner_cosigned: bool,
    now: i64,
) -> Result<()> {
    require!(!mandate.revoked, RelicPayError::MandateRevoked);
    require!(
        mandate.expires_at == 0 || now < mandate.expires_at,
        RelicPayError::MandateExpired
    );
    require!(
        mandate.allowed_merchants.contains(&merchant),
        RelicPayError::MerchantNotApproved
    );
    require!(
        total_price <= mandate.per_purchase_cap,
        RelicPayError::AgentPurchaseCapExceeded
    );
    require!(
        mandate.approval_threshold == 0
            || total_price <= mandate.approval_threshold
            || owner_cosigned,
        RelicPayError::OwnerApprovalRequired
    );

    prune_window(mandate, now)?;

    let period_spent = mandate
        .period_spent
        .checked_add(total_price)
        .ok_or(RelicPayError::MathOverflow)?;
    require!(
        period_spent <= mandate.period_cap,
        RelicPayError::AgentPeriodCapExceeded
    );
    require!(
        mandate.period_purchases < mandate.max_purchases_per_period,
        RelicPayError::AgentPurchaseLimitReached
    );
    require!(
        mandate.window.len() < MAX_MANDATE_WINDOW_PURCHASES,
        RelicPayError::AgentPurchaseLimitReached
    );

    mandate.window.push(MandateCommitment {
        timestamp: now,
        amount: total_price,
    });
    mandate.period_spent = period_spent;
    mandate.period_purchases = mandate
        .period_purchases
        .checked_add(1)
        .ok_or(RelicPayError::MathOverflow)?;
    if mandate.period_purchases == 1 {
        mandate.period_start = now;
    }
    mandate.total_purchases = mandate
        .total_purchases
        .checked_add(1)
        .ok_or(RelicPayError::MathOverflow)?;
    mandate.total_spent = mandate
        .total_spent
        .checked_add(total_price)
        .ok_or(RelicPayError::MathOverflow)?;
    Ok(())
}

/// Drop commitments whose age is at least `period_seconds`, then refresh the
/// rolling totals. A purchase at time `t` counts while `now < t + period_seconds`.
fn prune_window(mandate: &mut AgentMandate, now: i64) -> Result<()> {
    let mut kept = Vec::with_capacity(mandate.window.len());
    let mut spent = 0u64;
    let mut purchases = 0u16;
    require!(
        mandate.window.len() <= MAX_MANDATE_WINDOW_PURCHASES,
        RelicPayError::InvalidMandate
    );

    for commitment in mandate.window.iter().copied() {
        let expires_at = commitment
            .timestamp
            .checked_add(mandate.period_seconds)
            .ok_or(RelicPayError::MathOverflow)?;
        if now < expires_at {
            kept.push(commitment);
            spent = spent
                .checked_add(commitment.amount)
                .ok_or(RelicPayError::MathOverflow)?;
            purchases = purchases
                .checked_add(1)
                .ok_or(RelicPayError::MathOverflow)?;
        }
    }

    mandate.period_start = kept.first().map(|c| c.timestamp).unwrap_or(now);
    mandate.window = kept;
    mandate.period_spent = spent;
    mandate.period_purchases = purchases;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AgentMandate;

    fn blank_mandate(period_cap: u64, period_seconds: i64, max_purchases: u16) -> AgentMandate {
        AgentMandate {
            owner: Pubkey::default(),
            agent: Pubkey::default(),
            per_purchase_cap: period_cap,
            period_cap,
            period_seconds,
            max_purchases_per_period: max_purchases,
            approval_threshold: 0,
            expires_at: 0,
            delegated_allowance: period_cap,
            revoked: false,
            period_start: 0,
            period_spent: 0,
            period_purchases: 0,
            total_purchases: 0,
            total_spent: 0,
            allowed_merchants: vec![Pubkey::default()],
            created_at: 0,
            bump: 0,
            owner_usdc: Pubkey::default(),
            window: Vec::new(),
        }
    }

    #[test]
    fn rolling_period_cap_blocks_a_second_full_spend_across_the_old_boundary() {
        let mut mandate = blank_mandate(250, 10, 5);
        let merchant = Pubkey::default();
        record_purchase(&mut mandate, 250, merchant, false, 9).unwrap();
        assert_eq!(mandate.period_spent, 250);

        let err = record_purchase(&mut mandate, 1, merchant, false, 10).unwrap_err();
        assert_eq!(err, error!(RelicPayError::AgentPeriodCapExceeded));

        record_purchase(&mut mandate, 250, merchant, false, 19).unwrap();
        assert_eq!(mandate.period_spent, 250);
        assert_eq!(mandate.period_purchases, 1);
    }

    #[test]
    fn rolling_purchase_count_blocks_a_second_burst_across_the_old_boundary() {
        let mut mandate = blank_mandate(1_000, 10, 2);
        let merchant = Pubkey::default();
        record_purchase(&mut mandate, 10, merchant, false, 8).unwrap();
        record_purchase(&mut mandate, 10, merchant, false, 9).unwrap();

        let err = record_purchase(&mut mandate, 10, merchant, false, 10).unwrap_err();
        assert_eq!(err, error!(RelicPayError::AgentPurchaseLimitReached));

        record_purchase(&mut mandate, 10, merchant, false, 18).unwrap();
        assert_eq!(mandate.period_purchases, 2);
    }

    #[test]
    fn quiet_window_restores_the_full_period_cap() {
        let mut mandate = blank_mandate(250, 10, 5);
        let merchant = Pubkey::default();
        record_purchase(&mut mandate, 100, merchant, false, 0).unwrap();
        record_purchase(&mut mandate, 50, merchant, false, 10).unwrap();
        assert_eq!(mandate.period_spent, 50);
        assert_eq!(mandate.period_purchases, 1);
        assert_eq!(mandate.total_spent, 150);
    }
}

// ─── agent_create_agreement ──────────────────────────────────────────────────

/// The agent buys now, pay later for its owner. Same agreement and first
/// installment as `create_agreement`, but the agent signs, the mandate PDA
/// moves the first installment as the owner's SPL delegate, and every
/// mandate limit is checked first.
pub fn agent_purchase_handler(
    ctx: Context<AgentCreateAgreement>,
    total_price: u64,
    installment_count: u8,
    interval_seconds: i64,
    product_id: String,
    merchant_name: String,
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let merchant = ctx.accounts.merchant.key();
    let owner_cosigned = ctx.accounts.owner.is_signer;
    record_purchase(
        &mut ctx.accounts.mandate,
        total_price,
        merchant,
        owner_cosigned,
        now,
    )?;

    let config_info = ctx.accounts.protocol_config.to_account_info();
    let bump = ctx.bumps.agreement;
    let first_installment = init_agreement(
        &mut ctx.accounts.agreement,
        &config_info,
        ctx.program_id,
        AgreementParams {
            buyer: ctx.accounts.owner.key(),
            merchant,
            usdc_mint: ctx.accounts.usdc_mint.key(),
            total_price,
            installment_count,
            interval_seconds,
            product_id,
            merchant_name,
            bump,
        },
    )?;

    let mandate = &ctx.accounts.mandate;
    let seeds: &[&[u8]] = &[
        SEED_AGENT_MANDATE,
        mandate.owner.as_ref(),
        mandate.agent.as_ref(),
        &[mandate.bump],
    ];
    token::transfer(
        CpiContext::new_with_signer(
            ctx.accounts.token_program.to_account_info(),
            Transfer {
                from: ctx.accounts.owner_usdc.to_account_info(),
                to: ctx.accounts.escrow_usdc.to_account_info(),
                authority: ctx.accounts.mandate.to_account_info(),
            },
            &[seeds],
        ),
        first_installment,
    )?;

    let agreement_key = ctx.accounts.agreement.key();
    finish_agreement(
        &mut ctx.accounts.agreement,
        agreement_key,
        first_installment,
    );

    let mandate = &ctx.accounts.mandate;
    emit!(AgentPurchase {
        mandate: mandate.key(),
        agreement: agreement_key,
        owner: mandate.owner,
        agent: mandate.agent,
        merchant,
        total_price,
        owner_cosigned,
        period_spent: mandate.period_spent,
    });
    Ok(())
}

#[derive(Accounts)]
#[instruction(total_price: u64, installment_count: u8, interval_seconds: i64, product_id: String)]
pub struct AgentCreateAgreement<'info> {
    #[account(
        mut,
        seeds = [SEED_AGENT_MANDATE, owner.key().as_ref(), agent.key().as_ref()],
        bump = mandate.bump,
        has_one = owner,
        has_one = agent,
    )]
    pub mandate: Account<'info, AgentMandate>,

    /// The agent pays rent for the new accounts and signs the purchase.
    #[account(mut)]
    pub agent: Signer<'info>,

    /// CHECK: Bound to the mandate by `has_one = owner`. Signs only when a
    /// purchase is above the mandate's approval threshold.
    pub owner: UncheckedAccount<'info>,

    #[account(
        init,
        payer = agent,
        space = BnplAgreement::SIZE,
        seeds = [SEED_AGREEMENT, owner.key().as_ref(), product_id.checked_seed()?.as_bytes()],
        bump
    )]
    pub agreement: Account<'info, BnplAgreement>,

    /// CHECK: Merchant's pubkey, checked against the mandate's approved list
    /// in the handler and stored for withdrawal authorization.
    pub merchant: UncheckedAccount<'info>,

    pub usdc_mint: Account<'info, anchor_spl::token::Mint>,

    #[account(
        mut,
        token::mint = usdc_mint,
        token::authority = owner,
        address = mandate.owner_usdc @ RelicPayError::MandateTokenAccountMismatch,
    )]
    pub owner_usdc: Account<'info, TokenAccount>,

    #[account(
        init_if_needed,
        payer = agent,
        token::mint = usdc_mint,
        token::authority = agreement,
        seeds = [SEED_ESCROW, agreement.key().as_ref()],
        bump
    )]
    pub escrow_usdc: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,

    /// CHECK: v2.1 risk controls, same constant-seed pattern as
    /// `CreateAgreement::protocol_config` (see create_agreement.rs).
    #[account(mut, seeds = [SEED_PROTOCOL_CONFIG], bump)]
    pub protocol_config: UncheckedAccount<'info>,
}
