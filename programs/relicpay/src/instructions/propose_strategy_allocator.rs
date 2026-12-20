use anchor_lang::prelude::*;

use crate::constants::*;
use crate::errors::RelicPayError;
use crate::state::{CollateralStrategy, CreditConfig, LendingPool};
use crate::strategy::check_allocator;

pub fn propose_strategy_allocator_handler(
    ctx: Context<ProposeStrategyAllocator>,
    new_allocator: Option<Pubkey>,
) -> Result<()> {
    let strategy = &mut ctx.accounts.collateral_strategy;
    if let Some(candidate) = new_allocator {
        require_keys_neq!(
            candidate,
            strategy.allocator,
            RelicPayError::InvalidStrategyAllocator
        );
        check_allocator(
            candidate,
            strategy.authority,
            &ctx.accounts.credit_config,
            &ctx.accounts.lending_pool,
        )?;
    }
    strategy.pending_allocator = new_allocator;
    Ok(())
}

#[derive(Accounts)]
pub struct ProposeStrategyAllocator<'info> {
    #[account(
        mut,
        seeds = [SEED_COLLATERAL_STRATEGY],
        bump = collateral_strategy.bump,
        has_one = authority @ RelicPayError::Unauthorized
    )]
    pub collateral_strategy: Box<Account<'info, CollateralStrategy>>,
    pub authority: Signer<'info>,
    #[account(seeds = [SEED_CREDIT_CONFIG], bump = credit_config.bump)]
    pub credit_config: Box<Account<'info, CreditConfig>>,
    #[account(seeds = [SEED_LENDING_POOL], bump = lending_pool.bump)]
    pub lending_pool: Box<Account<'info, LendingPool>>,
}
