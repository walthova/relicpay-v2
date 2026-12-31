//! One-time protocol initialization: creates the global StakePool and vault.
//!
//! The StakePool is separate from BNPL agreements. Staking unlocks browser
//! extension discount tiers. Demo rewards are simulated and require surplus.
//!
//! Only the program upgrade authority may create this singleton. Without that
//! gate the first caller after deploy would pick the pool mint and become
//! StakePool.authority, which controls the demo rate via update_pool_rate.
//! A junk mint would also block init_credit_config, which requires the stake
//! pool mint with 6 decimals.

use anchor_lang::prelude::*;
use anchor_spl::token::{Mint, Token, TokenAccount};

use crate::constants::*;
use crate::errors::RelicPayError;
use crate::events::StakePoolInitialized;
use crate::state::StakePool;

pub fn handler(ctx: Context<InitStakePool>) -> Result<()> {
    let pool = &mut ctx.accounts.stake_pool;
    pool.authority = ctx.accounts.authority.key();
    pool.usdc_mint = ctx.accounts.usdc_mint.key();
    pool.total_staked = 0;
    pool.yield_rate_bps_annual = DEFAULT_YIELD_RATE_BPS;
    pool.bump = ctx.bumps.stake_pool;

    emit!(StakePoolInitialized {
        pool: pool.key(),
        authority: pool.authority,
        yield_rate_bps_annual: pool.yield_rate_bps_annual,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct InitStakePool<'info> {
    #[account(
        init,
        payer = authority,
        space = StakePool::SIZE,
        seeds = [SEED_STAKE_POOL],
        bump
    )]
    pub stake_pool: Account<'info, StakePool>,

    #[account(mut)]
    pub authority: Signer<'info>,

    /// Only the program's upgrade authority (the deployer) may create this
    /// singleton. Matches the gate on init_protocol_config, init_credit_config,
    /// init_lending_pool, and init_kamino_config.
    pub upgrade_authority: Signer<'info>,

    #[account(
        seeds = [crate::ID.as_ref()],
        bump,
        seeds::program = anchor_lang::solana_program::bpf_loader_upgradeable::ID,
        constraint = program_data.upgrade_authority_address == Some(upgrade_authority.key())
            @ RelicPayError::Unauthorized
    )]
    pub program_data: Account<'info, ProgramData>,

    #[account(mint::decimals = 6)]
    pub usdc_mint: Account<'info, Mint>,

    #[account(
        init,
        payer = authority,
        token::mint = usdc_mint,
        token::authority = stake_pool,
        seeds = [SEED_POOL_VAULT, stake_pool.key().as_ref()],
        bump
    )]
    pub pool_vault: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}
