use anchor_lang::prelude::*;
use anchor_spl::token::{Token, TokenAccount};

use crate::constants::*;
use crate::errors::RelicPayError;
use crate::events::{
    KaminoDepositProbeFallback, KaminoDepositProbeSucceeded, KaminoRedeemProbeFallback,
    KaminoRedeemProbeSucceeded,
};
use crate::instructions::kamino_cpi::{
    mock_reserve_looks_paused, try_kamino_deposit, try_kamino_redeem, yield_source_after_redeem,
    KaminoDepositAccounts, KaminoRedeemAccounts,
};
use crate::state::{AgreementState, BnplAgreement, KaminoConfig};

/// Validates every Kamino target account the caller passed against the
/// governance-approved `KaminoConfig`. Must run before any preflight state
/// read or CPI — an account that doesn't match config is never touched,
/// not even read for a paused check.
fn require_matches_kamino_config(
    config: &KaminoConfig,
    kamino_program: &Pubkey,
    lending_market: &Pubkey,
    lending_market_authority: &Pubkey,
    reserve: &Pubkey,
    reserve_liquidity_supply: &Pubkey,
    reserve_collateral_mint: &Pubkey,
) -> Result<()> {
    require!(config.enabled, RelicPayError::KaminoConfigDisabled);
    require_keys_eq!(
        *kamino_program,
        config.kamino_program,
        RelicPayError::KaminoAccountMismatch
    );
    require_keys_eq!(
        *lending_market,
        config.lending_market,
        RelicPayError::KaminoAccountMismatch
    );
    require_keys_eq!(
        *lending_market_authority,
        config.lending_market_authority,
        RelicPayError::KaminoAccountMismatch
    );
    require_keys_eq!(
        *reserve,
        config.reserve,
        RelicPayError::KaminoAccountMismatch
    );
    require_keys_eq!(
        *reserve_liquidity_supply,
        config.reserve_liquidity_supply,
        RelicPayError::KaminoAccountMismatch
    );
    require_keys_eq!(
        *reserve_collateral_mint,
        config.reserve_collateral_mint,
        RelicPayError::KaminoAccountMismatch
    );
    Ok(())
}

pub fn probe_deposit_handler(ctx: Context<KaminoProbeDeposit>, amount: u64) -> Result<()> {
    require_matches_kamino_config(
        &ctx.accounts.config,
        &ctx.accounts.kamino_program.key(),
        &ctx.accounts.kamino_lending_market.key(),
        &ctx.accounts.kamino_lending_market_authority.key(),
        &ctx.accounts.kamino_reserve.key(),
        &ctx.accounts.kamino_reserve_liquidity_supply.key(),
        &ctx.accounts.kamino_reserve_collateral_mint.key(),
    )?;
    require!(
        ctx.accounts.agreement.state == AgreementState::Active,
        RelicPayError::AgreementNotActive
    );
    require!(
        amount > 0 && amount <= ctx.accounts.escrow_usdc.amount,
        RelicPayError::InvalidAmount
    );

    let agreement_key = ctx.accounts.agreement.key();
    let buyer = ctx.accounts.agreement.buyer;
    let product_id = ctx.accounts.agreement.product_id.clone();
    let bump = ctx.accounts.agreement.bump;

    let owner_info = ctx.accounts.agreement.to_account_info();
    let kamino_program_info = ctx.accounts.kamino_program.to_account_info();
    let lending_market_info = ctx.accounts.kamino_lending_market.to_account_info();
    let lending_market_authority_info = ctx
        .accounts
        .kamino_lending_market_authority
        .to_account_info();
    let reserve_info = ctx.accounts.kamino_reserve.to_account_info();
    let reserve_liquidity_supply_info = ctx
        .accounts
        .kamino_reserve_liquidity_supply
        .to_account_info();
    let reserve_collateral_mint_info = ctx
        .accounts
        .kamino_reserve_collateral_mint
        .to_account_info();
    let user_source_liquidity_info = ctx.accounts.escrow_usdc.to_account_info();
    let user_destination_collateral_info = ctx.accounts.escrow_kamino_collateral.to_account_info();
    let token_program_info = ctx.accounts.token_program.to_account_info();

    let accs = KaminoDepositAccounts {
        kamino_program: &kamino_program_info,
        owner: &owner_info,
        lending_market: &lending_market_info,
        lending_market_authority: &lending_market_authority_info,
        reserve: &reserve_info,
        reserve_liquidity_supply: &reserve_liquidity_supply_info,
        reserve_collateral_mint: &reserve_collateral_mint_info,
        user_source_liquidity: &user_source_liquidity_info,
        user_destination_collateral: &user_destination_collateral_info,
        token_program: &token_program_info,
    };

    let seeds: &[&[u8]] = &[
        SEED_AGREEMENT,
        buyer.as_ref(),
        product_id.as_bytes(),
        &[bump],
    ];
    let signer_seeds: &[&[&[u8]]] = &[seeds];

    // A paused reserve is skipped here, before invoke. A CPI error is not
    // catchable and fails the transaction.
    if mock_reserve_looks_paused(&reserve_info) {
        emit!(KaminoDepositProbeFallback {
            agreement: agreement_key,
            amount,
        });
        return Ok(());
    }

    try_kamino_deposit(&accs, amount, signer_seeds)?;
    ctx.accounts.agreement.yield_source = BnplAgreement::YIELD_SOURCE_KAMINO_LEND;
    emit!(KaminoDepositProbeSucceeded {
        agreement: agreement_key,
        amount,
    });

    Ok(())
}

pub fn probe_redeem_handler(ctx: Context<KaminoProbeRedeem>, amount: u64) -> Result<()> {
    require_matches_kamino_config(
        &ctx.accounts.config,
        &ctx.accounts.kamino_program.key(),
        &ctx.accounts.kamino_lending_market.key(),
        &ctx.accounts.kamino_lending_market_authority.key(),
        &ctx.accounts.kamino_reserve.key(),
        &ctx.accounts.kamino_reserve_liquidity_supply.key(),
        &ctx.accounts.kamino_reserve_collateral_mint.key(),
    )?;
    // Redemption (unlike deposit) is allowed in Active OR Completed state.
    // Active: the buyer/merchant/a keeper can reconcile escrow back to raw
    // USDC mid-agreement (e.g. before cancel_agreement / trigger_default,
    // both of which only move `escrow_usdc`'s raw balance and know nothing
    // about Kamino collateral). Completed: `pay_installment` moves
    // Active -> Completed with no Kamino awareness. `merchant_withdraw` needs
    // `escrow_usdc`'s raw balance to cover `total_price`, so this crank must
    // still be callable post-completion to redeem collateral back before the
    // merchant withdraws. Defaulted/Cancelled are deliberately excluded:
    // both of those instructions already zero `escrow_deposited` and drain
    // `escrow_usdc` in the same transaction that transitions state, so
    // there is no later window in which redeeming here would still land
    // funds anywhere but a token account the agreement no longer accounts
    // for.
    require!(
        matches!(
            ctx.accounts.agreement.state,
            AgreementState::Active | AgreementState::Completed
        ),
        RelicPayError::AgreementNotRedeemable
    );
    require!(
        amount > 0 && amount <= ctx.accounts.escrow_kamino_collateral.amount,
        RelicPayError::InvalidAmount
    );

    let agreement_key = ctx.accounts.agreement.key();
    let buyer = ctx.accounts.agreement.buyer;
    let product_id = ctx.accounts.agreement.product_id.clone();
    let bump = ctx.accounts.agreement.bump;

    let owner_info = ctx.accounts.agreement.to_account_info();
    let kamino_program_info = ctx.accounts.kamino_program.to_account_info();
    let lending_market_info = ctx.accounts.kamino_lending_market.to_account_info();
    let lending_market_authority_info = ctx
        .accounts
        .kamino_lending_market_authority
        .to_account_info();
    let reserve_info = ctx.accounts.kamino_reserve.to_account_info();
    let reserve_liquidity_supply_info = ctx
        .accounts
        .kamino_reserve_liquidity_supply
        .to_account_info();
    let reserve_collateral_mint_info = ctx
        .accounts
        .kamino_reserve_collateral_mint
        .to_account_info();
    let user_source_collateral_info = ctx.accounts.escrow_kamino_collateral.to_account_info();
    let user_destination_liquidity_info = ctx.accounts.escrow_usdc.to_account_info();
    let token_program_info = ctx.accounts.token_program.to_account_info();

    let accs = KaminoRedeemAccounts {
        kamino_program: &kamino_program_info,
        owner: &owner_info,
        lending_market: &lending_market_info,
        lending_market_authority: &lending_market_authority_info,
        reserve: &reserve_info,
        reserve_liquidity_supply: &reserve_liquidity_supply_info,
        reserve_collateral_mint: &reserve_collateral_mint_info,
        user_source_collateral: &user_source_collateral_info,
        user_destination_liquidity: &user_destination_liquidity_info,
        token_program: &token_program_info,
    };

    let seeds: &[&[u8]] = &[
        SEED_AGREEMENT,
        buyer.as_ref(),
        product_id.as_bytes(),
        &[bump],
    ];
    let signer_seeds: &[&[&[u8]]] = &[seeds];

    // See probe_deposit_handler: preflight-only guard, real invoke failures
    // are not catchable and propagate via `?`.
    if mock_reserve_looks_paused(&reserve_info) {
        emit!(KaminoRedeemProbeFallback {
            agreement: agreement_key,
            amount,
        });
        return Ok(());
    }

    try_kamino_redeem(&accs, amount, signer_seeds)?;
    ctx.accounts.escrow_kamino_collateral.reload()?;
    ctx.accounts.agreement.yield_source =
        yield_source_after_redeem(ctx.accounts.escrow_kamino_collateral.amount);
    emit!(KaminoRedeemProbeSucceeded {
        agreement: agreement_key,
        amount,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct KaminoProbeDeposit<'info> {
    #[account(
        mut,
        seeds = [SEED_AGREEMENT, agreement.buyer.as_ref(), agreement.product_id.as_bytes()],
        bump = agreement.bump,
    )]
    pub agreement: Account<'info, BnplAgreement>,

    /// Permissionless crank caller — pays rent for `escrow_kamino_collateral`
    /// if it doesn't exist yet. Not required to be the agreement's buyer.
    #[account(mut)]
    pub payer: Signer<'info>,

    #[account(
        mut,
        seeds = [SEED_ESCROW, agreement.key().as_ref()],
        bump
    )]
    pub escrow_usdc: Account<'info, TokenAccount>,

    /// The governance-approved Kamino target set. Every account below is
    /// validated against this PDA (`require_matches_kamino_config`) before
    /// anything is read or invoked.
    #[account(
        seeds = [SEED_KAMINO_CONFIG],
        bump = config.bump,
    )]
    pub config: Account<'info, KaminoConfig>,

    /// CHECK: CPI target program, passed straight through to
    /// `invoke_signed` after being checked against `config.kamino_program`.
    pub kamino_program: UncheckedAccount<'info>,

    /// CHECK: checked against `config.lending_market` before use, then
    /// passed straight through to the CPI.
    pub kamino_lending_market: UncheckedAccount<'info>,

    /// CHECK: checked against `config.lending_market_authority` before use.
    pub kamino_lending_market_authority: UncheckedAccount<'info>,

    /// CHECK: checked against `config.reserve` before use; the target
    /// program validates ownership/seeds on its side.
    #[account(mut)]
    pub kamino_reserve: UncheckedAccount<'info>,

    #[account(mut)]
    pub kamino_reserve_liquidity_supply: Account<'info, TokenAccount>,

    #[account(mut)]
    pub kamino_reserve_collateral_mint: Account<'info, anchor_spl::token::Mint>,

    #[account(
        init_if_needed,
        payer = payer,
        token::mint = kamino_reserve_collateral_mint,
        token::authority = agreement,
        seeds = [SEED_KAMINO_COLLATERAL, agreement.key().as_ref()],
        bump
    )]
    pub escrow_kamino_collateral: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}

#[derive(Accounts)]
pub struct KaminoProbeRedeem<'info> {
    #[account(
        mut,
        seeds = [SEED_AGREEMENT, agreement.buyer.as_ref(), agreement.product_id.as_bytes()],
        bump = agreement.bump,
    )]
    pub agreement: Account<'info, BnplAgreement>,

    /// Permissionless crank caller — see KaminoProbeDeposit.
    pub payer: Signer<'info>,

    #[account(
        mut,
        seeds = [SEED_ESCROW, agreement.key().as_ref()],
        bump
    )]
    pub escrow_usdc: Account<'info, TokenAccount>,

    /// See KaminoProbeDeposit.
    #[account(
        seeds = [SEED_KAMINO_CONFIG],
        bump = config.bump,
    )]
    pub config: Account<'info, KaminoConfig>,

    /// CHECK: see KaminoProbeDeposit.
    pub kamino_program: UncheckedAccount<'info>,
    /// CHECK: see KaminoProbeDeposit.
    pub kamino_lending_market: UncheckedAccount<'info>,
    /// CHECK: see KaminoProbeDeposit.
    pub kamino_lending_market_authority: UncheckedAccount<'info>,
    /// CHECK: see KaminoProbeDeposit.
    #[account(mut)]
    pub kamino_reserve: UncheckedAccount<'info>,

    #[account(mut)]
    pub kamino_reserve_liquidity_supply: Account<'info, TokenAccount>,

    #[account(mut)]
    pub kamino_reserve_collateral_mint: Account<'info, anchor_spl::token::Mint>,

    #[account(
        mut,
        seeds = [SEED_KAMINO_COLLATERAL, agreement.key().as_ref()],
        bump
    )]
    pub escrow_kamino_collateral: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
}
