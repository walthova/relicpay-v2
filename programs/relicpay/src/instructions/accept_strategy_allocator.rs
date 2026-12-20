use anchor_lang::prelude::*;

use crate::constants::*;
use crate::errors::RelicPayError;
use crate::state::{CollateralStrategy, CreditConfig, LendingPool};
use crate::strategy::check_allocator;

pub fn accept_strategy_allocator_handler(ctx: Context<AcceptStrategyAllocator>) -> Result<()> {
    let strategy = &mut ctx.accounts.collateral_strategy;
    let candidate = ctx.accounts.new_allocator.key();
    check_allocator(
        candidate,
        strategy.authority,
        &ctx.accounts.credit_config,
        &ctx.accounts.lending_pool,
    )?;
    strategy.allocator_epoch = strategy
        .allocator_epoch
        .checked_add(1)
        .ok_or(RelicPayError::MathOverflow)?;
    strategy.allocator = candidate;
    strategy.pending_allocator = None;
    Ok(())
}

#[derive(Accounts)]
pub struct AcceptStrategyAllocator<'info> {
    #[account(
        mut,
        seeds = [SEED_COLLATERAL_STRATEGY],
        bump = collateral_strategy.bump,
        constraint = collateral_strategy.pending_allocator == Some(new_allocator.key()) @ RelicPayError::Unauthorized
    )]
    pub collateral_strategy: Box<Account<'info, CollateralStrategy>>,
    pub new_allocator: Signer<'info>,
    #[account(seeds = [SEED_CREDIT_CONFIG], bump = credit_config.bump)]
    pub credit_config: Box<Account<'info, CreditConfig>>,
    #[account(seeds = [SEED_LENDING_POOL], bump = lending_pool.bump)]
    pub lending_pool: Box<Account<'info, LendingPool>>,
}
