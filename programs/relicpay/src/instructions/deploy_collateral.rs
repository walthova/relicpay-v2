use anchor_lang::prelude::*;

use super::kamino_cpi::{try_kamino_deposit, KaminoDepositAccounts};
use crate::constants::*;
use crate::errors::RelicPayError;
use crate::state::{CreditConfig, LendingPool};
use crate::strategy::*;

pub fn deploy_collateral_handler(ctx: Context<DeployCollateral>, amount: u64) -> Result<()> {
    let a = &mut ctx.accounts.position;
    let strategy = &mut a.collateral_strategy;
    require_keys_eq!(
        ctx.accounts.allocator.key(),
        strategy.allocator,
        RelicPayError::Unauthorized
    );
    check_allocator(
        strategy.allocator,
        strategy.authority,
        &ctx.accounts.credit_config,
        &ctx.accounts.lending_pool,
    )?;
    require!(
        !ctx.accounts.credit_config.paused,
        RelicPayError::CreditPaused
    );
    require!(
        !strategy.deploy_paused,
        RelicPayError::CollateralDeploymentPaused
    );
    require!(
        strategy.unacknowledged_loss == 0,
        RelicPayError::UnacknowledgedStrategyLoss
    );
    require!(amount > 0, RelicPayError::InvalidAmount);
    let deployed = strategy
        .deployed_principal
        .checked_add(amount)
        .ok_or(RelicPayError::MathOverflow)?;
    check_deployment_cap(
        deployed,
        a.stake_pool.total_staked,
        strategy.max_deployed_bps,
    )?;
    check_liquidity(
        a.pool_vault.amount,
        amount,
        ctx.accounts.lending_pool.active_principal,
        strategy.min_liquid_buffer,
    )?;
    let reserve = a.approved_reserve.to_account_info();
    try_kamino_deposit(
        &KaminoDepositAccounts {
            kamino_program: &a.mock_kamino_program.to_account_info(),
            owner: &a.stake_pool.to_account_info(),
            lending_market: &reserve,
            lending_market_authority: &reserve,
            reserve: &reserve,
            reserve_liquidity_supply: &a.reserve_liquidity_supply.to_account_info(),
            reserve_collateral_mint: &a.reserve_collateral_mint.to_account_info(),
            user_source_liquidity: &a.pool_vault.to_account_info(),
            user_destination_collateral: &a.strategy_collateral_vault.to_account_info(),
            token_program: &a.token_program.to_account_info(),
        },
        amount,
        &[&[SEED_STAKE_POOL, &[a.stake_pool.bump]]],
    )?;
    strategy.deployed_principal = deployed;
    Ok(())
}

#[derive(Accounts)]
pub struct DeployCollateral<'info> {
    pub position: StrategyPosition<'info>,
    pub allocator: Signer<'info>,
    #[account(seeds = [SEED_CREDIT_CONFIG], bump = credit_config.bump)]
    pub credit_config: Box<Account<'info, CreditConfig>>,
    #[account(seeds = [SEED_LENDING_POOL], bump = lending_pool.bump)]
    pub lending_pool: Box<Account<'info, LendingPool>>,
}
