use anchor_lang::prelude::*;

use super::kamino_cpi::{try_kamino_redeem, KaminoRedeemAccounts};
use crate::constants::*;
use crate::errors::RelicPayError;
use crate::state::CreditConfig;
use crate::strategy::{
    __client_accounts_strategy_position, __cpi_client_accounts_strategy_position, StrategyPosition,
    StrategyPositionBumps,
};

pub fn recall_collateral_handler(ctx: Context<RecallCollateral>, amount: u64) -> Result<()> {
    let a = &mut ctx.accounts.position;
    let strategy = &mut a.collateral_strategy;
    let caller = ctx.accounts.caller.key();
    require!(
        caller == strategy.allocator
            || caller == strategy.authority
            || caller == ctx.accounts.credit_config.guardian,
        RelicPayError::Unauthorized
    );
    require!(
        amount > 0 && amount <= strategy.deployed_principal,
        RelicPayError::InvalidAmount
    );
    let balance_before = a.pool_vault.amount;
    let reserve = a.approved_reserve.to_account_info();
    try_kamino_redeem(
        &KaminoRedeemAccounts {
            kamino_program: &a.mock_kamino_program.to_account_info(),
            owner: &a.stake_pool.to_account_info(),
            lending_market: &reserve,
            lending_market_authority: &reserve,
            reserve: &reserve,
            reserve_liquidity_supply: &a.reserve_liquidity_supply.to_account_info(),
            reserve_collateral_mint: &a.reserve_collateral_mint.to_account_info(),
            user_source_collateral: &a.strategy_collateral_vault.to_account_info(),
            user_destination_liquidity: &a.pool_vault.to_account_info(),
            token_program: &a.token_program.to_account_info(),
        },
        amount,
        &[&[SEED_STAKE_POOL, &[a.stake_pool.bump]]],
    )?;
    a.pool_vault.reload()?;
    let returned = a
        .pool_vault
        .amount
        .checked_sub(balance_before)
        .ok_or(RelicPayError::MathOverflow)?;
    strategy.deployed_principal = strategy
        .deployed_principal
        .checked_sub(amount)
        .ok_or(RelicPayError::MathOverflow)?;
    if returned < amount {
        strategy.unacknowledged_loss = strategy
            .unacknowledged_loss
            .checked_add(amount - returned)
            .ok_or(RelicPayError::MathOverflow)?;
    } else {
        strategy.realized_rewards = strategy
            .realized_rewards
            .checked_add(returned - amount)
            .ok_or(RelicPayError::MathOverflow)?;
    }
    Ok(())
}

#[derive(Accounts)]
pub struct RecallCollateral<'info> {
    pub position: StrategyPosition<'info>,
    pub caller: Signer<'info>,
    #[account(seeds = [SEED_CREDIT_CONFIG], bump = credit_config.bump)]
    pub credit_config: Box<Account<'info, CreditConfig>>,
}
