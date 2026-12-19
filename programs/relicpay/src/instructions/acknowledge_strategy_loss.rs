use anchor_lang::prelude::*;
use anchor_spl::token::TokenAccount;

use crate::constants::*;
use crate::errors::RelicPayError;
use crate::state::{CollateralStrategy, StakePool};

pub fn acknowledge_strategy_loss_handler(ctx: Context<AcknowledgeStrategyLoss>) -> Result<()> {
    let strategy = &mut ctx.accounts.collateral_strategy;
    if strategy.unacknowledged_loss > 0 {
        require!(
            strategy.deployed_principal == 0
                && ctx.accounts.pool_vault.amount >= ctx.accounts.stake_pool.total_staked,
            RelicPayError::StrategyLossNotRestored
        );
        strategy.unacknowledged_loss = 0;
    }
    Ok(())
}

#[derive(Accounts)]
pub struct AcknowledgeStrategyLoss<'info> {
    #[account(
        mut,
        seeds = [SEED_COLLATERAL_STRATEGY],
        bump = collateral_strategy.bump,
        has_one = authority @ RelicPayError::Unauthorized
    )]
    pub collateral_strategy: Box<Account<'info, CollateralStrategy>>,
    pub authority: Signer<'info>,
    #[account(seeds = [SEED_STAKE_POOL], bump = stake_pool.bump)]
    pub stake_pool: Box<Account<'info, StakePool>>,
    #[account(seeds = [SEED_POOL_VAULT, stake_pool.key().as_ref()], bump)]
    pub pool_vault: Box<Account<'info, TokenAccount>>,
}
