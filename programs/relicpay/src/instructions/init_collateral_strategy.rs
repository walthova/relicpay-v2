use anchor_lang::prelude::*;
use anchor_spl::token::{Mint, Token, TokenAccount};

use crate::constants::*;
use crate::errors::RelicPayError;
use crate::state::{CollateralStrategy, CreditConfig, LendingPool, StakePool};
use crate::strategy::{check_allocator, check_deployment_cap, check_reserve, MOCK_RESERVE_PROGRAM};

pub fn init_collateral_strategy_handler(
    ctx: Context<InitCollateralStrategy>,
    allocator: Pubkey,
    max_deployed_bps: u16,
    min_liquid_buffer: u64,
) -> Result<()> {
    let a = ctx.accounts;
    check_allocator(
        allocator,
        a.authority.key(),
        &a.credit_config,
        &a.lending_pool,
    )?;
    check_deployment_cap(0, a.stake_pool.total_staked, max_deployed_bps)?;
    check_reserve(
        &a.approved_reserve,
        a.stake_pool.usdc_mint,
        &a.reserve_collateral_mint,
        a.reserve_liquidity_supply.key(),
    )?;
    a.collateral_strategy.set_inner(CollateralStrategy {
        authority: a.authority.key(),
        allocator,
        approved_reserve: a.approved_reserve.key(),
        deployed_principal: 0,
        max_deployed_bps,
        min_liquid_buffer,
        unacknowledged_loss: 0,
        realized_rewards: 0,
        deploy_paused: false,
        bump: ctx.bumps.collateral_strategy,
        pending_allocator: None,
        allocator_epoch: 0,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct InitCollateralStrategy<'info> {
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(seeds = [SEED_CREDIT_CONFIG], bump = credit_config.bump, has_one = authority @ RelicPayError::Unauthorized)]
    pub credit_config: Box<Account<'info, CreditConfig>>,
    #[account(
        seeds = [SEED_LENDING_POOL],
        bump = lending_pool.bump,
        constraint = lending_pool.usdc_mint == credit_config.usdc_mint @ RelicPayError::CreditMintMismatch
    )]
    pub lending_pool: Box<Account<'info, LendingPool>>,
    #[account(
        seeds = [SEED_STAKE_POOL],
        bump = stake_pool.bump,
        constraint = stake_pool.usdc_mint == credit_config.usdc_mint @ RelicPayError::CreditMintMismatch
    )]
    pub stake_pool: Box<Account<'info, StakePool>>,
    /// CHECK: Mock reserve PDA, owned by the pinned program; its contents are checked in the handler.
    #[account(seeds = [b"reserve", stake_pool.usdc_mint.as_ref()], bump, seeds::program = MOCK_RESERVE_PROGRAM, owner = MOCK_RESERVE_PROGRAM)]
    pub approved_reserve: UncheckedAccount<'info>,
    #[account(token::mint = stake_pool.usdc_mint, token::authority = approved_reserve)]
    pub reserve_liquidity_supply: Box<Account<'info, TokenAccount>>,
    pub reserve_collateral_mint: Box<Account<'info, Mint>>,
    #[account(init, payer = authority, space = 8 + CollateralStrategy::INIT_SPACE, seeds = [SEED_COLLATERAL_STRATEGY], bump)]
    pub collateral_strategy: Box<Account<'info, CollateralStrategy>>,
    #[account(
        init,
        payer = authority,
        seeds = [SEED_STRATEGY_COLLATERAL_VAULT, collateral_strategy.key().as_ref()],
        bump,
        token::mint = reserve_collateral_mint,
        token::authority = stake_pool
    )]
    pub strategy_collateral_vault: Box<Account<'info, TokenAccount>>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}
