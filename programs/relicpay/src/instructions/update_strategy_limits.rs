use anchor_lang::prelude::*;

use crate::constants::*;
use crate::errors::RelicPayError;
use crate::state::CollateralStrategy;
use crate::strategy::check_deployment_cap;

pub fn update_strategy_limits_handler(
    ctx: Context<UpdateStrategyLimits>,
    max_deployed_bps: u16,
    min_liquid_buffer: u64,
    deploy_paused: bool,
) -> Result<()> {
    check_deployment_cap(0, 0, max_deployed_bps)?;
    let strategy = &mut ctx.accounts.collateral_strategy;
    strategy.max_deployed_bps = max_deployed_bps;
    strategy.min_liquid_buffer = min_liquid_buffer;
    strategy.deploy_paused = deploy_paused;
    Ok(())
}

#[derive(Accounts)]
pub struct UpdateStrategyLimits<'info> {
    #[account(
        mut,
        seeds = [SEED_COLLATERAL_STRATEGY],
        bump = collateral_strategy.bump,
        has_one = authority @ RelicPayError::Unauthorized
    )]
    pub collateral_strategy: Box<Account<'info, CollateralStrategy>>,
    pub authority: Signer<'info>,
}
